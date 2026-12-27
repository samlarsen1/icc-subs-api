//! Checks the access token a signed-in user sends with every request.
//!
//! Auth0 signs tokens with RS256 and publishes its public keys as a JWKS document. The
//! signature, issuer, audience and expiry are all checked here. Roles are never read from
//! the token: they live in our own database.

use jsonwebtoken::errors::ErrorKind;
use jsonwebtoken::jwk::JwkSet;
use jsonwebtoken::{decode, decode_header, Algorithm, DecodingKey, Validation};
use serde::Deserialize;

use crate::account::Email;

/// Allowance for clocks that disagree, in seconds.
const LEEWAY_SECONDS: u64 = 30;

/// Who issues our tokens and who they are for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issuer {
    domain: String,
    audience: String,
}

/// A caller whose token has been checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    /// The identity provider's id for this user, stored as `account.auth_subject`.
    pub subject: String,
    /// Their email address, only if the provider has verified it.
    pub verified_email: Option<Email>,
    /// Their name, if the provider knows it.
    pub name: Option<String>,
}

/// Why a request was not accepted as coming from a signed-in user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenError {
    /// There is no usable `Authorization: Bearer` header.
    Missing,
    /// The token is not a well-formed RS256 token, or lacks a claim we need.
    Malformed,
    /// The token names a signing key the provider does not publish.
    UnknownKey,
    /// The token has expired, or is not valid yet.
    OutsideValidity,
    /// The signature, issuer or audience is wrong.
    Untrusted,
}

/// The provider's published keys could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidKeySet;

/// The provider's public signing keys.
#[derive(Debug, Clone)]
pub struct KeySet(JwkSet);

#[derive(Deserialize)]
struct Claims {
    sub: String,
    // Added by the Auth0 Action in `auth0/add-verified-email.js`.
    #[serde(rename = "https://icc-subs/verified_email")]
    verified_email: Option<String>,
    #[serde(rename = "https://icc-subs/name")]
    name: Option<String>,
}

impl Issuer {
    /// Returns `None` if either setting is blank, so a missing setting can never weaken the
    /// check. Accepts a pasted URL as well as a bare domain.
    #[must_use]
    pub fn new(domain: &str, audience: &str) -> Option<Self> {
        let domain = domain.trim();
        let domain = domain
            .strip_prefix("https://")
            .unwrap_or(domain)
            .trim_end_matches('/');
        let audience = audience.trim();
        if domain.is_empty() || audience.is_empty() {
            return None;
        }
        Some(Self {
            domain: domain.to_owned(),
            audience: audience.to_owned(),
        })
    }

    /// Where the provider publishes its public keys.
    #[must_use]
    pub fn key_set_url(&self) -> String {
        format!("https://{}/.well-known/jwks.json", self.domain)
    }

    /// Checks a token against the provider's keys.
    ///
    /// # Errors
    ///
    /// Returns a [`TokenError`] if the token must not be trusted.
    pub fn verify(&self, token: &str, keys: &KeySet) -> Result<Caller, TokenError> {
        let header = decode_header(token).map_err(|_| TokenError::Malformed)?;
        let key_id = header.kid.ok_or(TokenError::Malformed)?;
        let jwk = keys.0.find(&key_id).ok_or(TokenError::UnknownKey)?;
        let key = DecodingKey::from_jwk(jwk).map_err(|_| TokenError::UnknownKey)?;

        // The algorithm is fixed here, never taken from the token.
        let mut rules = Validation::new(Algorithm::RS256);
        rules.leeway = LEEWAY_SECONDS;
        rules.validate_nbf = true;
        // The trailing slash is part of Auth0's issuer.
        rules.set_issuer(&[format!("https://{}/", self.domain)]);
        rules.set_audience(&[&self.audience]);
        rules.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);

        let claims = decode::<Claims>(token, &key, &rules)
            .map_err(|error| match error.kind() {
                ErrorKind::ExpiredSignature | ErrorKind::ImmatureSignature => {
                    TokenError::OutsideValidity
                }
                ErrorKind::InvalidSignature
                | ErrorKind::InvalidIssuer
                | ErrorKind::InvalidAudience => TokenError::Untrusted,
                _ => TokenError::Malformed,
            })?
            .claims;
        if claims.sub.is_empty() {
            return Err(TokenError::Malformed);
        }
        Ok(Caller {
            subject: claims.sub,
            verified_email: claims.verified_email.as_deref().and_then(Email::parse),
            name: claims.name,
        })
    }
}

impl KeySet {
    /// Reads a JWKS document.
    ///
    /// # Errors
    ///
    /// Returns [`InvalidKeySet`] if it is not a JWKS document or has no keys.
    pub fn from_json(json: &[u8]) -> Result<Self, InvalidKeySet> {
        let set: JwkSet = serde_json::from_slice(json).map_err(|_| InvalidKeySet)?;
        if set.keys.is_empty() {
            return Err(InvalidKeySet);
        }
        Ok(Self(set))
    }
}

/// Takes the token out of an `Authorization` header.
///
/// # Errors
///
/// Returns [`TokenError::Missing`] unless the header is `Bearer <token>`.
pub fn bearer_token(header: Option<&str>) -> Result<&str, TokenError> {
    let (scheme, token) = header
        .and_then(|value| value.trim().split_once(' '))
        .ok_or(TokenError::Missing)?;
    let token = token.trim();
    if !scheme.eq_ignore_ascii_case("bearer") || token.is_empty() {
        return Err(TokenError::Missing);
    }
    Ok(token)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jsonwebtoken::jwk::Jwk;
    use jsonwebtoken::{encode, get_current_timestamp, EncodingKey, Header};
    use rsa::pkcs1::EncodeRsaPrivateKey;
    use serde_json::{json, Value};
    use std::sync::OnceLock;

    const DOMAIN: &str = "login.example.invalid";
    const AUDIENCE: &str = "https://api.example.invalid";

    /// Keys are made when the tests run, so no private key is ever committed.
    fn new_key() -> EncodingKey {
        let mut rng = getrandom::rand_core::UnwrapErr(getrandom::SysRng);
        let key = rsa::PrivateKey::new(&mut rng, 2048).unwrap();
        EncodingKey::from_rsa_der(key.to_pkcs1_der().unwrap().as_bytes())
    }

    fn provider_key() -> &'static EncodingKey {
        static KEY: OnceLock<EncodingKey> = OnceLock::new();
        KEY.get_or_init(new_key)
    }

    fn key_set() -> KeySet {
        let mut jwk = Jwk::from_encoding_key(provider_key(), Algorithm::RS256).unwrap();
        jwk.common.key_id = Some("current".into());
        KeySet::from_json(&serde_json::to_vec(&json!({ "keys": [jwk] })).unwrap()).unwrap()
    }

    fn claims() -> Value {
        json!({
            "sub": "auth0|invented",
            "iss": format!("https://{DOMAIN}/"),
            "aud": [AUDIENCE, format!("https://{DOMAIN}/userinfo")],
            "exp": get_current_timestamp() + 3600,
        })
    }

    fn with(name: &str, value: Value) -> Value {
        let mut claims = claims();
        claims[name] = value;
        claims
    }

    fn header(key_id: Option<&str>) -> Header {
        let mut header = Header::new(Algorithm::RS256);
        header.kid = key_id.map(Into::into);
        header
    }

    fn sign(claims: &Value) -> String {
        encode(&header(Some("current")), claims, provider_key()).unwrap()
    }

    fn check(token: &str) -> Result<Caller, TokenError> {
        Issuer::new(DOMAIN, AUDIENCE)
            .unwrap()
            .verify(token, &key_set())
    }

    #[test]
    fn accepts_a_genuine_token() {
        let caller = check(&sign(&claims())).unwrap();
        assert_eq!(caller.subject, "auth0|invented");
        assert_eq!(caller.verified_email, None);
        assert!(check(&sign(&with("aud", json!(AUDIENCE)))).is_ok());
    }

    #[test]
    fn reads_only_the_email_our_auth0_action_verified() {
        let token = sign(&with(
            "https://icc-subs/verified_email",
            json!("Priya@example.invalid"),
        ));
        assert_eq!(
            check(&token).unwrap().verified_email,
            Email::parse("priya@example.invalid")
        );
        let plain = sign(&with("email", json!("priya@example.invalid")));
        assert_eq!(check(&plain).unwrap().verified_email, None);
    }

    #[test]
    fn refuses_a_token_for_someone_else() {
        // An ID token has the app's client id as its audience.
        let id_token = sign(&with("aud", json!("app-client-id")));
        assert_eq!(check(&id_token), Err(TokenError::Untrusted));
        let other_tenant = sign(&with("iss", json!("https://other.example.invalid/")));
        assert_eq!(check(&other_tenant), Err(TokenError::Untrusted));
    }

    #[test]
    fn enforces_expiry_and_not_before() {
        let now = get_current_timestamp();
        let expired = sign(&with("exp", json!(now - LEEWAY_SECONDS - 60)));
        assert_eq!(check(&expired), Err(TokenError::OutsideValidity));
        let early = sign(&with("nbf", json!(now + LEEWAY_SECONDS + 60)));
        assert_eq!(check(&early), Err(TokenError::OutsideValidity));
    }

    #[test]
    fn refuses_a_token_missing_any_claim_we_rely_on() {
        for name in ["exp", "iss", "aud", "sub"] {
            let mut claims = claims();
            claims.as_object_mut().unwrap().remove(name);
            assert_eq!(
                check(&sign(&claims)),
                Err(TokenError::Malformed),
                "without {name}"
            );
        }
        assert_eq!(
            check(&sign(&with("sub", json!("")))),
            Err(TokenError::Malformed)
        );
    }

    #[test]
    fn refuses_a_token_signed_with_another_key() {
        let forged = encode(&header(Some("current")), &claims(), &new_key()).unwrap();
        assert_eq!(check(&forged), Err(TokenError::Untrusted));
    }

    #[test]
    fn refuses_changed_claims() {
        let genuine = sign(&claims());
        let other = sign(&with("sub", json!("auth0|someone-else")));
        let genuine: Vec<&str> = genuine.split('.').collect();
        let other: Vec<&str> = other.split('.').collect();
        let spliced = [genuine[0], other[1], genuine[2]].join(".");
        assert_eq!(check(&spliced), Err(TokenError::Untrusted));
    }

    #[test]
    fn refuses_other_algorithms() {
        // HS256 "signed" with something public is the classic way to forge a token.
        let mut hs256 = Header::new(Algorithm::HS256);
        hs256.kid = Some("current".into());
        let key = EncodingKey::from_secret(b"public knowledge").unwrap();
        let token = encode(&hs256, &claims(), &key).unwrap();
        assert_eq!(check(&token), Err(TokenError::Malformed));
        // {"alg":"none","kid":"current"} with an empty signature.
        let genuine = sign(&claims());
        let payload = genuine.split('.').nth(1).unwrap();
        let unsigned = format!("eyJhbGciOiJub25lIiwia2lkIjoiY3VycmVudCJ9.{payload}.");
        assert_eq!(check(&unsigned), Err(TokenError::Malformed));
    }

    #[test]
    fn refuses_unknown_or_unnamed_keys() {
        let unknown = encode(&header(Some("retired")), &claims(), provider_key()).unwrap();
        assert_eq!(check(&unknown), Err(TokenError::UnknownKey));
        let unnamed = encode(&header(None), &claims(), provider_key()).unwrap();
        assert_eq!(check(&unnamed), Err(TokenError::Malformed));
    }

    #[test]
    fn refuses_text_that_is_not_a_token() {
        for text in ["", "abc", "a.b.c", "..."] {
            assert_eq!(check(text), Err(TokenError::Malformed), "text: {text}");
        }
    }

    #[test]
    fn needs_both_settings_and_tidies_the_domain() {
        assert_eq!(Issuer::new("", AUDIENCE), None);
        assert_eq!(Issuer::new("https://", AUDIENCE), None);
        assert_eq!(Issuer::new(DOMAIN, " "), None);
        let issuer = Issuer::new("https://login.example.invalid/", AUDIENCE);
        assert_eq!(issuer, Issuer::new(DOMAIN, AUDIENCE));
        assert_eq!(
            issuer.unwrap().key_set_url(),
            "https://login.example.invalid/.well-known/jwks.json"
        );
    }

    #[test]
    fn refuses_an_unusable_key_set() {
        assert!(KeySet::from_json(b"<html>").is_err());
        assert!(KeySet::from_json(br#"{"keys":[]}"#).is_err());
    }

    #[test]
    fn reads_only_bearer_headers() {
        assert_eq!(bearer_token(Some("Bearer abc")), Ok("abc"));
        assert_eq!(bearer_token(Some("bearer  abc ")), Ok("abc"));
        for header in [
            None,
            Some(""),
            Some("Bearer"),
            Some("Bearer "),
            Some("Basic abc"),
        ] {
            assert_eq!(bearer_token(header), Err(TokenError::Missing));
        }
    }
}

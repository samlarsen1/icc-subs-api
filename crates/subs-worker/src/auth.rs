//! Works out who is calling, from the access token on the request.

use std::collections::HashMap;

use subs_domain::access_token::{bearer_token, Caller, Issuer, KeySet};
use worker::{
    console_error, CfProperties, Env, Fetch, Headers, Method, Request, RequestInit, Response,
    Result,
};

/// How long Cloudflare may reuse the provider's public keys, in seconds. Auth0 publishes a
/// new key before it starts signing with it, so a short delay is harmless.
const KEY_CACHE_SECONDS: i32 = 600;

/// The caller, or the response to send instead.
pub enum Access {
    Allowed(Caller),
    Refused(Response),
}

/// Checks the request's access token.
pub async fn authenticate(req: &Request, env: &Env) -> Result<Access> {
    let header = req.headers().get("Authorization")?;
    // Checked first, so requests with no token never cause a call to the provider.
    let Ok(token) = bearer_token(header.as_deref()) else {
        return refuse();
    };

    let Some(issuer) = issuer(env) else {
        console_error!("AUTH0_DOMAIN or AUTH0_AUDIENCE is not set");
        return unavailable();
    };
    let keys = match fetch_keys(&issuer).await {
        Ok(Some(keys)) => keys,
        Ok(None) => {
            console_error!("the identity provider did not return usable keys");
            return unavailable();
        }
        Err(error) => {
            console_error!("could not reach the identity provider: {error}");
            return unavailable();
        }
    };

    match issuer.verify(token, &keys) {
        Ok(caller) => Ok(Access::Allowed(caller)),
        Err(reason) => {
            // The reason is for our logs only. The token itself is never logged.
            console_error!("token refused: {reason:?}");
            refuse()
        }
    }
}

fn issuer(env: &Env) -> Option<Issuer> {
    let domain = env.secret("AUTH0_DOMAIN").ok()?.to_string();
    let audience = env.secret("AUTH0_AUDIENCE").ok()?.to_string();
    Issuer::new(&domain, &audience)
}

async fn fetch_keys(issuer: &Issuer) -> Result<Option<KeySet>> {
    let mut init = RequestInit::new();
    init.with_method(Method::Get)
        .with_cf_properties(CfProperties {
            cache_everything: Some(true),
            // Only good answers are kept, so an outage is not remembered.
            cache_ttl_by_status: Some(HashMap::from([
                ("200-299".to_owned(), KEY_CACHE_SECONDS),
                ("300-599".to_owned(), -1),
            ])),
            ..CfProperties::default()
        });
    let request = Request::new_with_init(&issuer.key_set_url(), &init)?;
    let mut response = Fetch::Request(request).send().await?;
    if response.status_code() != 200 {
        return Ok(None);
    }
    Ok(KeySet::from_json(&response.bytes().await?).ok())
}

fn refuse() -> Result<Access> {
    let response = problem(401, "Sign in to continue")?;
    let headers = Headers::from_iter([
        ("Content-Type", "application/problem+json"),
        ("WWW-Authenticate", "Bearer"),
    ]);
    Ok(Access::Refused(response.with_headers(headers)))
}

fn unavailable() -> Result<Access> {
    problem(503, "Sign-in is not available right now").map(Access::Refused)
}

/// An error in the contract's RFC 9457 `Problem` format.
pub fn problem(status: u16, title: &str) -> Result<Response> {
    let body = serde_json::json!({ "title": title, "status": status });
    let headers = Headers::from_iter([("Content-Type", "application/problem+json")]);
    Ok(Response::from_json(&body)?
        .with_status(status)
        .with_headers(headers))
}

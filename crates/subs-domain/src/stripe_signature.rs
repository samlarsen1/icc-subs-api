//! Checks that a webhook really came from Stripe, before anything in it is trusted.
//!
//! Stripe signs `"{timestamp}.{raw body}"` with HMAC-SHA256 and sends
//! `Stripe-Signature: t=<unix seconds>,v1=<hex>[,v1=<hex>...]`. There can be several `v1`
//! values while a signing secret is being rotated.

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

/// How far the signed timestamp may be from now, in seconds. Limits replayed webhooks.
pub const TOLERANCE_SECONDS: u64 = 300;

/// Why a webhook was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureError {
    /// No signing secret is configured. Never accept webhooks in this state.
    MissingSecret,
    /// The header is missing its timestamp or has no usable `v1` signature.
    MalformedHeader,
    /// The timestamp is too old, or too far in the future.
    OutsideTolerance,
    /// No signature matches this body and secret.
    Mismatch,
}

/// Verifies a Stripe webhook. `body` must be the raw request bytes, not re-encoded JSON.
///
/// # Errors
///
/// Returns a [`SignatureError`] if the webhook must not be trusted.
pub fn verify(
    header: &str,
    body: &[u8],
    secret: &str,
    now_unix: i64,
) -> Result<(), SignatureError> {
    if secret.is_empty() {
        return Err(SignatureError::MissingSecret);
    }

    let mut timestamp = None;
    let mut signatures = Vec::new();
    for part in header.split(',') {
        match part.trim().split_once('=') {
            Some(("t", value)) => {
                if timestamp.replace(value).is_some() {
                    return Err(SignatureError::MalformedHeader);
                }
            }
            Some(("v1", value)) => signatures.extend(decode_hex(value)),
            _ => {} // other schemes are ignored, as Stripe advises
        }
    }
    let timestamp = timestamp.ok_or(SignatureError::MalformedHeader)?;
    let signed_at: i64 = timestamp
        .parse()
        .map_err(|_| SignatureError::MalformedHeader)?;
    if signatures.is_empty() {
        return Err(SignatureError::MalformedHeader);
    }
    if now_unix.abs_diff(signed_at) > TOLERANCE_SECONDS {
        return Err(SignatureError::OutsideTolerance);
    }

    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes())
        .map_err(|_| SignatureError::MissingSecret)?;
    mac.update(timestamp.as_bytes());
    mac.update(b".");
    mac.update(body);
    // verify_slice compares in constant time.
    if signatures
        .iter()
        .any(|s| mac.clone().verify_slice(s).is_ok())
    {
        Ok(())
    } else {
        Err(SignatureError::Mismatch)
    }
}

fn decode_hex(text: &str) -> Option<Vec<u8>> {
    let digits: Option<Vec<u8>> = text
        .chars()
        .map(|c| c.to_digit(16).and_then(|d| u8::try_from(d).ok()))
        .collect();
    let digits = digits?;
    if digits.is_empty() || digits.len() % 2 != 0 {
        return None;
    }
    Some(
        digits
            .as_chunks::<2>()
            .0
            .iter()
            .map(|[high, low]| high << 4 | low)
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "test-signing-secret";
    const BODY: &[u8] = br#"{"id":"evt_test","type":"checkout.session.completed"}"#;
    const NOW: i64 = 1_800_000_000;
    // Computed independently with Python's hmac module, not by the code under test.
    const GOOD: &str = "548399f45e4e1205a429e3d82d2bb0ef570fe53808f8e232dd119a58457033fb";

    fn header(t: i64, sig: &str) -> String {
        format!("t={t},v1={sig}")
    }

    #[test]
    fn accepts_a_genuine_webhook() {
        assert_eq!(verify(&header(NOW, GOOD), BODY, SECRET, NOW), Ok(()));
    }

    #[test]
    fn accepts_when_any_signature_matches_during_secret_rotation() {
        let h = format!("t={NOW},v1={},v0=ignored,v1={GOOD}", "00".repeat(32));
        assert_eq!(verify(&h, BODY, SECRET, NOW), Ok(()));
    }

    #[test]
    fn refuses_a_changed_body() {
        let result = verify(&header(NOW, GOOD), b"{}", SECRET, NOW);
        assert_eq!(result, Err(SignatureError::Mismatch));
    }

    #[test]
    fn refuses_the_wrong_secret() {
        let result = verify(&header(NOW, GOOD), BODY, "other-secret", NOW);
        assert_eq!(result, Err(SignatureError::Mismatch));
    }

    #[test]
    fn refuses_a_changed_timestamp() {
        let result = verify(&header(NOW + 1, GOOD), BODY, SECRET, NOW);
        assert_eq!(result, Err(SignatureError::Mismatch));
    }

    #[test]
    fn refuses_a_truncated_signature() {
        let result = verify(&header(NOW, &GOOD[..32]), BODY, SECRET, NOW);
        assert_eq!(result, Err(SignatureError::Mismatch));
    }

    #[test]
    fn enforces_the_time_window_in_both_directions() {
        let h = header(NOW, GOOD);
        assert_eq!(verify(&h, BODY, SECRET, NOW + 300), Ok(()));
        assert_eq!(
            verify(&h, BODY, SECRET, NOW + 301),
            Err(SignatureError::OutsideTolerance)
        );
        assert_eq!(
            verify(&h, BODY, SECRET, NOW - 301),
            Err(SignatureError::OutsideTolerance)
        );
    }

    #[test]
    fn refuses_malformed_headers() {
        let no_time = format!("v1={GOOD}");
        let two_times = format!("t={NOW},t={NOW},v1={GOOD}");
        let not_hex = header(NOW, "zz");
        let no_signature = format!("t={NOW}");
        let bad_time = format!("t=soon,v1={GOOD}");
        for h in ["", &no_time, &two_times, &not_hex, &no_signature, &bad_time] {
            assert_eq!(
                verify(h, BODY, SECRET, NOW),
                Err(SignatureError::MalformedHeader),
                "header: {h}"
            );
        }
    }

    #[test]
    fn refuses_everything_without_a_secret() {
        let result = verify(&header(NOW, GOOD), BODY, "", NOW);
        assert_eq!(result, Err(SignatureError::MissingSecret));
    }
}

//! Errors in the contract's RFC 9457 `Problem` format.

use worker::{Headers, Response, Result};

pub fn problem(status: u16, title: &str, detail: Option<&str>) -> Result<Response> {
    let mut body = serde_json::json!({ "title": title, "status": status });
    if let Some(detail) = detail {
        body["detail"] = detail.into();
    }
    let headers = Headers::from_iter([("Content-Type", "application/problem+json")]);
    if status == 401 {
        headers.set("WWW-Authenticate", "Bearer")?;
    }
    Ok(Response::from_json(&body)?
        .with_status(status)
        .with_headers(headers))
}

/// A refusal that says how many seconds to wait before trying again.
pub fn wait(status: u16, title: &str, seconds: i64) -> Result<Response> {
    let response = problem(status, title, None)?;
    let headers = response.headers().clone();
    headers.set("Retry-After", &seconds.to_string())?;
    Ok(response.with_headers(headers))
}

pub fn invalid(detail: &str) -> Result<Response> {
    problem(400, "The request was not valid", Some(detail))
}

pub fn forbidden() -> Result<Response> {
    problem(403, "You may not do this", None)
}

pub fn not_found() -> Result<Response> {
    problem(404, "Not found", None)
}

pub fn conflict(detail: &str) -> Result<Response> {
    problem(409, "This cannot be changed now", Some(detail))
}

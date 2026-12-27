//! Small helpers around D1.

use subs_domain::event::format_unix;
use worker::{D1Database, D1PreparedStatement, D1Type, Date, Error, Result};

/// A statement with its parameters bound, never spliced into the SQL.
pub fn bind(db: &D1Database, sql: &str, values: &[D1Type]) -> Result<D1PreparedStatement> {
    db.prepare(sql).bind_refs(values)
}

/// Text, or null.
pub fn optional(text: Option<&str>) -> D1Type<'_> {
    text.map_or(D1Type::Null, D1Type::Text)
}

/// A new random id, as 32 hex digits.
pub fn new_id() -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|error| Error::RustError(error.to_string()))?;
    Ok(format!("{:032x}", u128::from_be_bytes(bytes)))
}

/// The time now, as the database stores it.
pub fn now() -> Result<String> {
    format_unix(now_unix()?).ok_or_else(clock_error)
}

/// The time now, in seconds since 1970.
pub fn now_unix() -> Result<i64> {
    i64::try_from(Date::now().as_millis() / 1000).map_err(|_| clock_error())
}

fn clock_error() -> Error {
    Error::RustError("the clock is out of range".into())
}

/// An audit log entry. Run it in the same batch as the change it describes.
pub fn audit(
    db: &D1Database,
    actor_id: &str,
    action: &str,
    subject: &str,
    detail: Option<&str>,
) -> Result<D1PreparedStatement> {
    bind(
        db,
        "INSERT INTO audit_log (id, actor_id, action, subject, detail, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        &[
            D1Type::Text(&new_id()?),
            D1Type::Text(actor_id),
            D1Type::Text(action),
            D1Type::Text(subject),
            optional(detail),
            D1Type::Text(&now()?),
        ],
    )
}

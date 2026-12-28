//! Letting people in: the club code, and approval by a coach or admin.

use serde::{Deserialize, Serialize};
use serde_json::json;
use subs_domain::account::Role;
use subs_domain::club_code::{wait_seconds, ClubCode};
use subs_domain::event::format_unix;
use worker::{D1Database, D1Type, Error, Request, Response, Result, RouteContext};

use crate::accounts::Access;
use crate::problem::{forbidden, invalid, not_found, wait};
use crate::store::{audit, bind, new_id, now, now_unix};
use crate::Signed;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    code: String,
}

#[derive(Deserialize)]
struct Attempts {
    code_failures: u32,
    /// Seconds left to wait. Negative once it is over.
    left: Option<i64>,
}

const WRONG: &str = "That club code is not right";
const TOO_SOON: &str = "Please wait before trying another code";

/// The caller enters the club code. Wrong codes make them wait longer each time.
pub async fn join(mut req: Request, ctx: RouteContext<Signed>) -> Result<Response> {
    let Signed { account, db } = &ctx.data;
    if account.access == Access::Approved {
        return Response::from_json(account);
    }
    let Ok(entry) = serde_json::from_slice::<Entry>(&req.bytes().await?) else {
        return invalid("Enter the club code.");
    };
    // It cannot be right, so it tells a guesser nothing and is not held against anyone.
    let Some(code) = ClubCode::parse(&entry.code) else {
        return invalid("A club code has 8 letters and numbers, like K7PM-3QXD.");
    };

    let time = now()?;
    let attempts: Option<Attempts> = bind(
        db,
        "SELECT code_failures, unixepoch(code_wait_until) - unixepoch(?2) AS left
         FROM account WHERE id = ?1",
        &[D1Type::Text(&account.id), D1Type::Text(&time)],
    )?
    .first(None)
    .await?;
    let Some(Attempts {
        code_failures,
        left,
    }) = attempts
    else {
        return not_found();
    };
    if let Some(left) = left.filter(|left| *left > 0) {
        return wait(429, TOO_SOON, left);
    }

    // Count it as wrong before looking, so that guesses sent all at once cannot each be the
    // first: only one of them can move the count on from what it was.
    let failures = code_failures.saturating_add(1);
    let seconds = wait_seconds(failures);
    let until = format_unix(now_unix()? + seconds)
        .ok_or_else(|| Error::RustError("the clock is out of range".into()))?;
    let count = |number: u32| i32::try_from(number).unwrap_or(i32::MAX);
    let claimed: Option<String> = bind(
        db,
        "UPDATE account SET code_failures = ?2, code_wait_until = ?3
         WHERE id = ?1 AND code_failures = ?4 RETURNING id",
        &[
            D1Type::Text(&account.id),
            D1Type::Integer(count(failures)),
            D1Type::Text(&until),
            D1Type::Integer(count(code_failures)),
        ],
    )?
    .first(Some("id"))
    .await?;
    if claimed.is_none() {
        return wait(429, TOO_SOON, seconds);
    }

    let right: Option<String> = bind(
        db,
        "SELECT id FROM club_code WHERE active = 1 AND code = ?1",
        &[D1Type::Text(code.as_str())],
    )?
    .first(Some("id"))
    .await?;
    if right.is_none() {
        return wait(400, WRONG, seconds);
    }
    let approve = bind(
        db,
        "UPDATE account SET approved_at = ?2, code_failures = 0, code_wait_until = NULL
         WHERE id = ?1 AND approved_at IS NULL",
        &[D1Type::Text(&account.id), D1Type::Text(&time)],
    )?;
    let entry = audit(db, &account.id, "account.join_with_code", &account.id, None)?;
    db.batch(vec![approve, entry]).await?;
    let mut approved = account.clone();
    approved.access = Access::Approved;
    Response::from_json(&approved)
}

#[derive(Deserialize, Serialize)]
struct Waiting {
    id: String,
    #[serde(rename(serialize = "displayName"))]
    display_name: String,
    email: String,
    #[serde(rename(serialize = "createdAt"))]
    created_at: String,
}

/// Everyone waiting to be let in, longest wait first.
pub async fn waiting(_req: Request, ctx: RouteContext<Signed>) -> Result<Response> {
    if !ctx.data.account.approves_members() {
        return forbidden();
    }
    let accounts: Vec<Waiting> = ctx
        .data
        .db
        .prepare(
            "SELECT id, display_name, email, created_at FROM account
             WHERE approved_at IS NULL AND blocked_at IS NULL
               AND NOT EXISTS (SELECT 1 FROM account_role WHERE account_id = account.id)
             ORDER BY created_at, id",
        )
        .all()
        .await?
        .results()?;
    Response::from_json(&accounts)
}

pub async fn approve(_req: Request, ctx: RouteContext<Signed>) -> Result<Response> {
    let Signed { account, db } = &ctx.data;
    if !account.approves_members() {
        return forbidden();
    }
    let Some(id) = ctx.param("id") else {
        return not_found();
    };
    let approved: Option<String> = bind(
        db,
        "UPDATE account SET approved_at = ?2, approved_by = ?3,
                            code_failures = 0, code_wait_until = NULL
         WHERE id = ?1 AND approved_at IS NULL AND blocked_at IS NULL RETURNING id",
        &[
            D1Type::Text(id),
            D1Type::Text(&now()?),
            D1Type::Text(&account.id),
        ],
    )?
    .first(Some("id"))
    .await?;
    if approved.is_some() {
        audit(db, &account.id, "account.approve", id, None)?
            .run()
            .await?;
        return Ok(Response::empty()?.with_status(204));
    }
    // Two people approving at once is fine. Letting in someone an admin has blocked is not.
    let exists: Option<String> = bind(
        db,
        "SELECT id FROM account WHERE id = ?1 AND blocked_at IS NULL",
        &[D1Type::Text(id)],
    )?
    .first(Some("id"))
    .await?;
    match exists {
        Some(_) => Ok(Response::empty()?.with_status(204)),
        None => not_found(),
    }
}

#[derive(Deserialize)]
struct Current {
    code: String,
    created_at: String,
}

/// The active club code. Admins only, like changing it.
pub async fn code(_req: Request, ctx: RouteContext<Signed>) -> Result<Response> {
    if !ctx.data.account.is_admin() {
        return forbidden();
    }
    match current(&ctx.data.db).await? {
        Some(body) => Response::from_json(&body),
        None => not_found(),
    }
}

async fn current(db: &D1Database) -> Result<Option<serde_json::Value>> {
    let row: Option<Current> = db
        .prepare("SELECT code, created_at FROM club_code WHERE active = 1")
        .first(None)
        .await?;
    Ok(row.and_then(|row| {
        let code = ClubCode::parse(&row.code)?.display();
        Some(json!({ "code": code, "createdAt": row.created_at }))
    }))
}

const CANCEL: &str =
    "UPDATE club_code SET active = NULL, cancelled_at = ?1 WHERE active = 1 RETURNING id";

/// Makes a new code. The old one stops working at once.
pub async fn new_code(_req: Request, ctx: RouteContext<Signed>) -> Result<Response> {
    let Signed { account, db } = &ctx.data;
    if !account.is_admin() {
        return forbidden();
    }
    let code = loop {
        let mut bytes = [0u8; 8];
        getrandom::fill(&mut bytes).map_err(|error| Error::RustError(error.to_string()))?;
        if let Some(code) = ClubCode::from_random(bytes) {
            break code;
        }
    };
    let (id, time) = (new_id()?, now()?);
    let cancel = bind(db, CANCEL, &[D1Type::Text(&time)])?;
    let insert = bind(
        db,
        "INSERT INTO club_code (id, code, active, created_by, created_at)
         VALUES (?1, ?2, 1, ?3, ?4)",
        &[
            D1Type::Text(&id),
            D1Type::Text(code.as_str()),
            D1Type::Text(&account.id),
            D1Type::Text(&time),
        ],
    )?;
    // The log says that the code changed, never what it is.
    let entry = audit(db, &account.id, "club_code.create", &id, None)?;
    db.batch(vec![cancel, insert, entry]).await?;
    let body = json!({ "code": code.display(), "createdAt": time });
    Ok(Response::from_json(&body)?.with_status(201))
}

/// Stops the code working, without a new one. New members then need approval.
pub async fn cancel_code(_req: Request, ctx: RouteContext<Signed>) -> Result<Response> {
    let Signed { account, db } = &ctx.data;
    if !account.is_admin() {
        return forbidden();
    }
    let cancelled: Option<String> = bind(db, CANCEL, &[D1Type::Text(&now()?)])?
        .first(Some("id"))
        .await?;
    let Some(id) = cancelled else {
        return not_found();
    };
    audit(db, &account.id, "club_code.cancel", &id, None)?
        .run()
        .await?;
    Ok(Response::empty()?.with_status(204))
}

impl crate::accounts::Account {
    /// Coaches and admins let new members in. Treasurers do not.
    fn approves_members(&self) -> bool {
        self.roles.contains(&Role::Coach) || self.is_admin()
    }
}

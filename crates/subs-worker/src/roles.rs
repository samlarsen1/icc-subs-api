//! For admins: making someone a coach or treasurer.

use serde::Deserialize;
use subs_domain::account::Role;
use worker::{D1Type, Request, Response, Result, RouteContext};

use crate::blocking::is_blocked;
use crate::problem::{conflict, forbidden, invalid, not_found};
use crate::store::{audit, bind, now};
use crate::Signed;

/// Admins are named in a private setting instead, which would undo a change made here. It also
/// means a stolen admin account cannot make more.
const NOT_HERE: &str = "Only the coach and treasurer roles can be changed here.";

#[derive(Deserialize)]
struct Changed {
    #[serde(rename = "account_id")]
    _account_id: String,
}

/// The role in the path, if it is one that can be changed here.
fn changeable(ctx: &RouteContext<Signed>) -> Option<&'static str> {
    match ctx.param("role").and_then(|role| Role::parse(role))? {
        Role::Coach => Some("coach"),
        Role::Treasurer => Some("treasurer"),
        Role::Admin => None,
    }
}

/// Gives someone a role. If they are waiting to join, this lets them in as well.
pub async fn give(_req: Request, ctx: RouteContext<Signed>) -> Result<Response> {
    let Signed { account, db } = &ctx.data;
    if !account.is_admin() {
        return forbidden();
    }
    let Some(id) = ctx.param("id") else {
        return not_found();
    };
    let Some(role) = changeable(&ctx) else {
        return invalid(NOT_HERE);
    };
    match is_blocked(db, id).await? {
        None => return not_found(),
        Some(true) => return conflict("This account is blocked. Unblock it first."),
        Some(false) => {}
    }
    let time = now()?;
    // Without this, taking the role away later would send them back to the waiting list.
    let approve = bind(
        db,
        "UPDATE account SET approved_at = ?2, approved_by = ?3
         WHERE id = ?1 AND approved_at IS NULL",
        &[
            D1Type::Text(id),
            D1Type::Text(&time),
            D1Type::Text(&account.id),
        ],
    )?;
    let insert = bind(
        db,
        "INSERT INTO account_role (account_id, role, granted_by, granted_at)
         VALUES (?1, ?2, ?3, ?4) ON CONFLICT DO NOTHING RETURNING account_id",
        &[
            D1Type::Text(id),
            D1Type::Text(role),
            D1Type::Text(&account.id),
            D1Type::Text(&time),
        ],
    )?;
    let results = db.batch(vec![approve, insert]).await?;
    record(&ctx, &results, "role.grant", id, role).await
}

/// Takes a role away. They stay a member.
pub async fn remove(_req: Request, ctx: RouteContext<Signed>) -> Result<Response> {
    let Signed { account, db } = &ctx.data;
    if !account.is_admin() {
        return forbidden();
    }
    let Some(id) = ctx.param("id") else {
        return not_found();
    };
    let Some(role) = changeable(&ctx) else {
        return invalid(NOT_HERE);
    };
    if is_blocked(db, id).await?.is_none() {
        return not_found();
    }
    // Someone given a role before approval existed may never have been marked as approved.
    let approve = bind(
        db,
        "UPDATE account SET approved_at = ?2, approved_by = ?3
         WHERE id = ?1 AND approved_at IS NULL
           AND EXISTS (SELECT 1 FROM account_role WHERE account_id = ?1)",
        &[
            D1Type::Text(id),
            D1Type::Text(&now()?),
            D1Type::Text(&account.id),
        ],
    )?;
    let delete = bind(
        db,
        "DELETE FROM account_role WHERE account_id = ?1 AND role = ?2 RETURNING account_id",
        &[D1Type::Text(id), D1Type::Text(role)],
    )?;
    let results = db.batch(vec![approve, delete]).await?;
    record(&ctx, &results, "role.remove", id, role).await
}

/// Writes to the audit log, unless the role was already as asked.
async fn record(
    ctx: &RouteContext<Signed>,
    results: &[worker::D1Result],
    action: &str,
    id: &str,
    role: &str,
) -> Result<Response> {
    let changed: Vec<Changed> = match results.last() {
        Some(result) => result.results()?,
        None => Vec::new(),
    };
    if !changed.is_empty() {
        audit(&ctx.data.db, &ctx.data.account.id, action, id, Some(role))?
            .run()
            .await?;
    }
    Ok(Response::empty()?.with_status(204))
}

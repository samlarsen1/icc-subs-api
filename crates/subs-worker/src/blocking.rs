//! For admins: everyone who has an account, and blocking the ones that should not.

use serde::Deserialize;
use serde_json::{json, Value};
use subs_domain::account::Role;
use worker::{console_error, D1Database, D1Type, Request, Response, Result, RouteContext};

use crate::checkouts::close_for_account;
use crate::problem::{conflict, forbidden, not_found};
use crate::store::{audit, bind, now};
use crate::Signed;

#[derive(Deserialize)]
struct Member {
    id: String,
    display_name: String,
    email: String,
    created_at: String,
    approved_at: Option<String>,
    blocked_at: Option<String>,
    roles: Option<String>,
    children: u32,
    payments: u32,
}

impl Member {
    fn into_json(self) -> Value {
        let roles = Role::parse_list(self.roles.as_deref());
        let access = if self.blocked_at.is_some() {
            "blocked"
        } else if self.approved_at.is_some() || !roles.is_empty() {
            "approved"
        } else {
            "waiting"
        };
        json!({
            "id": self.id,
            "displayName": self.display_name,
            "email": self.email,
            "createdAt": self.created_at,
            "access": access,
            "roles": roles,
            "children": self.children,
            "payments": self.payments,
        })
    }
}

/// Every account, newest first. Payments are those for their children, and any they made online.
pub async fn list(_req: Request, ctx: RouteContext<Signed>) -> Result<Response> {
    if !ctx.data.account.is_admin() {
        return forbidden();
    }
    let members: Vec<Member> = ctx
        .data
        .db
        .prepare(
            "SELECT id, display_name, email, created_at, approved_at, blocked_at,
                    (SELECT group_concat(role) FROM account_role
                     WHERE account_id = account.id) AS roles,
                    (SELECT count(*) FROM guardianship
                     WHERE account_id = account.id) AS children,
                    (SELECT count(*) FROM payment
                     WHERE person_id IN (SELECT person_id FROM guardianship
                                         WHERE account_id = account.id)
                        OR stripe_session_id IN (SELECT stripe_session_id FROM checkout
                                                 WHERE account_id = account.id)) AS payments
             FROM account ORDER BY created_at DESC, id",
        )
        .all()
        .await?
        .results()?;
    let members: Vec<Value> = members.into_iter().map(Member::into_json).collect();
    Response::from_json(&members)
}

/// Stops an account working at once, on every device.
pub async fn block(_req: Request, ctx: RouteContext<Signed>) -> Result<Response> {
    let Signed { account, db } = &ctx.data;
    if !account.is_admin() {
        return forbidden();
    }
    let Some(id) = ctx.param("id") else {
        return not_found();
    };
    if *id == account.id {
        return conflict("You cannot block yourself.");
    }
    // The admin doing this must still be in, so two admins who block each other at the same
    // moment cannot leave the club with none.
    let blocked: Option<String> = bind(
        db,
        "UPDATE account SET blocked_at = ?2, blocked_by = ?3
         WHERE id = ?1 AND blocked_at IS NULL
           AND EXISTS (SELECT 1 FROM account WHERE id = ?3 AND blocked_at IS NULL)
         RETURNING id",
        &[
            D1Type::Text(id),
            D1Type::Text(&now()?),
            D1Type::Text(&account.id),
        ],
    )?
    .first(Some("id"))
    .await?;
    if blocked.is_none() {
        return already(&ctx, id, true).await;
    }
    audit(db, &account.id, "account.block", id, None)?
        .run()
        .await?;
    // They are blocked whatever Stripe says. A page we cannot close soon expires by itself.
    if let Err(error) = close_for_account(db, &ctx.env, id).await {
        console_error!("could not close a blocked account's payment pages: {error}");
    }
    Ok(Response::empty()?.with_status(204))
}

/// Lets a blocked account work again, as it did before.
pub async fn unblock(_req: Request, ctx: RouteContext<Signed>) -> Result<Response> {
    let Signed { account, db } = &ctx.data;
    if !account.is_admin() {
        return forbidden();
    }
    let Some(id) = ctx.param("id") else {
        return not_found();
    };
    let unblocked: Option<String> = bind(
        db,
        "UPDATE account SET blocked_at = NULL, blocked_by = NULL
         WHERE id = ?1 AND blocked_at IS NOT NULL RETURNING id",
        &[D1Type::Text(id)],
    )?
    .first(Some("id"))
    .await?;
    if unblocked.is_none() {
        return already(&ctx, id, false).await;
    }
    audit(db, &account.id, "account.unblock", id, None)?
        .run()
        .await?;
    Ok(Response::empty()?.with_status(204))
}

/// Whether an account is blocked. `None` if there is no such account.
pub async fn is_blocked(db: &D1Database, id: &str) -> Result<Option<bool>> {
    let blocked: Option<u32> = bind(
        db,
        "SELECT blocked_at IS NOT NULL AS blocked FROM account WHERE id = ?1",
        &[D1Type::Text(id)],
    )?
    .first(Some("blocked"))
    .await?;
    Ok(blocked.map(|blocked| blocked == 1))
}

/// The answer when nothing changed: fine if the account is already as asked.
async fn already(ctx: &RouteContext<Signed>, id: &str, blocked: bool) -> Result<Response> {
    match is_blocked(&ctx.data.db, id).await? {
        None => not_found(),
        Some(state) if state == blocked => Ok(Response::empty()?.with_status(204)),
        Some(_) => forbidden(),
    }
}

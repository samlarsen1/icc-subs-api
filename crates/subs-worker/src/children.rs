//! The caller's children. Every query is limited to children the caller is a guardian of, and
//! anyone else's child is "not found", so ids reveal nothing.

use serde::{Deserialize, Serialize};
use subs_domain::child::{ChildDetails, ChildRequest};
use worker::{D1Type, Request, Response, Result, RouteContext};

use crate::checkouts::{close_open, GOING_THROUGH};
use crate::problem::{conflict, invalid, not_found};
use crate::store::{audit, bind, new_id, now};
use crate::Signed;

/// The contract's `Person`, read straight from the database.
#[derive(Deserialize, Serialize)]
struct Child {
    id: String,
    #[serde(rename(serialize = "firstName"))]
    first_name: String,
    #[serde(rename(serialize = "lastName"))]
    last_name: String,
    #[serde(rename(serialize = "ageGroup"))]
    age_group: String,
}

pub async fn list(_req: Request, ctx: RouteContext<Signed>) -> Result<Response> {
    let children = bind(
        &ctx.data.db,
        "SELECT person.id, first_name, last_name, age_group
         FROM person JOIN guardianship ON guardianship.person_id = person.id
         WHERE guardianship.account_id = ?1 AND age_group IS NOT NULL
         ORDER BY person.created_at, person.id",
        &[D1Type::Text(&ctx.data.account.id)],
    )?
    .all()
    .await?
    .results::<Child>()?;
    Response::from_json(&children)
}

pub async fn add(mut req: Request, ctx: RouteContext<Signed>) -> Result<Response> {
    let details = match read(&mut req).await? {
        Ok(details) => details,
        Err(message) => return invalid(message),
    };
    let Signed { account, db } = &ctx.data;
    let (id, created_at) = (new_id()?, now()?);
    let person = bind(
        db,
        "INSERT INTO person (id, first_name, last_name, age_group, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        &[
            D1Type::Text(&id),
            D1Type::Text(&details.first_name),
            D1Type::Text(&details.last_name),
            D1Type::Text(details.age_group.as_str()),
            D1Type::Text(&created_at),
        ],
    )?;
    let guardian = bind(
        db,
        "INSERT INTO guardianship (account_id, person_id, created_at) VALUES (?1, ?2, ?3)",
        &[
            D1Type::Text(&account.id),
            D1Type::Text(&id),
            D1Type::Text(&created_at),
        ],
    )?;
    // The audit log is kept for good, so it never holds a child's name.
    let entry = audit(db, &account.id, "child.create", &id, None)?;
    db.batch(vec![person, guardian, entry]).await?;
    Ok(Response::from_json(&into_child(id, details))?.with_status(201))
}

pub async fn update(mut req: Request, ctx: RouteContext<Signed>) -> Result<Response> {
    let details = match read(&mut req).await? {
        Ok(details) => details,
        Err(message) => return invalid(message),
    };
    let Some(child) = find(&ctx).await? else {
        return not_found();
    };
    let Signed { account, db } = &ctx.data;
    let change = bind(
        db,
        "UPDATE person SET first_name = ?2, last_name = ?3, age_group = ?4 WHERE id = ?1",
        &[
            D1Type::Text(&child.id),
            D1Type::Text(&details.first_name),
            D1Type::Text(&details.last_name),
            D1Type::Text(details.age_group.as_str()),
        ],
    )?;
    let entry = audit(db, &account.id, "child.update", &child.id, None)?;
    db.batch(vec![change, entry]).await?;
    Response::from_json(&into_child(child.id, details))
}

pub async fn delete(_req: Request, ctx: RouteContext<Signed>) -> Result<Response> {
    let Some(child) = find(&ctx).await? else {
        return not_found();
    };
    if child.in_ledger != 0 {
        return conflict("This child has payments or charges, so they cannot be deleted.");
    }
    let Signed { account, db } = &ctx.data;
    if !close_open(db, &ctx.env, None, &[&child.id]).await? {
        return conflict(GOING_THROUGH);
    }
    // If a payment arrives in between, the database's foreign keys refuse the whole batch.
    let id = [D1Type::Text(&child.id)];
    let checkouts = bind(db, "DELETE FROM checkout_person WHERE person_id = ?1", &id)?;
    let guardians = bind(db, "DELETE FROM guardianship WHERE person_id = ?1", &id)?;
    let person = bind(db, "DELETE FROM person WHERE id = ?1", &id)?;
    let entry = audit(db, &account.id, "child.delete", &child.id, None)?;
    db.batch(vec![checkouts, guardians, person, entry]).await?;
    Ok(Response::empty()?.with_status(204))
}

#[derive(Deserialize)]
struct Existing {
    id: String,
    in_ledger: i64,
}

/// The child in the path, only if the caller is their guardian.
async fn find(ctx: &RouteContext<Signed>) -> Result<Option<Existing>> {
    let Some(id) = ctx.param("id") else {
        return Ok(None);
    };
    bind(
        &ctx.data.db,
        "SELECT person.id,
                EXISTS (SELECT 1 FROM payment WHERE person_id = person.id)
                OR EXISTS (SELECT 1 FROM charge WHERE person_id = person.id) AS in_ledger
         FROM person JOIN guardianship ON guardianship.person_id = person.id
         WHERE person.id = ?1 AND guardianship.account_id = ?2 AND age_group IS NOT NULL",
        &[D1Type::Text(id), D1Type::Text(&ctx.data.account.id)],
    )?
    .first(None)
    .await
}

async fn read(req: &mut Request) -> Result<std::result::Result<ChildDetails, &'static str>> {
    let body = req.bytes().await?;
    Ok(serde_json::from_slice::<ChildRequest>(&body)
        .map_err(|_| "The child's details are not in the right format.")
        .and_then(ChildRequest::check))
}

fn into_child(id: String, details: ChildDetails) -> Child {
    Child {
        id,
        first_name: details.first_name,
        last_name: details.last_name,
        age_group: details.age_group.as_str().to_owned(),
    }
}

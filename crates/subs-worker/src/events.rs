//! Training sessions: listing them, and the changes admins may make.

use serde::{Deserialize, Serialize};
use subs_domain::event::{EventDetails, EventRequest, Status};
use worker::{D1Database, D1Type, Request, Response, Result, RouteContext};

use crate::checkouts::{close_open, GOING_THROUGH};
use crate::problem::{conflict, forbidden, invalid, not_found};
use crate::store::{audit, bind, new_id, now, optional};
use crate::Signed;

/// The contract's `Event`, read straight from the database.
#[derive(Deserialize, Serialize)]
struct Event {
    id: String,
    kind: String,
    title: String,
    #[serde(rename(serialize = "startsAt"))]
    starts_at: String,
    #[serde(rename(serialize = "endsAt"), skip_serializing_if = "Option::is_none")]
    ends_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    venue: Option<String>,
    #[serde(rename(serialize = "pricePence"))]
    price_pence: i64,
    status: String,
}

const COLUMNS: &str = "id, kind, title, starts_at, ends_at, venue, price_pence, status";

pub async fn list(req: Request, ctx: RouteContext<Signed>) -> Result<Response> {
    let url = req.url()?;
    let scope = url
        .query_pairs()
        .find_map(|(name, value)| (name == "scope").then_some(value));
    let db = &ctx.data.db;
    let statement = match scope.as_deref() {
        None | Some("upcoming") => bind(
            db,
            &format!(
                "SELECT {COLUMNS} FROM event
                 WHERE status = 'published' AND coalesce(ends_at, starts_at) >= ?1
                 ORDER BY starts_at, title"
            ),
            &[D1Type::Text(&now()?)],
        )?,
        Some("all") if ctx.data.account.is_admin() => db.prepare(format!(
            "SELECT {COLUMNS} FROM event ORDER BY starts_at, title"
        )),
        Some("all") => return forbidden(),
        Some(_) => return invalid("The scope must be upcoming or all."),
    };
    Response::from_json(&statement.all().await?.results::<Event>()?)
}

pub async fn create(mut req: Request, ctx: RouteContext<Signed>) -> Result<Response> {
    if !ctx.data.account.is_admin() {
        return forbidden();
    }
    let details = match read(&mut req).await? {
        Ok(details) => details,
        Err(message) => return invalid(message),
    };
    let Signed { account, db } = &ctx.data;
    let id = new_id()?;
    let insert = bind(
        db,
        "INSERT INTO event (id, kind, title, starts_at, ends_at, venue, price_pence, status,
                            created_by, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        &[
            D1Type::Text(&id),
            D1Type::Text(details.kind.as_str()),
            D1Type::Text(&details.title),
            D1Type::Text(&details.starts_at),
            optional(details.ends_at.as_deref()),
            optional(details.venue.as_deref()),
            D1Type::Integer(details.price_pence),
            D1Type::Text(details.status.as_str()),
            D1Type::Text(&account.id),
            D1Type::Text(&now()?),
        ],
    )?;
    let detail = serde_json::to_string(&details)?;
    let entry = audit(db, &account.id, "event.create", &id, Some(&detail))?;
    db.batch(vec![insert, entry]).await?;
    Ok(Response::from_json(&into_event(id, details))?.with_status(201))
}

pub async fn update(mut req: Request, ctx: RouteContext<Signed>) -> Result<Response> {
    if !ctx.data.account.is_admin() {
        return forbidden();
    }
    let details = match read(&mut req).await? {
        Ok(details) => details,
        Err(message) => return invalid(message),
    };
    let Signed { account, db } = &ctx.data;
    let Some(event) = find(&ctx).await? else {
        return not_found();
    };
    if details.status == Status::Draft && event.charged != 0 {
        return conflict("Someone has been charged for this session, so it must stay published.");
    }
    if details.status == Status::Draft && !close_open(db, &ctx.env, Some(&event.id), &[]).await? {
        return conflict(GOING_THROUGH);
    }
    let change = bind(
        db,
        "UPDATE event SET kind = ?2, title = ?3, starts_at = ?4, ends_at = ?5, venue = ?6,
                          price_pence = ?7, status = ?8
         WHERE id = ?1",
        &[
            D1Type::Text(&event.id),
            D1Type::Text(details.kind.as_str()),
            D1Type::Text(&details.title),
            D1Type::Text(&details.starts_at),
            optional(details.ends_at.as_deref()),
            optional(details.venue.as_deref()),
            D1Type::Integer(details.price_pence),
            D1Type::Text(details.status.as_str()),
        ],
    )?;
    let detail = serde_json::to_string(&details)?;
    let entry = audit(db, &account.id, "event.update", &event.id, Some(&detail))?;
    db.batch(vec![change, entry]).await?;
    Response::from_json(&into_event(event.id, details))
}

pub async fn delete(_req: Request, ctx: RouteContext<Signed>) -> Result<Response> {
    if !ctx.data.account.is_admin() {
        return forbidden();
    }
    let Signed { account, db } = &ctx.data;
    let Some(event) = find(&ctx).await? else {
        return not_found();
    };
    if event.charged != 0 {
        return conflict("Someone has been charged for this session, so it cannot be deleted.");
    }
    if !close_open(db, &ctx.env, Some(&event.id), &[]).await? {
        return conflict(GOING_THROUGH);
    }
    // If a charge arrives in between, the database's foreign key refuses the whole batch.
    let id = [D1Type::Text(&event.id)];
    let people = bind(
        db,
        "DELETE FROM checkout_person
         WHERE checkout_id IN (SELECT id FROM checkout WHERE event_id = ?1)",
        &id,
    )?;
    let checkouts = bind(db, "DELETE FROM checkout WHERE event_id = ?1", &id)?;
    let delete = bind(db, "DELETE FROM event WHERE id = ?1", &id)?;
    let entry = audit(
        db,
        &account.id,
        "event.delete",
        &event.id,
        Some(&event.title),
    )?;
    db.batch(vec![people, checkouts, delete, entry]).await?;
    Ok(Response::empty()?.with_status(204))
}

#[derive(Deserialize)]
struct Existing {
    id: String,
    title: String,
    charged: i64,
}

/// The training session in the path. Matches come from Play-Cricket, so they are not found.
async fn find(ctx: &RouteContext<Signed>) -> Result<Option<Existing>> {
    let Some(id) = ctx.param("id") else {
        return Ok(None);
    };
    let db: &D1Database = &ctx.data.db;
    bind(
        db,
        "SELECT id, title, EXISTS (SELECT 1 FROM charge WHERE event_id = event.id) AS charged
         FROM event WHERE id = ?1 AND kind <> 'match'",
        &[D1Type::Text(id)],
    )?
    .first(None)
    .await
}

async fn read(req: &mut Request) -> Result<std::result::Result<EventDetails, &'static str>> {
    let body = req.bytes().await?;
    Ok(serde_json::from_slice::<EventRequest>(&body)
        .map_err(|_| "The session details are not in the right format.")
        .and_then(EventRequest::check))
}

fn into_event(id: String, details: EventDetails) -> Event {
    Event {
        id,
        kind: details.kind.as_str().to_owned(),
        title: details.title,
        starts_at: details.starts_at,
        ends_at: details.ends_at,
        venue: details.venue,
        price_pence: details.price_pence.into(),
        status: details.status.as_str().to_owned(),
    }
}

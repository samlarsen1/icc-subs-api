//! Who has paid: a member's own history, the coach's paid list, and cash.

use serde::Deserialize;
use serde_json::{json, Value};
use worker::{D1Type, Request, Response, Result, RouteContext};

use crate::checkouts::{close_open, GOING_THROUGH};
use crate::problem::{conflict, forbidden, invalid, not_found};
use crate::store::{audit, bind, new_id, now};
use crate::Signed;

#[derive(Deserialize)]
struct Payment {
    id: String,
    amount_pence: i64,
    method: String,
    created_at: String,
    recorded_by: Option<String>,
    person_id: String,
    first_name: String,
    last_name: String,
    age_group: Option<String>,
    event_id: String,
    kind: String,
    title: String,
    starts_at: String,
    ends_at: Option<String>,
    venue: Option<String>,
    price_pence: i64,
    status: String,
}

pub async fn mine(_req: Request, ctx: RouteContext<Signed>) -> Result<Response> {
    let payments: Vec<Payment> = bind(
        &ctx.data.db,
        "SELECT payment.id, payment.amount_pence, payment.method, payment.created_at,
                recorder.display_name AS recorded_by,
                person.id AS person_id, first_name, last_name, age_group,
                event.id AS event_id, kind, title, starts_at, ends_at, venue, price_pence,
                event.status
         FROM payment
         JOIN person ON person.id = payment.person_id
         LEFT JOIN charge ON charge.id = payment.charge_id
         LEFT JOIN checkout ON checkout.stripe_session_id = payment.stripe_session_id
         JOIN event ON event.id = coalesce(charge.event_id, checkout.event_id)
         LEFT JOIN account AS recorder ON recorder.id = payment.recorded_by
         WHERE person.account_id = ?1
            OR person.id IN (SELECT person_id FROM guardianship WHERE account_id = ?1)
         ORDER BY payment.created_at DESC, payment.id",
        &[D1Type::Text(&ctx.data.account.id)],
    )?
    .all()
    .await?
    .results()?;
    let records: Vec<Value> = payments
        .into_iter()
        .map(|row| {
            tidy(json!({
                "id": row.id,
                "person": person(row.person_id, row.first_name, row.last_name, row.age_group),
                "event": tidy(json!({
                    "id": row.event_id,
                    "kind": row.kind,
                    "title": row.title,
                    "startsAt": row.starts_at,
                    "endsAt": row.ends_at,
                    "venue": row.venue,
                    "pricePence": row.price_pence,
                    "status": row.status,
                })),
                "amountPence": row.amount_pence,
                "method": row.method,
                "paidAt": row.created_at,
                "recordedBy": row.recorded_by,
            }))
        })
        .collect();
    Response::from_json(&records)
}

#[derive(Deserialize)]
struct Standing {
    id: String,
    first_name: String,
    last_name: String,
    age_group: Option<String>,
    method: Option<String>,
    recorded_by: Option<String>,
}

impl Standing {
    fn into_json(self) -> Value {
        let status = match self.method.as_deref() {
            Some("card") => "paid_card",
            Some("bank") => "paid_bank",
            Some(_) => "paid_cash",
            None => "unpaid",
        };
        tidy(json!({
            "person": person(self.id, self.first_name, self.last_name, self.age_group),
            "status": status,
            "recordedBy": self.recorded_by,
        }))
    }
}

/// Everyone who belongs on an event's list, and how they paid. `?1` is the event. Children whose
/// every parent is blocked are left off, unless they have paid.
const STANDING: &str = "SELECT person.id, first_name, last_name, age_group, payment.method,
        recorder.display_name AS recorded_by
     FROM event
     JOIN person
     LEFT JOIN charge ON charge.event_id = event.id AND charge.person_id = person.id
     LEFT JOIN payment ON payment.charge_id = charge.id
     LEFT JOIN account AS recorder ON recorder.id = payment.recorded_by
     WHERE event.id = ?1
       AND (payment.id IS NOT NULL
            OR (event.kind = 'junior_training' AND person.age_group IS NOT NULL
                AND person.id NOT IN (
                  SELECT person_id FROM guardianship JOIN account ON account.id = account_id
                  GROUP BY person_id HAVING count(*) = count(blocked_at))))";

pub async fn for_event(_req: Request, ctx: RouteContext<Signed>) -> Result<Response> {
    if !ctx.data.account.sees_payments() {
        return forbidden();
    }
    let Some(event_id) = event(&ctx).await? else {
        return not_found();
    };
    let standings: Vec<Standing> = bind(
        &ctx.data.db,
        &format!("{STANDING} ORDER BY last_name, first_name, person.id"),
        &[D1Type::Text(&event_id)],
    )?
    .all()
    .await?
    .results()?;
    let rows: Vec<Value> = standings.into_iter().map(Standing::into_json).collect();
    Response::from_json(&rows)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CashPayment {
    person_id: String,
}

pub async fn mark_cash(mut req: Request, ctx: RouteContext<Signed>) -> Result<Response> {
    if !ctx.data.account.sees_payments() {
        return forbidden();
    }
    let Ok(cash) = serde_json::from_slice::<CashPayment>(&req.bytes().await?) else {
        return invalid("Say who paid.");
    };
    let Signed { account, db } = &ctx.data;
    let Some(event_id) = event(&ctx).await? else {
        return not_found();
    };
    let one = format!("{STANDING} AND person.id = ?2");
    let ids = [D1Type::Text(&event_id), D1Type::Text(&cash.person_id)];
    let before: Option<Standing> = bind(db, &one, &ids)?.first(None).await?;
    match before {
        None => return not_found(),
        Some(standing) if standing.method.is_some() => {
            return conflict("This person has already paid for this session.");
        }
        Some(_) => {}
    }
    // Otherwise they could still pay on Stripe's page as well.
    if !close_open(db, &ctx.env, Some(&event_id), &[&cash.person_id]).await? {
        return conflict(GOING_THROUGH);
    }

    let created_at = now()?;
    let charge = bind(
        db,
        "INSERT INTO charge (id, person_id, event_id, amount_pence, created_at)
         SELECT ?1, ?2, id, price_pence, ?4 FROM event WHERE id = ?3
         ON CONFLICT DO NOTHING",
        &[
            D1Type::Text(&new_id()?),
            D1Type::Text(&cash.person_id),
            D1Type::Text(&event_id),
            D1Type::Text(&created_at),
        ],
    )?;
    // A charge can only be paid once, so two coaches marking it together cannot both succeed.
    let payment = bind(
        db,
        "INSERT INTO payment
           (id, person_id, charge_id, amount_pence, method, recorded_by, created_at)
         SELECT ?1, person_id, id, amount_pence, 'cash', ?4, ?5
         FROM charge WHERE person_id = ?2 AND event_id = ?3",
        &[
            D1Type::Text(&new_id()?),
            D1Type::Text(&cash.person_id),
            D1Type::Text(&event_id),
            D1Type::Text(&account.id),
            D1Type::Text(&created_at),
        ],
    )?;
    let entry = audit(
        db,
        &account.id,
        "payment.cash",
        &cash.person_id,
        Some(&event_id),
    )?;
    db.batch(vec![charge, payment, entry]).await?;

    let after: Option<Standing> = bind(db, &one, &ids)?.first(None).await?;
    match after {
        Some(standing) => Ok(Response::from_json(&standing.into_json())?.with_status(201)),
        None => not_found(),
    }
}

/// The published event in the path.
async fn event(ctx: &RouteContext<Signed>) -> Result<Option<String>> {
    let Some(id) = ctx.param("id") else {
        return Ok(None);
    };
    bind(
        &ctx.data.db,
        "SELECT id FROM event WHERE id = ?1 AND status = 'published'",
        &[D1Type::Text(id)],
    )?
    .first(Some("id"))
    .await
}

/// The contract's `Person`.
fn person(id: String, first: String, last: String, age_group: Option<String>) -> Value {
    tidy(json!({ "id": id, "firstName": first, "lastName": last, "ageGroup": age_group }))
}

/// The contract leaves out fields that have no value.
fn tidy(mut value: Value) -> Value {
    if let Value::Object(fields) = &mut value {
        fields.retain(|_, field| !field.is_null());
    }
    value
}

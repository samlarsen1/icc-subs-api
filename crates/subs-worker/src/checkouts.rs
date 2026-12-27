//! Paying by card: starting a checkout, and recording the payment when Stripe confirms it.

use serde::Deserialize;
use serde_json::json;
use subs_domain::checkout::{CheckoutRequest, NewCheckout, News, Webhook, LIFETIME_SECONDS};
use subs_domain::event::format_unix;
use subs_domain::stripe_signature::verify;
use worker::{
    console_error, D1Database, D1PreparedStatement, D1Type, Env, Error, Request, Response, Result,
    RouteContext,
};

use crate::problem::{conflict, forbidden, invalid, not_found, problem};
use crate::store::{bind, new_id, now, now_unix};
use crate::stripe::{mode, Stripe};
use crate::Signed;

#[derive(Deserialize)]
struct Event {
    title: String,
    price_pence: i64,
}

#[derive(Deserialize)]
struct Count {
    n: usize,
}

pub async fn start(mut req: Request, ctx: RouteContext<Signed>) -> Result<Response> {
    let Ok(request) = serde_json::from_slice::<CheckoutRequest>(&req.bytes().await?) else {
        return invalid("The request is not in the right format.");
    };
    let people = match request.people() {
        Ok(people) => people,
        Err(message) => return invalid(message),
    };
    let Signed { account, db } = &ctx.data;

    let event: Option<Event> = bind(
        db,
        "SELECT title, price_pence FROM event
         WHERE id = ?1 AND status = 'published' AND coalesce(ends_at, starts_at) >= ?2",
        &[D1Type::Text(&request.event_id), D1Type::Text(&now()?)],
    )?
    .first(None)
    .await?;
    let Some(event) = event else {
        return not_found();
    };
    if count_own(db, &account.id, &people).await? != people.len() {
        return forbidden();
    }
    if count_paid(db, &request.event_id, &people).await? != 0 {
        return conflict("Someone you chose has already paid for this session.");
    }

    let (Some(stripe), Ok(app_url)) = (Stripe::new(&ctx.env), ctx.env.var("APP_URL")) else {
        return unavailable();
    };
    let app_url = app_url.to_string();
    // An earlier page for the same people must not be payable as well as this one.
    if !close_open(db, &ctx.env, Some(&request.event_id), &people).await? {
        return conflict(GOING_THROUGH);
    }

    let id = new_id()?;
    let expires_at = now_unix()? + LIFETIME_SECONDS;
    let checkout = NewCheckout {
        id: &id,
        event_id: &request.event_id,
        title: &event.title,
        amount_pence: event.price_pence,
        people: people.len(),
        payer_email: &account.email,
        app_url: &app_url,
        expires_at,
    };
    let total_pence = match checkout.total_pence() {
        Ok(total) => total,
        Err(message) => return invalid(message),
    };
    save(db, &account.id, &checkout, &people).await?;

    let created = match stripe.create(&checkout).await {
        Ok(created) => created,
        Err(error) => {
            console_error!("could not reach Stripe: {error}");
            None
        }
    };
    let Some(created) = created else {
        set_expired(db, &id)?.run().await?;
        return unavailable();
    };
    bind(
        db,
        "UPDATE checkout SET stripe_session_id = ?2 WHERE id = ?1",
        &[D1Type::Text(&id), D1Type::Text(&created.id)],
    )?
    .run()
    .await?;
    let body = json!({ "id": id, "url": created.url, "totalPence": total_pence });
    Ok(Response::from_json(&body)?.with_status(201))
}

pub const GOING_THROUGH: &str =
    "A card payment is already going through. Wait a minute, then check again.";

fn unavailable() -> Result<Response> {
    problem(503, "Card payments are not available right now", None)
}

/// How many of these people are the caller's children.
async fn count_own(db: &D1Database, account_id: &str, people: &[&str]) -> Result<usize> {
    let sql = format!(
        "SELECT count(*) AS n FROM guardianship WHERE account_id = ?1 AND person_id IN ({})",
        placeholders(2, people.len())
    );
    count(db, &sql, account_id, people).await
}

async fn count_paid(db: &D1Database, event_id: &str, people: &[&str]) -> Result<usize> {
    let sql = format!(
        "SELECT count(*) AS n FROM charge JOIN payment ON payment.charge_id = charge.id
         WHERE charge.event_id = ?1 AND charge.person_id IN ({})",
        placeholders(2, people.len())
    );
    count(db, &sql, event_id, people).await
}

async fn count(db: &D1Database, sql: &str, first: &str, people: &[&str]) -> Result<usize> {
    let mut values = vec![D1Type::Text(first)];
    values.extend(people.iter().map(|person| D1Type::Text(person)));
    let row: Option<Count> = bind(db, sql, &values)?.first(None).await?;
    Ok(row.map_or(0, |row| row.n))
}

/// Numbered placeholders, such as `?2, ?3`.
fn placeholders(first: usize, count: usize) -> String {
    let numbers: Vec<String> = (first..first + count).map(|n| format!("?{n}")).collect();
    numbers.join(", ")
}

async fn save(
    db: &D1Database,
    account_id: &str,
    checkout: &NewCheckout<'_>,
    people: &[&str],
) -> Result<()> {
    let amount = i32::try_from(checkout.amount_pence)
        .map_err(|_| Error::RustError("the price is out of range".into()))?;
    let expires_at = format_unix(checkout.expires_at)
        .ok_or_else(|| Error::RustError("the clock is out of range".into()))?;
    let mut statements = vec![bind(
        db,
        "INSERT INTO checkout
           (id, account_id, event_id, amount_pence, status, created_at, expires_at)
         VALUES (?1, ?2, ?3, ?4, 'open', ?5, ?6)",
        &[
            D1Type::Text(checkout.id),
            D1Type::Text(account_id),
            D1Type::Text(checkout.event_id),
            D1Type::Integer(amount),
            D1Type::Text(&now()?),
            D1Type::Text(&expires_at),
        ],
    )?];
    for person in people {
        statements.push(bind(
            db,
            "INSERT INTO checkout_person (checkout_id, person_id) VALUES (?1, ?2)",
            &[D1Type::Text(checkout.id), D1Type::Text(person)],
        )?);
    }
    db.batch(statements).await?;
    Ok(())
}

fn set_expired(db: &D1Database, id: &str) -> Result<D1PreparedStatement> {
    bind(
        db,
        "UPDATE checkout SET status = 'expired' WHERE id = ?1 AND status = 'open'",
        &[D1Type::Text(id)],
    )
}

#[derive(Deserialize)]
struct Open {
    id: String,
    stripe_session_id: Option<String>,
}

/// Closes any payment page still open for an event, for these people, or both. No people means
/// everyone. False if one of them has just been paid, so its webhook is on the way.
pub async fn close_open(
    db: &D1Database,
    env: &Env,
    event_id: Option<&str>,
    people: &[&str],
) -> Result<bool> {
    let mut sql = "SELECT id, stripe_session_id FROM checkout WHERE status = 'open'".to_owned();
    let mut values = Vec::new();
    if let Some(event_id) = event_id {
        sql.push_str(" AND event_id = ?1");
        values.push(D1Type::Text(event_id));
    }
    if !people.is_empty() {
        sql.push_str(&format!(
            " AND id IN (SELECT checkout_id FROM checkout_person WHERE person_id IN ({}))",
            placeholders(values.len() + 1, people.len())
        ));
        values.extend(people.iter().map(|person| D1Type::Text(person)));
    }
    let open: Vec<Open> = bind(db, &sql, &values)?.all().await?.results()?;
    for checkout in open {
        // Without a session id, nobody was ever sent to the page.
        if let Some(session_id) = &checkout.stripe_session_id {
            let Some(stripe) = Stripe::new(env) else {
                return Ok(false);
            };
            if !stripe.close(session_id).await? {
                return Ok(false);
            }
        }
        set_expired(db, &checkout.id)?.run().await?;
    }
    Ok(true)
}

#[derive(Deserialize)]
struct Status {
    event_id: String,
    status: String,
    expires_at: String,
    total_pence: i64,
}

pub async fn status(_req: Request, ctx: RouteContext<Signed>) -> Result<Response> {
    let Some(id) = ctx.param("id") else {
        return not_found();
    };
    let checkout: Option<Status> = bind(
        &ctx.data.db,
        "SELECT event_id, status, expires_at, amount_pence *
                (SELECT count(*) FROM checkout_person WHERE checkout_id = checkout.id)
                AS total_pence
         FROM checkout WHERE id = ?1 AND account_id = ?2",
        &[D1Type::Text(id), D1Type::Text(&ctx.data.account.id)],
    )?
    .first(None)
    .await?;
    let Some(checkout) = checkout else {
        return not_found();
    };
    let lapsed = checkout.status == "open" && checkout.expires_at < now()?;
    Response::from_json(&json!({
        "id": id,
        "eventId": checkout.event_id,
        "status": if lapsed { "expired" } else { &checkout.status },
        "totalPence": checkout.total_pence,
    }))
}

/// Called by Stripe, not by a signed-in user. The signature is what proves it.
pub async fn webhook(mut req: Request, env: Env) -> Result<Response> {
    let Ok(secret) = env.secret("STRIPE_WEBHOOK_SECRET") else {
        console_error!("STRIPE_WEBHOOK_SECRET is not set");
        return unavailable();
    };
    let signature = req.headers().get("Stripe-Signature")?.unwrap_or_default();
    let body = req.bytes().await?;
    if let Err(reason) = verify(&signature, &body, &secret.to_string(), now_unix()?) {
        console_error!("webhook refused: {reason:?}");
        return invalid("The signature is not valid.");
    }
    let Ok(webhook) = serde_json::from_slice::<Webhook>(&body) else {
        return invalid("This is not a Stripe event.");
    };
    if !webhook.is_from(mode(&env)) {
        console_error!("webhook refused: it is for the other Stripe mode");
        return invalid("This event is for the other Stripe mode.");
    }
    let db = env.d1("DB")?;
    let (event_id, kind) = (webhook.id.clone(), webhook.kind.clone());
    match webhook.news() {
        Ok(News::Paid {
            checkout_id,
            session_id,
            total_pence,
        }) => {
            let received = received(&db, &event_id, &kind)?;
            settle(&db, &checkout_id, &session_id, total_pence, received).await?;
        }
        Ok(News::Expired {
            checkout_id,
            session_id,
        }) => {
            bind(
                &db,
                "UPDATE checkout SET status = 'expired'
                 WHERE id = ?1 AND stripe_session_id = ?2 AND status = 'open'",
                &[D1Type::Text(&checkout_id), D1Type::Text(&session_id)],
            )?
            .run()
            .await?;
        }
        Ok(News::Nothing) => {}
        // Answering with an error makes Stripe try again, and shows it in the dashboard.
        Err(reason) => return Err(Error::RustError(reason.into())),
    }
    Response::empty()
}

fn received(db: &D1Database, event_id: &str, kind: &str) -> Result<D1PreparedStatement> {
    bind(
        db,
        "INSERT INTO stripe_event (id, type, received_at) VALUES (?1, ?2, ?3)
         ON CONFLICT DO NOTHING",
        &[
            D1Type::Text(event_id),
            D1Type::Text(kind),
            D1Type::Text(&now()?),
        ],
    )
}

#[derive(Deserialize)]
struct Payee {
    person_id: String,
    event_id: String,
    amount_pence: i32,
}

/// Records a payment for each person. Safe to repeat: Stripe can send the same news twice, and
/// each person has at most one payment for each Stripe session.
async fn settle(
    db: &D1Database,
    checkout_id: &str,
    session_id: &str,
    total_pence: i64,
    received: D1PreparedStatement,
) -> Result<()> {
    let payees: Vec<Payee> = bind(
        db,
        "SELECT person_id, event_id, amount_pence
         FROM checkout JOIN checkout_person ON checkout_id = checkout.id
         WHERE checkout.id = ?1 AND stripe_session_id = ?2",
        &[D1Type::Text(checkout_id), D1Type::Text(session_id)],
    )?
    .all()
    .await?
    .results()?;
    if payees.is_empty() {
        // The club's Stripe account has other uses, so this is not always a mistake.
        console_error!("a paid Stripe session is not one of ours");
        return Ok(());
    }
    let expected: i64 = payees
        .iter()
        .map(|payee| i64::from(payee.amount_pence))
        .sum();
    if expected != total_pence {
        return Err(Error::RustError(
            "the amount paid is not the amount asked for".into(),
        ));
    }

    let created_at = now()?;
    let mut statements = vec![received];
    for payee in &payees {
        let person = D1Type::Text(&payee.person_id);
        statements.push(bind(
            db,
            "INSERT INTO charge (id, person_id, event_id, amount_pence, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT DO NOTHING",
            &[
                D1Type::Text(&new_id()?),
                person,
                D1Type::Text(&payee.event_id),
                D1Type::Integer(payee.amount_pence),
                D1Type::Text(&created_at),
            ],
        )?);
        // If the charge is already paid, the money is still recorded, but against no charge.
        statements.push(bind(
            db,
            "INSERT INTO payment
               (id, person_id, charge_id, amount_pence, method, stripe_session_id, created_at)
             VALUES (?1, ?2,
               (SELECT id FROM charge WHERE person_id = ?2 AND event_id = ?3
                AND NOT EXISTS (SELECT 1 FROM payment WHERE charge_id = charge.id)),
               ?4, 'card', ?5, ?6)
             ON CONFLICT (stripe_session_id, person_id) DO NOTHING",
            &[
                D1Type::Text(&new_id()?),
                D1Type::Text(&payee.person_id),
                D1Type::Text(&payee.event_id),
                D1Type::Integer(payee.amount_pence),
                D1Type::Text(session_id),
                D1Type::Text(&created_at),
            ],
        )?);
    }
    statements.push(bind(
        db,
        "UPDATE checkout SET status = 'paid' WHERE id = ?1",
        &[D1Type::Text(checkout_id)],
    )?);
    db.batch(statements).await?;
    Ok(())
}

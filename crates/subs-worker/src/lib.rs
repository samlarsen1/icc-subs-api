//! The Subs API Worker. Keep this crate thin: routing, auth, storage and webhooks.
//! Business rules live in `subs-domain` where they can be tested natively.

mod accounts;
mod auth;
mod blocking;
mod checkouts;
mod children;
mod events;
mod members;
mod payments;
mod problem;
mod roles;
mod store;
mod stripe;

use accounts::{Access, Account};
use auth::{authenticate, Access as SignIn};
use problem::{not_found, problem};
use worker::{
    console_error, event, Context, D1Database, Env, Request, Response, Result, RouteContext, Router,
};

/// Paths anyone may call. Everything else needs a valid access token, so a new route is
/// private unless it is added here.
const PUBLIC_PATHS: [&str; 2] = ["/api/health", "/api/stripe/webhook"];

/// All that someone still waiting to be let in may call. Any other route is closed to them, so a
/// new one is too unless it is added here.
const WAITING_PATHS: [&str; 2] = ["/api/me", "/api/me/club-code"];

/// The version of `icc-subs-contract` this API meets. The app's deploy waits for the version it
/// needs, so change this along with the code that meets it.
const CONTRACT_VERSION: &str = "0.8.0";

/// What every signed-in route can use.
pub struct Signed {
    pub account: Account,
    pub db: D1Database,
}

#[event(fetch)]
async fn fetch(req: Request, env: Env, _ctx: Context) -> Result<Response> {
    match respond(req, env).await {
        Ok(response) => Ok(response),
        Err(error) => {
            // The cause is for our logs only.
            console_error!("request failed: {error}");
            problem(500, "Something went wrong", None)
        }
    }
}

async fn respond(req: Request, env: Env) -> Result<Response> {
    if PUBLIC_PATHS.contains(&req.path().as_str()) {
        return Router::new()
            .get("/api/health", |_, _| {
                let mut response = Response::ok("ok")?;
                let headers = response.headers_mut();
                headers.set("Subs-Contract-Version", CONTRACT_VERSION)?;
                headers.set("Cache-Control", "no-store")?;
                Ok(response)
            })
            .post_async("/api/stripe/webhook", |req, ctx| {
                checkouts::webhook(req, ctx.env)
            })
            .run(req, env)
            .await;
    }
    let caller = match authenticate(&req, &env).await? {
        SignIn::Refused(response) => return Ok(response),
        SignIn::Allowed(caller) => caller,
    };
    let db = env.d1("DB")?;
    let Some(account) = accounts::resolve(&caller, &db, &env).await? else {
        return problem(
            403,
            "Your email address is not verified",
            Some("Sign in with an email code, or verify your address with your sign-in provider."),
        );
    };
    // Checked on every request, because a sign-in lasts for a while after someone is blocked.
    if account.access == Access::Blocked {
        return problem(
            403,
            "Your account is blocked",
            Some("If you think this is a mistake, ask one of the club's admins."),
        );
    }
    if account.access == Access::Waiting && !WAITING_PATHS.contains(&req.path().as_str()) {
        return problem(
            403,
            "Your account is waiting for approval",
            Some("Enter the club code, or ask a coach or admin to approve you."),
        );
    }
    Router::with_data(Signed { account, db })
        .get("/api/me", |_, ctx: RouteContext<Signed>| {
            Response::from_json(&ctx.data.account)
        })
        .post_async("/api/me/club-code", members::join)
        .get_async("/api/waiting-accounts", members::waiting)
        .put_async("/api/accounts/:id/approval", members::approve)
        .get_async("/api/accounts", blocking::list)
        .put_async("/api/accounts/:id/block", blocking::block)
        .delete_async("/api/accounts/:id/block", blocking::unblock)
        .put_async("/api/accounts/:id/roles/:role", roles::give)
        .delete_async("/api/accounts/:id/roles/:role", roles::remove)
        .get_async("/api/club-code", members::code)
        .post_async("/api/club-code", members::new_code)
        .delete_async("/api/club-code", members::cancel_code)
        .get_async("/api/children", children::list)
        .post_async("/api/children", children::add)
        .put_async("/api/children/:id", children::update)
        .delete_async("/api/children/:id", children::delete)
        .get_async("/api/events", events::list)
        .post_async("/api/events", events::create)
        .put_async("/api/events/:id", events::update)
        .delete_async("/api/events/:id", events::delete)
        .get_async("/api/events/:id/payments", payments::for_event)
        .post_async("/api/events/:id/cash-payments", payments::mark_cash)
        .post_async("/api/checkout", checkouts::start)
        .get_async("/api/checkouts/:id", checkouts::status)
        .get_async("/api/payments", payments::mine)
        .or_else_any_method("/*path", |_, _| not_found())
        .run(req, env)
        .await
}

//! The Subs API Worker. Keep this crate thin: routing, auth, storage and webhooks.
//! Business rules live in `subs-domain` where they can be tested natively.

mod auth;

use auth::{authenticate, problem, Access};
use worker::{event, Context, Env, Request, Response, Result, Router};

/// Paths anyone may call. Everything else needs a valid access token, so a new route is
/// private unless it is added here.
const PUBLIC_PATHS: [&str; 1] = ["/health"];

#[event(fetch)]
async fn fetch(req: Request, env: Env, _ctx: Context) -> Result<Response> {
    if PUBLIC_PATHS.contains(&req.path().as_str()) {
        return Router::new()
            .get("/health", |_, _| Response::ok("ok"))
            .run(req, env)
            .await;
    }
    match authenticate(&req, &env).await? {
        Access::Refused(response) => Ok(response),
        Access::Allowed(caller) => {
            Router::with_data(caller)
                .or_else_any_method("/*path", |_, _| problem(404, "Not found"))
                .run(req, env)
                .await
        }
    }
}

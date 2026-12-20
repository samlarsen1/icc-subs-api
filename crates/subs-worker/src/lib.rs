//! The Subs API Worker. Keep this crate thin: routing, auth, storage and webhooks.
//! Business rules live in `subs-domain` where they can be tested natively.

use worker::{event, Context, Env, Request, Response, Result, Router};

#[event(fetch)]
async fn fetch(req: Request, env: Env, _ctx: Context) -> Result<Response> {
    Router::new()
        .get("/health", |_, _| Response::ok("ok"))
        .run(req, env)
        .await
}

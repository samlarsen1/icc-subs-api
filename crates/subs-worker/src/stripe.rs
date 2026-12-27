//! Calls to Stripe's API.

use serde::Deserialize;
use subs_domain::checkout::{Mode, NewCheckout};
use worker::wasm_bindgen::JsValue;
use worker::{console_error, Env, Fetch, Headers, Method, Request, RequestInit, Response, Result};

const API: &str = "https://api.stripe.com/v1/checkout/sessions";
/// Fixed, so a change to the account's default version cannot change what we get back.
const VERSION: &str = "2025-03-31.basil";

pub struct Stripe {
    key: String,
}

#[derive(Deserialize)]
pub struct Created {
    pub id: String,
    pub url: String,
}

#[derive(Deserialize)]
struct State {
    status: String,
}

pub fn mode(env: &Env) -> Mode {
    let setting = env.var("STRIPE_MODE").map(|value| value.to_string());
    Mode::from_setting(setting.as_deref().unwrap_or_default())
}

impl Stripe {
    /// `None` if there is no key, or it is a live key where only test payments are allowed.
    pub fn new(env: &Env) -> Option<Self> {
        let key = env.secret("STRIPE_SECRET_KEY").ok()?.to_string();
        if mode(env).accepts_key(&key) {
            return Some(Self { key });
        }
        console_error!("STRIPE_SECRET_KEY does not match STRIPE_MODE");
        None
    }

    /// Creates the payment page. `None` if Stripe refuses.
    pub async fn create(&self, checkout: &NewCheckout<'_>) -> Result<Option<Created>> {
        let body = form_urlencoded::Serializer::new(String::new())
            .extend_pairs(checkout.fields())
            .finish();
        let mut response = self
            .send(Method::Post, API, Some(body), Some(checkout.id))
            .await?;
        if response.status_code() != 200 {
            console_error!("Stripe refused a checkout: {}", response.status_code());
            return Ok(None);
        }
        response.json().await.map(Some)
    }

    /// Makes sure nobody can pay on this page any more. False if someone already has.
    pub async fn close(&self, session_id: &str) -> Result<bool> {
        let url = format!("{API}/{session_id}");
        let expired = self
            .send(Method::Post, &format!("{url}/expire"), None, None)
            .await?;
        if expired.status_code() == 200 {
            return Ok(true);
        }
        // Stripe refuses if the page was already paid, or had already expired.
        let mut response = self.send(Method::Get, &url, None, None).await?;
        if response.status_code() != 200 {
            return Ok(false);
        }
        Ok(response.json::<State>().await?.status == "expired")
    }

    async fn send(
        &self,
        method: Method,
        url: &str,
        body: Option<String>,
        idempotency_key: Option<&str>,
    ) -> Result<Response> {
        let headers = Headers::new();
        headers.set("Authorization", &format!("Bearer {}", self.key))?;
        headers.set("Stripe-Version", VERSION)?;
        if let Some(key) = idempotency_key {
            headers.set("Idempotency-Key", key)?;
        }
        if body.is_some() {
            headers.set("Content-Type", "application/x-www-form-urlencoded")?;
        }
        let mut init = RequestInit::new();
        init.with_method(method)
            .with_headers(headers)
            .with_body(body.map(|body| JsValue::from_str(&body)));
        Fetch::Request(Request::new_with_init(url, &init)?)
            .send()
            .await
    }
}

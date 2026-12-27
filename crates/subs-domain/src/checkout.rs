//! Card and bank payments through Stripe Checkout: what we send, and what we believe when it answers.

use serde::Deserialize;

/// How long someone has to pay, in seconds. Stripe's minimum is 30 minutes from when it gets
/// the request, so this leaves a little over.
pub const LIFETIME_SECONDS: i64 = 31 * 60;

/// Stripe refuses payments below this.
const MIN_TOTAL_PENCE: i64 = 30;
const MAX_PEOPLE: usize = 10;

/// How to pay online. Each Stripe page offers one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Method {
    /// Includes Apple Pay and Google Pay.
    #[default]
    Card,
    /// Approved in the payer's banking app. The money can arrive later, or not at all.
    Bank,
}

impl Method {
    /// The contract's name for it, also used in the database.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Card => "card",
            Self::Bank => "bank",
        }
    }

    fn stripe_type(self) -> &'static str {
        match self {
            Self::Card => "card",
            Self::Bank => "pay_by_bank",
        }
    }
}

/// The contract's `CheckoutRequest`, not checked yet.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CheckoutRequest {
    pub event_id: String,
    person_ids: Vec<String>,
    #[serde(default)]
    pub method: Method,
}

impl CheckoutRequest {
    /// The people to pay for, each once.
    ///
    /// # Errors
    ///
    /// Returns a message if there are none, or too many.
    pub fn people(&self) -> Result<Vec<&str>, &'static str> {
        let mut people: Vec<&str> = self.person_ids.iter().map(String::as_str).collect();
        people.sort_unstable();
        people.dedup();
        if people.is_empty() {
            return Err("Choose who to pay for.");
        }
        if people.len() > MAX_PEOPLE {
            return Err("Pay for up to 10 people at a time.");
        }
        Ok(people)
    }
}

/// Test or live money. Each environment is set to one, and refuses the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Test,
    Live,
}

impl Mode {
    /// Reads the `STRIPE_MODE` setting. Anything but exactly `live` means test.
    #[must_use]
    pub fn from_setting(setting: &str) -> Self {
        if setting == "live" {
            Self::Live
        } else {
            Self::Test
        }
    }

    /// Whether a secret key belongs to this mode.
    #[must_use]
    pub fn accepts_key(self, key: &str) -> bool {
        let name = match self {
            Self::Test => "_test_",
            Self::Live => "_live_",
        };
        ["sk", "rk"].iter().any(|kind| {
            key.strip_prefix(kind)
                .is_some_and(|rest| rest.starts_with(name))
        })
    }
}

/// Everything Stripe needs to show its payment page. No names of the people paid for: they are
/// often children, and Stripe has no need to know.
#[derive(Debug, Clone, Copy)]
pub struct NewCheckout<'a> {
    pub id: &'a str,
    pub event_id: &'a str,
    pub method: Method,
    pub title: &'a str,
    pub amount_pence: i64,
    pub people: usize,
    pub payer_email: &'a str,
    pub app_url: &'a str,
    pub expires_at: i64,
}

impl NewCheckout<'_> {
    /// The total in pence.
    ///
    /// # Errors
    ///
    /// Returns a message if Stripe cannot take this amount.
    pub fn total_pence(&self) -> Result<i64, &'static str> {
        i64::try_from(self.people)
            .ok()
            .and_then(|people| self.amount_pence.checked_mul(people))
            .filter(|total| *total >= MIN_TOTAL_PENCE)
            .ok_or("This amount is too small to pay online.")
    }

    /// The fields of Stripe's "create a Checkout Session" request.
    #[must_use]
    pub fn fields(&self) -> Vec<(&'static str, String)> {
        let app = self.app_url.trim_end_matches('/');
        vec![
            ("mode", "payment".into()),
            // Renamed in Stripe's 2026-09-30 version: change it when changing the version.
            ("payment_method_types[0]", self.method.stripe_type().into()),
            ("client_reference_id", self.id.into()),
            ("customer_email", self.payer_email.into()),
            ("expires_at", self.expires_at.to_string()),
            ("success_url", format!("{app}/paid/{}", self.id)),
            ("cancel_url", format!("{app}/pay/{}", self.event_id)),
            ("line_items[0][quantity]", self.people.to_string()),
            ("line_items[0][price_data][currency]", "gbp".into()),
            (
                "line_items[0][price_data][unit_amount]",
                self.amount_pence.to_string(),
            ),
            (
                "line_items[0][price_data][product_data][name]",
                self.title.into(),
            ),
            ("payment_intent_data[description]", self.title.into()),
        ]
    }
}

/// A webhook's body. Only read one after checking its signature.
#[derive(Debug, Deserialize)]
pub struct Webhook {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    livemode: bool,
    data: Data,
}

#[derive(Debug, Deserialize)]
struct Data {
    object: serde_json::Value,
}

#[derive(Debug, Deserialize)]
struct Session {
    id: String,
    client_reference_id: Option<String>,
    payment_status: String,
    amount_total: Option<i64>,
    currency: Option<String>,
}

/// What a webhook tells us.
#[derive(Debug, PartialEq, Eq)]
pub enum News {
    /// The money has been taken.
    Paid {
        checkout_id: String,
        session_id: String,
        total_pence: i64,
    },
    /// The payer approved it, but the money has not arrived yet.
    Processing {
        checkout_id: String,
        session_id: String,
    },
    /// The money did not arrive.
    Failed {
        checkout_id: String,
        session_id: String,
    },
    /// Nobody paid in time.
    Expired {
        checkout_id: String,
        session_id: String,
    },
    /// Nothing for us, such as a payment through one of the club's own Payment Links.
    Nothing,
}

impl Webhook {
    #[must_use]
    pub fn is_from(&self, mode: Mode) -> bool {
        self.livemode == (mode == Mode::Live)
    }

    /// Reads the news in it.
    ///
    /// # Errors
    ///
    /// Returns a message if it is about a checkout but is not what Stripe documents.
    pub fn news(self) -> Result<News, &'static str> {
        let kind = self.kind.as_str();
        if !matches!(
            kind,
            "checkout.session.completed"
                | "checkout.session.async_payment_succeeded"
                | "checkout.session.async_payment_failed"
                | "checkout.session.expired"
        ) {
            return Ok(News::Nothing);
        }
        let session: Session = serde_json::from_value(self.data.object)
            .map_err(|_| "a checkout session is not in the documented format")?;
        let Some(checkout_id) = session.client_reference_id else {
            return Ok(News::Nothing);
        };
        let session_id = session.id;
        match (kind, session.payment_status.as_str()) {
            ("checkout.session.expired", _) => {
                return Ok(News::Expired {
                    checkout_id,
                    session_id,
                })
            }
            ("checkout.session.async_payment_failed", _) => {
                return Ok(News::Failed {
                    checkout_id,
                    session_id,
                })
            }
            (_, "paid") => {}
            ("checkout.session.completed", "unpaid") => {
                return Ok(News::Processing {
                    checkout_id,
                    session_id,
                })
            }
            _ => return Ok(News::Nothing),
        }
        match (session.amount_total, session.currency.as_deref()) {
            (Some(total_pence), Some("gbp")) => Ok(News::Paid {
                checkout_id,
                session_id,
                total_pence,
            }),
            _ => Err("a paid checkout is not in pounds"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{from_value, json, Value};

    fn checkout() -> NewCheckout<'static> {
        NewCheckout {
            id: "c1",
            event_id: "e1",
            method: Method::Card,
            title: "Example nets",
            amount_pence: 600,
            people: 2,
            payer_email: "priya@example.invalid",
            app_url: "https://subs.example.invalid/",
            expires_at: 1_800_000_000,
        }
    }

    fn webhook(kind: &str, changes: &Value) -> Webhook {
        let mut object = json!({
            "id": "cs_1", "client_reference_id": "c1", "payment_status": "paid",
            "amount_total": 1200, "currency": "gbp",
        });
        for (name, value) in changes.as_object().unwrap() {
            object[name] = value.clone();
        }
        from_value(json!({
            "id": "evt_1", "type": kind, "livemode": false, "data": { "object": object },
        }))
        .unwrap()
    }

    #[test]
    fn asks_for_each_person_once() {
        let request = |ids: &Value| -> CheckoutRequest {
            from_value(json!({ "eventId": "e1", "personIds": ids })).unwrap()
        };
        assert_eq!(
            request(&json!(["b", "a", "b"])).people(),
            Ok(vec!["a", "b"])
        );
        assert!(request(&json!([])).people().is_err());
        let many: Vec<String> = (0..11).map(|n| n.to_string()).collect();
        assert!(request(&json!(many)).people().is_err());
    }

    #[test]
    fn never_lets_the_browser_set_the_price() {
        let request = json!({ "eventId": "e1", "personIds": ["a"], "totalPence": 1 });
        assert!(from_value::<CheckoutRequest>(request).is_err());
    }

    #[test]
    fn sends_the_price_and_the_way_back() {
        assert_eq!(checkout().total_pence(), Ok(1200));
        let fields = checkout().fields();
        for expected in [
            ("line_items[0][quantity]", "2"),
            ("line_items[0][price_data][unit_amount]", "600"),
            ("success_url", "https://subs.example.invalid/paid/c1"),
            ("cancel_url", "https://subs.example.invalid/pay/e1"),
        ] {
            assert!(fields
                .iter()
                .any(|(name, value)| (*name, value.as_str()) == expected));
        }
    }

    #[test]
    fn offers_only_the_way_to_pay_that_was_chosen() {
        for (chosen, method, stripe_type) in [
            (json!({}), Method::Card, "card"),
            (json!({ "method": "card" }), Method::Card, "card"),
            (json!({ "method": "bank" }), Method::Bank, "pay_by_bank"),
        ] {
            let mut request = json!({ "eventId": "e1", "personIds": ["a"] });
            for (name, value) in chosen.as_object().unwrap() {
                request[name] = value.clone();
            }
            let request: CheckoutRequest = from_value(request).unwrap();
            assert_eq!(request.method, method);
            let checkout = NewCheckout {
                method,
                ..checkout()
            };
            let offered: Vec<String> = checkout
                .fields()
                .into_iter()
                .filter(|(name, _)| name.starts_with("payment_method_types"))
                .map(|(_, value)| value)
                .collect();
            assert_eq!(offered, [stripe_type]);
        }
        let cash = json!({ "eventId": "e1", "personIds": ["a"], "method": "cash" });
        assert!(from_value::<CheckoutRequest>(cash).is_err());
    }

    #[test]
    fn follows_a_bank_payment_until_the_money_arrives_or_fails() {
        let unpaid = json!({ "payment_status": "unpaid" });
        let (checkout_id, session_id) = ("c1".to_owned(), "cs_1".to_owned());
        assert_eq!(
            webhook("checkout.session.completed", &unpaid).news(),
            Ok(News::Processing {
                checkout_id: checkout_id.clone(),
                session_id: session_id.clone()
            })
        );
        assert_eq!(
            webhook("checkout.session.async_payment_failed", &unpaid).news(),
            Ok(News::Failed {
                checkout_id: checkout_id.clone(),
                session_id: session_id.clone()
            })
        );
        let succeeded = "checkout.session.async_payment_succeeded";
        assert_eq!(
            webhook(succeeded, &json!({})).news(),
            Ok(News::Paid {
                checkout_id,
                session_id,
                total_pence: 1200
            })
        );
        assert_eq!(webhook(succeeded, &unpaid).news(), Ok(News::Nothing));
    }

    #[test]
    fn refuses_amounts_stripe_cannot_take() {
        for amount_pence in [0, 14, i64::MAX] {
            let checkout = NewCheckout {
                amount_pence,
                ..checkout()
            };
            assert!(checkout.total_pence().is_err(), "amount: {amount_pence}");
        }
    }

    #[test]
    fn keeps_test_and_live_apart() {
        assert_eq!(Mode::from_setting("live"), Mode::Live);
        for setting in ["", "test", "Live"] {
            assert_eq!(Mode::from_setting(setting), Mode::Test);
        }
        assert!(Mode::Test.accepts_key(concat!("sk", "_test_example")));
        assert!(!Mode::Test.accepts_key(concat!("sk", "_live_example")));
        assert!(!Mode::Live.accepts_key(concat!("sk", "_test_example")));
        assert!(!Mode::Test.accepts_key(""));
        let webhook = webhook("checkout.session.completed", &json!({}));
        assert!(webhook.is_from(Mode::Test) && !webhook.is_from(Mode::Live));
    }

    #[test]
    fn believes_only_a_completed_and_paid_checkout() {
        let completed = "checkout.session.completed";
        assert_eq!(
            webhook(completed, &json!({})).news(),
            Ok(News::Paid {
                checkout_id: "c1".into(),
                session_id: "cs_1".into(),
                total_pence: 1200
            })
        );
        for (kind, changes) in [
            (
                completed,
                json!({ "payment_status": "no_payment_required" }),
            ),
            (completed, json!({ "client_reference_id": null })),
            ("payment_intent.succeeded", json!({})),
        ] {
            assert_eq!(webhook(kind, &changes).news(), Ok(News::Nothing));
        }
        let dollars = webhook(completed, &json!({ "currency": "usd" }));
        assert!(dollars.news().is_err());
    }

    #[test]
    fn notices_an_expired_checkout() {
        let changes = json!({ "payment_status": "unpaid" });
        assert_eq!(
            webhook("checkout.session.expired", &changes).news(),
            Ok(News::Expired {
                checkout_id: "c1".into(),
                session_id: "cs_1".into()
            })
        );
    }
}

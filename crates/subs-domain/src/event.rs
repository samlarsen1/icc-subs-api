//! Training sessions, as an admin sets them up.

use serde::{Deserialize, Serialize};
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime, UtcOffset};

const MAX_TEXT: usize = 100;
const MAX_PRICE_PENCE: i64 = 100_000;
const MAX_HOURS: i64 = 24;

/// What kind of session an admin may create. Matches come from Play-Cricket instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrainingKind {
    JuniorTraining,
    AdultTraining,
}

impl TrainingKind {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::JuniorTraining => "junior_training",
            Self::AdultTraining => "adult_training",
        }
    }
}

/// Members only see published events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Draft,
    Published,
}

impl Status {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Published => "published",
        }
    }
}

/// The contract's `EventDetails`, not checked yet.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EventRequest {
    kind: TrainingKind,
    title: String,
    starts_at: String,
    ends_at: Option<String>,
    venue: Option<String>,
    price_pence: i64,
    status: Status,
}

/// Session details that have passed every check. Times are UTC in one fixed format, so they
/// sort correctly as text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventDetails {
    pub kind: TrainingKind,
    pub title: String,
    pub starts_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ends_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub venue: Option<String>,
    pub price_pence: i32,
    pub status: Status,
}

impl EventRequest {
    /// Checks the details.
    ///
    /// # Errors
    ///
    /// Returns a message for the admin saying what to correct.
    pub fn check(self) -> Result<EventDetails, &'static str> {
        let title = tidy(&self.title).ok_or("Enter a title.")?;
        let venue = self.venue.as_deref().and_then(tidy);
        if too_long(&title) || venue.as_ref().is_some_and(too_long) {
            return Err("Keep the title and venue to 100 characters each.");
        }
        let starts_at = parse_time(&self.starts_at).ok_or("Enter a valid start time.")?;
        let ends_at = match self.ends_at {
            None => None,
            Some(text) => {
                let ends_at = parse_time(&text).ok_or("Enter a valid end time.")?;
                let length = ends_at - starts_at;
                if length <= Duration::ZERO || length > Duration::hours(MAX_HOURS) {
                    return Err("The end must be after the start, and within 24 hours of it.");
                }
                Some(ends_at)
            }
        };
        let price_pence = i32::try_from(self.price_pence)
            .ok()
            .filter(|pence| (0..=MAX_PRICE_PENCE).contains(&i64::from(*pence)))
            .ok_or("Enter a price from £0 to £1,000.")?;
        Ok(EventDetails {
            kind: self.kind,
            title,
            starts_at: format_time(starts_at),
            ends_at: ends_at.map(format_time),
            venue,
            price_pence,
            status: self.status,
        })
    }
}

fn tidy(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

#[allow(clippy::ptr_arg)] // used directly as a predicate on Option<String>
fn too_long(text: &String) -> bool {
    text.chars().count() > MAX_TEXT
}

fn parse_time(text: &str) -> Option<OffsetDateTime> {
    let time = OffsetDateTime::parse(text, &Rfc3339)
        .ok()?
        .checked_to_offset(UtcOffset::UTC)?;
    // Four-digit years only, so that times still sort as text.
    (2000..=9999).contains(&time.year()).then_some(time)
}

/// Formats a UTC time the way the database stores it, for example `2030-01-31T18:00:00Z`.
fn format_time(time: OffsetDateTime) -> String {
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        time.year(),
        u8::from(time.month()),
        time.day(),
        time.hour(),
        time.minute(),
        time.second()
    )
}

/// Formats seconds since 1970 the way the database stores times. `None` if out of range.
#[must_use]
pub fn format_unix(seconds: i64) -> Option<String> {
    OffsetDateTime::from_unix_timestamp(seconds)
        .ok()
        .map(format_time)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn request() -> Value {
        json!({
            "kind": "junior_training",
            "title": " Example nets ",
            "startsAt": "2030-01-31T18:00:00Z",
            "endsAt": "2030-01-31T19:00:00Z",
            "venue": "Example Sports Hall",
            "pricePence": 600,
            "status": "draft",
        })
    }

    fn check(value: Value) -> Result<EventDetails, &'static str> {
        serde_json::from_value::<EventRequest>(value)
            .unwrap()
            .check()
    }

    fn with(name: &str, value: Value) -> Result<EventDetails, &'static str> {
        let mut request = request();
        request[name] = value;
        check(request)
    }

    #[test]
    fn accepts_and_tidies_a_session() {
        let details = check(request()).unwrap();
        assert_eq!(details.title, "Example nets");
        assert_eq!(details.price_pence, 600);
        assert_eq!(with("venue", json!(" ")).unwrap().venue, None);
        assert_eq!(with("endsAt", Value::Null).unwrap().ends_at, None);
    }

    #[test]
    fn stores_times_in_utc() {
        let details = with("startsAt", json!("2030-01-31T18:30:00.000+01:00")).unwrap();
        assert_eq!(details.starts_at, "2030-01-31T17:30:00Z");
        assert_eq!(
            format_unix(1_800_000_000).as_deref(),
            Some("2027-01-15T08:00:00Z")
        );
    }

    #[test]
    fn refuses_bad_times() {
        for start in [
            "",
            "2030-01-31",
            "2030-02-30T18:00:00Z",
            "1999-01-01T00:00:00Z",
        ] {
            assert_eq!(
                with("startsAt", json!(start)),
                Err("Enter a valid start time."),
                "start: {start}"
            );
        }
        for end in [
            "2030-01-31T18:00:00Z",
            "2030-01-31T17:00:00Z",
            "2030-02-01T18:00:01Z",
        ] {
            assert!(with("endsAt", json!(end)).is_err(), "end: {end}");
        }
    }

    #[test]
    fn refuses_bad_text_and_prices() {
        assert!(with("title", json!("  ")).is_err());
        assert!(with("title", json!("x".repeat(101))).is_err());
        assert!(with("venue", json!("x".repeat(101))).is_err());
        assert!(with("pricePence", json!(-1)).is_err());
        assert!(with("pricePence", json!(100_001)).is_err());
        assert!(with("pricePence", json!(i64::MAX)).is_err());
        assert!(with("pricePence", json!(0)).is_ok());
    }

    #[test]
    fn refuses_matches_unknown_fields_and_fractions_of_a_penny() {
        for (name, value) in [
            ("kind", json!("match")),
            ("status", json!("cancelled")),
            ("createdBy", json!("someone")),
            ("pricePence", json!(6.5)),
        ] {
            let mut request = request();
            request[name] = value;
            assert!(
                serde_json::from_value::<EventRequest>(request).is_err(),
                "{name}"
            );
        }
    }
}

//! A child's profile. A name and an age group are all we ever keep.

use serde::{Deserialize, Serialize};

const MAX_NAME: usize = 60;

/// A junior age group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgeGroup {
    U9,
    U10,
    U11,
    U12,
    U13,
    U14,
    U15,
    U16,
    U17,
}

impl AgeGroup {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::U9 => "U9",
            Self::U10 => "U10",
            Self::U11 => "U11",
            Self::U12 => "U12",
            Self::U13 => "U13",
            Self::U14 => "U14",
            Self::U15 => "U15",
            Self::U16 => "U16",
            Self::U17 => "U17",
        }
    }
}

/// The contract's `NewChild`, not checked yet. Anything else a client sends is refused, so we
/// cannot store more about a child by accident.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChildRequest {
    first_name: String,
    last_name: String,
    age_group: AgeGroup,
}

/// A child's details that have passed every check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildDetails {
    pub first_name: String,
    pub last_name: String,
    pub age_group: AgeGroup,
}

impl ChildRequest {
    /// Checks the details.
    ///
    /// # Errors
    ///
    /// Returns a message for the guardian saying what to correct.
    pub fn check(self) -> Result<ChildDetails, &'static str> {
        let first_name = self.first_name.trim();
        let last_name = self.last_name.trim();
        if first_name.is_empty() || last_name.is_empty() {
            return Err("Enter a first and last name.");
        }
        if [first_name, last_name]
            .iter()
            .any(|name| name.chars().count() > MAX_NAME)
        {
            return Err("Keep each name to 60 characters.");
        }
        Ok(ChildDetails {
            first_name: first_name.to_owned(),
            last_name: last_name.to_owned(),
            age_group: self.age_group,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{from_value, json};

    fn check(first: &str, last: &str) -> Result<ChildDetails, &'static str> {
        let request = json!({ "firstName": first, "lastName": last, "ageGroup": "U11" });
        from_value::<ChildRequest>(request).unwrap().check()
    }

    #[test]
    fn accepts_and_tidies_names() {
        let child = check(" Arjun ", "Shah").unwrap();
        assert_eq!(
            (child.first_name.as_str(), child.age_group),
            ("Arjun", AgeGroup::U11)
        );
        assert!(check(&"é".repeat(60), "Shah").is_ok());
    }

    #[test]
    fn refuses_missing_and_very_long_names() {
        assert!(check(" ", "Shah").is_err());
        assert!(check("Arjun", "").is_err());
        assert!(check("Arjun", &"x".repeat(61)).is_err());
    }

    #[test]
    fn refuses_other_age_groups_and_any_extra_detail() {
        let adult = json!({ "firstName": "A", "lastName": "B", "ageGroup": "U18" });
        assert!(from_value::<ChildRequest>(adult).is_err());
        let extra = json!({
            "firstName": "A", "lastName": "B", "ageGroup": "U11", "dateOfBirth": "2016-01-01",
        });
        assert!(from_value::<ChildRequest>(extra).is_err());
    }

    #[test]
    fn stores_the_same_age_groups_as_the_contract() {
        for name in ["U9", "U10", "U11", "U12", "U13", "U14", "U15", "U16", "U17"] {
            let group: AgeGroup = from_value(json!(name)).unwrap();
            assert_eq!(group.as_str(), name);
        }
    }
}

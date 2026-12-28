//! Who someone is and what they may do.

use serde::Serialize;

/// The longest display name we keep, in characters.
const MAX_NAME: usize = 100;

/// A role beyond ordinary member.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Coach,
    Treasurer,
    Admin,
}

impl Role {
    /// Reads a role as stored in the database.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "coach" => Some(Self::Coach),
            "treasurer" => Some(Self::Treasurer),
            "admin" => Some(Self::Admin),
            _ => None,
        }
    }

    /// Reads roles as the database lists them, separated by commas.
    #[must_use]
    pub fn parse_list(text: Option<&str>) -> Vec<Self> {
        text.iter()
            .flat_map(|roles| roles.split(','))
            .filter_map(Self::parse)
            .collect()
    }
}

/// An email address the identity provider has verified, in lower case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Email(String);

impl Email {
    /// Returns `None` if the text cannot be an email address.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let (local, domain) = text.rsplit_once('@')?;
        if local.is_empty() || domain.is_empty() || text.contains(char::is_whitespace) {
            return None;
        }
        Some(Self(text.to_lowercase()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether this address is in the comma-separated `BOOTSTRAP_ADMIN_EMAILS` setting.
    #[must_use]
    pub fn is_listed_in(&self, setting: &str) -> bool {
        setting
            .split(',')
            .filter_map(Self::parse)
            .any(|listed| listed == *self)
    }
}

/// The name to show for a new account. Auth0 uses the email address as the name of people who
/// sign in with a code, so only the part before the `@` is shown in that case.
#[must_use]
pub fn display_name(name: Option<&str>, email: &Email) -> String {
    let name = name.map(str::trim).filter(|name| !name.is_empty());
    let shown = match name {
        Some(name) if !name.contains('@') => name,
        _ => email.as_str().split('@').next().unwrap_or_default(),
    };
    shown.chars().take(MAX_NAME).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_list_of_roles() {
        assert_eq!(Role::parse_list(None), []);
        assert_eq!(
            Role::parse_list(Some("coach,unknown,admin")),
            [Role::Coach, Role::Admin]
        );
    }

    fn email(text: &str) -> Email {
        Email::parse(text).unwrap()
    }

    #[test]
    fn compares_emails_without_regard_to_case_or_spaces() {
        assert_eq!(
            email(" Priya@Example.invalid "),
            email("priya@example.invalid")
        );
    }

    #[test]
    fn refuses_text_that_is_not_an_email() {
        for text in [
            "",
            "priya",
            "@example.invalid",
            "priya@",
            "a b@example.invalid",
        ] {
            assert_eq!(Email::parse(text), None, "text: {text}");
        }
    }

    #[test]
    fn first_admins_must_match_a_whole_listed_address() {
        let setting = "First@example.invalid, second@example.invalid";
        assert!(email("first@example.invalid").is_listed_in(setting));
        assert!(email("second@example.invalid").is_listed_in(setting));
        assert!(!email("st@example.invalid").is_listed_in(setting));
        assert!(!email("first@example.invalid.other").is_listed_in(setting));
        assert!(!email("first@example.invalid").is_listed_in(""));
    }

    #[test]
    fn never_shows_an_email_address_as_a_name() {
        let priya = email("priya@example.invalid");
        assert_eq!(display_name(Some(" Priya Shah "), &priya), "Priya Shah");
        for name in [None, Some(" "), Some("priya@example.invalid")] {
            assert_eq!(display_name(name, &priya), "priya");
        }
        assert_eq!(
            display_name(Some(&"é".repeat(200)), &priya).chars().count(),
            MAX_NAME
        );
    }

    #[test]
    fn reads_only_known_roles() {
        assert_eq!(Role::parse("admin"), Some(Role::Admin));
        assert_eq!(Role::parse("Admin"), None);
        assert_eq!(Role::parse(""), None);
    }
}

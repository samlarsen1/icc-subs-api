//! Money as whole pence. Floats are never used for money.

use std::fmt;

/// An amount in pence. May be negative (a balance in credit).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Hash)]
pub struct Pence(i64);

impl Pence {
    pub const ZERO: Pence = Pence(0);

    #[must_use]
    pub const fn new(pence: i64) -> Self {
        Pence(pence)
    }

    #[must_use]
    pub const fn value(self) -> i64 {
        self.0
    }

    /// Adds two amounts, or `None` on overflow.
    #[must_use]
    pub fn checked_add(self, other: Pence) -> Option<Pence> {
        self.0.checked_add(other.0).map(Pence)
    }

    /// Subtracts `other`, or `None` on overflow.
    #[must_use]
    pub fn checked_sub(self, other: Pence) -> Option<Pence> {
        self.0.checked_sub(other.0).map(Pence)
    }
}

impl fmt::Display for Pence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sign = if self.0 < 0 { "-" } else { "" };
        let abs = self.0.unsigned_abs();
        write!(f, "{sign}£{}.{:02}", abs / 100, abs % 100)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_pounds_and_pence() {
        assert_eq!(Pence::new(600).to_string(), "£6.00");
        assert_eq!(Pence::new(5).to_string(), "£0.05");
        assert_eq!(Pence::new(-1250).to_string(), "-£12.50");
    }

    #[test]
    fn adds_and_subtracts() {
        assert_eq!(
            Pence::new(600).checked_add(Pence::new(600)),
            Some(Pence::new(1200))
        );
        assert_eq!(
            Pence::new(600).checked_sub(Pence::new(1000)),
            Some(Pence::new(-400))
        );
    }

    #[test]
    fn overflow_is_reported_not_wrapped() {
        assert_eq!(Pence::new(i64::MAX).checked_add(Pence::new(1)), None);
        assert_eq!(Pence::new(i64::MIN).checked_sub(Pence::new(1)), None);
    }
}

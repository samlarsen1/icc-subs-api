//! The ledger rule: what a person owes is their charges minus their payments.
//! A payment made in advance leaves the balance negative, which is credit.

use crate::money::Pence;

/// How a payment was received.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaymentMethod {
    /// Confirmed by a signed Stripe webhook.
    Card,
    /// Marked by a coach, admin or treasurer. Always audited.
    Cash,
}

/// One line on a person's ledger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    /// Something owed: a session, a match fee or a membership.
    Charge(Pence),
    /// Money received.
    Payment(Pence, PaymentMethod),
}

/// Where a person stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// Nothing owed and no credit.
    Settled,
    /// The person owes this much.
    Owes(Pence),
    /// The person has paid ahead by this much.
    InCredit(Pence),
}

/// Errors from ledger arithmetic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LedgerError {
    /// Amounts on a ledger are never negative: a refund is its own entry type, added later.
    NegativeAmount,
    /// The total does not fit in 64 bits.
    Overflow,
}

/// Works out a person's standing from their ledger entries.
///
/// # Errors
///
/// Returns [`LedgerError::NegativeAmount`] if any entry is negative, and
/// [`LedgerError::Overflow`] if the running total overflows.
pub fn standing(entries: &[Entry]) -> Result<Standing, LedgerError> {
    let mut owed = Pence::ZERO;
    for entry in entries {
        let (amount, is_charge) = match *entry {
            Entry::Charge(p) => (p, true),
            Entry::Payment(p, _) => (p, false),
        };
        if amount < Pence::ZERO {
            return Err(LedgerError::NegativeAmount);
        }
        owed = if is_charge {
            owed.checked_add(amount)
        } else {
            owed.checked_sub(amount)
        }
        .ok_or(LedgerError::Overflow)?;
    }
    Ok(match owed.value() {
        0 => Standing::Settled,
        v if v > 0 => Standing::Owes(owed),
        v => Standing::InCredit(Pence::new(v.checked_neg().ok_or(LedgerError::Overflow)?)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SESSION: Pence = Pence::new(600);

    #[test]
    fn empty_ledger_is_settled() {
        assert_eq!(standing(&[]), Ok(Standing::Settled));
    }

    #[test]
    fn unpaid_session_is_owed() {
        assert_eq!(
            standing(&[Entry::Charge(SESSION)]),
            Ok(Standing::Owes(SESSION))
        );
    }

    #[test]
    fn card_payment_settles_a_session() {
        let entries = [
            Entry::Charge(SESSION),
            Entry::Payment(SESSION, PaymentMethod::Card),
        ];
        assert_eq!(standing(&entries), Ok(Standing::Settled));
    }

    #[test]
    fn cash_counts_the_same_as_card() {
        let entries = [
            Entry::Charge(SESSION),
            Entry::Payment(SESSION, PaymentMethod::Cash),
        ];
        assert_eq!(standing(&entries), Ok(Standing::Settled));
    }

    #[test]
    fn paying_in_advance_leaves_credit() {
        let entries = [
            Entry::Payment(Pence::new(2000), PaymentMethod::Card),
            Entry::Charge(SESSION),
        ];
        assert_eq!(standing(&entries), Ok(Standing::InCredit(Pence::new(1400))));
    }

    #[test]
    fn negative_amounts_are_rejected() {
        assert_eq!(
            standing(&[Entry::Charge(Pence::new(-1))]),
            Err(LedgerError::NegativeAmount)
        );
        assert_eq!(
            standing(&[Entry::Payment(Pence::new(-1), PaymentMethod::Cash)]),
            Err(LedgerError::NegativeAmount)
        );
    }

    #[test]
    fn overflow_is_an_error() {
        let entries = [
            Entry::Charge(Pence::new(i64::MAX)),
            Entry::Charge(Pence::new(1)),
        ];
        assert_eq!(standing(&entries), Err(LedgerError::Overflow));
    }
}

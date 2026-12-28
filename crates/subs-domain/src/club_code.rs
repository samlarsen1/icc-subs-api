//! The code that lets club families in without waiting for approval.

/// Crockford's base 32: no I, L, O or U, which are easily mistaken for something else.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
/// Eight characters give about a million million codes.
const LENGTH: usize = 8;

/// A club code, such as `K7PM-3QXD`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClubCode(String);

impl ClubCode {
    /// Makes a code from random bytes. `None` if it has only letters or only digits: a mix is
    /// easier to pick out of a message, so try again with new bytes.
    #[must_use]
    pub fn from_random(bytes: [u8; LENGTH]) -> Option<Self> {
        let code: String = bytes
            .iter()
            .filter_map(|byte| ALPHABET.get(usize::from(byte % 32)))
            .map(|byte| char::from(*byte))
            .collect();
        let digits = code.chars().filter(char::is_ascii_digit).count();
        (digits > 0 && digits < LENGTH).then_some(Self(code))
    }

    /// Reads a code as people type it: any case, with or without spaces and dashes, and with
    /// O for 0 or I and L for 1. `None` if it cannot be a code at all.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let mut code = String::new();
        for letter in text.chars() {
            if letter.is_whitespace() || matches!(letter, '-' | '‐' | '‑' | '–' | '—') {
                continue;
            }
            let letter = match letter.to_ascii_uppercase() {
                'O' => '0',
                'I' | 'L' => '1',
                other => other,
            };
            let known = u8::try_from(letter).is_ok_and(|byte| ALPHABET.contains(&byte));
            if !known || code.len() == LENGTH {
                return None;
            }
            code.push(letter);
        }
        (code.len() == LENGTH).then_some(Self(code))
    }

    /// As stored, without the dash.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// As shown to people.
    #[must_use]
    pub fn display(&self) -> String {
        let (first, second) = self.0.split_at(LENGTH / 2);
        format!("{first}-{second}")
    }
}

/// How long to wait after this many wrong codes in a row, in seconds. Short at first, because
/// most mistakes are a slip.
#[must_use]
pub fn wait_seconds(failures: u32) -> i64 {
    match failures {
        0 => 0,
        1 => 5,
        2 => 15,
        3 => 60,
        4 => 5 * 60,
        5 => 15 * 60,
        _ => 60 * 60,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_code_however_it_is_typed() {
        let code = ClubCode::parse("K7PM-3QXD").unwrap();
        assert_eq!(code.as_str(), "K7PM3QXD");
        assert_eq!(code.display(), "K7PM-3QXD");
        for text in ["k7pm3qxd", " K7PM 3QXD\n", "K7PM–3QXD", "k-7-p-m-3-q-x-d"] {
            assert_eq!(ClubCode::parse(text), Some(code.clone()), "text: {text}");
        }
        assert_eq!(ClubCode::parse("OIL0-1234"), ClubCode::parse("0110-1234"));
    }

    #[test]
    fn refuses_text_that_cannot_be_a_code() {
        for text in [
            "",
            "K7PM",
            "K7PM-3QXD-9",
            "K7PM-3QX!",
            "K7PM-3QXU",
            "ÉÉÉÉÉÉÉÉ",
        ] {
            assert_eq!(ClubCode::parse(text), None, "text: {text}");
        }
    }

    #[test]
    fn makes_codes_that_can_be_read_back() {
        let code = ClubCode::from_random([255, 7, 32, 200, 91, 13, 64, 128]).unwrap();
        assert_eq!(ClubCode::parse(&code.display()), Some(code));
        assert_eq!(ClubCode::from_random([10; LENGTH]), None);
        assert_eq!(ClubCode::from_random([1; LENGTH]), None);
    }

    #[test]
    fn makes_each_wrong_guess_wait_longer() {
        assert_eq!(wait_seconds(0), 0);
        for failures in 0..6 {
            assert!(wait_seconds(failures) < wait_seconds(failures + 1));
        }
        assert_eq!(wait_seconds(u32::MAX), 3600);
    }
}

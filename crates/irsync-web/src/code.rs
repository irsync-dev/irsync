//! The one-time setup code: what proves, on the first visit, that the
//! person at the page can read the web admin's log. Eight characters
//! from an alphabet without look-alikes, shown as `XXXX-XXXX`.

/// The characters of a code: digits and capitals, without 0, O, 1, I
/// and L, which are easy to mistake for each other.
pub const ALPHABET: &[u8] = b"23456789ABCDEFGHJKMNPQRSTUVWXYZ";

/// The length of a code, without its dash.
pub const LEN: usize = 8;

/// A setup code.
#[derive(Clone, PartialEq, Eq)]
pub struct SetupCode(String);

impl std::fmt::Debug for SetupCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SetupCode(..)")
    }
}

impl SetupCode {
    /// A new random code.
    pub fn new() -> anyhow::Result<SetupCode> {
        // The largest multiple of the alphabet's size below 256: a byte
        // at or above it is drawn again, so each character is as likely.
        let limit = (256 / ALPHABET.len() * ALPHABET.len()) as u8;
        let mut out = String::with_capacity(LEN);
        while out.len() < LEN {
            let mut buf = [0u8; 16];
            getrandom::fill(&mut buf).map_err(|e| anyhow::anyhow!("no random numbers: {e}"))?;
            for b in buf {
                if b < limit && out.len() < LEN {
                    out.push(ALPHABET[usize::from(b) % ALPHABET.len()] as char);
                }
            }
        }
        Ok(SetupCode(out))
    }

    /// The code as shown: `XXXX-XXXX`.
    pub fn shown(&self) -> String {
        format!("{}-{}", &self.0[..LEN / 2], &self.0[LEN / 2..])
    }

    /// Whether `typed` is this code: case, spaces and dashes do not
    /// matter. Compares every character, however early they differ.
    pub fn matches(&self, typed: &str) -> bool {
        let typed: Vec<u8> = typed
            .bytes()
            .filter(|b| !b.is_ascii_whitespace() && *b != b'-')
            .map(|b| b.to_ascii_uppercase())
            .collect();
        if typed.len() != self.0.len() {
            return false;
        }
        typed
            .iter()
            .zip(self.0.as_bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_has_eight_characters_from_the_alphabet() {
        for _ in 0..200 {
            let c = SetupCode::new().unwrap();
            assert_eq!(c.0.len(), LEN);
            assert!(c.0.bytes().all(|b| ALPHABET.contains(&b)), "{}", c.0);
            let shown = c.shown();
            assert_eq!(shown.len(), LEN + 1);
            assert_eq!(&shown[4..5], "-");
        }
    }

    #[test]
    fn the_alphabet_has_no_look_alikes() {
        for b in b"0O1IL" {
            assert!(!ALPHABET.contains(b), "{}", *b as char);
        }
    }

    #[test]
    fn case_spaces_and_dashes_do_not_matter() {
        let c = SetupCode("4F7K92QD".into());
        assert!(c.matches("4F7K-92QD"));
        assert!(c.matches("4f7k92qd"));
        assert!(c.matches(" 4f7k 92qd "));
        assert!(!c.matches("4F7K-92QE"));
        assert!(!c.matches("4F7K-92Q"));
        assert!(!c.matches(""));
    }
}

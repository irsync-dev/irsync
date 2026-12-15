//! Names as bytes, for Windows: WTF-8.
//!
//! A Windows name is a sequence of 16-bit units that need not be valid
//! UTF-16: NTFS allows a surrogate without its partner. WTF-8 writes a
//! well-formed name as plain UTF-8, so it has the same bytes as on Unix, and
//! an unpaired surrogate in the three-byte form UTF-8 would use for it.
//!
//! Bytes that are not WTF-8 are an error, never repaired. That includes a
//! surrogate pair written as two three-byte forms, so every name has exactly
//! one stored form.
//!
//! This is safe, platform-neutral code, compiled and tested everywhere; only
//! the step between units and an `OsString` is in `platform/windows.rs`.
//! filegen has WTF-8 code of its own, written apart from irsync's and fileset's, so that
//! one bug cannot hide in all of them. The format they must agree on is
//! fixed by the test cases in `testdata/wtf8.txt`, which the tests here
//! read. irsync and fileset keep the same file, and a test holds the copies
//! equal.

#![deny(unsafe_code)]

/// Bytes that are not WTF-8.
#[derive(Debug, PartialEq, Eq)]
pub struct Invalid {
    /// The byte offset of the first bad sequence.
    pub at: usize,
}

/// The first byte of a sequence of each length, before the code point's
/// top bits go in.
const LEAD: [u8; 5] = [0, 0, 0xC0, 0xE0, 0xF0];

/// The smallest code point that needs a sequence of each length; a smaller
/// one in that length is overlong.
const MIN: [u32; 5] = [0, 0, 0x80, 0x800, 0x1_0000];

/// Appends one code point, a surrogate included, as UTF-8 would write it.
fn push_code_point(out: &mut Vec<u8>, cp: u32) {
    let len = match cp {
        0..=0x7F => {
            out.push(cp as u8);
            return;
        }
        0x80..=0x7FF => 2,
        0x800..=0xFFFF => 3,
        _ => 4,
    };
    let mut seq = [0u8; 4];
    let mut rest = cp;
    // The last bytes take six bits each, from the bottom up.
    for byte in seq[1..len].iter_mut().rev() {
        *byte = 0x80 | (rest & 0x3F) as u8;
        rest >>= 6;
    }
    seq[0] = LEAD[len] | rest as u8;
    out.extend_from_slice(&seq[..len]);
}

fn is_high(unit: u16) -> bool {
    unit & 0xFC00 == 0xD800
}

fn is_low(unit: u16) -> bool {
    unit & 0xFC00 == 0xDC00
}

/// The WTF-8 bytes of 16-bit units: a surrogate pair becomes its code point,
/// any other unit, an unpaired surrogate included, is written as a code point
/// of its own.
pub fn encode(units: &[u16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(units.len());
    let mut units = units.iter().copied().peekable();
    while let Some(unit) = units.next() {
        let low = if is_high(unit) {
            units.next_if(|&next| is_low(next))
        } else {
            None
        };
        let cp = match low {
            Some(low) => 0x1_0000 + (((u32::from(unit) & 0x3FF) << 10) | (u32::from(low) & 0x3FF)),
            None => u32::from(unit),
        };
        push_code_point(&mut out, cp);
    }
    out
}

/// The 16-bit units that WTF-8 bytes stand for. Anything [`encode`] cannot
/// have written is [`Invalid`]: overlong forms, cut-short sequences, code
/// points above U+10FFFF, stray bytes, and a high surrogate written in three
/// bytes directly followed by a low one (that pair has a four-byte form).
pub fn decode(bytes: &[u8]) -> Result<Vec<u16>, Invalid> {
    let mut out = Vec::with_capacity(bytes.len());
    // Where the last code point started, if it was a lone high surrogate.
    let mut high_at = None;
    let mut i = 0;
    while i < bytes.len() {
        let bad = Invalid { at: i };
        // The count of leading ones in the first byte is the length, except
        // that a single byte has none and a continuation byte has one.
        let len = match bytes[i].leading_ones() {
            0 => 1,
            n @ 2..=4 => n as usize,
            _ => return Err(bad),
        };
        let seq = bytes.get(i..i + len).ok_or(Invalid { at: i })?;
        // The lead byte's bits after its length and the zero that ends it.
        let mut cp = u32::from(if len == 1 {
            seq[0]
        } else {
            seq[0] & (0xFF >> (len + 1))
        });
        for &byte in &seq[1..] {
            if byte & 0xC0 != 0x80 {
                return Err(bad);
            }
            cp = (cp << 6) | u32::from(byte & 0x3F);
        }
        if cp < MIN[len] || cp > 0x10_FFFF {
            return Err(bad);
        }
        if cp > 0xFFFF {
            let c = cp - 0x1_0000;
            out.extend([0xD800 | (c >> 10) as u16, 0xDC00 | (c & 0x3FF) as u16]);
            high_at = None;
        } else {
            let unit = cp as u16;
            if let (true, Some(at)) = (is_low(unit), high_at) {
                return Err(Invalid { at });
            }
            high_at = is_high(unit).then_some(i);
            out.push(unit);
        }
        i += len;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hex numbers separated by spaces, or `-` for none.
    fn hex<T>(s: &str, parse: fn(&str, u32) -> Result<T, std::num::ParseIntError>) -> Vec<T> {
        if s == "-" {
            return Vec::new();
        }
        s.split_whitespace()
            .map(|h| parse(h, 16).unwrap_or_else(|e| panic!("{h}: {e}")))
            .collect()
    }

    /// The format's test cases, shared with irsync's and the other tool's
    /// WTF-8 code (see the file for its lines).
    #[test]
    fn shared_test_cases() {
        let text = include_str!("../testdata/wtf8.txt");
        let mut cases = 0;
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            cases += 1;
            if let Some(rest) = line.strip_prefix("ok ") {
                let (units, bytes) = rest.split_once('=').expect(line);
                let units = hex(units.trim(), u16::from_str_radix);
                let bytes = hex(bytes.trim(), u8::from_str_radix);
                assert_eq!(encode(&units), bytes, "encode: {line}");
                assert_eq!(decode(&bytes), Ok(units), "decode: {line}");
            } else if let Some(rest) = line.strip_prefix("bad ") {
                let (bytes, at) = rest.split_once('@').expect(line);
                let bytes = hex(bytes.trim(), u8::from_str_radix);
                let at = at.trim().parse().expect(line);
                assert_eq!(decode(&bytes), Err(Invalid { at }), "decode: {line}");
            } else {
                panic!("not a case: {line}");
            }
        }
        assert!(cases > 50, "only {cases} cases read");
    }

    /// A fixed-seed xorshift64, so the test needs no dependency.
    struct XorShift(u64);

    impl XorShift {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
    }

    #[test]
    fn random_units_round_trip() {
        let mut rng = XorShift(0x9E37_79B9_7F4A_7C15);
        for _ in 0..10_000 {
            let len = (rng.next() % 41) as usize;
            let units: Vec<u16> = (0..len)
                .map(|_| {
                    let r = rng.next();
                    if r.is_multiple_of(4) {
                        0xD800 + ((r >> 8) % 0x800) as u16
                    } else {
                        (r >> 8) as u16
                    }
                })
                .collect();
            assert_eq!(decode(&encode(&units)), Ok(units.clone()), "{units:04X?}");
        }
    }

    #[test]
    fn well_formed_names_are_plain_utf8() {
        for s in ["a", "é", "日本", "😀"] {
            assert_eq!(encode(&s.encode_utf16().collect::<Vec<_>>()), s.as_bytes());
            assert_eq!(decode(s.as_bytes()), Ok(s.encode_utf16().collect()));
        }
    }
}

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
//! fileset has WTF-8 code of its own, written apart from irsync's and filegen's, so that
//! one bug cannot hide in all of them. The format they must agree on is
//! fixed by the test cases in `testdata/wtf8.txt`, which the tests here
//! read. irsync and filegen keep the same file, and a test holds the copies
//! equal.

#![deny(unsafe_code)]

/// Bytes that are not WTF-8.
#[derive(Debug, PartialEq, Eq)]
pub struct Invalid {
    /// The byte offset of the first bad sequence.
    pub at: usize,
}

/// The three-byte form of a surrogate (U+D800 to U+DFFF): always `ED`,
/// then the unit's next six bits and its last six.
fn push_surrogate(out: &mut Vec<u8>, unit: u16) {
    out.extend_from_slice(&[
        0xED,
        0x80 | ((unit >> 6) & 0x3F) as u8,
        0x80 | (unit & 0x3F) as u8,
    ]);
}

/// The surrogate whose three-byte form starts `bytes`, if one does.
fn surrogate_at(bytes: &[u8]) -> Option<u16> {
    match bytes {
        [0xED, b1 @ 0xA0..=0xBF, b2 @ 0x80..=0xBF, ..] => {
            Some(0xD000 | (u16::from(b1 & 0x3F) << 6) | u16::from(b2 & 0x3F))
        }
        _ => None,
    }
}

/// The WTF-8 bytes of 16-bit units: a surrogate pair becomes its code point,
/// any other unit, an unpaired surrogate included, is written as a code point
/// of its own.
pub fn encode(units: &[u16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(units.len());
    // std pairs the surrogates and hands back the ones without a partner.
    for unit in char::decode_utf16(units.iter().copied()) {
        match unit {
            Ok(c) => out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
            Err(lone) => push_surrogate(&mut out, lone.unpaired_surrogate()),
        }
    }
    out
}

/// The 16-bit units that WTF-8 bytes stand for. Anything [`encode`] cannot
/// have written is [`Invalid`]: what is not UTF-8, except a surrogate's
/// three-byte form, and a high surrogate's three-byte form directly followed
/// by a low one's (that pair has a four-byte form).
///
/// The bytes are read as UTF-8 by std, which stops at each surrogate, since
/// UTF-8 has none; only those are read here.
pub fn decode(bytes: &[u8]) -> Result<Vec<u16>, Invalid> {
    let mut out = Vec::with_capacity(bytes.len());
    // Where the last thing read started, if it was a lone high surrogate.
    let mut high_at = None;
    let mut i = 0;
    while i < bytes.len() {
        let valid = match std::str::from_utf8(&bytes[i..]) {
            Ok(_) => bytes.len() - i,
            Err(e) => e.valid_up_to(),
        };
        if valid > 0 {
            let text = std::str::from_utf8(&bytes[i..i + valid]).map_err(|_| Invalid { at: i })?;
            out.extend(text.encode_utf16());
            high_at = None;
            i += valid;
            continue;
        }
        let unit = surrogate_at(&bytes[i..]).ok_or(Invalid { at: i })?;
        if (0xDC00..=0xDFFF).contains(&unit) {
            if let Some(at) = high_at {
                return Err(Invalid { at });
            }
            high_at = None;
        } else {
            high_at = Some(i);
        }
        out.push(unit);
        i += 3;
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

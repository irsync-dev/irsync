//! irsync's temporary names: `.irsync.<name>.part` for a file being
//! received and `.irsync.<name>.tmp` for an entry made and renamed into place at once. Every
//! place that makes or recognises one uses these functions.

/// The longest file name irsync creates, in bytes: `NAME_MAX` on Linux,
/// macOS and FreeBSD. On Windows (255 UTF-16 units) a name of this many
/// bytes always fits, since a unit is at least one byte of WTF-8.
pub const NAME_MAX: usize = 255;

/// What every temporary name starts with.
const TEMP_PREFIX: &[u8] = b".irsync.";
/// The suffix of a partial file the receiver resumes into.
const PART_SUFFIX: &[u8] = b".part";
/// The suffix of an entry made under a temporary name and renamed into
/// place at once.
const TMP_SUFFIX: &[u8] = b".tmp";
/// Hex digits of the name hash in a shortened temporary name.
const TEMP_HASH_HEX: usize = 16;

/// irsync's temporary name for `name`: `.irsync.<name><suffix>`. When that
/// would exceed [`NAME_MAX`], `<name>` is cut (on a character boundary if it
/// is UTF-8, or WTF-8 as a Windows name with a lone surrogate is) and `~` plus the first 16 hex digits of its BLAKE3 hash are put
/// before the suffix, so the result fits and two long names that share a
/// prefix still get distinct temporaries. Every temporary irsync makes
/// (`.part` and `.tmp`) comes from here, so the mapping is one place.
pub fn temp_name(name: &[u8], suffix: &[u8]) -> Vec<u8> {
    let plain = TEMP_PREFIX.len() + name.len() + suffix.len();
    let mut out = Vec::with_capacity(plain.min(NAME_MAX));
    out.extend_from_slice(TEMP_PREFIX);
    if plain <= NAME_MAX {
        out.extend_from_slice(name);
    } else {
        let keep = NAME_MAX - TEMP_PREFIX.len() - 1 - TEMP_HASH_HEX - suffix.len();
        let keep = match std::str::from_utf8(name) {
            Ok(s) => (0..=keep)
                .rev()
                .find(|&i| s.is_char_boundary(i))
                .unwrap_or(0),
            // Not UTF-8. A Windows name with a lone surrogate is WTF-8,
            // whose characters start like UTF-8's: step back off the
            // bytes that continue one. Any other name loses at most three
            // bytes more.
            Err(_) => (keep.saturating_sub(3)..=keep)
                .rev()
                .find(|&i| name[i] & 0xC0 != 0x80)
                .unwrap_or(keep),
        };
        out.extend_from_slice(&name[..keep]);
        out.push(b'~');
        out.extend_from_slice(blake3::hash(name).to_hex()[..TEMP_HASH_HEX].as_bytes());
    }
    out.extend_from_slice(suffix);
    out
}

/// Whether a final path component is one of irsync's own temporary names
/// (`.irsync.<name>.part` / `.irsync.<name>.tmp`, possibly shortened). Such
/// names are never listed, never accepted from a peer and never created as
/// destinations.
///
/// In any mix of case, and on every system: a directory that ignores case
/// (NTFS, a Mac volume, FAT, a Linux directory set so) takes
/// `.IRSYNC.x.TMP` for `.irsync.x.tmp`, so a peer could otherwise name
/// a temporary file there, or ask for one (#1233). A name's directory is
/// not asked how it folds: the other side's may fold where this one's does
/// not, and what cannot be told (`Dir::ignores_case`) would have to count
/// as folding anyway. A character outside ASCII counts as the letter a
/// directory may take it for (`ſ` as `s`), by either of the ways
/// [`crate::fs::names`] folds case.
pub fn is_temp_name(name: &[u8]) -> bool {
    fn shaped(name: &[u8]) -> bool {
        name.starts_with(TEMP_PREFIX) && (name.ends_with(PART_SUFFIX) || name.ends_with(TMP_SUFFIX))
    }
    if name.is_ascii() {
        return name.len() >= TEMP_PREFIX.len() + TMP_SUFFIX.len() - 1
            && shaped(&name.to_ascii_lowercase());
    }
    // What is not UTF-8 (on Windows an unpaired surrogate) is no letter.
    let text = String::from_utf8_lossy(name);
    let simple: String = text.chars().map(crate::fs::names::fold).collect();
    let full: String = text.chars().flat_map(crate::fs::names::fold_full).collect();
    shaped(simple.as_bytes()) || shaped(full.as_bytes())
}

/// Whether a final path component has exactly the shape of a receiver's
/// partial file, `.irsync.<name>.part` (the GC removes only these). By
/// exact bytes, unlike [`is_temp_name`]: irsync makes the name in lower
/// case, and the GC removes nothing it did not make.
pub(crate) fn is_part_name(name: &[u8]) -> bool {
    name.len() > TEMP_PREFIX.len() + PART_SUFFIX.len()
        && name.starts_with(TEMP_PREFIX)
        && name.ends_with(PART_SUFFIX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::Folding;

    /// A temporary name is one in any mix of case: a directory that
    /// ignores case takes `.IRSYNC.x.TMP` for `.irsync.x.tmp` (#1233).
    #[test]
    fn a_temporary_name_is_one_in_any_case() {
        for yes in [
            &b".irsync.x.part"[..],
            b".irsync.x.tmp",
            b".IRSYNC.x.PART",
            b".IRSYNC.x.TMP",
            b".Irsync.X.Tmp",
            b".iRsYnC.x.pArT",
            // The two ends share a dot, as before.
            b".IRSYNC.PART",
            b".irsync.tmp",
            // Not UTF-8 in the middle: the ends still count.
            b".IRSYNC.\xff.TMP",
            b".IRSYNC.\xed\xa0\x80.PART",
        ] {
            assert!(is_temp_name(yes), "{:?}", String::from_utf8_lossy(yes));
        }
        for no in [
            &b"irsync.x.part"[..],
            b".irsync.x.parts",
            b".irsync-x.part",
            b".IRSYNC.x.TXT",
            b"x.TMP",
            b".irsync.",
            b".part",
            b"",
            b"\xff",
        ] {
            assert!(!is_temp_name(no), "{:?}", String::from_utf8_lossy(no));
        }
    }

    /// Characters outside ASCII that a directory takes for one of the
    /// letters count too: `\u{17f}` (long s) is `s` to APFS, and
    /// `\u{131}` (dotless i) shares its uppercase with `i`.
    #[test]
    fn a_temporary_name_is_one_in_letters_that_fold_to_its_own() {
        for yes in [
            ".ir\u{17f}ync.x.tmp",
            ".IR\u{17f}YNC.x.PART",
            ".\u{131}rsync.x.part",
            ".irsync.\u{e9}.TMP",
        ] {
            assert!(is_temp_name(yes.as_bytes()), "{yes:?}");
        }
        for no in [
            ".\u{130}rsync.x.tmp",
            ".irsync.x.tm\u{3c0}",
            "\u{2024}irsync.x.tmp",
        ] {
            assert!(!is_temp_name(no.as_bytes()), "{no:?}");
        }
    }

    /// Whatever a directory takes for a temporary name, in any way it
    /// folds names, is a temporary name: every single character that folds
    /// as one of the name's own does, put in that one's place.
    #[test]
    fn no_single_character_makes_a_folded_twin_that_is_missed() {
        use crate::fs::names::name_key;
        let foldings = [
            Folding {
                case: true,
                forms: false,
            },
            Folding {
                case: true,
                forms: true,
            },
        ];
        let own: Vec<char> = ".irsyncpatm".chars().collect();
        let mut twins = 0;
        for folding in foldings {
            let keys: Vec<Vec<u8>> = own
                .iter()
                .map(|l| name_key(l.to_string().as_bytes(), folding))
                .collect();
            for c in (0..=0x10FFFF).filter_map(char::from_u32) {
                let key = name_key(c.encode_utf8(&mut [0; 4]).as_bytes(), folding);
                let Some(l) = keys.iter().position(|k| *k == key).map(|i| own[i]) else {
                    continue;
                };
                for temp in [".irsync.x.tmp", ".irsync.x.part"] {
                    for (at, _) in temp.char_indices().filter(|&(_, t)| t == l) {
                        let twin = format!("{}{c}{}", &temp[..at], &temp[at + 1..]);
                        assert!(is_temp_name(twin.as_bytes()), "{twin:?} {:X}", c as u32);
                        twins += 1;
                    }
                }
            }
        }
        // The letters themselves, in both cases, and a few more.
        assert!(twins > 2 * 2 * 20, "{twins}");
    }

    /// The GC removes only what irsync made, under the name it gave it.
    #[test]
    fn a_part_name_is_matched_exactly() {
        assert!(is_part_name(b".irsync.x.part"));
        assert!(!is_part_name(b".IRSYNC.x.PART"));
        assert!(!is_part_name(b".irsync.part"));
    }
}

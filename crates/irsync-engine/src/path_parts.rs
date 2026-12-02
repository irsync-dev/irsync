//! Splitting a path into where it starts and its components, the same way
//! on every platform, so paths can be compared part by part.

use crate::platform::{os_to_bytes, Platform};
use std::path::Path;

/// Where a path starts, as [`split_path`] reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Start {
    /// A relative path.
    Relative,
    /// A path that starts with a separator: `/srv` on Unix; on Windows
    /// `\srv`, the root of the current drive.
    Root,
    /// Windows only: a drive (`C:`, its letter upper-cased) or a network
    /// share (`\\server\share`), with its root. The extended forms
    /// `\\?\C:\` and `\\?\UNC\server\share\` are the same places and give
    /// the same prefix.
    Prefix(Vec<u8>),
}

/// Where `path` starts and its components on `platform`, with `.` and
/// empty components dropped (`..` is kept, for the caller to judge).
///
/// On Unix only `/` separates, and a path is rooted when it starts with
/// one. On Windows `\` and `/` both separate, and a drive (a letter and
/// `:`, followed by a separator or nothing more) or a network share (two
/// separators, a server and a share) is a component of its own,
/// [`Start::Prefix`]. A drive-relative path (`C:x`) has no drive prefix:
/// its first component is `C:x`. Components are compared exactly (case
/// matters: an NTFS directory can be case-sensitive, so two spellings may
/// be two directories, and matching loosely could reach one that was not
/// exported); only a drive letter is upper-cased, as it never names a
/// directory.
pub fn split_path(path: &[u8], platform: Platform) -> (Start, Vec<&[u8]>) {
    let keep = |c: &&[u8]| !c.is_empty() && *c != b".";
    match platform {
        Platform::Unix => {
            let start = if path.first() == Some(&b'/') {
                Start::Root
            } else {
                Start::Relative
            };
            (start, path.split(|&b| b == b'/').filter(keep).collect())
        }
        Platform::Windows => {
            let sep = |b: &u8| platform.is_separator(*b);
            let (start, rest) = windows_start(path, &sep);
            (start, rest.split(sep).filter(keep).collect())
        }
    }
}

/// A drive at the start of `path` (a letter and `:`, then a separator or
/// the end): its prefix, upper-cased, and what follows it.
fn drive<'p>(path: &'p [u8], sep: &impl Fn(&u8) -> bool) -> Option<(Vec<u8>, &'p [u8])> {
    match path {
        [l, b':', rest @ ..] if l.is_ascii_alphabetic() && rest.first().is_none_or(sep) => {
            Some((vec![l.to_ascii_uppercase(), b':'], rest))
        }
        _ => None,
    }
}

/// [`split_path`]'s start of a Windows path, and the rest of the path.
fn windows_start<'p>(path: &'p [u8], sep: &impl Fn(&u8) -> bool) -> (Start, &'p [u8]) {
    if let Some((d, rest)) = drive(path, sep) {
        return (Start::Prefix(d), rest);
    }
    match path {
        [a, b, rest @ ..] if sep(a) && sep(b) => {
            let (first, after) = first_and_rest(rest, sep);
            if first != b"?" && first != b"." {
                return unc(rest, sep);
            }
            // `\\?\C:\`, `\\?\UNC\server\share\` or a device (`\\.\name`).
            // The extended drive form folds to the plain drive. That is
            // safe because the daemon never opens the request's spelling:
            // it opens the export's own configured path and the checked
            // components below it (`containing` gives `rel` from the parts).
            if let Some((d, rest)) = drive(after, sep) {
                return (Start::Prefix(d), rest);
            }
            let (kind, after_kind) = first_and_rest(after, sep);
            if kind.eq_ignore_ascii_case(b"UNC") {
                return unc(after_kind, sep);
            }
            let mut p = br"\\".to_vec();
            p.extend_from_slice(first);
            p.push(b'\\');
            p.extend_from_slice(kind);
            (Start::Prefix(p), after_kind)
        }
        [a, ..] if sep(a) => (Start::Root, path),
        _ => (Start::Relative, path),
    }
}

/// The first component of `path` and what follows its separator.
fn first_and_rest<'p>(path: &'p [u8], sep: &impl Fn(&u8) -> bool) -> (&'p [u8], &'p [u8]) {
    match path.iter().position(sep) {
        Some(i) => (&path[..i], &path[i + 1..]),
        None => (path, &[]),
    }
}

/// `server`, `share` and the rest of a network path: `\\server\share`.
fn unc<'p>(path: &'p [u8], sep: &impl Fn(&u8) -> bool) -> (Start, &'p [u8]) {
    let (server, after) = first_and_rest(path, sep);
    let (share, rest) = first_and_rest(after, sep);
    let mut p = br"\\".to_vec();
    p.extend_from_slice(server);
    if !share.is_empty() {
        p.push(b'\\');
        p.extend_from_slice(share);
    }
    (Start::Prefix(p), rest)
}

/// Component-wise, with `.` and empty components dropped (an export path
/// may be written `/srv/photos/`), as [`split_path`] reads it. On Unix
/// that is the path split at each `/`, whether it starts with one or not.
/// On Windows a drive, a share or a leading separator is the first
/// component (`C:`, `\\server\share`, `\`), so paths on two drives never
/// share a prefix.
pub fn parts_of(p: &Path) -> Vec<Vec<u8>> {
    parts_for(&os_to_bytes(p.as_os_str()), Platform::CURRENT)
}

/// [`parts_of`] the bytes of a path on `platform`.
fn parts_for(path: &[u8], platform: Platform) -> Vec<Vec<u8>> {
    let (start, parts) = split_path(path, platform);
    let first = match (platform, start) {
        (Platform::Windows, Start::Root) => Some(vec![b'\\']),
        (Platform::Windows, Start::Prefix(p)) => Some(p),
        _ => None,
    };
    first
        .into_iter()
        .chain(parts.into_iter().map(<[u8]>::to_vec))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(p: &str, platform: Platform) -> Vec<String> {
        parts_for(p.as_bytes(), platform)
            .into_iter()
            .map(|c| String::from_utf8(c).unwrap())
            .collect()
    }

    #[test]
    fn unix_splits_at_each_slash_and_nothing_else() {
        let u = Platform::Unix;
        assert_eq!(parts("/srv/photos", u), ["srv", "photos"]);
        assert_eq!(parts("/srv//./photos/", u), ["srv", "photos"]);
        assert_eq!(parts("srv/photos", u), ["srv", "photos"]);
        assert_eq!(parts("/a/../b", u), ["a", "..", "b"]);
        assert_eq!(parts(r"C:\srv\photos", u), [r"C:\srv\photos"]);
        assert_eq!(parts("c:/x", u), ["c:", "x"]);
        assert_eq!(parts("/", u), Vec::<String>::new());
        assert_eq!(split_path(b"/x", u), (Start::Root, vec![&b"x"[..]]));
        assert_eq!(split_path(b"x", u).0, Start::Relative);
        assert_eq!(split_path(br"\\s\x", u).0, Start::Relative);
    }

    #[test]
    fn windows_splits_at_both_separators_with_the_drive_or_share_first() {
        let w = Platform::Windows;
        assert_eq!(parts(r"C:\srv\photos", w), ["C:", "srv", "photos"]);
        assert_eq!(parts(r"C:\srv\photos\T", w), ["C:", "srv", "photos", "T"]);
        assert_eq!(parts("c:/srv//./photos/", w), ["C:", "srv", "photos"]);
        assert_eq!(parts(r"C:\srv/photos", w), ["C:", "srv", "photos"]);
        assert_eq!(parts(r"C:\", w), ["C:"]);
        assert_eq!(parts("C:", w), ["C:"]);
        // The extended forms are the same places.
        assert_eq!(parts(r"\\?\C:\srv\photos", w), ["C:", "srv", "photos"]);
        assert_eq!(parts(r"\\server\share\x", w), [r"\\server\share", "x"]);
        assert_eq!(parts(r"//server/share/x", w), [r"\\server\share", "x"]);
        assert_eq!(
            parts(r"\\?\UNC\server\share\x", w),
            [r"\\server\share", "x"]
        );
        assert_eq!(parts(r"\\.\pipe\x", w), [r"\\.\pipe", "x"]);
        // Rooted on the current drive: not the same as any drive.
        assert_eq!(parts(r"\srv\photos", w), [r"\", "srv", "photos"]);
        assert_eq!(parts("/srv/photos", w), [r"\", "srv", "photos"]);
        // Drive-relative: no drive prefix.
        assert_eq!(parts(r"C:x\y", w), ["C:x", "y"]);
        // Case is kept, except the drive letter's.
        assert_eq!(parts(r"d:\Srv\photos", w), ["D:", "Srv", "photos"]);
        assert_ne!(parts(r"C:\srv", w), parts(r"C:\SRV", w));
        assert_eq!(parts("rel/a", w), ["rel", "a"]);
    }

    #[test]
    fn an_export_below_a_windows_root_contains_the_paths_below_it() {
        let w = Platform::Windows;
        let export = parts(r"C:\Users\d\srv\m", w);
        let target = parts(r"C:\Users\d\srv\m\T", w);
        assert_eq!(&target[..export.len()], &export[..]);
        let other_drive = parts(r"D:\Users\d\srv\m\T", w);
        assert_ne!(&other_drive[..export.len()], &export[..]);
    }
}

//! How Windows reads the start of a symlink's target: the one place that
//! sorts a target into its kind. What decides whether a link is made (the
//! engine's `link_target_refused`), what it is made as (the receiver's
//! `link_kind`) and the name Windows follows for it ([`native_substitute`])
//! all ask [`kind`], so they cannot come to disagree about a target.
//!
//! Nothing here calls the system, so it is built and tested on every
//! platform.

use crate::Platform;

/// What the start of a symlink's target makes it, as the system that
/// follows the link reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkTargetKind {
    /// From the link's directory: `x`, `..\x`, and anything no other
    /// kind takes (`1:\x`, the empty target).
    Relative,
    /// From the root of the volume the link is on: `\x`. On Unix, any
    /// absolute target.
    Rooted,
    /// From a drive's current directory, the process's: `C:x`, `C:`.
    DriveRelative,
    /// On a drive: `C:\x`.
    DriveAbsolute,
    /// The long form of a path on a drive: `\\?\C:\x`.
    LongDrive,
    /// A network path: two separators and a server, `\\server\share`.
    Network,
    /// Any other name after `\\?\` or `\\.\`: `\\?\UNC\…`,
    /// `\\?\Volume{…}\…`, `\\.\pipe\…`, and `\\?\C:x`, which is no
    /// long form.
    Device,
    /// A native path, as the kernel names it: `\??\C:\x`.
    Native,
}

impl LinkTargetKind {
    /// Whether following a link to such a target could make this system
    /// open a network or device path: such a link from a peer is not made.
    pub fn is_network_or_device(self) -> bool {
        matches!(self, Self::Network | Self::Device | Self::Native)
    }
}

/// The kind of `target` on `platform`. The units are bytes (WTF-8) or
/// UTF-16: only ASCII decides.
///
/// On Windows `/` is read as `\`, as the link is made, so `//?/C:/x` is
/// the long form of `C:\x`. On Unix a target is [`Rooted`] when it starts
/// with `/` and [`Relative`] otherwise.
///
/// [`Rooted`]: LinkTargetKind::Rooted
/// [`Relative`]: LinkTargetKind::Relative
pub fn kind<T: Copy + Into<u32>>(target: &[T], platform: Platform) -> LinkTargetKind {
    use LinkTargetKind::*;
    let at = |i: usize| target.get(i).map(|&u| u.into());
    let is = |i: usize, c: u8| at(i) == Some(u32::from(c));
    if platform == Platform::Unix {
        return if is(0, b'/') { Rooted } else { Relative };
    }
    let sep = |i: usize| is(i, b'\\') || is(i, b'/');
    let drive = |i: usize| {
        at(i).is_some_and(|u| u8::try_from(u).is_ok_and(|b| b.is_ascii_alphabetic()))
            && is(i + 1, b':')
    };
    if sep(0) && sep(1) {
        if !((is(2, b'?') || is(2, b'.')) && sep(3)) {
            Network
        } else if is(2, b'?') && drive(4) && sep(6) {
            LongDrive
        } else {
            Device
        }
    } else if sep(0) && is(1, b'?') && is(2, b'?') && sep(3) {
        Native
    } else if sep(0) {
        Rooted
    } else if drive(0) {
        if sep(2) {
            DriveAbsolute
        } else {
            DriveRelative
        }
    } else {
        Relative
    }
}

/// The substitute name Windows follows for the absolute `target` as given
/// (`C:\x`, `\\?\C:\x`, `\\.\C:\x`, `\??\C:\x` or `\\server\share\x`), with
/// `/` as `\`; `None` for a target that is relative, rooted without a
/// drive or relative to a drive, which Windows follows as written.
pub fn native_substitute(target: &[u16]) -> Option<Vec<u16>> {
    use LinkTargetKind::*;
    let t = backslashed(target);
    let with = |prefix: &str, rest: &[u16]| {
        prefix
            .encode_utf16()
            .chain(rest.iter().copied())
            .collect::<Vec<u16>>()
    };
    match kind(target, Platform::Windows) {
        Relative | Rooted | DriveRelative => None,
        DriveAbsolute => Some(with("\\??\\", &t)),
        LongDrive | Device => Some(with("\\??\\", &t[4..])),
        Network => Some(with("\\??\\UNC\\", &t[2..])),
        Native => Some(t),
    }
}

/// `target` with every `/` as `\`, the only separator Windows follows in
/// a link.
pub fn backslashed(target: &[u16]) -> Vec<u16> {
    target
        .iter()
        .map(|&u| {
            if u == u16::from(b'/') {
                u16::from(b'\\')
            } else {
                u
            }
        })
        .collect()
}

/// Targets of every kind as Windows reads them, each written in more than
/// one way, for the tests of whatever decides by kind, in this crate and
/// in others.
#[doc(hidden)]
pub const WINDOWS_EXAMPLES: &[(&str, LinkTargetKind)] = &[
    ("", LinkTargetKind::Relative),
    ("y", LinkTargetKind::Relative),
    (r"..\y", LinkTargetKind::Relative),
    ("../y", LinkTargetKind::Relative),
    ("??/x", LinkTargetKind::Relative),
    (r"1:\x", LinkTargetKind::Relative),
    (r"a\C:\b", LinkTargetKind::Relative),
    (":", LinkTargetKind::Relative),
    (r"\x", LinkTargetKind::Rooted),
    ("/etc/hosts", LinkTargetKind::Rooted),
    (r"\?", LinkTargetKind::Rooted),
    (r"\??", LinkTargetKind::Rooted),
    (r"\?\C:\x", LinkTargetKind::Rooted),
    (r"\", LinkTargetKind::Rooted),
    ("C:", LinkTargetKind::DriveRelative),
    ("C:x", LinkTargetKind::DriveRelative),
    (r"z:..\x", LinkTargetKind::DriveRelative),
    (r"C:\x", LinkTargetKind::DriveAbsolute),
    ("C:/x", LinkTargetKind::DriveAbsolute),
    (r"z:\", LinkTargetKind::DriveAbsolute),
    (r"\\?\C:\x", LinkTargetKind::LongDrive),
    (r"\\?\z:\", LinkTargetKind::LongDrive),
    ("//?/C:/x", LinkTargetKind::LongDrive),
    (r"/\?/C:\x", LinkTargetKind::LongDrive),
    (r"\\server\share\x", LinkTargetKind::Network),
    ("//server/share", LinkTargetKind::Network),
    (r"\/server", LinkTargetKind::Network),
    (r"/\server", LinkTargetKind::Network),
    (r"\\127.0.0.1\C$\x", LinkTargetKind::Network),
    (r"\\", LinkTargetKind::Network),
    (r"\\?", LinkTargetKind::Network),
    (r"\\.", LinkTargetKind::Network),
    (r"\\?x\C:\x", LinkTargetKind::Network),
    (r"\\?\UNC\server\share\x", LinkTargetKind::Device),
    ("//?/UNC/server/share", LinkTargetKind::Device),
    (
        r"\\?\Volume{0f1e2d3c-0000-0000-0000-000000000000}\x",
        LinkTargetKind::Device,
    ),
    (
        r"\\?\GLOBALROOT\Device\HarddiskVolume1\x",
        LinkTargetKind::Device,
    ),
    (r"\\?\C:", LinkTargetKind::Device),
    (r"\\?\C:x", LinkTargetKind::Device),
    (r"\\?\1:\x", LinkTargetKind::Device),
    (r"\\?\", LinkTargetKind::Device),
    (r"\\.\C:\x", LinkTargetKind::Device),
    ("//./C:/x", LinkTargetKind::Device),
    (r"\\.\pipe\x", LinkTargetKind::Device),
    (r"\??\C:\x", LinkTargetKind::Native),
    ("/??/C:/x", LinkTargetKind::Native),
    (r"\??\UNC\server\share", LinkTargetKind::Native),
    (r"\??\", LinkTargetKind::Native),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn units(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn bytes_and_utf16_units_are_sorted_alike() {
        for &(target, want) in WINDOWS_EXAMPLES {
            assert_eq!(
                kind(target.as_bytes(), Platform::Windows),
                want,
                "{target:?}"
            );
            assert_eq!(kind(&units(target), Platform::Windows), want, "{target:?}");
        }
    }

    #[test]
    fn every_kind_has_an_example() {
        use LinkTargetKind::*;
        for k in [
            Relative,
            Rooted,
            DriveRelative,
            DriveAbsolute,
            LongDrive,
            Network,
            Device,
            Native,
        ] {
            assert!(WINDOWS_EXAMPLES.iter().any(|&(_, have)| have == k), "{k:?}");
        }
    }

    #[test]
    fn unix_knows_absolute_and_relative_only() {
        for &(target, _) in WINDOWS_EXAMPLES {
            let want = if target.starts_with('/') {
                LinkTargetKind::Rooted
            } else {
                LinkTargetKind::Relative
            };
            assert_eq!(kind(target.as_bytes(), Platform::Unix), want, "{target:?}");
        }
    }

    /// A unit above ASCII whose low byte is a letter, a separator or a
    /// colon is none of them.
    #[test]
    fn a_wide_unit_is_never_taken_for_ascii() {
        let wide = |c: u8| 0x100 + u16::from(c);
        let drive = [wide(b'C'), u16::from(b':'), u16::from(b'\\')];
        assert_eq!(kind(&drive, Platform::Windows), LinkTargetKind::Relative);
        let colon = [u16::from(b'C'), wide(b':'), u16::from(b'\\')];
        assert_eq!(kind(&colon, Platform::Windows), LinkTargetKind::Relative);
        let seps = [wide(b'\\'), wide(b'\\'), u16::from(b's')];
        assert_eq!(kind(&seps, Platform::Windows), LinkTargetKind::Relative);
        assert_eq!(native_substitute(&drive), None);
    }

    /// The substitute name of every example: none for a target Windows
    /// follows as written, else a native path, under `\??\`, that names a
    /// drive exactly when the kind is one on a drive.
    #[test]
    fn the_substitute_name_goes_by_kind() {
        use LinkTargetKind::*;
        for &(target, k) in WINDOWS_EXAMPLES {
            let substitute = native_substitute(&units(target));
            let Some(substitute) = substitute else {
                assert!(matches!(k, Relative | Rooted | DriveRelative), "{target:?}");
                continue;
            };
            let substitute = String::from_utf16(&substitute).unwrap();
            assert!(substitute.starts_with("\\??\\"), "{target:?}");
            assert!(!substitute.contains('/'), "{target:?}");
            match k {
                DriveAbsolute | LongDrive => {
                    assert_eq!(
                        kind(&substitute.as_bytes()[4..], Platform::Windows),
                        DriveAbsolute,
                        "{target:?}"
                    );
                }
                Network => assert!(substitute.starts_with("\\??\\UNC\\"), "{target:?}"),
                Device | Native => {}
                Relative | Rooted | DriveRelative => panic!("{target:?}: {substitute:?}"),
            }
        }
        let sub = |t: &str| native_substitute(&units(t)).map(|s| String::from_utf16(&s).unwrap());
        assert_eq!(sub("C:/x").as_deref(), Some(r"\??\C:\x"));
        assert_eq!(sub("//?/C:/x").as_deref(), Some(r"\??\C:\x"));
        assert_eq!(sub(r"\\.\pipe\x").as_deref(), Some(r"\??\pipe\x"));
        assert_eq!(
            sub("//server/share").as_deref(),
            Some(r"\??\UNC\server\share")
        );
        assert_eq!(sub("/??/C:/x").as_deref(), Some(r"\??\C:\x"));
    }
}

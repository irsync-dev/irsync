//! A manifest made on the other platform: what irsync makes of an entry when it
//! copies between Unix and Windows, so `check` compares a copy with what it
//! should be. These rules follow irsync's (`book/src/reference/limitations.md`,
//! "Between Unix and Windows"); fileset keeps its own, and shares no code
//! with irsync.

use crate::compare::Field;
use crate::model::{Entry, Kind};
use crate::platform::Platform;

/// The fields irsync never carries between Unix and Windows, left out of a
/// check across the two whatever the tier; `--require` puts one back.
pub const NEVER_CARRIED: [Field; 5] = [
    Field::Mode,
    Field::Uid,
    Field::Gid,
    Field::Nlink,
    Field::Xattr,
];

/// The earliest time NTFS holds, as `(sec, nsec)` since the Unix epoch:
/// 1601-01-01 and one step of 100 ns.
const NTFS_MIN: (i64, u32) = (-11_644_473_600, 100);

/// The latest time NTFS holds: `i64::MAX` steps of 100 ns after 1601.
const NTFS_MAX: (i64, u32) = (910_692_730_085, 477_580_700);

/// Turns `e`, recorded on `manifest`, into what irsync makes of it on
/// `running`: on Windows its time cut to steps of 100 ns and moved into the
/// range NTFS holds; a relative symlink target with its separators turned
/// into this system's; a symlink's size as this system reports it. Nothing
/// changes when the two are the same.
pub fn as_on(manifest: Platform, running: Platform, e: &mut Entry) {
    if manifest == running {
        return;
    }
    if running == Platform::Windows {
        let cut = (e.mtime.sec, e.mtime.nsec - e.mtime.nsec % 100);
        (e.mtime.sec, e.mtime.nsec) = cut.clamp(NTFS_MIN, NTFS_MAX);
    }
    if e.kind != Kind::Symlink {
        return;
    }
    if let Some(t) = &mut e.target {
        if relative_on(manifest, t) {
            let (from, to) = match running {
                Platform::Windows => (b'/', b'\\'),
                Platform::Unix => (b'\\', b'/'),
            };
            for b in t.iter_mut().filter(|b| **b == from) {
                *b = to;
            }
        }
    }
    // Unix gives a symlink the length of its target as its size, Windows 0.
    e.size = match running {
        Platform::Unix => e.target.as_ref().map_or(0, |t| t.len() as u64),
        Platform::Windows => 0,
    };
}

/// Whether an entry of `kind` cannot exist on `running`: irsync skips
/// FIFOs, sockets and devices on its way to Windows, and the sync succeeds.
pub fn not_possible(running: Platform, kind: Kind) -> bool {
    running == Platform::Windows
        && matches!(
            kind,
            Kind::Fifo | Kind::Socket | Kind::CharDev | Kind::BlockDev
        )
}

/// Whether `target` is relative as a system of kind `p` reads it: on Unix it
/// does not start with `/`; on Windows not with `\\`, `/` or a drive letter
/// and `:`.
fn relative_on(p: Platform, target: &[u8]) -> bool {
    match p {
        Platform::Unix => !target.starts_with(b"/"),
        Platform::Windows => {
            let drive = target.len() >= 2 && target[0].is_ascii_alphabetic() && target[1] == b':';
            !(target.starts_with(b"\\") || target.starts_with(b"/") || drive)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Flags, Timespec};
    use Platform::{Unix, Windows};

    fn ent(kind: Kind, nsec: u32, target: Option<&[u8]>, size: u64) -> Entry {
        Entry {
            kind,
            mode: 0o640,
            uid: 1000,
            gid: 1000,
            size,
            nlink: 1,
            ino: 1,
            dev: 1,
            rdev: 0,
            mtime: Timespec { sec: 100, nsec },
            ctime: Timespec { sec: 100, nsec },
            blake3: None,
            target: target.map(<[u8]>::to_vec),
            xattrs: vec![],
            flags: Flags::default(),
            generation: 0,
        }
    }

    fn on(manifest: Platform, running: Platform, mut e: Entry) -> Entry {
        as_on(manifest, running, &mut e);
        e
    }

    #[test]
    fn same_platform_changes_nothing() {
        for p in [Unix, Windows] {
            let e = ent(Kind::Symlink, 123_456_789, Some(b"a/b"), 3);
            assert_eq!(on(p, p, e.clone()), e);
        }
    }

    #[test]
    fn to_windows_cuts_time() {
        let e = on(Unix, Windows, ent(Kind::File, 123_456_789, None, 3));
        assert_eq!(
            e.mtime,
            Timespec {
                sec: 100,
                nsec: 123_456_700
            }
        );
        let mut early = ent(Kind::File, 5, None, 3);
        early.mtime.sec = -20_000_000_000;
        let early = on(Unix, Windows, early);
        assert_eq!(
            early.mtime,
            Timespec {
                sec: -11_644_473_600,
                nsec: 100
            }
        );
        let mut late = ent(Kind::File, 999_999_999, None, 3);
        late.mtime.sec = i64::MAX;
        let late = on(Unix, Windows, late);
        assert_eq!(
            late.mtime,
            Timespec {
                sec: 910_692_730_085,
                nsec: 477_580_700
            }
        );
    }

    #[test]
    fn to_unix_keeps_time() {
        let e = on(Windows, Unix, ent(Kind::File, 123_456_700, None, 3));
        assert_eq!(
            e.mtime,
            Timespec {
                sec: 100,
                nsec: 123_456_700
            }
        );
    }

    #[test]
    fn relative_targets_swap() {
        let e = on(Unix, Windows, ent(Kind::Symlink, 0, Some(b"../a/b"), 6));
        assert_eq!(e.target.as_deref(), Some(&b"..\\a\\b"[..]));
        let e = on(Windows, Unix, ent(Kind::Symlink, 0, Some(b"..\\a\\b"), 0));
        assert_eq!(e.target.as_deref(), Some(&b"../a/b"[..]));
    }

    #[test]
    fn absolute_targets_stay() {
        let e = on(Unix, Windows, ent(Kind::Symlink, 0, Some(b"/etc/x"), 6));
        assert_eq!(e.target.as_deref(), Some(&b"/etc/x"[..]));
        for t in [&b"C:\\x"[..], b"\\\\srv\\s", b"/x"] {
            let e = on(Windows, Unix, ent(Kind::Symlink, 0, Some(t), 0));
            assert_eq!(e.target.as_deref(), Some(t));
        }
    }

    #[test]
    fn symlink_size_follows_this_system() {
        let e = on(Unix, Windows, ent(Kind::Symlink, 0, Some(b"abcd"), 4));
        assert_eq!(e.size, 0);
        let e = on(Windows, Unix, ent(Kind::Symlink, 0, Some(b"a\\bc"), 0));
        assert_eq!(e.size, 4);
        // Not a symlink: the size is the content's, kept.
        let e = on(Windows, Unix, ent(Kind::File, 0, None, 7));
        assert_eq!(e.size, 7);
    }

    #[test]
    fn special_files_not_possible_on_windows_only() {
        for k in [Kind::Fifo, Kind::Socket, Kind::CharDev, Kind::BlockDev] {
            assert!(not_possible(Windows, k), "{k:?}");
            assert!(!not_possible(Unix, k), "{k:?}");
        }
        for k in [Kind::File, Kind::Dir, Kind::Symlink, Kind::Other] {
            assert!(!not_possible(Windows, k), "{k:?}");
        }
    }

    #[test]
    fn never_carried_is_what_irsync_does_not_carry() {
        assert_eq!(
            NEVER_CARRIED,
            [
                Field::Mode,
                Field::Uid,
                Field::Gid,
                Field::Nlink,
                Field::Xattr
            ]
        );
    }
}

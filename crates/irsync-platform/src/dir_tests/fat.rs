//! FAT32 and exFAT on Unix, on real volumes: what the root check says about
//! one, what a link gets there, and how a time comes back. Each system has
//! a driver of its own, so what differs between them is spelled out per
//! system here, and a driver that changes its answer fails the test (#1304).
//! The volumes are those `IRSYNC_TEST_EXFAT` and `IRSYNC_TEST_FAT32` name
//! a directory on; CI makes them on Linux and macOS. Nothing runs this on
//! FreeBSD yet, so its answers here are what the code assumes.

use std::path::PathBuf;

use super::*;

/// The volumes named by `IRSYNC_TEST_EXFAT` and `IRSYNC_TEST_FAT32`, each
/// a directory on a volume of that file system, with the file system's
/// name. One not set is left out, said so.
fn test_volumes() -> Vec<(&'static str, PathBuf)> {
    let mut v = Vec::new();
    for (var, fs) in [
        ("IRSYNC_TEST_EXFAT", "exFAT"),
        ("IRSYNC_TEST_FAT32", "FAT32"),
    ] {
        match std::env::var_os(var) {
            Some(p) if !p.is_empty() => v.push((fs, PathBuf::from(p))),
            _ => eprintln!("skipping: {fs}, as {var} names no directory on such a volume"),
        }
    }
    v
}

/// The names in `d`, sorted, without the `._NAME` files macOS keeps
/// extended attributes in there.
fn names(d: &Dir) -> Vec<Vec<u8>> {
    let mut v = d.list().unwrap();
    v.retain(|n| !n.starts_with(b"._"));
    v.sort();
    v
}

/// macOS makes symlinks on these volumes, in a way of its own; Linux and
/// FreeBSD refuse them.
const MAKES_SYMLINKS: bool = cfg!(target_os = "macos");

/// What the system's driver says for a link it refuses, before `Dir`
/// turns it into "not supported".
const REFUSAL: i32 = if cfg!(target_os = "linux") {
    nix::libc::EPERM
} else {
    nix::libc::ENOTSUP
};

/// The root check knows the volume: no links, no permissions, and the
/// rounding of this system's driver. macOS also keeps `._NAME` files
/// there and lists names in another Unicode form. A root still to be made
/// is judged where it would be.
#[test]
fn the_root_check_knows_exfat_and_fat32() {
    for (fs, base) in test_volumes() {
        let t = tempfile::tempdir_in(&base).unwrap();
        assert_eq!(
            testutil::file_system_name(t.path()).unwrap(),
            fs,
            "{base:?}"
        );
        let times = match fs {
            "exFAT" => Times::FatHundredths,
            _ => Times::FatDown,
        };
        let mac = cfg!(target_os = "macos");
        let volume = Volume {
            times,
            no_links: true,
            no_perms: true,
            side_files: mac,
            rewrites_forms: mac,
        };
        assert_eq!(check_root(t.path()).unwrap(), volume, "{fs}");
        let later = t.path().join("not").join("yet");
        assert_eq!(check_root(&later).unwrap(), volume, "{fs}");
        let d = Dir::open_root(t.path()).unwrap();
        assert_eq!(check_root_dir(&d, t.path()).unwrap(), volume, "{fs}");
    }
}

/// A hard link is refused as not supported, in the words Windows uses, and
/// so is a symlink where the system makes none. Neither leaves anything
/// behind. Where the system does make a symlink, it reads back.
#[test]
fn links_on_exfat_and_fat32_are_not_supported() {
    for (fs, base) in test_volumes() {
        let t = tempfile::tempdir_in(&base).unwrap();
        let d = Dir::open_root(t.path()).unwrap();
        drop(d.open_file(b"file", NEW).unwrap());

        // What the driver itself says, which `link_error` goes by.
        let raw = std::fs::hard_link(t.path().join("file"), t.path().join("raw")).unwrap_err();
        assert_eq!(raw.raw_os_error(), Some(REFUSAL), "{fs}: {raw}");
        let e = d.hard_link(b"twin", &d, b"file").unwrap_err();
        assert_eq!(cause(&e), Cause::NotSupported, "{fs}: {e}");
        assert_eq!(
            e.to_string(),
            "this volume cannot hold hard links (exFAT and FAT32 have none)",
            "{fs}"
        );
        // A file that is not there keeps its own error.
        let e = d.hard_link(b"twin", &d, b"missing").unwrap_err();
        assert_eq!(cause(&e), Cause::NotThere, "{fs}: {e}");

        if MAKES_SYMLINKS {
            d.symlink(b"link", b"file", LinkKind::File).unwrap();
            assert_eq!(d.stat(b"link").unwrap().kind, Kind::Symlink, "{fs}");
            assert_eq!(d.read_link(b"link").unwrap(), b"file", "{fs}");
            d.remove_file(b"link").unwrap();
        } else {
            let raw = testutil::symlink(Path::new("file"), &t.path().join("raw")).unwrap_err();
            assert_eq!(raw.raw_os_error(), Some(REFUSAL), "{fs}: {raw}");
            for kind in [LinkKind::File, LinkKind::Dir] {
                let e = d.symlink(b"link", b"file", kind).unwrap_err();
                assert_eq!(cause(&e), Cause::NotSupported, "{fs}: {e}");
                assert_eq!(
                    e.to_string(),
                    "this volume cannot hold symlinks (exFAT and FAT32 have none)",
                    "{fs}"
                );
            }
        }
        assert_eq!(names(&d), [b"file".to_vec()], "{fs}");
    }
}

/// A time comes back rounded down as [`Times`] says: to 2 seconds on FAT32,
/// to 10 ms on exFAT. One that fits is kept as it is, and a directory's
/// time is kept like a file's.
#[test]
fn times_on_exfat_and_fat32_are_rounded_down() {
    for (fs, base) in test_volumes() {
        let t = tempfile::tempdir_in(&base).unwrap();
        let d = Dir::open_root(t.path()).unwrap();
        drop(d.open_file(b"file", NEW).unwrap());
        d.create_dir(b"dir", 0o700).unwrap();
        let cases: [((i64, u32), (i64, u32)); 4] = match fs {
            "exFAT" => [
                ((1_500_000_001, 123_456_700), (1_500_000_001, 120_000_000)),
                ((1_500_000_001, 999_999_999), (1_500_000_001, 990_000_000)),
                ((1_500_000_000, 9_999_999), (1_500_000_000, 0)),
                ((1_500_000_003, 250_000_000), (1_500_000_003, 250_000_000)),
            ],
            _ => [
                ((1_500_000_001, 123_456_700), (1_500_000_000, 0)),
                ((1_500_000_001, 999_999_999), (1_500_000_000, 0)),
                ((1_500_000_002, 1), (1_500_000_002, 0)),
                ((1_500_000_004, 0), (1_500_000_004, 0)),
            ],
        };
        for (set, kept) in cases {
            for name in [&b"file"[..], b"dir"] {
                d.set_mtime(name, set).unwrap();
                assert_eq!(
                    d.stat(name).unwrap().mtime,
                    kept,
                    "{fs}: {} set to {set:?}",
                    String::from_utf8_lossy(name)
                );
            }
        }
        let file = d.open_file(b"file", READ).unwrap();
        set_mtime_file(&file, cases[0].0).unwrap();
        drop(file);
        assert_eq!(d.stat(b"file").unwrap().mtime, cases[0].1, "{fs}");
    }
}

//! The seal of a redb manifest (DRAFT-537-sealed-manifests): every run that writes a
//! manifest seals it, unless told not to; a seal that is missing or does not match is a
//! warning, and an error with --require-seal.

use std::path::Path;
use std::process::Command;

use fileset::store::{REDB_NAME, SQLITE_NAME};

/// The stores that seal, and the name of their manifest.
const SEALED: [(&str, &str); 2] = [("redb", REDB_NAME), ("sqlite", SQLITE_NAME)];

/// Runs fileset with `args`; its exit code and stderr.
fn fileset(args: &[&str], root: &Path) -> (Option<i32>, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_fileset"))
        .args(args)
        .arg(root)
        .output()
        .unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn tree() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("f"), b"x").unwrap();
    dir
}

fn status(root: &Path, name: &str) -> redblue::Status {
    redblue::verify(root.join(name)).unwrap()
}

/// Changes the digest the seal holds, and nothing redb reads: the file is sound, and only
/// the seal says otherwise.
fn break_seal(root: &Path, name: &str) {
    let p = root.join(name);
    let mut b = std::fs::read(&p).unwrap();
    let at = b.len() - 40;
    b[at] ^= 0xFF;
    std::fs::write(&p, b).unwrap();
}

#[test]
fn init_and_update_seal_the_manifest() {
    for (store, name) in SEALED {
        let dir = tree();
        assert_eq!(
            fileset(&["init", "--store", store, "-q"], dir.path()).0,
            Some(0)
        );
        assert_eq!(status(dir.path(), name), redblue::Status::Valid);
        std::fs::write(dir.path().join("g"), b"y").unwrap();
        assert_eq!(fileset(&["update", "-q"], dir.path()).0, Some(0));
        assert_eq!(status(dir.path(), name), redblue::Status::Valid);
        let (code, err) = fileset(&["check", "-q", "--require-seal"], dir.path());
        assert_eq!(code, Some(0), "{err}");
        assert!(!err.contains("WARN"), "{err}");
        let (code, err) = fileset(&["list", "--require-seal"], dir.path());
        assert_eq!((code, err.as_str()), (Some(0), ""));
    }
}

#[test]
fn no_seal_leaves_the_manifest_unsealed_and_reads_warn() {
    for (store, name) in SEALED {
        let dir = tree();
        let init = ["init", "--store", store, "-q", "--no-seal"];
        assert_eq!(fileset(&init, dir.path()).0, Some(0));
        assert_eq!(status(dir.path(), name), redblue::Status::NotSealed);

        let (code, err) = fileset(&["check", "-q"], dir.path());
        assert_eq!(code, Some(0), "{err}");
        assert!(
            err.starts_with("WARN ") && err.contains("is not sealed"),
            "{err}"
        );
        let (code, err) = fileset(&["check", "-q", "--fail-on-warnings"], dir.path());
        assert_ne!(code, Some(0), "{err}");
        let (code, err) = fileset(&["list"], dir.path());
        assert_eq!(code, Some(0), "{err}");
        assert!(err.contains("is not sealed"), "{err}");
        for verb in ["check", "list", "update"] {
            let (code, err) = fileset(&[verb, "--require-seal"], dir.path());
            assert_eq!(code, Some(2), "{verb}: {err}");
            assert!(err.contains("--require-seal"), "{verb}: {err}");
        }
        assert_eq!(status(dir.path(), name), redblue::Status::NotSealed);

        // An update without --no-seal seals it, and says what it found first.
        let (code, err) = fileset(&["update", "-q"], dir.path());
        assert_eq!(code, Some(0), "{err}");
        assert!(err.contains("is not sealed"), "{err}");
        assert_eq!(status(dir.path(), name), redblue::Status::Valid);

        // And one with --no-seal takes the seal off again.
        assert_eq!(
            fileset(&["update", "-q", "--no-seal"], dir.path()).0,
            Some(0)
        );
        assert_eq!(status(dir.path(), name), redblue::Status::NotSealed);
    }
}

#[test]
fn a_broken_seal_is_a_warning_and_an_error_with_require_seal() {
    for (store, name) in SEALED {
        let dir = tree();
        assert_eq!(
            fileset(&["init", "--store", store, "-q"], dir.path()).0,
            Some(0)
        );
        break_seal(dir.path(), name);
        let before = std::fs::read(dir.path().join(name)).unwrap();

        for verb in ["check", "list"] {
            let (code, err) = fileset(&[verb], dir.path());
            assert_eq!(code, Some(0), "{verb}: {err}");
            assert!(
                err.contains("the manifest is damaged: it changed after it was sealed"),
                "{verb}: {err}"
            );
        }
        for verb in ["check", "list", "update"] {
            let (code, err) = fileset(&[verb, "--require-seal"], dir.path());
            assert_eq!(code, Some(2), "{verb}: {err}");
            assert!(err.contains("the manifest is damaged"), "{verb}: {err}");
            assert_eq!(err.lines().count(), 1, "{verb}: {err}");
        }
        // Nothing above changed the file: an update refused with --require-seal took no seal off.
        assert_eq!(std::fs::read(dir.path().join(name)).unwrap(), before);

        // An update warns before the seal comes off, then seals what it wrote.
        let (code, err) = fileset(&["update", "-q"], dir.path());
        assert_eq!(code, Some(0), "{err}");
        assert!(err.contains("it changed after it was sealed"), "{err}");
        assert_eq!(status(dir.path(), name), redblue::Status::Valid);
    }
}

#[test]
fn require_seal_refuses_a_fjall_manifest() {
    // A directory of files: there is nothing to seal.
    let store = "fjall";
    let dir = tree();
    assert_eq!(
        fileset(&["init", "--store", store, "-q"], dir.path()).0,
        Some(0)
    );
    let (code, err) = fileset(&["check", "-q"], dir.path());
    assert_eq!(code, Some(0), "{store}: {err}");
    assert!(!err.contains("WARN"), "{store}: {err}");
    let (code, err) = fileset(&["check", "--require-seal"], dir.path());
    assert_eq!(code, Some(2), "{store}: {err}");
    assert!(err.contains("cannot be sealed"), "{store}: {err}");
}

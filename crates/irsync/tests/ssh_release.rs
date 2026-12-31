//! The release download, against a fake release in a local directory.
//! Nothing here touches the network.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use irsync_cli::ssh::release::{fetch, fetch_installer};

#[path = "common/release.rs"]
mod release;
#[path = "common/signing.rs"]
mod signing;

/// Tests that set process-wide env must not overlap.
///
/// It is also what makes each `set_var` and `remove_var` below sound:
/// those are unsafe because another thread reading the environment
/// through libc at the same moment could see freed memory. Every test in
/// this file that does more than call a pure function holds this lock for
/// its whole run, so while one changes the environment no other test's
/// code runs. (nextest also runs each test in a process of its own.)
static ENV: Mutex<()> = Mutex::new(());

struct World {
    /// Holds `tmpdir`.
    _outer: tempfile::TempDir,
    /// What `TMPDIR` points at; its name holds a space.
    tmpdir: PathBuf,
    /// The fake release directory.
    rel: tempfile::TempDir,
    target: &'static str,
    _guard: std::sync::MutexGuard<'static, ()>,
}

fn world() -> World {
    let guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: `guard` holds ENV (see there).
    unsafe { std::env::remove_var("TMPDIR") };
    let outer = tempfile::tempdir().unwrap();
    let rel = tempfile::tempdir().unwrap();
    let tmpdir = outer.path().join("tmp dir");
    std::fs::create_dir(&tmpdir).unwrap();
    // SAFETY: `guard` still holds ENV.
    unsafe {
        std::env::set_var("TMPDIR", &tmpdir);
        std::env::set_var("IRSYNC_TEST_RELEASE_URL", release::url_of(rel.path()));
        std::env::set_var("IRSYNC_TEST_RELEASE_KEYS", release::keys_file(rel.path()));
    }
    World {
        _outer: outer,
        tmpdir,
        rel,
        target: release::other_platform().1,
        _guard: guard,
    }
}

impl World {
    fn tarball(&self) -> String {
        format!("irsync-{}.tar.xz", self.target)
    }

    fn left_in_tmpdir(&self) -> usize {
        std::fs::read_dir(&self.tmpdir).unwrap().count()
    }
}

fn this_irsync() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_irsync"))
}

#[test]
fn fetch_unpacks_the_binary() {
    let w = world();
    release::fake_release(w.rel.path(), w.target, this_irsync());
    let got = fetch(&release::tag(), w.target).unwrap();
    let bin = got.dir().join("irsync");
    assert_eq!(
        std::fs::read(&bin).unwrap(),
        std::fs::read(this_irsync()).unwrap()
    );
    assert!(bin.starts_with(&w.tmpdir), "{bin:?}");
    let path = got.dir().to_path_buf();
    drop(got);
    assert!(!path.exists());
    assert_eq!(w.left_in_tmpdir(), 0);
}

#[test]
fn fetch_refuses_a_damaged_download() {
    let w = world();
    release::fake_release(w.rel.path(), w.target, this_irsync());
    let tarball = w.rel.path().join(w.tarball());
    let mut bytes = std::fs::read(&tarball).unwrap();
    bytes.push(0);
    std::fs::write(&tarball, bytes).unwrap();
    let e = fetch(&release::tag(), w.target).unwrap_err().to_string();
    assert!(e.contains("SHA-256 does not match"), "{e}");
    assert_eq!(w.left_in_tmpdir(), 0);
}

#[test]
fn fetch_refuses_a_tarball_missing_from_the_sums() {
    let w = world();
    release::fake_release(w.rel.path(), w.target, this_irsync());
    std::fs::write(w.rel.path().join("sha256.sum"), "abcd *other.tar.xz\n").unwrap();
    release::sign_sums(w.rel.path(), "a", &format!("irsync {}", release::tag()));
    let e = fetch(&release::tag(), w.target).unwrap_err().to_string();
    assert!(e.contains("sha256.sum does not list"), "{e}");
    assert_eq!(w.left_in_tmpdir(), 0);
}

#[test]
fn fetch_reports_a_failed_download() {
    let w = world();
    // The signed sums are there; the tarball is not.
    release::fake_release(w.rel.path(), w.target, this_irsync());
    release::sign_sums(w.rel.path(), "a", &format!("irsync {}", release::tag()));
    std::fs::remove_file(w.rel.path().join(format!("irsync-{}.tar.xz", w.target))).unwrap();
    let e = fetch(&release::tag(), w.target).unwrap_err().to_string();
    assert!(e.contains("could not download"), "{e}");
    assert!(e.contains(&w.tarball()), "{e}");
    assert_eq!(w.left_in_tmpdir(), 0);
}

#[test]
fn fetch_refuses_a_tarball_without_the_binary() {
    let w = world();
    release::pack(w.rel.path(), w.target, |inner| {
        std::fs::write(inner.join("README.md"), "no binary here\n").unwrap();
    });
    let e = fetch(&release::tag(), w.target).unwrap_err().to_string();
    assert!(e.contains("does not hold"), "{e}");
    assert_eq!(w.left_in_tmpdir(), 0);
}

#[test]
fn fetch_refuses_a_symlink_for_the_binary() {
    let w = world();
    release::pack(w.rel.path(), w.target, |inner| {
        irsync_engine::platform::testutil::symlink(Path::new("/bin/sh"), &inner.join("irsync"))
            .unwrap();
    });
    let e = fetch(&release::tag(), w.target).unwrap_err().to_string();
    assert!(e.contains("does not hold"), "{e}");
    assert_eq!(w.left_in_tmpdir(), 0);
}

#[test]
fn fetch_accepts_signed_release() {
    let w = world();
    release::fake_release(w.rel.path(), w.target, this_irsync());
    assert!(w.rel.path().join("sha256.sum.minisig").exists());
    assert!(w.rel.path().join("sha256.sum.minisig2").exists());
    let got = fetch(&release::tag(), w.target).unwrap();
    assert!(got.dir().join("irsync").is_file());
}

/// The tag of the last release signed with the Ed25519 key alone, and of
/// the first signed both ways (ADR-0076-minisign2-signatures).
const LAST_ED25519_ONLY: &str = "v0.1.0-beta.12";
const FIRST_BOTH: &str = "v0.1.0-beta.13";

/// A fake release whose sums are signed both ways for `tag`.
fn release_for(w: &World, tag: &str) {
    release::fake_release(w.rel.path(), w.target, this_irsync());
    release::sign_sums(w.rel.path(), "a", &format!("irsync {tag}"));
}

fn missing_signature(tag: &str, sig: &str) -> String {
    format!(
        "the release {tag} has no {sig}, or GitHub answered with an error; \
         refusing to use the download"
    )
}

#[test]
fn fetch_fails_without_signature() {
    let w = world();
    release_for(&w, LAST_ED25519_ONLY);
    std::fs::remove_file(w.rel.path().join("sha256.sum.minisig")).unwrap();
    let e = fetch(LAST_ED25519_ONLY, w.target).unwrap_err().to_string();
    assert_eq!(
        e,
        missing_signature(LAST_ED25519_ONLY, "sha256.sum.minisig")
    );
    assert_eq!(w.left_in_tmpdir(), 0);
}

#[test]
fn an_older_release_needs_only_the_ed25519_signature() {
    let w = world();
    release_for(&w, LAST_ED25519_ONLY);
    std::fs::remove_file(w.rel.path().join("sha256.sum.minisig2")).unwrap();
    let got = fetch(LAST_ED25519_ONLY, w.target).unwrap();
    assert!(got.dir().join("irsync").is_file());
}

#[test]
fn a_newer_release_needs_only_the_post_quantum_signature() {
    let w = world();
    for tag in [FIRST_BOTH, "v0.1.0"] {
        release_for(&w, tag);
        std::fs::remove_file(w.rel.path().join("sha256.sum.minisig")).unwrap();
        let got = fetch(tag, w.target).unwrap();
        assert!(got.dir().join("irsync").is_file(), "{tag}");
    }
}

#[test]
fn a_newer_release_without_the_post_quantum_signature_is_refused() {
    // A good Ed25519 signature is no stand-in: falling back to it would let
    // whoever can forge one leave the post-quantum signature out.
    let w = world();
    release_for(&w, FIRST_BOTH);
    std::fs::remove_file(w.rel.path().join("sha256.sum.minisig2")).unwrap();
    let e = fetch(FIRST_BOTH, w.target).unwrap_err().to_string();
    assert_eq!(e, missing_signature(FIRST_BOTH, "sha256.sum.minisig2"));
    assert_eq!(w.left_in_tmpdir(), 0);
}

#[test]
fn a_newer_release_with_a_bad_post_quantum_signature_is_refused() {
    let w = world();
    release_for(&w, FIRST_BOTH);
    let sums = w.rel.path().join("sha256.sum");
    let sig2 = w.rel.path().join("sha256.sum.minisig2");
    let check = |want: &str| {
        let e = fetch(FIRST_BOTH, w.target).unwrap_err().to_string();
        assert!(
            e.starts_with(&format!(
                "the release {FIRST_BOTH} failed the signature check: "
            )),
            "{e}"
        );
        assert!(e.contains(want), "{e}");
        assert_eq!(w.left_in_tmpdir(), 0);
    };

    // Made by a post-quantum key nobody trusts.
    signing::sign(&sums, &sig2, "q", &format!("irsync {FIRST_BOTH}"));
    check("which is not one of the trusted keys");

    // Made by the trusted key, for other contents.
    let other = w.rel.path().join("other");
    std::fs::write(&other, "something else\n").unwrap();
    signing::sign(&other, &sig2, "p", &format!("irsync {FIRST_BOTH}"));
    check("the signature does not match the file");

    // Made for another release.
    signing::sign(&sums, &sig2, "p", "irsync v0.1.0-beta.14");
    check("not \"irsync v0.1.0-beta.13\"");

    // The good Ed25519 signature under the post-quantum name.
    std::fs::copy(w.rel.path().join("sha256.sum.minisig"), &sig2).unwrap();
    check("holds no post-quantum signature");
}

#[test]
fn a_newer_release_needs_the_post_quantum_signature_of_its_installer() {
    let w = world();
    let version = FIRST_BOTH.strip_prefix('v').unwrap();
    release::signed_installer_of(w.rel.path(), "a", version);
    std::fs::remove_file(w.rel.path().join("irsync-installer.sh.minisig")).unwrap();
    let got = fetch_installer(FIRST_BOTH).unwrap();
    assert!(got.path().is_file());
    drop(got);

    std::fs::remove_file(w.rel.path().join("irsync-installer.sh.minisig2")).unwrap();
    let e = fetch_installer(FIRST_BOTH).unwrap_err().to_string();
    assert!(e.contains("irsync-installer.sh.minisig2"), "{e}");

    // An older release's installer has only the Ed25519 signature.
    let version = LAST_ED25519_ONLY.strip_prefix('v').unwrap();
    release::signed_installer_of(w.rel.path(), "a", version);
    std::fs::remove_file(w.rel.path().join("irsync-installer.sh.minisig2")).unwrap();
    let got = fetch_installer(LAST_ED25519_ONLY).unwrap();
    assert!(got.path().is_file());
    drop(got);
    assert_eq!(w.left_in_tmpdir(), 0);
}

#[test]
fn fetch_rejects_sums_signed_for_other_tag() {
    let w = world();
    release::fake_release(w.rel.path(), w.target, this_irsync());
    release::sign_sums(w.rel.path(), "a", "irsync v1.2.2");
    let e = fetch("v1.2.3", w.target).unwrap_err().to_string();
    assert!(
        e.starts_with("the release v1.2.3 failed the signature check: "),
        "{e}"
    );
    assert!(
        e.contains("the signature is for \"irsync v1.2.2\", not \"irsync v1.2.3\""),
        "{e}"
    );
    assert_eq!(w.left_in_tmpdir(), 0);
}

#[test]
fn fetch_rejects_unknown_key() {
    let w = world();
    release::fake_release(w.rel.path(), w.target, this_irsync());
    let tag = release::tag();
    release::sign_sums(w.rel.path(), "b", &format!("irsync {tag}"));
    let e = fetch(&tag, w.target).unwrap_err().to_string();
    assert!(
        e.starts_with(&format!("the release {tag} failed the signature check: ")),
        "{e}"
    );
    assert!(e.contains("which is not one of the trusted keys"), "{e}");
    assert_eq!(w.left_in_tmpdir(), 0);
}

#[test]
fn fetch_rejects_a_changed_sums_file() {
    let w = world();
    release::fake_release(w.rel.path(), w.target, this_irsync());
    let sums = w.rel.path().join("sha256.sum");
    let mut text = std::fs::read_to_string(&sums).unwrap();
    text.push_str("abcd *other.tar.xz\n");
    std::fs::write(&sums, text).unwrap();
    let tag = release::tag();
    let e = fetch(&tag, w.target).unwrap_err().to_string();
    assert!(
        e.contains("failed the signature check: the signature does not match the file"),
        "{e}"
    );
    assert_eq!(w.left_in_tmpdir(), 0);
}

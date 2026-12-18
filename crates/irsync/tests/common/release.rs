//! A fake release directory for the tests of the release download: a
//! `.tar.xz`, a `sha256.sum` and its signature `sha256.sum.minisig`, laid
//! out like a GitHub release, served through a `file://` URL. Needs the
//! system `tar` with xz support.
//!
//! The signatures are made here, with the test keys of `signing.rs`, which
//! every test file that includes this one must include too. The download
//! trusts the keys in the file `IRSYNC_TEST_RELEASE_KEYS` names: set it to
//! [`keys_file`].
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

/// A supported platform that is not this machine's: the `uname -sm` text,
/// the release target, and "os cpu" as messages print it.
pub fn other_platform() -> (&'static str, &'static str, &'static str) {
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        (
            "Linux aarch64",
            "aarch64-unknown-linux-musl",
            "linux aarch64",
        )
    } else {
        ("Linux x86_64", "x86_64-unknown-linux-musl", "linux x86_64")
    }
}

/// The tag the client asks for: its own version. The fake releases are
/// signed for it.
pub fn tag() -> String {
    format!("v{}", env!("CARGO_PKG_VERSION"))
}

/// Sign `dir/sha256.sum` into `dir/sha256.sum.minisig` with test key
/// `key` (`"a"` or `"b"`), with the trusted comment `comment`.
pub fn sign_sums(dir: &Path, key: &str, comment: &str) {
    crate::signing::sign(
        &dir.join("sha256.sum"),
        &dir.join("sha256.sum.minisig"),
        key,
        comment,
    );
}

/// The public key file the download should trust, test key `a`, written
/// into `dir`; see [`crate::signing::keys_file`].
pub fn keys_file(dir: &Path) -> PathBuf {
    crate::signing::keys_file(dir)
}

/// The `file://` URL of `dir`.
pub fn url_of(dir: &Path) -> String {
    format!("file://{}", dir.display())
}

/// Write `irsync-<target>.tar.xz` into `dir`, holding the directory
/// `irsync-<target>/` as `fill` leaves it, and a matching, signed
/// `sha256.sum`.
/// Returns the `file://` URL of `dir`.
pub fn pack(dir: &Path, target: &str, fill: impl FnOnce(&Path)) -> String {
    let stage = tempfile::tempdir().unwrap();
    let top = format!("irsync-{target}");
    let inner = stage.path().join(&top);
    std::fs::create_dir(&inner).unwrap();
    fill(&inner);
    let name = format!("{top}.tar.xz");
    // The fastest xz level: a debug irsync is over 100 MB, and the default
    // level takes many seconds on it. bsdtar (macOS) and GNU tar spell
    // the setting differently.
    let version = Command::new("tar").arg("--version").output().unwrap();
    let bsdtar = String::from_utf8_lossy(&version.stdout).contains("bsdtar");
    let mut tar = Command::new("tar");
    if bsdtar {
        tar.args(["--options", "xz:compression-level=0"]);
    } else {
        tar.env("XZ_OPT", "-0");
    }
    let status = tar
        .arg("-cJf")
        .arg(dir.join(&name))
        .arg("-C")
        .arg(stage.path())
        .arg(&top)
        .status()
        .unwrap();
    assert!(status.success(), "tar -cJf failed");
    write_sums(dir, &name);
    url_of(dir)
}

/// (Re)write `dir/sha256.sum` for the file `name` in it, and sign it with
/// test key `a` for [`tag`].
pub fn write_sums(dir: &Path, name: &str) {
    let digest = Sha256::digest(std::fs::read(dir.join(name)).unwrap());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    std::fs::write(dir.join("sha256.sum"), format!("{hex} *{name}\n")).unwrap();
    sign_sums(dir, "a", &format!("irsync {}", tag()));
}

/// A release holding a copy of `bin` as `irsync-<target>/irsync`.
pub fn fake_release(dir: &Path, target: &str, bin: &Path) -> String {
    pack(dir, target, |inner| {
        // `copy` keeps the mode, so the binary stays executable.
        std::fs::copy(bin, inner.join("irsync")).unwrap();
    })
}

/// The three man pages a release holds, relative to its directory.
pub const PAGES: [&str; 3] = [
    "man/man1/irsync.1",
    "man/man1/fileset.1",
    "man/man5/irsync.toml.5",
];

/// A release as the real ones are: a copy of `bin` as `irsync`, a stand-in
/// `fileset`, the three man pages and the offline book.
pub fn full_release(dir: &Path, target: &str, bin: &Path) -> String {
    pack(dir, target, |inner| {
        std::fs::copy(bin, inner.join("irsync")).unwrap();
        put_extras(inner);
    })
}

/// The offline book a release holds, with the man pages as HTML inside it,
/// relative to its directory (ADR-0051): what the installer checks for.
pub const DOCS: [&str; 4] = [
    "doc/book/index.html",
    "doc/book/man/irsync.1.html",
    "doc/book/man/fileset.1.html",
    "doc/book/man/irsync.toml.5.html",
];

/// A stand-in `fileset`, the three man pages and the offline book, in
/// `dir`.
pub fn put_extras(dir: &Path) {
    let fileset = dir.join("fileset");
    std::fs::write(&fileset, "#!/bin/sh\necho 'fileset (stand-in)'\n").unwrap();
    irsync_engine::platform::testutil::set_mode(&fileset, 0o755).unwrap();
    for page in PAGES {
        let p = dir.join(page);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, ".TH STAND-IN 1\n").unwrap();
    }
    for doc in DOCS {
        let p = dir.join(doc);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "<html>stand-in</html>\n").unwrap();
    }
}

/// Where the shell installer's template is.
fn installer_template() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/installer/irsync-installer.sh.in")
}

/// Write `dir/irsync-installer.sh` as a release does, with the checksums
/// of the tarballs in `dir` (a target without one gets a checksum nothing
/// matches), and sign it with test key `key` for [`tag`]. Its download
/// URL leads nowhere: the server reads the tarballs from `dir` through
/// `IRSYNC_INSTALLER_ARCHIVE_DIR`, or fails to download.
pub fn signed_installer(dir: &Path, key: &str) {
    let mut text = std::fs::read_to_string(installer_template()).unwrap();
    text = text
        .replace("@VERSION@", env!("CARGO_PKG_VERSION"))
        .replace("@BASE_URL@", "https://127.0.0.1:9/irsync-test-no-download");
    for (placeholder, target) in [
        ("@SHA256_AARCH64_APPLE_DARWIN@", "aarch64-apple-darwin"),
        (
            "@SHA256_AARCH64_UNKNOWN_LINUX_MUSL@",
            "aarch64-unknown-linux-musl",
        ),
        (
            "@SHA256_X86_64_UNKNOWN_LINUX_MUSL@",
            "x86_64-unknown-linux-musl",
        ),
    ] {
        let tarball = dir.join(format!("irsync-{target}.tar.xz"));
        let sha = match std::fs::read(&tarball) {
            Ok(bytes) => Sha256::digest(bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
            Err(_) => "0".repeat(64),
        };
        text = text.replace(placeholder, &sha);
    }
    let script = dir.join("irsync-installer.sh");
    std::fs::write(&script, text).unwrap();
    crate::signing::sign(
        &script,
        &dir.join("irsync-installer.sh.minisig"),
        key,
        &format!("irsync {}", tag()),
    );
}

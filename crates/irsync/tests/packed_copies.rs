//! Some files live in two places, because `cargo package` packs only what is
//! inside a crate. The copy inside the crate must match the original.

use std::path::Path;

/// Both paths are relative to the repository root.
fn same(original: &str, copy: &str) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let a = std::fs::read(root.join(original)).unwrap_or_else(|e| panic!("read {original}: {e}"));
    let b = std::fs::read(root.join(copy))
        .unwrap_or_else(|e| panic!("read {copy}: {e}\nfix: cp {original} {copy}"));
    assert!(
        a == b,
        "{copy} differs from {original}\nfix: cp {original} {copy}"
    );
}

#[test]
fn release_key_copy_matches_packaging() {
    same(
        "packaging/signing/release-keys.pub",
        "crates/irsync-engine/src/release-keys.pub",
    );
}

#[test]
fn installer_copy_matches_packaging() {
    same(
        "packaging/installer/irsync-installer.sh.in",
        "crates/irsync-cli/src/ssh/irsync-installer.sh.in",
    );
}

//! Some files live in two places, because `cargo package` packs only what is
//! inside a crate. The copy inside the crate must match the original.

use std::path::Path;

fn same(original: &str, copy: &str) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let a = std::fs::read(root.join("../..").join(original))
        .unwrap_or_else(|e| panic!("read {original}: {e}"));
    let b = std::fs::read(root.join(copy)).unwrap_or_else(|e| {
        panic!("read crates/irsync/{copy}: {e}\nfix: cp {original} crates/irsync/{copy}")
    });
    assert!(
        a == b,
        "crates/irsync/{copy} differs from {original}\nfix: cp {original} crates/irsync/{copy}"
    );
}

#[test]
fn release_key_copy_matches_packaging() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let a = std::fs::read(root.join("../../packaging/signing/release-keys.pub"))
        .expect("read packaging/signing/release-keys.pub");
    let b = std::fs::read(root.join("../irsync-engine/src/release-keys.pub")).unwrap_or_else(|e| {
        panic!("read crates/irsync-engine/src/release-keys.pub: {e}\nfix: cp packaging/signing/release-keys.pub crates/irsync-engine/src/release-keys.pub")
    });
    assert!(
        a == b,
        "crates/irsync-engine/src/release-keys.pub differs from packaging/signing/release-keys.pub\nfix: cp packaging/signing/release-keys.pub crates/irsync-engine/src/release-keys.pub"
    );
}

#[test]
fn installer_copy_matches_packaging() {
    same(
        "packaging/installer/irsync-installer.sh.in",
        "src/ssh/irsync-installer.sh.in",
    );
}

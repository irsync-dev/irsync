//! Some files live in more than one place, because `cargo package` packs
//! only what is inside a crate. The copies must match.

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

/// The WTF-8 test cases. fileset, filegen and irsync each have WTF-8 code of
/// their own, and each keeps a copy of the cases its code must pass. None is
/// the original: a change goes into all three.
#[test]
fn wtf8_test_case_copies_match() {
    let copies = [
        "crates/irsync-platform/testdata/wtf8.txt",
        "crates/fileset/testdata/wtf8.txt",
        "crates/filegen/testdata/wtf8.txt",
    ];
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let texts: Vec<Vec<u8>> = copies
        .iter()
        .map(|c| std::fs::read(root.join(c)).unwrap_or_else(|e| panic!("read {c}: {e}")))
        .collect();
    let differ: Vec<&str> = copies[1..]
        .iter()
        .zip(&texts[1..])
        .filter(|(_, t)| **t != texts[0])
        .map(|(c, _)| *c)
        .collect();
    assert!(
        differ.is_empty(),
        "not the same as {}: {}\nthe copies of the WTF-8 test cases must be the same, \
         so make a change in all three",
        copies[0],
        differ.join(", ")
    );
}

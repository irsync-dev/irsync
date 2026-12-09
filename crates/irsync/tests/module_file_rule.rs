//! A module `foo` lives in `foo.rs`, next to the `foo/` folder that holds its
//! children, never in `foo/mod.rs`: a dozen files all called `mod.rs` are
//! hard to tell apart in an editor, a stack trace or the book (#344).
//!
//! clippy's `mod_module_files` lint refuses a new `mod.rs` in the crates of
//! the workspace. This test also covers `fuzz/`, which has a workspace of its
//! own and is not linted, and names the rule in its message.
//!
//! The one exception is `tests/common/mod.rs`: in `tests/`, Cargo builds
//! every top-level `.rs` file as a test of its own, so a `tests/common.rs`
//! would become an empty test binary.

use std::path::{Path, PathBuf};

/// The `mod.rs` files below `dir`, at any depth, leaving out build output.
fn mod_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n != "target") {
                mod_rs_files(&path, out);
            }
        } else if path.file_name().is_some_and(|n| n == "mod.rs") {
            out.push(path);
        }
    }
}

/// Whether `file` is a crate's `tests/common/mod.rs`.
fn is_tests_common(file: &Path) -> bool {
    let mut up = file.parent().into_iter().flat_map(Path::ancestors);
    up.next().is_some_and(|d| d.ends_with("common"))
        && up.next().is_some_and(|d| d.ends_with("tests"))
        && up.next().is_some_and(|d| d.join("Cargo.toml").is_file())
}

#[test]
fn no_module_lives_in_a_mod_rs() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap();
    let mut files = Vec::new();
    for dir in ["crates", "fuzz"] {
        let dir = repo.join(dir);
        if dir.is_dir() {
            mod_rs_files(&dir, &mut files);
        }
    }
    files.sort();
    assert!(
        files.contains(&repo.join("crates/irsync/tests/common/mod.rs")),
        "found no mod.rs at all below {}; is the walk looking in the right place?",
        repo.display()
    );
    let offending: Vec<String> = files
        .iter()
        .filter(|f| !is_tests_common(f))
        .map(|f| format!("  {}", f.strip_prefix(repo).unwrap().display()))
        .collect();
    assert!(
        offending.is_empty(),
        "move each of these to the name of its folder, next to it \
         (`git mv foo/mod.rs foo.rs`); only tests/common/mod.rs may be a mod.rs:\n{}",
        offending.join("\n")
    );
}

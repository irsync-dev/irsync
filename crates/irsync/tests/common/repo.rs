//! The repository around this crate, for the tests that read files outside
//! the crate. A copy of the crate from crates.io has none.
#![allow(dead_code)]

use std::path::{Path, PathBuf};

/// The root of the repository. `None`, with a `skipping:` line, when this
/// crate is not in it: the test then returns. When `CI` is set it panics
/// instead, so that CI never skips a check of the repository.
pub fn root() -> Option<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2);
    if let Some(root) = root.filter(|r| r.join("crates/irsync/Cargo.toml").is_file()) {
        return Some(root.to_path_buf());
    }
    let why = "this crate is not in irsync's repository";
    assert!(std::env::var_os("CI").is_none(), "CI is set, but {why}");
    eprintln!("skipping: {why}");
    None
}

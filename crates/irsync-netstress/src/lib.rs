#![forbid(unsafe_code)]

/// This build's version and commit, as `--version` prints it.
pub const VERSION: &str = esh_version::git_version!();

pub mod cli;
pub mod netlog;
pub mod profile;
pub mod report;
pub mod run;
pub mod run_file;

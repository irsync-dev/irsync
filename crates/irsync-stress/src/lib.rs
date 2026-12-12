/// This build's version and commit, as `--version` prints it.
pub const VERSION: &str = esh_version::git_version!();

pub mod cli;
pub mod client;
pub mod concurrent;
pub mod daemon;
pub mod filegen;
pub mod fileset;
pub mod judge;
pub mod layout;
pub mod links;
pub mod process;
pub mod replay;
pub mod report;
pub mod run;
pub mod run_file;
pub mod signals;
pub mod snapshot;
pub mod sys;
#[cfg(test)]
pub mod testutil;
pub mod tools;
pub mod verify;

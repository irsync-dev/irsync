/// This build's version and commit, as `--version` prints it.
pub const VERSION: &str = esh_version::git_version!();

pub mod cli;
pub mod compare;
pub mod cpu;
pub mod cross;
pub mod engine;
pub mod escape;
pub mod glob;
pub mod hash;
pub mod model;
pub mod pipeline;
pub mod platform;
pub mod program;
pub mod progress;
pub mod report;
pub mod store;
pub mod walk;
pub mod wtf8;

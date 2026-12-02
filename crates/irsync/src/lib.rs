// Unsafe code calls into the operating system, which is irsync-platform's
// work. Anywhere else it needs its own allow and a reason.
#![deny(unsafe_code)]

pub mod authz;
pub mod autoexport;
pub mod build_info;
pub mod cli;
pub mod client;
pub mod config;
pub mod daemon;
pub(crate) mod daemon_addr;
pub mod daemon_lock;
pub mod data_stream;
pub mod delete;
pub mod delta;
pub mod file_report;
pub mod filter;
pub mod fs;
pub mod gc;
pub mod hasher;
pub mod identity;
pub mod index;
pub mod location;
pub mod manage;
pub mod net;
pub mod options;
pub mod part_file;
pub mod path_parts;
pub mod plan;
pub use irsync_platform as platform;
pub mod program;
pub mod resolve;
pub mod scan;
pub mod session;
pub use irsync_telemetry::side;
pub mod signature;
pub mod ssh;
pub mod telemetry;
pub mod tree_hash;
pub mod warm;
pub use irsync_platform::wtf8;

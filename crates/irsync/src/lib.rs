// Unsafe code calls into the operating system, which is irsync-platform's
// work. Anywhere else it needs its own allow and a reason.
#![deny(unsafe_code)]

pub use irsync_engine::{
    build_info, config, data_stream, delete, delta, file_report, filter, fs, gc, hasher, identity,
    index, location, net, options, part_file, path_parts, plan, scan, session, signature,
    tree_hash, warm,
};

pub mod authz;
pub mod autoexport;
pub mod cli;
pub use irsync_client as client;
pub mod daemon;
pub(crate) mod daemon_addr;
pub mod daemon_lock;
pub mod manage;
pub use irsync_platform as platform;
pub mod program;
pub mod resolve;
pub use irsync_telemetry::side;
pub mod ssh;
pub mod telemetry;
pub use irsync_platform::wtf8;

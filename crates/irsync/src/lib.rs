// Unsafe code calls into the operating system, which is irsync-platform's
// work. Anywhere else it needs its own allow and a reason.
#![deny(unsafe_code)]

pub use irsync_engine::{
    build_info, config, data_stream, delete, delta, file_report, filter, fs, gc, hasher, identity,
    index, location, net, options, part_file, path_parts, plan, scan, session, signature,
    tree_hash, warm,
};

pub use irsync_cli::{cli, program, ssh};
pub use irsync_client as client;
pub use irsync_daemon::{authz, autoexport, daemon, daemon_lock, manage, resolve};
pub use irsync_platform as platform;
pub use irsync_telemetry::side;
pub mod telemetry;
pub use irsync_platform::wtf8;

//! Starts the irsync engine as a server: the daemon, its access rules and server-side admin.

// Unsafe code calls into the operating system, which is irsync-platform's
// work. Anywhere else it needs its own allow and a reason.
#![deny(unsafe_code)]

pub mod authz;
pub mod autoexport;
pub mod daemon;
pub mod daemon_addr;
pub mod daemon_lock;
pub mod invites;
pub mod manage;
pub mod resolve;

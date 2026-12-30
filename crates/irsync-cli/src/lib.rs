// Unsafe code calls into the operating system, which is irsync-platform's
// work. Anywhere else it needs its own allow and a reason.
#![deny(unsafe_code)]

//! irsync's command line: arguments, output, progress, and pairing and
//! setup over ssh.

pub mod cli;
mod complete;
pub mod program;
pub mod service;
pub mod ssh;
pub mod update;

pub use program::main;

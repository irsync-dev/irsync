//! The web admin (ADR-0059): a program of its own, `irsync web-admin`,
//! that serves a page for managing the daemon on its machine. It has its
//! own key, which the daemon knows as the client `web-admin` with
//! `admin = "rw"`, and it reaches the daemon over the admin service, as
//! `irsync remote` does.
//!
//! This crate holds the server: HTTPS with a self-signed certificate
//! ([`cert`]), the one-time setup code ([`code`]), the password
//! ([`password`]), the sessions and the slow-down after failures. The
//! page itself comes later; until then the server answers with a
//! placeholder.

pub mod cert;
pub mod code;
pub mod password;

mod backoff;
mod daemon;
mod server;
mod sessions;
pub mod setup_file;

pub use server::{run, Options};
pub use setup_file::{read as read_setup_file, SetupLines};

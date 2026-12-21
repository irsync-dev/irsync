//! The web admin's JSON calls, from `crates/irsync-web-api`: the same
//! source file, so the server and the page still share one set of types.
//!
//! It is built from here, inside this workspace, so that the page builds to
//! the same bytes in any folder. Cargo hashes a path crate outside the
//! workspace by its absolute path, and that hash reaches the WebAssembly
//! through the symbols of this crate and of every crate above it.

#[path = "../../../crates/irsync-web-api/src/lib.rs"]
mod api;

pub use api::*;

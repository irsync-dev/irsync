//! The config-managing commands. The shared editing layer (loading and
//! saving the config file, and the "who" argument) is the engine's.

pub use irsync_engine::manage::*;

pub mod admin;
pub mod clients;
pub mod config;
pub mod exports;
pub mod folders;
pub mod grants;
pub mod pairing;

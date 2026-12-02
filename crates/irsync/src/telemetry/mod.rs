//! Telemetry: a per-session meter of where time and bytes go, and the
//! subscriber and metrics recorder its sinks need.

pub mod flame;
pub mod http;
pub mod init;
pub mod one_line;
#[cfg(feature = "otel")]
pub mod otel;
#[cfg(feature = "otel")]
pub mod otel_bridge;
pub mod sampler;
mod trace_context;

pub use irsync_telemetry::*;

pub use init::{init, OtlpConfig, Telemetry, TelemetryConfig};
pub use trace_context::{inject, set_parent};

//! Telemetry: a per-session meter of where time and bytes go, and the
//! subscriber and metrics recorder its sinks need.

pub use irsync_engine::telemetry::*;

pub use irsync_telemetry_sinks::{flame, http, init, one_line};
#[cfg(feature = "otel")]
pub use irsync_telemetry_sinks::{otel, otel_bridge};

pub use irsync_telemetry_sinks::{OtlpConfig, Telemetry, TelemetryConfig};

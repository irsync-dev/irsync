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

pub use irsync_telemetry::*;

pub use init::{init, OtlpConfig, Telemetry, TelemetryConfig};
#[cfg(feature = "otel")]
pub use otel::{inject, set_parent};

/// Without OTel export no span has a trace context: empty strings.
#[cfg(not(feature = "otel"))]
pub fn inject(_span: &tracing::Span) -> (String, String) {
    (String::new(), String::new())
}

/// Without OTel export there is no trace to join: does nothing.
#[cfg(not(feature = "otel"))]
pub fn set_parent(_span: &tracing::Span, _traceparent: &str, _tracestate: &str) {}

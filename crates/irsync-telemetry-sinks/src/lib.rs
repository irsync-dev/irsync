//! Where irsync's logs, metrics and traces go: logging setup, Prometheus,
//! OpenTelemetry and flame graphs.

// Unsafe code calls into the operating system, which is irsync-platform's
// work. Anywhere else it needs its own allow and a reason.
#![deny(unsafe_code)]

mod buckets;
pub mod flame;
pub mod http;
pub mod init;
mod kinds;
mod mdns;
pub mod one_line;
#[cfg(feature = "otel")]
pub mod otel;
#[cfg(feature = "otel")]
pub mod otel_bridge;
pub mod plain;
pub mod rotating;

pub use init::{init, OtlpConfig, Telemetry, TelemetryConfig};
pub use plain::LogStyle;

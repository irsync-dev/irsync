//! Telemetry the engine records: irsync-telemetry's meters, the QUIC
//! path sampler, and the trace context a session carries in its hello.

pub use irsync_telemetry::*;

pub mod sampler;
mod trace_context;

#[cfg(feature = "otel")]
pub use trace_context::extract;
pub use trace_context::{inject, set_parent};

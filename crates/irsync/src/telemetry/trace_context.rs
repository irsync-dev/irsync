//! The trace context a session sends and joins in the hello.

#[cfg(feature = "otel")]
use opentelemetry::propagation::TextMapPropagator;
#[cfg(feature = "otel")]
use opentelemetry_sdk::propagation::TraceContextPropagator;
#[cfg(feature = "otel")]
use std::collections::HashMap;
#[cfg(feature = "otel")]
use tracing_opentelemetry::OpenTelemetrySpanExt;

/// `span`'s trace context as `(traceparent, tracestate)`; empty strings
/// when the span is not exported.
#[cfg(feature = "otel")]
pub fn inject(span: &tracing::Span) -> (String, String) {
    let mut carrier = HashMap::new();
    TraceContextPropagator::new().inject_context(&span.context(), &mut carrier);
    (
        carrier.remove("traceparent").unwrap_or_default(),
        carrier.remove("tracestate").unwrap_or_default(),
    )
}

/// The remote parent context in `traceparent` and `tracestate`; an empty
/// context when they hold none, or `traceparent` is not well formed.
#[cfg(feature = "otel")]
pub(crate) fn extract(traceparent: &str, tracestate: &str) -> opentelemetry::Context {
    if !well_formed(traceparent) {
        return opentelemetry::Context::new();
    }
    let carrier: HashMap<String, String> =
        [("traceparent", traceparent), ("tracestate", tracestate)]
            .into_iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
    TraceContextPropagator::new().extract(&carrier)
}

/// Whether `traceparent` has the shape of a W3C version-00 header: four
/// fields of 2, 32, 16 and 2 lowercase hex digits. The SDK's parser takes
/// shorter ids too.
#[cfg(feature = "otel")]
fn well_formed(traceparent: &str) -> bool {
    let lens: Vec<usize> = traceparent.split('-').map(str::len).collect();
    lens == [2, 32, 16, 2]
        && traceparent
            .bytes()
            .all(|b| b == b'-' || b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Makes the remote context in `traceparent` and `tracestate` the parent
/// of `span`; does nothing when they hold none or the span is not exported.
#[cfg(feature = "otel")]
pub fn set_parent(span: &tracing::Span, traceparent: &str, tracestate: &str) {
    if traceparent.is_empty() {
        return;
    }
    let _ = span.set_parent(extract(traceparent, tracestate));
}

#[cfg(all(test, feature = "otel"))]
mod tests {
    use super::*;
    use opentelemetry::trace::{TraceContextExt, TracerProvider as _};
    use opentelemetry_sdk::trace::SdkTracerProvider;
    use tracing_subscriber::layer::SubscriberExt;

    #[test]
    fn trace_context_round_trips() {
        let provider = SdkTracerProvider::builder().build();
        let layer = tracing_opentelemetry::layer().with_tracer(provider.tracer("t"));
        let subscriber = tracing_subscriber::registry().with(layer);
        tracing::subscriber::with_default(subscriber, || {
            let span = tracing::info_span!("session");
            let (traceparent, tracestate) = inject(&span);
            assert!(traceparent.starts_with("00-"), "{traceparent}");
            assert_eq!(tracestate, "");
            let cx = extract(&traceparent, &tracestate);
            assert_eq!(
                cx.span().span_context().trace_id(),
                span.context().span().span_context().trace_id()
            );

            let child = tracing::info_span!("session");
            set_parent(&child, &traceparent, &tracestate);
            assert_eq!(inject(&child).0[..35], traceparent[..35]);
        });
        // No exporting layer: nothing to carry.
        assert_eq!(
            inject(&tracing::info_span!("session")),
            (String::new(), String::new())
        );
        assert!(!extract("", "").span().span_context().is_valid());
    }

    #[test]
    fn malformed_context_is_ignored() {
        let exporter = opentelemetry_sdk::trace::InMemorySpanExporter::default();
        let provider = SdkTracerProvider::builder()
            .with_simple_exporter(exporter.clone())
            .build();
        let layer = tracing_opentelemetry::layer().with_tracer(provider.tracer("t"));
        let subscriber = tracing_subscriber::registry().with(layer);
        let valid = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
        let huge = format!("k={}", "v".repeat(1024 * 1024));
        tracing::subscriber::with_default(subscriber, || {
            for bad in [
                "garbage",
                "00-4bf92f3577b34da6a3ce929d0e0e47-00f067aa0ba902b7-01",
                "00-00000000000000000000000000000000-00f067aa0ba902b7-01",
            ] {
                let span = tracing::info_span!("session", bad);
                set_parent(&span, bad, "");
            }
            let span = tracing::info_span!("session", bad = "tracestate");
            set_parent(&span, valid, &huge);
            let (traceparent, tracestate) = inject(&span);
            assert_eq!(traceparent[..35], valid[..35]);
            assert!(tracestate.len() < 1024, "{}", tracestate.len());
        });
        let spans = exporter.get_finished_spans().unwrap();
        assert_eq!(spans.len(), 4);
        for s in &spans[..3] {
            assert_eq!(
                s.parent_span_id,
                opentelemetry::trace::SpanId::INVALID,
                "{s:?}"
            );
            assert!(!s.parent_span_is_remote);
        }
        assert!(spans[3].parent_span_is_remote);
        assert!(spans[3].span_context.trace_state().header().len() < 1024);
    }
}

/// Without OTel export no span has a trace context: empty strings.
#[cfg(not(feature = "otel"))]
pub fn inject(_span: &tracing::Span) -> (String, String) {
    (String::new(), String::new())
}

/// Without OTel export there is no trace to join: does nothing.
#[cfg(not(feature = "otel"))]
pub fn set_parent(_span: &tracing::Span, _traceparent: &str, _tracestate: &str) {}

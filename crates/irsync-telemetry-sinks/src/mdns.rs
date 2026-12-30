//! A failing mDNS send, shown once.
//!
//! swarm_discovery, the mDNS library under iroh, sends about once a second
//! and warns about every send that fails. Where none can work, as on a Mac
//! that blocks local network access, that floods the terminal and the
//! daemon's log (#859, rkuhn/swarm-discovery#38). The failure is real, so
//! it is shown, but its repeats are held back.

use std::collections::HashMap;
use std::fmt::{self, Write as _};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use irsync_platform::may_block_local_network;
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::field::RecordFields;
use tracing_subscriber::fmt::format::{DefaultFields, Writer};
use tracing_subscriber::fmt::{FmtContext, FormatEvent, FormatFields};
use tracing_subscriber::registry::LookupSpan;

/// The library's log target, and how its message for a failed send starts.
const TARGET: &str = "swarm_discovery";
const FAILED_SEND: &str = "error sending mDNS";

/// A failure not seen for this long is over, and is shown again when it
/// comes back. Well above the time between two sends, which grows with the
/// number of peers on the network.
const OVER_AFTER: Duration = Duration::from_secs(600);

/// The event format `F`, writing a failing mDNS send only once.
///
/// Not a [`Filter`](tracing_subscriber::layer::Filter): in a debug build,
/// tracing-subscriber panics when a filter turns an event down by its message
/// (`event_enabled`) after it answered `Interest::always()` for the callsite
/// (#996).
#[derive(Debug)]
pub(crate) struct ShowOnce<F> {
    format: F,
    /// Off, every failing send is written.
    on: bool,
    /// When each message was last logged. There are only as many as there
    /// are errors a send can fail with.
    last: Mutex<HashMap<String, Instant>>,
}

impl<F> ShowOnce<F> {
    pub(crate) fn new(format: F, on: bool) -> Self {
        ShowOnce {
            format,
            on,
            last: Mutex::default(),
        }
    }

    /// Whether `message`, logged at `now`, is not a repeat.
    fn is_new(&self, message: String, now: Instant) -> bool {
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        last.insert(message, now)
            .is_none_or(|before| now.saturating_duration_since(before) >= OVER_AFTER)
    }

    /// Whether `event` is a failed send that was shown already.
    fn is_repeat(&self, event: &Event<'_>) -> bool {
        let meta = event.metadata();
        if !self.on || *meta.level() != Level::WARN || !meta.target().starts_with(TARGET) {
            return false;
        }
        let message = message(event);
        message.starts_with(FAILED_SEND) && !self.is_new(message, Instant::now())
    }
}

impl<S, N, F> FormatEvent<S, N> for ShowOnce<F>
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    N: for<'a> FormatFields<'a> + 'static,
    F: FormatEvent<S, N>,
{
    fn format_event(
        &self,
        ctx: &FmtContext<'_, S, N>,
        writer: Writer<'_>,
        event: &Event<'_>,
    ) -> fmt::Result {
        if self.is_repeat(event) {
            return Ok(());
        }
        self.format.format_event(ctx, writer, event)
    }
}

/// The default field format, with a note after a failed mDNS send.
#[derive(Debug)]
pub(crate) struct WithNote {
    /// [`ShowOnce`] holds the repeats back.
    pub(crate) once: bool,
}

impl<'w> FormatFields<'w> for WithNote {
    fn format_fields<R: RecordFields>(&self, mut writer: Writer<'w>, fields: R) -> fmt::Result {
        let note = note(&message(&fields), may_block_local_network(), self.once);
        DefaultFields::new().format_fields(writer.by_ref(), fields)?;
        writer.write_str(&note)
    }
}

/// What to add to the log line `message`; empty unless it is a failed send.
fn note(message: &str, may_block: bool, once: bool) -> String {
    if !message.starts_with(FAILED_SEND) {
        return String::new();
    }
    // What a send gets where Local Network privacy denies it (#886).
    let blocked = may_block && message.contains("No route to host");
    let parts: Vec<&str> = [
        (
            blocked,
            "macOS may be blocking local network access for this program",
        ),
        (once, "not repeated while it lasts"),
    ]
    .into_iter()
    .filter_map(|(on, text)| on.then_some(text))
    .collect();
    if parts.is_empty() {
        String::new()
    } else {
        format!(" ({})", parts.join("; "))
    }
}

/// The message among `fields`; empty when there is none.
fn message(fields: &impl RecordFields) -> String {
    struct Message(String);
    impl Visit for Message {
        fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
            if field.name() == "message" {
                let _ = write!(self.0, "{value:?}");
            }
        }
    }
    let mut m = Message(String::new());
    fields.record(&mut m);
    m.0
}

#[cfg(test)]
mod tests {
    use super::*;

    const NO_ROUTE: &str = "error sending mDNS: No route to host (os error 65)";

    #[test]
    fn a_failure_that_lasts_is_new_only_once() {
        let once = ShowOnce::new((), true);
        let start = Instant::now();
        assert!(once.is_new(NO_ROUTE.into(), start));
        // Longer than OVER_AFTER in all, but never that long without one.
        for minute in 1..=30 {
            assert!(!once.is_new(NO_ROUTE.into(), start + Duration::from_secs(60 * minute)));
        }
    }

    #[test]
    fn a_failure_that_comes_back_is_new_again() {
        let once = ShowOnce::new((), true);
        let start = Instant::now();
        assert!(once.is_new(NO_ROUTE.into(), start));
        assert!(once.is_new(NO_ROUTE.into(), start + OVER_AFTER));
    }

    #[test]
    fn the_note_names_macos_only_where_it_may_be_the_cause() {
        assert_eq!(
            note(NO_ROUTE, true, true),
            " (macOS may be blocking local network access for this program; not repeated while it lasts)"
        );
        assert_eq!(
            note(NO_ROUTE, false, true),
            " (not repeated while it lasts)"
        );
        assert_eq!(
            note(
                "error sending mDNS: Network is down (os error 50)",
                true,
                true
            ),
            " (not repeated while it lasts)"
        );
        assert_eq!(note(NO_ROUTE, false, false), "");
        assert_eq!(note("cannot connect", true, true), "");
    }
}

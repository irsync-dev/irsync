//! Log lines that look like irsync's own messages: `irsync: warning: …`.
//!
//! Without `-vv` the client shows warnings and errors only, from irsync and
//! from the libraries it uses, such as iroh. The default fmt format writes
//! them with a timestamp, colour codes and a module path, which reads like
//! a crash among irsync's own lines. This format writes the level and the
//! message the way irsync writes its warnings, and leaves the rest out.

use std::fmt;

use tracing::{Event, Level, Subscriber};
use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::fmt::{FmtContext, FormatEvent, FormatFields, MakeWriter};
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::Layer;

use crate::one_line::OneLine;

/// How log lines look on the terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogStyle {
    /// `irsync: warning: message key=value`: for a client that shows
    /// warnings alone.
    Plain,
    /// The fmt layer's default: time, level, module path, spans, fields.
    /// For `-vv` and up, `RUST_LOG`, and the daemon's log.
    Full,
}

/// The fmt layer that writes log lines to `writer` in `style`, each on one
/// line ([`OneLine`]).
pub(crate) fn fmt_layer<S, W>(style: LogStyle, writer: W) -> Box<dyn Layer<S> + Send + Sync>
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    W: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    // An event stays on one line, whatever text from the other side its
    // fields hold.
    let layer = tracing_subscriber::fmt::layer().with_writer(OneLine(writer));
    match style {
        LogStyle::Plain => layer.with_ansi(false).event_format(Plain).boxed(),
        LogStyle::Full => layer.boxed(),
    }
}

/// The event format of [`LogStyle::Plain`].
#[derive(Debug, Clone, Copy, Default)]
pub struct Plain;

impl<S, N> FormatEvent<S, N> for Plain
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    N: for<'a> FormatFields<'a> + 'static,
{
    fn format_event(
        &self,
        ctx: &FmtContext<'_, S, N>,
        mut writer: Writer<'_>,
        event: &Event<'_>,
    ) -> fmt::Result {
        let level = match *event.metadata().level() {
            Level::ERROR => "error",
            Level::WARN => "warning",
            Level::INFO => "info",
            Level::DEBUG => "debug",
            Level::TRACE => "trace",
        };
        write!(writer, "irsync: {level}: ")?;
        ctx.field_format().format_fields(writer.by_ref(), event)?;
        writeln!(writer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;
    use std::sync::{Arc, Mutex};
    use tracing_subscriber::layer::SubscriberExt;

    #[derive(Clone, Default)]
    struct Sink(Arc<Mutex<Vec<u8>>>);

    impl io::Write for Sink {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl<'a> MakeWriter<'a> for Sink {
        type Writer = Sink;
        fn make_writer(&'a self) -> Sink {
            self.clone()
        }
    }

    /// What the plain format writes for the events `f` logs.
    fn logged(f: impl FnOnce()) -> String {
        let sink = Sink::default();
        let sub = tracing_subscriber::registry().with(fmt_layer(LogStyle::Plain, sink.clone()));
        tracing::subscriber::with_default(sub, f);
        let bytes = sink.0.lock().unwrap().clone();
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn a_library_warning_reads_like_irsyncs_own() {
        let out = logged(|| {
            tracing::warn!(
                target: "iroh::socket::transports::relay::actor",
                "The relay is rate-limiting this endpoint"
            )
        });
        assert_eq!(
            out,
            "irsync: warning: The relay is rate-limiting this endpoint\n"
        );
    }

    #[test]
    fn no_time_module_path_span_or_colour() {
        let out = logged(|| {
            let _s = tracing::info_span!("session", peer = "aragorn").entered();
            tracing::error!(code = 7, "cannot connect");
        });
        assert_eq!(out, "irsync: error: cannot connect code=7\n");
    }

    #[test]
    fn a_field_from_the_peer_stays_on_one_line() {
        let out = logged(|| tracing::warn!(error = %"a\nirsync: error: forged", "refused"));
        assert_eq!(out.lines().count(), 1, "{out}");
    }
}

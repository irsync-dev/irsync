//! Log lines that look like irsync's own messages: `irsync: warning: …`.
//!
//! Without `-vv` the client shows warnings and errors only, from irsync and
//! from the libraries it uses, such as iroh. The default fmt format writes
//! them with a timestamp, colour codes and a module path, which reads like
//! a crash among irsync's own lines. This format writes the level and the
//! message the way irsync writes its warnings, and leaves the rest out.

use std::ffi::OsStr;
use std::fmt;
use std::io::IsTerminal;

use tracing::{Event, Level, Subscriber};
use tracing_subscriber::filter::{EnvFilter, LevelFilter};
use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::fmt::{FmtContext, FormatEvent, FormatFields, MakeWriter};
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::Layer;

use crate::mdns::{ShowOnce, WithNote};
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
/// line ([`OneLine`]). The writer is stderr, or the progress screen's
/// stand-in for it, so colour follows whether stderr is a terminal. `once`:
/// a failing mDNS send is shown once, and its line says so.
fn fmt_layer<S, W>(style: LogStyle, once: bool, writer: W) -> Box<dyn Layer<S> + Send + Sync>
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    W: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    let ansi = colour(
        std::io::stderr().is_terminal(),
        std::env::var_os("NO_COLOR").as_deref(),
    );
    fmt_layer_with(style, ansi, once, writer)
}

/// [`fmt_layer`] filtered by `env`, with a failing mDNS send shown once
/// below debug level ([`ShowOnce`]).
pub(crate) fn filtered_layer<S, W>(
    env: EnvFilter,
    style: LogStyle,
    writer: W,
) -> Box<dyn Layer<S> + Send + Sync>
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    W: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    // Who asks for debug output gets every line.
    let once = env.max_level_hint() < Some(LevelFilter::DEBUG);
    fmt_layer(style, once, writer).with_filter(env).boxed()
}

/// [`fmt_layer`] with colour on or off as `ansi` says.
fn fmt_layer_with<S, W>(
    style: LogStyle,
    ansi: bool,
    once: bool,
    writer: W,
) -> Box<dyn Layer<S> + Send + Sync>
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    W: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    // An event stays on one line, whatever text from the other side its
    // fields hold.
    let layer = tracing_subscriber::fmt::layer()
        .fmt_fields(WithNote { once })
        .with_writer(OneLine(writer));
    match style {
        LogStyle::Plain => layer
            .with_ansi(false)
            .event_format(ShowOnce::new(Plain, once))
            .boxed(),
        LogStyle::Full => layer
            .with_ansi(ansi)
            .map_event_format(|f| ShowOnce::new(f, once))
            .boxed(),
    }
}

/// Whether log lines get colour codes: only on a terminal, where someone
/// reads them as they come, and never with `NO_COLOR` set, to any value,
/// as for the progress block. A log file, a pipe or journald gets plain
/// text it can be grepped for (#743).
fn colour(stderr_is_terminal: bool, no_color: Option<&OsStr>) -> bool {
    stderr_is_terminal && no_color.is_none()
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
        logged_in(LogStyle::Plain, true, f)
    }

    /// What `style` writes, with colour on or off, for the events `f` logs.
    fn logged_in(style: LogStyle, ansi: bool, f: impl FnOnce()) -> String {
        let sink = Sink::default();
        let sub =
            tracing_subscriber::registry().with(fmt_layer_with(style, ansi, false, sink.clone()));
        tracing::subscriber::with_default(sub, f);
        let bytes = sink.0.lock().unwrap().clone();
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn colour_only_on_a_terminal_without_no_color() {
        assert!(colour(true, None));
        assert!(!colour(true, Some(OsStr::new(""))));
        assert!(!colour(true, Some(OsStr::new("1"))));
        assert!(!colour(false, None));
        assert!(!colour(false, Some(OsStr::new(""))));
    }

    #[test]
    fn the_full_style_has_no_colour_codes_off_a_terminal() {
        let out = logged_in(LogStyle::Full, false, || {
            tracing::info!(code = 7, "listening")
        });
        assert!(out.contains("INFO"), "{out}");
        assert!(out.contains("listening"), "{out}");
        assert!(!out.contains('\x1b'), "{out:?}");
    }

    #[test]
    fn the_full_style_has_colour_codes_on_a_terminal() {
        let out = logged_in(LogStyle::Full, true, || tracing::info!("listening"));
        assert!(out.contains('\x1b'), "{out:?}");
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

    /// What the filter `spec` and `style` let through of `f`'s events.
    fn filtered(spec: &str, style: LogStyle, f: impl FnOnce()) -> String {
        let sink = Sink::default();
        let sub = tracing_subscriber::registry().with(filtered_layer(
            EnvFilter::new(spec),
            style,
            sink.clone(),
        ));
        tracing::subscriber::with_default(sub, f);
        let bytes = sink.0.lock().unwrap().clone();
        String::from_utf8(bytes).unwrap()
    }

    /// swarm_discovery's warning for a send that failed with `e`.
    fn failed_send(e: &str) {
        tracing::warn!(target: "swarm_discovery::socket", "error sending mDNS: {}", e);
    }

    const NO_ROUTE: &str = "No route to host (os error 65)";

    #[test]
    fn a_failing_mdns_send_is_shown_once() {
        for (spec, style) in [
            ("warn", LogStyle::Plain),
            ("warn,irsync=info", LogStyle::Full),
        ] {
            let out = filtered(spec, style, || {
                for _ in 0..5 {
                    failed_send(NO_ROUTE);
                }
            });
            assert_eq!(out.matches("error sending mDNS").count(), 1, "{out}");
            assert_eq!(out.lines().count(), 1, "{out}");
            assert!(out.contains("not repeated while it lasts"), "{out}");
        }
    }

    #[test]
    fn a_repeat_held_back_leaves_the_next_line_alone() {
        let out = filtered("warn", LogStyle::Plain, || {
            for _ in 0..3 {
                failed_send(NO_ROUTE);
                tracing::warn!(target: "irsync::session", "dialing again");
            }
        });
        assert_eq!(out.matches("dialing again").count(), 3, "{out}");
        assert_eq!(out.lines().count(), 4, "{out}");
    }

    #[test]
    fn another_mdns_error_is_shown_too() {
        let out = filtered("warn", LogStyle::Plain, || {
            failed_send(NO_ROUTE);
            failed_send("Network is down (os error 50)");
            failed_send(NO_ROUTE);
        });
        assert_eq!(out.lines().count(), 2, "{out}");
    }

    #[test]
    fn debug_shows_every_failing_mdns_send() {
        for spec in ["info,irsync=debug", "debug"] {
            let out = filtered(spec, LogStyle::Full, || {
                for _ in 0..5 {
                    failed_send(NO_ROUTE);
                }
            });
            assert_eq!(out.lines().count(), 5, "{out}");
            assert!(!out.contains("not repeated"), "{out}");
        }
    }

    #[test]
    fn other_warnings_repeat() {
        let out = filtered("warn", LogStyle::Plain, || {
            for _ in 0..3 {
                tracing::warn!(target: "swarm_discovery::socket", "something else");
                tracing::warn!(target: "iroh::socket", "error sending mDNS: x");
            }
        });
        assert_eq!(out.lines().count(), 6, "{out}");
        assert!(!out.contains("something else ("), "{out}");
    }

    #[test]
    fn a_field_from_the_peer_stays_on_one_line() {
        let out = logged(|| tracing::warn!(error = %"a\nirsync: error: forged", "refused"));
        assert_eq!(out.lines().count(), 1, "{out}");
    }
}

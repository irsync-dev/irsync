//! The span tree of a session: one `session` span per side with the phases
//! and per-file spans under it, over loopback endpoints with an in-process
//! daemon.

mod common;

use irsync_cli::cli::FromArgs;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use common::{archive_opts, Flow, Harness};
use irsync_engine::session::reconnect::ReconnectOpts;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Level, Subscriber};
use tracing_subscriber::layer::{Context, SubscriberExt};
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::Layer;

const MIB: usize = 1024 * 1024;

#[derive(Clone, Debug)]
struct Rec {
    id: u64,
    name: &'static str,
    level: Level,
    parent: Option<u64>,
    fields: HashMap<String, String>,
    /// The span has closed (its last copy is gone).
    closed: bool,
}

#[derive(Default)]
struct Fields(HashMap<String, String>);

impl Visit for Fields {
    fn record_str(&mut self, f: &Field, v: &str) {
        self.0.insert(f.name().into(), v.into());
    }
    fn record_debug(&mut self, f: &Field, v: &dyn std::fmt::Debug) {
        self.0.insert(f.name().into(), format!("{v:?}"));
    }
}

static RECS: Mutex<Vec<Rec>> = Mutex::new(Vec::new());

/// Records every irsync span created, with its parent (explicit or contextual).
struct Capture;

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for Capture {
    fn on_new_span(&self, attrs: &Attributes<'_>, id: &Id, ctx: Context<'_, S>) {
        // Dependencies (quinn has `send`, `recv` and `frame` spans) are not ours.
        if !attrs.metadata().target().starts_with("irsync") {
            return;
        }
        let parent = if attrs.is_root() {
            None
        } else if let Some(p) = attrs.parent() {
            Some(p.into_u64())
        } else {
            ctx.current_span().id().map(Id::into_u64)
        };
        let mut f = Fields::default();
        attrs.record(&mut f);
        RECS.lock().unwrap().push(Rec {
            id: id.into_u64(),
            name: attrs.metadata().name(),
            level: *attrs.metadata().level(),
            parent,
            fields: f.0,
            closed: false,
        });
    }

    fn on_close(&self, id: Id, _ctx: Context<'_, S>) {
        // Ids are reused once a span closes: the latest span of this id.
        let mut recs = RECS.lock().unwrap();
        if let Some(r) = recs.iter_mut().rev().find(|r| r.id == id.into_u64()) {
            r.closed = true;
        }
    }

    fn on_record(&self, id: &Id, values: &Record<'_>, _ctx: Context<'_, S>) {
        let mut f = Fields::default();
        values.record(&mut f);
        let mut recs = RECS.lock().unwrap();
        if let Some(r) = recs.iter_mut().find(|r| r.id == id.into_u64()) {
            r.fields.extend(f.0);
        }
    }
}

/// Installs the capture layer for the whole binary (spans made on any
/// runtime or blocking thread are seen) and serializes the tests, which
/// share it; the guard returns the spans of this test only.
async fn capture() -> tokio::sync::MutexGuard<'static, ()> {
    static INIT: OnceLock<()> = OnceLock::new();
    static SERIAL: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    INIT.get_or_init(|| {
        tracing::subscriber::set_global_default(tracing_subscriber::registry().with(Capture))
            .expect("no other global subscriber in this test binary");
    });
    let guard = SERIAL.get_or_init(Default::default).lock().await;
    RECS.lock().unwrap().clear();
    guard
}

fn recs() -> Vec<Rec> {
    RECS.lock().unwrap().clone()
}

fn named<'a>(all: &'a [Rec], name: &str) -> Vec<&'a Rec> {
    all.iter().filter(|r| r.name == name).collect()
}

fn ancestors<'a>(all: &'a [Rec], r: &Rec) -> Vec<&'a Rec> {
    let mut out = Vec::new();
    let mut at = r.parent;
    while let Some(id) = at {
        let Some(p) = all.iter().find(|p| p.id == id) else {
            break;
        };
        out.push(p);
        at = p.parent;
    }
    out
}

fn side<'a>(all: &'a [Rec], name: &str, side: &str) -> Vec<&'a Rec> {
    all.iter()
        .filter(|r| r.name == name && r.fields.get("side").is_some_and(|s| s == side))
        .collect()
}

fn five_files(root: &Path) {
    for i in 0..5u8 {
        fs::write(root.join(format!("f{i}.bin")), vec![i; 40_000]).unwrap();
    }
}

fn fast() -> ReconnectOpts {
    ReconnectOpts {
        backoff_min: Duration::from_millis(100),
        ..ReconnectOpts::default()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn push_span_tree() {
    let _serial = capture().await;
    let opts = archive_opts();
    let h = Harness::new().await;
    five_files(h.src(Flow::Push));
    let (out, _) = h
        .run_reconnect(&opts, Flow::Push, fast(), h.local_side())
        .await;
    out.unwrap();

    let all = recs();
    let client = side(&all, "session", "client");
    let daemon = side(&all, "session", "daemon");
    assert_eq!(client.len(), 1, "{all:#?}");
    assert_eq!(daemon.len(), 1, "{all:#?}");
    assert_eq!(named(&all, "session").len(), 2);
    assert_eq!(client[0].parent, None);
    assert_eq!(daemon[0].parent, None);
    assert!(
        client[0].fields["session_id"].len() == 32,
        "{:?}",
        client[0]
    );
    // Not exporting: the endpoint id stays off the span (and the log lines).
    for s in [client[0], daemon[0]] {
        assert!(!s.fields.contains_key("endpoint_id"), "{s:?}");
    }
    // Only the client knows which of its sources a session is.
    assert_eq!(client[0].fields["source_index"], "0", "{:?}", client[0]);
    assert!(
        !daemon[0].fields.contains_key("source_index"),
        "{:?}",
        daemon[0]
    );
    for phase in ["handshake", "list", "plan", "transfer"] {
        let spans = named(&all, phase);
        assert!(!spans.is_empty(), "no {phase} span");
        for s in spans {
            assert!(
                ancestors(&all, s).iter().any(|a| a.name == "session"),
                "{phase} outside a session: {s:?}"
            );
        }
    }
    // Each side opened its own handshake, list and transfer under its session.
    for session in [client[0], daemon[0]] {
        for phase in ["handshake", "list", "transfer"] {
            assert!(
                named(&all, phase)
                    .iter()
                    .any(|s| ancestors(&all, s).iter().any(|a| a.id == session.id)),
                "{phase} missing under {:?}",
                session.fields["side"]
            );
        }
    }
    assert!(named(&all, "chunk").is_empty());
    assert!(named(&all, "frame").is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn file_spans_are_debug() {
    let _serial = capture().await;
    let opts = archive_opts();
    for flow in [Flow::Push, Flow::Pull] {
        RECS.lock().unwrap().clear();
        let h = Harness::new().await;
        five_files(h.src(flow));
        let (out, _) = h.run_reconnect(&opts, flow, fast(), h.local_side()).await;
        out.unwrap();

        let all = recs();
        let files = named(&all, "file");
        // Five per side.
        assert_eq!(files.len(), 10, "{flow:?}: {files:#?}");
        for f in &files {
            assert_eq!(f.level, Level::DEBUG, "{f:?}");
            assert_eq!(f.fields["kind"], "new");
            assert_eq!(
                f.parent
                    .map(|p| all.iter().find(|r| r.id == p).unwrap().name),
                Some("transfer")
            );
        }
        for child in ["hash", "send", "recv", "place"] {
            let spans = named(&all, child);
            assert!(!spans.is_empty(), "{flow:?}: no {child} span");
            for s in spans {
                assert_eq!(s.level, Level::DEBUG);
                let parent = all.iter().find(|r| Some(r.id) == s.parent).unwrap();
                assert_eq!(parent.name, "file", "{s:?}");
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reconnect_stays_in_one_session_span() {
    let _serial = capture().await;
    let opts = archive_opts();
    let h = Harness::new().await;
    let root = h.src(Flow::Push);
    for i in 0..20u32 {
        let bytes: Vec<u8> = (0..2 * MIB as u32)
            .map(|j| (j.wrapping_mul(2654435761).wrapping_add(i * 7919) >> 13) as u8)
            .collect();
        fs::write(root.join(format!("f{i:02}.bin")), bytes).unwrap();
    }
    h.daemon.fault.drop_after_bytes(10 * MIB as u64);
    let (out, reconnects) = h
        .run_reconnect(&opts, Flow::Push, fast(), h.local_side())
        .await;
    out.unwrap();
    assert!(h.daemon.fault.fired() && reconnects >= 1);

    let all = recs();
    let client = side(&all, "session", "client");
    assert_eq!(client.len(), 1, "{client:#?}");
    let connects: Vec<_> = named(&all, "connect")
        .into_iter()
        .filter(|c| c.parent == Some(client[0].id))
        .collect();
    assert!(connects.len() >= 2, "{connects:#?}");
    assert!(!named(&all, "reconnect").is_empty());
    assert!(client[0].fields["reconnects"].parse::<u64>().unwrap() >= 1);
    // The daemon saw one session per connection, each its own root.
    let daemon = side(&all, "session", "daemon");
    assert!(daemon.len() >= 2);
    assert!(daemon.iter().all(|d| d.parent.is_none()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_connection_still_records_its_network_figures() {
    let _serial = capture().await;
    // The figures come from the connection sampler, which runs only with
    // telemetry on.
    irsync_engine::telemetry::set_enabled(true);
    let opts = archive_opts();
    let h = Harness::new().await;
    let root = h.src(Flow::Push);
    for i in 0..20u32 {
        let bytes: Vec<u8> = (0..2 * MIB as u32)
            .map(|j| (j.wrapping_mul(2654435761).wrapping_add(i * 7919) >> 13) as u8)
            .collect();
        fs::write(root.join(format!("f{i:02}.bin")), bytes).unwrap();
    }
    h.daemon.fault.drop_after_bytes(10 * MIB as u64);
    let (out, _) = h
        .run_reconnect(&opts, Flow::Push, fast(), h.local_side())
        .await;
    out.unwrap();
    assert!(h.daemon.fault.fired());
    // The daemon's session on the dropped connection failed; its span
    // still carries what that connection measured.
    let all = recs();
    let daemon = side(&all, "session", "daemon");
    assert!(daemon.len() >= 2, "{daemon:#?}");
    for d in &daemon {
        for f in ["rtt_max_ms", "cwnd", "lost_packets"] {
            assert!(d.fields.contains_key(f), "{f} missing: {d:#?}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn delete_pass_has_its_span_under_the_receiving_session() {
    let _serial = capture().await;
    let args =
        irsync_cli::cli::Args::try_parse_from(["irsync", "-a", "--delete", "src/", "host:m/"])
            .unwrap();
    let opts = irsync_engine::options::SyncOptions::from_args(&args);
    let h = Harness::new().await;
    five_files(h.src(Flow::Pull));
    let extra = h.dst(Flow::Pull).join("extra.txt");
    fs::write(&extra, b"only here").unwrap();
    let (out, _) = h
        .run_reconnect(&opts, Flow::Pull, fast(), h.local_side())
        .await;
    out.unwrap();
    assert!(!extra.exists());

    let all = recs();
    // A pull: the client receives, so the client deletes.
    let client = side(&all, "session", "client");
    assert_eq!(client.len(), 1, "{all:#?}");
    let deletes = named(&all, "delete");
    assert_eq!(deletes.len(), 1, "{deletes:#?}");
    assert!(
        ancestors(&all, deletes[0])
            .iter()
            .any(|a| a.id == client[0].id),
        "delete outside the client's session: {deletes:#?}"
    );
    assert!(deletes[0].fields.contains_key("mode"), "{:?}", deletes[0]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_session_that_gives_up_still_counts_its_reconnects() {
    let _serial = capture().await;
    let opts = archive_opts();
    let h = Harness::new().await;
    five_files(h.src(Flow::Push));
    // Every connection drops right after the handshake; within a short
    // outage budget the client reconnects a few times, then gives up.
    h.daemon.fault.drop_after_ack();
    let ropts = ReconnectOpts {
        max: Duration::from_millis(800),
        backoff_min: Duration::from_millis(50),
        backoff_max: Duration::from_millis(100),
        ..ReconnectOpts::default()
    };
    let (out, reconnects) = h
        .run_reconnect(&opts, Flow::Push, ropts, h.local_side())
        .await;
    assert!(out.is_err());
    assert!(reconnects >= 1);

    let all = recs();
    let client = side(&all, "session", "client");
    assert_eq!(client.len(), 1, "{client:#?}");
    // Counted like `Outcome::reconnects`: attempts after the first. A
    // fresh start the daemon asks for is no new attempt, though the
    // callback reports `Reconnecting` for it too.
    let recorded: u32 = client[0].fields["reconnects"].parse().unwrap();
    assert!(
        (1..=reconnects).contains(&recorded),
        "{recorded} of {reconnects}: {:?}",
        client[0]
    );
}

/// A session that fails has closed its `session` span by the time it
/// returns, as one that succeeds has: the tasks it leaves to drain its
/// streams, so that the peer reads its `Error`, hold no copy of the span
/// (#657). Here the client names a path outside the export in its first
/// `PlanItem`, and the daemon refuses it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failed_session_span_closes_before_it_returns() {
    use irsync_proto::v1::receiver_frame::Msg as R;
    let _serial = capture().await;
    let h = Harness::new().await;
    fs::write(h.export.path().join("a"), b"refused").unwrap();
    let mut local = h.local_side();
    local.hooks.tamper_receiver_frames = Some(std::sync::Arc::new(|msg| match msg {
        R::Plan(mut p) => {
            p.path = b"../outside".to_vec();
            vec![R::Plan(p)]
        }
        m => vec![m],
    }));
    let (out, _) = h
        .run_reconnect(&archive_opts(), Flow::Pull, fast(), local)
        .await;
    let err = format!("{:#}", out.expect_err("the daemon took the path"));
    let all = recs();
    let client = side(&all, "session", "client");
    assert_eq!(client.len(), 1, "{err}");
    let open: Vec<_> = all
        .iter()
        .filter(|r| !r.closed && ancestors(&all, r).iter().any(|a| a.id == client[0].id))
        .map(|r| r.name)
        .collect();
    assert!(
        client[0].closed,
        "the client's session span is still open after it failed, with {open:?} under it: {err}"
    );
}

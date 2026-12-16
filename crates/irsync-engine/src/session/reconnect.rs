//! A client session that outlives its connections: dial, run the session,
//! and when the connection fails underneath it dial again (with backoff)
//! and resume the same session until `ReconnectOpts::max` has elapsed. A
//! session stored by an earlier client process with the same key is resumed
//! on start unless `--no-resume` was given.

use std::sync::atomic::Ordering;
use std::time::Duration;

use futures_util::StreamExt;
use iroh::endpoint::{ConnectError, ConnectWithOptsError, Connection, ConnectionError};
use iroh::{Endpoint, EndpointAddr, EndpointId};
use irsync_proto::v1::error::Code;
use tokio::time::Instant;
use tracing::Instrument;

use super::engine::{
    client_session_key, record_outcome, role_of, run_client_inner, session_span, Attempt,
    PeerError, SessionRefused, TransportError,
};
use super::{control::hex, LocalSide, Outcome, SessionRecord, SyncHello, CLOSE_SUPERSEDED};
use crate::net::relay_guard::{
    selected_classes, until_public, wait_allowed, PathClass, RelayGuard,
};
use crate::options::SyncOptions;
use crate::platform::local_time;
use crate::side::Side;
use crate::telemetry::{phase, Phase, PhaseKind};

/// How long to keep trying, and how long to wait between attempts.
#[derive(Debug, Clone)]
pub struct ReconnectOpts {
    /// Give up once an outage (from the first connection lost since the
    /// session last made progress) lasts this long (zero: never reconnect).
    pub max: Duration,
    /// The first wait; it doubles per attempt up to `backoff_max`, jittered.
    pub backoff_min: Duration,
    pub backoff_max: Duration,
    /// Retries for a server that has not answered yet in this run: after
    /// this many failed redials the run gives up, rather than redialling a
    /// wrong ID or a host that is down for the whole `max` window. Once a
    /// connection has been made, a dropped one is redialled until `max`.
    pub dial_retries: u32,
    /// Bounds each dial until the server has answered once (`None`: iroh's
    /// own handshake timeout). Set to [`PAIRED_FIRST_DIAL`] for a server
    /// `irsync pair` saved, so a daemon that has stopped is reported soon.
    pub first_dial_timeout: Option<Duration>,
    /// `pq_key_exchange = "require"`: refuse a connection that did not get
    /// the hybrid key exchange.
    pub require_pq: bool,
    /// Which source of the command line this session is (for its trace).
    pub source_index: usize,
    /// Keeps a session off n0's relays (`None`: any path will do). A sync
    /// waits for another path before its `Hello`, and drops a connection
    /// whose path moves onto one of them.
    pub relay_guard: Option<RelayGuard>,
}

impl Default for ReconnectOpts {
    fn default() -> Self {
        ReconnectOpts {
            max: Duration::from_secs(24 * 3600),
            backoff_min: Duration::from_secs(1),
            backoff_max: Duration::from_secs(60),
            dial_retries: 4,
            first_dial_timeout: None,
            require_pq: false,
            source_index: 0,
            relay_guard: None,
        }
    }
}

impl ReconnectOpts {
    /// The wait before reconnect `attempt` (1-based): exponential, capped
    /// at `backoff_max`, then up to a quarter of jitter on top (so clients
    /// at the cap do not synchronise); never below `backoff_min`.
    fn delay(&self, attempt: u32) -> Duration {
        let exp = self
            .backoff_min
            .saturating_mul(1u32 << attempt.saturating_sub(1).min(16));
        let base = exp.min(self.backoff_max).max(self.backoff_min);
        let jitter = getrandom::u32().expect("the system's random source");
        base + base.mul_f64(f64::from(jitter % 1000) / 4000.0)
    }
}

/// One outage: from the first connection lost since the session last made
/// progress (or since the start) until the session moves again. The time a
/// connection worked before it was lost is not part of it: a first
/// connection that planned or sent for longer than `max` without finishing
/// a file is still redialled. A connection the daemon acknowledged but that
/// moved no data and placed no file does not end it, so a daemon that
/// accepts and then drops every connection cannot keep the client retrying
/// past `max`.
#[derive(Debug, Clone, Copy)]
struct Outage {
    start: Instant,
    /// Failed connections since the last progress (sets the backoff).
    failures: u32,
}

impl Outage {
    fn new(now: Instant) -> Outage {
        Outage {
            start: now,
            failures: 0,
        }
    }

    /// A connection failed at `now`; `progress`: it moved data or placed a
    /// file. The first failure since the last progress starts the outage.
    fn failed(&mut self, now: Instant, progress: bool) {
        if progress || self.failures == 0 {
            *self = Outage::new(now);
        }
        self.failures += 1;
    }

    fn remaining(&self, now: Instant, max: Duration) -> Duration {
        max.saturating_sub(now.saturating_duration_since(self.start))
    }

    fn expired(&self, now: Instant, max: Duration) -> bool {
        now.saturating_duration_since(self.start) >= max
    }
}

/// In a failed session's error when no dial ever reached the daemon (the
/// run gave up after `dial_retries`), as opposed to a daemon that answered
/// and refused. Found with `anyhow::Error::downcast_ref`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NeverReached;

impl std::fmt::Display for NeverReached {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the daemon never answered")
    }
}

impl std::error::Error for NeverReached {}

/// The connection's state, as reported to the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnState {
    Connecting,
    /// The selected path is a direct (IP) path.
    Direct,
    /// The selected path goes through a relay.
    Relay,
    /// The connection was lost; dialling again.
    Reconnecting {
        attempt: u32,
    },
}

/// What to do after a failed attempt.
enum Next {
    /// The connection failed underneath the session: dial again.
    Retry,
    /// The daemon does not know the session: start a fresh one.
    Fresh,
    /// The daemon closed the connection with a final answer (see
    /// [`FINAL_CLOSE_CODES`]); `reason` is its close reason, as text.
    ClosedByDaemon {
        code: u32,
        reason: String,
    },
    Fatal,
}

/// Close codes that are a final answer: unauthorized, rejected, and
/// superseded (another client process resumed this session; two runs must
/// not keep taking it from each other).
const FINAL_CLOSE_CODES: [u32; 3] = [1, 2, CLOSE_SUPERSEDED];

fn classify(err: &anyhow::Error, conn: Option<&Connection>) -> Next {
    if let Some(r) = err.chain().find_map(|e| e.downcast_ref::<SessionRefused>()) {
        return if r.code == Code::BadSession {
            Next::Fresh
        } else {
            Next::Fatal
        };
    }
    if err.chain().any(|e| e.is::<PeerError>()) {
        return Next::Fatal;
    }
    if let Some(ConnectionError::ApplicationClosed(c)) = conn.and_then(|c| c.close_reason()) {
        if let Some(&code) = FINAL_CLOSE_CODES
            .iter()
            .find(|&&code| c.error_code == code.into())
        {
            return Next::ClosedByDaemon {
                code,
                reason: String::from_utf8_lossy(&c.reason).into_owned(),
            };
        }
    }
    if err.chain().any(|e| e.is::<TransportError>()) {
        Next::Retry
    } else {
        Next::Fatal
    }
}

/// What a daemon's final close means for this run: a refusal for want of a
/// direct path, once the daemon has acknowledged a session in this run
/// (`acked`), is a path that moved onto n0's relay, so the run redials;
/// before that, or for any other close, it stays final.
fn after_daemon_close(code: u32, reason: String, acked: bool) -> Next {
    let (direct_code, direct_reason) = crate::net::DIRECT_REQUIRED_CLOSE;
    if acked && code == direct_code && reason.as_bytes() == direct_reason {
        Next::Retry
    } else {
        Next::ClosedByDaemon { code, reason }
    }
}

/// What to do about a key the daemon will not let use `remote` (`HOST:PATH`
/// as typed). The daemon cannot say which export is missing a grant, or
/// whether the path is exported at all, so the hint names both remedies.
pub fn no_access_hint(remote: &str, client: &EndpointId) -> String {
    format!(
        "the daemon rejected this client's key: no access to {remote}. On the daemon's \
         machine, irsync grant list {client} shows what this key may reach; \
         irsync grant add EXPORT {client} grants an export, irsync export add NAME:PATH \
         exports a directory (irsync id list prints this id, on its client line)"
    )
}

/// The message for a connection the daemon closed with a final code. An
/// unauthorized key (code 1: no grants at all) is the likeliest first-run
/// mistake, so that one is the hint.
fn describe_close(code: u32, reason: &str, remote: &str, client: &EndpointId) -> String {
    match code {
        1 => no_access_hint(remote, client),
        _ => format!("the daemon closed the connection: {reason}"),
    }
}

/// A failed dial to `target`. When no lookup found any address for it, the
/// usual cause is a host entry holding the server's client ID instead of its
/// daemon's, or a daemon that isn't running, so the message says how to check.
pub(crate) fn describe_dial(target: &EndpointId, err: &ConnectError) -> String {
    let no_address = matches!(
        err,
        ConnectError::Connect {
            source: ConnectWithOptsError::NoAddress { .. },
            ..
        }
    );
    if no_address {
        format!(
            "connecting to {target}: no address found for it. Is this the daemon's \
             EndpointId? On the server, `irsync id list` prints it on its daemon line (the \
             client line is another key). Also check that the daemon is running there."
        )
    } else {
        format!("connecting to {target}: {err}")
    }
}

/// The usual reason a host added by hand never answers: its entry holds
/// the server's client ID, not its daemon's.
pub const WRONG_ID_HINT: &str = "if you added this server's ID by hand, it must be the \
     daemon's EndpointId: on the server, irsync id list prints it on its daemon line \
     (the client line is another key). Also check that the daemon is running there";

/// The words every pointer to the daemon's id shares, so that one is not
/// added twice.
const ID_HINT_MARK: &str = "prints it on its daemon line";

/// A name that is neither a saved server nor an EndpointId. `config_file`
/// is where saved servers are looked up.
pub fn not_paired(host: &str, config_file: &std::path::Path) -> String {
    format!(
        "{host} is not a saved server or an EndpointId (saved servers are in {}). \
         To set it up over ssh: irsync pair {host}. To add it by hand: \
         irsync server add {host} <daemon-id>",
        config_file.display()
    )
}

/// A name saved as a client only, with no server of that name.
pub fn client_only(host: &str) -> String {
    format!(
        "{host} is saved as a client only: this machine has never dialled its \
         daemon. To set it up over ssh: irsync pair {host}"
    )
}

/// How long the first dial to a server `irsync pair` saved (one with an
/// `ssh` value) waits for an answer. Such a server is not retried before
/// it has answered unless a `dial_retries` is set (the flag, its table or
/// `[defaults]`): its daemon is either up, or stopped and to be started
/// again with `irsync pair`.
pub const PAIRED_FIRST_DIAL: Duration = Duration::from_secs(15);

/// A saved server with an `ssh` value that never answered.
pub(crate) fn not_answering(name: &str) -> String {
    format!(
        "{name} did not answer. On {name}, check that the daemon is running: \
         systemctl --user status irsync (Linux) or launchctl list \
         org.irsync.daemon (macOS). Its log: journalctl --user -u irsync for a \
         systemd service, ~/Library/Logs/irsync/daemon.log on macOS, else \
         ~/.local/state/irsync/daemon.log. To start it again \
         from here: irsync pair {name}"
    )
}

/// A server that never answered, explained: `paired` (the name of a saved
/// server with an `ssh` value) is told how to start its daemon again; any
/// other gets [`WRONG_ID_HINT`] (see [`with_wrong_id_hint`]).
pub fn never_reached(err: anyhow::Error, paired: Option<&str>) -> anyhow::Error {
    match paired {
        Some(name) => anyhow::anyhow!("{err:#}; {}", not_answering(name)),
        None => with_wrong_id_hint(err),
    }
}

/// `err` with [`WRONG_ID_HINT`] after it, unless it already points at
/// the daemon line of `irsync id list` (as a dial that found no address does).
pub(crate) fn with_wrong_id_hint(err: anyhow::Error) -> anyhow::Error {
    let text = format!("{err:#}");
    if text.contains(ID_HINT_MARK) {
        err
    } else {
        anyhow::anyhow!("{text}; {WRONG_ID_HINT}")
    }
}

/// A failed one-shot exchange (a listing) explained the way a session's
/// final failure is: the daemon's close code or its refusal become the
/// no-access hint; anything else is returned as is.
pub fn explain(
    err: anyhow::Error,
    conn: Option<&Connection>,
    remote: &str,
    client: &EndpointId,
) -> anyhow::Error {
    match classify(&err, conn) {
        Next::ClosedByDaemon { code, reason } => {
            anyhow::anyhow!(describe_close(code, &reason, remote, client))
        }
        _ => match err
            .chain()
            .find_map(|e| e.downcast_ref::<SessionRefused>())
            .and_then(|r| describe_refusal(r, remote, client))
        {
            Some(hint) => anyhow::anyhow!(hint),
            None => err,
        },
    }
}

/// Why a sync gave up when the only path to `host` (as typed) was n0's
/// relay for `waited`.
pub fn no_direct_path_message(host: &str, waited: Duration) -> String {
    format!(
        "no direct path to {host} after {}; n0's relays are used only to connect.\n  \
         Allow transfers over them with --relay transfer (the daemon must allow them too), \
         or run a relay of your own and set it on both sides (--relay URL).",
        crate::config::duration::format(waited)
    )
}

/// One dial of `target` from `endpoint`, bounded by `limit` (`None`:
/// iroh's own handshake timeout, about 60 s). The connection is marked with
/// this side's id for a capture. The error is the line that says why the
/// dial failed.
pub async fn dial_once(
    endpoint: &Endpoint,
    target: &EndpointAddr,
    limit: Option<Duration>,
) -> Result<Connection, String> {
    // Dialled in a task of its own, which no span follows: the QUIC library
    // spawns the connection's driver in the span current while it dials,
    // and that task lasts as long as the connection. In the caller's
    // `connect` span it would keep `connect`, and the `session` above it,
    // open until the connection has drained (#657). Aborted if given up on.
    let dial = {
        let (endpoint, target) = (endpoint.clone(), target.clone());
        let task = tokio_util::task::AbortOnDropHandle::new(tokio::spawn(async move {
            endpoint.connect(target, irsync_proto::ALPN).await
        }));
        async move {
            task.await
                .unwrap_or_else(|e| std::panic::resume_unwind(e.into_panic()))
        }
    };
    let conn = match limit {
        Some(limit) => match tokio::time::timeout(limit, dial).await {
            Ok(r) => r.map_err(|e| describe_dial(&target.id, &e))?,
            Err(_) => {
                return Err(format!(
                    "connecting to {}: no answer within {} s",
                    target.id,
                    limit.as_secs()
                ))
            }
        },
        None => dial.await.map_err(|e| describe_dial(&target.id, &e))?,
    };
    crate::net::tap::ConnTap::of(&conn).set_local_id(endpoint.id());
    Ok(conn)
}

/// With `require`, closes `conn` and fails unless its handshake agreed on
/// the post-quantum hybrid key exchange. Call it before the first irsync
/// message is sent. The error is final: a redial would get the same answer.
pub fn check_pq_key_exchange(
    conn: &Connection,
    require: bool,
    target: &EndpointId,
) -> anyhow::Result<()> {
    if !require || crate::net::has_pq_key_exchange(conn) {
        return Ok(());
    }
    let got = crate::net::key_exchange(conn).unwrap_or_else(|| "unknown".into());
    conn.close(2u32.into(), b"post-quantum key exchange required");
    Err(anyhow::anyhow!(
        "the daemon {} does not offer post-quantum key exchange (the connection got {got}), \
         and pq_key_exchange = \"require\" refuses such a connection. Upgrade irsync on \
         the daemon's machine, or allow it with --pq-key-exchange prefer",
        target.fmt_short()
    ))
}

/// Runs `ask`, one request and its reply, on a connection to `target`,
/// dialled the way a session's first connection is: each dial bounded by
/// `opts.first_dial_timeout`, up to `opts.dial_retries` retries with backoff
/// within `opts.max`. A connection lost before the reply counts as a failed
/// try too; a daemon that never answered gives [`NeverReached`]. A refusal
/// or a final close is explained as for a session and not retried.
pub async fn ask_with_retries<T, F, Fut>(
    endpoint: &Endpoint,
    target: EndpointAddr,
    remote: &str,
    opts: ReconnectOpts,
    ask: F,
) -> anyhow::Result<T>
where
    F: Fn(Connection) -> Fut,
    Fut: std::future::Future<Output = anyhow::Result<T>>,
{
    let start = Instant::now();
    let mut attempt = 0u32;
    // Set once a dial has gone through.
    let mut reached = false;
    loop {
        let dialled = dial_once(endpoint, &target, opts.first_dial_timeout).await;
        let err = match dialled {
            Ok(conn) => {
                reached = true;
                let res = match check_pq_key_exchange(&conn, opts.require_pq, &target.id) {
                    Ok(()) => ask(conn.clone()).await,
                    Err(e) => Err(e),
                };
                // Read while the connection is as the daemon left it: once
                // closed here, it no longer says why the daemon closed it.
                let res = res.map_err(|e| match classify(&e, Some(&conn)) {
                    // Lost underneath the request: try again, as for a dial.
                    Next::Retry => Ok(e),
                    _ => Err(explain(e, Some(&conn), remote, &endpoint.id())),
                });
                conn.close(0u32.into(), b"done");
                match res {
                    Ok(answer) => return Ok(answer),
                    Err(Ok(retry)) => retry,
                    Err(Err(fatal)) => return Err(fatal),
                }
            }
            Err(msg) => anyhow::Error::new(TransportError(msg)),
        };
        let elapsed = start.elapsed();
        if attempt >= opts.dial_retries || elapsed >= opts.max {
            let tries = attempt + 1;
            let plural = if tries == 1 { "" } else { "s" };
            let err = if reached {
                err
            } else {
                err.context(NeverReached)
            };
            return Err(err.context(format!("gave up after {tries} attempt{plural}")));
        }
        attempt += 1;
        let wait = opts.delay(attempt).min(opts.max - elapsed);
        tracing::warn!(
            error = %format!("{err:#}"),
            attempt,
            of = opts.dial_retries,
            wait_ms = wait.as_millis() as u64,
            "could not connect; retrying"
        );
        tokio::time::sleep(wait).await;
    }
}

/// What `path` is on the daemon ([`super::single::probe`]), asked before a
/// pull picks its local root, through [`ask_with_retries`]. No reply within
/// `timeout` (`--idle-timeout`) counts as a failed try.
pub async fn probe_path(
    endpoint: &Endpoint,
    target: EndpointAddr,
    path: &[u8],
    remote: &str,
    opts: ReconnectOpts,
    timeout: Option<Duration>,
) -> anyhow::Result<irsync_proto::v1::path_info::Kind> {
    ask_with_retries(endpoint, target, remote, opts, |conn| async move {
        super::single::probe(&conn, path, timeout).await
    })
    .await
}

/// The hint for a `Hello` the daemon refused as unauthorized (a key with
/// grants, for a path it may not use); `None` for any other refusal.
fn describe_refusal(r: &SessionRefused, remote: &str, client: &EndpointId) -> Option<String> {
    (r.code == Code::Unauthorized).then(|| no_access_hint(remote, client))
}

/// The session an earlier run left for this key, if any.
async fn stored_session(local: &LocalSide, key: Vec<u8>) -> Option<SessionRecord> {
    let index = local.index.clone();
    let row = tokio::task::spawn_blocking(move || {
        index
            .lock()
            .map_err(|_| anyhow::anyhow!("index poisoned"))?
            .load_session_by_key(&key)
            .map_err(anyhow::Error::from)
    })
    .await;
    match row {
        Ok(Ok(Some(row))) => SessionRecord::from_row(&row).ok(),
        Ok(Ok(None)) => None,
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "looking up a stored session failed");
            None
        }
        Err(e) => {
            tracing::warn!(error = %e, "looking up a stored session failed");
            None
        }
    }
}

/// Waits until `conn`'s path is not one of `guard`'s relays. With no such
/// path in time, the run fails for good (with [`no_direct_path_message`])
/// unless the daemon has acknowledged a session in it (`acked`): then it
/// is a lost connection and redialled.
async fn guard_path(
    conn: &Connection,
    guard: &RelayGuard,
    host: &str,
    acked: bool,
) -> anyhow::Result<()> {
    // Said at info only when there is something to wait for: the first
    // path seen is n0's relay.
    let mut first = true;
    let classes = selected_classes(conn, &guard.public).inspect(move |class| {
        if std::mem::take(&mut first) {
            if *class == PathClass::PublicRelay {
                tracing::info!("waiting for a direct path");
            } else {
                tracing::debug!(?class, "waiting for a direct path");
            }
        }
    });
    match wait_allowed(classes, guard.direct_timeout).await {
        Ok(()) => Ok(()),
        Err(e) => {
            let msg = no_direct_path_message(host, e.0);
            Err(if acked {
                anyhow::Error::new(TransportError(msg))
            } else {
                anyhow::anyhow!(msg)
            })
        }
    }
}

/// Runs the session `run` until it ends or `conn`'s path moves onto one
/// of `guard`'s relays. Then it closes the connection, to be redialled,
/// and lets the session wind down through its own error path (the index
/// is flushed, its tasks stopped) rather than dropping it mid-flight.
pub async fn close_on_public<T>(
    conn: &Connection,
    guard: &RelayGuard,
    run: impl std::future::Future<Output = anyhow::Result<T>>,
) -> anyhow::Result<T> {
    let mut run = std::pin::pin!(run);
    tokio::select! {
        out = &mut run => return out,
        () = until_public(selected_classes(conn, &guard.public)) => {}
    }
    tracing::warn!("the path moved to n0's relay; closing the connection");
    conn.close(0u32.into(), b"path moved to a public relay");
    // A session that finished in the meantime stands; any error is the close.
    run.await.map_err(|e| {
        tracing::debug!(error = %format!("{e:#}"), "the session wound down after the close");
        anyhow::Error::new(TransportError("the path moved to n0's relay".into()))
    })
}

/// Runs `fut` while reporting the connection's selected path (direct or
/// relayed) whenever it changes.
async fn watch_paths<F: std::future::Future>(
    conn: &Connection,
    fut: F,
    on_state: &mut impl FnMut(ConnState),
) -> F::Output {
    let mut fut = std::pin::pin!(fut);
    let mut paths = std::pin::pin!(conn.paths_stream());
    let (mut last, mut paths_done) = (None, false);
    loop {
        tokio::select! {
            out = &mut fut => return out,
            list = paths.next(), if !paths_done => match list {
                Some(list) => {
                    let state = list.iter().find(|p| p.is_selected()).map(|p| {
                        if p.is_relay() {
                            ConnState::Relay
                        } else {
                            ConnState::Direct
                        }
                    });
                    if state.is_some() && state != last {
                        last = state;
                        on_state(state.unwrap_or(ConnState::Connecting));
                    }
                }
                None => paths_done = true,
            },
        }
    }
}

/// Runs one client session to completion across connections. `hello_for`
/// builds the `Hello` for a session id (`None`: a new session). Transport
/// failures are retried with backoff until `opts.max` has elapsed; a daemon
/// that no longer knows the session gets one immediate fresh attempt; every
/// other error is returned as is. The whole run is one `session` span; each
/// attempt is a `connect` span under it.
#[allow(clippy::too_many_arguments)]
pub async fn run_with_reconnect(
    endpoint: &Endpoint,
    target: impl Into<EndpointAddr>,
    remote: &str,
    hello_for: impl Fn(Option<[u8; 16]>) -> SyncHello,
    local: LocalSide,
    sync_opts: &SyncOptions,
    opts: ReconnectOpts,
    on_state: impl FnMut(ConnState),
) -> anyhow::Result<Outcome> {
    let target: EndpointAddr = target.into();
    let span = session_span(
        Side::Client,
        hello_for(None).direction,
        target.id.fmt_short().to_string(),
        Some(opts.source_index),
        &endpoint.id().to_string(),
    );
    let res = attempts(
        endpoint, target, remote, hello_for, local, sync_opts, opts, &span, on_state,
    )
    .instrument(span.clone())
    .await;
    if let Ok(out) = &res {
        record_outcome(&span, out);
    }
    res
}

#[allow(clippy::too_many_arguments)]
async fn attempts(
    endpoint: &Endpoint,
    target: impl Into<EndpointAddr>,
    remote: &str,
    hello_for: impl Fn(Option<[u8; 16]>) -> SyncHello,
    local: LocalSide,
    sync_opts: &SyncOptions,
    opts: ReconnectOpts,
    span: &tracing::Span,
    mut on_state: impl FnMut(ConnState),
) -> anyhow::Result<Outcome> {
    let bus = local.bus.clone();
    // How the latest connection was made, for the outcome.
    let kind = std::sync::Arc::new(std::sync::Mutex::new(None));
    // The attempt's `connect` phase, open until the connection reports its path.
    let connecting: std::sync::Arc<std::sync::Mutex<Option<Phase>>> = Default::default();
    let mut on_state = {
        let (kind, connecting) = (kind.clone(), connecting.clone());
        move |s: ConnState| {
            if matches!(s, ConnState::Direct | ConnState::Relay) {
                *kind.lock().unwrap() = Some(s);
                if let Some(p) = connecting.lock().unwrap().take() {
                    p.span().record(
                        "path",
                        if s == ConnState::Direct {
                            "direct"
                        } else {
                            "relay"
                        },
                    );
                }
            }
            bus.emit(super::Event::Conn(s));
            on_state(s);
        }
    };
    let target: EndpointAddr = target.into();
    let key = client_session_key(target.id, &hello_for(None), &local, sync_opts).await?;
    let mut session = match stored_session(&local, key).await {
        Some(rec) if !sync_opts.no_resume => {
            if !sync_opts.quiet {
                tracing::warn!(
                    "resuming session {} from {}",
                    hex(&rec.id[..4]),
                    local_time(rec.updated_at)
                );
            }
            Some(rec.id)
        }
        Some(rec) => {
            tracing::info!(session = %hex(&rec.id), "--no-resume: starting a new session");
            None
        }
        None => None,
    };
    let role = role_of(Side::Client, hello_for(None).direction);
    let mut outage = Outage::new(Instant::now());
    let mut attempt = 0u32;
    // Set by the first dial that succeeds; until then retries are few.
    let mut reached = false;
    // The key exchange group of the latest connection, for the outcome.
    let mut key_exchange = None;
    // Set once the daemon has acknowledged a session in this run (it got
    // past both sides' relay guards): a later connection that finds no
    // direct path is then a lost connection, not final. A client's own
    // wait passing is not enough, or a daemon that never sees a direct
    // path would be redialled for the whole `max`.
    let mut acked = false;
    let host = remote.split_once(':').map_or(remote, |(h, _)| h);
    loop {
        on_state(match attempt {
            0 => ConnState::Connecting,
            n => ConnState::Reconnecting { attempt: n },
        });
        let mut tried = Attempt::default();
        let connect = phase(PhaseKind::Connect, Side::Client, role, None);
        connect.span().record("attempt", attempt);
        let limit = opts.first_dial_timeout.filter(|_| !reached);
        let dialled = dial_once(endpoint, &target, limit)
            .instrument(connect.span().clone())
            .await;
        *connecting.lock().unwrap() = Some(connect);
        let (res, conn) = match dialled {
            Ok(conn) => {
                reached = true;
                key_exchange = crate::net::key_exchange(&conn);
                tracing::info!(
                    key_exchange = key_exchange.as_deref().unwrap_or("unknown"),
                    "handshake done"
                );
                let res = match check_pq_key_exchange(&conn, opts.require_pq, &target.id) {
                    Ok(()) => {
                        let run = async {
                            if let Some(g) = &opts.relay_guard {
                                guard_path(&conn, g, host, acked).await?;
                            }
                            // Boxed: the session's future is large, and both
                            // arms below would otherwise hold it on the stack.
                            let run = Box::pin(run_client_inner(
                                conn.clone(),
                                hello_for(session),
                                local.clone(),
                                sync_opts,
                                span,
                                &mut tried,
                            ));
                            match &opts.relay_guard {
                                Some(g) => close_on_public(&conn, g, run).await,
                                None => run.await,
                            }
                        };
                        watch_paths(&conn, run, &mut on_state).await
                    }
                    Err(e) => Err(e),
                };
                (res, Some(conn))
            }
            Err(msg) => (Err(anyhow::Error::new(TransportError(msg))), None),
        };
        connecting.lock().unwrap().take();
        let next = res.as_ref().err().map(|e| classify(e, conn.as_ref()));
        // Why a retry would dial again: the dial failed, or a connection dropped.
        let reason = if conn.is_some() { "lost" } else { "dial" };
        if let Some(c) = &conn {
            c.close(0u32.into(), b"done");
        }
        let err = match res {
            Ok(mut out) => {
                out.reconnects = attempt;
                out.conn = *kind.lock().unwrap();
                out.key_exchange = key_exchange;
                return Ok(out);
            }
            Err(e) => e,
        };
        if tried.acked.is_some() {
            session = tried.acked;
            acked = true;
        }
        let progress = tried.progress.load(Ordering::Relaxed);
        let next = match next {
            Some(Next::ClosedByDaemon { code, reason }) => {
                Some(after_daemon_close(code, reason, acked))
            }
            other => other,
        };
        match next {
            Some(Next::Fresh) if session.is_some() => {
                // Gone on the daemon (finished or expired): start over at once.
                tracing::warn!(error = %format!("{err:#}"), "the daemon does not know the session; starting a new one");
                session = None;
                continue;
            }
            Some(Next::Retry) => {}
            Some(Next::ClosedByDaemon { code, reason }) => {
                return Err(anyhow::anyhow!(describe_close(
                    code,
                    &reason,
                    remote,
                    &endpoint.id()
                )));
            }
            _ => {
                let refused = err
                    .chain()
                    .find_map(|e| e.downcast_ref::<SessionRefused>())
                    .and_then(|r| describe_refusal(r, remote, &endpoint.id()));
                return Err(match refused {
                    Some(hint) => anyhow::anyhow!(hint),
                    None => err,
                });
            }
        }
        let now = Instant::now();
        outage.failed(now, progress);
        if outage.expired(now, opts.max) {
            return Err(if reached {
                err
            } else {
                err.context(NeverReached)
            });
        }
        if !reached && attempt >= opts.dial_retries {
            let tries = attempt + 1;
            let plural = if tries == 1 { "" } else { "s" };
            return Err(err
                .context(NeverReached)
                .context(format!("gave up after {tries} attempt{plural}")));
        }
        attempt += 1;
        // Kept current on the `session` span, so a session that fails in the
        // end still says how often it reconnected.
        span.record("reconnects", u64::from(attempt));
        // Never sleep past the end of the outage budget: one last try then.
        let wait = opts
            .delay(outage.failures)
            .min(outage.remaining(now, opts.max));
        if reached {
            tracing::warn!(
                error = %format!("{err:#}"),
                attempt,
                wait_ms = wait.as_millis() as u64,
                "connection lost; reconnecting"
            );
        } else {
            tracing::warn!(
                error = %format!("{err:#}"),
                attempt,
                of = opts.dial_retries,
                wait_ms = wait.as_millis() as u64,
                "could not connect; retrying"
            );
        }
        if crate::telemetry::enabled() {
            let mut labels = crate::telemetry::labels(Side::Client, role, None);
            labels.push(metrics::Label::from_static_parts("reason", reason));
            metrics::counter!("irsync_reconnects_total", labels).increment(1);
        }
        let reconnect = phase(PhaseKind::Reconnect, Side::Client, role, None);
        reconnect.span().record("attempt", attempt);
        reconnect.span().record("reason", format!("{err:#}"));
        tokio::time::sleep(wait)
            .instrument(reconnect.span().clone())
            .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unauthorized_close_and_refusal_share_the_hint() {
        let id = iroh::SecretKey::from_bytes(&[7; 32]).public();
        let close = describe_close(1, "unauthorized", "theoden:/srv/x", &id);
        let refused = describe_refusal(
            &SessionRefused {
                code: Code::Unauthorized,
                message: "no access to \"/srv/x\"".into(),
            },
            "theoden:/srv/x",
            &id,
        )
        .unwrap();
        for msg in [&close, &refused] {
            assert!(msg.contains("no access to theoden:/srv/x"), "{msg}");
            assert!(msg.contains(&format!("irsync grant list {id}")), "{msg}");
            assert!(
                msg.contains(&format!("irsync grant add EXPORT {id}")),
                "{msg}"
            );
            assert!(msg.contains("irsync export add NAME:PATH"), "{msg}");
            assert!(msg.contains("irsync id list"), "{msg}");
        }
        assert!(describe_refusal(
            &SessionRefused {
                code: Code::ReadOnly,
                message: "x".into()
            },
            "t:/p",
            &id
        )
        .is_none());
        let other = describe_close(2, "hello timeout", "t:/p", &id);
        assert!(
            other.contains("hello timeout") && !other.contains("grant"),
            "{other}"
        );
    }

    #[tokio::test]
    async fn dial_without_any_address_points_at_the_daemon_id() {
        let ep = crate::net::build_endpoint(crate::net::EndpointOpts::isolated(
            iroh::SecretKey::generate(),
        ))
        .await
        .unwrap();
        let target = iroh::SecretKey::from_bytes(&[9; 32]).public();
        let err = ep
            .connect(EndpointAddr::new(target), irsync_proto::ALPN)
            .await
            .unwrap_err();
        let msg = describe_dial(&target, &err);
        assert!(msg.contains(&target.to_string()), "{msg}");
        assert!(msg.contains("prints it on its daemon line"), "{msg}");
        ep.close().await;
    }

    #[test]
    fn wrong_id_hint_is_added_once() {
        let count = |e: &anyhow::Error| {
            format!("{e:#}")
                .matches("prints it on its daemon line")
                .count()
        };
        let e = with_wrong_id_hint(anyhow::anyhow!("gave up after 1 attempt: timed out"));
        let text = format!("{e:#}");
        assert!(text.contains("gave up after 1 attempt"), "{text}");
        assert!(text.contains("added this server's ID by hand"), "{text}");
        assert_eq!(count(&e), 1, "{text}");
        let twice = with_wrong_id_hint(e);
        assert_eq!(count(&twice), 1, "{twice:#}");
        // The no-address dial error already says it: left as it is.
        let had = anyhow::anyhow!(
            "no address found. On the server, `irsync id list` prints it on its daemon line"
        );
        let before = format!("{had:#}");
        assert_eq!(format!("{:#}", with_wrong_id_hint(had)), before);
    }

    #[test]
    fn never_reached_names_pair_for_a_paired_server() {
        let paired = format!(
            "{:#}",
            never_reached(anyhow::anyhow!("gave up after 1 attempt"), Some("myserver"))
        );
        assert!(
            paired.starts_with("gave up after 1 attempt; myserver did not answer."),
            "{paired}"
        );
        assert!(
            paired.contains("launchctl list org.irsync.daemon"),
            "{paired}"
        );
        assert!(paired.ends_with("irsync pair myserver"), "{paired}");
        assert!(!paired.contains("prints it on its daemon line"), "{paired}");
        let other = format!(
            "{:#}",
            never_reached(anyhow::anyhow!("gave up after 1 attempt"), None)
        );
        assert!(other.contains("added this server's ID by hand"), "{other}");
    }

    #[test]
    fn backoff_grows_to_the_cap_and_never_drops_below_the_floor() {
        let o = ReconnectOpts::default();
        for attempt in 1..40 {
            let d = o.delay(attempt);
            assert!(d >= Duration::from_secs(1), "{attempt}: {d:?}");
            assert!(d <= Duration::from_secs(75), "{attempt}: {d:?}");
        }
        assert!(o.delay(1) < Duration::from_millis(1300));
        assert!(o.delay(20) >= Duration::from_secs(60));
    }

    #[test]
    fn acked_without_progress_does_not_reset_outage() {
        let max = Duration::from_secs(3);
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut o = Outage::new(t0);
        // Every connection is acknowledged and dropped before moving data.
        for i in 1..=20u64 {
            o.failed(at(i * 200), false);
        }
        assert_eq!(o.failures, 20);
        assert!(o.expired(at(4000), max), "acks alone kept the outage open");
        // A connection that moved data ends the outage and the backoff.
        o.failed(at(4000), true);
        assert_eq!(o.failures, 1);
        assert!(!o.expired(at(5000), max));
        assert!(o.expired(at(7000), max));
    }

    /// The outage starts when a connection is lost, not when the run (or
    /// the connection) started: a first connection that worked for longer
    /// than `max` without counted progress is still redialled.
    #[test]
    fn a_long_first_connection_is_not_an_outage() {
        let max = Duration::from_secs(60);
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut o = Outage::new(t0);
        o.failed(at(90), false);
        assert_eq!(o.failures, 1);
        assert!(!o.expired(at(90), max), "gave up without a redial");
        // From then on, failures without progress keep the outage running.
        o.failed(at(120), false);
        assert!(!o.expired(at(149), max));
        assert!(o.expired(at(150), max));
        // `--reconnect 0` still gives up at the first loss.
        let mut o = Outage::new(t0);
        o.failed(at(90), false);
        assert!(o.expired(at(90), Duration::ZERO));
    }

    #[test]
    fn classifies_errors() {
        let refused = |code| {
            anyhow::Error::new(SessionRefused {
                code,
                message: String::new(),
            })
        };
        assert!(matches!(
            classify(&refused(Code::BadSession), None),
            Next::Fresh
        ));
        assert!(matches!(
            classify(&refused(Code::ReadOnly), None),
            Next::Fatal
        ));
        let lost = anyhow::Error::new(TransportError("lost".into())).context("session");
        assert!(matches!(classify(&lost, None), Next::Retry));
        let peer = anyhow::Error::new(PeerError("disk full".into()));
        assert!(matches!(classify(&peer, None), Next::Fatal));
        assert!(matches!(
            classify(&anyhow::anyhow!("local trouble"), None),
            Next::Fatal
        ));
    }

    #[test]
    fn direct_required_close_is_retried_only_after_an_ack() {
        let (code, reason) = crate::net::DIRECT_REQUIRED_CLOSE;
        let reason = String::from_utf8(reason.to_vec()).unwrap();
        assert!(matches!(
            after_daemon_close(code, reason.clone(), true),
            Next::Retry
        ));
        // No session acknowledged yet (whether or not this client's own
        // wait passed): the daemon's refusal is the run's answer.
        assert!(matches!(
            after_daemon_close(code, reason, false),
            Next::ClosedByDaemon { code: 2, .. }
        ));
        // Any other final close stays final.
        assert!(matches!(
            after_daemon_close(2, "rejected".into(), true),
            Next::ClosedByDaemon { .. }
        ));
    }

    #[test]
    fn local_time_is_formatted() {
        let s = local_time(1_500_000_000);
        assert_eq!(s.len(), 19, "{s}");
        assert!(s.starts_with("2017-07-1"), "{s}");
    }
}

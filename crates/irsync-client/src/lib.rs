//! The client side of irsync: starts the engine as a client, reaches a
//! server ([`connect`]), runs a sync of one or more sources ([`sync`]) and
//! lists a server's exports ([`list_exports`]). The command line, logging
//! and exit codes stay in the binary.

// Unsafe code calls into the operating system, which is irsync-platform's
// work. Anywhere else it needs its own allow and a reason.
#![deny(unsafe_code)]

pub mod admin;
mod connect;
mod plan;

use std::sync::Arc;
use std::time::Instant;

use anyhow::{bail, Context};
use iroh::EndpointAddr;
use irsync_proto::v1::{hello, ExportEntry, ListExports, PairRequest, SyncRequest};

use connect::client_state_dir;
pub use connect::{
    client_identity, client_key, connect, dial, saved_by_ssh, use_state_dir, Connected,
};
use irsync_engine::filter::FilterSet;
use irsync_engine::fs::paths::escape_text;
use irsync_engine::index::Index;
use irsync_engine::location::Location;
use irsync_engine::net::udp_watch::UdpWatch;
use irsync_engine::options::{Direction, SyncOptions};
use irsync_engine::session::engine::TransportError;
use irsync_engine::session::reconnect::{
    ask_with_retries, probe_path, run_with_reconnect, ConnState, NeverReached, ReconnectOpts,
};
use irsync_engine::session::{
    remote_name, resolve_roots, Event, EventBus, LocalSide, Outcome, Party, SessionSummary, Shown,
    SyncHello,
};
use irsync_engine::telemetry::meter::Usage;
use plan::{pull_plan, push_plan, Plan};

/// How long `irsync pair` keeps looking for the daemon it just set up
/// before it gives up: a new daemon may need a few seconds before the
/// lookups find it (#312).
pub const PAIR_CHECK: std::time::Duration = std::time::Duration::from_secs(30);

/// [`PAIR_CHECK`]; a test-hooks build takes `IRSYNC_TEST_PAIR_CHECK_SECS`
/// seconds instead, when that is set, so a test of a daemon that cannot be
/// found need not wait the real time out.
pub fn pair_check_limit() -> std::time::Duration {
    #[cfg(feature = "test-hooks")]
    if let Some(secs) = std::env::var("IRSYNC_TEST_PAIR_CHECK_SECS")
        .ok()
        .and_then(|s| s.parse().ok())
    {
        return std::time::Duration::from_secs(secs);
    }
    PAIR_CHECK
}

/// The wait between two tries of [`check_paired`] that found no daemon.
const PAIR_CHECK_RETRY: std::time::Duration = std::time::Duration::from_secs(1);

/// Partial files and sessions untouched for this long are collected: as
/// long as a daemon keeps them by default.
pub const CLIENT_GC_AGE: std::time::Duration =
    irsync_engine::config::settings::DORMANT_SESSION_TIMEOUT;
/// A partial record untouched this long makes the next run's GC walk due.
pub const CLIENT_GC_STALE: std::time::Duration = std::time::Duration::from_secs(3600);

/// What a sync is run on: the operands, read, and as typed (for messages).
#[derive(Debug, Clone)]
pub struct Operands {
    pub srcs: Vec<Location>,
    pub dest: Location,
    pub direction: Direction,
    pub typed_srcs: Vec<String>,
    pub typed_dest: String,
}

/// What all sessions of one invocation did together.
pub struct Totals {
    pub outcome: Outcome,
    pub sessions: usize,
    /// Sessions that ended in an error (their sources did not sync).
    pub failed: usize,
}

/// Runs a sync: one session per source, each reconnecting and resuming as
/// needed. A source that fails is reported through `say` (a line for the
/// user, above a live progress block) and the rest go on.
pub async fn sync(
    operands: &Operands,
    opts: &SyncOptions,
    bus: &EventBus,
    say: &(dyn Fn(&str) + Sync),
) -> anyhow::Result<Totals> {
    let Operands {
        srcs,
        dest,
        direction,
        typed_srcs,
        typed_dest,
    } = operands;
    let direction = *direction;
    let remote = match direction {
        Direction::ClientSends => dest,
        Direction::DaemonSends => &srcs[0],
    };
    let Location::Remote { host, .. } = remote else {
        bail!("internal: no remote location");
    };
    // The operand as typed, for the no-access hint.
    let remote_text: String = match direction {
        Direction::ClientSends => typed_dest.clone(),
        Direction::DaemonSends => typed_srcs[0].clone(),
    };

    let conn = connect(host, opts, say).await?;
    // This machine's sockets were just bound: what did its kernel grant them?
    let probe = irsync_engine::net::udp_buffers::probe();
    if let Some(probe) = probe {
        bus.emit(Event::SocketBuffers {
            server: false,
            probe,
        });
    }
    let filters = match FilterSet::from_rules(&conn.opts.filters).context("reading filter rules") {
        Ok(f) => Arc::new(f),
        Err(e) => {
            conn.endpoint.close().await;
            return Err(e);
        }
    };

    // One session per source; several sources only when pushing.
    let pairs: Vec<(&Location, &Location)> = srcs.iter().map(|s| (s, dest)).collect();
    let mut total = Outcome::default();
    let (mut sessions, mut failed) = (0, 0);
    let of = pairs.len();
    for (index, (src, dst)) in pairs.into_iter().enumerate() {
        let operand_from = typed_srcs[index].clone();
        let operand_to = typed_dest.clone();
        bus.emit(Event::SessionStart {
            index,
            of,
            from: operand_from.clone(),
            to: operand_to.clone(),
        });
        // Until this source is done: its own peak and drops.
        let _udp = probe.and_then(|probe| {
            let bus = bus.clone();
            let emit = move |used| {
                bus.emit(Event::UdpBuffers {
                    party: Party::Local,
                    used,
                })
            };
            UdpWatch::start(conn.endpoint.bound_sockets(), probe, Some(Box::new(emit)))
        });
        let (local, remote) = match direction {
            Direction::ClientSends => (src, dst),
            Direction::DaemonSends => (dst, src),
        };
        let (
            Location::Local {
                path,
                contents_only: local_co,
            },
            Location::Remote {
                path: rpath,
                contents_only: remote_co,
                ..
            },
        ) = (local, remote)
        else {
            bail!("internal: unexpected location kinds");
        };
        // The local path as this system means it, kept for every open
        // that follows (on Unix the path as typed); messages name it as
        // typed, and whether it names an entry or only its contents (`.`)
        // is read from it as typed.
        let typed = path;
        let path = &irsync_engine::platform::local_path(path);
        let (root, name) = resolve_roots(direction, typed, path, *local_co, rpath, *remote_co);
        // The name the paths are shown under, unless a single file is
        // copied (see `Shown`).
        let shown_as = match direction {
            Direction::ClientSends => name.clone(),
            Direction::DaemonSends if !*remote_co => {
                remote_name(rpath).map(<[u8]>::to_vec).unwrap_or_default()
            }
            Direction::DaemonSends => Vec::new(),
        };
        let dir_plan = Plan {
            root,
            local_contents_only: *local_co,
            // The receiver-side options are filled in from `opts` by the session.
            hello: SyncHello::new(
                direction,
                SyncRequest {
                    path: rpath.clone(),
                    name,
                    contents_only: *remote_co,
                    ..SyncRequest::default()
                },
            ),
            single: None,
        };
        let several = of > 1;
        let ropts = ReconnectOpts {
            source_index: index,
            ..conn.reconnect_opts()
        };
        sessions += 1;
        let started = Instant::now();
        let result = {
            let res = async {
                let plan = match direction {
                    Direction::ClientSends => {
                        push_plan(dir_plan.clone(), path, *local_co, several)?
                    }
                    // With a trailing slash the remote path must be a directory.
                    Direction::DaemonSends if !*remote_co => {
                        let (endpoint, target) = (&conn.endpoint, conn.target.clone());
                        let timeout = conn.opts.idle_timeout;
                        let kind = probe_path(
                            endpoint,
                            target,
                            rpath,
                            &remote_text,
                            ropts.clone(),
                            timeout,
                        )
                        .await?;
                        pull_plan(dir_plan.clone(), kind, path, *local_co, rpath)?
                    }
                    Direction::DaemonSends => dir_plan.clone(),
                };
                // A single file goes by the source's name: this side's on a
                // push, the remote path's last one on a pull.
                let source_name = match direction {
                    Direction::ClientSends => plan.single.clone(),
                    Direction::DaemonSends => remote_name(rpath).map(<[u8]>::to_vec),
                };
                bus.emit(Event::Named(match (&plan.single, source_name) {
                    (Some(_), Some(name)) => Shown::File(name),
                    (Some(_), None) => Shown::AsTheyAre,
                    (None, _) if shown_as.is_empty() => Shown::AsTheyAre,
                    (None, _) => Shown::Under(shown_as.clone()),
                }));
                session(
                    &conn.endpoint,
                    conn.target.clone(),
                    &remote_text,
                    direction,
                    plan,
                    &filters,
                    &conn.opts,
                    ropts,
                    bus,
                )
                .await
            }
            .await;
            // A server that was never reached (a refusal is final).
            match res {
                Err(e) if e.downcast_ref::<NeverReached>().is_some() => Err(conn.never_reached(e)),
                res => res,
            }
        };
        let mut summary = SessionSummary {
            index,
            of,
            verb: match direction {
                Direction::ClientSends => "push",
                Direction::DaemonSends => "pull",
            },
            from: operand_from,
            to: operand_to,
            reconnects: 0,
            conn: None,
            key_exchange: None,
            usage: Usage::default(),
            files_transferred: 0,
            files_hashed: 0,
            bytes_sent: 0,
            bytes_received: 0,
            wire_sent: 0,
            wire_received: 0,
            failed: false,
        };
        let out = match result {
            Ok(out) => {
                summary.reconnects = out.reconnects;
                summary.conn = out.conn;
                summary.key_exchange = out.key_exchange.clone();
                summary.usage = out.usage.clone();
                summary.files_transferred = out.files_transferred;
                summary.files_hashed = out.files_hashed;
                summary.bytes_sent = out.bytes_sent;
                summary.bytes_received = out.bytes_received;
                summary.wire_sent = out.wire_sent;
                summary.wire_received = out.wire_received;
                bus.emit(Event::SessionEnd(Arc::new(summary)));
                out
            }
            Err(e) => {
                summary.usage.wall = started.elapsed();
                summary.failed = true;
                bus.emit(Event::SessionEnd(Arc::new(summary)));
                // Keep what earlier sources achieved; report this one and go on.
                // The error may carry the daemon's own words.
                let e = escape_text(&format!("{e:#}"));
                say(&format!("irsync: {}: {e}", typed.display()));
                failed += 1;
                continue;
            }
        };
        total.absorb(out);
    }
    conn.endpoint.close().await;
    Ok(Totals {
        outcome: total,
        sessions,
        failed,
    })
}

/// One source: open the local index, then run the session, reconnecting and
/// resuming as needed.
#[allow(clippy::too_many_arguments)]
async fn session(
    endpoint: &iroh::Endpoint,
    target: EndpointAddr,
    remote: &str,
    direction: Direction,
    plan: Plan,
    filters: &Arc<FilterSet>,
    opts: &SyncOptions,
    ropts: ReconnectOpts,
    bus: &EventBus,
) -> anyhow::Result<Outcome> {
    let Plan {
        root,
        local_contents_only,
        hello,
        single,
    } = plan;
    let single_opts;
    let opts = match single {
        Some(_) => {
            single_opts = opts.without_deletion();
            &single_opts
        }
        None => opts,
    };
    let dry_run = opts.dry_run;
    let state = client_state_dir(opts);
    let index = tokio::task::spawn_blocking({
        let root = root.clone();
        move || -> anyhow::Result<_> {
            // A dry run creates nothing (the receiver lists a missing root as empty).
            if direction == Direction::DaemonSends && !dry_run {
                irsync_engine::platform::native_path(&root)
                    .and_then(std::fs::create_dir_all)
                    .with_context(|| format!("creating {}", root.display()))?;
            }
            Ok(Index::open(&state, &root)
                .with_context(|| format!("opening index for {}", root.display()))?
                .into_handle())
        }
    })
    .await??;
    // A single file's root is a directory that holds other things: no
    // housekeeping there.
    if !dry_run && single.is_none() {
        // Housekeeping for this root, at most daily unless partial records
        // have gone stale (an hour untouched) since; never fatal.
        match irsync_engine::gc::gc_if_due(index.clone(), &root, CLIENT_GC_AGE, CLIENT_GC_STALE)
            .await
        {
            Ok(Some(r)) => tracing::debug!(
                parts_removed = r.parts_removed.len(),
                sessions_removed = r.sessions_removed,
                entries_removed = r.entries_removed,
                "gc finished"
            ),
            Ok(None) => tracing::debug!("gc not due"),
            Err(e) => tracing::debug!("gc failed: {e}"),
        }
    }
    let mut side = LocalSide::new(root, local_contents_only, index, filters.clone());
    if let Some(name) = single {
        side = side.with_single(name);
    }
    side.bus = bus.clone();
    #[cfg(feature = "test-hooks")]
    {
        side.hooks.no_change_checks = irsync_engine::session::no_change_checks_from_env();
    }
    let hello_for = |id: Option<[u8; 16]>| {
        let mut h = hello.clone();
        h.req.session_id = id.map(|i| i.to_vec()).unwrap_or_default();
        h
    };
    let target_id = target.id;
    // The path the current connection is on, so a change reads as one.
    let mut path = None;
    let on_state = move |s: ConnState| match s {
        ConnState::Connecting => {
            path = None;
            tracing::info!(target = %target_id, "connecting")
        }
        ConnState::Reconnecting { attempt } => {
            path = None;
            tracing::info!(attempt, "reconnecting")
        }
        ConnState::Direct | ConnState::Relay => {
            tracing::info!("{}", path_message(path.replace(s), s))
        }
    };
    run_with_reconnect(
        endpoint, target, remote, hello_for, side, opts, ropts, on_state,
    )
    .await
}

/// What to log when a connection's path becomes `now` (direct or relay),
/// after `before` (`None` on a new connection). The first path of a
/// connection is usually a relay, which only made first contact: under the
/// default `relay = "connect"` no data moves until a direct path follows,
/// so the words must not say the sync runs there (#742).
fn path_message(before: Option<ConnState>, now: ConnState) -> &'static str {
    match (before, now) {
        (Some(ConnState::Relay), ConnState::Direct) => "found a direct path",
        (Some(ConnState::Direct), ConnState::Relay) => "the path moved to a relay",
        (_, ConnState::Relay) => "reached the daemon through a relay",
        _ => "connected directly",
    }
}

/// The exports this client may reach on the server `operand` (`HOST:`)
/// names. `say` is as for [`sync`].
pub async fn list_exports(
    operand: &str,
    opts: &SyncOptions,
    say: &(dyn Fn(&str) + Sync),
) -> anyhow::Result<Vec<ExportEntry>> {
    let Location::Remote { host, .. } = Location::parse_listed(operand)? else {
        bail!("internal: a listing takes a remote operand");
    };
    let c = connect(&host, opts, say).await?;
    // Closed on every way out: an endpoint dropped open makes iroh log an
    // error line before irsync's own message (#256).
    let listed = list_exports_over(&c, operand).await;
    c.endpoint.close().await;
    listed
}

/// What a refused `irsync pair --code` says: the daemon tells no more.
pub const CODE_REFUSED: &str = "the server refused this invite code: it is wrong, used, \
     expired or cancelled; ask for a new one";

/// `irsync pair --code`: dials the daemon `code` names (only at the
/// addresses it carries, when it carries any) and pairs with its secret,
/// proposing `client_name` for this machine. What the daemon made of it.
pub async fn pair_with_code(
    code: &irsync_engine::invite_code::Code,
    client_name: &str,
    opts: &SyncOptions,
    say: &(dyn Fn(&str) + Sync),
) -> anyhow::Result<irsync_proto::v1::Paired> {
    let mut opts = opts.clone();
    if !code.addresses.is_empty() {
        opts.addresses = code
            .addresses
            .iter()
            .map(|a| a.parse())
            .collect::<Result<_, _>>()
            .map_err(|e| anyhow::anyhow!("an address in the invite code: {e}"))?;
    }
    let c = connect(&code.daemon.to_string(), &opts, say).await?;
    let hello = irsync_engine::session::hello(hello::Request::Pair(PairRequest {
        secret: code.secret.to_vec(),
        name: client_name.to_string(),
    }));
    let paired = async {
        let conn = dial(&c).await.map_err(|e| (e, false))?;
        let paired = irsync_engine::session::engine::pair(&conn, hello).await;
        // With no invite open, the daemon closes before it reads anything,
        // as it does for any key it does not know (code 1).
        let closed_unknown = matches!(
            conn.close_reason(),
            Some(iroh::endpoint::ConnectionError::ApplicationClosed(c)) if c.error_code == 1u32.into()
        );
        conn.close(0u32.into(), b"done");
        paired.map_err(|e| (e, closed_unknown))
    }
    .await;
    c.endpoint.close().await;
    paired.map_err(|(e, closed_unknown)| {
        let refused = closed_unknown
            || e.downcast_ref::<irsync_engine::session::engine::SessionRefused>()
                .is_some_and(|r| r.code == irsync_proto::v1::error::Code::Unauthorized);
        if refused {
            anyhow::anyhow!(CODE_REFUSED)
        } else {
            e
        }
    })
}

/// The last step of `irsync pair`: dials the saved server `host` as a sync
/// will (its lookups, or the addresses `opts` gives) and asks its daemon
/// for the exports this client may use, which also proves the grant works.
/// A daemon that cannot be found yet is tried again until `limit` has
/// passed; then the error carries [`NeverReached`]. So is one that drops
/// the connection before it answers, as a daemon does while a reload
/// replaces its endpoint (#1379). A daemon that answers and refuses fails
/// at once.
pub async fn check_paired(
    host: &str,
    opts: &SyncOptions,
    limit: std::time::Duration,
    say: &(dyn Fn(&str) + Sync),
) -> anyhow::Result<()> {
    let c = connect(host, opts, say).await?;
    let checked = check_over(&c, &format!("{host}:"), limit).await;
    c.endpoint.close().await;
    checked
}

async fn check_over(c: &Connected, remote: &str, limit: std::time::Duration) -> anyhow::Result<()> {
    let hello = irsync_engine::session::hello(hello::Request::ListExports(ListExports {}));
    let ask = |conn: iroh::endpoint::Connection| {
        let hello = hello.clone();
        async move { irsync_engine::session::engine::list_exports(&conn, hello).await }
    };
    let deadline = Instant::now() + limit;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        // One dial per try, bounded by what is left; the loop retries.
        let mut opts = c.reconnect_opts();
        opts.dial_retries = 0;
        opts.first_dial_timeout = Some(
            opts.first_dial_timeout
                .unwrap_or(left)
                .min(left)
                .max(PAIR_CHECK_RETRY),
        );
        match ask_with_retries(&c.endpoint, c.target.clone(), remote, opts, ask).await {
            Ok(_) => return Ok(()),
            Err(e) if no_answer_yet(&e) && Instant::now() + PAIR_CHECK_RETRY < deadline => {
                tracing::info!(error = %format!("{e:#}"), "pair check: no answer yet; retrying");
                tokio::time::sleep(PAIR_CHECK_RETRY).await;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Whether [`check_paired`] failed because the daemon was reached but the
/// connection was lost before its answer, each time until the limit. Not
/// a daemon that was never found, and not one that answered and refused.
pub fn lost_before_answer(e: &anyhow::Error) -> bool {
    no_answer_yet(e) && e.downcast_ref::<NeverReached>().is_none()
}

/// Whether a failed try of [`check_over`] says nothing about the grant:
/// the daemon was not found, or the connection was lost before its answer.
fn no_answer_yet(e: &anyhow::Error) -> bool {
    e.downcast_ref::<NeverReached>().is_some() || e.chain().any(|c| c.is::<TransportError>())
}

async fn list_exports_over(c: &Connected, operand: &str) -> anyhow::Result<Vec<ExportEntry>> {
    let hello = irsync_engine::session::hello(hello::Request::ListExports(ListExports {}));
    // Dialled and retried as a pull's probe is.
    let ask = |conn: iroh::endpoint::Connection| {
        let hello = hello.clone();
        async move { irsync_engine::session::engine::list_exports(&conn, hello).await }
    };
    let target = c.target.clone();
    match ask_with_retries(&c.endpoint, target, operand, c.reconnect_opts(), ask).await {
        Err(e) if e.downcast_ref::<NeverReached>().is_some() => Err(c.never_reached(e)),
        res => res,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pair check tries again after a lost connection or a daemon it
    /// did not find, and stops at the daemon's own answer.
    #[test]
    fn the_pair_check_retries_only_what_is_no_answer() {
        let lost = anyhow::Error::new(TransportError("opening control stream: closed".into()))
            .context("gave up after 1 attempt");
        assert!(no_answer_yet(&lost));
        assert!(lost_before_answer(&lost));
        let never = lost.context(NeverReached);
        assert!(no_answer_yet(&never));
        assert!(!lost_before_answer(&never));
        let refused = anyhow::anyhow!("the daemon rejected this client's key");
        assert!(!no_answer_yet(&refused));
        assert!(!lost_before_answer(&refused));
    }

    #[test]
    fn a_first_relay_path_does_not_claim_the_sync_runs_there() {
        let first = path_message(None, ConnState::Relay);
        assert_eq!(first, "reached the daemon through a relay");
        assert!(!first.contains("connected"), "{first}");
    }

    #[test]
    fn path_changes_read_as_changes() {
        use ConnState::{Direct, Relay};
        assert_eq!(path_message(None, Direct), "connected directly");
        assert_eq!(path_message(Some(Relay), Direct), "found a direct path");
        assert_eq!(
            path_message(Some(Direct), Relay),
            "the path moved to a relay"
        );
    }
}

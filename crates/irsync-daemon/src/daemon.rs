//! The long-running side: accepts connections, checks the peer's key before reading
//! anything, resolves and validates the requested export, then hands off to a session.

use std::collections::{BTreeMap, HashMap};
use std::io::{self, IsTerminal};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context, Result};
use iroh::endpoint::{Connection, Incoming, SendStream};
use iroh::{Endpoint, EndpointId, SecretKey};
use irsync_proto::chunk::CHUNK_PARAMS;
use irsync_proto::v1::{
    error::Code, export_entry, hello, hello_reply, Error, ExportEntry, ExportList, Hello,
    HelloReply, PathInfo, SyncRequest,
};
use irsync_proto::PROTOCOL_VERSION;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::authz::{Access, Authorizer, AuthzError, FileAuthorizer, Permissions, Snapshot};
use crate::autoexport::{auto_export_dir, check_root, recreate_root, AutoExportError};
use crate::resolve::{containing, resolve, resolve_path, ResolveError, Resolved};
use irsync_engine::config::exports::Export;
use irsync_engine::config::file::Config;
use irsync_engine::config::paths::Paths;
use irsync_engine::config::settings::{
    listen_sockets, DaemonSettings, PqKeyExchange, Relay, Settings, TelemetrySettings,
};
use irsync_engine::fs::paths::{escape_os_path, RelPath};
use irsync_engine::gc::{gc_if_due_skipping, nested_roots};
use irsync_engine::identity::PassphraseSource;
use irsync_engine::index::{Index, IndexHandle};
use irsync_engine::net::addr::HostPort;
use irsync_engine::net::frame::{read_msg_tapped, write_msg_tapped};
#[cfg(feature = "test-hooks")]
use irsync_engine::net::relay_guard::PublicRelays;
use irsync_engine::net::relay_guard::{guard_for, selected_classes, wait_allowed, RelayGuard};
use irsync_engine::net::tap::{ConnTap, StreamKind as TapStream, StreamTap};
use irsync_engine::net::{
    build_endpoint_on_own_thread, daemon_endpoint_opts, finish_answer, EndpointOpts,
};
use irsync_engine::options::Direction;
use irsync_engine::session::engine::{hello_timeout, serve_daemon, Place};
use irsync_engine::session::reconnect::close_on_public;
use irsync_engine::session::single::{is_one_component, place_single, probe_kind};
#[cfg(feature = "test-hooks")]
use irsync_engine::session::FaultInjector;
use irsync_engine::session::{DaemonSessions, SyncHello, HASH_WORKERS};

mod admin;
mod indexing;
mod inner;
mod pair;
pub use admin::{ADMIN_IDLE, ADMIN_MAX_CHANGES, ADMIN_MAX_PENDING, ADMIN_MAX_REQUEST};
use indexing::StartedBy;

/// How often each export is garbage-collected, and the delay before the first
/// run (so startup stays quick).
const GC_INTERVAL: Duration = Duration::from_secs(3600);
const GC_FIRST_RUN: Duration = Duration::from_secs(60);

struct Shared {
    /// Consulted afresh on every connection.
    authz: Arc<dyn Authorizer>,
    state_dir: PathBuf,
    /// The home directory relative paths resolve against; `None` = unknown.
    home: Option<PathBuf>,
    /// One open index per export path, opened on first use and kept (with
    /// its GC and index-at-start tasks) even if the export is later removed.
    indexes: Mutex<HashMap<PathBuf, IndexHandle>>,
    /// Cancels the per-index background tasks; cancelled when `run` ends.
    tasks: CancellationToken,
    /// The indexing runs since the daemon started, the latest per path.
    runs: indexing::Runs,
    /// The open invites, in the state directory (ADR-0059).
    invites: crate::invites::InviteBook,
    /// Failed pairs, by key and by address (see [`pair::Backoff`]).
    backoff: Mutex<pair::Backoff>,
    /// The sockets the endpoint is bound to, as the last connection saw
    /// them: an isolated daemon's invite codes carry them when
    /// `daemon.addr` names none.
    bound: Mutex<Vec<SocketAddr>>,
    /// Age (seconds) after which dormant sessions and abandoned partial
    /// files are collected; read at every collection, so a reload applies.
    dormant_secs: AtomicU64,
    /// Hosted sessions (one connection per session id) and test hooks;
    /// cloned into each connection, so a reload's `idle_timeout` applies to
    /// the connections accepted after it.
    hosting: Mutex<DaemonSessions>,
    /// `pq_key_exchange = "require"`; read at every connection, so a
    /// reload applies.
    require_pq: std::sync::atomic::AtomicBool,
    /// What holds syncs off n0's relays (`None`: syncs may use any relay);
    /// read at every sync, so a reload applies.
    relay_guard: Arc<Mutex<Option<RelayGuard>>>,
    /// Relays to take for n0's, in place of n0's own.
    #[cfg(feature = "test-hooks")]
    public_relays: Mutex<Option<PublicRelays>>,
    #[cfg(feature = "test-hooks")]
    hellos: Arc<std::sync::atomic::AtomicU64>,
    /// Finished sessions, and files their hashers read.
    #[cfg(feature = "test-hooks")]
    sessions: Arc<std::sync::atomic::AtomicU64>,
    #[cfg(feature = "test-hooks")]
    hashed: Arc<std::sync::atomic::AtomicU64>,
}

impl Shared {
    /// Where an isolated daemon can be dialled: its direct addresses from
    /// `daemon.addr`, else the sockets it is bound to that name an
    /// address, as `HOST:PORT`.
    fn direct_addrs(&self) -> Vec<String> {
        let from_file = crate::daemon_addr::read(&self.state_dir)
            .map(|i| i.addrs)
            .unwrap_or_default();
        let addrs = if from_file.is_empty() {
            self.bound
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        } else {
            from_file
        };
        addrs
            .into_iter()
            .filter(|a| !a.ip().is_unspecified())
            .map(|a| a.to_string())
            .collect()
    }

    fn hosting(&self) -> DaemonSessions {
        self.hosting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn dormant(&self) -> Duration {
        Duration::from_secs(self.dormant_secs.load(Ordering::Relaxed))
    }

    fn relay_guard(&self) -> Option<RelayGuard> {
        self.relay_guard
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Sets the guard for `d`'s `relay` and `direct_timeout`.
    fn set_relay_guard(&self, d: &DaemonSettings) {
        let guard = guard_for(&d.relay, d.direct_timeout);
        #[cfg(feature = "test-hooks")]
        let guard = guard.map(|mut g| {
            let public = self.public_relays.lock();
            if let Some(p) = &*public.unwrap_or_else(PoisonError::into_inner) {
                g.public = p.clone();
            }
            g
        });
        *self
            .relay_guard
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = guard;
    }

    /// The `[daemon]` settings that apply without a new endpoint.
    fn apply(&self, d: &DaemonSettings) {
        self.hosting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .idle_timeout = Some(d.idle_timeout);
        self.hosting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .max_dormant_sessions
            .store(d.max_dormant_sessions_per_key, Ordering::Relaxed);
        self.dormant_secs
            .store(d.dormant_session_timeout.as_secs(), Ordering::Relaxed);
        self.require_pq.store(
            d.pq_key_exchange == PqKeyExchange::Require,
            Ordering::Relaxed,
        );
        self.set_relay_guard(d);
    }
}

/// How a running daemon re-reads its settings (`SIGHUP`): where the config
/// is, how to unlock the identity, what the command line fixed, and whom to
/// tell about the endpoint after every bind.
pub struct Reloader {
    pub paths: Paths,
    pub pass: PassphraseSource,
    /// `--listen` from the command line: kept over whatever the file says.
    pub listen: Vec<HostPort>,
    /// Signalled to reload.
    pub notify: Arc<Notify>,
    /// Called with every endpoint the daemon starts accepting on.
    pub announce: Arc<dyn Fn(&Endpoint) + Send + Sync>,
}

pub struct Daemon {
    /// `None` only while a reload binds its port anew, or after that failed.
    endpoint: Option<Endpoint>,
    shared: Arc<Shared>,
    /// Indexes opened by `new` whose background tasks `run` starts.
    startup: Vec<(String, Export, IndexHandle)>,
    reload: Option<Reloader>,
    /// The settings read once at start, which a reload cannot change.
    started: StartOnly,
    /// What `endpoint` was built from, when known (see [`Daemon::bound_with`]).
    bound: Option<EndpointOpts>,
    /// Endpoints that reloads replaced and that may still be open.
    retired: Vec<Retired>,
}

/// An endpoint in retirement. It holds no copy of the endpoint: a port is
/// free only once every copy is gone.
struct Retired {
    sockets: Vec<SocketAddr>,
    /// Ends the retirement early.
    stop: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

/// The settings a daemon reads once, at start: a reload that finds them
/// changed says that they take effect at the next start.
#[derive(Debug, Clone, PartialEq)]
struct StartOnly {
    state_dir: PathBuf,
    debug_addr: Option<SocketAddr>,
    log_size: u64,
    telemetry: TelemetrySettings,
}

impl StartOnly {
    fn of(settings: &Settings) -> StartOnly {
        StartOnly {
            state_dir: settings.state_dir.clone(),
            debug_addr: settings.daemon.debug_addr,
            log_size: settings.daemon.log_size,
            telemetry: settings.telemetry.clone(),
        }
    }

    /// A warning for each setting `now` changes from these.
    fn changed_in(&self, now: &Settings) -> Vec<String> {
        let now = StartOnly::of(now);
        let mut changed = Vec::new();
        if now.state_dir != self.state_dir {
            changed.push(format!("state_dir changed to {}", now.state_dir.display()));
        }
        if now.debug_addr != self.debug_addr {
            changed.push(match now.debug_addr {
                Some(a) => format!("debug_addr changed to {a}"),
                None => "debug_addr was removed".to_string(),
            });
        }
        if now.log_size != self.log_size {
            changed.push(format!(
                "log_size changed to {}",
                irsync_engine::config::settings::format_log_size(now.log_size)
            ));
        }
        if now.telemetry != self.telemetry {
            changed.push("[telemetry] changed".to_string());
        }
        changed
            .into_iter()
            .map(|c| format!("{c}; it takes effect at the next start"))
            .collect()
    }
}

/// Counts the connection handlers an endpoint has running.
struct Live(Arc<AtomicUsize>);

impl Live {
    fn enter(count: &Arc<AtomicUsize>) -> Live {
        count.fetch_add(1, Ordering::SeqCst);
        Live(count.clone())
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Daemon {
    /// Wraps `endpoint` and opens the index (under `settings.state_dir`) of
    /// every export `authz` lists now; exports added later are opened by
    /// their first connection.
    pub fn new(
        settings: &Settings,
        authz: Arc<dyn Authorizer>,
        endpoint: Endpoint,
    ) -> Result<Daemon> {
        Self::with_home(
            settings,
            authz,
            endpoint,
            irsync_engine::config::paths::home_dir(),
        )
    }

    /// As [`Daemon::new`], with `home` as the directory relative remote
    /// paths resolve against (`None`: such paths are unresolvable).
    pub fn with_home(
        settings: &Settings,
        authz: Arc<dyn Authorizer>,
        endpoint: Endpoint,
        home: Option<PathBuf>,
    ) -> Result<Daemon> {
        let snap = authz.snapshot()?;
        let shared = Arc::new(Shared {
            authz,
            state_dir: settings.state_dir.clone(),
            home,
            indexes: Mutex::new(HashMap::new()),
            tasks: CancellationToken::new(),
            runs: indexing::Runs::default(),
            invites: crate::invites::InviteBook::new(&settings.state_dir),
            backoff: Mutex::new(pair::Backoff::default()),
            bound: Mutex::new(Vec::new()),
            dormant_secs: AtomicU64::new(settings.daemon.dormant_session_timeout.as_secs()),
            hosting: Mutex::new(DaemonSessions {
                idle_timeout: Some(settings.daemon.idle_timeout),
                max_dormant_sessions: Arc::new(settings.daemon.max_dormant_sessions_per_key.into()),
                socket_buffers: probe_socket_buffers(),
                #[cfg(feature = "test-hooks")]
                fault: Some(Arc::default()),
                ..DaemonSessions::default()
            }),
            require_pq: (settings.daemon.pq_key_exchange == PqKeyExchange::Require).into(),
            relay_guard: Arc::new(Mutex::new(guard_for(
                &settings.daemon.relay,
                settings.daemon.direct_timeout,
            ))),
            #[cfg(feature = "test-hooks")]
            public_relays: Mutex::new(None),
            #[cfg(feature = "test-hooks")]
            hellos: Default::default(),
            #[cfg(feature = "test-hooks")]
            sessions: Default::default(),
            #[cfg(feature = "test-hooks")]
            hashed: Default::default(),
        });
        // Opened here, before anyone else can open the same files, and
        // fatally: a daemon that cannot index its exports does not start.
        let mut startup = Vec::new();
        for (name, export) in snap.exports {
            let (index, fresh) = open_index(&shared, &name, &export)?;
            if fresh {
                startup.push((name, export, index));
            }
        }
        Ok(Daemon {
            endpoint: Some(endpoint),
            shared,
            startup,
            reload: None,
            started: StartOnly::of(settings),
            bound: None,
            retired: Vec::new(),
        })
    }

    /// Tells the daemon what its endpoint was built from, so a reload on the
    /// same port can keep the endpoint, or go back to it.
    pub fn bound_with(mut self, opts: EndpointOpts) -> Daemon {
        self.bound = Some(opts);
        self
    }

    /// Makes the daemon re-read its settings when `reload.notify` is signalled.
    pub fn with_reload(mut self, reload: Reloader) -> Daemon {
        self.reload = Some(reload);
        self
    }

    pub fn endpoint(&self) -> &Endpoint {
        self.endpoint
            .as_ref()
            .expect("only a running reload takes the endpoint")
    }

    /// Counter of successfully decoded Hello messages.
    #[cfg(feature = "test-hooks")]
    pub fn hello_counter(&self) -> Arc<std::sync::atomic::AtomicU64> {
        self.shared.hellos.clone()
    }

    /// Makes the daemon take `public` for n0's relays: a test's own relay
    /// then counts as n0's.
    #[cfg(feature = "test-hooks")]
    pub fn set_public_relays(&self, public: PublicRelays) {
        *self
            .shared
            .public_relays
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(public.clone());
        if let Some(g) = self
            .shared
            .relay_guard
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
        {
            g.public = public;
        }
    }

    /// The guard that holds syncs off n0's relays, as a reload leaves it.
    #[cfg(feature = "test-hooks")]
    pub fn relay_guard(&self) -> Arc<Mutex<Option<RelayGuard>>> {
        self.shared.relay_guard.clone()
    }

    /// Counters of finished sessions and of files their hashers read. The
    /// session counter moves after the hash counter is updated.
    #[cfg(feature = "test-hooks")]
    pub fn session_counters(
        &self,
    ) -> (
        Arc<std::sync::atomic::AtomicU64>,
        Arc<std::sync::atomic::AtomicU64>,
    ) {
        (self.shared.sessions.clone(), self.shared.hashed.clone())
    }

    /// The fault injector every session of this daemon consults.
    #[cfg(feature = "test-hooks")]
    pub fn fault_injector(&self) -> Arc<FaultInjector> {
        self.shared.hosting().fault.unwrap_or_default()
    }

    /// `NeedChunks` re-requests sent by this daemon's receivers.
    #[cfg(feature = "test-hooks")]
    pub fn rerequest_counter(&self) -> Arc<std::sync::atomic::AtomicU64> {
        self.shared.hosting().rerequests
    }

    /// The event log every daemon receiver writes to.
    #[cfg(feature = "test-hooks")]
    pub fn receiver_events(&self) -> irsync_engine::session::EventLog {
        self.shared.hosting().events
    }

    /// Ids of every session hosted so far (fresh or resumed), in order.
    #[cfg(feature = "test-hooks")]
    pub fn hosted_sessions(&self) -> Arc<std::sync::Mutex<Vec<[u8; 16]>>> {
        self.shared.hosting().registry.hosted.clone()
    }

    /// The limit on one key's dormant sessions per export; zero is none.
    #[cfg(feature = "test-hooks")]
    pub fn max_dormant_sessions(&self) -> Arc<std::sync::atomic::AtomicU32> {
        self.shared.hosting().max_dormant_sessions
    }

    /// Set to make every daemon receiver's finalize take that much longer.
    #[cfg(feature = "test-hooks")]
    pub fn slow_finalize(&self) -> Arc<std::sync::Mutex<Option<Duration>>> {
        self.shared.hosting().slow_finalize
    }

    /// Hooks for the daemon's side of every session.
    #[cfg(feature = "test-hooks")]
    pub fn daemon_hooks(&self) -> Arc<std::sync::Mutex<irsync_engine::session::SideHooks>> {
        self.shared.hosting().daemon_hooks
    }

    /// The streams a daemon sender runs at once; zero keeps the default.
    #[cfg(feature = "test-hooks")]
    pub fn sender_parallel(&self) -> Arc<std::sync::atomic::AtomicUsize> {
        self.shared.hosting().sender_parallel
    }

    pub async fn run(mut self, shutdown: CancellationToken) -> Result<()> {
        let _tasks = self.shared.tasks.clone().drop_guard();
        for (name, export, index) in &self.startup {
            start_tasks(&self.shared, name, export, index.clone());
        }
        let mut live = Arc::new(AtomicUsize::new(0));
        // Each session's span carries it; a reload may change it.
        let mut local_id: Arc<str> = self.endpoint().id().to_string().into();
        loop {
            let Some(endpoint) = &self.endpoint else {
                anyhow::bail!("no endpoint to accept on");
            };
            let local = endpoint.id();
            let reload = async {
                match &self.reload {
                    Some(r) => r.notify.notified().await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                _ = shutdown.cancelled() => break,
                inc = endpoint.accept() => {
                    let Some(inc) = inc else { break };
                    let shared = self.shared.clone();
                    let local_id = local_id.clone();
                    // This endpoint's, which a reload may replace before the
                    // session starts.
                    let bound = endpoint.bound_sockets();
                    let live = Live::enter(&live);
                    tokio::spawn(async move {
                        let _live = live;
                        if let Err(e) = handle(shared, inc, local, local_id, bound).await {
                            tracing::warn!("connection failed: {e:#}");
                        }
                    });
                }
                _ = reload => match self.rebind().await {
                    Ok(Some(new)) => {
                        local_id = new.id().to_string().into();
                        let old_live = std::mem::replace(&mut live, Arc::new(AtomicUsize::new(0)));
                        if let Some(old) = self.endpoint.replace(new) {
                            let stop = self.shared.tasks.child_token();
                            self.retired.push(Retired {
                                sockets: old.bound_sockets(),
                                stop: stop.clone(),
                                task: tokio::spawn(retire(old, old_live, stop)),
                            });
                        }
                    }
                    Ok(None) => {}
                    // Nothing left to accept on: better gone, so that a
                    // service manager starts it again.
                    Err(e) if self.endpoint.is_none() => {
                        return Err(e.context("a reload left the daemon without an endpoint"));
                    }
                    Err(e) => tracing::warn!("reload failed, keeping the current settings: {e:#}"),
                },
            }
        }
        if let Some(endpoint) = self.endpoint.take() {
            endpoint.close().await;
        }
        Ok(())
    }

    /// Re-reads the config and binds a new endpoint from its `[daemon]`
    /// table, applying the settings that need no endpoint on the way.
    /// `None`: the endpoint stays. It does when the config keeps it on a
    /// fixed port it holds and nothing else about it changed. When something
    /// else did, the old endpoint is closed first, since two cannot
    /// share a port; its syncs reconnect and resume.
    async fn rebind(&mut self) -> Result<Option<Endpoint>> {
        let r = self.reload.as_ref().context("no reload source")?;
        tracing::info!(config = %r.paths.config.display(), "reloading settings");
        let mut settings = Config::load(&r.paths)?.settings;
        irsync_engine::fs::opens::set_concurrent_opens(settings.concurrent_opens);
        if !r.listen.is_empty() {
            settings.daemon.listen = r.listen.clone();
        }
        let pass = PassphraseSource {
            allow_open: settings.unsafe_config_allowed,
            ..r.pass.clone()
        };
        let opts = opts_from_settings(&settings, &pass).await?;
        let announce = r.announce.clone();
        let old_id = self.endpoint().id();
        let held = self.endpoint().bound_sockets();
        let current = holds_any(&held, &opts.bind_addrs);
        // Sockets take their size from the kernel's limits when they are made:
        // a changed limit needs new ones.
        let buffers = irsync_engine::net::udp_buffers::probe();
        let keep = current
            && self.shared.hosting().socket_buffers == buffers
            && self.bound.as_ref().is_some_and(|b| b.same_endpoint(&opts));
        let new = if keep {
            None
        } else {
            Some(self.take_over(&opts, current).await?)
        };
        self.bound = Some(opts);
        if let Some(new) = &new {
            // Its sockets took their size now, from today's limits.
            self.shared
                .hosting
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .socket_buffers = probe_socket_buffers();
            if new.id() != old_id {
                tracing::warn!(
                    old = %old_id,
                    new = %new.id(),
                    "the daemon identity changed: clients must use the new id"
                );
            }
        }
        for warning in self.started.changed_in(&settings) {
            tracing::warn!("{warning}");
        }
        self.shared.apply(&settings.daemon);
        // Log first, announce last: the `listening on:` line tells a watcher
        // the reload is done, so everything the reload logs must precede it.
        tracing::info!("settings reloaded");
        announce(new.as_ref().unwrap_or_else(|| self.endpoint()));
        Ok(new)
    }

    /// Binds an endpoint from `opts`, first closing whichever of the
    /// daemon's own endpoints holds a port it needs; `current` says whether
    /// the one it accepts on does. When the bind fails then, that one is
    /// bound again as it was.
    async fn take_over(&mut self, opts: &EndpointOpts, current: bool) -> Result<Endpoint> {
        self.retired.retain(|r| !r.task.is_finished());
        let mut ours = self.endpoint().bound_sockets();
        ours.extend(self.retired.iter().flat_map(|r| &r.sockets));
        // A mistake in `listen` must not cost the running syncs: try the
        // addresses that are not ours before anything is closed.
        for addr in &opts.bind_addrs {
            // A plain socket on every IPv6 address covers IPv4 too, so it would
            // run into our own IPv4 socket on that port.
            let clashes = addr.is_ipv6()
                && addr.ip().is_unspecified()
                && ours.iter().any(|o| o.port() == addr.port());
            if !clashes && !holds_any(&ours, &[*addr]) {
                std::net::UdpSocket::bind(addr).with_context(|| format!("listen on {addr}"))?;
            }
        }
        let mut wait = Duration::ZERO;
        for old in &mut self.retired {
            if holds_any(&old.sockets, &opts.bind_addrs) {
                tracing::info!("closing a retired endpoint: its port is needed again");
                old.stop.cancel();
                let _ = (&mut old.task).await;
                wait = FREED_PORT_WAIT;
            }
        }
        self.retired.retain(|r| !r.task.is_finished());
        if !current {
            return bind_freed(opts, wait).await;
        }
        tracing::info!("closing the endpoint to bind its port anew; running syncs reconnect");
        if let Some(old) = self.endpoint.take() {
            old.close().await;
        }
        let e = match bind_freed(opts, FREED_PORT_WAIT).await {
            Ok(endpoint) => return Ok(endpoint),
            Err(e) => e,
        };
        if let Some(before) = &self.bound {
            match bind_freed(before, 4 * FREED_PORT_WAIT).await {
                Ok(endpoint) => {
                    if let Some(r) = &self.reload {
                        (r.announce)(&endpoint);
                    }
                    self.endpoint = Some(endpoint);
                }
                Err(again) => tracing::error!("binding the old endpoint again: {again:#}"),
            }
        }
        Err(e)
    }
}

/// How long a reload waits for the port of an endpoint it closed: the
/// connection handlers may hold the socket a moment longer.
const FREED_PORT_WAIT: Duration = Duration::from_secs(5);

/// Whether one of the sockets `bound` stands in the way of binding `wanted`:
/// the same fixed port of the same family, on the same address or with
/// either side on every address.
fn holds_any(bound: &[SocketAddr], wanted: &[SocketAddr]) -> bool {
    wanted.iter().any(|w| {
        bound.iter().any(|b| {
            w.port() != 0
                && w.port() == b.port()
                && w.is_ipv4() == b.is_ipv4()
                && (w.ip() == b.ip() || w.ip().is_unspecified() || b.ip().is_unspecified())
        })
    })
}

/// Binds an endpoint, trying again for up to `wait` while an address is in use.
async fn bind_freed(opts: &EndpointOpts, wait: Duration) -> Result<Endpoint> {
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        let e = match build_endpoint_on_own_thread(opts.clone()).await {
            Ok(endpoint) => return Ok(endpoint),
            Err(e) => anyhow::Error::from(e),
        };
        let in_use = e.chain().any(|c| {
            c.downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::AddrInUse)
        });
        if !in_use || tokio::time::Instant::now() >= deadline {
            return Err(e);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// An endpoint a reload replaced: refuses what still arrives on it and
/// closes once the connections it accepted have ended, or at shutdown.
async fn retire(endpoint: Endpoint, live: Arc<AtomicUsize>, stop: CancellationToken) {
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    loop {
        tokio::select! {
            _ = stop.cancelled() => break,
            inc = endpoint.accept() => match inc {
                Some(inc) => {
                    tracing::info!("refusing a connection to a retired endpoint");
                    inc.refuse();
                }
                None => break,
            },
            _ = tick.tick() => {
                if live.load(Ordering::SeqCst) == 0 {
                    break;
                }
            }
        }
    }
    tracing::info!("closing the retired endpoint");
    endpoint.close().await;
}

/// The index for `export`, opened on first use, which also starts its
/// background tasks.
fn index_for(shared: &Arc<Shared>, name: &str, export: &Export) -> Result<IndexHandle> {
    let (index, fresh) = open_index(shared, name, export)?;
    if fresh {
        start_tasks(shared, name, export, index.clone());
    }
    Ok(index)
}

/// An index for `root` in a new temporary folder, which the folder's
/// guard removes: for a session whose export is held for it alone.
fn scratch_index(root: &Path) -> Result<(IndexHandle, tempfile::TempDir)> {
    let dir = tempfile::Builder::new()
        .prefix("irsync-dry-run-")
        .tempdir()
        .context("make a folder for a dry run's index")?;
    let index = Index::open(dir.path(), root)
        .context("open a dry run's index")?
        .into_handle();
    Ok((index, dir))
}

/// The cached index for `export.path`, or a newly opened one (`true`).
fn open_index(shared: &Shared, name: &str, export: &Export) -> Result<(IndexHandle, bool)> {
    let mut indexes = shared
        .indexes
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(ix) = indexes.get(&export.path) {
        return Ok((ix.clone(), false));
    }
    let index = Index::open(&shared.state_dir, &export.path)
        .with_context(|| format!("open index for export {name}"))?
        .into_handle();
    indexes.insert(export.path.clone(), index.clone());
    Ok((index, true))
}

/// Starts hashing `export`'s folder into `index` in the background, as
/// `by` asked, stopped by `shared.tasks`, and records the run in
/// `shared.runs`; its status. `Err` with the run in progress when the
/// folder is being indexed already: no second run is started. The run's
/// end is logged with its counts, and each file it could not read with
/// its path.
fn spawn_run(
    shared: &Arc<Shared>,
    name: &str,
    export: &Export,
    index: IndexHandle,
    by: StartedBy,
) -> Result<irsync_proto::v1::IndexRun, Box<irsync_proto::v1::IndexRun>> {
    let root = export.path.clone();
    let key = indexing::run_key(&root);
    let (progress, status) = shared.runs.claim(&key, &root, name, by)?;
    let (shared, name, stop) = (shared.clone(), name.to_string(), shared.tasks.clone());
    tokio::spawn(async move {
        // Ends the run however this task ends, a panic included.
        let end = indexing::Finish::new(&shared.runs, &key);
        let indexing =
            irsync_engine::warm::index_root_tracked(index, &root, HASH_WORKERS, false, &progress);
        let result = tokio::select! {
            _ = stop.cancelled() => return,
            r = indexing => r,
        };
        match &result {
            Ok(r) => {
                for (p, msg) in &r.errors {
                    let file = root.join(p.to_os()).display().to_string();
                    tracing::warn!(export = %name, "{}", indexing::failed_line(&file, msg));
                }
                tracing::info!(
                    export = %name,
                    examined = r.examined,
                    hashed = r.hashed,
                    bytes = r.bytes,
                    errors = r.errors.len(),
                    "export indexed"
                );
            }
            Err(e) => {
                tracing::warn!(export = %name, "{}", indexing::run_failed_line(&e.to_string()))
            }
        }
        end.finish(&result);
    });
    Ok(status)
}

/// Starts the GC loop of `index` and, with `index_at_start`, the hashing of
/// the export's files into it, both stopped by `shared.tasks`.
fn start_tasks(shared: &Arc<Shared>, name: &str, export: &Export, index: IndexHandle) {
    let (name, root) = (name.to_string(), export.path.clone());
    if export.index_at_start {
        // A run already going (asked for by a client) is the one that counts.
        let _ = spawn_run(shared, &name, export, index.clone(), StartedBy::AtStart);
    }
    let (shared, stop, gc_index) = (shared.clone(), shared.tasks.clone(), index);
    tokio::spawn(async move {
        let first = tokio::time::Instant::now() + GC_FIRST_RUN;
        let mut tick = tokio::time::interval_at(first, GC_INTERVAL);
        loop {
            tokio::select! {
                _ = stop.cancelled() => break,
                _ = tick.tick() => {}
            }
            // Walks the export only when a day has passed or
            // partial records have become collectable (dormant) since.
            let dormant = shared.dormant();
            // Other exports inside this one collect their own state. An
            // unreadable config skips this round: it may hide one.
            let skip = match shared.authz.snapshot() {
                Ok(snap) => nested_roots(&root, snap.exports.values().map(|e| e.path.as_path())),
                Err(e) => {
                    tracing::warn!(export = %name, "gc skipped: {e:#}");
                    continue;
                }
            };
            match gc_if_due_skipping(gc_index.clone(), &root, dormant, dormant, &skip).await {
                Ok(Some(r)) => tracing::info!(
                    export = %name,
                    parts_removed = r.parts_removed.len(),
                    parts_kept = r.parts_kept,
                    sessions_removed = r.sessions_removed,
                    entries_removed = r.entries_removed,
                    "gc finished"
                ),
                Ok(None) => tracing::debug!(export = %name, "gc not due"),
                Err(e) => tracing::warn!(export = %name, "gc failed: {e}"),
            }
        }
    });
}

async fn handle(
    shared: Arc<Shared>,
    incoming: Incoming,
    local: EndpointId,
    local_id: Arc<str>,
    bound: Vec<SocketAddr>,
) -> Result<()> {
    let remote = incoming.remote_addr();
    let remote_ip = match &remote {
        iroh::endpoint::IncomingAddr::Ip(a) => Some(a.ip()),
        _ => None,
    };
    // Read before the handshake, which consumes `incoming`: a failed one
    // is logged with what the peer asked for, to tell who makes them (#407).
    let offered = offered_alpns(&incoming);
    let conn = match incoming.await {
        Ok(conn) => conn,
        Err(e) => {
            // No key is proved yet, so this is anyone who can reach the
            // port: scanners, or a client that gave up. A daemon open to
            // the internet sees these all day, and at WARN they would bury
            // the warnings that matter (#386).
            tracing::debug!(
                from = %RemoteAddr(&remote),
                path = %path_kind(&remote),
                alpn = %offered,
                "handshake failed: {e}"
            );
            return Ok(());
        }
    };
    let conn_tap = ConnTap::of(&conn);
    conn_tap.set_local_id(local);
    // Authorise on the verified key, against a fresh read of the grants,
    // before touching any stream. An unreadable config fails closed.
    let id = conn.remote_id();
    let snap = match shared.authz.snapshot() {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!(peer = %id.fmt_short(), "{e:#}");
            conn.close(1u32.into(), b"unauthorized");
            return Ok(());
        }
    };
    let grants = snap.permissions(&id);
    // A key with no grant and no right may only pair, and only while an
    // invite is open (ADR-0059); else it is refused before anything is read.
    let stranger = grants.is_empty();
    if stranger && !shared.invites.any_open(admin::unix_now()) {
        tracing::info!(peer = %id.fmt_short(), "rejecting unauthorized key");
        conn.close(1u32.into(), b"unauthorized");
        return Ok(());
    }
    shared
        .bound
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone_from(&bound);
    let key_exchange = irsync_engine::net::key_exchange(&conn);
    let key_exchange = key_exchange.as_deref().unwrap_or("unknown");
    // After the grant check, so a stranger learns nothing about the setting.
    if shared.require_pq.load(Ordering::Relaxed) && !irsync_engine::net::has_pq_key_exchange(&conn)
    {
        tracing::warn!(
            peer = %id.fmt_short(),
            key_exchange,
            "rejecting a connection without post-quantum key exchange (pq_key_exchange = \"require\")"
        );
        let (code, reason) = irsync_engine::net::PQ_REQUIRED_CLOSE;
        conn.close(code.into(), reason);
        return Ok(());
    }
    tracing::info!(peer = %id.fmt_short(), key_exchange, "connection accepted");
    let wait = hello_timeout(shared.relay_guard().map(|g| g.direct_timeout));
    let first = tokio::time::timeout(wait, async {
        let (send, mut recv) = conn.accept_bi().await.context("accept control stream")?;
        let tap = conn_tap.stream(TapStream::Control, u64::from(recv.id()));
        let hello: Hello = read_msg_tapped(&mut recv, &tap)
            .await
            .context("read Hello")?
            .context("peer closed before Hello")?;
        anyhow::Ok((send, recv, tap, hello))
    })
    .await;
    let Ok(first) = first else {
        conn.close(2u32.into(), b"hello timeout");
        anyhow::bail!("timed out waiting for Hello");
    };
    let (mut send, recv, tap, hello) = first?;
    if let Err((code, message)) = protocol_check(&hello).and_then(|()| platform_check(&hello)) {
        tracing::info!(peer = %id.fmt_short(), ?code, %message, "rejecting connection");
        return reject(&conn, &mut send, &tap, code, message).await;
    }
    let pairing = matches!(hello.request, Some(hello::Request::Pair(_)));
    if stranger && !pairing {
        tracing::info!(peer = %id.fmt_short(), "rejecting unauthorized key");
        conn.close(1u32.into(), b"unauthorized");
        return Ok(());
    }
    match &hello.request {
        Some(hello::Request::Pair(p)) => {
            tracing::info!(peer = %id.fmt_short(), "pairing");
            return pair::serve_pair(shared, conn, id, remote_ip, send, tap, p.clone()).await;
        }
        None => {
            let message = "a Hello must hold a request".to_string();
            tracing::info!(peer = %id.fmt_short(), %message, "rejecting connection");
            return reject(&conn, &mut send, &tap, Code::BadRequest, message).await;
        }
        Some(hello::Request::Admin(_)) => {
            return admin::serve_admin(shared, &snap, conn, local, id, send, recv, tap).await;
        }
        Some(hello::Request::ListExports(_)) => {
            tracing::info!(peer = %id.fmt_short(), "listing exports");
            let list = list_exports_for(&snap, &grants);
            return answer(&conn, &mut send, &tap, hello_reply::Reply::Exports(list)).await;
        }
        Some(hello::Request::Probe(p)) => {
            let target = Target {
                push: false,
                path: &p.path,
                name: b"",
                single_file: false,
                contents_only: false,
                dry_run: false,
            };
            let mut fresh = None;
            let kind = match admit_target(&shared, &snap, &mut fresh, &grants, id, &target).await {
                Ok((resolved, rel)) => {
                    let root = resolved.export.path.clone();
                    tokio::task::spawn_blocking(move || probe_kind(&root, &rel))
                        .await
                        .map_err(|e| (Code::Internal, format!("probing the path failed: {e}")))
                }
                Err(e) => Err(e),
            };
            return match kind {
                Ok(kind) => {
                    tracing::info!(peer = %id.fmt_short(), ?kind, "probed path");
                    let info = PathInfo { kind: kind as i32 };
                    answer(&conn, &mut send, &tap, hello_reply::Reply::PathInfo(info)).await
                }
                Err((code, message)) => {
                    tracing::info!(peer = %id.fmt_short(), ?code, %message, "rejecting probe");
                    reject(&conn, &mut send, &tap, code, message).await
                }
            };
        }
        Some(hello::Request::Push(_) | hello::Request::Pull(_)) => {}
    }
    let hello = SyncHello::from_hello(hello).expect("a push or a pull");
    // Only session hellos: a listing or a probe never bumps `sessions`, so
    // counting it would leave the tests' `settle` waiting forever.
    #[cfg(feature = "test-hooks")]
    shared
        .hellos
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let req = &hello.req;
    let target = Target {
        push: hello.direction == Direction::ClientSends,
        path: &req.path,
        name: &req.name,
        single_file: req.single_file,
        contents_only: req.contents_only,
        dry_run: req.dry_run,
    };
    // The snapshot taken after adding an automatic export; the session's
    // `Resolved` borrows from it.
    let mut fresh = None;
    let validated = match sync_check(req) {
        Ok(()) => admit_target(&shared, &snap, &mut fresh, &grants, id, &target).await,
        Err(e) => Err(e),
    };
    // Where the session runs: the export's directory, or for a dry-run
    // push into an automatic export not made yet, the one above it.
    let validated = match validated {
        Ok((resolved, rel)) => {
            let root = resolved.export.path.clone();
            let push = hello.direction == Direction::ClientSends;
            if push && req.dry_run && resolved.export.auto {
                tokio::task::spawn_blocking(move || dry_run_root(root, rel))
                    .await
                    .map_err(|e| (Code::Internal, format!("checking the path failed: {e}")))
                    .map(|(root, rel)| (resolved, root, rel))
            } else {
                Ok((resolved, root, rel))
            }
        }
        Err(e) => Err(e),
    };
    let validated = match validated {
        Ok((resolved, root, rel)) if req.single_file => {
            let (r, hello) = (root.clone(), hello.clone());
            tokio::task::spawn_blocking(move || place_single(&r, &rel, &hello))
                .await
                .unwrap_or_else(|e| Err((Code::Internal, format!("placing the file failed: {e}"))))
                .map(|(rel, single)| (resolved, root, rel, Some(single)))
        }
        Ok((resolved, root, rel)) => Ok((resolved, root, rel, None)),
        Err(e) => Err(e),
    };
    // Only a sync waits for a path off n0's relays; the requests above are
    // answered over any path.
    let relay_guard = shared.relay_guard();
    match validated {
        Ok((resolved, root, rel, single)) => {
            // After the access check, so a client that may not have the
            // path hears so at once; outside `hello_timeout`, as the
            // Hello is in.
            if let Some(g) = &relay_guard {
                if wait_allowed(selected_classes(&conn, &g.public), g.direct_timeout)
                    .await
                    .is_err()
                {
                    tracing::info!(peer = %id.fmt_short(), "rejecting a relayed sync: no direct path");
                    let (code, reason) = irsync_engine::net::DIRECT_REQUIRED_CLOSE;
                    conn.close(code.into(), reason);
                    #[cfg(feature = "test-hooks")]
                    shared
                        .sessions
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    return Ok(());
                }
            }
            let name = resolved.name.to_string();
            // A dry run through an automatic export held for this session
            // alone (#456) indexes into a folder of its own, removed when
            // the session ends: the daemon keeps no index and starts no
            // task for a path that is no export (#732).
            let scratch = req.dry_run && !snap.exports.contains_key(resolved.name);
            let opened = if scratch {
                scratch_index(&resolved.export.path).map(|(ix, dir)| (ix, Some(dir)))
            } else {
                index_for(&shared, &name, resolved.export).map(|ix| (ix, None))
            };
            let (index, _scratch_dir) = match opened {
                Ok(ix) => ix,
                Err(e) => {
                    tracing::warn!(export = %name, "cannot open index: {e:#}");
                    let message = format!("cannot open index for export {name:?}: {e:#}");
                    let res = reject(&conn, &mut send, &tap, Code::Internal, message).await;
                    #[cfg(feature = "test-hooks")]
                    shared
                        .sessions
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    return res;
                }
            };
            let mut hosting = shared.hosting();
            hosting.udp_addrs = bound;
            let place = Place {
                root,
                export: name,
                rel,
                fsync: resolved.export.fsync,
                single,
            };
            let hello = hello.clone();
            let watched = conn.clone();
            // Boxed: the session's future is large.
            let run = Box::pin(serve_daemon(
                conn, send, recv, tap, place, hello, index, hosting, &local_id,
            ));
            let res = match &relay_guard {
                Some(g) => close_on_public(&watched, g, run).await,
                None => run.await,
            };
            #[cfg(feature = "test-hooks")]
            {
                use std::sync::atomic::Ordering::SeqCst;
                if let Ok(o) = &res {
                    shared.hashed.fetch_add(o.files_hashed, SeqCst);
                }
                shared.sessions.fetch_add(1, SeqCst);
            }
            res.map(|_| ())
        }
        Err((code, message)) => {
            tracing::info!(peer = %id.fmt_short(), ?code, %message, "rejecting session");
            let res = reject(&conn, &mut send, &tap, code, message).await;
            #[cfg(feature = "test-hooks")]
            shared
                .sessions
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            res
        }
    }
}

/// What a `Hello` asks of a path: a push's or a pull's, or a probe's, which
/// is resolved and checked as a pull of its path.
struct Target<'h> {
    push: bool,
    path: &'h [u8],
    /// Joined below the resolved path; with `single_file`, the file's name,
    /// which `place_single` places.
    name: &'h [u8],
    single_file: bool,
    contents_only: bool,
    /// A dry run, which must change nothing on the server (#456): no
    /// directory is made, and an automatic export is held for this
    /// session only, never written to the config.
    dry_run: bool,
}

/// Resolves `t` for the key with `grants` and admits it, or says why not.
/// For a key with `all_paths` whose path no export it may use contains,
/// an automatic export is added first ([`serve_all_paths`]); `fresh` then
/// holds the snapshot that has it, which the result borrows.
async fn admit_target<'a>(
    shared: &Arc<Shared>,
    snap: &'a Snapshot,
    fresh: &'a mut Option<Snapshot>,
    grants: &Permissions,
    id: iroh::EndpointId,
    t: &Target<'_>,
) -> Result<(Resolved<'a>, RelPath), (Code, String)> {
    let (resolved, rel) = match validate(snap, grants, shared.home.as_deref(), t)? {
        Some(v) => v,
        None if grants.all_paths.is_some() => {
            let (s, abs) = serve_all_paths(shared, snap, id, t).await?;
            let fresh: &'a Snapshot = fresh.insert(s);
            let grants = fresh.permissions(&id);
            match containing(&abs, &fresh.exports, &grants, None) {
                Some(resolved) => admit(resolved, t)?,
                None => return Err(no_access(t.path)),
            }
        }
        None => return Err(no_access(t.path)),
    };
    let (resolved, rel) = inner_export_check(shared, snap, grants, id, t, resolved, rel).await?;
    if t.push && !t.dry_run && resolved.export.auto {
        recreate_auto_root(id, resolved.name, &resolved.export.path).await?;
    }
    Ok((resolved, rel))
}

/// A push through an automatic export whose directory was deleted on the
/// server makes it again (#374), as the first push made it: the key has
/// `all_paths` and may create that path anyway. An export added by hand
/// never gets here; its missing root may be a disk that is not mounted.
/// When the directory above is gone too, nothing is made, and the session
/// refuses the missing root as before.
async fn recreate_auto_root(
    id: iroh::EndpointId,
    name: &str,
    root: &Path,
) -> Result<(), (Code, String)> {
    let r = root.to_path_buf();
    let made = tokio::task::spawn_blocking(move || recreate_root(&r))
        .await
        .unwrap_or_else(|e| {
            Err(AutoExportError::Create {
                path: root.to_path_buf(),
                error: e.to_string(),
            })
        });
    match made {
        Ok(true) => {
            tracing::info!(
                peer = %id.fmt_short(),
                export = %name,
                path = %root.display(),
                "made the deleted directory of an automatic export again"
            );
            Ok(())
        }
        Ok(false) | Err(AutoExportError::NotFound) => Ok(()),
        Err(e) => Err((Code::BadPath, e.to_string())),
    }
}

/// A request must not reach another export's directory through an outer
/// export, in whatever spelling (see [`inner::inner_export`]): on a
/// volume that ignores case, `/srv/RO` is the export `/srv/ro` too, but
/// only `/srv` matches it by name. Every kind of session passes here, a
/// probe too.
async fn inner_export_check<'a>(
    shared: &Arc<Shared>,
    snap: &Snapshot,
    grants: &Permissions,
    id: iroh::EndpointId,
    t: &Target<'_>,
    resolved: Resolved<'a>,
    rel: RelPath,
) -> Result<(Resolved<'a>, RelPath), (Code, String)> {
    // Only exports this peer has a grant for, as `containing` chooses
    // among: a grant on an outer export reaches everything below it, and
    // the reply never names an export the peer may not see. (An automatic
    // export just added is the chosen one.)
    let others: Vec<(String, PathBuf)> = snap
        .exports
        .iter()
        .filter(|(n, e)| n.as_str() != resolved.name && grants.access_to(n, e).is_some())
        .map(|(n, e)| (n.clone(), e.path.clone()))
        .collect();
    let (root, r) = (resolved.export.path.clone(), rel.clone());
    let auto = resolved.export.auto;
    #[cfg(feature = "test-hooks")]
    let (fail, fail_io) = {
        let h = shared.hosting().daemon_hooks;
        let h = h.lock().unwrap_or_else(PoisonError::into_inner);
        (h.fail_inner_export_check, h.inner_export_check_io_error)
    };
    #[cfg(not(feature = "test-hooks"))]
    let _ = shared;
    let crossed = tokio::task::spawn_blocking(move || {
        #[cfg(feature = "test-hooks")]
        assert!(!fail, "test hook: the inner export check fails");
        #[cfg(feature = "test-hooks")]
        if fail_io {
            return Err(io::Error::other("test hook: an error inside the check"));
        }
        if auto {
            inner::auto_export_reaches(&root, &r, &others)
        } else {
            inner::inner_export(&root, &r, &others)
        }
    })
    .await;
    match crossed {
        Ok(found) => check_answer(t.path, id, found).map(|()| (resolved, rel)),
        Err(e) => {
            tracing::warn!(peer = %id.fmt_short(), "checking for an inner export: {e}");
            Err((Code::Internal, "checking the path failed".into()))
        }
    }
}

/// The answer to a request from the check for another export
/// ([`inner::inner_export`], [`inner::auto_export_reaches`]): `Ok` to go
/// ahead; a request that reaches export `name` is refused naming it; a
/// check that could not finish refuses too, it never allows.
fn check_answer(
    path: &[u8],
    peer: iroh::EndpointId,
    found: io::Result<Option<String>>,
) -> Result<(), (Code, String)> {
    match found {
        Ok(Some(name)) => Err(inside_export(path, &name)),
        Ok(None) => Ok(()),
        Err(e) => {
            tracing::warn!(peer = %peer.fmt_short(), "checking for an inner export: {e}");
            Err((Code::Internal, format!("checking the path failed: {e}")))
        }
    }
}

/// Writes `reply` as the answer to `Hello` and closes the connection once
/// the client has it ([`finish_answer`]): a listing's or a probe's, which
/// ends the connection.
async fn answer(
    conn: &Connection,
    send: &mut SendStream,
    tap: &StreamTap,
    reply: hello_reply::Reply,
) -> Result<()> {
    let reply = HelloReply { reply: Some(reply) };
    write_msg_tapped(send, &reply, tap).await?;
    finish_answer(conn, send, tap, 0, b"done").await
}

/// The exports `grants` cover, by name, with the real path and the
/// effective access (`read_only` caps a read-write grant).
fn list_exports_for(snap: &Snapshot, grants: &Permissions) -> ExportList {
    let exports = snap
        .exports
        .iter()
        .filter_map(|(name, e)| {
            let access = grants.access_to(name, e)?;
            let access = if e.read_only || access == Access::ReadOnly {
                export_entry::Access::Ro
            } else {
                export_entry::Access::Rw
            };
            Some(ExportEntry {
                name: name.clone(),
                path: irsync_engine::platform::os_to_bytes(e.path.as_os_str()),
                access: access as i32,
            })
        })
        .collect();
    ExportList { exports }
}

/// The protocol version: all a listing, a probe or an admin session needs
/// to agree on.
fn protocol_check(hello: &Hello) -> Result<(), (Code, String)> {
    if hello.protocol_version != PROTOCOL_VERSION {
        return Err((
            Code::VersionMismatch,
            format!(
                "protocol version {} unsupported (daemon speaks {PROTOCOL_VERSION})",
                hello.protocol_version
            ),
        ));
    }
    Ok(())
}

/// Every Hello states what its client runs on (a peer of this protocol
/// version always does); one that does not is malformed.
fn platform_check(hello: &Hello) -> Result<(), (Code, String)> {
    irsync_engine::session::family::Families::from_wire(
        irsync_engine::platform::Platform::CURRENT,
        hello.platform(),
    )
    .map(|_| ())
    .map_err(|_| {
        (
            Code::BadRequest,
            irsync_engine::session::family::CLIENT_PLATFORM_UNSAID.into(),
        )
    })
}

/// What a push or a pull must agree on besides the protocol version: the
/// chunking parameters, the preserve flags every client sends, and a
/// compression algorithm this side knows.
fn sync_check(req: &SyncRequest) -> Result<(), (Code, String)> {
    if (req.chunk_min, req.chunk_avg, req.chunk_max)
        != (CHUNK_PARAMS.min, CHUNK_PARAMS.avg, CHUNK_PARAMS.max)
    {
        return Err((Code::VersionMismatch, "chunk params mismatch".into()));
    }
    if req.preserve.is_none() {
        return Err((
            Code::VersionMismatch,
            "a Hello for a push or a pull must hold the preserve flags".into(),
        ));
    }
    if let Some(c) = req.compress {
        if irsync_proto::v1::Compression::try_from(c).is_err() {
            return Err((
                Code::BadRequest,
                format!("compression algorithm {c} unsupported"),
            ));
        }
    }
    Ok(())
}

/// The reply for a path this key may not use. It is the same whether the
/// path is outside every export, inside an export the key has no grant
/// for, or missing: a key must not be able to probe the daemon's layout.
fn no_access(path: &[u8]) -> (Code, String) {
    (
        Code::Unauthorized,
        format!("no access to {}", escape_os_path(path)),
    )
}

/// `Ok(None)` when no export the key may use contains the path: the caller
/// replies [`no_access`], or, for a key with `all_paths`, adds an
/// automatic export ([`serve_all_paths`]).
fn validate<'a>(
    snap: &'a Snapshot,
    grants: &Permissions,
    home: Option<&Path>,
    t: &Target<'_>,
) -> Result<Option<(Resolved<'a>, RelPath)>, (Code, String)> {
    // The path is resolved (export name, home, absolute) and the export
    // containing it chosen before anything is said about it. Only a key
    // that may use the containing export learns that the path is invalid
    // or that the export is read-only.
    match resolve(t.path, home, &snap.exports, grants) {
        Err(ResolveError::BadPath) => Err((Code::BadPath, "invalid path".into())),
        Ok(None) => Ok(None),
        Ok(Some(r)) => admit(r, t).map(Some),
    }
}

/// For a key with `all_paths`, whose path no export it may use contains:
/// adds an automatic export for the path ([`auto_export_dir`]) that lists the
/// key with its `all_paths` level, and returns a snapshot that has it,
/// with the path made canonical to resolve against it. A push by a key
/// whose `all_paths` is `ro` is refused first, so nothing is created for
/// it. Such a key can reach the server over SSH anyway, so a missing path
/// is reported as such. The filesystem and config work runs off the async
/// runtime: it may wait for the config lock.
async fn serve_all_paths(
    shared: &Arc<Shared>,
    snap: &Snapshot,
    id: iroh::EndpointId,
    t: &Target<'_>,
) -> Result<(Snapshot, PathBuf), (Code, String)> {
    let push = t.push;
    // An export's short name stands for its path only when this client may
    // use that export; any other name is a directory under the home, so
    // the client cannot reach (and auto-export) another client's export.
    let grants = snap.permissions(&id);
    let Some(level) = grants.all_paths else {
        return Err(no_access(t.path));
    };
    let usable: BTreeMap<String, Export> = snap
        .exports
        .iter()
        .filter(|(name, e)| grants.access_to(name, e).is_some())
        .map(|(name, e)| (name.clone(), e.clone()))
        .collect();
    // On Windows only a path on a local drive (on Unix every path).
    if !crate::resolve::auto_export_path_allowed(t.path, irsync_engine::platform::Platform::CURRENT)
    {
        return Err((
            Code::BadPath,
            "automatic exports need a path on a local drive (like C:\\dir)".into(),
        ));
    }
    let abs = match resolve_path(t.path, shared.home.as_deref(), &usable) {
        Ok(Some((abs, _))) => abs,
        Ok(None) => return Err(no_access(t.path)),
        Err(ResolveError::BadPath) => return Err((Code::BadPath, "invalid path".into())),
    };
    // Another spelling of a path an export this peer has a grant for
    // holds: the request's deepest existing part is resolved to its real
    // place, and the ordinary exact match runs once more on that real path.
    // If such an export holds it, the request is served through that export
    // under its rules, as if the peer had typed the real spelling. It
    // cannot widen access: the peer gets what that spelling gives it.
    // An export's configured path may name a directory by its 8.3 short
    // name (`C:\Users\RUNNER~1\…`), which the real path spells long: the
    // real path is then matched against that export with its short names
    // made long, and given back below the export's configured path, the
    // spelling the session opens.
    let base = abs.clone();
    let granted: Vec<(String, PathBuf)> = usable
        .iter()
        .map(|(n, e)| (n.clone(), e.path.clone()))
        .collect();
    let real = tokio::task::spawn_blocking(move || {
        inner::real_place(&base).map(|r| (r, inner::long_spellings(&granted)))
    })
    .await
    .unwrap_or_else(|e| Err(io::Error::other(e.to_string())));
    match real {
        Ok((Some((real, missing)), roots)) => {
            let real = real.join(missing);
            if containing(&real, &snap.exports, &grants, None).is_some() {
                return Ok((snap.clone(), real));
            }
            if let Some(configured) = below_long_spelling(&real, snap, &grants, roots) {
                return Ok((snap.clone(), configured));
            }
        }
        Ok((None, _)) => {}
        Err(e) => check_answer(t.path, id, Err(e))?,
    }
    // Before `auto_export_dir`, which makes a missing push target. The reply is
    // the one for a push into a read-only export.
    if push && !level.permits(true) {
        return Err(read_only());
    }
    // Then a granted export at, above or on the way to `abs` in another
    // spelling refuses the request, before the automatic route makes a
    // directory or adds an export (see `inner::auto_export_reaches`). The
    // name a push joins below the path (`admit`) is part of the way, so a
    // request that the check after `admit` would refuse adds nothing
    // either.
    let others: Vec<(String, PathBuf)> = usable
        .iter()
        .map(|(n, e)| (n.clone(), e.path.clone()))
        .collect();
    let base = abs.clone();
    let below = (!t.single_file)
        .then(|| RelPath::new(t.name).ok())
        .flatten()
        .unwrap_or_else(RelPath::root);
    let reached =
        tokio::task::spawn_blocking(move || inner::auto_export_reaches(&base, &below, &others))
            .await;
    match reached {
        Ok(found) => check_answer(t.path, id, found)?,
        Err(e) => {
            tracing::warn!(peer = %id.fmt_short(), "checking for an inner export: {e}");
            return Err((Code::Internal, "checking the path failed".into()));
        }
    }
    // A single file pushed to a name, not into a directory.
    let file_dest = t.single_file && push && !t.contents_only;
    // A dry run adds the export to a copy of this snapshot alone.
    let scratch = t.dry_run.then(|| snap.clone());
    let (shared, path) = (shared.clone(), t.path.to_vec());
    tokio::task::spawn_blocking(move || {
        add_auto_export(&shared, scratch, abs, push, file_dest, id, level, &path)
    })
    .await
    .unwrap_or_else(|e| Err((Code::Internal, format!("adding the export failed: {e}"))))
}

/// `real`, a request resolved to its real place, below the configured path
/// of the export that holds it when exports are taken with their short
/// names made long (`long`, from [`inner::long_spellings`]): the same
/// directory, in the export's own spelling. `None` when no export the key
/// may use holds it.
fn below_long_spelling(
    real: &Path,
    snap: &Snapshot,
    grants: &Permissions,
    long: Vec<(String, PathBuf)>,
) -> Option<PathBuf> {
    let at_real: BTreeMap<String, Export> = long
        .into_iter()
        .filter_map(|(name, path)| {
            let e = snap.exports.get(&name)?;
            Some((name, Export { path, ..e.clone() }))
        })
        .collect();
    let r = containing(real, &at_real, grants, None)?;
    let mut configured = snap.exports.get(r.name)?.path.clone();
    for c in r.rel.components() {
        configured.push(irsync_engine::platform::bytes_to_os(c).ok()?);
    }
    Some(configured)
}

/// The blocking part of [`serve_all_paths`] for `abs`, the resolved form
/// of `path` (as typed, for messages); the export lists `id` with
/// `level`. `file_dest`: see [`auto_export_dir`]. With `scratch`, a dry
/// run: nothing is made, and the export is added to `scratch` alone, not
/// to the config (#456).
#[allow(clippy::too_many_arguments)]
fn add_auto_export(
    shared: &Shared,
    scratch: Option<Snapshot>,
    abs: PathBuf,
    push: bool,
    file_dest: bool,
    id: iroh::EndpointId,
    level: Access,
    path: &[u8],
) -> Result<(Snapshot, PathBuf), (Code, String)> {
    let refuse = |e: AutoExportError| match e {
        AutoExportError::NotFound => (
            Code::BadPath,
            format!("no such file or directory: {}", escape_os_path(path)),
        ),
        e => (Code::BadPath, e.to_string()),
    };
    // Before anything is made: an export never holds irsync's own files.
    // The save checks the real root again.
    let own = shared.authz.own_folders().map_err(|e| {
        tracing::warn!(peer = %id.fmt_short(), "{e:#}");
        (Code::Internal, format!("{e:#}"))
    })?;
    if let Some(e) = own.as_ref().and_then(|own| own.check(&abs).err()) {
        return Err((Code::BadPath, e.to_string()));
    }
    let root = auto_export_dir(&abs, push, file_dest, scratch.is_some()).map_err(refuse)?;
    // A symlink may lead to `/` or to a name that is not UTF-8.
    let canonical =
        canonical_root(&root, scratch.is_some()).map_err(|_| refuse(AutoExportError::NotFound))?;
    check_root(&canonical).map_err(refuse)?;
    // The export is the directory of a single file pushed to a name: that
    // directory may hold irsync's own files where the name did not.
    if let Some(e) = own.as_ref().and_then(|own| own.check(&canonical).err()) {
        return Err((Code::BadPath, e.to_string()));
    }
    // The rule for the typed path, again for where it leads: a link on a
    // local drive may lead to a network share (on Unix every root may).
    let canonical_bytes = irsync_engine::platform::os_to_bytes(canonical.as_os_str());
    if !crate::resolve::auto_export_root_allowed(
        &canonical_bytes,
        irsync_engine::platform::Platform::CURRENT,
    ) {
        return Err((
            Code::BadPath,
            "automatic exports need a path on a local drive (like C:\\dir)".into(),
        ));
    }
    let abs = match abs.strip_prefix(&root) {
        Ok(rest) if !rest.as_os_str().is_empty() => canonical.join(rest),
        _ => canonical.clone(),
    };
    let internal = |e: AuthzError| {
        tracing::warn!(peer = %id.fmt_short(), path = %canonical.display(), "{e:#}");
        (Code::Internal, format!("{e:#}"))
    };
    let fresh = match scratch {
        Some(mut snap) => {
            snap.add_auto_export(&canonical, id, level);
            snap
        }
        None => {
            shared
                .authz
                .add_auto_export(&canonical, id, level)
                .map_err(internal)?;
            shared.authz.snapshot().map_err(internal)?
        }
    };
    Ok((fresh, abs))
}

/// `root` made canonical. A dry run leaves the directory a push would
/// make unmade ([`auto_export_dir`]): with `dry_run`, a missing `root` is
/// its parent made canonical, with its name.
fn canonical_root(root: &Path, dry_run: bool) -> io::Result<PathBuf> {
    let canonical =
        |p: &Path| irsync_engine::platform::native_path(p).and_then(std::fs::canonicalize);
    match canonical(root) {
        Err(e) if dry_run && e.kind() == io::ErrorKind::NotFound => {
            match (root.parent(), root.file_name()) {
                (Some(parent), Some(name)) => Ok(canonical(parent)?.join(name)),
                _ => Err(e),
            }
        }
        r => r,
    }
}

/// Where a dry-run push into the automatic export at `root` runs, for
/// `rel` below it. When the export's directory is missing (not made yet,
/// or deleted), a real push makes it ([`auto_export_dir`],
/// [`recreate_auto_root`]); a dry run makes nothing (#456). Its session
/// runs from the directory above instead, with the export's own name as
/// the first missing part of the path: the session takes the destination
/// as empty, as it takes any missing part. When the directory above is
/// missing too, nothing changes, and the session refuses the missing root
/// as it refuses a real push.
fn dry_run_root(root: PathBuf, rel: RelPath) -> (PathBuf, RelPath) {
    use irsync_engine::platform::native_path;
    let missing = native_path(&root)
        .and_then(std::fs::symlink_metadata)
        .is_err_and(|e| e.kind() == io::ErrorKind::NotFound);
    let above = root
        .parent()
        .filter(|p| native_path(p).is_ok_and(|p| p.is_dir()));
    let name = root.file_name().and_then(|n| RelPath::from_os(n).ok());
    match (missing, above, name) {
        (true, Some(above), Some(name)) => {
            let below = if rel.as_bytes().is_empty() {
                Ok(name)
            } else {
                name.join(rel.as_bytes())
            };
            match below {
                Ok(below) => (above.to_path_buf(), below),
                Err(_) => (root, rel),
            }
        }
        _ => (root, rel),
    }
}

/// The reply for a request that reaches the granted export `name` in
/// another spelling than its own.
fn inside_export(path: &[u8], name: &str) -> (Code, String) {
    (
        Code::BadPath,
        format!(
            "{} is inside export {name}; ask for it by that export",
            escape_os_path(path)
        ),
    )
}

/// The reply for a push this key may not make.
fn read_only() -> (Code, String) {
    (Code::ReadOnly, "export is read-only for this key".into())
}

/// The session `resolved` stands for, when `t` may have it: the name
/// joined below the path, and no push into a read-only export. A probe is
/// checked as a pull of its path.
fn admit<'a>(
    resolved: Resolved<'a>,
    t: &Target<'_>,
) -> Result<(Resolved<'a>, RelPath), (Code, String)> {
    // A single file's name is placed by `place_single`, not joined here.
    // A name Windows cannot hold (`..\x`, `a:b`) is an invalid name; on
    // Unix `refused` is `None` for every name.
    if irsync_engine::fs::names::refused(t.name, irsync_engine::platform::Platform::CURRENT)
        .is_some()
    {
        return Err((Code::BadPath, "invalid name".into()));
    }
    let rel = if t.single_file {
        if !is_one_component(t.name) {
            return Err((Code::BadPath, "invalid name".into()));
        }
        resolved.rel.clone()
    } else if t.name.is_empty() {
        resolved.rel.clone()
    } else {
        resolved
            .rel
            .join(t.name)
            .map_err(|_| (Code::BadPath, "invalid name".into()))?
    };
    if t.push && (resolved.export.read_only || !resolved.access.permits(true)) {
        return Err(read_only());
    }
    Ok((resolved, rel))
}

async fn reject(
    conn: &Connection,
    send: &mut SendStream,
    tap: &StreamTap,
    code: Code,
    message: String,
) -> Result<()> {
    let refusal = HelloReply {
        reply: Some(hello_reply::Reply::Error(Error {
            code: code as i32,
            message,
        })),
    };
    write_msg_tapped(send, &refusal, tap).await?;
    finish_answer(conn, send, tap, 2, b"rejected").await
}

/// Where an incoming connection came from, for the log: the socket address
/// of a direct connection, or the relay and the id it named.
struct RemoteAddr<'a>(&'a iroh::endpoint::IncomingAddr);

impl std::fmt::Display for RemoteAddr<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use iroh::endpoint::IncomingAddr;
        match self.0 {
            IncomingAddr::Ip(addr) => write!(f, "{addr}"),
            IncomingAddr::Relay { url, endpoint_id } => {
                // In full: the only case where the peer's ID is known before
                // the handshake, and the short form cannot be looked up (#407).
                write!(f, "{endpoint_id} via {url}")
            }
            other => write!(f, "{other:?}"),
        }
    }
}

/// How a connection reached the daemon: straight to its socket, or
/// through a relay server.
fn path_kind(addr: &iroh::endpoint::IncomingAddr) -> &'static str {
    use iroh::endpoint::IncomingAddr;
    match addr {
        IncomingAddr::Ip(_) => "direct",
        IncomingAddr::Relay { .. } => "relay",
        _ => "other",
    }
}

/// The protocol names a peer offered in its first packet, comma-separated,
/// or `?` when they cannot be read from it. The names come from anyone who
/// can reach the port, so bytes outside printable ASCII are escaped.
///
/// Best effort, and `?` for every iroh peer: their TLS hello carries a
/// post-quantum key share of about 1.2 KB before the protocol names, so it
/// spans two packets and the names are in the second, which the daemon
/// only sees once it has accepted the connection. Only a peer whose hello
/// fits one packet, such as a scanner on another TLS stack, shows its
/// names here (#407). A peer that offered none of ours fails with "peer
/// doesn't support any known protocol"; any other failure means it offered
/// irsync's.
fn offered_alpns(incoming: &Incoming) -> String {
    let Some(alpns) = incoming.decrypt().and_then(|d| d.alpns()) else {
        return "?".to_owned();
    };
    let names: Vec<String> = alpns
        .map(|a| match a {
            Ok(name) => name.escape_ascii().to_string(),
            Err(_) => "?".to_owned(),
        })
        .collect();
    if names.is_empty() {
        return "?".to_owned();
    }
    names.join(",")
}

/// Probes what the kernel grants a UDP socket, as the endpoint's sockets
/// just got, and logs the warning when that is less than irsync asks for.
fn probe_socket_buffers() -> Option<irsync_engine::net::udp_buffers::BufferProbe> {
    use irsync_engine::net::udp_buffers::{probe, warning_lines, Machine};
    let p = probe()?;
    for line in warning_lines(&p, Machine::ThisDaemon, None) {
        tracing::warn!("{line}");
    }
    Some(p)
}

/// The daemon's key. It is never made here: a missing one is an error that
/// says how to make it.
fn load_identity(path: &Path, pass: &PassphraseSource) -> Result<SecretKey> {
    use irsync_engine::identity::{load_existing, IdentityError, KeyRole};
    match load_existing(path, pass, KeyRole::Daemon) {
        // The error names the path already.
        Err(e @ (IdentityError::NoKey { .. } | IdentityError::NoKeyWithPassphraseFile(_))) => {
            Err(e.into())
        }
        r => r.with_context(|| format!("identity {}", path.display())),
    }
}

/// What the daemon's endpoint for `settings` is built from: its identity,
/// listen sockets, relay, discovery and port mapping.
async fn opts_from_settings(settings: &Settings, pass: &PassphraseSource) -> Result<EndpointOpts> {
    let secret = load_identity(&settings.daemon.identity, pass)?;
    let bind_addrs = listen_sockets(&settings.daemon.listen).await?;
    let opts = daemon_endpoint_opts(&settings.daemon, secret, bind_addrs);
    if settings.daemon.discovery.dht && opts.relay == Relay::Disabled {
        tracing::warn!(
            "dht is enabled but relays are disabled: DHT records will carry no addresses"
        );
    }
    Ok(opts)
}

/// Runs the daemon: clients, exports and grants are re-read from the config
/// file on every connection; the `[daemon]` settings are re-read and
/// applied when `reload` is signalled (`SIGHUP`).
/// `listen` is the command line's override of the file's `listen`; `debug`
/// is the debug port's bound address, announced with the listening ones.
pub async fn run_from_settings(
    paths: &Paths,
    pass: &PassphraseSource,
    listen: Vec<HostPort>,
    shutdown: CancellationToken,
    reload: Arc<Notify>,
    debug: Option<SocketAddr>,
) -> Result<()> {
    let Config {
        mut settings,
        exports,
        clients,
        ..
    } = Config::load(paths)?;
    irsync_engine::fs::opens::set_concurrent_opens(settings.concurrent_opens);
    if !listen.is_empty() {
        settings.daemon.listen = listen.clone();
    }
    let pass = &PassphraseSource {
        allow_open: settings.unsafe_config_allowed,
        ..pass.clone()
    };
    // Without its key the daemon refuses below; refuse here instead,
    // before the lock writes anything.
    irsync_engine::identity::require_existing(
        &settings.daemon.identity,
        pass,
        irsync_engine::identity::KeyRole::Daemon,
    )?;
    // Held until this function returns; a second daemon on the same state
    // dir fails here, before it binds anything.
    let _lock = crate::daemon_lock::acquire(&settings.state_dir)?;
    let authz = Arc::new(FileAuthorizer::new(paths.clone()));
    // Clients with `all_paths` get their exports added as they connect.
    let all_paths =
        settings.daemon.allow_all_paths && clients.entries.values().any(|c| c.all_paths.is_some());
    if exports.exports.is_empty() && !all_paths {
        if exports.path.as_os_str().is_empty() {
            tracing::warn!(
                "no exports, and no config file: the system names no folder for it; start the daemon with --config PATH"
            );
        } else {
            tracing::warn!(
                "no exports defined in {}; run irsync export add",
                exports.path.display()
            );
        }
    }
    warn_of_unmounted_folders(&paths.config, &settings.state_dir);
    let opts = opts_from_settings(&settings, pass).await?;
    let endpoint = build_endpoint_on_own_thread(opts.clone()).await?;
    // Printed only once startup can no longer fail (and again after every
    // reload): a parent process that reads these lines may dial at once.
    // `daemon.addr` follows each endpoint's address for `ssh-setup`.
    let addr_file = crate::daemon_addr::AddrFile::new(settings.state_dir.clone());
    let writers = addr_file.clone();
    // The daemon logs warnings by default, so a terminal gets a greeting.
    if std::io::stdout().is_terminal() {
        print!(
            "{}",
            startup_banner(irsync_engine::build_info::LONG_VERSION.as_str(), &settings)
        );
    }
    let announce: Arc<dyn Fn(&Endpoint) + Send + Sync> = Arc::new(move |ep: &Endpoint| {
        writers.spawn_writer(ep.clone());
        println!("endpoint id: {}", ep.id());
        for addr in listen_addrs(ep) {
            println!("listening on: {addr}");
        }
        if let Some(addr) = debug {
            println!("debug port: {addr}");
        }
        // As a Windows service: running now, and may be asked to stop.
        irsync_engine::platform::service::ready();
    });
    let daemon = Daemon::new(&settings, authz, endpoint)?
        .bound_with(opts)
        .with_reload(Reloader {
            paths: paths.clone(),
            pass: pass.clone(),
            listen,
            notify: reload,
            announce: announce.clone(),
        });
    #[cfg(feature = "test-hooks")]
    {
        daemon.daemon_hooks().lock().unwrap().no_change_checks =
            irsync_engine::session::no_change_checks_from_env();
    }
    announce(daemon.endpoint());
    let res = daemon.run(shutdown).await;
    // Before the lock goes: no other daemon can have written it since.
    addr_file.remove();
    res
}

/// What the daemon prints first when stdout is a terminal: its version and
/// which network services it uses.
pub(crate) fn startup_banner(version: &str, settings: &Settings) -> String {
    let d = &settings.daemon;
    let relay = match &d.relay {
        Relay::Connect => "connect (n0)".to_string(),
        Relay::Transfer => "transfer (n0)".to_string(),
        r => r.to_string(),
    };
    let on: Vec<&str> = [
        ("dns", d.discovery.dns),
        ("dht", d.discovery.dht),
        ("mdns", d.discovery.mdns),
    ]
    .into_iter()
    .filter_map(|(n, e)| e.then_some(n))
    .collect();
    let discovery = if on.is_empty() {
        "none".to_string()
    } else {
        on.join(", ")
    };
    format!("irsync daemon {version} started\n  relay: {relay}\n  discovery: {discovery}\n")
}

/// The sockets the daemon announces: the fault layer's when it is on.
fn listen_addrs(ep: &Endpoint) -> Vec<SocketAddr> {
    #[cfg(feature = "netsim")]
    if let Some(a) = irsync_engine::net::netsim::bound_addr() {
        return vec![a.into()];
    }
    ep.bound_sockets()
}

#[cfg(test)]
mod banner_tests {
    use super::*;

    #[test]
    fn a_reload_names_each_setting_that_waits_for_a_restart() {
        let before = Settings::default();
        let started = StartOnly::of(&before);
        assert!(started.changed_in(&before).is_empty());
        let mut after = before.clone();
        after.state_dir = PathBuf::from("/elsewhere");
        after.daemon.debug_addr = Some(SocketAddr::from(([127, 0, 0, 1], 9464)));
        after.telemetry.otlp_endpoint = Some("http://c:4318".parse().unwrap());
        after.daemon.log_size = 5 << 20;
        // A setting a reload applies is not named.
        after.daemon.portmap = !before.daemon.portmap;
        assert_eq!(
            started.changed_in(&after),
            [
                "state_dir changed to /elsewhere; it takes effect at the next start",
                "debug_addr changed to 127.0.0.1:9464; it takes effect at the next start",
                "log_size changed to 5MiB; it takes effect at the next start",
                "[telemetry] changed; it takes effect at the next start",
            ]
        );
        let started = StartOnly::of(&after);
        let mut removed = after.clone();
        removed.daemon.debug_addr = None;
        assert_eq!(
            started.changed_in(&removed),
            ["debug_addr was removed; it takes effect at the next start"]
        );
    }

    #[test]
    fn banner_names_version_and_network() {
        let mut settings = Settings::default();
        settings.daemon.relay = Relay::Disabled;
        settings.daemon.discovery.dht = false;
        let b = startup_banner("9.9.9", &settings);
        assert!(b.starts_with("irsync daemon 9.9.9 started\n"));
        assert!(b.contains("relay: disabled"));
        assert!(b.contains("discovery: dns, mdns"));
        let mut settings = Settings::default();
        assert!(startup_banner("9.9.9", &settings).contains("relay: connect (n0)"));
        settings.daemon.relay = Relay::Transfer;
        assert!(startup_banner("9.9.9", &settings).contains("relay: transfer (n0)"));
    }
}

#[cfg(test)]
mod inner_export_tests {
    /// The answer from the check: a check that could not finish (here an
    /// injected error) refuses, without naming any export; a reached
    /// export is named; nothing found goes ahead.
    #[test]
    fn a_check_that_fails_refuses_the_request() {
        use super::{check_answer, Code};
        let path: &[u8] = b"C:/x";
        let peer = iroh::SecretKey::from_bytes(&[3; 32]).public();
        let err = std::io::Error::other("injected");
        assert_eq!(
            check_answer(path, peer, Err(err)),
            Err((
                Code::Internal,
                "checking the path failed: injected".to_string()
            ))
        );
        let (code, message) = check_answer(path, peer, Ok(Some("ro".into()))).unwrap_err();
        assert_eq!(code, Code::BadPath);
        assert!(
            message.ends_with("is inside export ro; ask for it by that export"),
            "{message}"
        );
        assert_eq!(check_answer(path, peer, Ok(None)), Ok(()));
    }
}

/// In a container, warns when the config folder or the state directory
/// lies in the container's own files, which are lost when it is replaced
/// (#1199): the keys with the one, the index and interrupted syncs with
/// the other.
fn warn_of_unmounted_folders(config: &Path, state: &Path) {
    let Some(mounts) = irsync_engine::manage::container::HostMounts::detect() else {
        return;
    };
    let config_dir = config.parent().unwrap_or(config);
    for (dir, what) in [
        (config_dir, "the keys and the config file"),
        (state, "the index and interrupted syncs"),
    ] {
        if mounts.holding(dir).is_none() {
            tracing::warn!(
                "{} is not mounted from outside the container: {what} kept there are lost when the container is replaced; mount a volume or a host folder there",
                dir.display()
            );
        }
    }
}

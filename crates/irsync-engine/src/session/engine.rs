//! Session entry points for both ends of a connection.
//!
//! The client opens the control stream and sends `Hello`; the daemon answers
//! `HelloAck` (in a `HelloReply`); the client then opens the listing stream. From then on both
//! ends speak `Control` frames: each streams its listing on the listing
//! stream while reading the peer's there, and on the control stream the
//! **receiver role** (the planner, rsync-generator style) drives the
//! transfer with `PlanItem`/`NeedChunks`/`FileAck` and the **sender role**
//! answers with `ChunkList`s and data on unidirectional streams. Which end
//! plays which role follows the Hello's request: `push` or `pull`.

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::build_info::BuildInfo;
use anyhow::{bail, Context};
use iroh::endpoint::{Connection, RecvStream, SendStream};
use iroh::EndpointId;
use irsync_proto::v1::sync_request::{AppendMode as WireAppend, DeleteMode as WireDeleteMode};
use irsync_proto::v1::Compression;
use irsync_proto::v1::{
    error::Code, hello_reply, Error, ExportEntry, FileEntry, Hello, HelloAck, HelloReply,
    SyncRequest,
};
use irsync_proto::v1::{ReceiverFrame, SenderFrame};
use prost::Message;
use tokio::sync::mpsc;
use tracing::Instrument;

use super::control::{self, Ev};
use super::counts::{Counts, LiveCounts};
use super::family::{self, Families};
use super::limits::{out_ceiling, LISTING_QUEUE};
use super::listing_stream::{self, ListingSink};
use super::single::{is_one_component, SingleFile};
use super::span_scope::{EndScope, SpanScope};
use super::{
    receiver, sender, DaemonSessions, IndexScope, LocalSide, Outcome, SessionClaim, SessionKey,
    SessionRecord, SideHooks, SyncHello, HASH_WORKERS,
};
use crate::data_stream::DEFAULT_PARALLEL;
use crate::filter::FilterSet;
use crate::fs::meta::ApplyOpts;
use crate::fs::paths::RelPath;
use crate::hasher::{HashEvent, HashProgress, Hasher};
use crate::index::IndexHandle;
use crate::location::Location;
use crate::net::frame::{read_body, write_msg_tapped};
use crate::net::tap::{ConnTap, StreamKind as TapStream, StreamTap};
use crate::options::{Append, DeleteMode, Direction, Preserve, SyncOptions};
use crate::platform::Platform;
use crate::side::Side;
use crate::telemetry::meter::Meter;
use crate::telemetry::{self, phase, Phase, PhaseKind, Role};

/// The daemon refused the request: the `Error` of its reply to `Hello`.
#[derive(Debug, Clone)]
pub struct SessionRefused {
    pub code: Code,
    pub message: String,
}

impl std::fmt::Display for SessionRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "daemon refused the session ({:?}): {}",
            self.code, self.message
        )
    }
}

impl std::error::Error for SessionRefused {}

/// The connection or the control stream failed underneath the session: the
/// session can continue on a new connection.
#[derive(Debug, Clone)]
pub struct TransportError(pub String);

impl std::fmt::Display for TransportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TransportError {}

/// The peer gave up on the session and said why (`Error` on the control stream).
#[derive(Debug, Clone)]
pub struct PeerError(pub String);

impl std::fmt::Display for PeerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "peer error: {}", self.0)
    }
}

impl std::error::Error for PeerError {}

/// What a role needs to know about the session options.
#[derive(Debug, Clone)]
pub(super) struct RoleOpts {
    pub preserve: Preserve,
    pub checksum: bool,
    pub update_only: bool,
    /// Fill files from chunks other local files hold (off with
    /// `--no-rename-detection`).
    pub reuse_local: bool,
    pub partial_dir: Option<PathBuf>,
    pub parallel: usize,
    pub bwlimit: Option<u64>,
    /// Sender only: `-z`, the algorithm file data is compressed with.
    pub compress: Option<Compression>,
    /// Receiver only: when (and whether) to delete extraneous paths.
    pub delete: DeleteMode,
    pub delete_excluded: bool,
    /// Receiver only: `--delete-system-files`, see [`SyncOptions`].
    pub delete_system_files: bool,
    pub max_delete: Option<u64>,
    /// Receiver only: decide and report, change nothing.
    pub dry_run: bool,
    /// Delete even when a listing was incomplete.
    pub ignore_errors: bool,
    /// `-i`: a receiving daemon sends `Itemized` frames.
    pub itemize: bool,
    /// Receiver only: `--inplace`, write changed files into the destination.
    pub inplace: bool,
    /// Receiver only: `--fsync`, flush each file before it is placed.
    pub fsync: bool,
    /// Receiver only: `--numeric-ids`, apply the ids as sent instead of
    /// mapping the sender's owner and group names to local ids.
    pub numeric_ids: bool,
    /// Receiver only: `--append` / `--append-verify`.
    pub append: Append,
    /// Sender only: `--paranoid`, hash each sent file again before the
    /// receiver may place it.
    pub paranoid: bool,
    /// Both roles: the run ends with the sender's final re-check (`Recheck`,
    /// `RecheckChanged`, `RecheckDone`): `--paranoid`, unless a dry run. Both sides
    /// derive it from the client's options, so they always agree.
    pub settle: bool,
    /// Both roles: a dry run with `-c`. Each side reads every regular file
    /// it lists and puts its hash in the listing, so the planner compares
    /// the contents without asking for any file (#1284). A real run
    /// compares them once the receiver has the sender's chunk list.
    pub hash_listing: bool,
    /// Both roles: `-H`, unless a dry run: before it links, the receiver
    /// asks the sender whether each name still is the file it was sent as
    /// (`CheckLink`). Derived from the client's options, as `settle` is.
    pub check_links: bool,
}

impl RoleOpts {
    fn client(o: &SyncOptions) -> RoleOpts {
        RoleOpts {
            preserve: o.preserve,
            checksum: o.checksum,
            update_only: o.update_only,
            reuse_local: !o.no_rename_detection,
            partial_dir: o.partial_dir.clone(),
            parallel: o.parallel.map_or(DEFAULT_PARALLEL, |p| p.max(1) as usize),
            bwlimit: o.bwlimit,
            compress: o.compress.then_some(Compression::Zstd),
            delete: o.delete,
            delete_excluded: o.delete_excluded,
            delete_system_files: o.delete_system_files,
            max_delete: o.max_delete,
            dry_run: o.dry_run,
            ignore_errors: o.ignore_errors,
            itemize: o.itemize,
            inplace: o.inplace,
            fsync: o.fsync,
            numeric_ids: o.numeric_ids,
            append: o.append,
            paranoid: o.paranoid,
            settle: o.paranoid && !o.dry_run,
            hash_listing: o.checksum && o.dry_run,
            check_links: o.preserve.hard_links && !o.dry_run,
        }
    }

    /// These options with deletion off: a single-file session never
    /// deletes anything, since nothing else in the file's directory is
    /// part of it (see [`SyncOptions::without_deletion`] for the client).
    fn without_deletion(self) -> RoleOpts {
        RoleOpts {
            delete: DeleteMode::Off,
            delete_excluded: false,
            delete_system_files: false,
            max_delete: None,
            ..self
        }
    }

    /// The daemon's options come from `Hello`: the client's preserve flags
    /// (`-l -p -t -g -o -D -H -S`) and, only when the daemon `receives` (the client pushes, which already
    /// requires write access to a writable export), the receiver-side
    /// options (deletion, dry run, `-u`, `-c`, itemize, inplace, fsync,
    /// append, local reuse). `--bwlimit` and `--paranoid`'s extra hashing
    /// are the sending side's, honoured only when the daemon sends.
    fn daemon(req: &SyncRequest, receives: bool) -> RoleOpts {
        let delete = match req.delete_mode() {
            _ if !receives => DeleteMode::Off,
            WireDeleteMode::DeleteOff => DeleteMode::Off,
            WireDeleteMode::DeleteBefore => DeleteMode::Before,
            WireDeleteMode::DeleteDuring => DeleteMode::During,
            WireDeleteMode::DeleteAfter => DeleteMode::After,
        };
        // The daemon refuses a session Hello without them (see
        // `daemon::validate`).
        let p = req.preserve.unwrap_or_default();
        let preserve = Preserve {
            recursive: req.recursive,
            dirs: req.dirs,
            links: p.links,
            perms: p.perms,
            times: p.times,
            group: p.group,
            owner: p.owner,
            devices: p.devices,
            specials: p.specials,
            hard_links: p.hard_links,
            sparse: p.sparse,
        };
        RoleOpts {
            preserve,
            checksum: receives && req.checksum,
            update_only: receives && req.update_only,
            reuse_local: !(receives && req.no_rename_detection),
            // Validated by `serve_daemon` before this is used.
            // Built from the checked relative path, never from the raw
            // bytes: a peer's partial dir is relative and below the
            // destination (on Unix the same bytes as before).
            partial_dir: (receives && !req.partial_dir.is_empty())
                .then(|| crate::fs::names::peer_path(&req.partial_dir).ok())
                .flatten()
                .map(|p| PathBuf::from(p.to_os())),
            parallel: DEFAULT_PARALLEL,
            // The sending side paces the data: honoured when the daemon
            // sends. It only slows what this client is sent.
            bwlimit: req.bwlimit.filter(|&b| !receives && b != 0),
            // The sending side compresses: honoured when the daemon sends.
            // An algorithm this side does not know was refused with the
            // Hello (`daemon::sync_check`).
            compress: req
                .compress
                .and_then(|c| Compression::try_from(c).ok())
                .filter(|_| !receives),
            delete,
            delete_excluded: receives && req.delete_excluded,
            delete_system_files: receives && req.delete_system_files,
            max_delete: req.max_delete,
            dry_run: receives && req.dry_run,
            ignore_errors: req.ignore_errors,
            itemize: req.itemize,
            inplace: receives && req.inplace,
            fsync: receives && req.fsync,
            numeric_ids: req.numeric_ids,
            append: match req.append() {
                _ if !receives => Append::Off,
                WireAppend::AppendOff => Append::Off,
                WireAppend::Append => Append::Append,
                WireAppend::AppendVerify => Append::Verify,
            },
            // The sending side's check: honoured when the daemon sends.
            paranoid: !receives && req.paranoid,
            // In both directions: a receiving daemon asks for the re-check.
            settle: req.paranoid && !req.dry_run,
            hash_listing: req.checksum && req.dry_run,
            check_links: preserve.hard_links && !req.dry_run,
        }
    }
}

/// Puts the client's options into the `SyncRequest` of a push or pull: the
/// receiver-side ones (Ruling 19), which the daemon honours when it
/// receives, the preserve flags (R36) and the compiled filter rules (R38),
/// which it honours in both directions.
pub(crate) fn set_sync_options(req: &mut SyncRequest, o: &SyncOptions, filters: &FilterSet) {
    // Relative only: an absolute one is this side's business (and refused on
    // a push by `check_options`).
    req.partial_dir = o
        .partial_dir
        .as_deref()
        .filter(|p| p.is_relative())
        .map(|p| crate::fs::paths::slash_separators(p.as_os_str()))
        .unwrap_or_default();
    req.filters = filters
        .rules()
        .iter()
        .map(|r| irsync_proto::v1::sync_request::FilterRule {
            include: r.is_include(),
            pattern: r.pattern().to_vec(),
        })
        .collect();
    let p = &o.preserve;
    req.recursive = p.recursive;
    req.dirs = p.dirs;
    req.preserve = Some(irsync_proto::v1::sync_request::Preserve {
        links: p.links,
        perms: p.perms,
        times: p.times,
        group: p.group,
        owner: p.owner,
        devices: p.devices,
        specials: p.specials,
        hard_links: p.hard_links,
        sparse: p.sparse,
    });
    req.delete_mode = match o.delete {
        DeleteMode::Off => WireDeleteMode::DeleteOff,
        DeleteMode::Before => WireDeleteMode::DeleteBefore,
        DeleteMode::During => WireDeleteMode::DeleteDuring,
        DeleteMode::After => WireDeleteMode::DeleteAfter,
    } as i32;
    req.delete_excluded = o.delete_excluded;
    req.delete_system_files = o.delete_system_files;
    req.max_delete = o.max_delete;
    req.dry_run = o.dry_run;
    req.ignore_errors = o.ignore_errors;
    // `-v` lists what a push would transfer and the links it makes: only
    // the daemon knows.
    req.itemize = o.itemize || o.verbose > 0;
    req.update_only = o.update_only;
    req.modify_window = o.modify_window;
    req.no_rename_detection = o.no_rename_detection;
    req.numeric_ids = o.numeric_ids;
    req.checksum = o.checksum;
    req.inplace = o.inplace;
    req.fsync = o.fsync;
    req.paranoid = o.paranoid;
    req.bwlimit = o.bwlimit;
    req.compress = o.compress.then_some(Compression::Zstd as i32);
    req.append = match o.append {
        Append::Off => WireAppend::AppendOff,
        Append::Append => WireAppend::Append,
        Append::Verify => WireAppend::AppendVerify,
    } as i32;
}

/// Option combinations this protocol version cannot honour safely.
///
/// `--partial-dir` names a directory on the receiving side. On a push that
/// is the daemon's filesystem, so only a path inside the destination (a
/// canonical relative path) may be chosen; an absolute one, or one with
/// `..`, is refused.
pub(crate) fn check_options(direction: Direction, o: &SyncOptions) -> anyhow::Result<()> {
    if direction == Direction::ClientSends {
        if let Some(pd) = &o.partial_dir {
            if pd.is_absolute() || RelPath::from_os(pd.as_os_str()).is_err() {
                bail!(
                    "--partial-dir {} is not supported when pushing: it would name a directory \
                     outside the destination on the daemon's side; use a relative path inside it",
                    pd.display()
                );
            }
        }
    }
    Ok(())
}

/// The `transfer` phase of a role: opened at the first file, closed when
/// the role has no more files to move.
#[derive(Default)]
pub(super) struct TransferPhase(Option<Phase>);

impl TransferPhase {
    /// The `transfer` span, opened now if it is not yet.
    pub(super) fn span(&mut self, ctx: &Ctx) -> &tracing::Span {
        self.0
            .get_or_insert_with(|| ctx.phase(PhaseKind::Transfer))
            .span()
    }

    pub(super) fn end(&mut self) {
        self.0 = None;
    }
}

/// What this connection did so far that otherwise only a session's
/// [`Outcome`] reports: a session that fails has none, and adds these to
/// the metrics instead (see `record_session`).
#[derive(Default)]
pub(super) struct Tally {
    /// Files placed (receiver) or acknowledged as placed (sender), without
    /// those found identical and left in place.
    pub files_placed: AtomicU64,
    /// Paths the receiver's deletion passes removed: counted by the
    /// receiver, and by the sender from the receiver's heartbeats.
    pub deleted: AtomicU64,
    /// Sender: what the session listed, skipped, created and transferred so
    /// far, as the receiver's heartbeats report it (see `session::counts`).
    pub(crate) peer_counts: super::counts::LiveCounts,
}

/// Everything a role works with.
pub(super) struct Ctx {
    pub conn: Connection,
    pub session_id: [u8; 16],
    pub key: Vec<u8>,
    /// This connection continues an existing session (`HelloAck.resumed`).
    pub resumed: bool,
    /// This side's stored record of the session, when resumed and found.
    pub record: Option<SessionRecord>,
    /// Daemon: the client that owns the session, stored with it.
    pub owner: Option<EndpointId>,
    /// Set once file data crossed or a file was acknowledged DONE.
    pub progress: Arc<AtomicBool>,
    /// Bumped for every control frame received, every data chunk moved, and
    /// local progress (hashing, chunk writes, finalize, deletions).
    pub activity: Arc<AtomicU64>,
    /// Times this side's work and counts its bytes.
    pub meter: Arc<Meter>,
    /// What this side's heartbeats tell the peer.
    pub busy: Arc<super::Busy>,
    /// The bytes of the frames this side wrote and read on this connection.
    pub stream_bytes: Arc<crate::net::frame::StreamBytes>,
    /// What a failed session still counts in the metrics.
    pub tally: Arc<Tally>,
    /// Drop the connection after this long without activity.
    pub idle_timeout: Option<Duration>,
    #[cfg(feature = "test-hooks")]
    pub fault: Option<Arc<super::FaultInjector>>,
    /// Counts `NeedChunks` re-requests (test hook).
    #[cfg(feature = "test-hooks")]
    pub rerequests: Option<Arc<std::sync::atomic::AtomicU64>>,
    /// The session root: listing paths are relative to it.
    pub root: PathBuf,
    /// Whether `root` is the top of a volume, where the system keeps names
    /// for itself (see [`volume_top_of`]).
    pub volume_top: bool,
    /// The root the index was opened for (`root` = `base` + `scope.prefix`).
    /// The hashers, `Sender` and `FileWriter` work on `base` + index keys.
    pub base: PathBuf,
    pub scope: IndexScope,
    pub hasher: Arc<Hasher>,
    /// A second hasher that always re-reads (used after a file changed).
    pub forced: Arc<Hasher>,
    /// Sender, `--paranoid`: re-reads each sent file before it is placed.
    /// Always re-reads, with workers of its own, so the checks neither
    /// queue behind nor hold up retries on `forced`.
    pub verify: Arc<Hasher>,
    /// Receiver: destination files its walk found without a fresh index
    /// row, hashed when a whole file of their size is about to be fetched.
    pub cold: Arc<crate::warm::Cold>,
    pub filters: Arc<FilterSet>,
    /// A single-file session: the root holds the one listed file, named
    /// `wire` in the listing and `local` on this side.
    pub single: Option<SingleFile>,
    pub opts: RoleOpts,
    /// The kind of system each side runs on, as the handshake stated it.
    pub families: Families,
    pub privs: Privs,
    #[cfg_attr(not(feature = "test-hooks"), allow(dead_code))]
    pub hooks: SideHooks,
    /// Progress events for the user interface.
    pub bus: super::EventBus,
}

/// Whether the session root `root` is the top of a volume, judged as the
/// walk judges it (`scan::run_walk`): on the root as written, before a
/// link or a `subst` drive is resolved. Never on Unix.
pub(super) fn volume_top_of(root: &Path) -> bool {
    match crate::platform::native_path(root) {
        Ok(native) => crate::platform::is_volume_top(&native),
        Err(_) => crate::platform::is_volume_top(root),
    }
}

/// Whether `local`, a path below a session root that is the top of a
/// volume or not (`volume_top`), is or lies below a name the system keeps
/// there for itself (Windows: `System Volume Information`,
/// `$RECYCLE.BIN`). The walk leaves these out, so a path the peer names
/// must be left out too: never written, read or sent.
pub(super) fn system_keeps(volume_top: bool, local: &RelPath) -> bool {
    volume_top
        && local
            .components()
            .next()
            .is_some_and(crate::platform::is_builtin_exclude)
}

impl Ctx {
    /// Whether the system keeps the listing path `rel` for itself at this
    /// side's root (see [`system_keeps`]).
    pub fn system_keeps(&self, rel: &RelPath) -> bool {
        system_keeps(self.volume_top, self.local(rel))
    }

    /// A phase of this side's role, under the current span.
    pub fn phase(&self, kind: PhaseKind) -> Phase {
        phase(
            kind,
            self.meter.side(),
            self.meter.role(),
            self.meter.export(),
        )
    }

    /// This side's name for the listing path `rel`: the same path, except
    /// for a single file's wire name, which maps to its local name.
    pub fn local<'a>(&'a self, rel: &'a RelPath) -> &'a RelPath {
        match &self.single {
            Some(s) => s.local_of(rel),
            None => rel,
        }
    }

    /// Where a session-relative path lies, for the writes that follow no
    /// symlink: below `base`, so the session root's own components are
    /// covered too.
    pub fn place(&self, rel: &RelPath) -> crate::fs::safe::Beneath {
        crate::fs::safe::Beneath::new(&self.base, self.key(rel))
    }

    /// The index key of a session-relative path.
    pub fn key(&self, rel: &RelPath) -> RelPath {
        self.scope.key(self.local(rel))
    }

    /// `--partial-dir` for a file writer, which works from `base` with index
    /// keys: the option is relative to the session root, so the root's path
    /// below `base` is put in front (nothing, when they are the same).
    pub(crate) fn partial_dir_from_base(&self) -> Option<crate::part_file::PartialDir> {
        let pd = self.opts.partial_dir.as_deref()?;
        let below = self.root.strip_prefix(&self.base).unwrap_or(Path::new(""));
        Some(crate::part_file::PartialDir {
            dir: if pd.is_absolute() {
                pd.to_path_buf()
            } else {
                below.join(pd)
            },
            skip: below.components().count(),
        })
    }

    /// An index key as a path below `base` (see [`Ctx::full_key`] for the
    /// single-file mapping): what the opens that follow no symlink take.
    pub(crate) fn local_key(&self, key: &RelPath) -> RelPath {
        match &self.single {
            Some(s) if *key == self.scope.key(&s.wire) => self.scope.key(&s.local),
            _ => key.clone(),
        }
    }

    /// Absolute path of an index key. A single file's key under its wire
    /// name maps to the key of its local name. Every caller today passes a
    /// key already built from the local name, so that mapping never fires;
    /// it is kept as a guard for a caller that passes the wire key.
    #[cfg(test)]
    pub(crate) fn full_key(&self, key: &RelPath) -> PathBuf {
        let key = &self.local_key(key);
        if key.as_bytes().is_empty() {
            self.base.clone()
        } else {
            self.base.join(key.to_os())
        }
    }

    pub fn index(&self) -> &IndexHandle {
        &self.scope.handle
    }

    pub fn files_hashed(&self) -> u64 {
        use std::sync::atomic::Ordering::Relaxed;
        self.hasher.stats().files_hashed.load(Relaxed)
            + self.forced.stats().files_hashed.load(Relaxed)
            + self.verify.stats().files_hashed.load(Relaxed)
    }

    /// Which metadata to apply for `e` on this side: what the options ask,
    /// of what the two sides can keep (see [`Families::preserve`]).
    pub(crate) fn apply_opts(&self, e: &FileEntry) -> ApplyOpts {
        let p = self.families.preserve(self.opts.preserve);
        let opts = ApplyOpts {
            perms: p.perms,
            times: p.times,
            owner: p.owner && self.privs.root,
            group: p.group && self.privs.can_chgrp(e.gid),
            local: self.families.local,
        };
        #[cfg(feature = "test-hooks")]
        if let Some(n) = &self.hooks.mode_or_owner_asks {
            if opts.perms || opts.owner || opts.group {
                n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
        }
        opts
    }
}

/// Ownership changes this process may make: any as root, otherwise only to
/// groups it belongs to (rsync applies owner only when privileged).
#[derive(Debug, Clone)]
pub(super) struct Privs {
    root: bool,
    groups: HashSet<u32>,
}

impl Privs {
    fn current() -> Privs {
        // Supplementary and effective, as `platform::groups` reads them.
        let groups: HashSet<u32> = crate::platform::groups().into_iter().collect();
        Privs {
            root: crate::platform::is_root(),
            groups,
        }
    }

    fn can_chgrp(&self, gid: u32) -> bool {
        self.root || self.groups.contains(&gid)
    }
}

/// Reads one raw frame body; the end of the stream is an error here, as a
/// reply is always expected.
pub(crate) async fn read_reply_body(recv: &mut RecvStream) -> io::Result<Vec<u8>> {
    read_body(recv)
        .await?
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "end of stream before reply"))
}

/// Reads the daemon's answer to `Hello` and reports it to `tap`. A
/// refusal (its `error`) is a [`SessionRefused`]; a reply that does not
/// decode, or holds nothing, is malformed. The wait ends after `timeout`
/// (`--idle-timeout`; none or zero: no limit).
/// How much longer than the client's own `direct_timeout` it waits for
/// the reply to a sync's Hello, for the daemon to decide and answer.
const HELLO_MARGIN: Duration = Duration::from_secs(5);

/// How long the client waits for the reply to a sync's Hello: `idle`
/// (`--idle-timeout`; none or zero: no limit), but never less than
/// `direct` (the client's own `direct_timeout`, unset: the built-in one)
/// and [`HELLO_MARGIN`]. A daemon that allows syncs only over a direct
/// path waits up to its `direct_timeout` before it answers, and a shorter
/// wait here would hide its reason behind a plain timeout. The client
/// cannot know the daemon's value; both sides have the same default.
pub fn hello_wait(idle: Option<Duration>, direct: Option<Duration>) -> Option<Duration> {
    let floor = direct.unwrap_or(crate::config::dial::DEFAULT_DIRECT_TIMEOUT) + HELLO_MARGIN;
    idle.filter(|t| !t.is_zero()).map(|t| t.max(floor))
}

pub async fn read_hello_reply(
    recv: &mut RecvStream,
    tap: &StreamTap,
    timeout: Option<Duration>,
) -> anyhow::Result<hello_reply::Reply> {
    let read = async {
        read_reply_body(recv)
            .await
            .map_err(|e| TransportError(format!("reading the reply to Hello: {e}")))
    };
    let body = match timeout.filter(|t| !t.is_zero()) {
        Some(t) => tokio::time::timeout(t, read)
            .await
            .map_err(|_| TransportError(format!("no reply to Hello within {} s", t.as_secs())))??,
        None => read.await?,
    };
    let Ok(reply) = HelloReply::decode(&body[..]) else {
        tap.reset("malformed reply to Hello");
        bail!("malformed reply to Hello");
    };
    tap.received(&reply, body.len());
    match reply.reply {
        Some(hello_reply::Reply::Error(e)) => Err(SessionRefused {
            code: e.code(),
            message: e.message,
        }
        .into()),
        Some(r) => Ok(r),
        None => bail!("malformed reply to Hello"),
    }
}

/// `irsync HOST:`: sends a `list_exports` hello and returns the daemon's
/// list (sorted by name). A refusal is a [`SessionRefused`].
pub async fn list_exports(conn: &Connection, hello: Hello) -> anyhow::Result<Vec<ExportEntry>> {
    let (mut send, mut recv) = conn
        .open_bi()
        .await
        .map_err(|e| TransportError(format!("opening control stream: {e}")))?;
    let tap = ConnTap::of(conn).stream(TapStream::Control, u64::from(send.id()));
    write_msg_tapped(&mut send, &hello, &tap)
        .await
        .map_err(|e| TransportError(format!("sending Hello: {e}")))?;
    send.finish()?;
    tap.finished();
    match read_hello_reply(&mut recv, &tap, None).await? {
        hello_reply::Reply::Exports(list) => Ok(list.exports),
        _ => bail!("the daemon's reply does not fit a listing"),
    }
}

/// `irsync pair --code`: sends a `pair` hello and returns what the daemon
/// made of it. A refusal is a [`SessionRefused`].
pub async fn pair(conn: &Connection, hello: Hello) -> anyhow::Result<irsync_proto::v1::Paired> {
    let (mut send, mut recv) = conn
        .open_bi()
        .await
        .map_err(|e| TransportError(format!("opening control stream: {e}")))?;
    let tap = ConnTap::of(conn).stream(TapStream::Control, u64::from(send.id()));
    write_msg_tapped(&mut send, &hello, &tap)
        .await
        .map_err(|e| TransportError(format!("sending Hello: {e}")))?;
    send.finish()?;
    tap.finished();
    match read_hello_reply(&mut recv, &tap, None).await? {
        hello_reply::Reply::Paired(p) => Ok(p),
        _ => bail!("the daemon's reply does not fit a pairing"),
    }
}

fn remote_location(daemon: EndpointId, req: &SyncRequest) -> Location {
    Location::Remote {
        host: daemon.to_string(),
        path: req.path.clone(),
        contents_only: req.contents_only,
    }
}

/// The client's [`SessionKey`] for a session with `daemon` described by
/// `hello` over `local` (canonicalizes the local path, so off the async threads).
pub(crate) async fn client_session_key(
    daemon: EndpointId,
    hello: &SyncHello,
    local: &LocalSide,
    opts: &SyncOptions,
) -> anyhow::Result<Vec<u8>> {
    let local_loc = Location::Local {
        path: local.root.clone(),
        contents_only: local.contents_only,
    };
    let remote_loc = remote_location(daemon, &hello.req);
    let (src, dst) = match hello.direction {
        Direction::ClientSends => (local_loc, remote_loc),
        Direction::DaemonSends => (remote_loc, local_loc),
    };
    let (o, single) = (opts.clone(), local.single.clone());
    Ok(tokio::task::spawn_blocking(move || {
        let key = SessionKey::new(daemon, &src, &dst, &o);
        match single {
            Some(name) => key.with_single(&name),
            None => key,
        }
        .into_bytes()
    })
    .await?)
}

/// This side's stored record of session `id`, if it is there and belongs to `key`.
async fn load_record(index: &IndexHandle, id: [u8; 16], key: &[u8]) -> Option<SessionRecord> {
    let index = index.clone();
    let row = blocking(move || {
        index
            .lock()
            .map_err(|_| io::Error::other("index poisoned"))?
            .load_session_by_id(&id)
            .map_err(io::Error::other)
    })
    .await;
    match row {
        Ok(Some(row)) if row.key == key => match SessionRecord::from_row(&row) {
            Ok(r) => Some(r),
            Err(e) => {
                tracing::warn!(error = %e, "stored session is unreadable; starting it over");
                None
            }
        },
        Ok(_) => None,
        Err(e) => {
            tracing::warn!(error = %e, "loading the stored session failed");
            None
        }
    }
}

/// Runs a whole session as the client over `conn`: sends `hello`, then plays
/// the sender role (a push) or the receiver role (a pull) on
/// `local`. The root and remote path must already follow rsync's
/// trailing-slash rule (see [`super::resolve_roots`]). A non-empty
/// `hello.req.session_id` asks the daemon to resume that session. The current
/// span stands for the session: it gets `session_id` and `resumed`.
pub async fn run_client(
    conn: Connection,
    hello: SyncHello,
    local: LocalSide,
    opts: &SyncOptions,
) -> anyhow::Result<Outcome> {
    let session = tracing::Span::current();
    run_client_inner(conn, hello, local, opts, &session, &mut Attempt::default()).await
}

/// What one connection of a client session achieved, known even when it failed.
#[derive(Debug, Default)]
pub(super) struct Attempt {
    /// The session id, once the daemon acknowledged it (so a failed run can be resumed).
    pub acked: Option<[u8; 16]>,
    /// Set once file data crossed or a file was acknowledged DONE.
    pub progress: Arc<AtomicBool>,
}

/// [`run_client`] in `session`, also reporting what the connection achieved
/// in `attempt`.
pub(super) async fn run_client_inner(
    conn: Connection,
    hello: SyncHello,
    local: LocalSide,
    opts: &SyncOptions,
    session: &tracing::Span,
    attempt: &mut Attempt,
) -> anyhow::Result<Outcome> {
    let mut hello = hello;
    let direction = hello.direction;
    check_options(direction, opts)?;
    if hello.req.single_file != local.single.is_some() {
        bail!("a single-file session needs both SyncRequest.single_file and the local file name");
    }
    set_sync_options(&mut hello.req, opts, &local.filters);
    #[cfg(feature = "test-hooks")]
    if let Some(tamper) = local.hooks.tamper_hello {
        tamper(&mut hello);
    }
    #[cfg(feature = "test-hooks")]
    if let Some(p) = local.hooks.local_family {
        hello.platform = family::wire(p);
    }
    // The daemon's `session` span joins this one's trace.
    (hello.traceparent, hello.tracestate) = telemetry::inject(session);
    let key = client_session_key(conn.remote_id(), &hello, &local, opts).await?;

    let sends = direction == Direction::ClientSends;
    let handshake = phase(
        PhaseKind::Handshake,
        Side::Client,
        role_of(Side::Client, direction),
        None,
    );
    let (mut send, mut recv) = conn
        .open_bi()
        .await
        .map_err(|e| TransportError(format!("opening control stream: {e}")))?;
    let conn_tap = ConnTap::of(&conn);
    let tap = conn_tap.stream(TapStream::Control, u64::from(send.id()));
    write_msg_tapped(&mut send, &hello.to_hello(), &tap)
        .await
        .map_err(|e| TransportError(format!("sending Hello: {e}")))?;
    let wait = hello_wait(opts.idle_timeout, opts.direct_timeout);
    let ack = match read_hello_reply(&mut recv, &tap, wait).await? {
        hello_reply::Reply::Ack(ack) => ack,
        _ => bail!("the daemon's reply does not fit a session"),
    };
    // This side is what its own Hello said it is, so the two cannot differ.
    let here = family::platform_of(hello.platform)
        .ok_or_else(|| anyhow::anyhow!("the Hello does not say what this side runs on"))?;
    let families = Families::from_wire(here, ack.platform())
        .map_err(|_| anyhow::anyhow!("the daemon did not say its platform"))?;
    let session_id: [u8; 16] = ack
        .session_id
        .as_slice()
        .try_into()
        .map_err(|_| anyhow::anyhow!("the daemon's HelloAck holds no session id"))?;
    conn_tap.set_session(&session_id);
    attempt.acked = Some(session_id);
    if let Some(probe) = ack
        .socket_buffers
        .as_ref()
        .and_then(crate::net::udp_buffers::BufferProbe::from_wire)
    {
        local.bus.emit(super::Event::SocketBuffers {
            server: true,
            probe,
        });
    }
    let single = client_single(direction, &local, &ack)?;
    let listing = listing_stream::open(&conn, &session_id)
        .await
        .map_err(|e| TransportError(format!("opening listing stream: {e}")))?;
    drop(handshake);
    session.record("session_id", control::hex(&session_id));
    session.record("resumed", ack.resumed);
    let peer_build = BuildInfo::from_wire(ack.build.as_ref());
    tracing::info!(
        session = %control::hex(&session_id),
        resumed = ack.resumed,
        ?direction,
        peer_version = %peer_build.version,
        peer_commit = %peer_build.commit,
        peer_dirty = %peer_build.dirty_label(),
        peer_date = %peer_build.date_label(),
        "session started"
    );
    let record = if ack.resumed {
        load_record(&local.index, session_id, &key).await
    } else {
        None
    };

    if !sends && !opts.dry_run {
        let root = local.root.clone();
        blocking(move || crate::platform::native_path(&root).and_then(std::fs::create_dir_all))
            .await
            .with_context(|| format!("creating {}", local.root.display()))?;
    }
    // On Windows only a local NTFS, ReFS, exFAT or FAT32 volume takes a
    // tree (a root still to be made, on a dry run, is judged where it would
    // be), and what it keeps is noted; Unix checks nothing.
    let families = families
        .on(crate::platform::check_root(&local.root)?)
        .with_modify_window(opts.modify_window);
    // Local work (hashing, writing, finalizing) bumps the same marker the
    // inactivity watchdog reads, as received and sent traffic does.
    let activity = local.hasher.activity().clone();
    let meter = Meter::new(
        Side::Client,
        if sends { Role::Sender } else { Role::Receiver },
        None,
        telemetry::enabled(),
    );
    let index = local.index.metered(meter.clone());
    // Every file this side actually reads is reported on the bus.
    let on_hash: HashProgress = {
        let bus = local.bus.clone();
        Arc::new(move |p, e| match e {
            HashEvent::Start { size } => bus.emit(super::Event::FileHashing(p.clone(), size)),
            HashEvent::Done => bus.emit(super::Event::FileHashed(p.clone())),
        })
    };
    // `-c`: no index row is trusted; every file this side lists or
    // compares is read.
    let main = if opts.checksum {
        Hasher::new(index.clone(), local.root.clone(), HASH_WORKERS).with_force(true)
    } else {
        // Shares the side's worker limit and counters across attempts.
        Hasher::clone(&local.hasher)
    };
    let (hasher, forced, verify) = hashers(
        main,
        &index,
        &local.root,
        &activity,
        &meter,
        Some(on_hash),
        &local.hooks,
    );
    let ctx = Ctx {
        conn,
        session_id,
        key,
        resumed: ack.resumed,
        record,
        owner: None,
        progress: attempt.progress.clone(),
        activity,
        meter,
        busy: Arc::default(),
        stream_bytes: Arc::default(),
        tally: Arc::default(),
        idle_timeout: opts.idle_timeout.filter(|t| !t.is_zero()),
        #[cfg(feature = "test-hooks")]
        fault: None,
        #[cfg(feature = "test-hooks")]
        rerequests: local.hooks.rerequests.clone(),
        base: local.root.clone(),
        volume_top: volume_top_of(&local.root),
        root: local.root,
        scope: IndexScope::new(index, RelPath::root()),
        hasher,
        forced,
        verify,
        cold: Arc::default(),
        filters: local.filters,
        single,
        opts: RoleOpts::client(opts),
        families,
        privs: Privs::current(),
        hooks: local.hooks,
        bus: local.bus,
    };
    run_role(
        Arc::new(ctx),
        (send, recv, tap),
        listing,
        sends,
        Side::Client,
    )
    .await
}

/// The client's view of a single-file session: its own file name, and the
/// name on the wire, which is always the receiver's. On a push the daemon
/// chose it (`HelloAck.single_name`); on a pull it is this side's.
fn client_single(
    direction: Direction,
    local: &LocalSide,
    ack: &HelloAck,
) -> anyhow::Result<Option<SingleFile>> {
    let Some(name) = &local.single else {
        return Ok(None);
    };
    let one = |n: &[u8]| -> anyhow::Result<RelPath> {
        match RelPath::new(n) {
            Ok(r) if is_one_component(n) => Ok(r),
            _ => bail!("invalid file name {}", crate::fs::paths::escape_path(n)),
        }
    };
    let local = one(name)?;
    let wire = match direction {
        Direction::ClientSends => {
            one(&ack.single_name).context("the daemon's name for the file")?
        }
        _ => local.clone(),
    };
    Ok(Some(SingleFile { wire, local }))
}

/// What [`prepare_root`] does with missing components of the session root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Missing {
    /// Sending: the root must exist.
    Refuse,
    /// Receiving: create them.
    Create,
    /// Receiving on a dry run: leave them missing (the receiver lists nothing).
    Allow,
}

/// Checks the session root below the export root: every existing component
/// must be a real directory (never a symlink, which could lead outside the
/// export); missing ones are handled as `missing` says.
///
/// Each component is opened from the one above it, without following a
/// symlink, and a missing one is made in that open directory. So a
/// directory swapped for a symlink while this runs is refused, and nothing
/// is made behind it.
///
/// Returns the session root and what the export root's volume keeps
/// ([`crate::platform::check_root_dir`]).
pub(crate) fn prepare_root(
    export_root: &Path,
    rel: &RelPath,
    missing: Missing,
) -> io::Result<(PathBuf, crate::platform::Volume)> {
    use crate::platform::{cause, Cause, Dir};
    let refused = |e: io::Error, p: &Path| -> io::Error {
        if matches!(cause(&e), Cause::LinkRefused | Cause::NotADirectory) {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{} is not a directory", p.display()),
            )
        } else {
            e
        }
    };
    let mut p = export_root.to_path_buf();
    let mut dir = match Dir::open_root_nofollow(export_root) {
        Ok(d) => d,
        Err(e) if cause(&e) == Cause::NotThere => {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "export root is missing",
            ))
        }
        Err(e) => return Err(refused(e, &p)),
    };
    // On Windows only a local NTFS, ReFS, exFAT or FAT32 volume takes a
    // tree, judged on the root just opened; Unix checks nothing.
    let volume = crate::platform::check_root_dir(&dir, export_root)?;
    for c in rel.components() {
        p.push(crate::platform::bytes_to_os(c)?);
        let next = match dir.open_dir(c) {
            Err(e) if cause(&e) == Cause::NotThere => match missing {
                Missing::Refuse => {
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        format!("{} does not exist", p.display()),
                    ))
                }
                Missing::Create => match dir.create_dir(c, 0o777) {
                    // Made by someone else meanwhile: fine, if it is a directory.
                    Ok(()) => dir.open_dir(c),
                    Err(e) if cause(&e) == Cause::AlreadyThere => dir.open_dir(c),
                    Err(e) => Err(e),
                },
                Missing::Allow => {
                    // Nothing below a missing component can exist. The
                    // rest is joined one name at a time, each checked
                    // again, so the system never reads a component as
                    // more than one name (on Unix the same bytes as one
                    // join of the whole path).
                    p = export_root.to_path_buf();
                    for c in rel.components() {
                        if let Some(why) =
                            crate::fs::names::refused(c, crate::platform::Platform::CURRENT)
                        {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidInput,
                                format!("{}: {why}", String::from_utf8_lossy(c)),
                            ));
                        }
                        p.push(crate::platform::bytes_to_os(c)?);
                    }
                    return Ok((p, volume));
                }
            },
            r => r,
        };
        dir = next.map_err(|e| refused(e, &p))?;
    }
    Ok((p, volume))
}

/// Serves one session on the daemon after `Hello` was validated: replies
/// Where a session lives on the daemon: the export's directory, its name
/// and the resolved path below it (the push basename already joined).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub root: PathBuf,
    pub export: String,
    pub rel: RelPath,
    /// The export's `fsync` setting: a push into it flushes every file,
    /// whatever the client asked for.
    pub fsync: bool,
    /// A single-file session: `rel` is the directory that holds the file,
    /// and this names the file in it.
    pub single: Option<SingleFile>,
}

/// `HelloAck` and plays the role opposite to the client's.
#[allow(clippy::too_many_arguments)]
pub async fn serve_daemon(
    conn: Connection,
    send: SendStream,
    recv: RecvStream,
    tap: StreamTap,
    place: Place,
    hello: SyncHello,
    index: IndexHandle,
    shared: DaemonSessions,
    local_id: &str,
) -> anyhow::Result<Outcome> {
    // A root span: the daemon's session never inherits an in-process parent
    // (in tests the client runs in the same process); it joins the client's
    // trace only through the context in `Hello`, when export is on.
    let span = session_span(
        Side::Daemon,
        hello.direction,
        conn.remote_id().fmt_short().to_string(),
        None,
        local_id,
    );
    if telemetry::exporting() {
        telemetry::set_parent(&span, &hello.traceparent, &hello.tracestate);
    }
    let _active = telemetry::hold("irsync_sessions_active", || {
        telemetry::labels(
            Side::Daemon,
            role_of(Side::Daemon, hello.direction),
            Some(&place.export),
        )
    });
    let (peer, limit) = (conn.remote_id(), shared.max_dormant_sessions.clone());
    let (stored, registry) = (index.clone(), shared.registry.clone());
    let res = serve_daemon_inner(conn, send, recv, tap, place, hello, index, shared, &span)
        .instrument(span.clone())
        .await;
    if let Ok(out) = &res {
        record_outcome(&span, out);
    }
    // The session has let go of its row by now: finished and deleted, or
    // left for a resume. Either way the key is held to its limit here.
    // Read now, not when the session began: a reload may have changed it.
    let limit = limit.load(std::sync::atomic::Ordering::Relaxed);
    if limit > 0 {
        drop_dormant_over(&stored, &registry, peer, limit as usize)
            .instrument(span)
            .await;
    }
    res
}

/// Deletes the oldest stored sessions of `peer` that no connection hosts,
/// until `limit` of them are left. A client that comes back for a deleted
/// one is told `BAD_SESSION` and plans afresh; its partial files stay for
/// that run, or for the garbage collection.
async fn drop_dormant_over(
    index: &IndexHandle,
    registry: &Arc<super::SessionRegistry>,
    peer: EndpointId,
    limit: usize,
) {
    let (index, registry) = (index.clone(), registry.clone());
    let dropped = blocking(move || {
        let mut ix = index
            .lock()
            .map_err(|_| io::Error::other("index poisoned"))?;
        // Read under the index lock, which a session takes to write its
        // row: a session that started since is in the set or has no row.
        let live = registry.live();
        ix.trim_sessions_of(peer.as_bytes(), &live, limit)
            .map_err(io::Error::other)
    })
    .await;
    match dropped {
        Ok(ids) => {
            for id in ids {
                tracing::info!(
                    dropped = %control::hex(&id),
                    peer = %peer.fmt_short(),
                    limit,
                    "dropped the key's oldest dormant session: it has more than the limit"
                );
            }
        }
        Err(e) => tracing::warn!(error = %e, "limiting the key's dormant sessions failed"),
    }
}

/// The `session` span of one session on one side: a root span, with the
/// end-of-session fields declared empty for [`record_outcome`]. `endpoint_id`
/// is recorded only when spans are exported: log lines carry the span's
/// fields, and the id would lengthen each of them.
pub(super) fn session_span(
    side: Side,
    direction: Direction,
    peer: String,
    source_index: Option<usize>,
    endpoint_id: &str,
) -> tracing::Span {
    let span = tracing::info_span!(
        parent: None,
        "session",
        session_id = tracing::field::Empty,
        direction = ?direction,
        side = side.label(),
        role = role_of(side, direction).label(),
        endpoint_id = tracing::field::Empty,
        peer = %peer,
        resumed = tracing::field::Empty,
        source_index = tracing::field::Empty,
        rtt_max_ms = tracing::field::Empty,
        cwnd = tracing::field::Empty,
        lost_packets = tracing::field::Empty,
        reconnects = tracing::field::Empty,
    );
    // Which source of its command line a client's session is; a daemon
    // cannot know.
    if let Some(i) = source_index {
        span.record("source_index", i);
    }
    if crate::telemetry::exporting() {
        span.record("endpoint_id", endpoint_id);
    }
    span
}

/// The role `side` plays in a session of `direction`.
pub(super) fn role_of(side: Side, direction: Direction) -> Role {
    let client_sends = direction == Direction::ClientSends;
    if client_sends == (side == Side::Client) {
        Role::Sender
    } else {
        Role::Receiver
    }
}

/// Records the fields a session knows only at its end.
pub(super) fn record_outcome(span: &tracing::Span, out: &Outcome) {
    record_net(span, &out.usage.net);
    span.record("reconnects", u64::from(out.reconnects));
}

/// Records a connection's network figures on the `session` span; a failed
/// session gets them from its last connection.
fn record_net(span: &tracing::Span, net: &crate::telemetry::meter::NetUsage) {
    span.record("rtt_max_ms", net.rtt_max.as_millis() as u64);
    span.record("cwnd", net.cwnd);
    span.record("lost_packets", net.lost_packets);
}

/// The three hashers a role uses, built alike on both sides: `main`, as
/// the caller prepared it (forced or not, shared or new); `forced` (one
/// worker, always re-reads, for a file that changed); and `verify`
/// (`--paranoid`'s second hash, always re-reads, with workers of its own,
/// so the checks neither queue behind nor hold up retries on `forced`).
/// `progress` hears of every file `main` and `forced` read.
#[cfg_attr(not(feature = "test-hooks"), allow(unused_variables))]
fn hashers(
    main: Hasher,
    index: &IndexHandle,
    root: &Path,
    activity: &Arc<AtomicU64>,
    meter: &Arc<Meter>,
    progress: Option<HashProgress>,
    hooks: &SideHooks,
) -> (Arc<Hasher>, Arc<Hasher>, Arc<Hasher>) {
    let fresh = |workers| Hasher::new(index.clone(), root.to_path_buf(), workers).with_force(true);
    let finish = |h: Hasher, progress: Option<&HashProgress>| {
        let h = h.with_activity(activity.clone()).with_meter(meter.clone());
        let h = match progress {
            Some(p) => h.with_progress(p.clone()),
            None => h,
        };
        #[cfg(feature = "test-hooks")]
        let h = if hooks.no_change_checks {
            h.without_change_check()
        } else {
            h
        };
        #[cfg(feature = "test-hooks")]
        let h = match &hooks.during_hash {
            Some(k) => h.with_hash_hook(k.clone()),
            None => h,
        };
        Arc::new(h)
    };
    (
        finish(main, progress.as_ref()),
        finish(fresh(1), progress.as_ref()),
        finish(fresh(HASH_WORKERS), None),
    )
}

/// The body of [`serve_daemon`]; `session` is its `session` span: the
/// handshake ([`accept_session`]), the role's context ([`daemon_ctx`]),
/// then the role.
#[allow(clippy::too_many_arguments)]
async fn serve_daemon_inner(
    conn: Connection,
    mut send: SendStream,
    mut recv: RecvStream,
    tap: StreamTap,
    place: Place,
    hello: SyncHello,
    index: IndexHandle,
    shared: DaemonSessions,
    session: &tracing::Span,
) -> anyhow::Result<Outcome> {
    let (granted, _claim, listing) = accept_session(
        &conn, &mut send, &mut recv, &tap, &place, &hello, &index, &shared, session,
    )
    .await?;
    let sends = hello.direction == Direction::DaemonSends;
    let ctx = daemon_ctx(conn, place, &hello.req, sends, index, &shared, granted);
    run_role(
        Arc::new(ctx),
        (send, recv, tap),
        listing,
        sends,
        Side::Daemon,
    )
    .await
}

/// The session a daemon's handshake settled on.
struct Granted {
    /// The session root, checked below the export root.
    root: PathBuf,
    session_id: [u8; 16],
    key: Vec<u8>,
    /// The stored record of a resumed session.
    record: Option<SessionRecord>,
    resumed: bool,
    /// What each side runs on.
    families: Families,
}

/// The daemon's handshake: checks the request and the session root, claims
/// a new session or the stored one the client resumes, answers `HelloAck`
/// and accepts the listing stream. A request it cannot serve is refused
/// (see [`refuse`]). The claim is to be held while the session runs.
#[allow(clippy::too_many_arguments)]
#[cfg_attr(not(feature = "test-hooks"), allow(unused_variables))]
async fn accept_session(
    conn: &Connection,
    send: &mut SendStream,
    recv: &mut RecvStream,
    tap: &StreamTap,
    place: &Place,
    hello: &SyncHello,
    index: &IndexHandle,
    shared: &DaemonSessions,
    session: &tracing::Span,
) -> anyhow::Result<(Granted, SessionClaim, (SendStream, RecvStream, StreamTap))> {
    let Place {
        root: export_root,
        export: export_name,
        rel,
        single,
        ..
    } = place;
    let handshake = phase(
        PhaseKind::Handshake,
        Side::Daemon,
        role_of(Side::Daemon, hello.direction),
        Some(export_name),
    );
    // What this side runs on (a test may make it act as the other kind).
    #[cfg(feature = "test-hooks")]
    let here = shared
        .daemon_hooks
        .lock()
        .unwrap()
        .local_family
        .unwrap_or(Platform::CURRENT);
    #[cfg(not(feature = "test-hooks"))]
    let here = Platform::CURRENT;
    let Ok(families) = Families::from_wire(here, hello.platform) else {
        let msg = family::CLIENT_PLATFORM_UNSAID.to_string();
        return refuse(conn, send, tap, Code::BadRequest, msg).await;
    };
    let (direction, req) = (hello.direction, &hello.req);
    // The daemon sends when the client receives.
    let sends = direction == Direction::DaemonSends;
    let missing = match (sends, req.dry_run) {
        (true, _) => Missing::Refuse,
        (false, false) => Missing::Create,
        (false, true) => Missing::Allow,
    };
    // A partial dir from the client names a place on this side: only a
    // canonical relative path, kept inside the destination, is acceptable.
    // On Unix `peer_path` is `RelPath::new`; on Windows it also refuses a
    // component Windows would read as more than a name (`..\x`, `C:\x`).
    if !sends
        && !req.partial_dir.is_empty()
        && crate::fs::names::peer_path(&req.partial_dir).is_err()
    {
        let msg = format!(
            "bad partial-dir {:?}: must be a relative path inside the destination",
            String::from_utf8_lossy(&req.partial_dir)
        );
        return refuse(conn, send, tap, Code::BadPath, msg).await;
    }
    // The rules come from the peer: checked before they are compiled, so
    // their size is bounded by more than the frame.
    if let Err(msg) = crate::filter::check_limits(req.filters.iter().map(|r| &r.pattern[..])) {
        return refuse(conn, send, tap, Code::BadRequest, msg).await;
    }
    let prepared = {
        let (m, r) = (export_root.clone(), rel.clone());
        blocking(move || prepare_root(&m, &r, missing)).await
    };
    let (root, families) = match prepared {
        // `--modify-window` is the receiver's, as the other receiver-side
        // options are.
        Ok((r, volume)) => (
            r,
            families
                .on(volume)
                .with_modify_window(if sends { 0 } else { req.modify_window }),
        ),
        Err(e) => {
            let msg = format!("bad session path: {e}");
            return refuse(conn, send, tap, Code::BadPath, msg).await;
        }
    };
    let remote = conn.remote_id();
    let key = SessionKey::for_daemon(remote, export_name, rel, hello, single.as_ref()).into_bytes();
    let (session_id, record, claim) = if req.session_id.is_empty() {
        let mut id = [0u8; 16];
        getrandom::fill(&mut id).expect("the system's random source");
        let claim = shared.registry.claim(id, conn).await?;
        // Stored before the client learns the id, so the client can resume
        // it however soon the connection is lost: the role stores it again,
        // but a slow daemon may not get there before the client's next
        // connection asks for it (#423).
        store_new_session(index, id, &key, remote).await;
        (id, None, claim)
    } else {
        // Only the key that created a session may resume it, and only for
        // the same export, path and direction.
        let owned = |rec: &SessionRecord| rec.plan.owner == remote.as_bytes();
        let id = <[u8; 16]>::try_from(req.session_id.as_slice()).ok();
        let found = match id {
            Some(id) => load_record(index, id, &key).await.filter(owned),
            None => None,
        };
        let Some(id) = id.filter(|_| found.is_some()) else {
            let msg = "unknown session".to_string();
            return refuse(conn, send, tap, Code::BadSession, msg).await;
        };
        // Stop an older connection still hosting it, then reload what it saved.
        let claim = shared.registry.claim(id, conn).await?;
        let Some(rec) = load_record(index, id, &key).await.filter(owned) else {
            let msg = "session finished".to_string();
            return refuse(conn, send, tap, Code::BadSession, msg).await;
        };
        (id, Some(rec), claim)
    };
    let resumed = record.is_some();
    ConnTap::of(conn).set_session(&session_id);
    write_msg_tapped(
        send,
        &HelloReply {
            reply: Some(hello_reply::Reply::Ack(HelloAck {
                session_id: session_id.to_vec(),
                resumed,
                build: Some(BuildInfo::current().to_wire()),
                single_name: single
                    .as_ref()
                    .map(|s| s.wire.as_bytes().to_vec())
                    .unwrap_or_default(),
                platform: family::wire(families.local) as i32,
                socket_buffers: shared.socket_buffers.as_ref().map(|p| p.to_wire()),
            })),
        },
        tap,
    )
    .await?;
    drop(handshake);
    session.record("session_id", control::hex(&session_id));
    session.record("resumed", resumed);
    #[cfg(feature = "test-hooks")]
    if shared.fault.as_ref().is_some_and(|f| f.drops_after_ack()) {
        // The client has the `HelloAck` once anything comes from it: a
        // control frame, or its listing stream, all a resumed sender sends
        // before the receiver's first frame.
        let mut byte = [0u8; 1];
        let _ = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::select! {
                _ = tokio::io::AsyncReadExt::read(recv, &mut byte) => {}
                _ = conn.accept_bi() => {}
            }
        })
        .await;
        tracing::warn!("fault injection: dropping the connection after HelloAck");
        conn.close(99u32.into(), b"fault");
        bail!("fault injection");
    }
    #[cfg(feature = "test-hooks")]
    if shared.fault.as_ref().is_some_and(|f| f.take_stall()) {
        tracing::warn!("fault injection: stalling after HelloAck");
        conn.closed().await;
        bail!("fault injection: stalled");
    }
    #[cfg(feature = "test-hooks")]
    if shared.fault.as_ref().is_some_and(|f| f.take_pause()) {
        tracing::warn!("fault injection: pausing after HelloAck until the connection is lost");
        let _ = tokio::time::timeout(Duration::from_secs(5), conn.closed()).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let listing = match tokio::time::timeout(
        HELLO_TIMEOUT,
        listing_stream::accept(conn, &session_id),
    )
    .await
    {
        Ok(Ok(l)) => l,
        Ok(Err(e)) => {
            conn.close(2u32.into(), b"rejected");
            return Err(e);
        }
        // The session is acknowledged and stored: a link too slow for
        // the stream is a lost connection, which the client redials and
        // resumes (code 0 is not final for it), not a refusal (#809).
        Err(_) => {
            conn.close(0u32.into(), b"no listing stream");
            bail!("timed out waiting for the listing stream");
        }
    };
    let peer_build = BuildInfo::from_wire(hello.build.as_ref());
    tracing::info!(
        session = %control::hex(&session_id),
        peer = %remote.fmt_short(),
        export = %export_name,
        path = ?rel,
        ?direction,
        resumed,
        peer_version = %peer_build.version,
        peer_commit = %peer_build.commit,
        peer_dirty = %peer_build.dirty_label(),
        peer_date = %peer_build.date_label(),
        "session started"
    );
    let granted = Granted {
        root,
        session_id,
        key,
        record,
        resumed,
        families,
    };
    Ok((granted, claim, listing))
}

/// Stores the empty record of a session the daemon is about to
/// acknowledge (see [`accept_session`]). A failure is logged: the session
/// still runs, and only a resume of it before its role saves it would fail.
async fn store_new_session(index: &IndexHandle, id: [u8; 16], key: &[u8], owner: EndpointId) {
    let now = crate::index::now_secs();
    let row = SessionRecord {
        id,
        key: key.to_vec(),
        plan: irsync_proto::index::v1::SessionPlan {
            owner: owner.as_bytes().to_vec(),
            ..Default::default()
        },
        progress: Default::default(),
        created_at: now,
        updated_at: now,
    }
    .to_row();
    let index = index.clone();
    let saved = blocking(move || {
        index
            .lock()
            .map_err(|_| io::Error::other("index poisoned"))?
            .save_session(&row)
            .map_err(io::Error::other)
    })
    .await;
    match saved {
        Ok(Some(evicted)) => {
            tracing::info!(evicted = ?control::hex(&evicted), "replaced older session with the same key");
        }
        Ok(None) => {}
        Err(e) => tracing::warn!(error = %e, "storing the new session failed"),
    }
}

/// The role's context for a daemon session: its hashers, its options from
/// the client's request and the export, and its hooks.
fn daemon_ctx(
    conn: Connection,
    place: Place,
    req: &SyncRequest,
    sends: bool,
    index: IndexHandle,
    shared: &DaemonSessions,
    granted: Granted,
) -> Ctx {
    let Place {
        root: export_root,
        export: export_name,
        rel,
        fsync: export_fsync,
        single,
    } = place;
    let Granted {
        root,
        session_id,
        key,
        record,
        resumed,
        families,
    } = granted;
    let remote = conn.remote_id();
    // The export's index is opened for the export root: hash and key paths
    // from there, so rows stay export-relative whatever the session path.
    // Local work (hashing, writing, finalizing) bumps the same marker the
    // inactivity watchdog reads, as received and sent traffic does.
    let activity = Arc::new(AtomicU64::new(0));
    let meter = Meter::new(
        Side::Daemon,
        if sends { Role::Sender } else { Role::Receiver },
        Some(&export_name),
        telemetry::enabled(),
    );
    let index = index.metered(meter.clone());
    #[cfg(feature = "test-hooks")]
    let hooks = {
        let mut h = shared.daemon_hooks.lock().unwrap().clone();
        h.events = Some(shared.events.clone());
        h.slow_finalize = *shared.slow_finalize.lock().unwrap();
        h
    };
    #[cfg(not(feature = "test-hooks"))]
    let hooks = SideHooks::default();
    // `-c` applies to both sides: the daemon reads every file it lists
    // or compares, whichever way the data flows.
    let main =
        Hasher::new(index.clone(), export_root.clone(), HASH_WORKERS).with_force(req.checksum);
    let (hasher, forced, verify) =
        hashers(main, &index, &export_root, &activity, &meter, None, &hooks);
    Ctx {
        conn,
        session_id,
        key,
        resumed,
        record,
        owner: Some(remote),
        progress: Arc::default(),
        activity,
        meter,
        busy: Arc::new(super::Busy {
            udp: shared.socket_buffers.and_then(|probe| {
                crate::net::udp_watch::UdpWatch::start(shared.udp_addrs.clone(), probe, None)
            }),
            ..super::Busy::default()
        }),
        stream_bytes: Arc::default(),
        tally: Arc::default(),
        idle_timeout: Some(shared.idle_timeout.unwrap_or(DAEMON_IDLE_TIMEOUT))
            .filter(|t| !t.is_zero()),
        #[cfg(feature = "test-hooks")]
        fault: shared.fault.clone(),
        #[cfg(feature = "test-hooks")]
        rerequests: Some(shared.rerequests.clone()),
        volume_top: volume_top_of(&root),
        root,
        base: export_root,
        scope: IndexScope::new(index, rel),
        hasher,
        forced,
        verify,
        cold: Arc::default(),
        // The client's rules: a sending daemon walks with them, a receiving
        // one protects what they exclude from deletion.
        filters: Arc::new(FilterSet::new(
            req.filters
                .iter()
                .map(|r| crate::filter::Rule::from_parts(r.include, &r.pattern))
                .collect(),
        )),
        families,
        opts: {
            let mut o = RoleOpts::daemon(req, !sends);
            o.fsync |= export_fsync && !sends;
            if single.is_some() {
                o = o.without_deletion();
            }
            #[cfg(feature = "test-hooks")]
            if let Some(p) = std::num::NonZeroUsize::new(
                shared
                    .sender_parallel
                    .load(std::sync::atomic::Ordering::SeqCst),
            ) {
                o.parallel = p.get();
            }
            o
        },
        single,
        privs: Privs::current(),
        hooks,
        bus: super::EventBus::default(),
    }
}

/// Answers `Hello` with an `Error`, waits (bounded) until the client has it,
/// and closes the connection.
async fn refuse<T>(
    conn: &Connection,
    send: &mut SendStream,
    tap: &StreamTap,
    code: Code,
    msg: String,
) -> anyhow::Result<T> {
    tracing::info!(peer = %conn.remote_id().fmt_short(), ?code, %msg, "refusing session");
    let refusal = HelloReply {
        reply: Some(hello_reply::Reply::Error(Error {
            code: code as i32,
            message: msg.clone(),
        })),
    };
    write_msg_tapped(send, &refusal, tap).await?;
    crate::net::finish_answer(conn, send, tap, 2, b"rejected").await?;
    bail!(msg);
}

/// Wires the control and listing streams to the chosen role and reports a
/// fatal error to the peer before giving up.
pub(super) async fn run_role(
    ctx: Arc<Ctx>,
    control: (SendStream, RecvStream, StreamTap),
    listing: (SendStream, RecvStream, StreamTap),
    sends: bool,
    side: Side,
) -> anyhow::Result<Outcome> {
    if sends {
        drive_role::<SenderFrame, ReceiverFrame, _, _>(
            ctx,
            control,
            listing,
            true,
            side,
            |ctx, out, listing_out, ev_tx, ev_rx, peer_ev_rx, _peer_listing| {
                sender::run(ctx, out, listing_out, ev_tx, ev_rx, peer_ev_rx)
            },
        )
        .await
    } else {
        drive_role::<ReceiverFrame, SenderFrame, _, _>(
            ctx,
            control,
            listing,
            false,
            side,
            receiver::run,
        )
        .await
    }
}

/// [`run_role`] for a role that writes `F` frames and reads the peer's `P`
/// frames, and runs as `run`.
async fn drive_role<F, P, R, Fut>(
    ctx: Arc<Ctx>,
    control: (SendStream, RecvStream, StreamTap),
    listing: (SendStream, RecvStream, StreamTap),
    sends: bool,
    side: Side,
    run: R,
) -> anyhow::Result<Outcome>
where
    F: control::CtrlFrame + crate::net::tap::WireMsg,
    P: control::CtrlFrame + crate::net::tap::WireMsg,
    R: FnOnce(
        Arc<Ctx>,
        control::Out<F, P::Msg>,
        listing_stream::ListingOut,
        mpsc::UnboundedSender<Ev<P::Msg>>,
        Events<P::Msg>,
        PeerEvents<P::Msg>,
        mpsc::Receiver<control::Listed>,
    ) -> Fut,
    Fut: std::future::Future<Output = anyhow::Result<Outcome>>,
{
    // Deadlock invariant: a task that drains a bounded queue fed from the
    // network never waits on anything that needs the peer to make progress
    // on the same stream, and no main loop awaits a bounded send toward the
    // network or into a queue it drains. The planner drains the peer's
    // listing (bounded, fed from the listing stream) and waits only on
    // in-flight slots and the `--delete-before` reply, which the main loop
    // releases from control-stream frames; the sender drains the
    // receiver's listing in full, so the receiver's walk never waits on the
    // sender's main loop beyond the two signals its listing reader posts.
    // Both readers post peer events into a queue (bounded, fed from the
    // control and listing streams) that only the main loop drains, and the
    // main loop never awaits anything that needs a reader to move: a full
    // queue stalls only the readers' streams. Completions of this side's own
    // tasks stay unbounded, and the main loop takes them first (freed
    // capacity is seen before new peer work). That orders nothing across
    // the two channels: a completion whose send has returned can still be
    // hidden behind another producer's slot that is being written. So a
    // request the peer answers on the control stream goes out only after
    // the main loop has registered it (it sends the request itself), never
    // from a task whose registration travels as a completion. Once the role
    // has ended the queue is gone, and a reader
    // still holding its stream (see the failure path below) drops what it
    // reads instead of waiting. The control writer's queue is bounded by
    // bytes only for paced frames (`Out::send_paced`), which only spawned
    // tasks send (the planner's `Itemized`, `offer_bases`), never while
    // holding a lock a main loop awaits; the writer always makes progress,
    // since the peer's control reader drains into a main loop that never
    // waits on us. What main loops queue is bounded by the protocol, as
    // long as the peer reads; one that does not, while it frees slots or
    // room so that we keep replying, fails the session once the writer's
    // whole backlog passes `limits::out_ceiling` (twice the honest most).
    // Chunk lists wait for room the receiver grants
    // (`ListRoom`) in the sender's `ListCredit`, never in a task or the
    // writer: the main loop queues them, and sends those that fit with
    // `Out::send` (the room bounds them). The receiver grants room from its
    // main loop, also without waiting, as files leave it, and a retried
    // file's old list is dropped at once (`WithdrawChunkList`), so the room
    // a waiting list needs is always freed by files that can progress.
    let (ev_tx, ev_rx) = mpsc::unbounded_channel();
    let (peer_ev_tx, peer_ev_rx) = control::PeerTx::channel(&ctx.hooks);
    let (send, recv, control_tap) = control;
    // The stream tasks run in the session span only while the session
    // does: a failed session leaves them draining (see `span_scope`).
    let scope = SpanScope::current();
    let _end_scope = EndScope(scope.clone());
    let (out, mut writer) = control::spawn_writer(
        send,
        ev_tx.clone(),
        ctx.stream_bytes.clone(),
        &ctx.hooks,
        out_ceiling(&ctx.hooks, sends),
        control_tap.clone(),
        &scope,
    );
    let (listing_send, listing_recv, listing_tap) = listing;
    // The gate holds back an empty listing half until the role has ended
    // (see `spawn_listing_writer`).
    let (listing_out, listing_gate, listing_writer) = listing_stream::spawn_listing_writer(
        listing_send,
        ev_tx.clone(),
        ctx.stream_bytes.clone(),
        &ctx.hooks,
        listing_tap.clone(),
        &scope,
    );
    let scan = Arc::new(listing_stream::PeerScan::default());
    let (peer_tx, peer_rx) = mpsc::channel(LISTING_QUEUE);
    let listing_reader = listing_stream::spawn_listing_reader(
        listing_recv,
        if sends {
            ListingSink::Drain
        } else {
            ListingSink::Planner(peer_tx)
        },
        (!sends && !ctx.opts.numeric_ids).then(crate::fs::ids::IdMap::new),
        peer_ev_tx.clone(),
        ctx.stream_bytes.clone(),
        &ctx.hooks,
        ctx.bus.clone(),
        ctx.activity.clone(),
        scan.clone(),
        listing_tap,
        &scope,
    );
    let reader = control::spawn_reader::<P>(
        recv,
        peer_ev_tx,
        ctx.stream_bytes.clone(),
        ctx.bus.clone(),
        ctx.activity.clone(),
        ctx.progress.clone(),
        scan,
        ctx.tally.clone(),
        control_tap,
        &scope,
    );
    let idle = Arc::new(AtomicBool::new(false));
    // Spawned tasks do not inherit the span: their events belong to the session.
    let session = tracing::Span::current();
    let watchdog = ctx.idle_timeout.map(|t| {
        tokio::spawn(watch_idle(ctx.clone(), t, idle.clone()).instrument(session.clone()))
    });
    let heartbeat = tokio::spawn(
        heartbeat(ctx.activity.clone(), ctx.busy.clone(), out.clone()).instrument(session.clone()),
    );
    let sampler = crate::telemetry::enabled()
        .then(|| crate::telemetry::sampler::spawn(&ctx.meter, ctx.conn.clone()));
    let res = run(
        ctx.clone(),
        out.clone(),
        listing_out,
        ev_tx,
        ev_rx,
        peer_ev_rx,
        peer_rx,
    )
    .await;
    stop(heartbeat).await;
    if let Some(w) = watchdog {
        stop(w).await;
    }
    // The role failed because the watchdog closed the connection: a
    // transport failure (the client reconnects and resumes).
    let res = match res {
        Err(e) if idle.load(Ordering::SeqCst) => {
            let secs = ctx.idle_timeout.unwrap_or_default().as_secs();
            Err(anyhow::Error::new(TransportError(format!(
                "no activity for {secs} s: {e:#}"
            ))))
        }
        r => r,
    };
    // What the session queued for the index is written before it ends.
    let index = ctx.index().clone();
    let _ = blocking(move || {
        index.flush();
        Ok(())
    })
    .await;
    ctx.meter.finish();
    let sampled = sampler.map(|s| s.stop());
    let counted = counted_before(ctx.record.as_ref());
    let now = session_counts(&ctx.busy.counts, &ctx.tally, counted);
    if let Some(mark) = record_session(&ctx.meter, &ctx.tally, now, counted, res.as_ref().ok()) {
        store_counted(ctx.index(), ctx.session_id, mark).await;
    }
    match res {
        Ok(mut o) => {
            drop(listing_gate);
            o.usage = ctx.meter.usage();
            if let Some((process, net)) = sampled {
                o.usage.process = process;
                o.usage.net = net;
            }
            // Our last frames, and on the daemon then the client's close:
            // closing now could cut it off from what it has not read yet
            // (the readers stay, so it can still end its side). The waits
            // are bounded by progress (see `await_end`): a peer that stops
            // reading while the writer still holds more than the stream
            // window takes would otherwise hold the session forever, the
            // watchdog being gone.
            // Given up on, the writer may still run, or have ended (a
            // daemon gives up on the client's close too): only a running
            // one is stopped, the other already awaited.
            if !await_end(&ctx, &mut writer, side == Side::Daemon).await && !writer.is_finished() {
                stop(writer).await;
            }
            // The daemon kept the finished session (see `Persister::finish`):
            // it goes once the client has read `SessionDone` (or sent it).
            // A client ends its control stream only then, and QUIC sends
            // that end again when it is lost. The close is one packet, sent
            // once: without it the connection ends as a reset (#1219).
            // Otherwise the session stays for the client to resume, or for
            // the dormant sessions' trim.
            let mut reader = reader;
            if side == Side::Daemon {
                let close = ctx.conn.close_reason();
                let ended = tokio::time::timeout(READER_END, &mut reader).await;
                let ended = matches!(ended, Ok(Ok(true)));
                if ended || closed_done(close.as_ref()) {
                    let removed =
                        control::forget_session(ctx.index().clone(), ctx.session_id).await;
                    if let Err(e) = removed {
                        ctx.hooks
                            .kept(|| format!("removing the record failed: {e}"));
                    }
                } else {
                    // How the connection ended says which it was: lost, not
                    // closed yet (`None`), or closed for another reason.
                    tracing::info!(
                        ?close,
                        "the client did not end the session after SessionDone; keeping it for a resume"
                    );
                    ctx.hooks
                        .kept(|| format!("the connection ended with {close:?}"));
                }
            }
            // On the daemon it may have ended, already awaited.
            if !reader.is_finished() {
                stop(reader).await;
            }
            // The sender's listing ended before the receiver could finish;
            // the receiver's last listing frames may still be on their way
            // (the sender, done, drops them).
            stop(listing_reader).await;
            stop(listing_writer).await;
            tracing::info!(
                files = o.files_transferred,
                bytes = o.bytes_transferred,
                errors = o.errors.len(),
                "session finished"
            );
            Ok(o)
        }
        Err(e) => {
            if let Some((_, net)) = &sampled {
                record_net(&session, net);
            }
            tracing::warn!(error = %format!("{e:#}"), "session failed");
            // A stream failed, or the connection is gone: not an answer the
            // peer must take as final, as it takes an `Error`. Closing the
            // connection with code 0, which neither side takes as final,
            // lets a client redial and resume (#820).
            if e.chain().any(|c| c.is::<TransportError>()) {
                ctx.conn.close(0u32.into(), b"stream failed");
                stop(writer).await;
                stop(reader).await;
                stop(listing_reader).await;
                stop(listing_writer).await;
                drop(listing_gate);
                return Err(e);
            }
            // The peer's own `Error` ended the session: it has given up, and
            // the protocol has no answer to an `Error` (#877).
            if !e.chain().any(|c| c.is::<PeerError>()) {
                out.send(F::error(Error {
                    code: Code::Internal as i32,
                    message: format!("{e:#}"),
                }));
            }
            out.finish();
            // Aborted, not detached, on expiry: a peer that does not read
            // would otherwise keep the writer, its backlog and the
            // connection alive.
            let abort = writer.abort_handle();
            if tokio::time::timeout(std::time::Duration::from_secs(5), writer)
                .await
                .is_err()
            {
                abort.abort();
            }
            // Ending our listing half short, or stopping one of the peer's
            // halves, fails the peer with a transport error, which could
            // overtake our `Error` and make it retry a session that cannot
            // succeed. Leave the streams open until the connection closes
            // (the peer acted on the `Error`), within a bound.
            let conn = ctx.conn.clone();
            tokio::spawn(async move {
                let _ = tokio::time::timeout(control::DRAIN_TIMEOUT, conn.closed()).await;
                reader.abort();
                listing_reader.abort();
                listing_writer.abort();
                drop(listing_gate);
            });
            Err(e)
        }
    }
}

/// Aborts `task` and waits until it has ended. An aborted task is dropped a
/// moment later, on whichever worker thread gets to it, and with it its
/// copy of the session span, which closes only then: a session that
/// returned before would leave its span open past its end, missing from
/// `/debug/timing` while the debug port waits (#638).
async fn stop<T>(task: tokio::task::JoinHandle<T>) {
    task.abort();
    let _ = task.await;
}

/// How long a client may take to open the listing stream after
/// `HelloAck`, and at least how long the daemon waits for `Hello` (see
/// [`hello_timeout`]).
pub const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

/// How long the daemon waits for a connection's `Hello`. A client whose
/// relay is guarded (`relay = "connect"`, the default) waits for a direct
/// path before it sends `Hello`, up to its `direct_timeout` (#808). The
/// daemon cannot know the client's value: it allows the built-in one, or
/// its own (`direct`, when its relay is guarded) if that is longer, plus
/// [`HELLO_MARGIN`], as [`hello_wait`] does the other way round.
pub fn hello_timeout(direct: Option<Duration>) -> Duration {
    let direct = direct.map_or(crate::config::dial::DEFAULT_DIRECT_TIMEOUT, |d| {
        d.max(crate::config::dial::DEFAULT_DIRECT_TIMEOUT)
    });
    HELLO_TIMEOUT.max(direct + HELLO_MARGIN)
}

/// How long a side waits at a session's end for its writer (and the daemon
/// for the client to close) while nothing moves on the connection (see
/// [`await_end`]).
const CLOSE_QUIET: Duration = Duration::from_secs(30);

/// How long a daemon waits at a session's end for its control reader, the
/// connection closed or given up on by then: the reader only has to take in
/// what had already arrived.
const READER_END: Duration = Duration::from_secs(1);

/// At a session's end: waits for the control writer to write what it
/// holds, then, on the daemon (`for_close`), for the client to close the
/// connection; false if it gave up first (the writer still runs then).
/// Until the client closes it may still be reading what we sent: up to a
/// stream window, besides the frames its own queue holds, which on a slow
/// link or with a slow client takes a while, and a connection we close is
/// lost to it with all it has not read. So the wait is bounded by
/// progress, not by a fixed time: it ends after [`CLOSE_QUIET`] in which we
/// sent no stream data and the peer granted no flow-control credit (it
/// reads nothing, or has everything and is done with it), and at the
/// latest after the session's idle timeout. Credit grants stop once our
/// streams have ended (the peer knows their size), so the quiet time also
/// covers a client reading the rest of what it holds.
///
/// The client closes the connection itself once this returns, so it waits
/// only for its writer: a daemon that stops reading would otherwise keep a
/// finished session from returning.
///
/// With the idle timeout off (`idle_timeout = 0`) there is no latest: a
/// peer that keeps something moving holds the session open as long as it
/// likes (the quiet time still ends a wait in which nothing moves).
/// Whether the peer closed `conn` as a client does once its run is done
/// (code 0, `done`): not lost, and not a close for a redial (code 0 for a
/// path that moved onto n0's relay).
fn closed_done(close: Option<&iroh::endpoint::ConnectionError>) -> bool {
    matches!(
        close,
        Some(iroh::endpoint::ConnectionError::ApplicationClosed(c))
            if c.error_code == 0u32.into() && &c.reason[..] == b"done"
    )
}

async fn await_end(ctx: &Ctx, writer: &mut tokio::task::JoinHandle<()>, for_close: bool) -> bool {
    #[cfg(feature = "test-hooks")]
    let quiet = ctx.hooks.close_quiet.unwrap_or(CLOSE_QUIET);
    #[cfg(not(feature = "test-hooks"))]
    let quiet = CLOSE_QUIET;
    let moved = |c: &Connection| {
        let s = c.stats();
        (
            s.frame_tx.stream,
            s.frame_rx.max_data,
            s.frame_rx.max_stream_data,
        )
    };
    let started = tokio::time::Instant::now();
    let mut last = moved(&ctx.conn);
    let mut since = started;
    let done = async {
        let _ = writer.await;
        if for_close {
            ctx.conn.closed().await;
        }
    };
    tokio::pin!(done);
    let mut tick = tokio::time::interval((quiet / 10).max(Duration::from_millis(100)));
    loop {
        tokio::select! {
            () = &mut done => return true,
            _ = tick.tick() => {}
        }
        let now = moved(&ctx.conn);
        if now != last {
            (last, since) = (now, tokio::time::Instant::now());
        } else if since.elapsed() >= quiet {
            tracing::info!(quiet = ?quiet, "nothing moved at the session's end; closing the connection");
            return false;
        }
        if ctx.idle_timeout.is_some_and(|t| started.elapsed() >= t) {
            tracing::info!("the session's end took longer than the idle timeout");
            return false;
        }
    }
}

/// The entries a session's `errors` name, each once. Errors about the
/// session as a whole (an incomplete listing, a refused delete pass) are
/// reported at the root and name no entry.
fn failed_entries(errors: &[(RelPath, String)]) -> u64 {
    let root = RelPath::root();
    let failed: HashSet<&RelPath> = errors
        .iter()
        .map(|(p, _)| p)
        .filter(|p| **p != root)
        .collect();
    failed.len() as u64
}

/// Counts a finished session (`None`: it failed) in the session-level metrics.
///
/// A failed session has no [`Outcome`]. It adds what `tally` holds: the
/// files and deletions of this connection, which no later connection
/// reports. The wire bytes are not counted here at all: the sampler adds
/// them as they move (`telemetry::sampler`).
///
/// The entries listed, the files skipped and the entries created count the
/// session's work, each entry once however many connections dealt with it:
/// `now` is the session's count so far, `counted` what the metrics hold of
/// it from earlier connections. Only what goes beyond `counted` is added,
/// finished or failed, so a session that is never finished still counts
/// what it did (#1203). Returns the new mark to store with the session, or
/// `None` when it has not moved.
fn record_session(
    m: &Meter,
    tally: &Tally,
    now: Counts,
    counted: Counts,
    out: Option<&Outcome>,
) -> Option<Counts> {
    if !m.is_enabled() {
        return None;
    }
    let outcome = match out {
        None => "failed",
        Some(o) if o.max_delete_reached => "max_delete",
        Some(o) if !o.errors.is_empty() => "partial",
        Some(_) => "ok",
    };
    metrics::counter!("irsync_sessions_total", m.labels_with("outcome", outcome)).increment(1);
    let new = now.beyond(counted);
    let [reg, dir, link, special] = new.listed();
    let rows: [(&'static str, &'static str, &'static str, u64); 5] = [
        ("irsync_files_total", "result", "skipped", new.skipped()),
        ("irsync_entries_listed_total", "kind", "regular", reg),
        ("irsync_entries_listed_total", "kind", "directory", dir),
        ("irsync_entries_listed_total", "kind", "symlink", link),
        ("irsync_entries_listed_total", "kind", "special", special),
    ];
    for (name, key, value, n) in rows {
        metrics::counter!(name, m.labels_with(key, value)).increment(n);
    }
    metrics::counter!("irsync_created_entries_total", m.labels()).increment(new.created());
    metrics::counter!("irsync_files_total", m.labels_with("result", "transferred"))
        .increment(new.transferred());
    let (failed, deleted) = match out {
        None => (0, tally.deleted.load(Ordering::Relaxed)),
        Some(o) => (failed_entries(&o.errors), o.deleted_count()),
    };
    if out.is_some() {
        metrics::counter!("irsync_failed_entries_total", m.labels()).increment(failed);
    }
    metrics::counter!("irsync_deleted_entries_total", m.labels()).increment(deleted);
    let mark = now.max(counted);
    (mark != counted).then_some(mark)
}

/// The session's counts so far, as this side knows them: the receiver's
/// own, or the sender's from the receiver's heartbeats. Transferred files
/// are at least what earlier connections counted plus this connection's:
/// a sender learns of a file from the receiver's word, and its last
/// heartbeat can be older than that (#1267).
fn session_counts(own: &LiveCounts, tally: &Tally, counted: Counts) -> Counts {
    let here = counted.transferred() + tally.files_placed.load(Ordering::Relaxed);
    own.get()
        .max(tally.peer_counts.get())
        .max(Counts::default().with_transferred(here))
}

/// What this side's metrics counted of session `record` before this
/// connection (see [`record_session`]).
fn counted_before(record: Option<&SessionRecord>) -> Counts {
    record
        .and_then(|r| r.progress.counted.as_ref())
        .map(Counts::from_wire)
        .unwrap_or_default()
}

/// Stores `mark` as what the metrics counted of session `id`, so that a
/// later connection adds only what goes beyond it. Only the session's
/// progress is changed, and only while its row is there: a client forgets
/// a finished session.
async fn store_counted(index: &IndexHandle, id: [u8; 16], mark: Counts) {
    let index = index.clone();
    let res = blocking(move || {
        let mut ix = index
            .lock()
            .map_err(|_| io::Error::other("index poisoned"))?;
        let Some(row) = ix.load_session_by_id(&id).map_err(io::Error::other)? else {
            return Ok(());
        };
        let mut progress = irsync_proto::index::v1::SessionProgress::decode(&row.progress[..])
            .map_err(io::Error::other)?;
        progress.counted = Some(mark.to_wire());
        ix.set_session_progress(&id, &progress.encode_to_vec())
            .map_err(io::Error::other)
    })
    .await;
    if let Err(e) = res {
        tracing::warn!(error = %e, "storing what the metrics counted of the session failed");
    }
}

/// How long a daemon session may go without activity before the daemon
/// drops the connection (the client can resume), unless the daemon config
/// sets `idle_timeout`.
pub const DAEMON_IDLE_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// Close code for a connection dropped for inactivity.
const CLOSE_IDLE: u32 = 4;

/// How often a busy peer says so. While `activity` moves (local hashing,
/// writing, finalizing, or traffic) a `Heartbeat` goes out on the control
/// stream every interval, so the peer's inactivity watchdog sees progress
/// it could not otherwise see (R35: a daemon hashing a large tree for `-c`
/// looked dead to the client). An idle peer sends none, so a dead or stuck
/// peer still times out. The interval bounds the usable `--idle-timeout` from
/// below: anything shorter than a few intervals is unreliable.
pub const HEARTBEAT_INTERVAL: Duration = Duration::from_millis(500);

/// Sends a `Heartbeat` every [`HEARTBEAT_INTERVAL`] in which `activity`
/// moved, carrying `busy`.
async fn heartbeat<F: control::CtrlFrame, M>(
    activity: Arc<AtomicU64>,
    busy: Arc<super::Busy>,
    out: control::Out<F, M>,
) {
    let mut seen = activity.load(Ordering::Relaxed);
    loop {
        tokio::time::sleep(HEARTBEAT_INTERVAL).await;
        let now = activity.load(Ordering::Relaxed);
        if now != seen {
            seen = now;
            out.send(F::heartbeat(busy.heartbeat()));
        }
    }
}

/// Closes the connection once `ctx.activity` has not moved for `timeout`
/// (no control frame received, no data chunk moved, no local progress such
/// as hashing, writing, finalizing or deleting), and sets `fired`.
async fn watch_idle(ctx: Arc<Ctx>, timeout: Duration, fired: Arc<AtomicBool>) {
    let tick = (timeout / 4).clamp(Duration::from_millis(50), Duration::from_secs(1));
    let mut seen = ctx.activity.load(Ordering::Relaxed);
    let mut since = tokio::time::Instant::now();
    loop {
        tokio::time::sleep(tick).await;
        let now = ctx.activity.load(Ordering::Relaxed);
        if now != seen {
            (seen, since) = (now, tokio::time::Instant::now());
        } else if since.elapsed() >= timeout {
            tracing::warn!(
                secs = timeout.as_secs(),
                "no activity; dropping the connection"
            );
            fired.store(true, Ordering::SeqCst);
            ctx.conn.close(CLOSE_IDLE.into(), b"idle");
            return;
        }
    }
}

/// Runs blocking filesystem work off the async threads.
pub(super) async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(io::Error::other)?
}

/// The channel both roles receive their own tasks' completions on
/// (`Ev::Recv`, `Ev::Send`, `Ev::WriterFailed`). Unbounded: each is bounded
/// by the work in flight, and some are sent from contexts that must not wait.
pub(super) type Events<M> = mpsc::UnboundedReceiver<Ev<M>>;

/// The channel both roles receive peer events on, fed only by the control
/// and listing readers (see [`super::limits::PEER_EVENTS`]).
pub(super) type PeerEvents<M> = mpsc::Receiver<Ev<M>>;

/// A role's context over a loopback connection, for unit tests of the
/// roles; what keeps it alive comes with it.
#[cfg(test)]
pub(super) struct TestCtx {
    pub ctx: Arc<Ctx>,
    /// The other end of `ctx.conn`.
    pub _peer: Connection,
    pub _endpoints: (iroh::Endpoint, iroh::Endpoint),
    pub _dirs: (tempfile::TempDir, crate::platform::testdir::TestDir),
}

#[cfg(all(test, feature = "test-hooks", feature = "netsim"))]
impl TestCtx {
    /// The role's root.
    pub fn root(&self) -> &Path {
        self._dirs.0.path()
    }
}

/// The network a [`TestCtx`]'s two endpoints are built on.
#[cfg(test)]
pub(super) enum TestNet {
    /// UDP sockets on loopback.
    Udp,
    /// Netsim's in-memory network (`test-wan`): nothing waits on the
    /// operating system, so tokio's paused clock only moves from one timer
    /// to the next.
    #[cfg(feature = "netsim")]
    Memory(Arc<crate::net::netsim::Switchboard>),
}

#[cfg(test)]
pub(super) async fn test_ctx() -> TestCtx {
    test_ctx_with(|_| {}, SideHooks::default(), TestNet::Udp).await
}

/// [`test_ctx`] with the role's options as `opts` leaves them, these
/// hooks, on `net`.
#[cfg(test)]
pub(super) async fn test_ctx_with(
    opts: impl FnOnce(&mut RoleOpts),
    hooks: SideHooks,
    net: TestNet,
) -> TestCtx {
    use crate::net::{build_endpoint, EndpointOpts};
    let endpoint_opts = || {
        let mut opts = EndpointOpts::isolated(iroh::SecretKey::generate());
        opts.bind_addrs = vec!["127.0.0.1:0".parse().unwrap()];
        opts
    };
    let (a, b, b_addr) = match net {
        TestNet::Udp => {
            let a = build_endpoint(endpoint_opts()).await.unwrap();
            let b = build_endpoint(endpoint_opts()).await.unwrap();
            let addr = b.addr();
            (a, b, addr)
        }
        #[cfg(feature = "netsim")]
        TestNet::Memory(board) => {
            use crate::net::netsim::{custom_addr, ProfileName, Spec, WireChoice};
            let spec = |side, stream| Spec {
                profile: ProfileName::TestWan,
                side,
                seed: 1,
                stream,
                acks: None,
            };
            let on = |side, stream| {
                let (spec, board) = (spec(side, stream), board.clone());
                async move {
                    crate::net::build_netsim_endpoint(
                        endpoint_opts(),
                        &spec,
                        WireChoice::Memory(board),
                    )
                    .await
                }
            };
            let a = on(Side::Client, 1).await.unwrap();
            let b = on(Side::Daemon, 0).await.unwrap();
            let port = board.last_port().expect("a port on the switchboard");
            let addr = iroh::EndpointAddr::new(b.id())
                .with_addrs([iroh::TransportAddr::Custom(custom_addr(port))]);
            (a, b, addr)
        }
    };
    let (conn, peer) = tokio::join!(
        async { a.connect(b_addr, irsync_proto::ALPN).await.unwrap() },
        async { b.accept().await.unwrap().await.unwrap() },
    );
    let (root, state) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let state = crate::platform::testdir::until_test_ends(state);
    let index = crate::index::Index::open(state.path(), root.path())
        .unwrap()
        .into_handle();
    // Built as a role's are: `forced` and `verify` always re-read.
    let activity: Arc<AtomicU64> = Arc::default();
    let meter = Meter::new(Side::Client, Role::Sender, None, false);
    let (hasher, forced, verify) = hashers(
        Hasher::new(index.clone(), root.path().to_path_buf(), 1),
        &index,
        root.path(),
        &activity,
        &meter,
        None,
        &hooks,
    );
    let ctx = Ctx {
        conn,
        session_id: [7; 16],
        key: b"test".to_vec(),
        resumed: false,
        record: None,
        owner: None,
        progress: Arc::default(),
        activity,
        meter,
        busy: Arc::default(),
        stream_bytes: Arc::default(),
        tally: Arc::default(),
        idle_timeout: None,
        #[cfg(feature = "test-hooks")]
        fault: None,
        #[cfg(feature = "test-hooks")]
        rerequests: None,
        root: root.path().to_path_buf(),
        volume_top: false,
        base: root.path().to_path_buf(),
        scope: IndexScope::new(index, RelPath::root()),
        hasher,
        forced,
        verify,
        cold: Arc::default(),
        filters: Arc::new(FilterSet::new(vec![])),
        single: None,
        families: Families::both(Platform::CURRENT),
        opts: {
            let mut o = RoleOpts {
                preserve: Preserve::default(),
                checksum: false,
                update_only: false,
                reuse_local: true,
                partial_dir: None,
                parallel: 1,
                bwlimit: None,
                compress: None,
                delete: DeleteMode::Off,
                delete_excluded: false,
                delete_system_files: false,
                max_delete: None,
                dry_run: false,
                ignore_errors: false,
                itemize: false,
                inplace: false,
                fsync: false,
                numeric_ids: false,
                append: Append::Off,
                paranoid: false,
                settle: false,
                hash_listing: false,
                check_links: false,
            };
            opts(&mut o);
            o
        },
        privs: Privs::current(),
        hooks,
        bus: super::EventBus::default(),
    };
    TestCtx {
        ctx: Arc::new(ctx),
        _peer: peer,
        _endpoints: (a, b),
        _dirs: (root, state),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `record_session` counts for `out` with the session's counts
    /// `now` and `counted`: each counter with a value, its `outcome`,
    /// `result` or `kind` label if it has one, and the value; then the mark
    /// it returns.
    fn recorded(
        tally: &Tally,
        now: Counts,
        counted: Counts,
        out: Option<&Outcome>,
    ) -> (Vec<(String, String, u64)>, Option<Counts>) {
        use metrics_util::debugging::{DebugValue, DebuggingRecorder};
        let recorder = DebuggingRecorder::new();
        let snapshotter = recorder.snapshotter();
        let meter = Meter::new(Side::Client, crate::telemetry::Role::Receiver, None, true);
        let mark = metrics::with_local_recorder(&recorder, || {
            record_session(&meter, tally, now, counted, out)
        });
        let mut rows: Vec<_> = snapshotter
            .snapshot()
            .into_vec()
            .into_iter()
            .map(|(k, _, _, v)| {
                let label = k
                    .key()
                    .labels()
                    .find(|l| matches!(l.key(), "outcome" | "result" | "kind"))
                    .map(|l| l.value().to_owned())
                    .unwrap_or_default();
                let DebugValue::Counter(n) = v else {
                    panic!("not a counter: {v:?}")
                };
                (k.key().name().to_owned(), label, n)
            })
            .filter(|r| r.2 > 0)
            .collect();
        rows.sort();
        (rows, mark)
    }

    fn row(name: &str, label: &str, n: u64) -> (String, String, u64) {
        (name.to_owned(), label.to_owned(), n)
    }

    fn counts(reg: u64, skipped: u64, created: u64) -> Counts {
        let listed = crate::scan::ListStats {
            reg,
            ..Default::default()
        };
        Counts::new(&listed, skipped, created)
    }

    /// A failed session has no outcome: it still counts the files it placed
    /// and the entries it deleted, which no later connection reports (#1155).
    #[test]
    fn a_failed_session_counts_its_files_and_deletions() {
        let tally = Tally::default();
        tally.deleted.store(2, Ordering::Relaxed);
        let now = Counts::default().with_transferred(3);
        let (rows, mark) = recorded(&tally, now, Counts::default(), None);
        assert_eq!(
            rows,
            [
                row("irsync_deleted_entries_total", "", 2),
                row("irsync_files_total", "transferred", 3),
                row("irsync_sessions_total", "failed", 1),
            ]
        );
        assert_eq!(mark, Some(now));
    }

    /// A session that is never finished still counts what it listed,
    /// skipped and created; the connection that resumes it adds only what
    /// goes beyond, finished or failed (#1203).
    #[test]
    fn each_connection_adds_what_goes_beyond_the_earlier_ones() {
        let tally = Tally::default();
        // The first connection listed 600, skipped 300, created 50, and failed.
        let (rows, mark) = recorded(&tally, counts(600, 300, 50), Counts::default(), None);
        assert_eq!(
            rows,
            [
                row("irsync_created_entries_total", "", 50),
                row("irsync_entries_listed_total", "regular", 600),
                row("irsync_files_total", "skipped", 300),
                row("irsync_sessions_total", "failed", 1),
            ]
        );
        assert_eq!(mark, Some(counts(600, 300, 50)));
        // The next one listed again and is only at 400 of the listing when
        // it fails too: it adds none of it.
        let (rows, mark) = recorded(&tally, counts(400, 100, 60), counts(600, 300, 50), None);
        assert_eq!(
            rows,
            [
                row("irsync_created_entries_total", "", 10),
                row("irsync_sessions_total", "failed", 1),
            ]
        );
        assert_eq!(mark, Some(counts(600, 300, 60)));
        // The last one finishes: the session listed 1000, skipped 500 and
        // created 80, which the three connections add up to.
        let out = Outcome::default();
        let (rows, mark) = recorded(
            &tally,
            counts(1000, 500, 80),
            counts(600, 300, 60),
            Some(&out),
        );
        assert_eq!(
            rows,
            [
                row("irsync_created_entries_total", "", 20),
                row("irsync_entries_listed_total", "regular", 400),
                row("irsync_files_total", "skipped", 200),
                row("irsync_sessions_total", "ok", 1),
            ]
        );
        assert_eq!(mark, Some(counts(1000, 500, 80)));
        // A connection with nothing new keeps the mark.
        let (_, mark) = recorded(&tally, counts(10, 0, 0), counts(1000, 500, 80), Some(&out));
        assert_eq!(mark, None);
    }

    /// A session that ends counts its deletions from its outcome, not from
    /// the tally as well, and its files from the session's counts.
    #[test]
    fn a_finished_session_counts_its_outcome_alone() {
        let tally = Tally::default();
        tally.files_placed.store(3, Ordering::Relaxed);
        tally.deleted.store(2, Ordering::Relaxed);
        let out = Outcome {
            files_transferred: 3,
            deleted_omitted: 4,
            ..Outcome::default()
        };
        let now = Counts::default().with_transferred(5);
        let (rows, _) = recorded(&tally, now, Counts::default(), Some(&out));
        let value = |name: &str, label: &str| {
            rows.iter()
                .find(|(n, l, _)| n == name && l == label)
                .map(|r| r.2)
        };
        assert_eq!(value("irsync_sessions_total", "ok"), Some(1));
        assert_eq!(value("irsync_files_total", "transferred"), Some(5));
        assert_eq!(value("irsync_deleted_entries_total", ""), Some(4));
        // The sampler counts the wire bytes.
        assert!(rows.iter().all(|r| r.0 != "irsync_wire_bytes_total"));
    }

    /// `irsync_files_total` holds files alone, so that its values add up to
    /// a number of files. What counts entries of any kind has counters of its
    /// own, since one entry can be both created and failed (#1157).
    #[test]
    fn files_and_entries_are_counted_apart() {
        let rel = |s: &[u8]| RelPath::new(s).unwrap();
        let out = Outcome {
            files_transferred: 5,
            errors: vec![(rel(b"d"), "chmod: denied".to_string())],
            ..Outcome::default()
        };
        let (rows, _) = recorded(
            &Tally::default(),
            counts(12, 7, 6).with_transferred(5),
            Counts::default(),
            Some(&out),
        );
        let of = |name: &str| -> Vec<(&str, u64)> {
            rows.iter()
                .filter(|r| r.0 == name)
                .map(|r| (r.1.as_str(), r.2))
                .collect()
        };
        assert_eq!(
            of("irsync_files_total"),
            [("skipped", 7), ("transferred", 5)]
        );
        assert_eq!(of("irsync_created_entries_total"), [("", 6)]);
        assert_eq!(of("irsync_failed_entries_total"), [("", 1)]);
    }

    /// Each connection adds the files transferred beyond what earlier ones
    /// counted. A sender that missed the receiver's word on a file (lost
    /// with the connection) learns of it from the next connection's
    /// heartbeats, and its own acknowledgements count even when the last
    /// heartbeat is older (#1267).
    #[test]
    fn transferred_files_are_counted_once_over_the_connections() {
        let transferred = |n| Counts::default().with_transferred(n);
        // Connection 1: the receiver placed 5, the sender heard of 4, and
        // its last heartbeat said 3.
        let tally = Tally::default();
        tally.files_placed.store(4, Ordering::Relaxed);
        tally.peer_counts.raise(&transferred(3));
        let now = session_counts(&LiveCounts::default(), &tally, Counts::default());
        assert_eq!(now, transferred(4));
        let (rows, mark) = recorded(&tally, now, Counts::default(), None);
        assert_eq!(
            rows,
            [
                row("irsync_files_total", "transferred", 4),
                row("irsync_sessions_total", "failed", 1),
            ]
        );
        // Connection 2: 12 more, so the receiver reports 17.
        let tally = Tally::default();
        tally.files_placed.store(12, Ordering::Relaxed);
        tally.peer_counts.raise(&transferred(17));
        let counted = mark.unwrap();
        let now = session_counts(&LiveCounts::default(), &tally, counted);
        assert_eq!(now, transferred(17));
        let (rows, _) = recorded(&tally, now, counted, Some(&Outcome::default()));
        assert_eq!(
            rows,
            [
                row("irsync_files_total", "transferred", 13),
                row("irsync_sessions_total", "ok", 1),
            ]
        );
        // The receiver's own count is the session's.
        let own = LiveCounts::default();
        own.transferred(17);
        let tally = Tally::default();
        tally.files_placed.store(12, Ordering::Relaxed);
        assert_eq!(
            session_counts(&own, &tally, transferred(5)),
            transferred(17)
        );
    }

    /// The mark is stored with the session and read back by the next
    /// connection; a session with no row is left alone (#1203).
    #[tokio::test]
    async fn the_mark_is_stored_with_the_session() {
        let t = test_ctx().await;
        let mut p = control::Persister::start(&t.ctx).await;
        p.flush().await;
        let mark = counts(1000, 500, 80);
        store_counted(t.ctx.index(), t.ctx.session_id, mark).await;
        let rec = load_record(t.ctx.index(), t.ctx.session_id, &t.ctx.key)
            .await
            .expect("the stored session");
        assert_eq!(counted_before(Some(&rec)), mark);
        assert_eq!(counted_before(None), Counts::default());
        // Gone: nothing is written.
        store_counted(t.ctx.index(), [9; 16], mark).await;
        let ix = t.ctx.index().lock().unwrap();
        assert!(ix.load_session_by_id(&[9; 16]).unwrap().is_none());
    }

    #[test]
    fn hello_wait_outlasts_the_direct_timeout() {
        let s = Duration::from_secs;
        // Off stays off.
        assert_eq!(hello_wait(None, Some(s(15))), None);
        assert_eq!(hello_wait(Some(Duration::ZERO), Some(s(15))), None);
        // A short idle timeout is raised past the direct timeout.
        assert_eq!(hello_wait(Some(s(3)), Some(s(15))), Some(s(20)));
        assert_eq!(hello_wait(Some(s(3)), None), Some(s(20)));
        assert_eq!(hello_wait(Some(s(3)), Some(s(30))), Some(s(35)));
        // A long one is kept.
        assert_eq!(hello_wait(Some(s(60)), Some(s(15))), Some(s(60)));
    }

    #[test]
    fn hello_timeout_outlasts_a_clients_wait_for_a_direct_path() {
        let s = Duration::from_secs;
        assert_eq!(hello_timeout(None), s(20));
        assert_eq!(hello_timeout(Some(s(2))), s(20));
        assert_eq!(hello_timeout(Some(s(40))), s(45));
    }

    #[test]
    fn failed_entries_skip_session_errors_and_count_each_path_once() {
        let rel = |s: &[u8]| RelPath::new(s).unwrap();
        let errors = vec![
            (
                RelPath::root(),
                "the sender's listing is incomplete".to_string(),
            ),
            (rel(b"a"), "write: no space".to_string()),
            (rel(b"a"), "persisting partial failed".to_string()),
            (rel(b"d"), "chmod: denied".to_string()),
        ];
        assert_eq!(failed_entries(&errors), 2);
        assert_eq!(failed_entries(&errors[..1]), 0);
    }

    #[test]
    fn session_root_never_passes_through_a_symlink() {
        let m = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        crate::platform::testutil::symlink(outside.path(), &m.path().join("link")).unwrap();
        let rel = |s: &[u8]| RelPath::new(s).unwrap();
        assert!(prepare_root(m.path(), &rel(b"link"), Missing::Create).is_err());
        assert!(prepare_root(m.path(), &rel(b"link/sub"), Missing::Create).is_err());
        assert!(prepare_root(m.path(), &rel(b"link/sub"), Missing::Allow).is_err());
        assert!(!outside.path().join("sub").exists());
        // Missing components are created only when receiving, and not on a dry run.
        assert!(prepare_root(m.path(), &rel(b"new/dir"), Missing::Refuse).is_err());
        let (p, _) = prepare_root(m.path(), &rel(b"new/dir"), Missing::Allow).unwrap();
        assert_eq!(p, m.path().join("new/dir"));
        assert!(!m.path().join("new").exists());
        let (p, _) = prepare_root(m.path(), &rel(b"new/dir"), Missing::Create).unwrap();
        assert_eq!(p, m.path().join("new/dir"));
        assert!(p.is_dir());
        assert_eq!(
            prepare_root(m.path(), &RelPath::root(), Missing::Refuse)
                .unwrap()
                .0,
            m.path()
        );
        // A file where a directory should be, and an export root that is
        // itself a symlink, are refused too.
        std::fs::write(m.path().join("file"), b"x").unwrap();
        assert!(prepare_root(m.path(), &rel(b"file/sub"), Missing::Create).is_err());
        let via = m.path().join("link");
        assert!(prepare_root(&via, &rel(b"sub"), Missing::Create).is_err());
        assert!(!outside.path().join("sub").exists());
    }
}

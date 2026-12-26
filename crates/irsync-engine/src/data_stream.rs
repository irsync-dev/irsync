//! Sender data streams: requested chunks of a file go out over parallel
//! unidirectional QUIC streams, one stream per contiguous range.
//!
//! Each stream carries one `DataStreamHeader` frame followed by each
//! chunk's bytes in `DataChunk` frames of at most [`DATA_PIECE`] bytes, so a
//! receiver keeps what arrived of a chunk when the connection drops, and a
//! request can start a chunk where those bytes end (`NeedChunks.held`).
//! Chunks are re-hashed as they are read; a
//! mismatch with the digest means the file changed under us and is reported
//! as `InvalidData` instead of sending stale bytes.
//!
//! A chunk the receiver offered a basis for (block signatures over its old
//! file, see [`crate::delta`]) goes out as copy/literal operations when
//! those are clearly smaller than the chunk, as its bytes otherwise.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use iroh::endpoint::{Connection, VarInt};
use irsync_proto::chunk::{ChunkRecord, FileDigest};
use irsync_proto::v1::{Compression, DataChunk, DataStreamHeader};
use irsync_proto::DATA_PIECE;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tokio::time::Instant;

use crate::delta::{encode, encoded_len, Basis, Op};
use crate::fs::paths::RelPath;
use crate::hasher::{Freshness, Hashed, Hasher};
use crate::net::frame::write_msg_tapped;
use crate::net::tap::{ConnTap, StreamKind as TapStream, StreamTap};
use crate::platform::clone::Cloned;
use crate::scan::ScanItem;
use crate::telemetry::meter::{Activity, Counter, Meter};

/// Data streams a sender keeps sending on at once. A stream gives its slot
/// back once its data is sent, without waiting the round trip for the peer's
/// acknowledgement; the peer allows up to `net::endpoint::MAX_UNI_STREAMS`
/// open streams, which covers those still waiting. From a cold spinning disk
/// this is also the reads in flight (decisions 8 and 19 of
/// `docs/adr/ADR-0024-performance-and-durability-defaults.md`).
pub const DEFAULT_PARALLEL: usize = 256;
/// The send priority of data streams: below the default of 0 that the
/// control and listing streams keep, so their messages go first.
const DATA_PRIORITY: i32 = -1;
pub const DEFAULT_SPLIT_THRESHOLD: u64 = 64 * 1024 * 1024;

/// How a file's data streams end (`DataChunk.unchanged_list`): once a
/// stream's chunks are written, the source's stat is taken again, and the
/// stream ends with the mark for chunk list `list` when it is still
/// `hashed`. A changed stat fails the range as `InvalidData`, like a
/// chunk that no longer matches. `hashed` `None`: the mark without the stat
/// (tests that skip the checks before placing).
#[derive(Clone, Copy, Debug)]
pub struct StreamEnd {
    pub list: u32,
    pub hashed: Option<Freshness>,
}

/// A `--parallel` slot, held while a stream sends; dropping it frees the
/// slot.
struct Slot {
    _permit: tokio::sync::OwnedSemaphorePermit,
    inner: Arc<Inner>,
}

impl Slot {
    fn new(permit: tokio::sync::OwnedSemaphorePermit, inner: Arc<Inner>) -> Self {
        let now = inner.sending.fetch_add(1, Ordering::SeqCst) + 1;
        inner.max_sending.fetch_max(now, Ordering::SeqCst);
        Self {
            _permit: permit,
            inner,
        }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.inner.sending.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The most a bucket saves up while idle (and never more than one second
/// of its rate, so a low limit does not burst far past it after a pause).
const MAX_BURST: u64 = 1024 * 1024;

/// Token bucket refilled continuously at `rate` bytes/s, holding at most
/// [`MAX_BURST`] or one second of rate, whichever is less. Tokens may go
/// negative: a taker deducts first, then sleeps off its deficit.
struct Bucket {
    rate: f64,
    burst: f64,
    tokens: f64,
    last: Instant,
}

impl Bucket {
    fn new(bytes_per_sec: u64) -> Bucket {
        let rate = bytes_per_sec.max(1);
        Bucket {
            rate: rate as f64,
            burst: rate.min(MAX_BURST) as f64,
            tokens: 0.0,
            last: Instant::now(),
        }
    }

    /// Deducts `n` and returns how long the caller must wait.
    fn take(&mut self, n: u64) -> Duration {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last).as_secs_f64();
        self.last = now;
        self.tokens = (self.tokens + elapsed * self.rate).min(self.burst);
        self.tokens -= n as f64;
        if self.tokens >= 0.0 {
            Duration::ZERO
        } else {
            Duration::from_secs_f64(-self.tokens / self.rate)
        }
    }
}

/// What the sender reports about a file as it goes.
pub enum SendProgress {
    /// The first data stream for this call opened; the file's size.
    Opened { size: u64 },
    /// Bytes put on the wire.
    Sent(u64),
}

/// A callback told when a file's first stream opens and of bytes sent.
pub type ProgressFn = Arc<dyn Fn(&RelPath, SendProgress) + Send + Sync>;

struct Inner {
    conn: Connection,
    session_id: Vec<u8>,
    root: PathBuf,
    hasher: Arc<Hasher>,
    split_threshold: u64,
    sem: Arc<Semaphore>,
    bucket: Option<Mutex<Bucket>>,
    active: AtomicU32,
    /// Streams holding a `--parallel` slot, sending; and their high-water mark.
    sending: AtomicU32,
    max_sending: AtomicU32,
    /// Sends waiting for the peer to allow another stream.
    opening: AtomicU32,
    /// Sends waiting for the peer to acknowledge every byte.
    acking: AtomicU32,
    /// Told of every file's first stream and every chunk put on the wire.
    progress: std::sync::OnceLock<ProgressFn>,
    /// Times the disk reads and stream writes, and counts literal bytes.
    meter: std::sync::OnceLock<Arc<Meter>>,
    /// `-z`: the algorithm pieces are compressed with.
    compress: std::sync::OnceLock<Compression>,
    /// Where the session counts the bytes of the frames it writes.
    stream_bytes: std::sync::OnceLock<Arc<crate::net::frame::StreamBytes>>,
    #[cfg(feature = "test-hooks")]
    truncate: std::sync::OnceLock<Arc<TruncateHook>>,
    /// Runs before a stream is reset (see `SideHooks::before_stream_reset`).
    #[cfg(feature = "test-hooks")]
    before_reset: std::sync::OnceLock<crate::session::PathHook>,
    /// Runs before a stream's mark (see `SideHooks::before_stream_mark`).
    #[cfg(feature = "test-hooks")]
    before_mark: std::sync::OnceLock<crate::session::PathHook>,
}

/// Test hook: finishes a data stream early, after `after_chunks` chunks,
/// as if it had been cut short (once, or every time).
#[cfg(feature = "test-hooks")]
#[derive(Debug)]
pub struct TruncateHook {
    after_chunks: usize,
    always: bool,
    fired: AtomicU32,
}

#[cfg(feature = "test-hooks")]
impl TruncateHook {
    /// Cuts the first stream with more than `k` chunks.
    pub fn once(k: usize) -> Arc<TruncateHook> {
        Arc::new(TruncateHook {
            after_chunks: k,
            always: false,
            fired: AtomicU32::new(0),
        })
    }

    /// Cuts every stream with more than `k` chunks.
    pub fn always(k: usize) -> Arc<TruncateHook> {
        Arc::new(TruncateHook {
            after_chunks: k,
            always: true,
            fired: AtomicU32::new(0),
        })
    }

    /// Streams cut so far.
    pub fn fired(&self) -> u32 {
        self.fired.load(Ordering::SeqCst)
    }

    /// Where to cut a stream of `chunks` chunks, if at all.
    fn cut(&self, chunks: usize) -> Option<usize> {
        if chunks <= self.after_chunks {
            return None;
        }
        let take = if self.always {
            self.fired.fetch_add(1, Ordering::SeqCst);
            true
        } else {
            self.fired
                .compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
        };
        take.then_some(self.after_chunks)
    }
}

pub struct Sender {
    inner: Arc<Inner>,
}

/// A contiguous run of chunk indices, `first..=last`, starting `skip`
/// bytes into the first: the bytes of it the receiver already holds.
struct Range {
    first: usize,
    last: usize,
    skip: u32,
}

impl Sender {
    pub fn new(
        conn: Connection,
        session_id: [u8; 16],
        root: PathBuf,
        hasher: Arc<Hasher>,
        parallel: usize,
        split_threshold: u64,
        bwlimit: Option<u64>,
    ) -> Sender {
        let s = Sender {
            inner: Arc::new(Inner {
                conn,
                session_id: session_id.to_vec(),
                root,
                hasher,
                split_threshold,
                sem: Arc::new(Semaphore::new(parallel.max(1))),
                bucket: bwlimit.map(|b| Mutex::new(Bucket::new(b))),
                active: AtomicU32::new(0),
                sending: AtomicU32::new(0),
                max_sending: AtomicU32::new(0),
                opening: AtomicU32::new(0),
                acking: AtomicU32::new(0),
                progress: std::sync::OnceLock::new(),
                meter: std::sync::OnceLock::new(),
                compress: std::sync::OnceLock::new(),
                stream_bytes: std::sync::OnceLock::new(),
                #[cfg(feature = "test-hooks")]
                truncate: std::sync::OnceLock::new(),
                #[cfg(feature = "test-hooks")]
                before_reset: std::sync::OnceLock::new(),
                #[cfg(feature = "test-hooks")]
                before_mark: std::sync::OnceLock::new(),
            }),
        };
        report_sends(Arc::downgrade(&s.inner));
        s
    }

    /// The hashing step before a `ChunkList` is sent.
    pub(crate) async fn lookahead_digest(&self, item: &ScanItem) -> io::Result<Hashed> {
        self.inner.hasher.digest(item).await
    }

    /// [`Sender::lookahead_digest`] of the file at index key `path`, with
    /// the walk's stat of it (see [`Hasher::digest_walked`]).
    pub(crate) async fn lookahead_digest_walked(
        &self,
        path: RelPath,
        walked: Freshness,
    ) -> io::Result<Hashed> {
        self.inner.hasher.digest_walked(path, walked).await
    }

    /// Installs (once) a callback told when a file's first stream opens and
    /// the length of every chunk sent.
    pub fn set_progress(&self, f: ProgressFn) {
        let _ = self.inner.progress.set(f);
    }

    /// Installs (once) the meter that times reads and stream writes.
    pub(crate) fn set_meter(&self, m: Arc<Meter>) {
        let _ = self.inner.meter.set(m);
    }

    /// Installs (once) where the frames' bytes are counted.
    pub(crate) fn set_stream_bytes(&self, b: Arc<crate::net::frame::StreamBytes>) {
        let _ = self.inner.stream_bytes.set(b);
    }

    /// Installs (once) `-z`: each piece of a chunk's bytes goes out
    /// compressed with `c`, or as it is when that is not smaller.
    pub fn set_compress(&self, c: Compression) {
        let _ = self.inner.compress.set(c);
    }

    /// Installs (once) a hook that cuts data streams short.
    #[cfg(feature = "test-hooks")]
    pub(crate) fn set_truncate(&self, hook: Arc<TruncateHook>) {
        let _ = self.inner.truncate.set(hook);
    }

    /// Installs (once) a hook that runs before a stream is reset.
    #[cfg(feature = "test-hooks")]
    pub(crate) fn set_before_reset(&self, hook: crate::session::PathHook) {
        let _ = self.inner.before_reset.set(hook);
    }

    /// Installs (once) a hook that runs before a stream's mark.
    #[cfg(feature = "test-hooks")]
    pub(crate) fn set_before_mark(&self, hook: crate::session::PathHook) {
        let _ = self.inner.before_mark.set(hook);
    }

    /// High-water mark of data streams sending at once, each holding a
    /// `--parallel` slot.
    #[cfg(feature = "test-hooks")]
    pub fn max_concurrency(&self) -> u32 {
        self.inner.max_sending.load(Ordering::SeqCst)
    }

    /// Sends the chunks `idxs` of `digest` as one stream per contiguous range,
    /// at most `parallel` streams at a time. Returns the bytes put on the
    /// wire, or the first error.
    pub async fn send_chunks(
        &self,
        file_id: u64,
        path: &RelPath,
        digest: &FileDigest,
        idxs: &[u32],
    ) -> io::Result<u64> {
        self.send_chunks_against(file_id, path, digest, idxs, HashMap::new())
            .await
    }

    /// [`Sender::send_chunks`], with the receiver's bases for some of the
    /// chunks (by index): those go as operations against its old file when
    /// that is clearly smaller.
    pub(crate) async fn send_chunks_against(
        &self,
        file_id: u64,
        path: &RelPath,
        digest: &FileDigest,
        idxs: &[u32],
        bases: HashMap<u32, Basis>,
    ) -> io::Result<u64> {
        let sent = Arc::new(AtomicU64::new(0));
        self.send_chunks_counted(
            file_id,
            path,
            digest,
            idxs,
            bases,
            &BTreeMap::new(),
            &sent,
            None,
            None,
        )
        .await
    }

    /// [`Sender::send_chunks_against`], adding the bytes to `sent` as they
    /// go on the wire, so a caller that cancels the send still knows what
    /// went. Returns the bytes this call sent. With `clone`, the chunks are
    /// read from that clone of the file (`--paranoid`), not from the file.
    /// `held`: chunks the receiver holds the first bytes of (index ->
    /// bytes); they start there, raw. With `end`, each stream ends with the
    /// mark that the source is unchanged (see [`StreamEnd`]).
    #[allow(clippy::too_many_arguments)]
    pub async fn send_chunks_counted(
        &self,
        file_id: u64,
        path: &RelPath,
        digest: &FileDigest,
        idxs: &[u32],
        bases: HashMap<u32, Basis>,
        held: &BTreeMap<u32, u32>,
        sent: &Arc<AtomicU64>,
        clone: Option<Arc<Cloned>>,
        end: Option<StreamEnd>,
    ) -> io::Result<u64> {
        let before = sent.load(Ordering::SeqCst);
        let mut sorted: Vec<usize> = idxs.iter().map(|&i| i as usize).collect();
        sorted.sort_unstable();
        sorted.dedup();
        // The path inside the tree, with `/` on every system (on Unix the
        // same text as the name of the system).
        let name = String::from_utf8_lossy(path.as_bytes()).into_owned();
        if let Some(&bad) = sorted.iter().find(|&&i| i >= digest.chunks.len()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{name}: chunk index {bad} out of range"),
            ));
        }
        let ranges = split_ranges(&sorted, digest, held, self.inner.split_threshold);
        let digest = Arc::new(digest.clone());
        let root = self.inner.root.clone();
        let name = Arc::new(name);
        let rel = Arc::new(path.clone());
        let bases = Arc::new(bases);

        let cancelled = Arc::new(AtomicBool::new(false));
        let mut tasks = JoinSet::new();
        let mut first_err = None;
        let mut opened = false;
        'sched: for r in ranges {
            let permit = loop {
                tokio::select! {
                    biased;
                    Some(joined) = tasks.join_next(), if !tasks.is_empty() => {
                        if let Err(e) = joined.unwrap_or_else(|e| Err(io::Error::other(e))) {
                            first_err.get_or_insert(e);
                            break 'sched;
                        }
                    }
                    permit = self.inner.sem.clone().acquire_owned() => {
                        break permit.map_err(io::Error::other)?;
                    }
                }
            };
            if cancelled.load(Ordering::SeqCst) {
                break;
            }
            if !opened {
                opened = true;
                if let Some(p) = self.inner.progress.get() {
                    p(path, SendProgress::Opened { size: digest.size });
                }
            }
            let inner = self.inner.clone();
            let (digest, root, clone, name, rel, cancelled, bases, sent) = (
                digest.clone(),
                root.clone(),
                clone.clone(),
                name.clone(),
                rel.clone(),
                cancelled.clone(),
                bases.clone(),
                sent.clone(),
            );
            tasks.spawn(async move {
                let mut permit = Some(Slot::new(permit, inner.clone()));
                if cancelled.load(Ordering::SeqCst) {
                    return Ok(());
                }
                let active = Counted::new(&inner.active);
                let res = inner
                    .send_range(
                        file_id,
                        &root,
                        clone.as_deref(),
                        &name,
                        &rel,
                        &digest,
                        r,
                        &bases,
                        &sent,
                        end,
                        &mut permit,
                    )
                    .await;
                drop(active);
                if res.is_err() {
                    cancelled.store(true, Ordering::SeqCst);
                }
                res
            });
        }
        while let Some(joined) = tasks.join_next().await {
            if let Err(e) = joined.unwrap_or_else(|e| Err(io::Error::other(e))) {
                first_err.get_or_insert(e);
                cancelled.store(true, Ordering::SeqCst);
            }
        }
        match first_err {
            Some(e) => Err(e),
            None => Ok(sent.load(Ordering::SeqCst) - before),
        }
    }
}

/// Groups sorted, deduplicated indices into consecutive runs, splitting a run
/// before the range would exceed `threshold` bytes. A chunk the receiver
/// holds part of (`held`: index -> bytes, less than the chunk) starts a
/// run of its own, from where its held bytes end.
fn split_ranges(
    sorted: &[usize],
    digest: &FileDigest,
    held: &BTreeMap<u32, u32>,
    threshold: u64,
) -> Vec<Range> {
    let mut out: Vec<Range> = Vec::new();
    let mut bytes = 0u64;
    for &i in sorted {
        let len = digest.chunks[i].len;
        let skip = held
            .get(&(i as u32))
            .copied()
            .filter(|&n| n < len)
            .unwrap_or(0);
        let len = u64::from(len - skip);
        match out.last_mut() {
            Some(r) if skip == 0 && r.last + 1 == i && bytes + len <= threshold => {
                r.last = i;
                bytes += len;
            }
            _ => {
                out.push(Range {
                    first: i,
                    last: i,
                    skip,
                });
                bytes = len;
            }
        }
    }
    out
}

/// Counts one task in `counter` while it lives, so a task cancelled while
/// it waits is uncounted too.
struct Counted<'a> {
    counter: &'a AtomicU32,
}

impl<'a> Counted<'a> {
    fn new(counter: &'a AtomicU32) -> Counted<'a> {
        counter.fetch_add(1, Ordering::SeqCst);
        Counted { counter }
    }
}

impl Drop for Counted<'_> {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Logs at debug level, every 2 s while ranges are being sent, the
/// connection's congestion window, round trip, congestion events and lost
/// packets, and how many sends wait for a stream, wait for acknowledgement,
/// or are moving data. A congestion window far below the link's capacity
/// with no losses showed noq's BBR collapsing after a quiet spell (see
/// decision 7 of `docs/adr/ADR-0024-performance-and-durability-defaults.md`). Ends
/// with the sender.
fn report_sends(inner: std::sync::Weak<Inner>) {
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    rt.spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            let Some(i) = inner.upgrade() else { return };
            let active = i.active.load(Ordering::SeqCst);
            if active == 0 {
                continue;
            }
            let opening = i.opening.load(Ordering::SeqCst);
            let acking = i.acking.load(Ordering::SeqCst);
            let paths = i.conn.paths();
            let path = paths
                .iter()
                .find(|p| p.is_selected())
                .or_else(|| paths.iter().next())
                .map(|p| p.stats());
            let (cwnd, rtt_ms, congestion_events) = path.map_or((0, 0, 0), |s| {
                (s.cwnd, s.rtt.as_millis() as u64, s.congestion_events)
            });
            tracing::debug!(
                cwnd,
                rtt_ms,
                congestion_events,
                lost = i.conn.stats().lost_packets,
                active,
                opening,
                acking,
                moving = active.saturating_sub(opening + acking),
                "sends"
            );
        }
    });
}

impl Inner {
    async fn throttle(&self, n: u64) {
        if let Some(b) = &self.bucket {
            let wait = b.lock().unwrap_or_else(|e| e.into_inner()).take(n);
            if !wait.is_zero() {
                tokio::time::sleep(wait).await;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn send_range(
        &self,
        file_id: u64,
        root: &Path,
        clone: Option<&Cloned>,
        name: &str,
        rel: &RelPath,
        digest: &FileDigest,
        r: Range,
        bases: &Arc<HashMap<u32, Basis>>,
        sent: &AtomicU64,
        end: Option<StreamEnd>,
        permit: &mut Option<Slot>,
    ) -> io::Result<()> {
        let chunks = &digest.chunks[r.first..=r.last];
        // Never follow a symlink swapped in since the file was listed, as
        // the final name or anywhere on the way from the root.
        let file = match clone {
            Some(c) => c.file.try_clone(),
            None => crate::fs::safe::open_regular_beneath(root, rel),
        };
        let file = Arc::new(file.map_err(|e| io::Error::new(e.kind(), format!("{name}: {e}")))?);
        // Verify the first chunk before opening a stream: the common
        // "file changed" case then never touches the wire.
        let first = read_chunk(&file, &chunks[0], name, r.first, self.meter.get()).await?;
        let opening = Counted::new(&self.opening);
        let opened = self.conn.open_uni().await;
        drop(opening);
        let mut send = opened.map_err(io::Error::other)?;
        // Send data streams one after another, oldest first, and after
        // everything else. A stream frees its `--parallel` slot once its data
        // is in QUIC's send buffer, which holds up to the connection's send
        // window: sent side by side, a dropped connection would leave every
        // file in that window partial and none whole. In order, the files
        // still complete one by one, and control messages never wait behind
        // the buffered data. A stream closed already shows up at the first
        // write.
        let _ = send.set_priority(DATA_PRIORITY);
        let _ = send.set_incremental(false);
        let tap = ConnTap::of(&self.conn).stream(TapStream::Data, u64::from(send.id()));
        let _open = self.meter.get().map(|m| m.hold("irsync_streams_open"));
        let res = self
            .write_range(
                &mut send, &tap, file_id, &file, root, name, rel, digest, &r, first, bases, sent,
                end, permit,
            )
            .await;
        match res {
            // Stopped with code 0 while still writing: the receiver is not
            // receiving the file now (see `write_range`); no failure.
            Err(e) if stopped_not_receiving(&e) => Ok(()),
            Err(e) => {
                #[cfg(feature = "test-hooks")]
                if let Some(h) = self.before_reset.get() {
                    h(rel).await;
                }
                // The receiver may see this reset before the header and then
                // cannot tell whose file the stream was for (#655). It relies
                // on the error this returns: the session retries the file
                // with a new chunk list or reports a `SourceError` for it
                // (`on_sent` in `session/sender.rs`). Never reset a stream
                // without one of those following.
                let _ = send.reset(VarInt::from_u32(1));
                tap.reset(&e.to_string());
                Err(e)
            }
            Ok(()) => Ok(()),
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn write_range(
        &self,
        send: &mut iroh::endpoint::SendStream,
        tap: &StreamTap,
        file_id: u64,
        file: &Arc<File>,
        root: &Path,
        name: &str,
        rel: &RelPath,
        digest: &FileDigest,
        r: &Range,
        first: Vec<u8>,
        bases: &Arc<HashMap<u32, Basis>>,
        sent: &AtomicU64,
        end: Option<StreamEnd>,
        permit: &mut Option<Slot>,
    ) -> io::Result<()> {
        let chunks = &digest.chunks[r.first..=r.last];
        let skip = u64::from(r.skip);
        let header = DataStreamHeader {
            session_id: self.session_id.clone(),
            file_id,
            offset: chunks[0].offset + skip,
            length: chunks.iter().map(|c| c.len as u64).sum::<u64>() - skip,
            first_chunk_idx: r.first as u32,
        };
        let meter = self.meter.get().map(|m| &**m);
        let timed = || meter.map(|m| m.start(Activity::Send));
        {
            let _send = timed();
            write_msg_tapped(send, &header, tap).await?;
        }
        if let Some(b) = self.stream_bytes.get() {
            b.sent(&header);
        }
        #[cfg(feature = "test-hooks")]
        let cut = self.truncate.get().and_then(|t| t.cut(chunks.len()));
        let mut next = Some(first);
        for (k, c) in chunks.iter().enumerate() {
            #[cfg(feature = "test-hooks")]
            if cut == Some(k) {
                let _send = timed();
                send.finish().map_err(io::Error::other)?;
                tap.finished();
                return Ok(());
            }
            let mut data = match next.take() {
                Some(d) => d,
                None => read_chunk(file, c, name, r.first + k, self.meter.get()).await?,
            };
            let idx = (r.first + k) as u32;
            // The receiver holds the first bytes: the rest goes raw.
            let held = k == 0 && r.skip > 0;
            if held {
                data.drain(..r.skip as usize);
            }
            let frames = if !held && bases.contains_key(&idx) {
                // Matching blocks against the receiver's bases is hashing
                // work, not sending.
                let _encoding = meter.map(|m| m.start(Activity::Hash));
                payload(data, idx, bases.clone()).await?
            } else if let Some(&c) = self.compress.get() {
                compressed_pieces(data, c).await?
            } else {
                pieces(data)
            };
            for (frame, n) in frames {
                {
                    // A `--bwlimit` pause holds the stream back like the peer's
                    // window does: sending, not waiting for the peer.
                    let _send = timed();
                    self.throttle(wire_len(&frame, n)).await;
                    write_msg_tapped(send, &frame, tap).await?;
                }
                if let Some(b) = self.stream_bytes.get() {
                    b.sent(&frame);
                }
                if let Some(m) = meter {
                    m.add(Counter::BytesLiteral, n);
                }
                sent.fetch_add(n, Ordering::Relaxed);
                if let Some(p) = self.progress.get() {
                    p(rel, SendProgress::Sent(n));
                }
            }
        }
        if let Some(end) = end {
            // Read to the end of the range: the receiver may place the file
            // on this mark without asking (step 2 of
            // `docs/adr/DRAFT-1111-fewer-round-trips-per-file.md`).
            #[cfg(feature = "test-hooks")]
            if let Some(h) = self.before_mark.get() {
                h(rel).await;
            }
            if let Some(hashed) = end.hashed {
                unchanged_since(root, rel, name, hashed).await?;
            }
            let mark = DataChunk {
                unchanged_list: Some(end.list),
                ..DataChunk::default()
            };
            let _send = timed();
            write_msg_tapped(send, &mark, tap).await?;
        }
        {
            let _send = timed();
            send.finish().map_err(io::Error::other)?;
            tap.finished();
        }
        // No time limit: this resolves once the peer has acknowledged every
        // byte, and the stream shares the link with up to `parallel` others,
        // so on a slow link it can take minutes while the link is busy. A
        // peer that answers anything acknowledges this data too; a dead one
        // ends the connection (QUIC idle timeout, `--idle-timeout`), which ends
        // this wait with an error.
        // The data is sent: give the slot back now, not once it is
        // acknowledged. Waiting for the acknowledgement held each slot about a
        // round trip longer than the sending took, which on a long link capped
        // a push of small files at about `--parallel` files per round trip
        // (#1111). The stream itself stays open until the wait below ends; the
        // peer's stream limit (`MAX_UNI_STREAMS`) bounds those.
        permit.take();
        let acking = Counted::new(&self.acking);
        let stopped = send.stopped().await;
        drop(acking);
        match stopped {
            Ok(None) => Ok(()),
            // Code 0: the receiver is not receiving the file now (it has
            // every chunk and is placing it, or it dropped the file). It
            // asks again for anything it still lacks, so this is no error;
            // a give-up here would fail a file the receiver is placing.
            Ok(Some(code)) if code.into_inner() == 0 => Ok(()),
            Ok(Some(code)) => Err(io::Error::other(format!(
                "{name}: peer stopped stream with code {code}"
            ))),
            Err(e) => Err(io::Error::other(e)),
        }
    }
}

/// Fails with `InvalidData` unless the source file at `rel` is still as it
/// was hashed (`hashed`): the stat the checks before placing compare too
/// (`PlaceCheck` in `session/sender.rs`).
async fn unchanged_since(
    root: &Path,
    rel: &RelPath,
    name: &str,
    hashed: Freshness,
) -> io::Result<()> {
    let (root, rel2) = (root.to_path_buf(), rel.clone());
    let now = tokio::task::spawn_blocking(move || crate::fs::meta::lstat_beneath(&root, &rel2))
        .await
        .map_err(io::Error::other)?;
    match now {
        Ok((entry, ctime)) if crate::hasher::freshness_of_entry(&entry, ctime) == hashed => Ok(()),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{name}: changed after it was hashed"),
        )),
    }
}

/// Whether a write failed because the receiver stopped the stream with
/// code 0: it is not receiving the file now (it has every chunk and is
/// placing it, or it dropped the file), and asks again for anything it
/// still lacks.
fn stopped_not_receiving(e: &io::Error) -> bool {
    e.get_ref()
        .and_then(|i| i.downcast_ref::<iroh::endpoint::WriteError>())
        .is_some_and(|w| matches!(w, iroh::endpoint::WriteError::Stopped(c) if c.into_inner() == 0))
}

/// The frames for chunk `idx` given the receiver's basis for it: the
/// operations in one frame when they are clearly smaller than the bytes,
/// the bytes in pieces otherwise. Each with how many bytes it puts on the
/// wire.
async fn payload(
    data: Vec<u8>,
    idx: u32,
    bases: Arc<HashMap<u32, Basis>>,
) -> io::Result<Vec<(DataChunk, u64)>> {
    tokio::task::spawn_blocking(move || {
        let basis = &bases[&idx];
        let ops = encode(&data, basis);
        let n = encoded_len(&ops);
        if n * 4 < data.len() * 3 {
            let frame = DataChunk {
                data: Default::default(),
                compression: None,
                ops: ops.iter().map(Op::to_wire).collect(),
                unchanged_list: None,
            };
            vec![(frame, n as u64)]
        } else {
            pieces(data)
        }
    })
    .await
    .map_err(io::Error::other)
}

/// A chunk's bytes (or the rest of them) as frames of at most
/// [`DATA_PIECE`] bytes, each with its length: views of `data`, not copies.
fn pieces(data: Vec<u8>) -> Vec<(DataChunk, u64)> {
    let data = prost::bytes::Bytes::from(data);
    if data.is_empty() {
        return vec![(DataChunk::default(), 0)];
    }
    (0..data.len())
        .step_by(DATA_PIECE)
        .map(|at| {
            let p = data.slice(at..data.len().min(at + DATA_PIECE));
            let n = p.len() as u64;
            (
                DataChunk {
                    data: p,
                    compression: None,
                    ops: Vec::new(),
                    unchanged_list: None,
                },
                n,
            )
        })
        .collect()
}

/// What frame `f`, counted as `n` bytes, puts on the wire: its compressed
/// data, else `n`.
fn wire_len(f: &DataChunk, n: u64) -> u64 {
    match f.compression {
        Some(_) => f.data.len() as u64,
        None => n,
    }
}

/// Zstandard's level for `-z`: on one core about 750 MB/s of typical
/// files in, a third of them out (measured in #567).
const ZSTD_LEVEL: i32 = 1;

/// [`pieces`], each compressed on its own with `c` (off the async
/// runtime), or left as it is when compressing does not make it smaller:
/// a piece still covers the same bytes of its chunk, so a receiver keeps
/// what arrived and a request can start after it, as without `-z`. Each
/// with the bytes of the chunk it carries, as [`pieces`] counts them: the
/// statistics count file data (rsync's "Literal data") before compression,
/// and only `--bwlimit` paces by what goes on the wire ([`wire_len`]).
async fn compressed_pieces(data: Vec<u8>, c: Compression) -> io::Result<Vec<(DataChunk, u64)>> {
    tokio::task::spawn_blocking(move || {
        let raw = pieces(data);
        let mut z = match c {
            Compression::Zstd => zstd::bulk::Compressor::new(ZSTD_LEVEL)?,
        };
        raw.into_iter()
            .map(|(frame, n)| {
                let packed = z.compress(&frame.data)?;
                Ok(if packed.len() < frame.data.len() {
                    let frame = DataChunk {
                        data: packed.into(),
                        ops: Vec::new(),
                        compression: Some(c as i32),
                        unchanged_list: None,
                    };
                    (frame, n)
                } else {
                    (frame, n)
                })
            })
            .collect()
    })
    .await
    .map_err(io::Error::other)?
}

/// Reads chunk `idx` with `pread` and checks it still hashes to the digest.
async fn read_chunk(
    file: &Arc<File>,
    c: &ChunkRecord,
    name: &str,
    idx: usize,
    meter: Option<&Arc<Meter>>,
) -> io::Result<Vec<u8>> {
    let (f, offset, len, want) = (file.clone(), c.offset, c.len as usize, c.hash);
    let m = meter.cloned();
    let read = tokio::task::spawn_blocking(move || {
        let _timed = m.as_deref().map(|m| m.start(Activity::Read));
        let mut buf = vec![0u8; len];
        crate::platform::read_exact_at(&f, &mut buf, offset)?;
        if let Some(m) = &m {
            m.add(Counter::DiskRead, len as u64);
        }
        Ok::<_, io::Error>(buf)
    })
    .await
    .map_err(io::Error::other)?;
    let changed = |why: &str| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{name}: chunk {idx} {why} since it was hashed"),
        )
    };
    // Checking the bytes still match is part of reading them.
    let _timed = meter.map(|m| m.start(Activity::Read));
    match read {
        Ok(buf) if blake3::hash(&buf).as_bytes() == &want => Ok(buf),
        Ok(_) => Err(changed("changed")),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Err(changed("was truncated")),
        Err(e) => Err(io::Error::new(e.kind(), format!("{name}: {e}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each piece covers the same bytes as without `-z`: compressed when
    /// that makes it smaller, as it is otherwise, and counted as the bytes
    /// it carries.
    #[tokio::test]
    async fn compressed_pieces_cover_the_same_bytes() {
        let mut x = 1u32;
        let mut noise = || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        };
        // A piece and a half of zeros, then a piece and a half of noise.
        let mut data = vec![0u8; DATA_PIECE * 3 / 2];
        data.extend((0..DATA_PIECE * 3 / 2).map(|_| noise()));
        let frames = compressed_pieces(data.clone(), Compression::Zstd)
            .await
            .unwrap();
        let plain = pieces(data.clone());
        assert_eq!(frames.len(), plain.len());
        let zstd = Some(Compression::Zstd as i32);
        let kinds: Vec<bool> = frames.iter().map(|(f, _)| f.compression == zstd).collect();
        assert_eq!(kinds, [true, true, false]);
        let mut back = Vec::new();
        for ((f, n), (p, _)) in frames.iter().zip(&plain) {
            assert_eq!(*n, p.data.len() as u64);
            if f.compression.is_some() {
                assert!(wire_len(f, *n) < *n);
            } else {
                assert_eq!(wire_len(f, *n), *n);
            }
            let bytes = match f.compression {
                Some(_) => zstd::bulk::decompress(&f.data, DATA_PIECE).unwrap(),
                None => f.data.to_vec(),
            };
            assert_eq!(bytes, p.data.to_vec());
            back.extend(bytes);
        }
        assert_eq!(back, data);
    }

    /// A send cancelled while it waits is no longer counted as waiting.
    #[tokio::test]
    async fn a_cancelled_wait_is_uncounted() {
        let n = Arc::new(AtomicU32::new(0));
        let task = tokio::spawn({
            let n = n.clone();
            async move {
                let _waiting = Counted::new(&n);
                std::future::pending::<()>().await;
            }
        });
        while n.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
        task.abort();
        let _ = task.await;
        assert_eq!(n.load(Ordering::SeqCst), 0);
    }

    /// On tokio's paused clock no time passes between the takes, so the
    /// wait is exact however slow the machine is (#1000).
    #[tokio::test(start_paused = true)]
    async fn bucket_bursts_at_most_one_second_after_idle_at_low_limits() {
        let mut b = Bucket::new(1000);
        // Idle for a minute: the bucket refills to one second of rate, not more.
        b.last -= Duration::from_secs(60);
        assert_eq!(b.take(1000), Duration::ZERO);
        assert_eq!(b.take(1000), Duration::from_secs(1));
        // At high limits the burst stays at most 1 MiB.
        let mut b = Bucket::new(1 << 30);
        b.last -= Duration::from_secs(60);
        assert_eq!(b.take(MAX_BURST), Duration::ZERO);
        assert!(b.take(1 << 20) > Duration::ZERO);
    }

    fn digest(lens: &[u32]) -> FileDigest {
        let mut off = 0;
        let chunks = lens
            .iter()
            .map(|&len| {
                let c = ChunkRecord {
                    offset: off,
                    len,
                    hash: [0; 32],
                };
                off += len as u64;
                c
            })
            .collect();
        FileDigest {
            size: off,
            hash: [0; 32],
            chunks,
        }
    }

    fn spans(r: Vec<Range>) -> Vec<(usize, usize)> {
        r.into_iter().map(|r| (r.first, r.last)).collect()
    }

    #[test]
    fn gap_starts_new_range() {
        let d = digest(&[10; 6]);
        assert_eq!(
            spans(split_ranges(&[0, 1, 3, 4, 5], &d, &BTreeMap::new(), 1000)),
            [(0, 1), (3, 5)]
        );
    }

    #[test]
    fn oversize_chunk_goes_alone() {
        let d = digest(&[10, 50, 10]);
        assert_eq!(
            spans(split_ranges(&[0, 1, 2], &d, &BTreeMap::new(), 20)),
            [(0, 0), (1, 1), (2, 2)]
        );
    }

    #[test]
    fn exact_threshold_fits_one_more_does_not() {
        let d = digest(&[10; 5]);
        assert_eq!(
            spans(split_ranges(&[0, 1, 2, 3, 4], &d, &BTreeMap::new(), 20)),
            [(0, 1), (2, 3), (4, 4)]
        );
    }

    #[test]
    fn unsorted_duplicates_are_normalised_before_splitting() {
        // send_chunks sorts and dedups before calling split_ranges; mirror that.
        let d = digest(&[10; 4]);
        let mut idx = vec![3usize, 1, 0, 1, 3];
        idx.sort_unstable();
        idx.dedup();
        assert_eq!(
            spans(split_ranges(&idx, &d, &BTreeMap::new(), 1000)),
            [(0, 1), (3, 3)]
        );
    }

    /// A chunk the receiver holds part of starts a run of its own, from
    /// where its bytes end; the chunks after it may join that run. A count
    /// that is not less than the chunk is ignored.
    #[test]
    fn a_held_chunk_starts_its_own_range_after_its_held_bytes() {
        let d = digest(&[10; 5]);
        let held = BTreeMap::from([(2, 4), (4, 10)]);
        let r = split_ranges(&[0, 1, 2, 3, 4], &d, &held, 1000);
        let got: Vec<(usize, usize, u32)> = r.iter().map(|r| (r.first, r.last, r.skip)).collect();
        assert_eq!(got, [(0, 1, 0), (2, 4, 4)]);
        // The threshold counts only the bytes still to send.
        let r = split_ranges(&[2, 3], &d, &BTreeMap::from([(2, 5)]), 15);
        assert_eq!(spans(r), [(2, 3)]);
    }

    /// Bytes go out in pieces of at most `DATA_PIECE`, in order.
    #[test]
    fn a_chunk_goes_out_in_pieces() {
        let data: Vec<u8> = (0..DATA_PIECE * 2 + 5).map(|i| i as u8).collect();
        let frames = pieces(data.clone());
        let lens: Vec<u64> = frames.iter().map(|(_, n)| *n).collect();
        assert_eq!(lens, [DATA_PIECE as u64, DATA_PIECE as u64, 5]);
        let joined: Vec<u8> = frames.into_iter().flat_map(|(f, _)| f.data).collect();
        assert_eq!(joined, data);
        assert_eq!(pieces(vec![1, 2, 3]).len(), 1);
    }
}

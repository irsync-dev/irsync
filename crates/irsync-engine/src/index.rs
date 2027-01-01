//! Persistent SQLite index: cached file metadata and chunk hashes, partial-file
//! progress, and opaque session rows. Local only; crash-safe via WAL and
//! transactions around every multi-statement write.

use crate::fs::paths::RelPath;
use crate::telemetry::meter::{Activity, Meter};
use irsync_proto::chunk::{ChunkRecord, FileDigest, CHUNK_PARAMS};
use irsync_proto::index::v1::{PartialRanges, Range, RangeSet};
use irsync_proto::v1::{FileEntry, Hash};
use prost::Message;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Condvar, LockResult, Mutex, MutexGuard, TryLockError, TryLockResult};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const SCHEMA_VERSION: i64 = 2;

/// The SQLite library's version, for the debug report.
pub fn sqlite_version() -> &'static str {
    rusqlite::version()
}

/// One value of an index's `meta` table. A blob is reported by its size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MetaValue {
    Int(i64),
    Text(String),
    Bytes(usize),
}

/// What [`inspect_file`] found in an index file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileReport {
    /// The canonical root the index was made for, if it records one.
    pub root: Option<PathBuf>,
    /// The other `meta` entries, in key order.
    pub meta: Vec<(String, MetaValue)>,
    /// Table name and row count, for each table.
    pub rows: Vec<(String, u64)>,
}

/// The canonical root and the other `meta` values, and how many rows
/// each table holds, read from the index file at `file`. It opens the
/// file read-only and writes nothing; a lock held by another process
/// longer than `busy` is an error.
pub fn inspect_file(file: &Path, busy: Duration) -> Result<FileReport> {
    use rusqlite::types::ValueRef;
    let conn = Connection::open_with_flags(file, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    conn.busy_timeout(busy)?;
    let mut root = None;
    let mut meta = Vec::new();
    {
        let mut stmt = conn.prepare("SELECT key, value FROM meta ORDER BY key")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let key: String = r.get(0)?;
            let value = match r.get_ref(1)? {
                ValueRef::Integer(i) => MetaValue::Int(i),
                ValueRef::Text(t) => MetaValue::Text(String::from_utf8_lossy(t).into_owned()),
                ValueRef::Real(f) => MetaValue::Text(f.to_string()),
                ValueRef::Null => MetaValue::Text(String::new()),
                ValueRef::Blob(b) if key == "root_path" => {
                    root = Some(PathBuf::from(crate::platform::bytes_to_os(b)?));
                    continue;
                }
                ValueRef::Blob(b) => MetaValue::Bytes(b.len()),
            };
            if key != "root_path" {
                meta.push((key, value));
            }
        }
    }
    let mut counts = Vec::new();
    for table in [
        "entries",
        "chunks",
        "partials",
        "sessions",
        "session_entries",
    ] {
        let n: i64 = conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))?;
        counts.push((table.to_string(), n as u64));
    }
    Ok(FileReport {
        root,
        meta,
        rows: counts,
    })
}

#[derive(Debug, thiserror::Error)]
pub enum IndexError {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("decode: {0}")]
    Decode(#[from] prost::DecodeError),
    #[error("index was built with different chunking parameters")]
    ChunkParamsChanged,
    #[error("index schema version differs from this build")]
    SchemaVersionChanged,
    #[error("invalid argument: {0}")]
    BadArgument(&'static str),
    #[error("corrupt index: {0}")]
    Corrupt(&'static str),
    #[error(transparent)]
    NoPlace(#[from] crate::config::paths::NoPlace),
}

pub type Result<T> = std::result::Result<T, IndexError>;

/// The index's read-only queries, on whichever connection holds them: the
/// writer's ([`Index`]) or one of a handle's readers ([`IndexHandle::read`]).
pub struct Reader<'a> {
    conn: &'a Connection,
}

impl Reader<'_> {
    pub fn get_entry(&self, path: &RelPath) -> Result<Option<IndexEntry>> {
        let p = path.as_bytes();
        let row = self
            .conn
            .prepare_cached(
                "SELECT kind, size, mtime_sec, mtime_nsec, ctime_sec, ctime_nsec, inode, dev,
                        mode, uid, gid, nlink, rdev, link_target, sparse, whole_hash, has_digest,
                        id
                 FROM entries WHERE path = ?1",
            )?
            .query_row([p], |r| {
                let whole: Option<Vec<u8>> = r.get(15)?;
                let has_digest: bool = r.get(16)?;
                Ok((
                    FileEntry {
                        path: p.to_vec(),
                        kind: r.get(0)?,
                        size: r.get::<_, i64>(1)? as u64,
                        mtime_sec: r.get(2)?,
                        mtime_nsec: r.get(3)?,
                        inode: r.get::<_, i64>(6)? as u64,
                        dev: r.get::<_, i64>(7)? as u64,
                        mode: r.get(8)?,
                        uid: r.get(9)?,
                        gid: r.get(10)?,
                        nlink: r.get(11)?,
                        rdev: r.get::<_, i64>(12)? as u64,
                        link_target: r.get(13)?,
                        sparse: r.get(14)?,
                        whole_hash: whole.clone().map(|bytes| Hash { bytes }),
                        // A stored plan holds ids the receiver already localized.
                        user: String::new(),
                        group: String::new(),
                    },
                    (r.get::<_, i64>(4)?, r.get::<_, u32>(5)?),
                    whole,
                    has_digest,
                    r.get::<_, i64>(17)?,
                ))
            })
            .optional()?;
        let Some((entry, ctime, whole, has_digest, id)) = row else {
            return Ok(None);
        };
        let digest = match whole.filter(|_| has_digest) {
            None => None,
            Some(w) => {
                let mut st = self.conn.prepare_cached(
                    "SELECT offset, len, hash FROM chunks WHERE entry_id = ?1 ORDER BY idx",
                )?;
                let chunks = st
                    .query_map([id], |r| {
                        Ok((
                            r.get::<_, i64>(0)? as u64,
                            r.get::<_, u32>(1)?,
                            r.get::<_, Vec<u8>>(2)?,
                        ))
                    })?
                    .map(|c| {
                        let (offset, len, h) = c?;
                        Ok(ChunkRecord {
                            offset,
                            len,
                            hash: arr(h, "chunk hash")?,
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                Some(FileDigest {
                    size: entry.size,
                    hash: arr(w, "whole hash")?,
                    chunks,
                })
            }
        };
        Ok(Some(IndexEntry {
            entry,
            ctime,
            digest,
        }))
    }
    /// Every path holding this content. Not indexed (nothing on a
    /// transfer's path asks): a scan of the entries.
    pub fn find_paths_by_whole_hash(&self, hash: &[u8; 32]) -> Result<Vec<RelPath>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT path FROM entries WHERE whole_hash = ?1 ORDER BY path")?;
        let rows = st.query_map([&hash[..]], |r| r.get::<_, Vec<u8>>(0))?;
        rows.map(|r| relpath(&r?)).collect()
    }

    /// Any file holding a chunk with this hash, and the chunk's offset in it.
    pub fn find_chunk(&self, hash: &[u8; 32]) -> Result<Option<(RelPath, u64)>> {
        Ok(self
            .find_chunks(hash, None, 1)?
            .pop()
            .map(|h| (h.path, h.offset)))
    }

    /// The statements prepared on this connection that SQLite has
    /// re-prepared since, with how often. A statement whose plan depends on
    /// a bound value (`?2 IS NULL OR ...`, `LIMIT ?3`) is re-prepared on
    /// every new binding, which costs more than the lookup it serves; tests
    /// check that none is.
    #[cfg(feature = "test-hooks")]
    // A call into SQLite through rusqlite, not into the operating system,
    // so it stays here rather than in the platform module.
    #[allow(unsafe_code)]
    pub fn reprepared(&self) -> Vec<(String, i32)> {
        use rusqlite::ffi;
        let mut out = Vec::new();
        // SAFETY: `handle` is this open connection's raw pointer; `self`
        // is borrowed for the whole walk and a rusqlite `Connection` is not
        // `Sync`, so no other thread uses it meanwhile. The statements
        // `sqlite3_next_stmt` lists stay prepared (in rusqlite's cache)
        // while the connection is borrowed, since nothing here finalizes
        // one. `sqlite3_sql` is not null for a statement rusqlite prepared
        // (always with prepare_v2 or v3), and the text stays valid until
        // the statement is finalized; it is copied out before the next
        // call. Only SQL text and counters are read.
        unsafe {
            let db = self.conn.handle();
            let mut st = ffi::sqlite3_next_stmt(db, std::ptr::null_mut());
            while !st.is_null() {
                let n = ffi::sqlite3_stmt_status(st, ffi::SQLITE_STMTSTATUS_REPREPARE, 0);
                if n > 0 {
                    let sql = std::ffi::CStr::from_ptr(ffi::sqlite3_sql(st));
                    out.push((sql.to_string_lossy().into_owned(), n));
                }
                st = ffi::sqlite3_next_stmt(db, st);
            }
        }
        out
    }

    /// Up to `limit` files holding a chunk with this hash, by entry id;
    /// with `after`, only ids above it (the next page: the last holder's
    /// [`ChunkHolder::entry_id`]).
    pub fn find_chunks(
        &self,
        hash: &[u8; 32],
        after: Option<i64>,
        limit: usize,
    ) -> Result<Vec<ChunkHolder>> {
        // The cursor and limit are spelled into the statement (one cached
        // statement each): SQLite re-prepares a statement whose plan depends
        // on a bound parameter (`?2 IS NULL OR ...`, `LIMIT ?3`) on every
        // new binding, which costs more than the lookup.
        let cursor = if after.is_some() {
            "AND c.entry_id > ?2"
        } else {
            ""
        };
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT e.path, MIN(c.offset), e.inode, e.size, c.entry_id FROM chunks c
             JOIN entries e ON e.id = c.entry_id
             WHERE c.hash = ?1 {cursor}
             GROUP BY c.entry_id ORDER BY c.entry_id LIMIT {limit}"
        ))?;
        let row = |r: &rusqlite::Row<'_>| {
            Ok((
                r.get::<_, Vec<u8>>(0)?,
                r.get::<_, i64>(1)? as u64,
                r.get::<_, i64>(2)? as u64,
                r.get::<_, i64>(3)? as u64,
                r.get::<_, i64>(4)?,
            ))
        };
        let rows: Vec<_> = match after {
            Some(id) => st.query_map(params![&hash[..], id], row)?,
            None => st.query_map(params![&hash[..]], row)?,
        }
        .collect::<rusqlite::Result<_>>()?;
        rows.into_iter()
            .map(|(p, offset, inode, size, entry_id)| {
                Ok(ChunkHolder {
                    path: relpath(&p)?,
                    offset,
                    inode,
                    size,
                    entry_id,
                })
            })
            .collect()
    }

    pub fn partial(&self, path: &RelPath) -> Result<Option<Partial>> {
        let row = self
            .conn
            .prepare_cached(
                "SELECT expected_hash, size, ranges, updated_at FROM partials WHERE path = ?1",
            )?
            .query_row([path.as_bytes()], |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, i64>(1)? as u64,
                    r.get::<_, Vec<u8>>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            })
            .optional()?;
        row.map(|(h, size, ranges, updated_at)| {
            let stored = PartialRanges::decode(&ranges[..])?;
            Ok(Partial {
                expected_hash: arr(h, "partial hash")?,
                size,
                ranges: RangeSet {
                    ranges: stored.ranges,
                },
                held: stored.held,
                updated_at,
            })
        })
        .transpose()
    }
}

/// An entry to write with [`IndexHandle::queue_entry`].
#[derive(Debug, Clone)]
pub struct NewEntry {
    pub path: RelPath,
    pub entry: FileEntry,
    pub ctime: (i64, u32),
    pub digest: Option<FileDigest>,
}

/// The statements of [`Index::put_entry`], inside the caller's transaction.
fn write_entry(
    conn: &Connection,
    path: &RelPath,
    entry: &FileEntry,
    ctime: (i64, u32),
    digest: Option<&FileDigest>,
) -> Result<()> {
    let p = path.as_bytes();
    let whole = entry
        .whole_hash
        .as_ref()
        .map(|h| h.bytes.clone())
        .or_else(|| digest.map(|d| d.hash.to_vec()));
    if let Some(w) = &whole {
        if w.len() != 32 {
            return Err(IndexError::BadArgument("whole_hash must be 32 bytes"));
        }
    }
    if let Some(d) = digest {
        if whole.as_deref() != Some(&d.hash[..]) {
            return Err(IndexError::BadArgument(
                "whole_hash differs from digest hash",
            ));
        }
    }
    // An upsert, not a replace: a path already indexed keeps its row and
    // id, so its chunk rows stay where they are; a new one takes the next
    // id, after the last, which keeps the walk's order on disk.
    let upsert = "INSERT INTO entries (path, kind, size, mtime_sec, mtime_nsec,
          ctime_sec, ctime_nsec, inode, dev, mode, uid, gid, nlink, rdev, link_target, sparse,
          whole_hash, has_digest)
        VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)
        ON CONFLICT (path) DO UPDATE SET kind = excluded.kind, size = excluded.size,
          mtime_sec = excluded.mtime_sec, mtime_nsec = excluded.mtime_nsec,
          ctime_sec = excluded.ctime_sec, ctime_nsec = excluded.ctime_nsec,
          inode = excluded.inode, dev = excluded.dev, mode = excluded.mode,
          uid = excluded.uid, gid = excluded.gid, nlink = excluded.nlink,
          rdev = excluded.rdev, link_target = excluded.link_target,
          sparse = excluded.sparse, whole_hash = excluded.whole_hash,
          has_digest = excluded.has_digest";
    // Looked up first: a path not indexed yet has no chunk rows to delete,
    // and the delete is the costly part (below).
    let known: Option<i64> = conn
        .prepare_cached("SELECT id FROM entries WHERE path = ?1")?
        .query_row([p], |r| r.get(0))
        .optional()?;
    conn.prepare_cached(upsert)?.execute(params![
        p,
        entry.kind,
        entry.size as i64,
        entry.mtime_sec,
        entry.mtime_nsec,
        ctime.0,
        ctime.1,
        entry.inode as i64,
        entry.dev as i64,
        entry.mode,
        entry.uid,
        entry.gid,
        entry.nlink,
        entry.rdev as i64,
        entry.link_target,
        entry.sparse,
        whole,
        digest.is_some(),
    ])?;
    // Not `RETURNING id`: SQLite gathers what that returns in a temporary
    // table with a page cache of its own, set up and torn down for every
    // entry (see [`put_chunks`]).
    let chunks = digest.map_or(&[][..], |d| &d.chunks[..]);
    match known {
        Some(id) => put_chunks(conn, id, chunks),
        None => {
            let id = conn.last_insert_rowid();
            let mut st = conn.prepare_cached(
                "INSERT INTO chunks (entry_id, idx, offset, len, hash) VALUES (?1,?2,?3,?4,?5)",
            )?;
            for (i, c) in chunks.iter().enumerate() {
                st.execute(params![id, i as i64, c.offset as i64, c.len, &c.hash[..]])?;
            }
            Ok(())
        }
    }
}

/// Makes the chunk rows of entry `id` (already indexed) `chunks`, row by
/// row: those that differ are written, those past the new last one deleted.
/// Not one `DELETE ... WHERE entry_id = ?`: with the foreign key on
/// `chunks`, SQLite deletes several rows by way of a temporary table with
/// a page cache of its own, set up and torn down for every entry. On musl
/// that cache (about 88 KiB) came fresh from the kernel and went back each
/// time: most of what writing an entry cost. A file written again with the
/// same content writes no chunk row at all.
fn put_chunks(conn: &Connection, id: i64, chunks: &[ChunkRecord]) -> Result<()> {
    let old: Vec<(i64, i64, i64, Vec<u8>)> = conn
        .prepare_cached(
            "SELECT idx, offset, len, hash FROM chunks WHERE entry_id = ?1 ORDER BY idx",
        )?
        .query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<rusqlite::Result<_>>()?;
    // In index order, so row `i` is chunk `i` (the rows are 0..n).
    let same = |i: usize, c: &ChunkRecord| {
        old.get(i).is_some_and(|(idx, offset, len, hash)| {
            *idx == i as i64
                && *offset == c.offset as i64
                && *len == i64::from(c.len)
                && hash[..] == c.hash[..]
        })
    };
    let mut put = conn.prepare_cached(
        "INSERT INTO chunks (entry_id, idx, offset, len, hash) VALUES (?1,?2,?3,?4,?5)
         ON CONFLICT (entry_id, idx) DO UPDATE SET
           offset = excluded.offset, len = excluded.len, hash = excluded.hash",
    )?;
    for (i, c) in chunks.iter().enumerate() {
        if !same(i, c) {
            put.execute(params![id, i as i64, c.offset as i64, c.len, &c.hash[..]])?;
        }
    }
    let mut del = conn.prepare_cached("DELETE FROM chunks WHERE entry_id = ?1 AND idx = ?2")?;
    for (idx, ..) in old.iter().filter(|o| o.0 >= chunks.len() as i64) {
        del.execute(params![id, idx])?;
    }
    Ok(())
}

/// Shared handle; async callers lock it inside `spawn_blocking`. A handle
/// with a meter times the waits for a lock another task holds, and for
/// [`IndexHandle::flush`], as [`Activity::IndexWait`].
#[derive(Clone)]
pub struct IndexHandle {
    inner: Arc<Mutex<Index>>,
    meter: Option<Arc<Meter>>,
    // The fields drop in this order. The read connections close first:
    // SQLite removes the WAL only when the last connection to close is the
    // writer's, which the thread closes once the last handle is gone.
    readers: Arc<Readers>,
    /// The thread that writes queued entries.
    writer: Arc<WriterThread>,
}

/// The writer thread and its queue. Told to finish and waited for once every
/// handle is dropped, so its connection is closed (and the WAL removed)
/// before the process can exit.
struct WriterThread {
    queue: Arc<Queue>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for WriterThread {
    fn drop(&mut self) {
        self.queue.lock().closed = true;
        self.queue.work.notify_one();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// A write the writer thread makes.
enum Write {
    Put(Box<NewEntry>),
    /// [`Index::remove_entry_if`].
    Remove {
        path: RelPath,
        inode: u64,
        size: u64,
    },
    /// [`Index::remove_entry`].
    Forget(RelPath),
}

/// Work for the writer thread. Not a channel: that wakes the thread for
/// every write, only to add it to a batch that is not due yet, and on a push
/// of small files those wake-ups cost more than the queue itself.
#[derive(Default)]
struct Queue {
    waiting: Mutex<Waiting>,
    work: Condvar,
}

/// What waits for the writer thread.
#[derive(Default)]
struct Waiting {
    /// In the order they were queued.
    writes: VecDeque<Write>,
    /// Each answered once the writes queued before it are made: how many of
    /// those still wait.
    flushes: Vec<(usize, mpsc::Sender<()>)>,
    /// Every handle is gone: write what is left and end.
    closed: bool,
    /// The writer thread is gone (it panicked).
    dead: bool,
}

impl Waiting {
    /// Queues `w`. Whether the writer thread has to be woken for it: it
    /// sleeps until a first write, and then until its batch is due or full.
    fn push(&mut self, w: Write) -> bool {
        self.writes.push_back(w);
        matches!(self.writes.len(), 1 | BATCH)
    }

    /// Whether the batch is written now rather than at the end of [`LINGER`].
    fn due(&self) -> bool {
        self.writes.len() >= BATCH || !self.flushes.is_empty() || self.closed
    }
}

impl Queue {
    fn lock(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The next batch, once it is due: what queued up within [`LINGER`] of
    /// its first write, with the flushes to answer once it is written. None
    /// once every handle is gone and the queue is empty.
    fn next_batch(&self) -> Option<(Vec<Write>, Vec<mpsc::Sender<()>>)> {
        let idle = |q: &mut Waiting| q.writes.is_empty() && !q.due();
        let q = self
            .work
            .wait_while(self.lock(), idle)
            .unwrap_or_else(|e| e.into_inner());
        let (mut q, _) = self
            .work
            .wait_timeout_while(q, LINGER, |q| !q.due())
            .unwrap_or_else(|e| e.into_inner());
        if q.writes.is_empty() && q.flushes.is_empty() {
            return None;
        }
        let n = q.writes.len().min(BATCH);
        let batch = q.writes.drain(..n).collect();
        let mut written = Vec::new();
        for (before, done) in std::mem::take(&mut q.flushes) {
            match before.checked_sub(n) {
                None | Some(0) => written.push(done),
                Some(left) => q.flushes.push((left, done)),
            }
        }
        Some((batch, written))
    }
}

/// Marks the queue's writer thread as gone when it ends, also by a panic, so
/// no one queues for it or waits for it any more.
struct Gone<'a>(&'a Queue);

impl Drop for Gone<'_> {
    fn drop(&mut self) {
        let mut q = self.0.lock();
        q.dead = true;
        q.flushes.clear();
    }
}

/// At most this many writes per transaction, so the writer thread never holds
/// the index lock for long.
const BATCH: usize = 1024;

/// How long the writer thread waits for more writes before committing a
/// batch that nothing waits for. A commit writes every page it touches in
/// full, and each new chunk hash lands on a random page: short batches write
/// the same pages again and again (ADR-0024, decision 15). Each commit also
/// empties every read connection's page cache. Until the commit, lookups do
/// not see the entries, and a crash loses them (they are hashed again).
const LINGER: Duration = Duration::from_millis(500);

/// The WAL is copied into the database once it holds this many pages
/// (16 MB; SQLite's own default is 1,000). Each copy writes a page once,
/// however often it changed since the last one.
const CHECKPOINT_PAGES: i64 = 4000;

/// The writer thread: writes the queued entries in batches of what queued
/// up within [`LINGER`] of the first, one transaction each, at once when a
/// flush waits for them. Ends once every handle is gone and the queue is
/// empty.
fn write_queued(index: Arc<Mutex<Index>>, queue: Arc<Queue>) {
    let _gone = Gone(&queue);
    while let Some((batch, flushes)) = queue.next_batch() {
        if !batch.is_empty() {
            write_batch(&index, &batch);
        }
        for done in flushes {
            let _ = done.send(());
        }
    }
}

/// Makes `batch` in one transaction; if that fails, write by write, so one
/// bad entry costs only itself. The index is a cache: failures are logged.
fn write_batch(index: &Mutex<Index>, batch: &[Write]) {
    let mut ix = index.lock().unwrap_or_else(|e| e.into_inner());
    if apply_all(&mut ix.conn, batch).is_ok() {
        return;
    }
    for w in batch {
        if let Err(err) = apply_all(&mut ix.conn, std::slice::from_ref(w)) {
            let path = match w {
                Write::Put(e) => &e.path,
                Write::Remove { path, .. } | Write::Forget(path) => path,
            };
            tracing::warn!(?path, error = %err, "updating the index failed");
        }
    }
}

/// `writes`, in one transaction.
fn apply_all(conn: &mut Connection, writes: &[Write]) -> Result<()> {
    let tx = conn.transaction()?;
    for w in writes {
        apply(&tx, w)?;
    }
    tx.commit()?;
    Ok(())
}

/// One queued write, inside the caller's transaction.
fn apply(conn: &Connection, w: &Write) -> Result<()> {
    match w {
        Write::Put(e) => write_entry(conn, &e.path, &e.entry, e.ctime, e.digest.as_ref()),
        Write::Remove { path, inode, size } => remove_entry_if(conn, path, *inode, *size),
        Write::Forget(path) => remove_entry(conn, path),
    }
}

/// The statements of [`Index::remove_entry`].
fn remove_entry(conn: &Connection, path: &RelPath) -> Result<()> {
    let p = path.as_bytes();
    let id: Option<i64> = conn
        .prepare_cached("SELECT id FROM entries WHERE path = ?1")?
        .query_row([p], |r| r.get(0))
        .optional()?;
    if let Some(id) = id {
        // Row by row, as in [`put_chunks`].
        put_chunks(conn, id, &[])?;
        conn.prepare_cached("DELETE FROM entries WHERE id = ?1")?
            .execute([id])?;
    }
    Ok(())
}

/// The statements of [`Index::remove_entry_if`].
fn remove_entry_if(conn: &Connection, path: &RelPath, inode: u64, size: u64) -> Result<()> {
    let args = params![path.as_bytes(), inode as i64, size as i64];
    let id: Option<i64> = conn
        .prepare_cached("SELECT id FROM entries WHERE path = ?1 AND inode = ?2 AND size = ?3")?
        .query_row(args, |r| r.get(0))
        .optional()?;
    if let Some(id) = id {
        // Row by row, as in [`put_chunks`].
        put_chunks(conn, id, &[])?;
        conn.prepare_cached("DELETE FROM entries WHERE id = ?1")?
            .execute([id])?;
    }
    Ok(())
}

/// Bytes of the database file each connection reads through a shared
/// memory map rather than its own page cache: every commit empties the
/// cache of every other connection, and refilling it from the map is cheap.
/// (Nothing shrinks an index file, which a map would not survive.)
const MMAP_SIZE: i64 = 256 << 20;

/// At most this many read connections per index.
const READERS: usize = 8;

/// A handle's read-only connections to the index file, opened as needed.
struct Readers {
    file: PathBuf,
    /// Idle connections, and how many are open in all.
    idle: Mutex<(Vec<Connection>, usize)>,
    freed: Condvar,
}

/// Keeps SQLite from choosing a query plan by the values bound to a
/// statement (its "query planner stability guarantee"). Since SQLite 3.54 a
/// plan can depend on the value bound in `col = ?`, and every
/// sqlite3_clear_bindings() then expires the statement. rusqlite's
/// statement cache calls that on each return, so each lookup with a join
/// or an ORDER BY would be prepared again;
/// `lookups_are_never_re_prepared` catches it.
fn stable_plans(conn: &Connection) -> rusqlite::Result<()> {
    conn.set_db_config(
        rusqlite::config::DbConfig::SQLITE_DBCONFIG_ENABLE_QPSG,
        true,
    )?;
    Ok(())
}

impl Readers {
    fn get(&self) -> Result<Connection> {
        let mut g = self.idle.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(c) = g.0.pop() {
                return Ok(c);
            }
            if g.1 < READERS {
                g.1 += 1;
                drop(g);
                let opened = Connection::open_with_flags(
                    &self.file,
                    rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
                        | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
                )
                .and_then(|c| {
                    c.busy_timeout(Duration::from_secs(5))?;
                    stable_plans(&c)?;
                    c.pragma_update(None, "mmap_size", MMAP_SIZE)?;
                    Ok(c)
                });
                if opened.is_err() {
                    self.idle.lock().unwrap_or_else(|e| e.into_inner()).1 -= 1;
                    self.freed.notify_one();
                }
                return Ok(opened?);
            }
            g = self.freed.wait(g).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn put(&self, c: Connection) {
        self.idle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .0
            .push(c);
        self.freed.notify_one();
    }

    /// Closes `c` instead of returning it, making room for a new one.
    fn discard(&self, c: Connection) {
        drop(c);
        self.idle.lock().unwrap_or_else(|e| e.into_inner()).1 -= 1;
        self.freed.notify_one();
    }
}

/// Lookups a [`BatchReader`] makes in one read transaction, at most.
const BATCH_LOOKUPS: u32 = 256;

/// How long a [`BatchReader`] keeps one read transaction, at most.
const BATCH_AGE: Duration = Duration::from_millis(100);

/// A read connection for a run of lookups, such as one per file of a
/// walk, made in shared read transactions (#1392). In WAL mode each
/// transaction takes and drops SQLite's shared-memory locks, which cost
/// more than a lookup by path: one per lookup took a fifth of a re-sync's
/// time. A transaction ends after [`BATCH_LOOKUPS`] lookups, after
/// [`BATCH_AGE`], and at [`BatchReader::pause`], so lookups still see
/// newer commits soon and the writer's checkpoints are not held back for
/// long. Seeing a commit late costs only a cache miss.
pub struct BatchReader {
    pool: Arc<Readers>,
    conn: Option<Connection>,
    /// When the open transaction began, and its lookups so far.
    open: Option<(std::time::Instant, u32)>,
    /// How long a transaction may stay open: [`BATCH_AGE`], but for tests.
    max_age: Duration,
}

impl BatchReader {
    /// Runs `f` in the current read transaction, or a new one.
    /// Blocking; waits when all [`READERS`] are in use.
    pub fn read<T>(&mut self, f: impl FnOnce(&Reader<'_>) -> Result<T>) -> Result<T> {
        if let Some((since, n)) = self.open {
            if n >= BATCH_LOOKUPS || since.elapsed() >= self.max_age {
                self.pause();
            }
        }
        if self.conn.is_none() {
            self.conn = Some(self.pool.get()?);
        }
        let conn = self.conn.as_ref().expect("taken above");
        match &mut self.open {
            Some((_, n)) => *n += 1,
            None => {
                conn.execute_batch("BEGIN")?;
                self.open = Some((std::time::Instant::now(), 1));
            }
        }
        f(&Reader { conn })
    }

    /// Ends the read transaction and returns the connection to the pool,
    /// as before a wait of unknown length.
    pub fn pause(&mut self) {
        let Some(conn) = self.conn.take() else { return };
        if self.open.take().is_some() {
            let _ = conn.execute_batch("COMMIT");
        }
        if conn.is_autocommit() {
            self.pool.put(conn);
        } else {
            // Still in a transaction: not fit for another lookup.
            self.pool.discard(conn);
        }
    }
}

impl Drop for BatchReader {
    fn drop(&mut self) {
        self.pause();
    }
}

/// Returns a read connection to its pool, also when the reader panics.
struct Lent<'a> {
    pool: &'a Readers,
    conn: Option<Connection>,
}

impl Drop for Lent<'_> {
    fn drop(&mut self) {
        if let Some(c) = self.conn.take() {
            self.pool.put(c);
        }
    }
}

impl IndexHandle {
    pub fn new(index: Index) -> IndexHandle {
        let readers = Arc::new(Readers {
            file: index.file.clone(),
            idle: Mutex::default(),
            freed: Condvar::new(),
        });
        let inner = Arc::new(Mutex::new(index));
        let queue = Arc::new(Queue::default());
        let (index, jobs) = (inner.clone(), queue.clone());
        let thread = std::thread::Builder::new()
            .name("irsync-index".into())
            .spawn(move || write_queued(index, jobs))
            .expect("spawn the index writer thread");
        IndexHandle {
            inner,
            meter: None,
            readers,
            writer: Arc::new(WriterThread {
                queue,
                thread: Some(thread),
            }),
        }
    }

    /// The same index, its lock waits timed on `meter`.
    pub fn metered(&self, meter: Arc<Meter>) -> IndexHandle {
        IndexHandle {
            inner: self.inner.clone(),
            meter: Some(meter),
            readers: self.readers.clone(),
            writer: self.writer.clone(),
        }
    }

    /// Runs `f` on a read-only connection of its own: lookups neither wait
    /// for the index lock nor hold it, and see what writers have committed.
    /// Blocking; waits when all [`READERS`] are in use.
    pub fn read<T>(&self, f: impl FnOnce(&Reader<'_>) -> Result<T>) -> Result<T> {
        let lent = Lent {
            pool: &self.readers,
            conn: Some(self.readers.get()?),
        };
        let conn = lent.conn.as_ref().expect("lent until dropped");
        f(&Reader { conn })
    }

    /// A reader for a run of lookups in shared read transactions; see
    /// [`BatchReader`].
    pub fn batch_reader(&self) -> BatchReader {
        BatchReader {
            pool: self.readers.clone(),
            conn: None,
            open: None,
            max_age: BATCH_AGE,
        }
    }

    /// Queues `e` for the writer thread to write like [`Index::put_entry`],
    /// without waiting for it: lookups see it once it is written, and
    /// [`IndexHandle::flush`] waits for that.
    pub fn queue_entry(&self, e: NewEntry) {
        self.queue(Write::Put(Box::new(e)));
    }

    /// Queues [`Index::remove_entry_if`] for the writer thread, without
    /// waiting for it, like [`IndexHandle::queue_entry`].
    pub fn queue_removal(&self, path: RelPath, inode: u64, size: u64) {
        self.queue(Write::Remove { path, inode, size });
    }

    /// Queues [`Index::remove_entry`] (the file was deleted), like
    /// [`IndexHandle::queue_entry`].
    pub(crate) fn queue_forget(&self, path: RelPath) {
        self.queue(Write::Forget(path));
    }

    fn queue(&self, w: Write) {
        let queue = &self.writer.queue;
        let mut q = queue.lock();
        if q.dead {
            // Written here instead.
            drop(q);
            write_batch(&self.inner, &[w]);
            return;
        }
        let wake = q.push(w);
        drop(q);
        if wake {
            queue.work.notify_one();
        }
    }

    /// Waits until every entry queued before the call is written (or its
    /// write failed and was logged). Blocking.
    pub fn flush(&self) {
        let (done, written) = mpsc::channel();
        let queue = &self.writer.queue;
        let mut q = queue.lock();
        if q.dead {
            return;
        }
        let before = q.writes.len();
        q.flushes.push((before, done));
        drop(q);
        queue.work.notify_one();
        let _waiting = self.meter.as_deref().map(|m| m.start(Activity::IndexWait));
        let _ = written.recv();
    }

    pub fn try_lock(&self) -> TryLockResult<MutexGuard<'_, Index>> {
        self.inner.try_lock()
    }

    pub fn lock(&self) -> LockResult<MutexGuard<'_, Index>> {
        match self.inner.try_lock() {
            Ok(g) => return Ok(g),
            Err(TryLockError::Poisoned(e)) => return Err(e),
            Err(TryLockError::WouldBlock) => {}
        }
        let _waiting = self.meter.as_deref().map(|m| m.start(Activity::IndexWait));
        self.inner.lock()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct IndexEntry {
    pub entry: FileEntry,
    pub ctime: (i64, u32),
    pub digest: Option<FileDigest>,
}

/// A file holding a chunk: the chunk's first offset in it, and the inode
/// and size its entry records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkHolder {
    pub path: RelPath,
    pub offset: u64,
    pub inode: u64,
    pub size: u64,
    /// The cursor for [`Reader::find_chunks`]' next page.
    pub entry_id: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Partial {
    pub expected_hash: [u8; 32],
    pub size: u64,
    pub ranges: RangeSet,
    /// Chunks not verified yet whose first bytes are in the `.part`:
    /// offset is the chunk's, length the bytes written.
    pub held: Vec<Range>,
    /// Unix seconds of the last progress update; stored as given.
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRow {
    pub id: [u8; 16],
    pub key: Vec<u8>,
    pub plan: Vec<u8>,
    pub progress: Vec<u8>,
    pub created_at: i64,
    pub updated_at: i64,
    /// The EndpointId of the client that owns the session (daemon only);
    /// empty when not recorded (on the client, or a row written before the
    /// column existed).
    pub owner: Vec<u8>,
    /// The plan's entries (encoded `PlanEntry`s) by their position in the plan.
    pub entries: Vec<(u64, Vec<u8>)>,
}

/// What [`Index::update_session`] did.
#[derive(Debug, PartialEq, Eq)]
pub enum Updated {
    /// Written; the id of a session evicted for holding the same key.
    Saved(Option<[u8; 16]>),
    /// The session has no row: nothing was written.
    Missing,
}

enum SessionBy {
    Id,
    Key,
}

pub struct Index {
    conn: Connection,
    /// The database file, for a handle's read connections.
    file: PathBuf,
}

/// Seconds since the Unix epoch, as the index stores times (0 if the
/// clock is set before it).
pub(crate) fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// The time `age` ago, in [`now_secs`]'s seconds.
pub(crate) fn cutoff(age: Duration) -> i64 {
    now_secs().saturating_sub(age.as_secs().min(i64::MAX as u64) as i64)
}

/// The canonical path an index for `root` is keyed by. A root that does not
/// exist yet (a dry run's destination) or any more (`irsync gc` of a removed
/// root) is its nearest existing ancestor, canonical, with the missing
/// names after it: the path it has once created. Anything else that stops
/// the path resolving is an error rather than a key for the path as given.
fn canonical_root(root: &Path) -> std::io::Result<PathBuf> {
    let lexical = crate::platform::Platform::CURRENT.resolves_paths_lexically();
    if lexical {
        // Each `..` must leave a directory that is there, as on Unix
        // (Windows would drop it with the name before it, unseen).
        let mut before = PathBuf::new();
        for c in root.components() {
            if c == std::path::Component::ParentDir {
                let dir = if before.as_os_str().is_empty() {
                    Path::new(".")
                } else {
                    &before
                };
                if !crate::platform::native_path(dir)?.is_dir() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        format!("{}: no such directory to leave with ..", dir.display()),
                    ));
                }
            }
            before.push(c);
        }
    }
    // As every platform open reads it (on Unix the path as it is).
    let abs = std::path::absolute(&*crate::platform::native_path(root)?)?;
    let mut missing = Vec::new();
    let mut cur = abs.as_path();
    loop {
        match std::fs::canonicalize(cur) {
            Ok(base) => {
                // A missing name below a file (Unix says so itself).
                if lexical && !missing.is_empty() && !base.is_dir() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::NotADirectory,
                        format!("{} is not a directory", base.display()),
                    ));
                }
                return Ok(missing.iter().rev().fold(base, |p, name| p.join(name)));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // `file_name` is `None` for a path ending in `..`, which
                // cannot be resolved without the directory it leaves.
                let (Some(parent), Some(name)) = (cur.parent(), cur.file_name()) else {
                    return Err(e);
                };
                missing.push(name);
                cur = parent;
            }
            Err(e) => return Err(e),
        }
    }
}

fn arr<const N: usize>(b: Vec<u8>, what: &'static str) -> Result<[u8; N]> {
    b.try_into().map_err(|_| IndexError::Corrupt(what))
}

fn relpath(b: &[u8]) -> Result<RelPath> {
    RelPath::new(b).map_err(|_| IndexError::Corrupt("invalid path"))
}

/// Attaches the version 1 index `file` as `v1`; false (logged) if it cannot
/// be. Read only: nothing is written to it.
fn attach_v1(conn: &Connection, file: &Path) -> bool {
    let Some(name) = file.to_str() else {
        return false;
    };
    match conn.execute("ATTACH DATABASE ?1 AS v1", [name]) {
        Ok(_) => true,
        Err(e) => {
            tracing::warn!(file = %file.display(), error = %e, "cannot read the old index");
            false
        }
    }
}

/// Copies the partial files and sessions of the attached `v1` index into
/// the new one, inside its creating transaction, so a transfer cut off
/// before an upgrade still resumes. A failure is logged: the copy is a
/// convenience, and the new index is complete without it.
fn copy_from_v1(tx: &rusqlite::Transaction<'_>) {
    let copy = "INSERT OR IGNORE INTO partials (path, expected_hash, size, ranges, updated_at)
          SELECT path, expected_hash, size, ranges, updated_at FROM v1.partials;
        INSERT OR IGNORE INTO sessions (id, key, plan, progress, created_at, updated_at)
          SELECT id, key, plan, progress, created_at, updated_at FROM v1.sessions;";
    if let Err(e) = tx.execute_batch(copy) {
        tracing::warn!(error = %e, "copying partial files and sessions from the old index failed");
    }
}

/// Writes the session's row (not its plan entries), evicting a session of
/// another id that holds the same key; returns the evicted id.
fn write_session_row(tx: &rusqlite::Transaction<'_>, s: &SessionRow) -> Result<Option<Vec<u8>>> {
    let evicted: Option<Vec<u8>> = tx
        .prepare_cached("SELECT id FROM sessions WHERE key = ?1 AND id != ?2")?
        .query_row(params![s.key, &s.id[..]], |r| r.get(0))
        .optional()?;
    tx.prepare_cached("DELETE FROM sessions WHERE key = ?1 AND id != ?2")?
        .execute(params![s.key, &s.id[..]])?;
    tx.prepare_cached(
        "INSERT INTO sessions (id, key, plan, progress, created_at, updated_at, owner)
         VALUES (?1,?2,?3,?4,?5,?6,?7)
         ON CONFLICT(id) DO UPDATE SET key=excluded.key, plan=excluded.plan,
           progress=excluded.progress, created_at=excluded.created_at,
           updated_at=excluded.updated_at, owner=excluded.owner",
    )?
    .execute(params![
        &s.id[..],
        s.key,
        s.plan,
        s.progress,
        s.created_at,
        s.updated_at,
        (!s.owner.is_empty()).then_some(&s.owner)
    ])?;
    Ok(evicted)
}

/// Writes `s.entries`, each replacing the entry at its position.
fn write_session_entries(tx: &rusqlite::Transaction<'_>, s: &SessionRow) -> Result<()> {
    let mut st = tx.prepare_cached(
        "INSERT INTO session_entries (session, pos, entry) VALUES (?1, ?2, ?3)
         ON CONFLICT(session, pos) DO UPDATE SET entry = excluded.entry",
    )?;
    for (pos, entry) in &s.entries {
        st.execute(params![
            &s.id[..],
            i64::try_from(*pos).unwrap_or(i64::MAX),
            entry
        ])?;
    }
    Ok(())
}

impl Index {
    /// The read-only queries on this connection.
    pub fn reader(&self) -> Reader<'_> {
        Reader { conn: &self.conn }
    }

    pub fn get_entry(&self, path: &RelPath) -> Result<Option<IndexEntry>> {
        self.reader().get_entry(path)
    }

    pub fn find_paths_by_whole_hash(&self, hash: &[u8; 32]) -> Result<Vec<RelPath>> {
        self.reader().find_paths_by_whole_hash(hash)
    }

    /// Any file holding a chunk with this hash, and the chunk's offset in it.
    pub fn find_chunk(&self, hash: &[u8; 32]) -> Result<Option<(RelPath, u64)>> {
        self.reader().find_chunk(hash)
    }

    pub fn open(state_dir: &Path, root: &Path) -> Result<Index> {
        let state_dir = crate::config::paths::require_state_dir(state_dir)?;
        let canon = canonical_root(root)?;
        let h = blake3::hash(&crate::platform::os_to_bytes(canon.as_os_str()));
        let name: String = h.as_bytes()[..16]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let dir = state_dir.join("index");
        // The index holds the names and hashes of every file in the tree:
        // its directory is for the owner only, also one made by an older
        // build.
        crate::fs::private::create_dir_all(&dir)?;
        crate::platform::set_mode_path_following(&dir, 0o700)?;
        // One file per schema version: an older build keeps its own, and
        // the two never see each other's tables.
        let file = dir.join(format!("{name}.v{SCHEMA_VERSION}.sqlite"));
        let v1 = dir.join(format!("{name}.sqlite"));
        let mut conn = Connection::open(&file)?;
        // First: switching to WAL takes a lock another process may hold.
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "wal_autocheckpoint", CHECKPOINT_PAGES)?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "mmap_size", MMAP_SIZE)?;
        stable_plans(&conn)?;
        // Every transaction on this connection writes, several after a
        // read: take the write lock up front, so another process's commit
        // in between is waited out rather than failing the upgrade.
        conn.set_transaction_behavior(rusqlite::TransactionBehavior::Immediate);
        // Every statement is cached; this many are in use.
        conn.set_prepared_statement_cache_capacity(64);
        let mut ix = Index { conn, file };
        ix.init(v1.is_file().then_some(v1.as_path()))?;
        // `meta.value` is declared INTEGER but SQLite is dynamically typed:
        // `root_path` is stored (and read back) as a BLOB of the path bytes.
        // Remember which root this (hash-named) file belongs to, so `irsync gc` can find it.
        ix.conn
            .prepare_cached("INSERT OR IGNORE INTO meta (key, value) VALUES ('root_path', ?1)")?
            .execute([crate::platform::os_to_bytes(canon.as_os_str())])?;
        Ok(ix)
    }

    /// Whether `file` is an index file of this schema version; any other
    /// `*.sqlite` file in the index directory is one an older build wrote.
    pub fn is_current_file(file: &Path) -> bool {
        file.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with(&format!(".v{SCHEMA_VERSION}.sqlite")))
    }

    /// Deletes the index file `file`, with its WAL and shared-memory files,
    /// unless a connection has it open (another process's too): false then.
    /// For files of other schema versions, which this build never opens.
    pub fn remove_unused(file: &Path) -> Result<bool> {
        let conn = Connection::open_with_flags(file, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        // In WAL mode an exclusive transaction alone lets readers in; in
        // exclusive locking mode it is refused while any other connection
        // has the file open, idle ones included. Held until `conn` closes.
        conn.pragma_update(None, "locking_mode", "EXCLUSIVE")?;
        match conn.execute_batch("BEGIN EXCLUSIVE") {
            Ok(()) => {}
            Err(rusqlite::Error::SqliteFailure(e, _))
                if matches!(
                    e.code,
                    rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
                ) =>
            {
                return Ok(false);
            }
            Err(e) => return Err(e.into()),
        }
        let mut conn = Some(conn);
        for suffix in ["", "-wal", "-shm"] {
            let mut name = file.as_os_str().to_owned();
            name.push(suffix);
            let mut removed = std::fs::remove_file(&name);
            if removed.as_ref().is_err_and(crate::fs::transient::is_in_use) {
                // Windows removes no file another handle holds without
                // sharing delete, as SQLite opens it: this connection's own
                // handle included. Closed, the file is removed now unless
                // another connection still has it open, and then it is in
                // use and kept. (Unix removes an open file: never here.)
                if conn.take().is_some() {
                    removed = std::fs::remove_file(&name);
                }
                if suffix.is_empty() && removed.as_ref().is_err_and(crate::fs::transient::is_in_use)
                {
                    return Ok(false);
                }
            }
            match removed {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        drop(conn);
        Ok(true)
    }

    /// The canonical root recorded in the index file at `file`, if any
    /// (indexes from before the key existed have none).
    pub fn root_of_file(file: &Path) -> Result<Option<std::path::PathBuf>> {
        let conn = Connection::open_with_flags(file, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let v: Option<Vec<u8>> = conn
            .prepare_cached("SELECT value FROM meta WHERE key = 'root_path'")?
            .query_row([], |r| r.get(0))
            .optional()?;
        Ok(
            v.map(|b| crate::platform::bytes_to_os(&b).map(std::path::PathBuf::from))
                .transpose()?,
        )
    }

    /// When garbage collection last walked this root (seconds since the epoch).
    pub fn last_gc_at(&self) -> Result<Option<i64>> {
        Ok(self
            .conn
            .prepare_cached("SELECT value FROM meta WHERE key = 'last_gc_at'")?
            .query_row([], |r| r.get(0))
            .optional()?)
    }

    pub fn set_last_gc_at(&mut self, secs: i64) -> Result<()> {
        self.conn
            .prepare_cached("INSERT OR REPLACE INTO meta (key, value) VALUES ('last_gc_at', ?1)")?
            .execute([secs])?;
        Ok(())
    }

    /// Every session row (for GC reference checks).
    pub fn all_sessions(&self) -> Result<Vec<SessionRow>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT id FROM sessions ORDER BY created_at")?;
        let ids = st
            .query_map([], |r| r.get::<_, Vec<u8>>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut out = Vec::new();
        for id in ids {
            if let Some(s) = self.load_session(SessionBy::Id, &id)? {
                out.push(s);
            }
        }
        Ok(out)
    }

    pub fn into_handle(self) -> IndexHandle {
        IndexHandle::new(self)
    }

    /// Creates the tables if they are missing. A new file takes the partial
    /// files and sessions of `v1`, the root's index of schema version 1, if
    /// there is one (its entries are not taken: they are hashed again).
    fn init(&mut self, v1: Option<&Path>) -> Result<()> {
        // Attached outside the transaction, as SQLite requires; read only
        // when this file turns out to be new.
        let attached = v1.is_some_and(|f| attach_v1(&self.conn, f));
        let res = self.create(attached);
        if attached {
            let _ = self.conn.execute_batch("DETACH DATABASE v1");
        }
        res
    }

    fn create(&mut self, v1_attached: bool) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS entries (
               id INTEGER PRIMARY KEY, path BLOB NOT NULL UNIQUE,
               kind INTEGER NOT NULL, size INTEGER NOT NULL,
               mtime_sec INTEGER NOT NULL, mtime_nsec INTEGER NOT NULL,
               ctime_sec INTEGER NOT NULL, ctime_nsec INTEGER NOT NULL,
               inode INTEGER NOT NULL, dev INTEGER NOT NULL, mode INTEGER NOT NULL,
               uid INTEGER NOT NULL, gid INTEGER NOT NULL, nlink INTEGER NOT NULL,
               rdev INTEGER NOT NULL, link_target BLOB NOT NULL, sparse INTEGER NOT NULL,
               whole_hash BLOB, has_digest INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS chunks (
               entry_id INTEGER NOT NULL REFERENCES entries(id) ON DELETE CASCADE,
               idx INTEGER NOT NULL, offset INTEGER NOT NULL, len INTEGER NOT NULL,
               hash BLOB NOT NULL, PRIMARY KEY (entry_id, idx)) WITHOUT ROWID;
             CREATE INDEX IF NOT EXISTS chunks_hash_entry ON chunks(hash, entry_id);
             CREATE TABLE IF NOT EXISTS partials (
               path BLOB PRIMARY KEY, expected_hash BLOB NOT NULL, size INTEGER NOT NULL,
               ranges BLOB NOT NULL, updated_at INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS sessions (
               id BLOB PRIMARY KEY, key BLOB NOT NULL UNIQUE, plan BLOB NOT NULL,
               progress BLOB NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
               owner BLOB);
             CREATE TABLE IF NOT EXISTS session_entries (
               session BLOB NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
               pos INTEGER NOT NULL, entry BLOB NOT NULL,
               PRIMARY KEY (session, pos)) WITHOUT ROWID;",
        )?;
        // An index made before sessions recorded their owner gets the
        // column; its rows keep NULL there. An older irsync names its
        // columns, so it still reads and writes this table.
        let has_owner = tx
            .prepare_cached("SELECT 1 FROM pragma_table_info('sessions') WHERE name = 'owner'")?
            .exists([])?;
        if !has_owner {
            tx.execute_batch("ALTER TABLE sessions ADD COLUMN owner BLOB")?;
        }
        let have_v: Option<i64> = tx
            .prepare_cached("SELECT value FROM meta WHERE key = 'schema_version'")?
            .query_row([], |r| r.get(0))
            .optional()?;
        match have_v {
            None => {
                tx.prepare_cached("INSERT INTO meta (key, value) VALUES ('schema_version', ?1)")?
                    .execute([SCHEMA_VERSION])?;
                if v1_attached {
                    copy_from_v1(&tx);
                }
            }
            Some(v) if v != SCHEMA_VERSION => return Err(IndexError::SchemaVersionChanged),
            Some(_) => {}
        }
        tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        let want = [
            ("chunk_min", CHUNK_PARAMS.min as i64),
            ("chunk_avg", CHUNK_PARAMS.avg as i64),
            ("chunk_max", CHUNK_PARAMS.max as i64),
        ];
        for (k, v) in want {
            let have: Option<i64> = tx
                .prepare_cached("SELECT value FROM meta WHERE key = ?1")?
                .query_row([k], |r| r.get(0))
                .optional()?;
            match have {
                None => {
                    tx.prepare_cached("INSERT INTO meta (key, value) VALUES (?1, ?2)")?
                        .execute(params![k, v])?;
                }
                Some(h) if h != v => return Err(IndexError::ChunkParamsChanged),
                Some(_) => {}
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Replaces the entry and its chunk rows atomically. `whole_hash` is taken
    /// from `entry`, falling back to `digest.hash`.
    pub fn put_entry(
        &mut self,
        path: &RelPath,
        entry: &FileEntry,
        ctime: (i64, u32),
        digest: Option<&FileDigest>,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        write_entry(&tx, path, entry, ctime, digest)?;
        tx.commit()?;
        Ok(())
    }

    /// Forgets the entry at `path` and its chunk rows if it still describes
    /// the file with this inode and size (one recorded since, for a new file
    /// at the path, stays).
    pub fn remove_entry_if(&mut self, path: &RelPath, inode: u64, size: u64) -> Result<()> {
        let tx = self.conn.transaction()?;
        remove_entry_if(&tx, path, inode, size)?;
        tx.commit()?;
        Ok(())
    }

    /// Every entry's path, kind, inode and size.
    pub fn entry_identities(&self) -> Result<Vec<(RelPath, i32, u64, u64)>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT path, kind, inode, size FROM entries ORDER BY path")?;
        let rows = st.query_map([], |r| {
            Ok((
                r.get::<_, Vec<u8>>(0)?,
                r.get::<_, i32>(1)?,
                r.get::<_, i64>(2)? as u64,
                r.get::<_, i64>(3)? as u64,
            ))
        })?;
        rows.map(|r| {
            let (p, kind, inode, size) = r?;
            Ok((relpath(&p)?, kind, inode, size))
        })
        .collect()
    }

    /// Forgets the entry at `path` and its chunk rows (its file is gone or
    /// was replaced).
    pub fn remove_entry(&mut self, path: &RelPath) -> Result<()> {
        let tx = self.conn.transaction()?;
        remove_entry(&tx, path)?;
        tx.commit()?;
        Ok(())
    }

    pub fn partial(&self, path: &RelPath) -> Result<Option<Partial>> {
        self.reader().partial(path)
    }

    pub fn put_partial(&mut self, path: &RelPath, p: &Partial) -> Result<()> {
        self.conn
            .prepare_cached(
                "INSERT OR REPLACE INTO partials (path, expected_hash, size, ranges, updated_at)
             VALUES (?1,?2,?3,?4,?5)",
            )?
            .execute(params![
                path.as_bytes(),
                &p.expected_hash[..],
                p.size as i64,
                PartialRanges {
                    ranges: p.ranges.ranges.clone(),
                    held: p.held.clone(),
                }
                .encode_to_vec(),
                p.updated_at
            ])?;
        Ok(())
    }

    pub fn remove_partial(&mut self, path: &RelPath) -> Result<()> {
        self.conn
            .prepare_cached("DELETE FROM partials WHERE path = ?1")?
            .execute([path.as_bytes()])?;
        Ok(())
    }

    /// Every destination with a partial record, whatever its age.
    pub fn partial_paths(&self) -> Result<Vec<RelPath>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT path FROM partials ORDER BY path")?;
        let rows = st.query_map([], |r| r.get::<_, Vec<u8>>(0))?;
        rows.map(|r| relpath(&r?)).collect()
    }

    pub fn partials_older_than(&self, age: Duration) -> Result<Vec<RelPath>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT path FROM partials WHERE updated_at <= ?1 ORDER BY path")?;
        let rows = st.query_map([cutoff(age)], |r| r.get::<_, Vec<u8>>(0))?;
        rows.map(|r| relpath(&r?)).collect()
    }

    /// Upsert by id; newest wins on `key`. If a row with a different id holds the
    /// same `key` it is evicted, and its id is returned (`None` if nothing was evicted).
    /// The session's plan entries become exactly `s.entries`.
    pub fn save_session(&mut self, s: &SessionRow) -> Result<Option<[u8; 16]>> {
        let tx = self.conn.transaction()?;
        let evicted = write_session_row(&tx, s)?;
        tx.prepare_cached("DELETE FROM session_entries WHERE session = ?1")?
            .execute([&s.id[..]])?;
        write_session_entries(&tx, s)?;
        tx.commit()?;
        evicted.map(|id| arr(id, "session id")).transpose()
    }

    /// Like [`Index::save_session`], but writes only the plan entries in
    /// `s.entries` and keeps the session's others. A session with no row
    /// (removed or replaced since it was saved) is left alone:
    /// [`Updated::Missing`], and it has to be saved whole.
    pub fn update_session(&mut self, s: &SessionRow) -> Result<Updated> {
        let tx = self.conn.transaction()?;
        let exists = tx
            .prepare_cached("SELECT 1 FROM sessions WHERE id = ?1")?
            .exists([&s.id[..]])?;
        if !exists {
            return Ok(Updated::Missing);
        }
        let evicted = write_session_row(&tx, s)?;
        write_session_entries(&tx, s)?;
        tx.commit()?;
        Ok(Updated::Saved(
            evicted.map(|id| arr(id, "session id")).transpose()?,
        ))
    }

    /// Replaces the stored progress of session `id`; a session with no row
    /// is left alone.
    pub fn set_session_progress(&mut self, id: &[u8; 16], progress: &[u8]) -> Result<()> {
        self.conn
            .prepare_cached("UPDATE sessions SET progress = ?2 WHERE id = ?1")?
            .execute(params![&id[..], progress])?;
        Ok(())
    }

    pub fn load_session_by_id(&self, id: &[u8; 16]) -> Result<Option<SessionRow>> {
        self.load_session(SessionBy::Id, &id[..])
    }

    pub fn load_session_by_key(&self, key: &[u8]) -> Result<Option<SessionRow>> {
        self.load_session(SessionBy::Key, key)
    }

    fn load_session(&self, by: SessionBy, v: &[u8]) -> Result<Option<SessionRow>> {
        let sql = match by {
            SessionBy::Id => {
                "SELECT id, key, plan, progress, created_at, updated_at, owner
                 FROM sessions WHERE id = ?1"
            }
            SessionBy::Key => {
                "SELECT id, key, plan, progress, created_at, updated_at, owner
                 FROM sessions WHERE key = ?1"
            }
        };
        let row = self
            .conn
            .query_row(sql, [v], |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    SessionRow {
                        id: [0; 16],
                        key: r.get(1)?,
                        plan: r.get(2)?,
                        progress: r.get(3)?,
                        created_at: r.get(4)?,
                        updated_at: r.get(5)?,
                        owner: r.get::<_, Option<Vec<u8>>>(6)?.unwrap_or_default(),
                        entries: Vec::new(),
                    },
                ))
            })
            .optional()?;
        row.map(|(id, mut s)| {
            let mut st = self.conn.prepare_cached(
                "SELECT pos, entry FROM session_entries WHERE session = ?1 ORDER BY pos",
            )?;
            s.entries = st
                .query_map([&id[..]], |r| {
                    Ok((u64::try_from(r.get::<_, i64>(0)?).unwrap_or(0), r.get(1)?))
                })?
                .collect::<std::result::Result<_, _>>()?;
            s.id = arr(id, "session id")?;
            Ok(s)
        })
        .transpose()
    }

    /// Keeps the `keep` most recently written sessions of `owner` and
    /// deletes its older ones, returning their ids. Of sessions written in
    /// the same second, the one stored first counts as older. A session in `live` is
    /// neither counted nor deleted.
    pub fn trim_sessions_of(
        &mut self,
        owner: &[u8],
        live: &std::collections::HashSet<[u8; 16]>,
        keep: usize,
    ) -> Result<Vec<[u8; 16]>> {
        let tx = self.conn.transaction()?;
        let ids = {
            let mut st = tx.prepare_cached(
                "SELECT id FROM sessions WHERE owner = ?1
                 ORDER BY updated_at DESC, created_at DESC, rowid DESC",
            )?;
            let rows = st.query_map([owner], |r| r.get::<_, Vec<u8>>(0))?;
            rows.map(|r| arr(r?, "session id"))
                .collect::<Result<Vec<[u8; 16]>>>()?
        };
        let drop: Vec<[u8; 16]> = ids
            .into_iter()
            .filter(|id| !live.contains(id))
            .skip(keep)
            .collect();
        for id in &drop {
            tx.prepare_cached("DELETE FROM sessions WHERE id = ?1")?
                .execute([&id[..]])?;
        }
        tx.commit()?;
        Ok(drop)
    }

    pub fn delete_sessions_older_than(&mut self, age: Duration) -> Result<Vec<[u8; 16]>> {
        let tx = self.conn.transaction()?;
        let ids = {
            let mut st = tx.prepare_cached("SELECT id FROM sessions WHERE updated_at <= ?1")?;
            let rows = st.query_map([cutoff(age)], |r| r.get::<_, Vec<u8>>(0))?;
            rows.map(|r| arr(r?, "session id"))
                .collect::<Result<Vec<_>>>()?
        };
        for id in &ids {
            tx.prepare_cached("DELETE FROM sessions WHERE id = ?1")?
                .execute([&id[..]])?;
        }
        tx.commit()?;
        Ok(ids)
    }

    /// How many sessions `delete_sessions_older_than(age)` would remove.
    pub(crate) fn count_sessions_older_than(&self, age: Duration) -> Result<u32> {
        Ok(self
            .conn
            .prepare_cached("SELECT COUNT(*) FROM sessions WHERE updated_at <= ?1")?
            .query_row([cutoff(age)], |r| r.get(0))?)
    }

    /// Removes one session row (a finished session). Returns whether it existed.
    pub fn delete_session(&mut self, id: &[u8; 16]) -> Result<bool> {
        let n = self
            .conn
            .prepare_cached("DELETE FROM sessions WHERE id = ?1")?
            .execute([&id[..]])?;
        Ok(n > 0)
    }
}

#[cfg(test)]
mod queue_tests {
    use super::*;

    fn write() -> Write {
        Write::Forget(RelPath::new(b"f").unwrap())
    }

    #[test]
    fn the_writer_is_woken_once_per_batch_not_per_write() {
        let mut q = Waiting::default();
        let woken: Vec<usize> = (1..=BATCH + 10).filter(|_| q.push(write())).collect();
        assert_eq!(woken, [1, BATCH]);
    }

    #[test]
    fn a_flush_waits_for_the_writes_before_it_and_no_others() {
        let q = Queue::default();
        let (done, _written) = mpsc::channel();
        {
            let mut w = q.lock();
            (0..BATCH + 1).for_each(|_| {
                w.push(write());
            });
            w.flushes.push((BATCH + 1, done));
            (0..2 * BATCH).for_each(|_| {
                w.push(write());
            });
        }
        let (batch, flushes) = q.next_batch().unwrap();
        assert_eq!((batch.len(), flushes.len()), (BATCH, 0));
        let (batch, flushes) = q.next_batch().unwrap();
        assert_eq!((batch.len(), flushes.len()), (BATCH, 1));
        assert!(q.lock().flushes.is_empty());
    }

    #[test]
    fn a_closed_queue_hands_out_what_is_left_then_ends() {
        let q = Queue::default();
        q.lock().push(write());
        q.lock().closed = true;
        assert_eq!(q.next_batch().unwrap().0.len(), 1);
        assert!(q.next_batch().is_none());
    }

    #[test]
    fn writes_and_flushes_still_work_once_the_writer_thread_is_gone() {
        let root = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("f"), b"x").unwrap();
        let h = IndexHandle::new(Index::open(state.path(), root.path()).unwrap());
        drop(Gone(&h.writer.queue));
        let path = RelPath::new(b"f").unwrap();
        let (entry, ctime) = crate::fs::meta::lstat_entry_with_ctime(root.path(), &path).unwrap();
        h.queue_entry(NewEntry {
            path: path.clone(),
            entry,
            ctime,
            digest: None,
        });
        h.flush();
        assert!(h.read(|r| r.get_entry(&path)).unwrap().is_some());
    }

    #[test]
    fn a_batch_reader_sees_new_writes_after_a_pause_and_lends_its_connection_back() {
        let root = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("f"), b"x").unwrap();
        let h = IndexHandle::new(Index::open(state.path(), root.path()).unwrap());
        let path = RelPath::new(b"f").unwrap();
        let mut b = h.batch_reader();
        // Only the pause may end the transaction, however slow the machine.
        b.max_age = Duration::MAX;
        assert!(b.read(|r| r.get_entry(&path)).unwrap().is_none());
        // Held in an open read transaction, with the connection.
        assert_eq!(h.readers.idle.lock().unwrap().0.len(), 0);
        let (entry, ctime) = crate::fs::meta::lstat_entry_with_ctime(root.path(), &path).unwrap();
        h.queue_entry(NewEntry {
            path: path.clone(),
            entry,
            ctime,
            digest: None,
        });
        h.flush();
        // The open transaction still reads its snapshot.
        assert!(b.read(|r| r.get_entry(&path)).unwrap().is_none());
        b.pause();
        assert_eq!(h.readers.idle.lock().unwrap().0.len(), 1);
        assert!(b.read(|r| r.get_entry(&path)).unwrap().is_some());
        drop(b);
        let idle = h.readers.idle.lock().unwrap();
        assert_eq!((idle.0.len(), idle.1), (1, 1));
        assert!(idle.0[0].is_autocommit());
    }

    #[test]
    fn a_batch_reader_starts_a_new_transaction_after_its_lookups() {
        let root = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("f"), b"x").unwrap();
        let h = IndexHandle::new(Index::open(state.path(), root.path()).unwrap());
        let path = RelPath::new(b"f").unwrap();
        let mut b = h.batch_reader();
        // Only the lookups may end the transaction, however slow the machine.
        b.max_age = Duration::MAX;
        for _ in 0..BATCH_LOOKUPS {
            b.read(|r| r.get_entry(&path)).unwrap();
        }
        let (entry, ctime) = crate::fs::meta::lstat_entry_with_ctime(root.path(), &path).unwrap();
        h.queue_entry(NewEntry {
            path: path.clone(),
            entry,
            ctime,
            digest: None,
        });
        h.flush();
        assert!(b.read(|r| r.get_entry(&path)).unwrap().is_some());
    }

    #[test]
    fn a_batch_reader_starts_a_new_transaction_after_its_age_limit() {
        let root = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("f"), b"x").unwrap();
        let h = IndexHandle::new(Index::open(state.path(), root.path()).unwrap());
        let path = RelPath::new(b"f").unwrap();
        let mut b = h.batch_reader();
        assert_eq!(b.max_age, BATCH_AGE);
        // Every transaction is too old by the next lookup.
        b.max_age = Duration::ZERO;
        assert!(b.read(|r| r.get_entry(&path)).unwrap().is_none());
        let (entry, ctime) = crate::fs::meta::lstat_entry_with_ctime(root.path(), &path).unwrap();
        h.queue_entry(NewEntry {
            path: path.clone(),
            entry,
            ctime,
            digest: None,
        });
        h.flush();
        assert!(b.read(|r| r.get_entry(&path)).unwrap().is_some());
    }
}

#[cfg(test)]
mod inspect_tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn index_file(state: &Path) -> PathBuf {
        std::fs::read_dir(state.join("index"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| Index::is_current_file(p))
            .unwrap()
    }

    #[test]
    fn inspect_file_reports_root_meta_and_rows() {
        let root = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("f"), b"x").unwrap();
        let mut idx = Index::open(state.path(), root.path()).unwrap();
        let path = RelPath::new(b"f").unwrap();
        let (entry, ctime) = crate::fs::meta::lstat_entry_with_ctime(root.path(), &path).unwrap();
        idx.put_entry(&path, &entry, ctime, None).unwrap();
        drop(idx);
        let r = inspect_file(&index_file(state.path()), Duration::from_secs(1)).unwrap();
        assert_eq!(r.root, Some(std::fs::canonicalize(root.path()).unwrap()));
        assert_eq!(r.rows[0], ("entries".to_string(), 1));
        assert_eq!(r.rows.len(), 5);
        assert!(r
            .meta
            .iter()
            .any(|(k, v)| k == "schema_version" && *v == MetaValue::Int(SCHEMA_VERSION)));
        assert!(r.meta.iter().all(|(k, _)| k != "root_path"));
    }

    #[test]
    fn inspect_file_busy_gives_error() {
        let root = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        drop(Index::open(state.path(), root.path()).unwrap());
        let file = index_file(state.path());
        let holder = Connection::open(&file).unwrap();
        // The index runs in WAL mode, where readers are never blocked; go back
        // to a rollback journal so an exclusive lock does block them.
        holder
            .execute_batch("PRAGMA journal_mode=DELETE; BEGIN EXCLUSIVE")
            .unwrap();
        let t = Instant::now();
        let r = inspect_file(&file, Duration::from_millis(100));
        assert!(r.is_err());
        assert!(t.elapsed() < Duration::from_secs(2));
    }
}

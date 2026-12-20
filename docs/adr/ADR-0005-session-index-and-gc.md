# ADR-0005: Keep session state in one SQLite index per export root, keyed by entry id

- **Status:** Accepted
- **Date:** 2026-10-17
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-engine`, `irsync-proto`, `irsync-daemon`, `irsync-client`, `irsync-cli`, `area:protocol`, `area:daemon`, `area:client`, `area:perf`
- **Issues:** [#126](https://github.com/irsync-dev/irsync/issues/126), [#222](https://github.com/irsync-dev/irsync/issues/222), [#381](https://github.com/irsync-dev/irsync/issues/381), [#445](https://github.com/irsync-dev/irsync/issues/445), [#455](https://github.com/irsync-dev/irsync/issues/455)
- **Pull requests:** [#42](https://github.com/irsync-dev/irsync/pull/42), [#45](https://github.com/irsync-dev/irsync/pull/45), [#100](https://github.com/irsync-dev/irsync/pull/100), [#165](https://github.com/irsync-dev/irsync/pull/165), [#182](https://github.com/irsync-dev/irsync/pull/182),
  [#217](https://github.com/irsync-dev/irsync/pull/217), [#263](https://github.com/irsync-dev/irsync/pull/263), [#306](https://github.com/irsync-dev/irsync/pull/306), [#309](https://github.com/irsync-dev/irsync/pull/309), [#424](https://github.com/irsync-dev/irsync/pull/424), [#452](https://github.com/irsync-dev/irsync/pull/452)
- **Supersedes:** none

This ADR is written after the fact. It gathers what the original design
(`docs/superpowers/specs/2026-10-17-irsync-design.md`), the rulings log
(`docs/IRSYNC_DECISIONS.md`) and the entry-id design
(`docs/superpowers/specs/2026-11-16-index-entry-ids-design.md`) said about
the index; those files no longer exist. It covers the walk and the quick
check, the SQLite file each root gets, what its rows hold, how they came to
be keyed by an entry id, and the garbage collection of leftovers. Rulings
keep their old numbers ("was R2") so that older citations can be traced.

## Summary

Each side keeps one crash-safe SQLite database per root in its state
directory. It holds the stat and hashes of every file irsync has hashed,
the progress of partial files, and dormant sessions as opaque protobuf
blobs. Hashes are a cache, never a precondition: a file whose stat matches
its row is not read. Since 2026-11-16 a file's chunk rows are keyed by a
counter id instead of the path, which made the end-of-session flush for
long paths take 30% of its former time. Leftover `.part` files, stale rows
and old sessions are collected by a walk that runs at most once in 24
hours per root.

## Context

[ADR-0001](ADR-0001-sessions-that-outlive-connections.md) makes a sync a
session that outlives its connections. That needs state on disk on both
sides: what the plan is, how far each file got, and what is already known
about the tree. rsync keeps none of this, so every restart pays for the
whole scan and every delta again.

The forces:

- **No slower than rsync.** On first contact with an existing multi-TB
  mirror, irsync must do what rsync does: stat both trees and read nothing
  that matches. A design that needs hashes before it can start would break
  that.
- **Crash safety.** A killed process or a power cut must leave state that
  the next run can use.
- **A directory's mtime says nothing about its files' contents.** So a full
  stat walk of the tree is still needed for each session; subtrees cannot
  be skipped.
- **Several processes share one state directory.** The client, the daemon,
  `irsync index` and `irsync gc` may open the same database at once.
- **Layering.** The index should not depend on the engine's types, and the
  stored session should be readable by an implementation that is not
  written in Rust.

### Requirements

- Must: the index survives a crash at any point.
- Must: a listing never reads a file only to hash it.
- Must: a row never describes another path's file. The sender trusts a
  row whose stat matches, so a mixed-up row would fail that file's
  transfer.
- Must: the index never makes up a digest for a row that has none.
- Must: nothing a live or resumable session still needs is collected.
- Must: no full walk before every sync only to look for leftovers.
- Must (from 2026-11-16): a new build never changes a file an older build
  may have open, and no upgrade stops a sync or a daemon export with an
  error.
- Should: first bytes move within seconds of the start on trees of hundreds
  of thousands of files.

### Out of scope

- The session model itself, and the version-two outlook:
  [ADR-0001](ADR-0001-sessions-that-outlive-connections.md).
- How files are cut into chunks, the listing exchange and the planner's
  messages:
  [ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md).
- Who may resume a session, and how a resumed session checks its plan
  again: [ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md).
- The cap on dormant sessions one client key may leave on a daemon
  (`max_dormant_sessions_per_key`, [#217](https://github.com/irsync-dev/irsync/pull/217)):
  [ADR-0013](ADR-0013-bounded-queues-and-peer-limits.md).
- Removal of irsync's own temporaries by a delete pass:
  [ADR-0008](ADR-0008-deletion-during-transfer.md).
- Thread and worker counts of the walk and the hashers:
  [ADR-0024](ADR-0024-performance-and-durability-defaults.md).
- Hashing an export's files ahead of time over the admin service:
  [ADR-0037](ADR-0037-admin-service.md).

## Options considered

### The store (2026-10-17)

The original design named two stores and left the choice to the builder,
as long as the index was crash-safe.

#### Option 1: SQLite through `rusqlite`, bundled

- **Good:** crash-safe; the author's call in the design.
- **Bad:** Not recorded at the time. The design called `redb` "a
  pure-Rust store", which points at the one drawback: bundled SQLite is
  C code in the build.
- **Cost to build / to reverse:** Not recorded at the time.

Chosen.

#### Option 2: `redb`

- **Good:** a pure-Rust store.
- **Bad:** Not recorded at the time.

Not taken. The design allowed it "if the builder prefers"; the builder
kept SQLite. (`redb` is in the workspace today, but only for `fileset`:
see [ADR-0017](ADR-0017-fileset-walk-hash-and-stores.md).)

### Where an index lives on the daemon (was R13)

#### Option 1: One index per export root, session paths prefixed

Chosen. GC, partials and resume all resolve against the export root, and
hashes cached by one session are reused by the next.

#### Option 2: One index per session root

Rejected: a session rooted in a subdirectory of an export would get an
index of its own, and none of the above would be shared.

### The key of an index row (2026-11-16, [#45](https://github.com/irsync-dev/irsync/pull/45))

Both of the first two were built and measured with
`crates/irsync/benches/index.rs`. The numbers are under "How we know it
works".

#### Option 1: A counter id, with a unique index on `path`

The path is stored twice: in the row and in its unique index. New files
get increasing ids in the order they are written, which is the walk's
sorted order, so a batch of writes lands on a few neighbouring pages.

- **Good:** faster than the path-keyed schema for every tree measured; for
  long paths the flush takes 30% of the former time.
- **Bad:** the database for long paths is 40% of the former size, not the
  third the decision rule asked for.

Chosen.

#### Option 2: A 64-bit hash of the path as the id

The path is stored once, and a lookup needs no index on `path`.

- **Good:** saves the most space: 36 MB for the long-path tree, against
  45 MB with a counter.
- **Bad:** a hash puts every row on a random page. For short and typical
  paths the flush got 92–122% slower, and a first pull of the typical tree
  36% slower. A collision also needed handling: the path compared on every
  read and delete, and colliding files pushing each other out of the
  cache.

Rejected after measuring. It was the first design of the pull request.

#### Option 3: `entries` and `chunks` as `WITHOUT ROWID` tables keyed by path

Rejected without building. It drops only the two key-index copies of the
path: three remain.

#### Not pursued alongside

Compiling the bundled SQLite with optimisation in test builds. It helps
only on tmpfs (1.6 s to 1.06 s in the first measurement); on disk it saves
almost nothing.

### How to upgrade the schema (2026-11-16, [#45](https://github.com/irsync-dev/irsync/pull/45))

#### Option 1: One file per schema version

Chosen. An old build keeps its own file and the new build starts a new
one, so neither ever sees the other's schema.

#### Option 2: Upgrade in place

Not chosen. The client, `irsync index`, `irsync gc` and the daemon share
one state directory by default, and the first two open the daemon's
indexes while it runs. Until then, a schema version mismatch stopped a
sync or a daemon export with an error.

### Other decisions

For the quick check, lazy hashes, the opaque session row, eviction and the
GC rules, no alternatives were recorded at the time, beyond the reasons
given under Decision.

## Decision

### 1. A persistent, crash-safe index per root (2026-10-17)

We will keep a persistent index on each side, in the state directory, one
per root: per export root on the daemon, per source or destination root on
the client. The file is named by a hash of the root's canonical path. It
is a SQLite database (`rusqlite` with the `bundled` feature), opened in WAL
mode.

The design said it stores, per file: the relative path, type, size, mtime
and ctime in nanoseconds, inode, mode, uid, gid and link target; the
whole-file BLAKE3 hash; and the chunk list as (offset, length, BLAKE3
hash) per chunk. That is the `entries` and `chunks` tables of
`crates/irsync-engine/src/index.rs` today, with `dev`, `nlink`, `rdev` and
`sparse` added since.

### 2. The quick check, and hashes that are lazy (2026-10-17)

A file whose size, mtime, ctime and inode match its row is trusted, and
its hashes are reused without reading the file. This is rsync's quick
check plus ctime and inode, which catches `touch -d` tricks and replaced
files. `--checksum` (`-c`) forces every file to be hashed again.

Hashes are never a precondition. The listing carries metadata and, when
the index already has it, the whole-file hash. Nothing is read only to
produce a listing. Hashes build up in the index as a side effect of
normal work: every file sent or received is hashed in passing. The design
drew three consequences from this: the planner has two phases (a
quick-check phase from the listings, then negotiation per file for those
that fail it); the listing's hash is optional; and delta transfer and
local copy are possible only where hashes exist or can be computed on
demand for that one file.

Rows carry a `has_digest` flag. The index never fabricates a digest for a
row that has none.

### 3. A parallel walk that streams (2026-10-17)

A full stat walk runs for each new session. It lists directories in
parallel on several threads and streams: entries flow to the planner as
they are found, the planner emits transfer work as soon as it has both
sides' view of a path, and files that fail the quick check are hashed on a
bounded worker pool while the transfer runs. Both sides send their listing
sorted by path, so the planner can merge them with bounded memory, and
chunk lists travel only for files that need a delta.

A resumed session does not walk again. It checks the stored plan lazily:
before a file is sent, the sender stats it again and plans it again if it
changed; the receiver stats its temporary file to confirm the stored
progress. The details are in
[ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md).

### 4. Stored ranges and the session record are protobuf (was R1, R9)

- **R1:** `Range` and `RangeSet` were put in `common.proto`, because the
  index needed the types before the data protocol existed. Reversal cost:
  moving a message. That reversal happened on 2026-11-25 ([#309](https://github.com/irsync-dev/irsync/pull/309)): they
  moved to `crates/irsync-proto/proto/irsync/v1/session.proto`, because
  only the index stores them.
- **R9:** the session plan and progress are protobuf messages
  (`SessionPlan`, `SessionProgress` in `session.proto`). The index stores
  them as opaque blobs, and protobuf is the project standard, so an
  implementation that is not in Rust can read them too. Reversal cost: a
  proto edit. These messages are local state only; they are never sent.

### 5. Sessions are opaque rows (was R2, R6)

- **R2:** a session is stored as an opaque `SessionRow`: id, key, plan
  blob, progress blob and timestamps. The index does not depend on engine
  types. (An `owner` column was added later for the limit in
  [ADR-0013](ADR-0013-bounded-queues-and-peer-limits.md).)
- **R6:** a new session with the same key evicts the dormant one. Newest
  wins; `--no-resume` needs this. The evicted id is returned for logging,
  so eviction is never silent.

### 6. One index per export root (was R13, R28)

- **R13:** the daemon opens one index per export root. A session rooted
  below it prefixes its paths through `IndexScope`
  (`crates/irsync-engine/src/session/record.rs`) instead of opening an
  index for the session root. So GC, partials and resume all resolve
  against the export root, and cached hashes are reused across sessions.
- **R28:** the index stores its root in `meta.root_path`, so `irsync gc`
  can find each index's root without being told. The file name is only a
  hash.

### 7. Rate-limited garbage collection (was R28, R32)

- **R28:** GC removes only `.irsync.*.part` *regular* files (checked
  without following a symlink) that are older than the timeout and have
  no partials row, or a stale one that no session refers to. Live sessions
  are protected by the paths their plans name and by fresh rows.
- **R32:** a root is walked at most once in 24 hours; the time of the last
  walk is in the index's `meta` table. The daemon's hourly tick walks only
  when stale partial rows exist or 24 hours have passed. A full walk
  before every sync would break the "no slower than rsync" anti-goal.
- **Thresholds:** on the client, 7 days, and 1 hour for a partial row to
  count as stale and make a walk due. On the daemon,
  `dormant_session_timeout` for both.
- `older_than` is one age for parts and sessions on each side, on purpose:
  a part never outlives a session that could resume it.

### 8. Rows keyed by an entry id (2026-11-16, [#45](https://github.com/irsync-dev/irsync/pull/45))

The path-keyed schema stored each file's path five times: in `entries`,
in the hidden index SQLite kept for its `path` key, in every `chunks` row
of the file, in the `chunks` key index `(path, idx)`, and in
`chunks_hash_path`. With short paths that cost little. With long ones it
was most of the database, and writing it made the end-of-session flush
slow on a real disk. The trigger was `crates/irsync/tests/blocking_pool.rs`,
whose daemon flush took over 10 s on a loaded CI runner ([#42](https://github.com/irsync-dev/irsync/pull/42) gave the
test more time).

We will give each file's row a counter id and key its chunks by that id:

```sql
CREATE TABLE entries (
  id INTEGER PRIMARY KEY,         -- SQLite's row number: the next one up
  path BLOB NOT NULL UNIQUE,
  ... stat columns ...,
  whole_hash BLOB, has_digest INTEGER NOT NULL);
CREATE TABLE chunks (
  entry_id INTEGER NOT NULL REFERENCES entries(id) ON DELETE CASCADE,
  idx INTEGER NOT NULL, offset INTEGER NOT NULL, len INTEGER NOT NULL,
  hash BLOB NOT NULL,
  PRIMARY KEY (entry_id, idx)) WITHOUT ROWID;
CREATE INDEX chunks_hash_entry ON chunks(hash, entry_id);
```

- `chunks` is `WITHOUT ROWID`, so its rows are stored in `(entry_id, idx)`
  order with no separate key index. A new file's chunks are written after
  the last file's.
- A write is an upsert on `path`, not `INSERT OR REPLACE`. A path already
  indexed keeps its row and its id, so its chunk rows stay in place. A
  replace would delete the row and insert it with a new id, which would
  scatter the rows of files written again; and whether a replace fires the
  `ON DELETE CASCADE` depends on SQLite settings.
- Removing an entry deletes its chunk rows explicitly. It does not rely on
  the cascade either.
- `find_chunks`, which pages through the files that hold a chunk, pages by
  `entry_id` instead of by path, and `ChunkHolder` carries the id as the
  cursor. Its caller, `local_sources` (today in
  `crates/irsync-engine/src/session/receiver/file_io.rs`), needs only a
  cursor that moves forward. Candidates are tried in id order instead of
  path order; both orders are arbitrary as to which copy is better.
- `partials`, `sessions` and `meta` stay keyed as they were.
  `SCHEMA_VERSION` became 2.

Non-goals of this change: the writer thread, its batching and the WAL
settings; how files are cut into chunks; the chunk hashes.

### 9. One index file per schema version (2026-11-16, [#45](https://github.com/irsync-dev/irsync/pull/45))

The file name carries the schema version: `index/<root hash>.v2.sqlite`
instead of `index/<root hash>.sqlite`. Nothing is upgraded in place.

- The new file starts empty. The first session on a tree hashes every
  file again; that is the one-time cost of the upgrade. An export that
  hashes its files when the daemon starts pays it then.
- **`partials` and `sessions` rows are copied** from the old file when the
  new one is created (`ATTACH`, then `INSERT OR IGNORE ... SELECT`, in the
  transaction that creates the new file). Without that, a transfer cut off
  just before the upgrade would start over instead of resuming. A failed
  copy is logged, and the new index works without it.
- **`irsync gc` removes old-version files**, with their `-wal` and `-shm`,
  but only when no process has them open. It opens the file in SQLite's
  exclusive locking mode and begins an exclusive transaction. In WAL mode
  that is refused while any other connection has the file open, idle ones
  included (checked with SQLite 3.46). It holds the lock while it deletes
  the files. Old-version files no longer feed gc's list of roots, which
  would otherwise create new-version files for them. A dry run lists them.
  The summary line gains ", N old index file(s)" only when there are any.
- **A version mismatch inside a file stays an error**
  (`IndexError::SchemaVersionChanged`). With versioned names it can only
  mean a damaged or hand-copied file.

### 10. Entry writes without a temporary table (2026-11-30, [#424](https://github.com/irsync-dev/irsync/pull/424))

The upsert of decision 8 first used `RETURNING id`, and replaced a file's
chunks with one `DELETE FROM chunks WHERE entry_id = ?`. A profile for
[#381](https://github.com/irsync-dev/irsync/issues/381) showed that each of the two made SQLite set up a temporary table
with a page cache of its own, about 88 KiB, and tear it down again, once
per entry. On musl that memory came fresh from the kernel each time.

Now the entry's id is looked up before the upsert. A new path takes
`last_insert_rowid()` and needs no delete. A path already indexed has its
chunk rows read; only rows that differ are written, and rows past the new
last one are deleted one by one. A file written again with the same
content writes no chunk row.

Turning foreign keys off would also have avoided the temporary table. It
was rejected because it would change how deletions cascade.

### 11. Plan entries in rows of their own (2026-12-01, [#445](https://github.com/irsync-dev/irsync/issues/445), [#452](https://github.com/irsync-dev/irsync/pull/452))

This amends R2. The receiver saves its session every 2 seconds. Each save
wrote the whole plan again, and the plan grows while the transfer runs, so
a save cost O(N). [#445](https://github.com/irsync-dev/irsync/issues/445) first proposed to write the plan once; the
measurement showed that the plan changed before 37 of 38 saves, so "save
only when it changed" would have saved nothing.

The plan's entries are now opaque blobs too, one row each in
`session_entries`, keyed by session and position in the plan. A save
writes the session row and only the entries added or replaced since the
last one, in one transaction. These saves still write every entry: the
first save of a connection, a save after a failed one, and a save for a
session whose row has gone since the last save (evicted, or cleaned up).
In that last case `update_session` writes nothing and returns
`Updated::Missing`, and the save is repeated whole. Removing a session
removes its entries.

## Consequences

### What gets better

- A restart skips unchanged files without reading them, and reuses known
  chunks for renamed and copied files.
- An interrupted transfer resumes from stored progress, also after a
  process restart or a schema upgrade.
- Leftovers go away on their own, without a walk before every sync.
- Long paths no longer dominate the database, and the end-of-session flush
  is faster for every tree measured.
- An old and a new build on one machine never break each other.

### What gets worse, or harder

- A full stat walk is still needed for each new session.
- An upgrade to a new schema version hashes every tree again once.
- Old index files stay on disk until `irsync gc` runs and no process has
  them open.
- The session row is opaque to SQL: nothing can query a plan without
  decoding it.
- The index names every synced file with its hashes. Its directory is
  therefore kept at mode 0700 ([#165](https://github.com/irsync-dev/irsync/pull/165), part of [#126](https://github.com/irsync-dev/irsync/issues/126); see
  [ADR-0014](ADR-0014-receiver-write-containment.md) for the receiver's
  other file rules).

### Risks

- **A stale row is trusted.** A file changed without any change to size,
  mtime, ctime or inode would pass the quick check. This is rsync's risk,
  made smaller by ctime and inode. Content taken from a local file is
  verified like any other, and `-c` trusts no row.
- **SQLite changes under us.** SQLite 3.54 began to choose a query plan by
  bound values, which made every cached lookup prepare again ([#100](https://github.com/irsync-dev/irsync/pull/100),
  then [#182](https://github.com/irsync-dev/irsync/pull/182) for rusqlite 0.43). The index connections now set
  SQLite's query planner stability guarantee, and the test
  `lookups_are_never_re_prepared` in `crates/irsync/tests/index.rs` watches
  for it.
- **GC removes something still needed.** Reduced by removing only regular
  files with a part name, older than the timeout, that no stored plan
  names; and by holding the index lock, so a live receiver cannot refresh
  a record between the check and the removal.

### Open points

These were logged as deferred minor items and are still open:

- Setting `busy_timeout` before `journal_mode` has no test: the race is not
  reproducible. (The order itself is in `Index::open`, with a comment.)
- `Outcome` counts only the final connection; cumulative figures live in
  `SessionProgress`.
- Stored session errors are re-encoded every 2 s: each save rewrites the
  plan's fields other than its entries, `errors` and `dirs` included, and
  the whole progress.
- A non-regular file at a part path leaves its partials row forever. This
  is conservative on purpose.
- [#455](https://github.com/irsync-dev/irsync/issues/455) (open): a 2.5 GB push writes about 780 MB to disk beyond the
  file data, many times the index's final size. Likely the index's own
  writes plus what SQLite writes twice, to the WAL and then to the
  database file. Not yet measured by file.
- From the original design, for version two: a daemon-side watcher
  (inotify or FSEvents) that keeps the index hot, so the walk itself can
  be skipped for recently seen trees. Not built.

## Impact

- **Users:** `--checksum` forces rehashing. `irsync gc` (`-n` for a dry
  run) collects by hand and removes old-version index files.
  `dormant_session_timeout` under `[daemon]` sets the daemon's age, 7 days
  by default. The first sync after a schema upgrade hashes each tree
  again.
- **Wire protocol:** none. `session.proto` describes stored state only.
- **Stored state:** `index/<root hash>.v2.sqlite` under `state_dir`, with
  its `-wal` and `-shm`. A version 1 file is left as it was; its partials
  and sessions are copied once. A session row written before decision 11
  has its entries inside the plan and still reads back the same; an older
  irsync reading a newer row would see a plan without entries. No users
  ran mixed versions at the time.
- **Security:** the `index` directory is 0700. GC follows no symlink and
  removes only regular files with a part name.
- **Platforms:** on Windows a file that another handle holds cannot be
  removed, and that includes the handle of the connection that checks
  it. `Index::remove_unused` therefore closes its own connection when
  the removal is refused, tries again, and keeps a file that is still
  in use.
- **Dependencies:** `rusqlite` with bundled SQLite; `jwalk` for the walk.
  The upsert's `RETURNING` needed SQLite 3.35 or newer, which the bundled
  one is. Since decision 10 the upsert has no `RETURNING`.
- **Performance:** see the tables below.
- **Documentation:** `book/src/reference/files-and-state.md`,
  `book/src/how-to/clean-up.md`, `book/src/how-to/seed-the-index.md` and
  `book/src/explanation/sessions-and-resume.md`.

## Implementation

The first index, the GC and its rate limit were built on 2026-10-17,
before the project used pull requests. The code is in:

- `crates/irsync-engine/src/index.rs`: the schema, the readers, the writer
  thread and the session rows.
- `crates/irsync-engine/src/scan.rs`: the walk, on `jwalk`, sorted, with
  `WALK_THREADS` (16) threads.
- `crates/irsync-engine/src/hasher.rs`: the quick check and the cached
  digests.
- `crates/irsync-engine/src/gc.rs`: `gc`, `gc_due` and `GC_EVERY` (24 h).
  The code moved here from the daemon in [#306](https://github.com/irsync-dev/irsync/pull/306).
- `crates/irsync-daemon/src/daemon.rs`: the hourly tick (`GC_INTERVAL`),
  first run after a minute (`GC_FIRST_RUN`).
- `crates/irsync-client/src/lib.rs`: `CLIENT_GC_AGE` (7 days) and
  `CLIENT_GC_STALE` (1 hour); the client collects at the start of each
  sync that is not a dry run and not of a single file. (A single file's
  root is a directory that holds other things.)
- `crates/irsync-cli/src/program.rs`: `irsync gc`.

What the code does today beyond the decisions above, for a reader who
compares the two:

- GC also removes the index entries of regular files that are gone or
  were replaced (another inode or size), since 2026-10-30. A walk that
  finds no file at all prunes nothing: the root may be an unmounted mount
  point.
- A GC of a root leaves alone the subtrees that have an index of their
  own (`nested_roots`).
- Since 2026-11-07, `gc_due` treats a last walk dated in the future as
  due (the clock stepped back), and stale partial rows make a walk due
  only when they went stale since the last walk. Rows that were stale at
  that walk were looked at then, and kept.
- Entry writes go through one writer thread, in batches of up to 1,024
  (`BATCH`) or 500 ms in one transaction each
  ([ADR-0024](ADR-0024-performance-and-durability-defaults.md), decision 15); lookups use up to 8 read-only
  connections.
- The design's "per module root" is today's "per export root"; exports
  replaced modules, see
  [ADR-0003](ADR-0003-zero-config-single-config-file.md). What the
  entry-id design called `warm_index` and `irsync export update` are
  today `index_at_start` and `irsync index`.
- The crate was `crates/irsync` when all of this was written; the engine
  moved to `crates/irsync-engine` on 2026-12-02, see
  [ADR-0038](ADR-0038-one-job-per-crate.md).

### How we know it works

**The first measurement (before 2026-11-16).** A throwaway benchmark:
20,000 one-chunk files queued at once, then `flush()`, on ZFS (`/home`)
and tmpfs (`/tmp`), with the path-keyed schema:

| build   | paths     | tmpfs  | ZFS    | database + WAL |
|---------|-----------|--------|--------|----------------|
| release | short     | 0.16 s | 0.28 s | 8 MB           |
| release | 783 bytes | 0.86 s | 3.9 s  | 112 MB         |
| debug   | 783 bytes | 1.6 s  | 4.7 s  | 112 MB         |

At 783 bytes a path, SQLite's `dbstat` put 95 of the 99 MB database in the
five path copies: `chunks_hash_path` 23 MB, `entries` 20 MB, `chunks`
20 MB, and the two key indexes 16 MB each. The 783-byte paths are those of
`crates/irsync/tests/blocking_pool.rs`. Real trees with paths of hundreds
of bytes exist (deep `node_modules`, generated build trees, mail stores),
but they are not the common case.

**The benchmark.** `crates/irsync/benches/index.rs`, a Cargo bench target
(`harness = false`). It is a bench and not an example because the
whole-sync case uses the test harness, which needs `CARGO_BIN_EXE_irsync`;
Cargo sets that only for tests and benches. A bench is also built with
release settings, and `clippy --all-targets` keeps it compiling. It is not
a test: the project allows no ignored tests besides the slow netsim ones,
and its timings would fail a normal run on a slow machine. It measures:

1. Writer throughput: N files, each with stat and digest, queued at once,
   then `flush()`; the time and the database and WAL sizes.
2. Lookups: `get_entry` for every path in an order that jumps around the
   tree, and `find_chunk` for every tenth file's chunk.
3. A whole sync: a pull into an empty destination, and again with nothing
   changed. Each ends once the daemon's side has too, its flush included.

The trees, every file 8 bytes and so one chunk (more chunks would favour
the new schema more, since each chunk row loses a path copy):

| tree    | files  | paths                                                   |
|---------|--------|---------------------------------------------------------|
| short   | 20,000 | `dNN/fNNNNN`, about 10 bytes                            |
| typical | 58,520 | those of a `~/.cargo/registry/src`, 79 bytes on average, in sorted order as the walk visits them |
| long    | 20,000 | the 783-byte paths of `tests/blocking_pool.rs`          |

**The decision rule**, set before measuring: merge if, in release on the
real disk, for `long` the database is at most a third of the former size
and the flush takes at most half the former time; and for `short` and
`typical` the flush, the lookups and both syncs are no more than 10%
slower. (The goals also asked that upgrading need nothing from the user.)

**Results (2026-11-16).** Release build, ZFS, an 8-core Linux machine that
was otherwise idle. Each schema against the path-keyed one ("before",
`main` at `32f1ecc`), five alternating rounds each. Each cell is the
median, with the range of the five runs:

| tree | measure | before | counter ids | change | hash ids | change |
|---|---|---|---|---|---|---|
| short | flush (s) | 0.39 (0.37–0.41) | 0.35 (0.35–0.39) | −10% | 0.86 (0.84–0.92) | +122% |
| short | database + WAL (MB) | 9.9 | 8.6 | −13% | 12.1 | +22% |
| short | `get_entry` (µs) | 7.60 (7.24–9.32) | 7.20 (7.13–7.66) | −5% | 7.30 (7.03–8.12) | −4% |
| short | `find_chunk` (µs) | 6.45 (6.27–7.37) | 5.59 (5.55–5.85) | −13% | 6.03 (5.91–6.57) | −5% |
| short | first pull (s) | 2.95 (2.91–3.15) | 3.09 (2.92–3.14) | +5% | 3.31 (3.23–3.48) | +7% |
| short | pull, nothing changed (s) | 0.41 (0.40–0.41) | 0.39 (0.38–0.40) | −6% | 0.39 (0.39–0.39) | −4% |
| typical | flush (s) | 3.46 (3.43–3.59) | 1.82 (1.73–1.88) | −47% | 6.62 (6.58–6.65) | +92% |
| typical | database + WAL (MB) | 43.4 | 26.5 | −39% | 27.3 | −37% |
| typical | `get_entry` (µs) | 8.45 (8.30–8.72) | 7.51 (7.46–7.57) | −11% | 7.33 (7.22–7.51) | −14% |
| typical | `find_chunk` (µs) | 7.26 (6.93–7.87) | 5.57 (5.48–5.65) | −23% | 6.20 (6.03–6.36) | −12% |
| typical | first pull (s) | 9.97 (9.73–10.43) | 9.42 (9.15–9.59) | −5% | 13.43 (13.13–13.73) | +36% |
| typical | pull, nothing changed (s) | 1.40 (1.35–1.43) | 1.25 (1.21–1.33) | −11% | 1.22 (1.19–1.29) | −11% |
| long | flush (s) | 4.66 (4.46–4.98) | 1.39 (1.37–1.43) | −70% | 2.70 (2.63–2.72) | −42% |
| long | database + WAL (MB) | 111.7 | 45.1 | −60% | 35.5 | −68% |
| long | `get_entry` (µs) | 13.72 (13.55–14.14) | 10.53 (9.96–11.25) | −23% | 8.35 (8.23–8.80) | −39% |
| long | `find_chunk` (µs) | 9.02 (8.76–9.76) | 5.98 (5.84–6.11) | −34% | 6.02 (5.83–6.09) | −32% |
| long | first pull (s) | 7.23 (6.96–7.53) | 3.93 (3.88–4.01) | −46% | 5.59 (5.57–5.80) | −23% |
| long | pull, nothing changed (s) | 0.68 (0.67–0.70) | 0.56 (0.55–0.58) | −17% | 0.48 (0.43–0.52) | −30% |

The two runs measured the path-keyed schema separately (five rounds
each); their medians agree within a few percent.

Counter ids against the rule:

- `long`: the flush takes 30% of the former time (met). The database is
  40% of the former size, short of the third the rule asked for. That
  figure came from the hash ids' estimate (23 MB); with a counter the path
  is stored twice, and 45 MB was measured against the 38 MB estimated. The
  change was merged with this one target missed.
- `short`, `typical`: nothing is more than 10% slower. The one slower
  figure, the first pull of `short` (+5%), lies within the ranges of both.

Hash ids miss the rule for `long` (the flush takes 58% of the former
time), and by far for `short` and `typical`.

**Why hash ids lose: they throw away the order the writes come in.** The
walk sorts each directory, so files are hashed, and their rows queued, in
path order. Tables keyed by path, by an increasing row number or by a
counter id all keep that order: a batch of 1,024 writes lands on a few
neighbouring pages, and those pages end up full. A hash id puts each
file's row, and its chunks, on a random page: a batch touches about 1,024
pages, each written to the WAL in full, and pages split at random
positions are left partly empty. Shuffling the input order shows it. For
`typical`, the path-keyed schema takes 3.5 s in walk order and 7.7 s
shuffled; hash ids take 6.5 s and 6.6 s.

**Why counter ids beat the path-keyed schema even for short paths:** each
chunk row and each entry of the chunk-hash index holds an 8-byte id
instead of the path, and `chunks` has no separate key index any more.

**Entry writes ([#424](https://github.com/irsync-dev/irsync/pull/424)).** The index benchmark, 63,000 entries on musl:

| | before | after |
|---|---|---|
| `writer`: into an empty index | 97 µs per entry | 8 µs per entry |
| `rewrite`: the same entries again | 48 µs per entry | 4.7 µs per entry |

In the daemon's profile the index's writes had been 11.9% of its CPU;
`pcache1InitBulk` page faults were 29% of the benchmark and `munmap` 16%.
A push of a 2.6 GB `/usr` to a 1-vCPU server, alternating, daemon CPU
seconds: 104.8 and 111.8 before, 101.9 and 101.4 after. About 6% less,
from two noisy pairs.

**Plan entries ([#452](https://github.com/irsync-dev/irsync/pull/452)).** A push of 2.5 GB in 77,373 entries to the
same server; the plan grew to 11.8 MB. Before the change the saves caused
21% of the daemon's page faults (about 125,000 of 595,000, [#445](https://github.com/irsync-dev/irsync/issues/445)).

| | before | after |
|---|---|---|
| Daemon minor page faults | 738 k | 596 k (−19%) |
| Daemon CPU | 94.4 s | 98.7 s |
| Push time | 163.6 s | 158.3 s |
| Written to disk (two rounds) | 3,649 / 3,672 MB | 3,315 / 3,295 MB |
| Of that, beyond the 2,523 MB of file data | 1,126 / 1,149 MB | 792 / 772 MB (−31%) |
| `write` system calls | 498 k / 512 k | 368 k / 358 k (−28%) |
| Index directory at the end | 56.4 / 57.5 MB | 52.0 / 48.6 MB |

CPU and push time stayed within the link's run-to-run variation.

**Tests.** `crates/irsync/tests/index.rs` (ids kept on rewrite, paging by
id, the upgrade from a version 1 file, `remove_unused`, session entries,
statements never prepared again), `crates/irsync/tests/gc.rs` and
`crates/irsync/tests/scan.rs`. One of them,
`metered_handle_times_only_contended_locks`, was flaky on a loaded machine
([#222](https://github.com/irsync-dev/irsync/issues/222)); [#263](https://github.com/irsync-dev/irsync/pull/263) made it wait for the waiter instead of sleeping.
`crates/irsync/tests/blocking_pool.rs` on CI is a check and not a
pass/fail number: its timings varied from 23 to 63 s on Ubuntu.

### When to revisit

- A next schema change: it gets a new file name (`.v3.sqlite`), and the
  copy of `partials` and `sessions` has to be written for it.
- If [#455](https://github.com/irsync-dev/irsync/issues/455) shows that the index's writes dominate what a push writes
  to disk.
- If the walk itself becomes the cost on large, mostly unchanged trees:
  the watcher parked for version two.
- If a store without C code is wanted: `redb` was the named alternative.

## References

- [#445](https://github.com/irsync-dev/irsync/issues/445): the session plan saved every 2 seconds, with the profile.
- [#381](https://github.com/irsync-dev/irsync/issues/381): the daemon profile that led to [#424](https://github.com/irsync-dev/irsync/pull/424).
- [#455](https://github.com/irsync-dev/irsync/issues/455): what the daemon writes to disk beyond the file data (open).
- [#222](https://github.com/irsync-dev/irsync/issues/222): the flaky metered index lock test.
- [#126](https://github.com/irsync-dev/irsync/issues/126): the threat model review that made the index directory
  private.
- [#45](https://github.com/irsync-dev/irsync/pull/45): entry ids and versioned index files, with both designs built.
- [#42](https://github.com/irsync-dev/irsync/pull/42): more time for the blocking-pool test, the trigger for [#45](https://github.com/irsync-dev/irsync/pull/45).
- [#100](https://github.com/irsync-dev/irsync/pull/100), [#182](https://github.com/irsync-dev/irsync/pull/182): rusqlite updates and stable query plans.
- [#165](https://github.com/irsync-dev/irsync/pull/165): the index directory at mode 0700.
- [#217](https://github.com/irsync-dev/irsync/pull/217): the cap on dormant sessions per key, which added `owner`.
- [#263](https://github.com/irsync-dev/irsync/pull/263): the fix for [#222](https://github.com/irsync-dev/irsync/issues/222).
- [#306](https://github.com/irsync-dev/irsync/pull/306): GC moved into `gc.rs`.
- [#309](https://github.com/irsync-dev/irsync/pull/309): `Range` and `RangeSet` moved to `session.proto`.
- [#424](https://github.com/irsync-dev/irsync/pull/424): entry writes without a temporary table.
- [#452](https://github.com/irsync-dev/irsync/pull/452): plan entries in `session_entries`.
- [ADR-0001](ADR-0001-sessions-that-outlive-connections.md): the session
  model this state serves.
- [ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md): resume.
- `book/src/reference/files-and-state.md`: what the state directory
  holds.
- `book/src/how-to/clean-up.md`: garbage collection for users.
- `book/src/how-to/seed-the-index.md`: hashing existing files ahead of a
  sync.

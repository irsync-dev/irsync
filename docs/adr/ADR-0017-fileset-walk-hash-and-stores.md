# ADR-0017: Walk in parallel, hash in a bounded pipeline, and store manifests in fjall or redb

- **Status:** Accepted
- **Date:** 2026-10-19
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `fileset`, `area:fileset`, `area:perf`
- **Issues:** [#188](https://github.com/irsync-dev/irsync/issues/188), [#189](https://github.com/irsync-dev/irsync/issues/189), [#190](https://github.com/irsync-dev/irsync/issues/190), [#192](https://github.com/irsync-dev/irsync/issues/192), [#206](https://github.com/irsync-dev/irsync/issues/206), [#246](https://github.com/irsync-dev/irsync/issues/246), [#250](https://github.com/irsync-dev/irsync/issues/250), [#419](https://github.com/irsync-dev/irsync/issues/419), [#511](https://github.com/irsync-dev/irsync/issues/511), [#515](https://github.com/irsync-dev/irsync/issues/515), [#537](https://github.com/irsync-dev/irsync/issues/537)
- **Pull requests:** [#155](https://github.com/irsync-dev/irsync/pull/155), [#171](https://github.com/irsync-dev/irsync/pull/171), [#184](https://github.com/irsync-dev/irsync/pull/184), [#195](https://github.com/irsync-dev/irsync/pull/195), [#196](https://github.com/irsync-dev/irsync/pull/196), [#198](https://github.com/irsync-dev/irsync/pull/198), [#200](https://github.com/irsync-dev/irsync/pull/200), [#237](https://github.com/irsync-dev/irsync/pull/237), [#247](https://github.com/irsync-dev/irsync/pull/247), [#251](https://github.com/irsync-dev/irsync/pull/251), [#512](https://github.com/irsync-dev/irsync/pull/512), [#533](https://github.com/irsync-dev/irsync/pull/533). The work of 2026-10-19 to 2026-10-29 predates the project's pull requests.
- **Supersedes:** none

This ADR is written after the fact. Its source is the record of rulings
made while `fileset` was built and tuned (`docs/FILESET_DECISIONS.md`,
which no longer exists), checked against the code as it stands on
2026-12-10, the commit history and the pull requests named above. It
covers `fileset`'s engine and storage: the walk and the hash pipeline,
how `update` writes only what changed, the manifest lookups made inside
the walk, the tuning of the fjall store, and the redb store. The old
ruling numbers are kept, as "was R31", so that older citations can be
traced.

## Summary

`fileset` lists directories on a small pool of threads (4 by default),
hashes files on a second pool, and still hands every entry to the engine
in sorted depth-first order, with bounded memory at each step. `update`
looks every entry up from the walk threads, writes only rows that differ,
and drops what the walk did not see. Beside the default SQLite store
there are two others: fjall, tuned so that lookups stay fast on a
reopened manifest, and redb, one small file that can be read where
nothing can be written and that reports damage instead of trusting it.
Each of these choices was made from a measurement, and the measurements
are kept below.

## Context

`fileset` records a tree in a manifest and later checks the tree, or a
copy of it, against that manifest. Its purpose, commands and data model
are in
[ADR-0016](ADR-0016-fileset-manifest-and-verbs.md). This ADR is about
how the work is done underneath.

The first implementation, of 2026-10-19, walked the tree on one thread
with a recursive depth-first search, hashed files on a pool of `-j`
threads, and wrote every entry to the store on every `update`. Two
stores existed: SQLite, the default, and fjall, which keeps the manifest
in a directory.

Three things forced decisions after that:

- **A large real volume.** On 2026-10-29 a no-change `update` of a
  volume of 1.7 million entries (370,000 directories, nearly every file
  with an extended attribute, 4.2 TB) took 52 s on the walk thread
  alone, with the database thread idle 69% of the time, and wrote about
  2 GB to a manifest in which nothing had changed. The machine was a
  16-core M4 Max with an APFS SSD.
- **Lookups on a reopened manifest.** A benchmark added on 2026-11-21
  ([#184](https://github.com/irsync-dev/irsync/pull/184), widened in [#195](https://github.com/irsync-dev/irsync/pull/195) for [#190](https://github.com/irsync-dev/irsync/issues/190)) showed that the stores
  behave very differently once a manifest has been closed and opened
  again: 71 µs per lookup on fjall instead of 4 ([#188](https://github.com/irsync-dev/irsync/issues/188)), and 11 µs
  instead of 4 for a lone lookup on a read-only SQLite manifest
  ([#189](https://github.com/irsync-dev/irsync/issues/189)).
- **A manifest that travels with its tree.** fjall cannot open read-only
  at all, and a SQLite manifest opens on read-only media only because
  `close` folds its log in. [#192](https://github.com/irsync-dev/irsync/issues/192) asked for a store that is one
  file, as small as it gets, complete on disk when the command returns,
  and readable where nothing can be written.

The forces that pull against each other are speed, bounded memory
whatever the size of the tree, a manifest that is byte for byte the same
however many threads made it, and not trusting a manifest that may have
come with a tree someone else made, or that sits on a medium that rots.

### Requirements

- Must: events reach the engine in sorted depth-first walk order, so the
  manifest is identical for any thread count.
- Must: memory is bounded regardless of tree size. This was called a
  hard requirement when the reorder buffer was designed (was R5).
- Must: no deadlock in the pipeline or the walk, under any load.
- Must: an interrupted `update` leaves a manifest that the next
  `update` puts right.
- Must: a manifest that cannot be read never makes every file look new.
- Must (redb): `check` and `list` only read; a damaged or crafted
  file gives an error or the stored entries, never altered entries, a
  panic or a hang.
- Should: a no-change `update` writes next to nothing and is set by the
  speed of the walk.

### Out of scope

- What a manifest records, the verbs, nesting rules, what `check`
  reports, the built-in excludes, `list` and `-v`:
  [ADR-0016](ADR-0016-fileset-manifest-and-verbs.md). The rulings of the
  same record that belong there are R4, R6 to R11, R18 and the later
  ones on `init`, `list` and verbose output, and parked items 16 and
  17.
- `fileset` on Windows, and checks across Unix and Windows, including
  what Windows' mandatory file locks mean for a redb manifest in use:
  [ADR-0036](ADR-0036-test-tools-on-windows-and-cross-platform.md).
- The fuzzing set-up as a whole:
  [ADR-0033](ADR-0033-fuzzing-and-static-analysis.md). Only the
  `redb_manifest` target is told here.
- The stress harness that uses `fileset` as its judge:
  [ADR-0020](ADR-0020-stress-harness.md).
- irsync's own SQLite index, which shares nothing with these stores:
  [ADR-0005](ADR-0005-session-index-and-gc.md).
- Why SQLite is the default store. The rulings this ADR is built from do
  not say; they start from two existing stores.

## Options considered

The record gives a "cost if wrong" for most rulings but no cost to
build, so the template's cost lines are left out here. Where no
alternative was written down, that is said.

### Sharing the store between the pipeline's closures (2026-10-19)

- **`RefCell<Box<dyn Store>>`** (chosen, was R2). The `decide` and
  `sink` closures both need the store and both run on the calling
  thread. Cost if wrong: a borrow panic at run time, which the tests
  would show at once.
- **A `Mutex`.** Lost: it guards against threads that are not there.

### The reorder buffer (2026-10-19)

Not recorded at the time, beyond the cap itself (was R5).

### Deep trees (2026-10-19, replaced 2026-10-29)

- **A 256 MiB stack for the walker thread**, so a recursive search does
  not overflow (was R12). Chosen first.
- **A walk that does not recurse.** It came with the parallel walk on
  2026-10-29 (was R30) and made the large stack unnecessary.

### How many threads list directories (2026-10-29)

Measured on the 1.7M-entry volume (was R32, R39):

| Threads | C walk of the same syscalls | Full `update` |
| ------- | --------------------------- | ------------- |
| 1       | 52 s                        | 56 s          |
| 4       | 16 s                        | 24 s          |
| 5       | 15 s                        | 25 s          |
| 6       | not recorded                | 26 s          |
| 8       | 24 s                        | 30 s          |
| 16      | 78 s                        | not recorded  |

- **The CPU count.** Lost: extended-attribute reads contend in the
  kernel on APFS, and 16 threads walk slower than one.
- **4** (chosen). The fastest full `update`.
- **8, once xattr reads were skipped** (was R39). The walk then scaled a
  little further (16.9 s against 17.9 s) at more than twice the system
  time. Lost: the gain does not justify a new default.
- **One setting for both pools.** Lost: `-j` sizes the hash pool, where
  reading file contents does scale.

### How far the walk threads may run ahead (2026-10-29)

- **64 listings per thread.** The first value. A profile showed the walk
  threads idle a quarter of the time: with one slow directory holding up
  the emitter, 256 listings filled the window of four threads.
- **1024 per thread** (chosen, was R40).
- **16384 per thread.** No faster.

### How the sweep knows what to delete (2026-10-29)

- **By generation**, as at first: every row is rewritten with the run's
  number, and rows with an older number are deleted. Lost when unchanged
  rows stopped being rewritten (was R33): they keep their old number.
- **A set of the paths the walk saw.** Lost on memory.
- **A set of 128-bit BLAKE3 prefixes of those paths** (chosen, was R34).
  About 16 bytes an entry, some 40 MB for 1.7 million.

### Cheaper lookups on the SQLite reader connections (2026-10-29)

Was R41 and R42. After R41, most of the lookup time that remained was
`pread` from the operating system's cache.

- **One `LEFT JOIN` per lookup and one read transaction per directory**
  (chosen).
- **A 64 MiB page cache per connection.** Gained nothing and cost
  300 MB.
- **`mmap_size`.** Saved about 0.7 s, but counts the mapped manifest as
  resident memory, 2.2 GB on that volume. Lost.
- **Turning off SQLite's memory statistics.** Not tried: what remained
  of the mutex wait was about 2%, and the switch is process-wide.

### A failed lookup during `update` (2026-10-29)

- **Note the error, treat the entry as new, fail at the end.** The first
  behaviour. A manifest that could not be read made every file look new,
  and the run started to hash the whole 4.2 TB volume again before it
  could report.
- **Stop at the first failed lookup** (chosen, was R43).

### Slow lookups on a reopened fjall manifest (2026-11-21)

- **A larger block cache.** 64 MiB also fixed it on the test machine,
  but only because it makes a shard 2 MiB on eight CPUs. On sixteen a
  shard would be 1 MiB again. Lost.
- **Pin the filter and index blocks** (chosen). Does not depend on the
  CPU count. Costs about 2 bytes of memory per entry.

### The redb store (2026-11-21)

- **Compaction mode.** redb offers two. `Maximum` (chosen) left
  101.3 MB after an update of a tenth of a million entries, where a new
  `init` gives 101.4 MB, in under a second. `Balanced` was about half
  a percent larger and three times as fast, which is not worth the size
  here.
- **Durability of a batch.** Forcing every batch to disk costs an
  `fsync` per 2,000 entries. Forcing none loses a killed run all it had
  hashed. Chosen: force once a second, and at the end of the run.
- **The sweep.** redb's `retain` was used first. Dropping a thousandth
  of a million entries then doubled the file. Chosen: page through the
  keys and remove them one by one, which left the file the size it was.
- **Trusting what redb reads.** A plain read-only open was measured and
  lost; see "Damaged and crafted files" below.
- **A fuzz target from the start.** Not possible at first: under the
  fuzzer a panic inside redb is a crash whatever `fileset` does with
  it. It became possible with the panic hook ([#206](https://github.com/irsync-dev/irsync/issues/206)).
- **A bound on how long a read may take**, against a crafted loop. Left
  out in [#237](https://github.com/irsync-dev/irsync/pull/237): no input had been seen to loop. [#250](https://github.com/irsync-dev/irsync/issues/250) then
  showed one. The answer chosen was redb's integrity check on every
  open, not a time bound.

## Decision

We will walk on a pool, hash on a pool, deliver in walk order behind
bounded windows, write only what changed, and keep three stores behind
one `Store` trait, each hardened and tuned by measurement. The parts
follow in time order.

### 1. The pipeline (2026-10-19)

- **`WalkConfig` is `Clone + Send`** (was R1). The engines clone it
  into the walker thread instead of sharing it by reference: the
  producer runs on its own thread and the config is small. Cost if
  wrong: a trivial refactor.
- **The engines hold the store in a `RefCell`** (was R2), for the
  reason above. Today `crates/fileset/src/engine/update.rs` still does;
  it takes the store out of the cell once the pipeline has ended, for
  the sweep.
- **The `Progress` trait and `NoProgress` came first, the terminal
  spinner `TermProgress` later** (was R3), because the first tests
  needed no terminal. All three are in
  `crates/fileset/src/progress.rs`.
- **The reorder buffer is a `BTreeMap` capped at `JOB_CAPACITY + jobs`
  events** (was R5). Hashed results arrive out of order and must leave
  in walk order. The cap bounds memory whatever the size of the tree. It
  was traced free of deadlock: the walker cannot be more than
  `JOB_CAPACITY` entries ahead of the slowest hasher, plus one job in
  flight per thread. Cost if wrong: none observed; a bug would show as a
  hang under load. `JOB_CAPACITY` and `WALK_CAPACITY` are both 1024 in
  `crates/fileset/src/pipeline.rs`.
- **A failed xattr or `readlink` call warns and keeps the entry**,
  instead of dropping the subtree (was part of R12).
- **The walker thread got a 256 MiB stack** so that deep trees would not
  overflow the recursive search (was part of R12). Superseded ten days
  later; see part 2.
- **The deep-tree test uses depth 2000** (was R14). The plan said 2500,
  which exceeds `PATH_MAX` on Linux, and the test must create the tree
  it walks. 2000 is well past the default stack limit. Today the test
  (`deep_tree_does_not_overflow_the_stack` in
  `crates/fileset/tests/engine.rs`) uses 2000, except on macOS and
  FreeBSD, where it goes as deep as their 1024-byte path limit allows.

### 2. A parallel walk (2026-10-29)

- **Directories are listed on a pool; events still come out in walk
  order** (was R30). `--walk-threads` threads each list, sort and stat
  one directory at a time; the walk thread emits. On the volume above:
  56 s with 1 thread, 24 s with 4, and identical manifests. The walk no
  longer recurses, so the 256 MiB stack is gone.
- **Listings run in walk order, behind a window** (was R31). Each
  directory is keyed by its path of child indices, whose order is walk
  order; the pool takes the earliest pending one. A fixed number of
  listings per thread may be held ahead of the emitter, except the one
  the emitter waits for, which always runs. That one is the earliest
  pending key, since it was queued when its parent finished. Cost if
  wrong: a deadlock, which the exception rules out, or memory, which the
  window bounds.
- **The default is 4 threads, not the CPU count** (was R32), from the
  table above. It is separate from `-j`. Cost if wrong: another
  filesystem may prefer another count, which the flag covers.
  `DEFAULT_THREADS` in `crates/fileset/src/walk.rs` is 4 today.
- **The default stayed 4** after xattr reads were skipped (was R39).
- **The window is 1024 listings per thread, up from 64** (was R40). A
  no-change `update` of the volume went from 15 to 18 s down to about
  13 s (the commit gives 15.8 to 17.2 s and 13.0 to 13.3 s). Peak memory
  stayed around 150 to 175 MB, since listings average under five entries
  (the commit gives 139 MB before and 160 MB after).
  `WINDOW_PER_THREAD` is 1024 today.

### 3. `update` writes only what changed (2026-10-19 and 2026-10-29)

- **`update` claims its generation number before the walk** (was R13,
  2026-10-19). The new number is written to the meta rows first, so an
  interrupted run cannot leave entries that a later sweep takes for
  current. The regression test interrupts a real update after a
  committed batch instead of planting a ghost entry, because the fixed
  binary can no longer produce one. Since R33 the sweep goes by what the
  walk saw, not by generation; the claim still gives every run's writes
  a number of their own.
- **The fjall sweep works in chunks of 2000**, so memory stays bounded
  during `update` (was part of R12).
- **Only rows that differ are written; the sweep drops what the walk did
  not see** (was R33). Every entry is looked up, directories and
  symlinks too, and an entry equal to its row but for the generation is
  left alone. A row's generation now says which run last wrote it. The
  no-change `update` that wrote about 2 GB (every row and every xattr
  rewritten, then checkpointed) now writes next to nothing. Its wall
  time hardly moves, since the walk sets it.
- **The seen set holds 128-bit BLAKE3 prefixes of the paths** (was R34).
  Cost if wrong: a vanished path whose prefix equals a seen path's would
  survive the sweep. At 2^-128 per pair that is not a practical risk.
- **The SQLite sweep pages through the keys, 2000 at a time, inside one
  transaction** (was R35). It deletes between pages, not under an open
  cursor on the same table. The `entries_generation` index no longer
  serves a query. It stays, to avoid a schema migration, and costs only
  on rows that are written.

### 4. The walk threads look entries up (2026-10-29)

- **`update` reuses the manifest's xattrs for an entry whose kind,
  inode, size, mtime and ctime match** (was R36). Setting, changing and
  removing an xattr each update the ctime; this was checked on APFS. On
  the volume it saves about 3.3 million `listxattr` and `getxattr`
  calls: a no-change `update` went from 21.6 s to 17.5 s and its system
  time from 57 s to 26.5 s. `--force-xattr-reads`, on `update` only
  like `--rehash`, reads them all. `init` has nothing to reuse.
  `check` always reads, since verifying is its job.
- **The walk threads do the lookups** (was R37). The reuse decision
  falls right after the `lstat`, so each walk thread asks the manifest
  through a `Reader` and the entry carries what it found to the engine,
  which does not look it up again. For SQLite a reader is a set of
  read-only connections, which WAL mode lets read while the store
  writes. For fjall it is a shared keyspace handle. A row is looked up
  before the engine can write it, since entries are written only after
  they are emitted. Cost: with `--force-xattr-reads` the walk threads
  carry both loads, and the run is slower than before this change (26 s
  against 21.6 s).
- **An entry whose xattrs could not be read in full is flagged
  `XATTRS_PARTIAL` and read again on every update** (was R38). Without
  the flag the partial set would be reused silently and its warning
  would show only once. With it, `--fail-on-warnings` keeps failing
  until the attributes can be read. The flag lives in the existing
  `flags` column, so no migration.
- **A lookup is one query, and a directory's lookups share one read
  transaction** (was R41). The row and its xattrs come back from one
  `LEFT JOIN`, and `Reader::get_many` reads all the names of a listing
  in one transaction. In the walk threads, lookups fell from 25% to 18%
  of the time, the per-query read-lock set-up from about 7% to under 1%,
  and waits on SQLite's internal mutexes from about 5% to 2%. A
  no-change `update` went from 13.1 s to 12.0 s, user time from 9.3 s
  to 7.0 s. When this was decided only SQLite overrode `get_many`;
  today the redb reader does too, and fjall uses the default loop.
- **No mmap and no larger page cache on the reader connections** (was
  R42), for the reasons under "Options considered".
- **`update` stops at the first lookup that fails** (was R43). The
  entry is not sent to be hashed, and the sink fails when its turn
  comes, which stops the walk and the hashers. Entries ahead of it in
  walk order are still recorded, as in any interrupted run.
- **`check` looks entries up through the walk too** (2026-11-21,
  [#189](https://github.com/irsync-dev/irsync/issues/189), [#198](https://github.com/irsync-dev/irsync/pull/198)). `check` had asked the store for every entry
  one at a time, and a second time for every regular file to decide
  whether to hash it. On a SQLite manifest opened read-only each lone
  lookup is a read transaction of its own in rollback-journal mode: file
  locks, a check for a leftover journal and a re-read of the file
  header, about 11 µs against 4 in a batch. Now `check` hands the walk
  a reader, as `update` does, and each `Observed` carries what the
  manifest holds: one lookup per entry instead of up to two. `check`
  sets `force_xattr_reads`, so xattrs are still read from the tree. A
  failed lookup stops the run when the entry's turn comes, with the
  message `update` uses.

### 5. The fjall store (2026-10-19 and 2026-11-21)

- **A marker check before opening** (was part of R12): a directory
  without fjall's `version` file and `keyspaces/` directory is refused,
  so a wrong `--manifest` gives a clean error and is never created in
  or corrupted. The check is in `FjallStore::open` in
  `crates/fileset/src/store/fjall.rs`.
- **The filter and index block of every table are pinned in memory**
  (2026-11-21, [#188](https://github.com/irsync-dev/irsync/issues/188), [#196](https://github.com/irsync-dev/irsync/pull/196)). The cause of the 71 µs lookups:
  fjall keeps the filter block only of its newest tables in memory and
  reads the others through its block cache of 32 MiB. That cache is
  split into four shards per CPU, and a block larger than one shard is
  never kept. With eight CPUs a shard is 1 MiB; the filter of a table of
  a million entries is larger, so every lookup read and checksummed it
  again. The same run limited to two CPUs (16 MiB shards) was fast,
  which confirmed it. The `entries` keyspace is now created with both
  blocks pinned (`entries_options`). The index block is pinned too
  because it would hit the same limit on a machine with more CPUs.
- **Existing manifests keep the old behaviour.** fjall stores a
  keyspace's options when it is created. A manifest made before this
  change stays slow until it is made again with `init`.

### 6. The redb store (2026-11-21 to 2026-12-08)

`fileset init --store redb` ([#192](https://github.com/irsync-dev/irsync/issues/192), [#200](https://github.com/irsync-dev/irsync/pull/200)) keeps the manifest in
one file, `.fileset.redb`. What was checked before building, and what
came of it:

- **Reading is only reading.** `check` and `list` open the file with
  `open_read_only`. Under `strace` a `check` opens it `O_RDONLY`,
  takes read locks on byte ranges of it, and creates, writes and renames
  nothing. A test runs `check` and `list` on a manifest and a tree
  with the write permission taken away.
- **Readers beside the writer** are read transactions on the one open
  database. A second, read-only open is refused while it is open for
  writing.
- **Compaction.** redb never gives freed pages back, and it grows its
  file in large steps: after an `update` that changed 1,000 of a
  million entries the file was twice the size. `Store::compact` runs
  after the last write of `init` and `update`, in `Maximum` mode, and
  `--no-compaction` skips it.
- **A killed run.** Batches of entries are committed without forcing
  them to disk, except once a second, and the meta rows that end a run
  force everything. So a killed `update` loses at most about a second
  of work, not all of it. The file is then left in need of a repair,
  which only an open for writing makes: `check` and `list` say so, and
  the next `update` repairs it. `unfinished_manifest` opens a redb
  manifest for writing for this reason.
- **The sweep does not use `retain`**, as told above.
- **Record format.** The protobuf encoding of the fjall store, reused,
  with the checksum after it.
- **`locate`.** A file named by `--manifest` is redb if it starts with
  redb's magic bytes, and SQLite otherwise.

#### Damaged and crafted files

This is where redb is weakest. It verifies page checksums only when it
repairs a file or is asked to check it on open, never on a plain read.
Of 4,000 random corruptions of a manifest, a plain read-only open handed
back altered entries in about one in ten, and redb panicked in about
170. So:

- Every entry is stored with four bytes of the BLAKE3 hash of its path
  and content, checked on every read. That is 4 bytes an entry, 4 MB a
  million.
- Every read through redb runs under `catch_unwind`, and a panic is
  reported as a damaged manifest.
- `for_each` refuses paths that do not rise, as the SQLite store does
  (that guard came with [#155](https://github.com/irsync-dev/irsync/pull/155)).
- An open for writing turns on redb's integrity check, which verifies
  every page before anything is written on top.

With these, the same 4,000 corruptions gave an error or the stored
entries, every time. A smaller run of them is a test.

The follow-ups of [#206](https://github.com/irsync-dev/irsync/issues/206) ([#237](https://github.com/irsync-dev/irsync/pull/237), 2026-11-22):

- **redb's panic message is kept off stderr.** A panic hook drops it
  when the panic comes from redb's source while a guarded read runs on
  that thread, and prints every other panic as before. The hook tells
  redb's panics by the source path, a directory named `redb-` and the
  version. If that ever stops matching, the message prints again.
- **The meta table holds a digest of all entries**: 16 more bytes of
  each entry's hash, combined with XOR. Every write updates it in the
  transaction that changes the entries, and a read of all entries, as
  `check` and `list` make, compares it. It finds an entry that is
  gone, or is the one an earlier run stored, in a file that is otherwise
  sound. It is no defence against a file made on purpose, whose maker
  can write a digest to match ([#247](https://github.com/irsync-dev/irsync/pull/247) says so in the book's threat
  model). A manifest without the digest is refused: there is no
  migration.
- **A fuzz target.** The panic hook also keeps redb's caught panics from
  libFuzzer's hook, which is the one that aborts. The `redb_manifest`
  target opens altered redb files as `check` and `list` do, and fails
  only on a panic of `fileset`'s own or one outside a guarded read. Its
  first 180,000 runs found nothing.
- **A real read-only mount.** It was not tried at first, since it needs
  root. Now a test runs `check`, `list` and `update` with the tree
  bound read-only in a mount namespace of its own, made with Bubblewrap,
  an unprivileged `unshare`, or `sudo` on a CI runner.

Then [#246](https://github.com/irsync-dev/irsync/issues/246) ([#251](https://github.com/irsync-dev/irsync/pull/251), 2026-11-23): on macOS a second test does the
same on a disk image attached for reading only, which needs no root. On
FreeBSD, where redb locks the whole file instead of ranges, a third test
mounts the tree read-only somewhere else with nullfs. An ordinary user
may do that once root sets `vfs.usermount=1` and loads nullfs, which
`.github/scripts/freebsd-vm.sh` does. The macOS test later proved flaky
when detaching the image returned "Resource busy" ([#419](https://github.com/irsync-dev/irsync/issues/419)); [#533](https://github.com/irsync-dev/irsync/pull/533)
retries the detach.

Then [#250](https://github.com/irsync-dev/irsync/issues/250) ([#512](https://github.com/irsync-dev/irsync/pull/512), 2026-12-05): a file can be crafted to make a
plain read-only scan run for ever. Its branch pages list the same child
again and again and end in a leaf with no entries. The scan walks every
path, 2^40 leaves at 40 levels, about 18 hours, and returns neither an
entry nor an error, so the guard in `for_each` never fires. redb has
allowed its integrity check on a read-only open since 5.0.1
(cberner/redb#1713). Now every open, for reading too, turns it on. It
reads the whole file, visits each page at most once, refuses such a
file, and reports any failure as a damaged manifest. On a manifest of
200,000 entries (21 MB) it made no measurable difference to `list`
(0.41 s) or `check` (1.03 s), since those read every page anyway. With
the check on every open, the cases of the random-damage test now fail at
the open, before redb reads a damaged page. A test builds the crafted
file, and the fuzz target fails on an input that takes over 10 seconds.

## Consequences

### What gets better

- A no-change `update` of the 1.7M-entry volume went from about 56 s
  and 2 GB of writes to about 12 s and next to no writes, over the steps
  of 2026-10-29.
- The manifest does not depend on the thread count.
- `check` on a SQLite manifest of 200,000 empty files went from 5.8 s
  to 1.26 s.
- fjall lookups on a reopened manifest of a million entries went from 71
  to 3.8 µs.
- A manifest can travel with its tree onto read-only media and be
  checked there, and a damaged one is reported as damaged.

### What gets worse, or harder

- With `--force-xattr-reads` an `update` is slower than before the
  walk threads took over the lookups (26 s against 21.6 s).
- The seen set costs about 16 bytes of memory an entry during
  `update`, and pinned fjall blocks about 2 bytes an entry.
- A row's generation no longer means "seen in this run". It means "last
  written by this run".
- The `entries_generation` index in SQLite manifests is dead weight on
  written rows.
- Three stores must pass the same suite, and each has its own failure
  modes.
- A redb `update` that changes a tenth of a million entries takes 3.3 s
  against 2.8 s on SQLite: the integrity check on open and the
  compaction are the difference.
- A redb manifest left by a killed run cannot be read by `check` or
  `list` until an `update` or `init` has repaired it somewhere
  writable.
- fjall and redb manifests made before their format-affecting changes
  are not migrated: an older fjall manifest stays slow, and a redb
  manifest without the digest is refused.

### Risks

- **A deadlock in the walk window or the reorder buffer.** Both were
  reasoned free of it; a bug would show as a hang under load. The
  pipeline and walk tests named below cover order and the window.
- **A filesystem where 4 walk threads is the wrong count.** Only APFS on
  one machine was measured. `--walk-threads` covers it.
- **A filesystem where changing an xattr does not update the ctime.**
  Only APFS was checked. `update` would then keep stale xattrs until
  `--force-xattr-reads`; `check` would still report the difference,
  since it always reads them.
- **The redb panic hook depends on a source path.** If it stops
  matching, redb's panic text shows again on stderr; the panic is still
  caught.
- **The checksums in a redb manifest guard against damage, not against
  an author.** Someone who rewrites the manifest can rewrite them too.

### Open points

- **An unreadable fjall manifest directory reports "not a manifest"
  instead of "permission denied"** (parked item 15). The marker check
  runs before the permission error can be told apart. Misleading text
  only; still so in the code today.
- **Sealing whole manifests against rot** is open: [#537](https://github.com/irsync-dev/irsync/issues/537), with
  [#511](https://github.com/irsync-dev/irsync/issues/511) for redb and [#515](https://github.com/irsync-dev/irsync/issues/515) for SQLite.
- **`check` on a fjall manifest still writes into it**, because fjall
  has no read-only open (noted in [#171](https://github.com/irsync-dev/irsync/pull/171), which also refuses a fjall
  manifest with a link inside).
- **No test guards the fjall pinning.** Its effect is only visible as
  time; the benchmark shows it ([#196](https://github.com/irsync-dev/irsync/pull/196)).

## Impact

- **Users:** new flags `--walk-threads N` (default 4),
  `--force-xattr-reads` on `update`, `--store redb` on `init`, and
  `--no-compaction` on `init` and `update`. `update` now stops at
  the first failed manifest lookup instead of hashing everything.
- **Wire protocol:** None. `fileset` does not speak irsync's protocol.
- **Stored state:** a third manifest format, `.fileset.redb`. SQLite
  manifests needed no migration for any of this (`XATTRS_PARTIAL` uses
  the existing `flags` column; the unused index stays). fjall manifests
  made before 2026-11-21 keep unpinned blocks. redb manifests made
  before [#237](https://github.com/irsync-dev/irsync/pull/237) are refused, with a message to run `fileset init`
  again.
- **Security:** a redb manifest from an untrusted source gives an error
  or its stored entries. No input known hangs or crashes `check` and
  `list`: the tests and the fuzz target have found none since [#512](https://github.com/irsync-dev/irsync/pull/512).
  That is not a proof; the book's threat model says what is left.
- **Platforms:** the read-only mount tests differ by system (mount
  namespace on Linux, disk image on macOS, nullfs on FreeBSD). Windows
  is in [ADR-0036](ADR-0036-test-tools-on-windows-and-cross-platform.md).
- **Dependencies:** `redb` (5.0 at first, 5.0.1 since [#512](https://github.com/irsync-dev/irsync/pull/512)), beside
  `fjall` and `rusqlite`, in the workspace `Cargo.toml`. How
  dependencies are admitted is in
  [ADR-0030](ADR-0030-dependencies-and-pinned-tools.md).
- **Performance:** the numbers in this ADR. Size of a million entries:
  redb 102 MB, SQLite 115 MB, fjall 245 MB (104 MB once its journal is
  folded in). fjall preallocates a sparse 64 MiB journal on open; this
  was noted for a planned SQLite-against-fjall benchmark, since size on
  disk is one of its measures, and the book says how to copy such a
  manifest.
- **Documentation:** `book/src/fileset/reference.md` (the options, "The
  redb backend", the fjall journal) and
  `book/src/fileset/how-it-works.md`.

## Implementation

The code is in `crates/fileset/src/`: `walk.rs` (the pool, the window,
the lookups), `pipeline.rs` (the hash pool and the reorder buffer),
`engine/update.rs` and `engine/check.rs`, `store.rs` (the `Store`
and `Reader` traits and `locate`), and `store/sqlite.rs`,
`store/fjall.rs` and `store/redb.rs`.

No rollout steps were needed: each change went straight in. There is no
migration for any store.

One note on process from the first branch: every commit ended with a
co-author trailer naming the model that wrote it, and eleven commits
were rewritten after the fact because subagents on a different model had
used their own name. The project's commits carry no such trailer today.

### How we know it works

Measurements, all on the machines named:

Lookups, `crates/fileset/benches/lookup.rs`, 8 CPUs, manifest on ZFS,
1,000,000 entries, microseconds per entry, before the fixes ([#195](https://github.com/irsync-dev/irsync/pull/195)):

| Store  | Phase       | `get` | reader `get` | `get_many` |
| ------ | ----------- | ----- | ------------ | ---------- |
| sqlite | written     | 5.4   | 5.5          | 3.7        |
| sqlite | reopened-rw | 6.0   | 6.1          | 3.7        |
| sqlite | reopened-ro | 11.1  | 11.3         | 3.8        |
| fjall  | written     | 3.7   | 3.8          | 3.9        |
| fjall  | reopened-rw | 71.0  | 71.7         | 72.5       |
| fjall  | reopened-ro | 72.0  | 72.3         | 72.4       |

fjall after pinning ([#196](https://github.com/irsync-dev/irsync/pull/196)), microseconds per lookup:

| Entries   | Phase       | Before  | After |
| --------- | ----------- | ------- | ----- |
| 1,000,000 | written     | 3.7     | 3.7   |
| 1,000,000 | reopened-rw | 71.0    | 3.7   |
| 1,000,000 | reopened-ro | 72.0    | 3.8   |
| 4,000,000 | reopened-ro | not run | 4.7   |

`check` through the walk ([#198](https://github.com/irsync-dev/irsync/pull/198)): 200,000 empty files in 400
directories, SQLite manifest on ZFS, 8 CPUs, five runs each: 5.8 s
before and 1.26 s after in the default and `--relaxed` tiers, 5.9 s and
1.27 s with `--paranoid`. Empty files make the lookup share as large as
it gets. The reports of the old and the new binary on a tree with added,
deleted and changed entries were identical.

redb ([#200](https://github.com/irsync-dev/irsync/pull/200)): a lookup takes about 2 µs, written or reopened, single
or in batches (SQLite 3.5 to 11, fjall 3.8). On a million empty files
`init` takes 6.2 s (SQLite 7.8) and `check` 5.7 s (6.4). An `update`
that changes a tenth of them takes 3.3 s (2.8).

Tests:

- `pipeline_preserves_walk_order_with_parallel_hashing` and
  `pipeline_reorder_window_bounds_what_waits_behind_a_slow_hash` in
  `crates/fileset/src/pipeline.rs`.
- `walk_order_does_not_depend_on_the_thread_count` and
  `walk_sink_error_stops_every_thread` in `crates/fileset/src/walk.rs`.
- `deep_tree_does_not_overflow_the_stack`,
  `update_sweeps_entries_of_interrupted_run` and
  `update_stops_at_the_first_failed_lookup` in
  `crates/fileset/tests/engine.rs`. Most of that file's tests run once
  for each store; these three name the ones told above.
- `crates/fileset/tests/redb_manifest.rs`: compaction, a killed
  `init` and a killed `update`, and random damage reported as damage
  and nothing else.
- `crates/fileset/tests/damaged_manifest.rs`: rows out of order in
  SQLite, and the crafted redb file of [#250](https://github.com/irsync-dev/irsync/issues/250).
- The three read-only mount tests in `crates/fileset/tests/cli.rs`.
  Each fails instead of skipping when it cannot mount on CI.
- The fuzz target `fuzz/fuzz_targets/redb_manifest.rs`.

### When to revisit

- A filesystem or machine where 4 walk threads, or the 1024 window,
  measures clearly worse.
- fjall gains a read-only open, or changes how its block cache is
  sharded.
- redb verifies checksums on plain reads, which would make some of the
  guards redundant.
- The sealing work of [#537](https://github.com/irsync-dev/irsync/issues/537) lands: it may replace the per-entry
  checksum and the digest, or sit beside them.
- A schema migration of the SQLite store for another reason: drop the
  `entries_generation` index then.

## References

- [ADR-0016](ADR-0016-fileset-manifest-and-verbs.md): what `fileset`
  is for, the manifest and the verbs.
- [ADR-0020](ADR-0020-stress-harness.md): the harness that relies on
  `fileset check`.
- [ADR-0033](ADR-0033-fuzzing-and-static-analysis.md): the fuzz targets.
- [ADR-0036](ADR-0036-test-tools-on-windows-and-cross-platform.md):
  `fileset` on Windows.
- [#188](https://github.com/irsync-dev/irsync/issues/188), [#196](https://github.com/irsync-dev/irsync/pull/196): slow fjall lookups and the pinned blocks.
- [#189](https://github.com/irsync-dev/irsync/issues/189), [#198](https://github.com/irsync-dev/irsync/pull/198): `check` looks entries up through the walk.
- [#190](https://github.com/irsync-dev/irsync/issues/190), [#184](https://github.com/irsync-dev/irsync/pull/184), [#195](https://github.com/irsync-dev/irsync/pull/195): the lookup benchmark.
- [#192](https://github.com/irsync-dev/irsync/issues/192), [#200](https://github.com/irsync-dev/irsync/pull/200): the redb store.
- [#206](https://github.com/irsync-dev/irsync/issues/206), [#237](https://github.com/irsync-dev/irsync/pull/237), [#247](https://github.com/irsync-dev/irsync/pull/247): the redb follow-ups and the threat
  model text.
- [#246](https://github.com/irsync-dev/irsync/issues/246), [#251](https://github.com/irsync-dev/irsync/pull/251), [#419](https://github.com/irsync-dev/irsync/issues/419), [#533](https://github.com/irsync-dev/irsync/pull/533): read-only mount tests
  beyond Linux.
- [#250](https://github.com/irsync-dev/irsync/issues/250), [#512](https://github.com/irsync-dev/irsync/pull/512): the crafted loop and the integrity check on
  every open.
- [#155](https://github.com/irsync-dev/irsync/pull/155), [#171](https://github.com/irsync-dev/irsync/pull/171): scans that refuse rows out of order, and
  manifests that came with a tree.
- [#537](https://github.com/irsync-dev/irsync/issues/537), [#511](https://github.com/irsync-dev/irsync/issues/511), [#515](https://github.com/irsync-dev/irsync/issues/515): sealing manifests, open.
- `book/src/fileset/reference.md` and
  `book/src/fileset/how-it-works.md`: what users are told.

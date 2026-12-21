# ADR-0014: Keep every receiver write inside the destination, through directory handles that follow no links

- **Status:** Accepted
- **Date:** 2026-10-18
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-engine`, `irsync-platform`, `area:security`, `area:platform`, `area:perf`
- **Issues:** [#126](https://github.com/irsync-dev/irsync/issues/126), [#381](https://github.com/irsync-dev/irsync/issues/381), [#375](https://github.com/irsync-dev/irsync/issues/375), [#399](https://github.com/irsync-dev/irsync/issues/399), [#400](https://github.com/irsync-dev/irsync/issues/400), [#451](https://github.com/irsync-dev/irsync/issues/451), [#463](https://github.com/irsync-dev/irsync/issues/463), [#973](https://github.com/irsync-dev/irsync/issues/973)
- **Pull requests:** none for the first decisions, which predate the project's pull requests. Later work: [#159](https://github.com/irsync-dev/irsync/pull/159), [#177](https://github.com/irsync-dev/irsync/pull/177), [#178](https://github.com/irsync-dev/irsync/pull/178), [#179](https://github.com/irsync-dev/irsync/pull/179), [#181](https://github.com/irsync-dev/irsync/pull/181), [#186](https://github.com/irsync-dev/irsync/pull/186), [#187](https://github.com/irsync-dev/irsync/pull/187), [#191](https://github.com/irsync-dev/irsync/pull/191), [#194](https://github.com/irsync-dev/irsync/pull/194), [#197](https://github.com/irsync-dev/irsync/pull/197), [#270](https://github.com/irsync-dev/irsync/pull/270), [#273](https://github.com/irsync-dev/irsync/pull/273), [#291](https://github.com/irsync-dev/irsync/pull/291), [#401](https://github.com/irsync-dev/irsync/pull/401), [#404](https://github.com/irsync-dev/irsync/pull/404), [#465](https://github.com/irsync-dev/irsync/pull/465), [#504](https://github.com/irsync-dev/irsync/pull/504)
- **Supersedes:** none

This ADR is written after the fact. It gathers what the project decided
about the safety of the receiving side's writes, from three kinds of
sources that no longer exist: the rulings and parked items in
`docs/IRSYNC_DECISIONS.md`, the stress harness's record of the `NAME_MAX`
bug in `docs/IRSYNC_HARNESS_DECISIONS.md`, and the design of 2026-11-29
for fewer opens per file
(`docs/superpowers/specs/2026-11-29-fewer-opens-per-file-design.md`). It
covers validated relative paths, the directory handles that follow no
link, temporary names that fit `NAME_MAX`, the same guarantee on Windows,
and the later work that made the safe walk cheaper without weakening it.
Old ruling numbers are kept so that citations can be traced. Where the
code has changed since a source was written, the text says what is true
today.

## Summary

Every path the other side sends is a validated relative path, and every
write, rename, delete and metadata change on the receiver goes through a
directory that was opened from a trusted root, one name at a time, with
no link followed. A directory swapped for a symlink or a junction makes
the operation fail; it never leads a write out of the destination.
Temporary names always fit in 255 bytes. Since 2026-11-29 the receiver
opens a file's directory once per file, and Linux lets the kernel do the
walk in one `openat2` call, which cut the opens per received file from
about 53 to 4.7. Since 2026-12-21 macOS does the same with one `openat`
and `O_NOFOLLOW_ANY`.

## Context

The receiver writes files whose names, kinds and link targets come from
the other machine. On a daemon the other machine is a client with a
grant; on a pulling client it is a server. Neither may be able to write
outside the directory it was given: the export on a daemon, the
destination on a client.

Three things can lead a write astray:

- **The path itself.** A leading `/`, a `..` component or a NUL byte in
  a listed path.
- **A link on the way.** A path that was checked once and is used by
  name later can lead somewhere else by then. Whoever can change the
  tree, a second session of the same peer included, may have swapped a
  directory for a symlink in between. The sender decides when a file's
  data arrives, so it can time the swap
  ([#177](https://github.com/irsync-dev/irsync/pull/177),
  [#178](https://github.com/irsync-dev/irsync/pull/178), both part of
  [#126](https://github.com/irsync-dev/irsync/issues/126)).
- **irsync's own temporary files.** They live next to the destination,
  under names made from the entry's name. They must not be followed, must
  not be stranded read-only, and must have a name the file system
  accepts.

The forces: the guarantee must hold on Linux, macOS, FreeBSD and Windows;
it must not rest on reading one system's sharing rules right; and the
walk that gives it costs system calls for every file, which on a small
server became the receiver's largest single cost
([#381](https://github.com/irsync-dev/irsync/issues/381)).

### Requirements

- Must: a path from the other side is relative, with no empty, `.` or
  `..` component and no NUL.
- Must: no symlink (on Windows: no reparse point) below the trusted root
  is followed by any write, rename, delete, hard link or metadata change.
- Must: a directory at the destination is never replaced by a file.
- Must: a temporary file of irsync's own can always be opened again and
  resumed, and its name fits the file system's limit for any entry name
  the file system itself accepts.
- Must: the same reasoning holds on every platform, behind one interface.
- Should: few system calls per received file.

### Out of scope

- Who may connect and which export a path resolves to:
  [ADR-0002](ADR-0002-peer-identity-and-grants.md).
- What metadata is applied, and the rules for special files and hard
  links as such:
  [ADR-0007](ADR-0007-metadata-and-special-files.md). This ADR only says
  through which handles they are applied.
- Which paths the delete pass removes, and when:
  [ADR-0008](ADR-0008-deletion-during-transfer.md).
- The index and its garbage collection, apart from how a leftover
  `.part` is found and removed:
  [ADR-0005](ADR-0005-session-index-and-gc.md).
- Limits on listings and queues, and failing a session that breaks them:
  [ADR-0013](ADR-0013-bounded-queues-and-peer-limits.md).
- The Windows port as a whole, the platform crate's layout and the rule
  that every system call lives there:
  [ADR-0010](ADR-0010-windows-port-and-platform-crate.md) and
  [ADR-0038](ADR-0038-one-job-per-crate.md).
- What the receiver does when the source changes under it:
  [ADR-0015](ADR-0015-source-changes-during-sync.md).
- The stress harness that found the `NAME_MAX` bug:
  [ADR-0020](ADR-0020-stress-harness.md).
- The other costs found in
  [#381](https://github.com/irsync-dev/irsync/issues/381) (index writes,
  allocation, QUIC):
  [ADR-0024](ADR-0024-performance-and-durability-defaults.md).

## Options considered

Options were recorded for two of the decisions only. For the first
rulings (R4, R7, R8, the handling of `.part` files, the `NAME_MAX`
fix): not recorded at the time.

### Containment on Windows (R49, 2026-11-23)

#### Option 1: Handle-relative native calls behind `Dir`

Every operation takes one name and goes through a call relative to an
open directory handle (`NtCreateFile` with a root directory), opened so
that no reparse point is followed.

- **Good:** a handle keeps pointing at its directory whatever happens to
  the name, so the Unix safety reasoning holds unchanged. The standard
  library's `remove_dir_all` uses the same calls on Windows for the same
  race.
- **Bad:** unsafe code that Miri cannot check. The design allowed only
  local NTFS at first.
- **Cost to reverse:** the Windows half of the platform code is
  rewritten; the rest only sees `Dir`.

#### Option 2: Path-based access, with directories held open so they cannot be renamed

- **Bad:** the guarantee rests on reading Windows' sharing rules right,
  and it stops other programs from renaming directories while a sync
  runs.

#### Option 3: The `cap-std` crate

- **Bad:** a large dependency tree on the security-critical path, and
  the guarantee out of our hands.

#### Option 4: Separate platform crates

- **Bad:** the file system layer is built on irsync's own types, which
  would have to move. (A single platform crate, `irsync-platform`, did
  come later, with the crate split of
  [#463](https://github.com/irsync-dev/irsync/issues/463); see
  [ADR-0038](ADR-0038-one-job-per-crate.md).)

### Fewer opens per file (2026-11-29, [#381](https://github.com/irsync-dev/irsync/issues/381))

#### Option A: Let the kernel walk (Linux)

`openat2` with `RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS |
RESOLVE_NO_MAGICLINKS` opens `root/dir` in one call with the same
guarantee: any symlink on the way, or any step outside the root, fails.

- **Good:** N+1 opens become 2 (the root, then the directory).
- **Bad:** Linux only, and not there on kernels before 5.6 or where a
  seccomp filter blocks it, so the walk stays as a fallback.

#### Option B: Walk once per file

A file's operations on the receiver use one parent directory, opened
once when the file's work starts, instead of walking again for each
step.

- **Good:** works on every system.
- **Bad:** changes the protection slightly: a directory moved elsewhere
  during one file's transfer takes that file with it (see the decision).

#### Option C: Keep directories open across files (a per-session cache)

- **Good:** saves the most.
- **Bad:** a directory moved elsewhere while cached keeps taking writes
  through its handle, possibly outside the export, for a whole session.
  Rejected, and named an anti-goal: the symlink protection is not
  weakened to save calls.

The maintainer picked A and B.

## Decision

The decisions follow in time order.

### 1. Paths from the other side are validated relative paths (was R4)

`RelPath` has a validating constructor. It rejects a leading `/`, empty
components, `.` and `..`, and NUL. The canonical form keeps `Eq` and
`Hash` consistent with the component-wise `Ord`.

Today the type is in `crates/irsync-platform/src/paths.rs`. Since the
Windows port a second rule for names from a peer
(`crates/irsync-engine/src/fs/names.rs`,
[#291](https://github.com/irsync-dev/irsync/pull/291)) refuses on Windows
what NTFS cannot hold; [ADR-0010](ADR-0010-windows-port-and-platform-crate.md)
holds that.

### 2. The planner's merge-join drops keys that go back (was R7)

The planner pairs the source listing with the destination listing in one
merge-join. It drops any listing key that is `<=` the last emitted key,
duplicates and out-of-order keys alike, with an error log. Emitting them
can manufacture a spurious delete. Cost: a missed file, but only if a
listing is already corrupt.

Today the drop is in `merge_join` in `crates/irsync-engine/src/plan.rs`.
In addition, a listing that arrives out of order from the peer now fails
the session (`listing out of order`,
`crates/irsync-engine/src/session/listing_stream.rs`); see
[ADR-0013](ADR-0013-bounded-queues-and-peer-limits.md).

### 3. A directory is never replaced by a file (was R8)

A directory at the destination is never replaced by a file. And
`FileWriter::open` restores `u+w` on irsync's own `.part` when opening
it fails with `EACCES`, so a read-only temporary can never be stranded
(a failed finalize may have applied a read-only mode to it).

**Changed on 2026-11-05.** At first an `lstat` before the rename made
the check. Since then the check is the rename itself: it fails with
`EISDIR`, reported as "refusing to replace directory". So the `.part`'s
metadata is applied first, and `u+w` is restored when the rename fails,
which keeps the `.part` resumable. R42, of the same day, tried folding
placing into the last write. It was measured and not merged, so placing
stays its own blocking call; see
[ADR-0024](ADR-0024-performance-and-durability-defaults.md).

Today this is in `crates/irsync-engine/src/part_file.rs`
(`restore_owner_rw`, `open_part`, and the rename in the finalize step).

### 4. Temporaries are opened without following links, and worked on through held descriptors

Recorded with the first receiver (the commit that opens `.part` with
`O_NOFOLLOW` and works on the held descriptor is from 2026-10-17):

- Temporary files are `.irsync.<name>.part` in the destination directory
  (or under `--partial-dir`), and `.irsync.<name>.tmp` for symlinks,
  specials and hard links.
- Parts are opened `O_NOFOLLOW`, and the descriptor is held.
- All metadata and rename operations work on held descriptors and
  directory descriptors, with no-follow resolution.
- Chunks adopted from an existing `.part` are verified by hash before
  use.
- Hard-link targets are containment-checked and resolved with no-follow
  directory look-ups (today `place_hardlink` in
  `crates/irsync-engine/src/session/receiver/planner.rs`).

### 5. Every temporary name fits `NAME_MAX` (2026-10-21)

**The bug.** filegen's `long` name class draws file names of 200 to 255
bytes. The receiver staged each incoming file as `.irsync.<name>.part`
in the same directory, so a name longer than about 242 bytes made the
staging name exceed `NAME_MAX`. The open failed with `File name too long
(os error 36)`, and the client exited 23. The bug was found while
checking the stress harness's design by running its loop by hand, and
the first real runs confirmed it.

What those runs showed: in a default-size push run, iteration 1 passed,
and every iteration from 2 to 15 exited 23 with `check FAILED (added=0
deleted=1..3 changed=0)`. The check report listed the names of 200 bytes
and more as `DEL`. Once such a file exists in the source it never
transfers, so the failure compounds across all later iterations instead
of showing up now and then.

**Decision at the time:** not fixed in the harness project. The harness
reported it as a failed iteration like any other, and a run that wanted
to get past it used `--filegen-set names.max_len=200`. The harness's CI
end-to-end test passed that setting too (item 6 of the builder's
deviations in `IRSYNC_HARNESS_DECISIONS.md`), together with a fixed seed
and a bound of 300 s on each harness run, with a guard that stops a
stray harness on failure. The reasons: a test that fails because of a
known, unfixed bug in the product is noise, and a hung child must not
hang CI. The recorded cost: the test did not exercise long names.

**Fixed on 2026-10-21.** Every temporary name irsync makes (`.part` for
staged files, `.tmp` for symlinks, specials and hard links) comes from
one function, `temp_name` (then `recv::temp_name`, today
`crates/irsync-engine/src/fs/temp_name.rs`). When
`.irsync.<name><suffix>` would exceed 255 bytes, the name is cut, on a
character boundary when it is UTF-8, and `~` plus 16 hex digits of the
name's BLAKE3 hash are put before the suffix. The result fits, and names
that share a long prefix still get distinct temporaries. A 255-byte
entry name still has a temporary.

The limit is the same 255 bytes on every platform. That is `NAME_MAX` on
Linux, macOS and FreeBSD. On Windows, NTFS counts 255 UTF-16 units; a
unit never takes less than one byte in irsync's form of the name
(WTF-8), so a temporary of at most 255 bytes fits there too, and is
sometimes cut sooner than NTFS would need. The test of 255-byte names
(`name_max_entries_transfer`) is Unix-only; no test covers a 255-unit
name on Windows.

A consequence: the garbage collection can no longer turn a part name
back into its destination. It maps every recorded and referenced
destination forward instead, and compares
(`crates/irsync-engine/src/gc.rs`).

The workaround in the CI test was dropped the same day; the test runs
filegen's default names. Its 300 s bound is still there
(`crates/irsync-stress/tests/e2e.rs`).

### 6. Deletes and the GC remove relative to an open parent (2026-11-07)

The minors deferred by the reviews were worked through on 2026-11-07.
The one that belongs here: deletions and the GC's `remove_part` remove
relative to a parent directory opened with `O_NOFOLLOW` for each
component (`unlinkat`), and a swapped parent is a delete error.

The same pass fixed, among others (kept here as the record lists them;
the ADRs of those areas hold the reasons):

- the index takes its write lock up front, refuses a root that does not
  resolve, and forgets the rows of deleted paths
  ([ADR-0005](ADR-0005-session-index-and-gc.md));
- `**` patterns match the full path, and pattern files are bytes
  (`FilterRule.pattern` is `bytes`);
- a missing root is one error, and an unnameable entry a gap;
- `gc_due` treats a last walk in the future as due, and walks again only
  for newly stale rows ([ADR-0005](ADR-0005-session-index-and-gc.md));
- `--bwlimit` follows the rsync man page, `--timeout=0` is none,
  `--parallel 0` is refused;
- `id show --daemon` no longer creates an identity;
- a dry run no longer counts listed files as transferred;
- a host entry's `Address` with `--relay` is refused, and `host:+80` is
  rejected;
- the sender's burst is at most one second of rate;
- golden wire bytes pin `Control` and `DataStreamHeader`
  ([ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md)).

### 7. Every use of a peer's path starts from an open directory (2026-11-20, [#126](https://github.com/irsync-dev/irsync/issues/126))

The manual review of path handling in
[#126](https://github.com/irsync-dev/irsync/issues/126) found that the earlier
protection covered the last name only. A session still opened, created,
renamed, changed and deleted by full path name, after checking the
parent directories once. A directory on the way, swapped for a symlink
after the check, was followed.

The fix, in steps:

- [#177](https://github.com/irsync-dev/irsync/pull/177): files a session reads
  (hashing, sending, cloning for
  `--paranoid`, the receiver's old copy, the stats of a path the other
  side named) are opened from the base directory down, one component at
  a time, with no symlink followed.
- [#178](https://github.com/irsync-dev/irsync/pull/178): every write does the
  same and then works on the final name
  from that descriptor: the `.part` file and the directory it needs,
  new directories, symlinks, FIFOs and device nodes, metadata, the delete
  pass and the rename into place. A relative `--partial-dir` is part of
  the path below the base, so a symlink at its name is refused. An
  absolute one is the user's own choice on that machine.

The base is the export's directory on a daemon and the local root on a
client, so a swapped component of the session root is covered too.
[#179](https://github.com/irsync-dev/irsync/pull/179), the third step, made the
walk that lists a tree check every entry through its directory as well.
[#186](https://github.com/irsync-dev/irsync/pull/186) did the same for chunk
sources and clone folders,
[#194](https://github.com/irsync-dev/irsync/pull/194) for
the destination of a pushed single file, and
[#191](https://github.com/irsync-dev/irsync/pull/191) added the tests
for a directory swapped in the middle of a walk, a send, an append and a
clone. The book's threat model
([#159](https://github.com/irsync-dev/irsync/pull/159),
[#181](https://github.com/irsync-dev/irsync/pull/181),
[#187](https://github.com/irsync-dev/irsync/pull/187)) says what
is and is not defended.

The cost recorded then: one more `openat` per directory level for each
file opened. Decision 9 below deals with it.

### 8. On Windows, containment is handle-relative native calls (was R49, 2026-11-23)

Every operation below a root goes through `Dir`: a directory held open,
worked on by a single name, never following a link. On Unix that is the
`openat` family. On Windows a `Dir` is a handle from `NtCreateFile`
relative to its parent's handle, opened so that no reparse point is
followed, and checked to be a directory and not a reparse point. Rename,
delete and hard link act on handles.

A handle keeps pointing at its directory whatever happens to the name.
So the Unix safety reasoning holds unchanged, and a directory swapped
for a junction in the middle of a sync cannot redirect a write, a delete
or a read. The other options lost for the reasons given under "Options
considered".

The unsafe calls are one small function each, in what is today
`crates/irsync-platform/src/windows/native.rs`. Miri cannot check them,
so the attack tests (a directory swapped for a junction while operations
run below it) cover them on real NTFS in CI.

**Amended on 2026-12-04 (R55,
[#399](https://github.com/irsync-dev/irsync/issues/399),
[#504](https://github.com/irsync-dev/irsync/pull/504)).** The design allowed
only local NTFS: a root on anything else (a network share, a mapped
drive, ReFS, FAT) was refused at the start, because the handle calls,
reparse points, file ids and rename options are NTFS's. Since R55, roots
on ReFS, exFAT and FAT32 are allowed as well.
[ADR-0010](ADR-0010-windows-port-and-platform-crate.md) holds R55 and
the rest of the port.

`Dir` was introduced for Unix in
[#270](https://github.com/irsync-dev/irsync/pull/270) and built for Windows in
[#273](https://github.com/irsync-dev/irsync/pull/273); the receiver, deleter
and scanner came to Windows in
[#291](https://github.com/irsync-dev/irsync/pull/291),
and [#404](https://github.com/irsync-dev/irsync/pull/404) wrote the limits
into the book. With [#465](https://github.com/irsync-dev/irsync/pull/465) the
code
moved from the `platform` module of the `irsync` crate into the crate
`irsync-platform`.

### 9. Open a file's directory once, and let Linux walk in one call (2026-11-29, [#381](https://github.com/irsync-dev/irsync/issues/381))

**Why.** On a one-CPU server (aragorn), a push of 63,000 small files
(the design's figure; the measurements under "Impact" give the tree as
77k files, 77,373 entries in
[#381](https://github.com/irsync-dev/irsync/issues/381)) kept the CPU
busy. The daemon then dropped packets and held the client up: about 1m30s of waiting in a 3-minute push. `perf` put about 15% of
all CPU in the safe path walk. `strace` counted 112,000 `openat` and
112,000 `close` calls in 20 s for about 2,100 finished files: about 53
opens per file. Every operation on a path repeated the walk from the
root, and a file's life on the receiver (make the part file's parent,
open the part file, check it, set mode, owner and times, rename it into
place) did it many times over: six walks from the root for each new
file, as [#401](https://github.com/irsync-dev/irsync/pull/401) counted.

**Goals.** Far fewer `openat` and `close` calls per received file,
measured on aragorn. The same protection as before: no symlink below the
root is followed, and nothing leads outside the root.

**Non-goals.** Index writes (SQLite, about 9%), allocation and page
faults (about 12%) and QUIC (about 8%): later, each on its own. The
sending side's walk: it reads, and the listing already uses `DirStack`.
macOS, FreeBSD and Windows get B only, not A.

**Anti-goal.** Weakening the symlink protection to save calls, for
example by keeping directories open across files (option C).

**A, on Linux.** `open_dir_beneath`, and `create_dir_all_beneath`'s
look-ups of directories that exist, open the root as before with
`Dir::open_root`, then the rest with one `openat2` call
(`Dir::open_beneath`). An empty path stays the root itself. The errors
keep their meaning: `ELOOP` (a symlink on the way) and `EXDEV` (outside
the root) become the same refusal as before, "a path component is a
symlink or not a directory"; `ENOENT` and `ENOTDIR` stay as they are,
so callers that create missing directories behave the same. If `openat2`
is not there (`ENOSYS` on kernels before 5.6, or `EPERM` from a seccomp
filter, which some container runtimes have), the process falls back to
the walk for good. It checks once, remembers the answer in a static, and
logs it at debug level. Other systems keep the walk.

**A, on macOS (2026-12-21,
[#973](https://github.com/irsync-dev/irsync/issues/973)).** macOS 11 and
later have `O_NOFOLLOW_ANY`: `openat` with it refuses a symlink anywhere
on the path, the last component included, with `ELOOP`. `Dir::open_beneath`
uses it there. It refuses a leading `/` or a `..` component itself, before
the call, with the same `ELOOP`, since those are the only other ways out;
a `RelPath` never has them anyway. `ENOENT` and `ENOTDIR` keep their
meaning, as on Linux. Newer macOS versions also have `O_RESOLVE_BENEATH`,
which refuses a way out in the kernel; it is not needed, given the check
before the call, and the `libc` crate does not have it yet. A kernel
before macOS 11 (Darwin 20, read once with `uname`) may ignore
`O_NOFOLLOW_ANY` and follow a link, so there the walk stays.

Each file the sender reads used to cost a walk of every directory down to
it, from 16 threads at once, and that walk was most of the kernel time of
a Mac pushing many small files. Pushing 2.5 GB in 37,625 files from arwen
(M4 Max) to eowyn over 1 Gbit/s, three rounds in turn, medians:

|                     | walk   | one call |
| ------------------- | ------ | -------- |
| Mac CPU, kernel     | 150 s  | 58 s     |
| Mac CPU, irsync     | 11.2 s | 11.2 s   |
| push                | 31.0 s | 26.1 s   |

rsync over ssh moves the same tree with about 6 s of CPU, so the rest of
#973 stays open.

**B, everywhere.** The receiver works on a file through one value that
holds the parent directory, opened by the walk when the file's work
starts, and the file's name in it: one for the destination and one for
its part file, which lives under the part root. The part file's create,
open and size check, the metadata calls, the final `lstat` and the
rename into place all go through those directories. A later file opens
its own. `Beneath` stays for code that does one thing to a path. In the
code the value is `At` (`crates/irsync-engine/src/fs/safe.rs`), held by
`FileWriter` as `dest_at` and `part_at`.

**What B changes about the protection.** Before, each step walked again,
so a directory swapped for a symlink between two steps of one file made
the later step fail. With B, the later steps go on in the directory
opened at the start. That directory was reached without following any
symlink and was inside the root then. Someone who moves it elsewhere
during that file's transfer can have that one file finished there.
Moving a directory needs write access to both places, so they could have
written the file there themselves. The window is one file's life, not a
whole session as with C. Nothing is written through a symlink put at the
old name.

The design expected the window to be "typically under a second". The
book now words it more carefully: the window starts when the receiver
opens the writer for the file, which can be well before its data
arrives, and ends when the file is in place
(`book/src/explanation/threat-model.md`).

**Settled while building** (left open by the design,
[#401](https://github.com/irsync-dev/irsync/pull/401)):

- The open-file budget. The planner counts 3 handles for each file in
  flight, 4 with `--partial-dir` (`fds_per_inflight` in
  `crates/irsync-engine/src/session/receiver/planner.rs`), and the new
  directory opens wait out a short `EMFILE` instead of failing the file.
- The sender. Its `open_regular_beneath` goes through the same
  `open_dir_beneath`, so reads on Linux use the one-call open too.
- The test that swapped a directory for a link between a file's steps
  changed on purpose: `a_directory_swapped_for_a_link_gets_no_placed_file`
  became `a_directory_moved_mid_file_keeps_the_file_in_it`.

## Consequences

### What gets better

- A hostile or broken peer cannot name a path outside the root, and
  cannot time a symlink or junction swap to move a write, a delete, a
  hard link or a metadata change out of it.
- One reasoning for every platform: a handle keeps pointing at its
  directory. The engine sees only `Dir`.
- Any entry name the file system accepts can be transferred, 255-byte
  names included.
- About 4.7 opens per received file instead of about 53.

### What gets worse, or harder

- Every access costs at least one directory open. On other systems, on
  Linux without `openat2` and on macOS before 11, it costs one per path
  component.
- A file in flight holds a directory handle (two with `--partial-dir`),
  which lowers how many files fit under the open-file limit.
- A shortened temporary name cannot be turned back into its destination,
  so the GC maps forward and compares.
- On Windows the guarantee rests on unsafe native calls that Miri cannot
  check; only tests on a real file system cover them.
- A directory moved away during one file's transfer takes that file with
  it.

### Risks

- **The Windows calls are read wrong.** Reduced by keeping each unsafe
  call in one small function and by the junction attack tests in CI. If
  wrong, the Windows half of the platform code is rewritten; the rest
  only sees `Dir`.
- **`openat2` or `O_NOFOLLOW_ANY` behaves differently from the walk.** Reduced by tests that
  run the same cases through both, and a test hook that forces the walk.
- **The merge-join drop hides a listing bug.** It logs an error, and the
  cost is a missed file only when a listing is already corrupt.

### Open points

Two items were parked after the final review of the first version
("2.2 Parked after final review" in `IRSYNC_DECISIONS.md`), judged real
but not load-bearing:

- A `PermissionDenied`/`restore_owner_rw` window can leave a placed,
  verified file with extra `u+rw` bits. The next `-p` run fixes it.
  Still as recorded; `restore_owner_rw` is in
  `crates/irsync-engine/src/part_file.rs`.
- The rename after the dev+ino check was still by path, which left a
  window for a swap of the parent directory, open to a local attacker
  only. **Changed since:** the check (`still_same_file`) and the rename
  now both go by name in the directory the writer holds open
  (`At::rename_to`), so a swapped parent no longer redirects the rename.
  What is left is decision 9's trade-off, and that the check and the
  rename are still two calls on a name in that directory.

Left open by [#178](https://github.com/irsync-dev/irsync/pull/178) and closed
since: the walk that lists a tree went
by name (since [#179](https://github.com/irsync-dev/irsync/pull/179) it checks
every entry through its directory, as the threat model says), and local
chunk copies were opened by name
([#186](https://github.com/irsync-dev/irsync/pull/186)).

[#194](https://github.com/irsync-dev/irsync/pull/194) found two things and
left them open: a push of a single file onto a symlink told the client
whether a path outside the export is a directory, and the first part of
a relative path was read as an export's name even without a grant for
it. **Closed since** by
[#197](https://github.com/irsync-dev/irsync/pull/197), on 2026-11-21: where
such a link leads is worked out inside the export only, and an export's
name counts only for a client that may use its directory. The threat
model no longer lists them.

## Impact

- **Users:** an entry below a swapped directory, or one that would
  replace a directory with a file, fails on its own with a message
  ("a path component is a symlink or not a directory", "refusing to
  replace directory"). A relative `--partial-dir` that is a symlink is
  refused. Names up to 255 bytes transfer.
- **Wire protocol:** none.
- **Stored state:** none in format. The GC matches leftover `.part`
  files by mapping destinations forward.
- **Security:** this is the decision. The threat model in the book names
  the one accepted window (a directory moved during one file's
  transfer).
- **Platforms:** Unix uses the `openat` family; Linux adds `openat2`
  with a fallback, macOS `O_NOFOLLOW_ANY`; Windows uses handle-relative native calls. All of it
  is in `crates/irsync-platform/src/`.
- **Dependencies:** none added. `cap-std` was considered and not taken.
- **Performance:** measured on aragorn (1 vCPU), pushing a 2.5 GB tree of
  77k files from gimli over a link with a 143 ms round trip
  ([#401](https://github.com/irsync-dev/irsync/pull/401)):

  |                         | before        | after                     |
  | ----------------------- | ------------- | ------------------------- |
  | opens per finished file | ~53           | 4.7                       |
  | packet loss             | 3.3–3.4%      | 0.7–2.3%                  |
  | push                    | 3m03s–3m34s   | 2m59s–3m00s               |
  | waiting on the daemon   | 1m11s–1m29s   | 1m30s                     |
  | aragorn CPU busy        | ~93%          | ~92% (daemon 72% → 66%)   |

  The design expected fewer than 10 opens per file. The opens went away,
  but the push did not get faster: the CPU was still saturated. That is
  why [#401](https://github.com/irsync-dev/irsync/pull/401) is part of
  [#381](https://github.com/irsync-dev/irsync/issues/381) and not its fix; the
  rest is in
  [ADR-0024](ADR-0024-performance-and-durability-defaults.md).
- **Documentation:** `book/src/explanation/threat-model.md`,
  `book/src/reference/limitations.md` (Windows), and "The platform
  module" in `book/src/contributing/testing.md`.

## Implementation

- Paths: `crates/irsync-platform/src/paths.rs` (`RelPath`).
- The directory handle: `Dir` in `crates/irsync-platform/src/unix.rs`
  and `crates/irsync-platform/src/windows.rs`, with the unsafe Windows
  calls in `crates/irsync-platform/src/windows/native.rs`.
- The containment layer, written once on `Dir`:
  `crates/irsync-engine/src/fs/safe.rs` (`open_dir_beneath`,
  `create_dir_all_beneath`, `Beneath`, `At`).
- Temporary names: `crates/irsync-engine/src/fs/temp_name.rs`.
- The writer: `crates/irsync-engine/src/part_file.rs`. Deletes:
  `crates/irsync-engine/src/delete.rs`. GC:
  `crates/irsync-engine/src/gc.rs`.
- Migration: none. Rollout: straight in, each time.

### How we know it works

- Temporary names: the `temp_names` module in
  `crates/irsync/tests/recv.rs`, `gc_handles_shortened_part_names` in
  `crates/irsync/tests/gc.rs`, and `name_max_entries_transfer` in
  `crates/irsync/tests/posix_extras.rs` (every entry kind with a 255-byte
  name, both directions, synced twice). Verified with the stress harness
  on 2026-10-21: seed 11, 40 iterations, default names, both directions,
  40 passes each and a clean `--paranoid` check.
- The merge-join: `merge_join_out_of_order_drops_the_key_that_goes_back`
  in `crates/irsync/tests/plan.rs`.
- Swapped directories: the tests of
  [#177](https://github.com/irsync-dev/irsync/pull/177),
  [#178](https://github.com/irsync-dev/irsync/pull/178) and
  [#191](https://github.com/irsync-dev/irsync/pull/191).
  Two writer tests were seen to fail on the old code (a `.part` was
  created outside), and the hasher test hashed the file outside the tree.
- `Dir` on every platform: `crates/irsync-platform/src/dir_tests.rs`,
  with junctions and other Windows-only cases in
  `crates/irsync-platform/src/dir_tests/windows.rs`. The `attack` module
  of `crates/irsync/tests/containment.rs` swaps a directory for a link
  while operations run below it. These must pass on Linux, macOS and
  Windows.
- `openat2` and `O_NOFOLLOW_ANY`: the tests in
  `crates/irsync-engine/src/fs/safe.rs` run the cases of
  `open_dir_beneath_refuses_symlinked_components` through both the
  one-call open and the forced walk, check that the fast side really is
  that call, and that a way out is refused. They run on Linux and macOS.
- Once per file: `a_directory_moved_mid_file_keeps_the_file_in_it` in
  `crates/irsync/tests/recv.rs`.
- Hard links: `place_hardlink_never_follows_symlinked_components` in
  `crates/irsync-engine/src/session/receiver/planner.rs`.

### When to revisit

- A platform is added: it needs a `Dir` with the same guarantee, and the
  attack tests must pass there.
- The per-file cost on the receiver shows up in a profile again. Option C
  stays rejected; [#451](https://github.com/irsync-dev/irsync/issues/451)
  tracks one hand-off of a small file's disk
  work instead of one per step.
- FreeBSD gains a one-call open that refuses links as `openat2` does.
- The window of decision 9 turns out to matter in a real deployment.

## References

- [#126](https://github.com/irsync-dev/irsync/issues/126): the threat model
  and the manual review of how remote paths
  are handled; [#159](https://github.com/irsync-dev/irsync/pull/159),
  [#177](https://github.com/irsync-dev/irsync/pull/177),
  [#178](https://github.com/irsync-dev/irsync/pull/178),
  [#179](https://github.com/irsync-dev/irsync/pull/179),
  [#181](https://github.com/irsync-dev/irsync/pull/181),
  [#186](https://github.com/irsync-dev/irsync/pull/186),
  [#187](https://github.com/irsync-dev/irsync/pull/187),
  [#191](https://github.com/irsync-dev/irsync/pull/191),
  [#194](https://github.com/irsync-dev/irsync/pull/194) and
  [#197](https://github.com/irsync-dev/irsync/pull/197) carried it out.
- [#381](https://github.com/irsync-dev/irsync/issues/381), a follow-up of
  [#375](https://github.com/irsync-dev/irsync/issues/375): where the daemon's
  CPU goes on a
  one-CPU server; [#401](https://github.com/irsync-dev/irsync/pull/401) is the
  part told here.
- [#270](https://github.com/irsync-dev/irsync/pull/270),
  [#273](https://github.com/irsync-dev/irsync/pull/273),
  [#291](https://github.com/irsync-dev/irsync/pull/291),
  [#404](https://github.com/irsync-dev/irsync/pull/404): `Dir` and the Windows
  side of
  containment. [#400](https://github.com/irsync-dev/irsync/issues/400) lists
  the port's known limits.
- [#399](https://github.com/irsync-dev/irsync/issues/399),
  [#504](https://github.com/irsync-dev/irsync/pull/504): ReFS, exFAT and FAT32
  roots (R55).
- [#463](https://github.com/irsync-dev/irsync/issues/463),
  [#465](https://github.com/irsync-dev/irsync/pull/465): the move into
  `irsync-platform`.
- `book/src/explanation/threat-model.md`: what is defended, and the
  accepted window.
- [ADR-0010](ADR-0010-windows-port-and-platform-crate.md),
  [ADR-0013](ADR-0013-bounded-queues-and-peer-limits.md),
  [ADR-0020](ADR-0020-stress-harness.md),
  [ADR-0024](ADR-0024-performance-and-durability-defaults.md): the
  neighbouring decisions.

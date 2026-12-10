# ADR-0018: Generate reproducible file-system workloads from a seed

- **Status:** Accepted
- **Date:** 2026-10-20
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `filegen`, `area:fileset`, `area:tests`
- **Issues:** [#484](https://github.com/irsync-dev/irsync/issues/484), [#399](https://github.com/irsync-dev/irsync/issues/399)
- **Pull requests:** none for the decision itself, which predates the project's pull requests. Later changes to what it says: [#166](https://github.com/irsync-dev/irsync/pull/166), [#260](https://github.com/irsync-dev/irsync/pull/260), [#265](https://github.com/irsync-dev/irsync/pull/265), [#267](https://github.com/irsync-dev/irsync/pull/267), [#487](https://github.com/irsync-dev/irsync/pull/487)
- **Supersedes:** none

This ADR is written after the fact. Its sources are the filegen design
specification of 2026-10-20
(`docs/superpowers/specs/2026-10-20-filegen-design.md`) and the record of
rulings made while building the crate and after it (`docs/FILEGEN_DECISIONS.md`);
neither file exists any more. It covers filegen's core: the seeded Markov
chain, full determinism, the in-memory model of the tree, how operations
and targets are chosen, and the limits of the volume that a run checks.
Old ruling numbers are given as "was R*n*", meaning entry *n* of that
record, so older citations can be traced. Where later work changed a
detail, the text says so, and says what the code does today.

## Summary

`filegen` is a command-line tool that simulates the use of a file system.
It walks a Markov chain whose states are file-system operations, applies
each one somewhere in a tree, and takes every choice, the bytes of the
files included, from a seeded random number generator. The same seed,
step count and starting tree give the same result, so a failure that
irsync shows on a generated tree can be made again from one number.

## Context

irsync needs trees to sync that look used: trees that grow, churn, get
reorganised and shrink, and that hold every kind of entry irsync
transfers. Hand-made fixtures do not cover that, and a tree nobody can
make again is of little use when a check fails on the far side.

The design named the loop filegen is built for. A separate tool drives it
([ADR-0020](ADR-0020-stress-harness.md)):

1. `filegen run` changes a source tree, from a fresh seed or a saved
   state.
2. `fileset update` freezes the new state of the tree in its manifest
   ([ADR-0016](ADR-0016-fileset-manifest-and-verbs.md)).
3. `irsync` carries the tree, manifest included, to another host.
4. `fileset check` on the other host confirms every change arrived.
5. Repeat.

filegen does only step 1. It changes the tree, logs and records.

A second use is performance testing: every operation is timed and logged,
so a run is also a trace of how the file system under test behaves.

The name goes with `fileset`. Like fileset, the tool is not limited to
regular files.

The design left these to whoever built it: the exact transition table and
locality scheme, the shape of the size distribution and the name classes,
the choice of generator and YAML crates, buffer sizes and write strategy
(as long as a 256 MiB file is written at close to disk speed), whether
`remove_tree` deletes in the model first or walks the disk, and the
internal error types. The rulings below settle the ones that belong to
the core.

### Requirements

The goals of the design:

- Must: simulate a generic, plausible workload, not a uniform spray of
  operations.
- Must: cover every kind of object irsync transfers and fileset verifies:
  regular files (sparse ones included), directories, symlinks, FIFOs,
  hard links, permission bits and modification times. Devices, ownership
  and extended attributes are covered but off by default.
- Must: work at any depth. Subdirectories get the same operations as the
  root.
- Must: be fully reproducible. The same seed, step count and starting
  tree give byte-identical results on the same platform.
- Must: be resumable. A saved state continues the exact sequence the run
  would have produced had it kept going ([ADR-0019](ADR-0019-filegen-config-log-and-resume.md) holds how).
- Must: leave evidence outside the tree: a state dump and an operation
  log with timings ([ADR-0019](ADR-0019-filegen-config-log-and-resume.md)).
- Must: make every tunable configurable, with defaults that need no
  configuration.
- Must: work on Linux and macOS and pass the workspace CI on both.
- Must: share no code with irsync or fileset. Same repository, separate
  crate. `crates/filegen/Cargo.toml` names none of their crates today.

The design also named anti-goals: things that would make filegen a
failure even if it technically worked.

- Must not: touch anything outside the root. Every path filegen writes to
  is under the root. An absolute symlink target may point outside it, but
  filegen only creates the link and never writes through it.
- Must not: touch the fileset manifest. An entry whose name starts with
  `.fileset` is invisible to filegen at every depth: never created,
  renamed, linked to, deleted, descended into, or chosen as a target or a
  destination. Every depth, because `fileset init` refuses nested
  manifests.
- Must not: let non-determinism creep in. Directory listings are sorted
  bytewise before any choice is made from them. Wall-clock time is logged
  but never feeds a decision. Nothing is chosen from the iteration order
  of a hash map.
- Must not: fail silently. An operation that fails on disk aborts the
  run; the state and log are still written and the exit code is not zero.
- Must not: grow without bound. `max_total_size` is a hard limit on the
  bytes filegen allocates, not a hint.

### Out of scope

Non-goals of the design:

- Checking anything. filegen never verifies the tree, never compares it
  to anything, and never reads the fileset manifest.
- Driving the stress loop. That is [ADR-0020](ADR-0020-stress-harness.md).
- Specific or recorded workloads (a compiler build, a mail spool, a photo
  import). The configuration must make them expressible later; version
  one ships one generic workload.
- Concurrency inside a run. One operation at a time, on one thread, in
  step order. Parallel writers would make the log ambiguous and the run
  non-reproducible.
- Windows. This was a non-goal on 2026-10-20. The decision was reversed
  on 2026-11-22 and the port was merged on 2026-11-23;
  [ADR-0036](ADR-0036-test-tools-on-windows-and-cross-platform.md) holds the Windows port.
- Mount points. filegen never crosses into another file system inside the
  tree. It records entries it finds there as off limits.

Left to other ADRs:

- [ADR-0019](ADR-0019-filegen-config-log-and-resume.md): the YAML configuration and its merge order, the command line,
  the log format, the state file, checkpoints, signals, resume, and the
  timing of content generation apart from the writes (was R50).
- [ADR-0020](ADR-0020-stress-harness.md): the loop that runs filegen, irsync and fileset together, and
  its acceptance run.
- [ADR-0036](ADR-0036-test-tools-on-windows-and-cross-platform.md): filegen on Windows: the platform module, the capabilities a
  volume is probed for (hard links among them, was R60), and names.

## Options considered

The sources recorded alternatives for only some of the decisions. Each is
listed here; for the rest, alternatives were not recorded at the time.

### Where "recent" and "future" modification times are measured from

- **The clock** (the design's wording: recent past and future relative to
  now). Bad: the same seed would log different times on different days,
  and the determinism tests compare logs.
- **A fixed reference instant** (chosen, was R18). Good: the same seed
  gives the same records. Bad: over the years the `future` class drifts
  into the past.
- **A `mtime.reference` config key.** Named as the remedy for that drift
  and deferred. It does not exist today.

### Which generator writes the file bytes

- **ChaCha8 for everything** (first choice, was R5). The design suggested
  it: its state serializes and it is fast enough to fill files.
- **Xoshiro256++ for file bytes, ChaCha8 for the chain** (chosen after
  the merge, was R48). About three times the throughput of ChaCha8.
  Content needs determinism, a stream that is the same on every platform,
  and speed; it does not need cryptographic strength.

### Making debug builds fast: dev-profile overrides

- **Override the profile of `rand_chacha`, `ppv-lite86` and
  `rand_core`** (added after the merge, then removed, was R49).
- **No overrides** (chosen). See "No dev-profile overrides" for the
  measurements.

### What to do when the volume cannot hold the configured limits

- **Lower the limit to fit the volume.** Rejected: the same seed would
  give different runs on different volumes.
- **Refuse the run** (chosen, was R62), with `--no-space-check` to turn
  the free-space refusal into a warning.

### Which YAML crate

`serde_yaml_ng` was chosen first as the maintained fork of `serde_yaml`
(was R5) and replaced by `serde-saphyr` on 2026-11-20 ([#166](https://github.com/irsync-dev/irsync/pull/166)). [ADR-0019](ADR-0019-filegen-config-log-and-resume.md)
holds that decision.

## Decision

We will generate workloads with a Markov chain over operation kinds,
driven only by a seeded generator and a sorted in-memory model of the
tree. The parts follow in the order they were decided. All of them apply
to the `filegen` crate alone.

### The design (2026-10-20)

**The chain.** States are the operation kinds. The chain carries one
state: the kind of the previous operation. A transition table gives, for
each previous kind, a weight for each next kind. One step draws the next
kind from the previous kind's row, draws a target (and destination, size
and content as the kind needs) from the model, applies it, logs it and
updates the model. A step performs exactly one operation.

The built-in table expresses a generic workload. The design's guidance
for it: after `mkdir` the next operation very likely lands in the new
directory; after `create_file`, writes to that file and more creates in
the same directory are likely; deletes, renames and symlink work run at a
lower background rate from every state; rare kinds get small weights that
still make them appear every few hundred steps. The table is the
`weights` block of the configuration, and any cell can be overridden. A
kind with weight 0 in every row never occurs. That is how `set_xattr`,
`chown` and `mknod` are off by default, and how a user turns a kind
off. The table is in `crates/filegen/src/config.rs`, the chain in
`crates/filegen/src/chain.rs`.

**The kinds.** Nineteen are on by default: `create_file`, `append`,
`truncate`, `overwrite_range`, `rewrite`, `punch_hole`, `delete_file`,
`mkdir`, `rmdir`, `remove_tree`, `rename`, `rename_over`, `symlink`,
`repoint_symlink`, `delete_symlink`, `hardlink`, `mkfifo`, `chmod` and
`set_mtime`. Three are off by default: `set_xattr` (irsync does not
transfer extended attributes; only `fileset check --paranoid` would see
them), and `chown` and `mknod` (both need root). Rules the design set
for single kinds:

- `remove_tree` is bounded by `remove_tree_max_entries`, so one step
  cannot wipe the tree.
- `rename` never moves a directory into its own subtree.
- `mkfifo` makes a FIFO that is never opened.
- `chmod` never removes the owner's read and write bits on a file, or
  read, write and search bits on a directory, because filegen must be
  able to keep working. It does not touch symlinks.
- `set_mtime` does not follow symlinks, so symlinks get times too.
- `punch_hole` writes zeros where the file system cannot punch a hole,
  and logs that the hole was emulated.

**The model.** filegen keeps an in-memory model of the tree: every
directory with its sorted children, each child's kind and, for regular
files, its apparent size and inode. A sorted walk builds it at start-up
and each operation updates it. It is the only source for "pick an
existing X" decisions, which is what makes them deterministic. Memory
grows with the number of entries, not bytes. A tree of a few million
entries is in scope, so the model stores names and parent links, not a
full path per entry. It is in `crates/filegen/src/model.rs`, the walk in
`crates/filegen/src/walk.rs`.

**Off limits.** The walk and the model never offer as targets: entries
named `.fileset*` at any depth, entries on another device than the root
(mount points), and entries of a kind filegen does not handle (sockets
and "other"). A directory with an off-limits entry anywhere below it is
never a target of `remove_tree` or `rename`, so filegen never has to
move or delete past something it must not touch.

**Locality.** Target choice is biased, not uniform: the directory the
previous operation touched (the anchor) is the most likely place for the
next one, its parent and siblings next, and anywhere in the tree after
that. This is what produces locality and recursion. The scheme must be
driven only by the generator and the sorted model.

**No target.** If the drawn kind has no valid target (delete a file in an
empty tree, say), the step draws again from the same row, a bounded
number of times, then falls back to `create_file` in the root. The bound
is 16 (`REDRAWS` in `crates/filegen/src/run.rs`).

**The size budget.** Two caps: `max_file_size`, default 256 MiB, which no
regular file ever exceeds in apparent size; and `max_total_size`, which
the sum of apparent sizes of all regular files in the model never
exceeds. Its default was 25 GiB and is 4 GiB since 2026-12-04 (see "The
volume's limits"). As the total nears the cap, the chain's draws are
reweighted toward kinds that shrink and away from kinds that grow, so a
long run keeps churning instead of stalling. Hard links and sparse holes
count by apparent size, to keep the arithmetic simple: a sparse file may
take less on disk than the cap suggests, and a hard-linked file counts
once per name. Both are accepted. File sizes come from a long-tailed
distribution: most files small, a steady minority in the MiB range, a few
up to `max_file_size`, and empty files occur.

**Content.** The bytes written by `create_file`, `append`,
`overwrite_range` and `rewrite` come from a sub-generator made for that
one operation and seeded from the main generator. So content is
incompressible and unique, a replay from the same seed writes the same
bytes, and the main generator advances by the same amount whether or not
the bytes are written. That keeps `--dry-run` cheap and its state equal
to a real run's. A fraction of content (`content.pattern_fraction`,
default 0.05) is a repeating pattern instead (zeros, one repeated byte, a
repeated short block), so irsync's rename detection, chunking and sparse
handling see realistic duplicates.

**Names.** Generated names come from weighted classes: plain ASCII with
an extension (most names), names with spaces, dotfiles, Unicode in NFC
form (Latin with diacritics, CJK, emoji), long names up to 255 bytes, and
deliberately awkward ones (a leading `-`, a trailing space or dot). Names
never contain `/` or NUL, are never `.` or `..`, and never start with
`.fileset`. Sibling names are unique under case folding and Unicode
normalisation, not only bytewise, because the default macOS APFS ignores
both; a draw that collides under either rule is redrawn on every
platform, so the sequence is the same everywhere. Since 2026-11-23 there
is a seventh kind on Windows only: edge names (an unpaired surrogate or a
reserved device name), drawn at the rate `names.edge_rate` before the
class is drawn; on Unix nothing is drawn for it, so a seed's names there
did not change
([ADR-0036](ADR-0036-test-tools-on-windows-and-cross-platform.md)).

**Depth and path length.** `max_depth` (default 32) bounds the depth, and
`max_path_len` (default 900 bytes) the length of any path relative to
the root. A draw that would exceed either is redrawn. The bound is
relative so that the draw sequence does not depend on where the root
lives. At start-up filegen checks that the length of the canonical root
plus `max_path_len` fits the platform's longest path, and exits 2 with a
hint to lower `max_path_len` if not. The check is in
`crates/filegen/src/run.rs`, against `platform::PATH_MAX`.

### Targets: a weighted descent over per-subtree counts (was R1)

Every directory in the model keeps, per node kind, how many such nodes
lie strictly below it. A pick first draws a scope from `locality`: below
the anchor, below its parent, or below the root, widening when the scope
holds nothing of the kind. It then walks down, choosing each child with
weight "is that kind, plus how many of that kind it holds", and stops at
a match with probability `1 / (1 + matches below it)`. The result is
uniform over the scope.

Why: it costs one path from the scope to the target, never a list of
candidates, and depends only on the generator and the sorted model. Cost
if wrong: the locality is coarser than a real workload's; the `locality`
weights tune it. The defaults are `same_dir` 0.6, `parent` 0.2 and
`anywhere` 0.2. The code is `descend` and `pick` in
`crates/filegen/src/pick.rs`.

Rulings on the pickers that followed:

- **A freed model slot becomes an `OffLimits` placeholder, and a dead or
  non-directory anchor is normalised to its live directory parent, else
  the root** (was R10). Review found a bug: a stale anchor could be
  returned as a directory. `Model::is_live` was added and every picker
  normalises the anchor first (`anchor_of`). This also closed an earlier
  concern that the placeholder looked like the root.
- **`pick_dir_or_root` may return the anchor itself, root included, in
  the `same_dir` scope** (was R11). Otherwise nothing could be created
  in the root once any directory exists. Cost: a slight bias toward the
  anchor.
- **`rename_over` draws its destination from the whole tree** (was R16).
  It descends from the root. Cost: locality does not apply to the
  replaced file.
- **Depth checks count directories only** (was R17). A file may sit one
  level below a directory at `max_depth`. This matches `mkdir` and
  `create_file`.
- **The `spaces` name class joins words with spaces and puts one
  extension at the end** (was R9). More natural than an extension per
  word, and no rule is violated.

### Size-cap pressure: linear from 80% to 100% (was R2 and R8)

Below 80% of `max_total_size` the pressure is 0; at the cap it is 1.
Kinds that grow the tree (`create_file`, `append`, `rewrite`,
`hardlink`) have their weight multiplied by `1 - pressure`. Kinds that
shrink it (`truncate`, `delete_file`, `remove_tree`) have it multiplied
by `1 + 4 * pressure`. A row that ends up all zero is drawn unadjusted.
The log shows `pressure=` on every step where it is above 0.

Why: the simplest curve that keeps a long run churning. The cap itself is
enforced separately, by the size draws. Cost if wrong: a run spends more
or fewer steps near the cap than a real workload would; the cap is never
exceeded either way.

`cap_pressure` computes `(5t - 4m) / m`, clamped to `[0, 1]`, where `t`
is the total and `m` the cap (was R8). This is `(t/m - 0.8) / 0.2`
rearranged so the endpoints come out as exactly 0 and 1, with the casts
to `f64` done first so it cannot overflow. Cost if wrong: drift of less
than one unit in the last place above 2^50 bytes, which is harmless.

### Fixed draw counts (was R4)

`Content::draw` takes exactly two `u64`s from the main generator: one
chooses random or patterned content, one seeds the sub-generator or the
pattern. The count does not depend on the length or on whether the bytes
are written. The size draws likewise take a fixed number of draws per
call (`crates/filegen/src/sizes.rs`).

Why: a dry run and a real run stay at the same generator position step
for step, and a dry run never has to produce the bytes. Cost if wrong:
none to correctness; changing the count changes every seed's sequence.

### The generators and their crates (was R5, amended by R48)

First choice, 2026-10-20: `rand 0.8` with `rand_chacha 0.3`
(`ChaCha8Rng`, feature `serde1`), and `serde_yaml_ng 0.10`. Why:
`rand 0.8` matched the workspace's `rand_core 0.6`; ChaCha8 is fast
enough to fill files and its state serializes into the state file as
`seed`, `stream` and `word_pos`. Cost if wrong, as recorded then: a
later upgrade of `rand` or `rand_chacha` may change the streams, so the
same seed would give a different run and old state files would not
resume identically.

That cost came due on 2026-11-12. The workspace moved to `rand 0.10`,
`rand_chacha 0.10` and `rand_xoshiro 0.8` (commit `8a1621eb`, made
before that work went through pull requests). `rand 0.9` had changed how
values are sampled, so a seed built a different tree: seed 1 for 2000
steps shared no operation with the old filegen. `format_version` went
from 2 to 3, so a state written by the old filegen is refused, not
continued on a different path. Seeds from earlier bug reports reproduce
only with a filegen from before that commit.

### Entries the walk cannot stat or list are off limits (was R7)

A directory that can be listed but not searched, or an entry that
vanishes during the walk, at first aborted the start-up. It is now
recorded as `OffLimits`, like a mount point or a socket. Why: a tree
being worked on may hold such entries, and off-limits handling already
keeps filegen away from them. Cost if wrong: an unreadable subtree is
silently left alone, not reported.

### Hard links: an inode index (was R13 and R15)

The model keeps an index from inode to the file nodes that share it.
`hardlink` and the start-up walk fill it, and a delete prunes it.
Content operations resize every linked node and divide their growth
budget by the link count. Why: without it the model's sizes drift from
the disk on hard-linked files, and the total-size cap is counted against
the wrong numbers. Cost if wrong: that drift, visible as cap violations.

The record said the index holds only inodes with two or more names.
Today `by_ino` in `crates/filegen/src/model.rs` indexes every file node
with a known inode, and more than one id under an inode means hard links.

Dry runs hand out synthetic inode numbers from a counter that starts at
2^63 (`Model::synthetic_ino`, was R15). Nothing is created on disk in a
dry run, so without them every new file would carry inode 0 and the
index would treat them all as one inode.

### `set_mtime` draws from a fixed reference instant (was R18)

`set_mtime` draws relative to 2026-10-20T00:00:00Z, not the clock
(`MTIME_REFERENCE` in `crates/filegen/src/ops/meta.rs`). Why: the same
seed must give the same records, and the log comparison in the
determinism tests relies on it. This differs from the design, which said
"recent past" and "future" relative to now. Cost if wrong: over the years
the `future` class drifts into the past. The remedy named then, a
`mtime.reference` config key, was deferred and is not built.

### The final fix wave (2026-10-20, review of the whole branch)

**Unless filegen runs as root, the walk puts off limits every entry it
could not safely change** (was R40): a directory it cannot list, an entry
not owned by the effective uid, a regular file without owner read and
write (`mode & 0o600 != 0o600`), and a directory without owner read,
write and search (`mode & 0o700 != 0o700`).

The bugs behind it: a tree with `0444` files (a git checkout) failed
within a few steps with `Permission denied`, and since a failed step
rewinds the generator, every `--resume` replayed the same operation on
the same file and failed again. A directory with only write and search
let filegen rename into it over entries it could not see. A directory
that could not be listed was kept as an empty `Dir`.

Why it stays deterministic: the rules read only ownership and owner
permission bits, which filegen never removes (`chmod` keeps owner read
and write, and search on directories; giving an entry to another uid
needs root). So an entry filegen made is never put off limits by a later
walk, and a resume rebuilds the same model. A directory that cannot be
listed is first inserted as a `Dir` and then replaced by an off-limits
entry of the same name, which reuses its id, so ids are as if it had been
classified so at once. As root nothing changes: root may write anything,
and a directory that vanished mid-walk stays an empty `Dir`.

Cost if wrong: an unprivileged run over a tree of foreign or read-only
entries works on fewer targets, which is the point.

Assumption: the umask keeps the owner's bits, as any usual umask does.
Under a umask such as `0200`, files filegen creates would lack owner
write, a resume's walk would put them off limits, and the resumed run
would diverge from the uninterrupted one. It would have failed writing
them anyway.

The rule is `may_change` in `crates/filegen/src/platform/unix.rs`.

**Skipped steps are counted and shown** (was R44). A step where not even
the fallback (`create_file` in the root) found a target changes nothing,
logs no step line and does not advance `steps_done`, as before. It is
now counted. The `# end` line gains `skipped=<n>` when the count is
above 0, appended last so existing parsers of the line keep working.
`last_run.outcome` stays `ok`, and unless `--quiet` is given, one
warning on stderr says how many of the invocation's steps were skipped.
Why: a run that did nothing must be visible. The count is per invocation
and is not saved in the state. Cost if wrong: none; the draws of such a
step were always kept, so determinism is unchanged.

### File bytes from Xoshiro256++ (2026-10-20, after the merge; was R48)

File bytes come from Xoshiro256++ (`rand_xoshiro 0.6` then, 0.8 today),
seeded per operation by one draw from the ChaCha8 chain generator. The
chain stays on ChaCha8.

Why: content needs determinism, a platform-independent stream and speed,
not cryptographic strength. `rand_xoshiro` is a rust-random crate with
the same stream-stability guarantee as `rand_chacha`, and about three
times the throughput, which shrinks the generator's share of each step's
recorded duration. The chain keeps ChaCha8 because its state is what the
state file serializes.

Cost: every seed's file bytes changed, so `format_version` moved from 1
to 2 and version-1 state files were refused, not resumed with different
content. Nobody depended on the old stream.

### No dev-profile overrides (2026-10-20, after the merge; was R49)

After the merge, a dev-profile override of `rand_chacha`, `ppv-lite86`
and `rand_core` cut a debug run of seed 1 for 1000 steps from 81 s to
2 s, while content still came from ChaCha8. With Xoshiro256++ the
override is useless: `rand_xoshiro` marks `next_u64` and `fill_bytes`
`#[inline]`, and the latter goes through a generic `rand_core` helper,
so both are compiled inside filegen's own unoptimised code wherever the
profile puts the crates. The override was removed. Measured, seed 1 for
1000 steps:

| Build                               | Time  |
| ----------------------------------- | ----- |
| Debug, ChaCha8 content, no override | 81 s  |
| Debug, ChaCha8 content, override    | 2 s   |
| Debug, Xoshiro256++, override       | 7.4 s |
| Debug, Xoshiro256++, no override    | 7.9 s |
| filegen itself at `opt-level` 1     | 4.9 s |
| Release                             | 1.0 s |

Why: a profile knob that changes nothing is misleading. Cost if wrong:
none; a debug run of seed 1 takes about 8 s, and release is the way to
run filegen for real. The root `Cargo.toml` has no such override today.

### The volume's limits (decided 2026-12-03, merged 2026-12-04, [#484](https://github.com/irsync-dev/irsync/issues/484), [#487](https://github.com/irsync-dev/irsync/pull/487))

These came with the work to run filegen on ReFS, FAT32 and exFAT, which
[#399](https://github.com/irsync-dev/irsync/issues/399) needed to test irsync on Windows drives that are not NTFS.

**The file system is recorded, and each has its limits** (was R61). On
Windows a run reads the tree's file system, writes it as `fs=` in the
`# run` line and as `fs` in the state, and refuses a resume on another
one. NTFS, ReFS, FAT32 and exFAT are taken. Anything else is refused, and
so is a network share whatever it reports. Each brings its limits:

| File system    | Step of an mtime | Years       | Largest file |
| -------------- | ---------------- | ----------- | ------------ |
| NTFS, ReFS     | 100 ns           | from 1601   | no limit set |
| FAT32          | 2 s              | 1980 - 2107 | 4 GiB - 1    |
| exFAT          | 2 s              | 1980 - 2107 | no limit set |

exFAT has a field for 10 ms steps, but Windows rounds a write time up
to the next even second, as on FAT32 (found on Windows 11). `set_mtime`
rounds a drawn time down to the step and clamps it into the years, so
the logged time is the one on disk. The draws do not
change, so a seed on NTFS gives the run it gave before. Unix records no
file system: `fs` is left out of the state and `fs=-` is logged. Cost if
wrong: a file system with other limits than its name suggests logs times
that differ from the disk; `runs_on_volume` in
`crates/filegen/tests/windows.rs` checks that on real volumes.

**Limits the volume cannot meet refuse the run** (was R62). A
`max_file_size` above what one file holds there is refused, always: such
a file could never be written. A run is also refused, before the first
step, when `max_total_size` less what the tree holds now is more than
the volume has free. `--no-space-check` turns that into a warning, for a
run meant to stop at a full volume or one whose space is freed elsewhere.
Lowering the limit to fit was rejected: the same seed would give
different runs on different volumes. Cost if wrong: one more flag to
pass. The free-space check runs on Unix too (`space_check` in
`crates/filegen/src/run.rs`); a dry run writes nothing and is not
checked.

**The default `max_total_size` is 4G, not 25G** (was R63). With the
space check, 25G refused every run with default settings on a disk with
less free, which is common on laptops and CI runners and is every USB
stick. The cap changes how the chain draws near it, so a default run of a
seed now makes a different tree than before. A state keeps its own
config, so a run in progress resumes as it was. The stress harness's
acceptance run ([ADR-0020](ADR-0020-stress-harness.md)) was measured with the old default; repeating it
needs `--max-total-size 25G`, as `book/src/contributing/bug-hunting.md`
says. Cost if wrong: a larger default is one config key away.

## Consequences

### What gets better

- A failing tree can be made again from a seed, a step count and a
  starting tree, on the same platform and the same build of filegen.
- A dry run and a real run of a seed stay at the same generator position
  step for step, so a seed can be previewed without writing a byte.
- A pick costs one path through the model, so a tree of millions of
  entries stays workable.
- filegen can run over a tree it does not own (a git checkout, a tree
  with a fileset manifest, a tree with mount points) without failing on
  it or damaging it.
- A run that cannot fit its volume is refused before it writes anything.

### What gets worse, or harder

- Seeds do not outlive certain changes. The draw counts, the generator
  crates, the default table and the default caps are all part of what a
  seed means. This has happened three times: `format_version` 2
  (Xoshiro256++, 2026-10-20), `format_version` 3 (`rand 0.10`,
  2026-11-12), and the new default `max_total_size` (2026-12-04), which
  changed default runs without a new version. `format_version` is 4
  today; version 4 added the platform and the capabilities ([#265](https://github.com/irsync-dev/irsync/pull/265),
  [ADR-0036](ADR-0036-test-tools-on-windows-and-cross-platform.md)) and still reads version 3.
- Results are byte-identical on the same platform only. The design
  promised no more.
- The locality is coarser than a real workload's.
- An unreadable subtree is left alone without a report.
- The `future` class of `set_mtime` drifts into the past as the years
  go by.
- Debug builds are slow: about 8 s for 1000 steps of seed 1, against
  1.0 s in release.

### Risks

- An upgrade of `rand`, `rand_chacha` or `rand_xoshiro` changes the
  streams again. Likely over time. The tests that pin exact sequences
  for a fixed seed would fail, and the answer is a new `format_version`.
- A umask that drops the owner's write bit makes a resumed run diverge
  from the uninterrupted one. Unlikely; any usual umask keeps the bits.
- A file system whose limits differ from what its name suggests logs
  times that differ from the disk. `runs_on_volume` watches for it on
  real volumes.

### Open points

Parked at the time: real, deferred, not fixed.

- **`repoint_symlink` is not atomic** (was R30). It unlinks and
  recreates the link, so an observer can see it missing, and the model
  keeps the old inode number for it. Still true:
  `crates/filegen/src/ops/link.rs` removes the link and makes it again.
- **The test helper `snapshot` ignores mtimes in the hour before it
  runs** (was R39), because those come from the clock and differ between
  two runs. While the date is close to the `set_mtime` reference instant
  (2026-10-20), a drawn `recent` time can land in that hour and is then
  not compared by the determinism tests. Still true: `CLOCK_WINDOW` in
  `crates/filegen/tests/common/mod.rs` is 3600 s.
- **`mtime.reference`** as a config key, deferred with R18.
- Not tested, as [#484](https://github.com/irsync-dev/irsync/issues/484) notes: FAT32's limit of about 65,000 entries
  in one directory, and the refusal of a network share.

Open points of the design, not blocking version one. None is built in
`crates/filegen/src/`:

- A `replay` verb that applies a log to a tree, to reproduce a failure
  without the generator. The log format was designed so it could be
  parsed.
- Named workload presets (`--workload build-tree`), which would be
  configuration files shipped with the crate.
- A machine-readable trace (JSON lines) beside the text log, if the
  performance use outgrows the summary.
- Concurrency as an opt-in, with a deterministic schedule, if irsync's
  behaviour under concurrent modification becomes a target.

One process note was recorded with the rulings: every commit on the
filegen branch ended with one uniform assistant co-author trailer. Six
commits (one from the configuration task and the five of the final fix
wave) were written by subagents on another model and were reworded to
that trailer afterwards, as was done on the fileset branch. The
project's commits carry no such trailer today.

## Impact

- **Users:** filegen is a tool for contributors; irsync's users never run
  it. For contributors: `--no-space-check` is new, a run is refused when
  the volume cannot hold `max_file_size` or has too little free, and the
  default `max_total_size` is 4G.
- **Wire protocol:** None. filegen shares no code with irsync.
- **Stored state:** filegen's own state file only. Each change of the
  streams raised `format_version`, and older files are refused: 1 to 2
  for Xoshiro256++, 2 to 3 for `rand 0.10`. Version 4 reads version 3.
  The state gained `fs` on Windows. [ADR-0019](ADR-0019-filegen-config-log-and-resume.md) holds the file's format.
- **Security:** filegen writes only below the root, never touches
  `.fileset*` entries, and, unless root, leaves alone what it does not
  own or could not change.
- **Platforms:** Linux and macOS at first. Windows since 2026-11-23
  ([ADR-0036](ADR-0036-test-tools-on-windows-and-cross-platform.md)); NTFS, ReFS, FAT32 and exFAT since 2026-12-04, each with its
  own limits. Unix records no file system. Every system call is in
  `crates/filegen/src/platform/` ([#260](https://github.com/irsync-dev/irsync/pull/260)).
- **Dependencies:** `rand`, `rand_chacha` and `rand_xoshiro`, from
  `[workspace.dependencies]`. [ADR-0030](ADR-0030-dependencies-and-pinned-tools.md) holds how dependencies are admitted.
- **Performance:** Xoshiro256++ gives about three times the content
  throughput of ChaCha8. Seed 1 for 1000 steps takes 1.0 s in release
  and about 8 s in a debug build.
- **Documentation:** `book/src/contributing/filegen.md` (use and
  reference), `book/src/contributing/filegen-internals.md` (the chain,
  locality, size pressure, the seed) and `crates/filegen/README.md`.

## Implementation

The crate was built on 2026-10-20 from the design, task by task, before
the project used pull requests, then reviewed as a whole branch (the
final fix wave). Where the code is today:

- `crates/filegen/src/chain.rs`: the transition matrix and
  `cap_pressure`.
- `crates/filegen/src/kind.rs`: the kinds, and which grow and shrink.
- `crates/filegen/src/model.rs` and `crates/filegen/src/walk.rs`: the
  model, the inode index and the start-up walk.
- `crates/filegen/src/pick.rs`: scopes, the weighted descent and the
  anchor.
- `crates/filegen/src/content.rs`, `crates/filegen/src/sizes.rs` and
  `crates/filegen/src/names.rs`: content streams, size draws and names.
- `crates/filegen/src/ops.rs` and `crates/filegen/src/ops/`: the
  operations.
- `crates/filegen/src/run.rs`: the step loop, the redraws, the skipped
  count, and the checks of the volume.
- `crates/filegen/src/platform.rs` and `crates/filegen/src/platform/`:
  `may_change`, and each volume's limits.

Later steps: `rand 0.10` (2026-11-12, commit `8a1621eb`), the YAML
library ([#166](https://github.com/irsync-dev/irsync/pull/166)), the platform module ([#260](https://github.com/irsync-dev/irsync/pull/260)), Windows ([#265](https://github.com/irsync-dev/irsync/pull/265),
[#267](https://github.com/irsync-dev/irsync/pull/267)), and the volume's limits ([#487](https://github.com/irsync-dev/irsync/pull/487), closing [#484](https://github.com/irsync-dev/irsync/issues/484)).

### How we know it works

The design asked for these, and the tests live beside the code and in
`crates/filegen/tests/`:

- The chain and the pickers are tested against a fixed seed for exact
  sequences, so a change in draw order is caught.
- Determinism: two runs of a seed on fresh directories give identical
  logs (less timestamps and durations) and identical trees, content
  included.
- Every kind that is on by default appears in a seeded run of a few
  thousand steps, and afterwards the model equals a fresh walk of the
  disk.
- Safety: a seeded run never touches a planted `.fileset.sqlite` at the
  root or in a subdirectory, and never creates a path outside the root.
  A canary directory beside the root, reachable through symlinks in the
  root, stays byte-identical over 3000 steps.
- Caps: with a tiny `max_total_size` and `max_file_size`, a long run
  never exceeds either.
- Dry run: leaves the tree untouched, and its state matches the real
  run's generator position step for step.
- Tests that need a hole-punching file system or root skip with a
  message.

A failure would show as a log or tree that differs between two runs of
one seed, a model that differs from the disk, or a total above the cap.

### When to revisit

- When the `future` class of `set_mtime` no longer lies in the future
  often enough: build `mtime.reference`.
- When the stress loop needs workloads the generic table cannot express:
  presets or `replay`.
- When a generator crate must be upgraded: decide again whether old
  seeds matter, and raise `format_version`.
- When irsync's behaviour under concurrent writers becomes a target that
  the harness's own mode ([ADR-0020](ADR-0020-stress-harness.md)) does not cover.

## References

- [#484](https://github.com/irsync-dev/irsync/issues/484) and [#487](https://github.com/irsync-dev/irsync/pull/487): filegen on ReFS, FAT32 and exFAT; the file
  system record, the volume checks and the 4G default.
- [#399](https://github.com/irsync-dev/irsync/issues/399): testing irsync on Windows drives that are not NTFS, which
  needed those trees.
- [#265](https://github.com/irsync-dev/irsync/pull/265), [#260](https://github.com/irsync-dev/irsync/pull/260), [#267](https://github.com/irsync-dev/irsync/pull/267): filegen on Windows, and
  `format_version` 4.
- [#166](https://github.com/irsync-dev/irsync/pull/166): the YAML library that replaced `serde_yaml_ng`.
- [ADR-0016](ADR-0016-fileset-manifest-and-verbs.md): fileset, whose manifest filegen must never touch.
- [ADR-0019](ADR-0019-filegen-config-log-and-resume.md): filegen's configuration, log, state file and resume.
- [ADR-0020](ADR-0020-stress-harness.md): the stress harness that drives filegen.
- [ADR-0036](ADR-0036-test-tools-on-windows-and-cross-platform.md): filegen and fileset on Windows.
- `book/src/contributing/filegen.md` and
  `book/src/contributing/filegen-internals.md`: how to use filegen and
  how it works.

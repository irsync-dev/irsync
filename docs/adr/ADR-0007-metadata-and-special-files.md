# ADR-0007: Carry metadata, special files and hard links by rsync's rules

- **Status:** Accepted
- **Date:** 2026-10-17
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-engine`, `irsync-platform`, `area:protocol`, `area:platform`
- **Issues:** none
- **Pull requests:** [#72](https://github.com/irsync-dev/irsync/pull/72), [#205](https://github.com/irsync-dev/irsync/pull/205), [#270](https://github.com/irsync-dev/irsync/pull/270), [#309](https://github.com/irsync-dev/irsync/pull/309), [#465](https://github.com/irsync-dev/irsync/pull/465)
- **Supersedes:** none

This ADR is written after the fact. It gathers what the first design
(`docs/superpowers/specs/2026-10-17-irsync-design.md`), the rulings in
`docs/IRSYNC_DECISIONS.md` and the bug records in
`docs/IRSYNC_HARNESS_DECISIONS.md` said about metadata; those files no
longer exist. It covers which metadata irsync carries, how owners are
mapped, what happens to special files and hard links, and the fixes that
make sure metadata lands on the right file. Most of the work was
committed straight to `main` before the project used pull requests; the
dates below are those of the rulings and commits.

## Summary

irsync carries POSIX metadata with the meaning rsync gives each letter of
`-a` (`-rlptgoD`), plus `-H` and `-S`. Owners and groups are mapped by
name unless `--numeric-ids` is given, and are applied only as far as the
receiver's privileges go. Three rounds of bugs found by the stress
harnesses added one rule on top: metadata is applied to the file it
belongs to, never through an inode that other names share, and never
from a stat older than the content.

## Context

The first design (2026-10-17) promised that irsync "feels like rsync":
the same flags with the same meaning. For metadata that means the letters
of `-a`, and `-H` and `-S` beside them. The two machines of a sync
rarely share a user database, run with different privileges, and may not
both be able to make device nodes. So each kind of metadata needs a rule
for what the receiver does when it cannot do what the sender has.

The code lives in `crates/irsync-engine/src/plan.rs` (what differs and
what to do about it), `crates/irsync-engine/src/fs/meta.rs` (applying
metadata), `crates/irsync-engine/src/fs/ids.rs` (name mapping),
`crates/irsync-engine/src/session/receiver/planner.rs` and
`crates/irsync-engine/src/session/receiver/links.rs` (the receiver), and
the system calls in `crates/irsync-platform/src/`.

After the design, three sets of findings changed the rules:

- 2026-10-21: the acceptance run of `irsync-stress` found that a FIFO's
  modification time never updated.
- 2026-11-06: the hard-link row of the bug-hunting matrix found metadata
  applied through a link the source had broken.
- 2026-11-12: the stress mode that writes to the source during a sync
  found a file placed with a stale mode, and a hard link made to a name
  that no longer named that file.

### Requirements

- Must: `-a` means `-rlptgoD`, each letter as rsync defines it. `-H`
  and `-S` are separate, as in rsync.
- Must: modification times are kept to the nanosecond.
- Must: a receiver without privilege still syncs. What it may not set
  (owner, a group it is not in) is left alone without an error, as rsync
  does.
- Must: changing one file's metadata never changes another file's. This
  includes names outside the tree that share an inode with a destination
  file.
- Must: a file is never placed with content from one moment and metadata
  from another.
- Should: the metadata record can grow (xattrs, ACLs, flags) without a
  protocol break.

### Out of scope

- Extended attributes, ACLs, file flags and filesystem-aware copying
  (APFS, ext4, ZFS). Out of scope for version one by design; see
  "Non-goals" below.
- What a Windows side does with each kind of metadata:
  [ADR-0010](ADR-0010-windows-port-and-platform-crate.md).
- How the receiver reaches a file without following links (held
  directories, no-follow lookups, containment of hard-link targets):
  [ADR-0014](ADR-0014-receiver-write-containment.md).
- Detecting a source file that changes during the sync, and the retry
  that follows: [ADR-0015](ADR-0015-source-changes-during-sync.md). This
  ADR keeps only the two metadata rulings that came out of it (R46, R47).
- The stress harness and its concurrent mode:
  [ADR-0020](ADR-0020-stress-harness.md).
- The wire messages as such:
  [ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md).

## Options considered

Few alternatives were written down. Those that were:

### Owner and group ids: numbers only, or names mapped

- **Numbers only, `--numeric-ids` always on.** The first design made
  `--numeric-ids` the default and name mapping opt-in, "since the two
  machines rarely share a user database". Ruling R5 went one step
  further: the flag was accepted and always on, with no name mapping in
  version one. Simple, but not rsync's default.
- **Names travel with each entry, the receiver maps them (chosen
  2026-10-29, R40).** rsync's rule. Costs two strings per entry on the
  wire and a lookup per id and per name.

### A destination file with several links whose metadata must change

- **Settle it in place (the first behaviour).** No copy. But the change
  reaches every other name of the inode, inside or outside the tree.
- **Rebuild it on a new inode (chosen 2026-11-06).** Costs one local copy
  of the file; nothing crosses the wire.

### Other decisions

Not recorded at the time.

## Decision

### 1. Version one carries POSIX metadata, as rsync defines it (2026-10-17)

We will preserve with `-a` (= `-rlptgoD`) exactly what rsync's letters
mean: recursion, symlinks as symlinks, permissions, modification time to
the nanosecond, group, owner, devices and specials. `-H` keeps hard
links: found by inode on the sender, made as links on the receiver.
Access times are not preserved. Directory modification times are set
after the directory's contents, as rsync does.

Sparse files: the design said they are found through `SEEK_HOLE` where
available and written sparse, and that `-S` forces hole detection on
runs of zeros. What the code does today is simpler. A source file counts
as sparse when it uses fewer blocks than its size (`st_blocks * 512 <
st_size`, in `crates/irsync-platform/src/unix.rs`); `SEEK_HOLE` is not
used. Ruling **R3** adds: `sparse` is computed only for regular files,
and sparseness on the receiver is chunk-granular: a chunk that is all
zeros is not written (`crates/irsync-engine/src/part_file.rs`). `-S`
does that for every file; without it, only for files that are sparse in
the source.

The metadata record on the wire and in the index is an extensible struct
with optional fields, so a later version can add xattrs, ACLs, flags and
filesystem-specific attributes without a protocol break. Today that
record is `FileEntry` in
`crates/irsync-proto/proto/irsync/v1/common.proto`.

### 2. Owners and groups are mapped by name; `--numeric-ids` skips it (R5, reversed 2026-10-29 by R40)

First, **R5**: `--numeric-ids` is accepted and always on; there is no
name mapping in version one.

On 2026-10-29, **R40** reversed it. Owner and group names travel with
each entry, and the receiver maps them to its own ids by rsync's rule: a
name that exists on the receiving side gives its id; any other keeps the
number as sent. `--numeric-ids` skips the mapping, and a receiving
daemon learns of it from `Hello.numeric_ids`. Names are looked up once
per id on the sender and once per name on the receiver
(`crates/irsync-engine/src/fs/ids.rs`).

R40 recorded the fields as `FileEntry.user/group` (32 and 33) and
`Hello.numeric_ids` (25). Both have changed since. Today the names are
`FileEntry.user = 14` and `FileEntry.group = 15`. The flag is
`SyncRequest.numeric_ids = 22`: [#309](https://github.com/irsync-dev/irsync/pull/309) (2026-11-25) moved the sync
options out of `Hello` into the `SyncRequest` it carries.

The privilege rules did not change with R40:

- The owner (uid) is applied only when the receiver runs as root.
- The group (gid) is applied when the receiver is root, or when the gid
  is its effective group or one of its supplementary groups.
- Otherwise the id is left alone, silently, as rsync does without
  privilege. Ownership is applied first, then mode, then times, because
  `chown` clears setuid bits (`apply_at` in
  `crates/irsync-engine/src/fs/meta.rs`).

### 3. Hard links are made in a final pass (R23)

**R23**: hard links are applied in a final pass, after all regular files
are finalized. The sender marks the first path of a link group, in
listing order, `REGULAR`, and each later path `Kind::HARDLINK` (7) with
`link_target` naming the first. The same ruling settled two more
things: sockets are skipped with a warning, like rsync, and a device node
that needs privilege the receiver lacks gives a per-file error.

Hard-link targets are containment-checked and resolved with no-follow
lookups; [ADR-0014](ADR-0014-receiver-write-containment.md) holds that
rule.

### 4. FIFOs, devices and sockets get the same metadata decision as directories (2026-10-21)

For a FIFO, device or socket with the same `rdev` on both sides, the
planner decides as it does for a directory: `MetaOnly` when mode, time
or ownership differ under the preserve flags, `Skip` otherwise.
`Special` (make the node again) is chosen only when `rdev` differs.

The socket part of this branch never takes effect in a sync. The receiver
skips every source socket with a warning (decision 3) before it asks for
this decision (`crates/irsync-engine/src/session/receiver/planner.rs`),
so only FIFOs and devices get `MetaOnly` this way.

Before 2026-10-21 the planner compared only `rdev` and mode. See "Bugs
found" below.

### 5. A destination file with more than one link is never settled in place (2026-11-06)

When a destination regular file has more than one link, irsync does not
change its metadata on the existing inode. The planner turns `MetaOnly`
into `DELTA`, and the receiver skips its `Identical` shortcut for such
a file. The file is rebuilt in a `.part` from its own chunks (nothing
crosses the wire) and renamed into place on a new inode.

With `-H`, a link group whose shared file needs new metadata is
therefore placed again and its other members linked to it again. That
costs one local copy of the file.

`--inplace` still writes through the inode, as rsync's does.

### 6. A file is placed with the mode and ids it was hashed under (R46, 2026-11-12)

**R46**: the receiver used to take only size and mtime from the stat the
sender hashed the file under; mode, uid and gid stayed as the walk saw
them. Now the hash stat carries mode, uid and gid, and the start of the
chunk list sends them with the owner and group names, mapped as for a
listing entry (R40). The names in a `--paranoid` `Replan` entry are
mapped too. So content and metadata come from the same moment.

R46 named the message "the first `ChunkListPart`". [#309](https://github.com/irsync-dev/irsync/pull/309) split that
message. Today the stat and the names travel in `ChunkListStart`
(`stat`, `user`, `group`) in
`crates/irsync-proto/proto/irsync/v1/control.proto`.

### 7. With `-H`, each extra name is checked before it is linked (R47, 2026-11-12)

**R47**: link groups are fixed when the tree is listed (R23), and names
after the first were never requested or checked. Now the session ends
with a link check:

- The chunk list's start also carries the hash stat's change time and
  inode.
- For each link to a file sent in this session, the receiver sends a
  `CheckLink` with that stat. The sender `lstat`s the name and answers
  `Unlinked` for any whose stat differs.
- An equal stat, change time included, means the name has named that
  content since the hash: adding or removing a name changes the change
  time.
- A name that is still a regular file comes back with its entry and is
  sent as a file of its own, as a `Replan` is, so the run can still exit
  0. A name that is gone fails (exit 23).
- Links to files not sent in this session are made unchecked: both names
  held that content when listed.
- The stats are stored with the session (`SessionProgress.placed`), so
  a resumed connection checks links to files placed before the drop.

The check runs with `-H` except on a dry run (`check_links` in
`crates/irsync-engine/src/session/engine.rs`).

Two later pull requests closed gaps in it. [#72](https://github.com/irsync-dev/irsync/pull/72) (2026-11-18) stores
the stat of a file that finished being placed just as the connection
dropped; before, its links were made unchecked after the resume.
[#205](https://github.com/irsync-dev/irsync/pull/205) (2026-11-22) limits the checks a sender holds waiting: while
4 MiB of them wait for its checker, it reads nothing more from the
receiver. A fixed count that failed the session lost, because an honest
receiver asks about every link at once and a tree with a million hard
links would break.

## Consequences

### What gets better

- An rsync user's flags mean what they expect: `-a`, `-H`, `-S`,
  `--numeric-ids`, `--devices`, `--specials`.
- A sync between machines with different user databases gives files to
  the right user by name, as rsync does.
- A metadata change never reaches a name that only shares an inode with
  the destination file, such as a snapshot made with `cp -al`.
- With `-H`, a name is linked only if it still names the content it is
  linked to. A file's mode, owner and group come from the same stat as
  its content.

### What gets worse, or harder

- Every listing entry carries two names, and each side keeps a lookup
  table for the session.
- A multi-link destination file whose metadata differs costs one local
  copy of the file, instead of a `chmod` or `utimensat`.
- `-H` adds a round of `CheckLink` messages at the end of the session,
  and a stat per placed file in the stored session.
- Sparseness is chunk-granular: a run of zeros shorter than a chunk is
  written out.

### Risks

- `--inplace` on a file with several links still writes through the
  shared inode. This is rsync's behaviour and is kept on purpose.
- The link check trusts the change time. Not recorded at the time: what
  happens on a file system that does not move it when a name is added or
  removed.

### Open points

- Known small edge of R47: after a reconnect, the resumed plan keeps a
  resent name's old link entry marked done. The file is still sent and
  placed correctly.
- The hard-link matrix of 2026-11-06 did not run: `--max-delete` (exit
  25 was still a harness error then), xattrs (there is no `-X`), paths
  beyond macOS's 1024-byte `PATH_MAX`, and the `du` comparison for
  sparse files, which is meaningless on a FileVault volume.

### Non-goals

- Extended attributes and filesystem-aware copying (APFS, ext4, ZFS) are
  out of scope for version one by design (section 2.4 of
  `IRSYNC_DECISIONS.md`). `-X` and `-A` are rejected with exit code 2;
  see `book/src/reference/limitations.md`.
- Access times are not preserved.
- Sockets are never copied.

## Impact

- **Users:** `-a`, `-H`, `-S`, `--devices`, `--specials`, `-D` and
  `--numeric-ids` as in rsync. Since 2026-10-29 names are mapped by
  default; before, ids were always applied as numbers. Sockets are
  skipped with a warning.
- **Wire protocol:** `FileEntry.user`/`group` and `numeric_ids` (R40; in
  `Hello` then, in `SyncRequest` today); the hash stat with mode, uid,
  gid, change time and inode in `ChunkListStart` (R46, R47); `CheckLink`,
  `CheckLinksEnd` and `Unlinked` (R47). No compatibility with older
  versions was kept.
- **Stored state:** the stat of each placed file, for the link check
  after a resume (`SessionProgress.placed`).
- **Security:** hard-link targets stay inside the destination
  ([ADR-0014](ADR-0014-receiver-write-containment.md)). The sender's
  queue of waiting link checks is bounded ([#205](https://github.com/irsync-dev/irsync/pull/205)).
- **Platforms:** the system calls (`mkfifo`, `mknod`, owner, mode and
  time setters, name lookups, the process's groups) are in
  `crates/irsync-platform/src/`, moved there by [#270](https://github.com/irsync-dev/irsync/pull/270) and into a
  crate of its own by [#465](https://github.com/irsync-dev/irsync/pull/465). On Windows there are no owners,
  permissions or special files to carry;
  [ADR-0010](ADR-0010-windows-port-and-platform-crate.md) and "Windows" in
  `book/src/reference/limitations.md` say what happens there.
- **Dependencies:** None.
- **Performance:** one local copy for a multi-link file that needs new
  metadata. No measurements were recorded.
- **Documentation:** `book/src/reference/command-line.md` (the flags),
  `book/src/reference/limitations.md`,
  `book/src/reference/protocol.md` (the messages) and
  `book/src/explanation/correctness.md`.

## Implementation

The decisions are in the code named above. This section keeps the bugs
that led to decisions 4 to 7, and the proof that the fixes hold.

### Bugs found

**FIFO mtime: a FIFO's modification time never arrives (found and fixed
2026-10-21).** Found by the acceptance run of `irsync-stress`, in all
four runs and both directions. A FIFO that filegen made (`mkfifo`) and
then gave a drawn modification time (`set_mtime`) arrived with the time
of its creation on the destination. The check reported `CHG <path>
mtime=<source>→<destination>` with only `mtime` differing. The line
stayed across every later sync until filegen deleted or renamed the
FIFO, so later `set_mtime` steps did not arrive either (inferred from
that persistence). The number of such FIFOs grew over a run:
push-maxlen200 ended with changed=9, pull-maxlen200 with changed=7.
Every failed iteration was put down to this bug or the `NAME_MAX` bug
([ADR-0014](ADR-0014-receiver-write-containment.md)), so no other drift
was seen; it was not measured separately.

Evidence: push-maxlen200 iteration 8's check report had two `CHG ...
mtime=` lines, both paths made by `mkfifo` and then `set_mtime` in
`filegen/filegen-11.log`; pull-maxlen200 iteration 7 (`mkfifo` at step
99, `set_mtime` at steps 664, 812 and 1763).

The hypothesis at the time had two halves: the receive path makes
special files without applying the sent mtime, and the planner treats a
FIFO as unchanged when only its mtime differs. Only the second half was
true. The regression test's first assertion (a FIFO made with a drawn
mtime arrives with it) passed on the unfixed code; the second (the mtime
changes on the source, the next sync carries it) failed. The planner's
branch for FIFOs, devices and sockets compared only `rdev` and mode and
returned `Skip` otherwise. The fix is decision 4 (`skip_or_meta` in
`crates/irsync-engine/src/plan.rs`).

**Hard links: metadata applied through a link the source had broken
(found and fixed 2026-11-06).** Found by the hard-link row of the matrix
in `book/src/contributing/bug-hunting.md` (`hardlink` weight 10,
`rename` and `rename_over` 8 in every row; seeds 101 to 120, both
directions, binaries of commit f9621a2, an id from before the history
was rewritten). Seeds 109 and 112 failed in both directions, from
iterations 9 and 13 on. The check reported only
`CHG ... mtime=` lines, and once (seed 115, push) `mode=` as well.

What filegen did (seed 109): four names shared one empty file. At step
1589 it was rewritten to size 0. At step 1653 another empty file was
truncated (its mtime 15:57:12.409023507), and at step 1665 it was renamed
over one of the four names, `oma.bin`. On the source `oma.bin` now had
its own inode; the other names kept theirs. On the destination two of
them, `kwjt_7mhl.jpg` and `xpyky8qx`, came out with mtime
15:57:12.409023507, the renamed file's time to the nanosecond, instead
of their own.

Cause, confirmed by the regression tests: when a destination file's
content already matched, irsync changed its metadata on the existing
inode, which also changes every other name of that inode. Two places did
it: the planner's `MetaOnly` (same size and mtime, other attributes
differ) and the receiver's `Identical` shortcut (a `DELTA` whose old
file already hashes to the new content). The same reached a link outside
the tree, such as a snapshot made with `cp -al`, even without `-H`.
The fix is decision 5 (`shares_inode` in
`crates/irsync-engine/src/session/receiver/planner.rs`, and the
`nlink` test in `crates/irsync-engine/src/session/receiver/file_io.rs`).

**Writing during the sync: mode and hard links (found and fixed
2026-11-12).** Found by the concurrent stress mode (`--concurrent` on
`irsync-stress` and `irsync-netstress`), which runs filegen against the
source while irsync syncs it, accepts exit 23 and 24, and checks that
every destination file is a state the source held at some point. Four
rows of `crates/irsync-stress/tools/matrix.sh` run it (`concurrent`,
`concurrent-paranoid`, `net-concurrent`, `net-concurrent-paranoid`);
[ADR-0020](ADR-0020-stress-harness.md) holds its design. The first
full-pace runs found two irsync bugs:

- A file whose mode, owner or group changed, or that was renamed over,
  between the walk and the hash landed with the new content and the old
  mode, and a retry did not refresh it. Fixed by decision 6 (R46).
- With `-H`, a name renamed away or replaced after the walk was still
  linked to its group's content: a state that name never held, with exit
  0. Fixed by decision 7 (R47).

### How we know it works

- FIFO mtime: `special_metadata_only_difference_is_meta_only` in
  `crates/irsync/tests/plan.rs` and `fifo_mtime_is_applied_and_updated`
  in `crates/irsync/tests/posix_extras.rs`. Verified with the same
  harness runs as the `NAME_MAX` fix: 50 `mkfifo` steps per run, no
  `CHG` lines.
- Shared inodes, in `crates/irsync/tests/posix_extras.rs`:
  `link_broken_at_source_with_equal_content_is_broken_at_destination`
  (the `Identical` path),
  `mode_change_does_not_reach_a_destination_link_outside_the_tree` (the
  `MetaOnly` path) and `mode_change_on_a_link_group_keeps_it_linked`
  (the re-linking). The first two fail on the unfixed code, and each
  fails with its half of the fix removed. Verified by running the
  hard-link row again with the same seeds against a release build of the
  fix: 40 of 40 runs passed, seeds 109, 112 and 115 in both directions
  among them, each with a clean `--paranoid` check and no
  `.irsync.*.part` left in either tree.
- The other fourteen rows of that day's matrix (504 runs, binaries of
  f9621a2) passed: rename detection on and off, sparse with `-S`, modes,
  timestamps, symlinks, `--delete-before`, 5000-step listings, long
  names, `--parallel 1` and `512`, `-c`, single-step iterations and
  8 GB files with `-c --timeout 10`.
- R46: the `*_before_hash_places_the_new_*` tests in
  `crates/irsync/tests/change_detection.rs` and
  `chunk_list_ids_are_mapped_by_name_unless_numeric_ids` in
  `crates/irsync/tests/ids_e2e.rs`.
- R47: `replaced_link_is_sent_as_its_own_file*`,
  `link_renamed_away_is_not_linked*` and
  `unchanged_links_are_checked_and_made` in
  `crates/irsync/tests/change_detection.rs`;
  `links_to_files_placed_before_a_drop_are_checked` and, from [#72](https://github.com/irsync-dev/irsync/pull/72),
  `links_to_files_placed_during_a_drop_are_checked` in
  `crates/irsync/tests/posix_extras.rs`. Verified with eight runs of the
  `hardlink` row's weights at `--pace fast` (push and pull, seeds 1 to
  4, 5 iterations each): all passed, with several hundred link checks.
- [#205](https://github.com/irsync-dev/irsync/pull/205): a test pushes one file under 3000 names with the limit set
  to 4 KiB, and checks that every link is made and the waiting checks
  never go more than one past the limit.

### When to revisit

- When version two adds xattrs, ACLs or file flags: the record was made
  extensible for that.
- If the cost of rebuilding multi-link files shows up in a real sync
  (large files in `cp -al` snapshot trees).
- If a supported file system turns out not to move the change time when
  a link is added or removed: R47's check rests on it.

## References

- [ADR-0001](ADR-0001-sessions-that-outlive-connections.md): the first
  design this ADR's version-one scope comes from.
- [ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md): `Hello`,
  `SyncRequest` and the options they carry, `numeric_ids` among them.
- [ADR-0010](ADR-0010-windows-port-and-platform-crate.md): metadata on a
  Windows side, and the platform layer.
- [ADR-0014](ADR-0014-receiver-write-containment.md): no-follow writes
  and the containment of hard-link targets.
- [ADR-0015](ADR-0015-source-changes-during-sync.md): the hash stat, the
  re-check and `Replan`, which R46 and R47 build on.
- [ADR-0020](ADR-0020-stress-harness.md): the harness, the matrix and the
  concurrent mode that found these bugs.
- [#72](https://github.com/irsync-dev/irsync/pull/72): check links to files placed while the connection drops.
- [#205](https://github.com/irsync-dev/irsync/pull/205): limit the hard-link checks a sender holds waiting.
- [#309](https://github.com/irsync-dev/irsync/pull/309): moved `numeric_ids` into `SyncRequest` and split
  `ChunkListPart` into `ChunkListStart` and its followers.
- [#270](https://github.com/irsync-dev/irsync/pull/270), [#465](https://github.com/irsync-dev/irsync/pull/465): the platform module, then the `irsync-platform`
  crate, that hold the metadata system calls.
- `book/src/reference/protocol.md`: `ChunkListStart`, `CheckLink`,
  `Unlinked` as they are today.
- `book/src/contributing/bug-hunting.md`: the matrix rows and "Writing
  during the sync".

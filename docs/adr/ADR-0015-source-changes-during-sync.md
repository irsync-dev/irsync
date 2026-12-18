# ADR-0015: Never place a file in a state the source never held

- **Status:** Accepted
- **Date:** 2026-11-13
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-engine`, `area:protocol`
- **Issues:** [#126](https://github.com/irsync-dev/irsync/issues/126), [#293](https://github.com/irsync-dev/irsync/issues/293), [#475](https://github.com/irsync-dev/irsync/issues/475)
- **Pull requests:** none for the decisions themselves, which were committed straight to `main` from 2026-11-06 to 2026-11-13. Later changes to what they say: [#186](https://github.com/irsync-dev/irsync/pull/186), [#205](https://github.com/irsync-dev/irsync/pull/205), [#309](https://github.com/irsync-dev/irsync/pull/309), [#476](https://github.com/irsync-dev/irsync/pull/476)
- **Supersedes:** none

This ADR is written after the fact. It gathers what the project decided
about a source that changes while irsync syncs it. Its sources are four
rulings in the old decision record (`docs/IRSYNC_DECISIONS.md`: R43, and
R45 to R47 of its section 1.13, plus two of its "deferred minors") and the
design of 2026-11-10
(`docs/superpowers/specs/2026-11-10-source-change-detection-design.md`).
Neither file exists any more. Where the code has moved on since, the text
says so, and says what the code does today.

## Summary

A destination file must be a state the source file really held. irsync
checks for a changed source at each point where a change could slip in:
after hashing, before the receiver places the file, as each chunk leaves,
and, with `-H`, before each extra name is linked. A changed file is
tried once more, then given up with exit 23; it is never placed torn.
`--paranoid` adds reflink clones (or a second hash) and a final re-check
of every listed file. rsync has the same weakness, so this goes beyond
parity.

## Context

irsync lists the source, hashes each file that needs sending, and sends
the chunks the receiver lacks. These steps happen at different times. A
program that writes to the source in between can make the pieces
disagree.

On 2026-11-10 the correctness work found a silent failure (commit
`aa12f46b`, "Record the torn-file bug when the source changes during
hashing"). The sender hashed a file in one pass and never looked at it
again. Suppose a writer changes the start of the file after the pass has
read it, and the end before the pass gets there. The digest then describes
the old start plus the new end. The receiver takes the old start from its
own copy, the sender sends the new end, and every check passes. The
destination holds a state the source never held, and the run ends with
exit 0 and no warning.

Correctness comes first for irsync. A sync that finishes quietly with a
wrong copy is the worst outcome it can have. The user's goal was stated
as: **if irsync detects that a file changed during the sync, the run ends
with an error.**

Four days earlier, R43 (2026-11-06) had made the sender trust the walk's
stat when it answers a digest request, to save one stat per file. That
ruling already accepted that a changed file costs a failed attempt. It is
told first below, because the later checks stand on it.

Facts that shaped the design:

- Programs can reset a file's modification time. Nothing can set its
  change time back. So the change time is the key value to compare.
- On Linux 6.13 and newer, ext4, xfs, btrfs and tmpfs give a fine-grained
  change time to a file that has been stat'ed since its last change, so a
  write right after a stat still shows. (The development machine ran
  Linux 7.0.) Elsewhere timestamps may be coarse.
- A program that writes through memory-mapped pages can change a file
  without its times moving until the system writes the pages out.
- Reflink clones need no root on btrfs, xfs with reflink, ZFS 2.2 and
  newer with block cloning (checked as a normal user on ZFS 2.4.1),
  bcachefs, and APFS on macOS (`clonefile`). ext4, tmpfs, NFS and FAT
  cannot clone.
- There were no users yet, so the protocol and the session state could
  change freely.

### Requirements

The goals, non-goals and anti-goals of the design, as requirements:

- Must: close the torn-file hole for every run, at almost no cost.
- Must: catch any change to a sent file between hashing and placing, for
  every run, at almost no cost.
- Must: never end with exit 0 while the destination holds content the
  source never held, in any case these checks can see.
- Must: keep normal runs fast. The always-on checks may cost no more than
  one `fstat` or `stat` per hashed or sent file.
- Must: when a change is detected, try the file once more; if it changes
  again, give up on that file, carry on with the rest, and end the run
  with exit 23.
- Must: offer `--paranoid` for users who want more: a frozen copy of
  each sent file where the filesystem allows it, a second hash where it
  does not, and a final re-check of every listed file.
- Must: `--paranoid` leaves no clones behind and never shows a clone as
  a file in the synced tree.
- Must: never break or block the program that writes to the source.

### Out of scope

- A consistent snapshot of the whole tree. Each file is handled on its
  own.
- Copying live databases, or other programs that write through
  memory-mapped pages. This is a documented limit, not a solved problem.
- Immutable flags (`chattr +i`, `chflags uchg`). See "Options
  considered".
- Backward compatibility of the protocol and the stored state.
- The chunked transfer itself, and the messages it rides on:
  [ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md).
- How metadata, owners and hard links are carried in general, including
  the rulings this ADR builds on (owners mapped by name, R40; link groups
  fixed at listing time, R23):
  [ADR-0007](ADR-0007-metadata-and-special-files.md).
- Resume and reconnect:
  [ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md).
- The limits a peer may not exceed, including those on the messages
  added here:
  [ADR-0013](ADR-0013-bounded-queues-and-peer-limits.md).
- How the receiver and the clone folders are kept inside their
  directories: [ADR-0014](ADR-0014-receiver-write-containment.md).
- The stress harness and its `--concurrent` mode, which writes to the
  source during a sync and found two of the bugs below:
  [ADR-0020](ADR-0020-stress-harness.md).

## Options considered

The sources recorded alternatives for some decisions only. Each is listed
with the decision it belongs to. For R46 and R47, alternatives were not
recorded at the time. The template's cost lines are left out where the
sources gave no figure.

### For the digest request (R43)

**Stat the file again for every digest request.** This is what the sender
did before 2026-11-06: an `lstat` per file, on top of the walk's.

- **Good:** a file changed since the walk is noticed before any work is
  done for it.
- **Bad:** every file pays a stat so that the rare changed file saves an
  attempt.

**Trust the walk's stat** (chosen). See the decision.

- **Good:** one stat per file fewer on the sender.
- **Bad:** a file changed between its listing and the request can get the
  cached digest of what the walk saw, and costs a failed attempt.
- **Cost to build:** the walk's stats kept in the listed-files map, 48
  bytes per regular file at the time.

### For keeping a source file still

**Immutable flags** (`chattr +i`, `chflags uchg`) on each file while it
is sent. The user dropped this: on Linux the flags need root, and setting
them changes the file's change time. It would also block the writer,
which the design rules out.

**A snapshot of the whole tree.** Named as a non-goal; no reason beyond
"each file is handled on its own" was recorded.

**A reflink clone per file, under a flag** (chosen for `--paranoid`),
with **a second hash** where the filesystem cannot clone.

**Do nothing.** rsync has the same weakness, so parity did not demand a
fix. Rejected because a quiet wrong copy is the worst outcome irsync can
have.

### For when the sender looks again

**Place, then report** (the old order). The receiver verified a file,
renamed it into place and then reported `Done`. After that neither side
could retry it, so a change found late could not be undone.

**Ask before placing** (chosen; the user's decision). See the decision.

- **Good:** a changed file is never placed, so its retry is the ordinary
  one.
- **Bad:** one extra round trip per file. The files in flight (up to
  4,096) hide most of it.

### For a source that changes after its clone was made

**Fail or retry the file**, as without a clone.

**Accept the clone** (chosen; the user's decision). The copy is a state
the source really held, so the run finishes cleanly.

### For the metadata of a retried file

**Keep the walk's mtime on a retry.** This was the old safety net: the
next run then noticed the file and repaired it.

**Send the stat the digest was taken under** (chosen). Content and
metadata then always belong together, and the new checks do the safety
net's job.

### For the queue of link checks on the sender

From [#205](https://github.com/irsync-dev/irsync/pull/205).

**A fixed count of waiting checks that fails the session.** An honest
receiver asks about every link at once, as fast as the link carries
them. A tree with a million hard links on a slow disk can have most of
them waiting, so a hard cap would break that sync.

**Backpressure** (chosen). The sender stops reading while 4 MiB of checks
wait. It slows the receiver down and fails nothing.

## Decision

Told in time order. Old ruling numbers are kept so citations can be
traced.

### 1. The sender's digest trusts its walk's stat (2026-11-06)

Was R43 in `IRSYNC_DECISIONS.md`, section 1.5; commit `4178294a`.

A digest request for a file this connection listed uses the walk's stat
for the index quick check. The sender no longer `lstat`s the file again.
On a miss, the index row describes the open file's `fstat`. That is one
stat per file fewer on the sender.

A file changed between its listing and the request can get the cached
digest of what the walk saw. The send then reads chunks that do not match
that digest, or the receiver's whole-file hash fails. Either way the file
is retried with a fresh stat and a forced re-read, so stale data never
lands. A changed file costs a failed attempt, instead of every file
costing a stat. If the receiver already holds every chunk, it gets the
walk-time content, which matches the listed metadata. Retries and resumed
plans still re-stat.

The walk's stats were size, mtime, ctime and inode, kept in the
listed-files map at 48 bytes per regular file. Today the stat is
`Freshness` in `crates/irsync-platform/src/lib.rs`, which also holds
mode, uid and gid (decision 3), and the map is `ListedFiles` in
`crates/irsync-engine/src/session/control.rs`. The code path is
`Hasher::digest_walked` in `crates/irsync-engine/src/hasher.rs`.

### 2. A file changed while it is hashed or sent never lands torn (2026-11-11)

Was R45; designed on 2026-11-10 (commit `7537d875`), built on 2026-11-11
(commits `90f905d6` to `05b8ae8c`).

**Always on, no flag.** The sender keeps, for each file it hashes, the
stat it took when it opened the file: the *hash stat*.

1. *After hashing*, it `fstat`s the still-open file and compares. A
   difference means the digest may be torn. The error text is "changed
   while it was hashed".
2. *Before the receiver places the file*, the receiver asks. Once it has
   verified a file's `.part`, it sends `MayPlace` and waits. The sender
   stats the source again, compares with the hash stat, and answers with
   `PlaceVerdict`. Only on "unchanged" does the receiver place the file
   and report `Done`. This also catches a change only in chunks the
   destination copies from its own old copy, which the sender never reads
   again. The error text is "changed after it was hashed".
3. *As each chunk leaves*, the sender already checked what it read
   against the digest. That check stays.

With `--inplace` and `--append` the receiver writes into the
destination file itself, so there is nothing to hold back. A "changed"
answer still means retry, then exit 23, but the destination already holds
the written data.

**When a file is found changed.** This is the same path as the older
chunk mismatch, and it shares that one retry (`MAX_RETRIES` = 1, in
`crates/irsync-engine/src/session/sender.rs`). A file is tried at most
twice in total, whichever check fires. The first time, the file is hashed
again from scratch, planned and sent. The second time, irsync gives up on
that file, records an error that names it, and continues with the others.
The run ends with exit 23. The destination keeps what it held before.

**Metadata travels with the digest** (settled while writing the design). Every
send, first try or retry, carries the size and times the digest was taken
under, not the walk's. For a clone that is the source's stat at the
moment of cloning: a Linux clone is a new file with its own inode and
times, so its own stat is not used.

**`--paranoid`**, a client flag. The sending side runs the checks: on a
push the client, on a pull the daemon. The flag travels in the session
request (`paranoid` in
`crates/irsync-proto/proto/irsync/v1/common.proto`).

1. *Clone before hashing, where possible.* The sender makes a reflink
   clone on the same filesystem, then hashes and sends the clone. A clone
   cannot change, so it needs no second hash and no stat checks. If the
   source changes after the clone, the run still finishes cleanly; irsync
   logs a note at info level, and the exit code is unaffected (the user's
   decision).
   - *Where clones live* (the user's decision): in a hidden folder as far
     up the file's filesystem as possible. Start at the mount point and
     take the highest directory on the path down to the file that irsync
     can write to, on the same device. The name is per user,
     `.irsync-clones-<uid>` (settled while writing the design). The walk never lists the
     folder, and the delete pass never touches it.
   - Clones are deleted when the receiver reports the file placed or
     failed, when the sender gives up on it, and when the session ends. A
     clone left by a crash is removed by a later run.
   - If cloning fails for a file, that file falls back to point 2. That
     is not an error.
2. *Hash again before placing, where cloning was not possible.* When the
   receiver asks whether the file may be placed, the sender hashes the
   source again and compares whole digests. This is the only check that
   compares content and not times, so it is the only one that can see a
   writer that does not update the file's times. Whether it sees writes
   through memory-mapped pages that the system has not written out has
   not been tested (see "Open points"). The error text is "changed after
   it was sent".
3. *Re-check every listed file at the end.* Before the session finishes,
   the sender stats every regular file the walk listed, including files
   nothing was sent for, and compares each with the stat of its last
   send, or with the walk's stat.
   - *Changed:* send it again, from a clone where possible. The receiver
     never planned files it judged unchanged, so the sender asks it to
     plan the file again with a fresh entry (the user's decision). If the
     file changes again without a clone, the run ends with exit 23.
   - *Gone, or no longer a regular file:* it cannot be sent again. The
     destination keeps the version it got, a state the source really
     held. The file is reported and the run ends with **exit 24**,
     rsync's "some source files vanished", unless a worse code applies
     (the user's decision).
   - *Unreadable:* a failed file, exit 23.

What the build added to the design, as the code and the book have it
today:

- The messages are `MayPlace` and `PlaceVerdict` (ask before placing),
  and `Settle`, `Replan` and `Settled` (the final re-check), in
  `crates/irsync-proto/proto/irsync/v1/control.proto`. `MayPlace`
  carries the number of the chunk list the file was verified against; the
  sender answers "changed" for any list that is not its latest.
- The final re-check does not run on a dry run.
- Clones live in `.irsync-clones-<uid>/<session>/`, mode 0700.
  Directories that group or others can write to, without the sticky bit,
  are skipped (commits `bfd2e9a8` and `5ece1fe8`, 2026-11-11, hardened
  the folders against symlink swaps). Since
  [#186](https://github.com/irsync-dev/irsync/pull/186) (2026-11-21,
  part of [#126](https://github.com/irsync-dev/irsync/issues/126)) the
  sender reaches the folder through directories opened one from the
  other; if one has become a symlink, the file gets no clone
  and is hashed a second time.
- Each file in flight keeps its clone open. If irsync runs out of file
  descriptors, that file is hashed a second time instead.
- A file sent again by the final re-check starts with its retry used. Its
  hard-link names at the destination are linked to the new copy (commit
  `f934ff3d`).
- When several exit codes apply, 1 wins over 25, 25 over 23, and 23 over
  24.
- There are no clones on Windows
  (`crates/irsync-platform/src/windows/clone.rs`); `--paranoid` uses
  the second hash there.
- On macOS the clone is made with `fclonefileat`, not `clonefile` as
  the design named it.
- Crash leftovers: each session holds a `lock` file locked in its own
  subfolder. The first use of a clone folder removes the subfolders
  whose lock is free. So a leftover clone goes with a later
  `--paranoid` run that clones on that filesystem, not with any later
  run.

### 3. A file is placed with the mode and ids it was hashed under (2026-11-12)

Was R46; commit `81137258`. Found by the concurrent stress mode
([ADR-0020](ADR-0020-stress-harness.md)).

After decision 2 the receiver took only size and mtime from the hash
stat. Mode, uid and gid stayed as the walk saw them. A file whose mode,
owner or group changed, or that was renamed over, between walk and hash
got the new content with the old mode, and a retry did not refresh it.

The hash stat now carries mode, uid and gid. The start of the chunk list
sends them with the owner and group names, mapped as for a listing entry
(R40, in [ADR-0007](ADR-0007-metadata-and-special-files.md)). The
`--paranoid` `Replan` entry's names are mapped too.

The ruling named the message `ChunkListPart`.
[#309](https://github.com/irsync-dev/irsync/pull/309) (2026-11-25, part
of the code review [#293](https://github.com/irsync-dev/irsync/issues/293))
split it into `ChunkListStart`, `ChunkListMore` and a withdraw
message; the stat and the names are now fields `stat`, `user` and
`group` of `ChunkListStart`, and the stat's type is `SourceStat`.

### 4. With `-H`, each extra name is checked before it is linked (2026-11-12)

Was R47; commit `1b5e8120` (2026-11-13). Found by the concurrent stress
mode.

Link groups are fixed when the tree is listed (R23, in
[ADR-0007](ADR-0007-metadata-and-special-files.md)). Names after the
first were never requested or checked. So a name renamed away or replaced
after the walk still got linked to the group's content: a state that name
never held, with exit 0.

Now the session ends with a link check. The start of the chunk list also
carries the hash stat's change time and inode. For each link to a file
sent in this session, the receiver sends a `CheckLink` with that stat,
then `CheckLinksEnd`. The sender `lstat`s each name and answers
`Unlinked` for any whose stat differs, then `LinksChecked`.

- An equal stat, change time included, means the name has named that
  content since the hash: adding or removing a name changes the change
  time.
- A name that is still a regular file comes back with its entry and is
  sent as a file of its own, as a `Replan` is, so the run can still
  exit 0. Its retry is already used.
- A name that is gone fails (exit 23).
- Links to files not sent in this session are made unchecked: both names
  held that content when listed.

The stats are stored with the session (`SessionProgress.placed`, in
`crates/irsync-proto/proto/irsync/v1/session.proto`), so a resumed
connection checks links to files placed before the drop.

The link check runs after the final re-check, if there is one, and not
on a dry run.

### 5. The sender bounds the link checks it holds (2026-11-22)

[#205](https://github.com/irsync-dev/irsync/pull/205). The sender
had put every `CheckLink` on a queue with no limit; the threat model
listed that as an open gap. The sender now counts
the checks that wait for its checker task. While 4 MiB of them wait, it
reads nothing more from the receiver. The limits themselves are in
[ADR-0013](ADR-0013-bounded-queues-and-peer-limits.md).

## Consequences

### What gets better

- The torn-file case ends with a retry or exit 23, never with a quiet
  wrong copy.
- Content and metadata of a placed file come from the same moment.
- A hard-link name is linked only if it is still exactly the file that
  was hashed.
- The sender makes one stat per file fewer for digest requests (R43).
- Users who sync live data have `--paranoid`.

### What gets worse, or harder

- One extra round trip per file, for `MayPlace` and `PlaceVerdict`.
- The always-on checks add one `fstat` after hashing and one `stat`
  before placing, per hashed or sent file.
- A change to metadata alone during the sync counts as a change, because
  the change time moves: `chmod` or `chown`, extended attributes set by
  an indexer or a virus scanner, a new hard link made by a snapshot tool.
  The file is retried, and the run exits 23 if it happens again.
- `--paranoid` costs, roughly: one clone and one delete per sent file on
  cloning filesystems; one extra full read per sent file elsewhere; one
  stat per listed file at the end. It also creates and removes the clone
  folder, which changes the modification time of the directory that holds
  it.
- Under `--paranoid`, the final re-check treats a changed mode or
  modification time as a change. The file is then sent again as a delta,
  which reads both sides, even though its content is unchanged.
- With `--inplace` and `--append`, a file found changed has already
  been written into the destination.

### Risks

Known limits, as the book documents them:

- **Memory-mapped writers, without `--paranoid`.** The checks cannot see
  a write through a mapping before the file's times change.
- **Coarse timestamps.** On older kernels, other local filesystems such
  as ZFS, network filesystems and FAT, a write in the same tick as the
  first stat can slip through the stat checks.
- **Files that change after the listing but are not sent** are not looked
  at again without `--paranoid`. The destination keeps the version from
  the time of the listing, a state the source really held. The next run
  sends the new one.
- **Resumed `--paranoid` runs** re-check only the files they sent
  themselves. If the connection drops after the re-check and before the
  session ends, the list of vanished files can be lost, and the resumed
  run can exit 0 where the first would have exited 24.
- **Hard-link names.** The final re-check stats only the main name of
  each group. The link check looks at the other names, but only those of
  files sent in this run. A deleted name fails with exit 23, not 24.
- **Bind mounts** share one device number, and cloning across them fails
  with `EXDEV`; that filesystem falls back to the second hash.
- **A umask of 002** makes new directories group-writable, which may
  leave no safe place for the clone folder. irsync then uses the second
  hash.

### Open points

- **Do clones include unwritten memory-mapped pages?** The design left
  this to a test, and said the docs may claim only what the test shows.
  Result: on ZFS 2.4, a clone made right after such a write held the new
  bytes (`clone_includes_unflushed_mmap_writes` in
  `crates/irsync-platform/src/unix/clone.rs`). btrfs, xfs and APFS have
  not been tested. Whether the second hash sees such writes has not been
  tested either.
- **Cloning on APFS.** The book says "not yet tested".
- **Known small edge of the link check** (from R47): after a reconnect,
  the resumed plan keeps a resent name's old link entry marked done. The
  file is still sent and placed correctly.
- **Deferred minor, since settled.** The old record listed: "Stale
  `FileEntry` (mtime/mode) is applied after a changed-source resume
  (repaired on the next run); a retried file gets the original listing's
  mtime/mode. Fixing it needs the hashed file's stat in `ChunkListPart`,
  carried through the three digest paths, and a decision on which
  attributes it may override." Decisions 2 and 3 did this for a sent
  file: the stat travels in `ChunkListStart`, and it overrides size,
  mtime, mode, owner and group. The entry was still in the list of
  deferred minors when the record was retired. In the code today a file
  sent after a resume gets its metadata the same way: every chunk list
  carries the hash stat, and the receiver applies it
  (`crates/irsync-engine/src/session/sender.rs`,
  `crates/irsync-engine/src/session/receiver.rs`). No test changes the
  source and then resumes, so this case rests on reading the code.
- **Deferred minor, still open.** "The `HASH_MISMATCH` retry path is
  only lightly exercised; `parallel_bound_respected` depends on the
  receiver holding streams open." The test is in
  `crates/irsync/tests/send.rs`.
- The design left these to the builder, and the sources do not record
  how each was settled beyond what the code shows: how cleanup finds
  clone folders after a crash, whether fileset should skip them, and how
  the final re-check fits the resume state. The code today: cleanup goes
  by the lock files (decision 2); nothing in `crates/fileset` skips
  clone folders; a resumed run re-checks only the files it sent itself
  (see "Risks").

## Impact

- **Users:** new flag `--paranoid`. New exit code 24, given only by the
  final re-check of `--paranoid`. A file that changes twice during a run
  now fails with exit 23 where the run used to exit 0. Error texts:
  "changed while it was hashed", "changed after it was hashed", "changed
  after it was sent", and "(after retry)" when the file is given up.
- **Wire protocol:** new messages `MayPlace`, `PlaceVerdict`,
  `Settle`, `Replan`, `Settled`, `CheckLink`, `CheckLinksEnd`,
  `Unlinked` and `LinksChecked`; `SourceStat`, sent with the start of
  each chunk list; `paranoid` in the session request. Older and newer
  versions were not kept compatible.
- **Stored state:** `SessionProgress.placed` holds the hash stat of each
  placed file that had more than one name when listed.
- **Security:** clone folders are mode 0700, per user, and never made in
  a directory others can write to without the sticky bit. A peer cannot
  make the sender hold an unbounded queue of link checks.
- **Platforms:** clones on Linux (btrfs, xfs, ZFS 2.2 and newer,
  bcachefs) and macOS (APFS); none on Windows. Fine-grained change times
  on Linux 6.13 and newer only, on ext4, xfs, btrfs and tmpfs.
- **Dependencies:** None.
- **Performance:** one stat per file saved on digest requests; one
  `fstat`, one `stat` and one round trip added per sent file.
  `--paranoid` as listed under "What gets worse".
- **Documentation:** "Files that change during a sync" in
  `book/src/explanation/correctness.md`; the "Change during transfer"
  row in `book/src/explanation/transfer-algorithm.md`; the
  `--paranoid` row and exit code 24 in
  `book/src/reference/command-line.md`; the messages in
  `book/src/reference/protocol.md`.

## Implementation

All of it is built. The code:

- The hash stat and the stat after hashing:
  `crates/irsync-engine/src/hasher.rs`.
- The verdict, the retry, the final re-check and the link checker on the
  sending side: `crates/irsync-engine/src/session/sender.rs`.
- The ask before placing, the re-planning and the link check on the
  receiving side: `crates/irsync-engine/src/session/receiver.rs`,
  `crates/irsync-engine/src/session/receiver/planner.rs` and
  `crates/irsync-engine/src/session/receiver/links.rs`.
- Clones: `crates/irsync-platform/src/unix/clone.rs`. The walk skips
  clone folders in `crates/irsync-engine/src/scan.rs`.

### How we know it works

- `crates/irsync/tests/change_detection.rs` holds the regression test
  for the original bug and one test per check, most of them for push and
  pull. A hook in the hash pass writes to the start and the end of the
  file. `torn_hash_is_retried` shows one retry and a correct copy;
  `torn_hash_twice_fails_with_23` shows exit 23.
- A test switch turns every change check off (`no_change_checks` in
  `crates/irsync-engine/src/session/hooks.rs`, set from
  `IRSYNC_TEST_NO_CHANGE_CHECKS`; commit `5ff3ec4a`). With it,
  `torn_hash_lands_torn_with_checks_off` shows the old bug: exit 0 and a
  torn destination. So the tests are known to bite.
- Decision 3: `*_before_hash_places_the_new_*` in
  `crates/irsync/tests/change_detection.rs`, and
  `chunk_list_ids_are_mapped_by_name_unless_numeric_ids` in
  `crates/irsync/tests/ids_e2e.rs`.
- Decision 4: `replaced_link_is_sent_as_its_own_file*`,
  `link_renamed_away_is_not_linked*` and
  `unchanged_links_are_checked_and_made` in
  `crates/irsync/tests/change_detection.rs`, and
  `links_to_files_placed_before_a_drop_are_checked` in
  `crates/irsync/tests/posix_extras.rs`.
- Decision 5: [#205](https://github.com/irsync-dev/irsync/pull/205)
  added a test that pushes one file under 3000 names with the limit set
  to 4 KiB. Without the change, the same test
  saw 342 KB of checks waiting.
- Clones: `crates/irsync/tests/paranoid_clone.rs`. The tests run where
  the test folder supports reflinks, and skip, saying so, where it does
  not. They cover: a clone is accepted when the source changes after it;
  clones are removed after a run and after an interrupted run; the walk
  skips clone folders; the fallback without reflinks.
- The long run is the stress harness's `--concurrent` mode, with the
  matrix rows `concurrent`, `concurrent-paranoid`, `net-concurrent`
  and `net-concurrent-paranoid`
  ([ADR-0020](ADR-0020-stress-harness.md);
  `book/src/contributing/bug-hunting.md`). It judges every destination
  path against the states the source held. It found the bugs behind
  decisions 3 and 4. One of its tests was flaky for a reason outside
  these checks
  ([#475](https://github.com/irsync-dev/irsync/issues/475): on a pull,
  the client did not name the paths the sender could not list);
  [#476](https://github.com/irsync-dev/irsync/pull/476) fixed that.

### When to revisit

- A filesystem or kernel in common use turns out to have timestamps too
  coarse for the stat checks to be worth their name.
- A test shows that clones on btrfs, xfs or APFS do not include unwritten
  memory-mapped pages; the book's claim is limited to ZFS 2.4 until then.
- The one retry proves too few on trees that are written to often, or
  the extra round trip per file shows up in measurements.
- A resumed `--paranoid` run losing its list of vanished files causes
  real trouble.

## References

- `book/src/explanation/correctness.md`, "Files that change during a
  sync": the behaviour and its limits, for users.
- `book/src/reference/protocol.md`: the messages named here.
- [#126](https://github.com/irsync-dev/irsync/issues/126): the threat
  model work that
  [#186](https://github.com/irsync-dev/irsync/pull/186) belongs to.
- [#186](https://github.com/irsync-dev/irsync/pull/186): clone folders reached through open directories.
- [#205](https://github.com/irsync-dev/irsync/pull/205): the bound on waiting link checks.
- [#309](https://github.com/irsync-dev/irsync/pull/309):
  `ChunkListPart` split into `ChunkListStart`, `ChunkListMore` and a
  withdraw message; part of [#293](https://github.com/irsync-dev/irsync/issues/293).
- [#475](https://github.com/irsync-dev/irsync/issues/475) and
  [#476](https://github.com/irsync-dev/irsync/pull/476): the flaky
  concurrent stress test.
- [ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md): the
  transfer these checks guard.
- [ADR-0007](ADR-0007-metadata-and-special-files.md): metadata, owners by
  name (R40) and hard links (R23).
- [ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md): resume.
- [ADR-0013](ADR-0013-bounded-queues-and-peer-limits.md): limits.
- [ADR-0014](ADR-0014-receiver-write-containment.md): directory handles
  that follow no links.
- [ADR-0020](ADR-0020-stress-harness.md): the harness that writes to the
  source during a sync.

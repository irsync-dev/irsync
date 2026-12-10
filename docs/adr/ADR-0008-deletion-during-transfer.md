# ADR-0008: Delete per directory during the transfer, only where the listing is complete

- **Status:** Accepted
- **Date:** 2026-10-17
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-engine`, `irsync-cli`, `irsync-proto`, `area:protocol`
- **Issues:** [#293](https://github.com/irsync-dev/irsync/issues/293), [#398](https://github.com/irsync-dev/irsync/issues/398)
- **Pull requests:** [#270](https://github.com/irsync-dev/irsync/pull/270), [#291](https://github.com/irsync-dev/irsync/pull/291), [#303](https://github.com/irsync-dev/irsync/pull/303), [#306](https://github.com/irsync-dev/irsync/pull/306); the
  decisions themselves predate the project's pull requests
- **Supersedes:** none

This ADR is written after the fact. It gathers what the project decided
about deletion, from the "Deletions" part of the first design
(`docs/superpowers/specs/2026-10-17-irsync-design.md`), rulings R20 to R22
of `docs/IRSYNC_DECISIONS.md`, the design for `--delete-during`
(`docs/superpowers/specs/2026-10-29-delete-during-design.md`) and one
finding of the first network-fault sweep in `docs/NETSTRESS_DECISIONS.md`.
Those files no longer exist. It covers the delete passes and their guards,
`--delete-during` done per directory, and the removal of irsync's own
leftover temporary files. Where the code has changed since, the text says
what is true now.

## Summary

Deletion is off unless asked for, and it never removes a path that might
only have been unreadable at the source. Each side reports a gap in its
listing at the place in path order where the missing entries would have
been. That lets `--delete-during` delete a directory's extra entries as
soon as the run has left that directory, and stop at the first gap. Before
removing a directory, the pass also clears irsync's own leftover `.part`
and `.tmp` files when they are all the directory holds.

## Context

`--delete` removes destination files that are gone from the source. It is
the one operation that can destroy an archive, so the first design
(2026-10-17) made it off by default and gave it rsync's flags:
`--delete-before`, `--delete-during`, `--delete-after`,
`--delete-excluded`, `--max-delete=N`, and `--dry-run`/`-n` to list what
would go.

The receiver finds what to delete by merging two listings in path order:
the sender's and its own. A destination path with no source partner is a
candidate. The danger is a source listing with holes. A directory the
sender could not read, or an entry it could not stat, looks the same as
one that is gone. So the first design said: a deletion pass never runs
when the sender's listing was incomplete, unless `--ignore-errors` is
given, as rsync does.

That rule made one flag hard. In the first version, a side only said
whether its listing was complete at the very end, in `ListingEnd`.
`--delete-during` has to act before that. So the first version accepted
the flag and ran it as `--delete-after`.

Three more things needed an answer over time:

- which exit code a run gets when `--max-delete` stopped the pass;
- what a push with `--delete` and filters may delete, when the daemon did
  not yet know the client's filters;
- what to do with a directory the source removed, when the destination's
  copy still holds irsync's own leftover temporaries. The first full
  network-fault sweep found this on 2026-11-07.

### Requirements

- Must: nothing is deleted without one of the `--delete` flags.
- Must: nothing is deleted that might merely have been unreadable. A gap
  in either listing stops deletions, unless `--ignore-errors`.
- Must: `--delete-during` deletes a directory's extraneous entries once
  the merged listing has left that directory, before the rest of the tree
  is planned, on a push and on a pull.
- Must: `--delete-before` and `--delete-after` keep their behaviour.
- Must: the guards hold for every pass: `--max-delete`, `--dry-run`,
  protected excluded paths, never following a symlink, and deepest-first
  order.
- Must: a directory is never removed recursively. What irsync did not
  list, it does not delete, except its own temporaries.
- Should: flags and exit codes match rsync where the meaning is the same.

### Out of scope

- Undoing deletions made before a gap was reported. rsync does not either.
- rsync's exact timing for `--delete-during`, which deletes a directory's
  entries before that directory's own files are requested. irsync acts
  when the merge leaves the directory, the first moment its contents are
  known in full.
- How the client's options and filters reach the daemon in `Hello`, and
  how results come back in `SessionDone`:
  [ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md).
- How a removal stays inside the destination (directory handles that
  follow no links):
  [ADR-0014](ADR-0014-receiver-write-containment.md).
- The garbage collection that removes old `.part` files and index rows:
  [ADR-0005](ADR-0005-session-index-and-gc.md).
- How deletion progress is shown:
  [ADR-0004](ADR-0004-cli-output-and-progress.md).
- Names that differ only by case on Windows:
  [ADR-0010](ADR-0010-windows-port-and-platform-crate.md).

## Options considered

### How to run `--delete-during`

#### Option 1: Run it as `--delete-after`

The first decision (R21 as first written, 2026-10-17). The flag is
accepted and deletes after the transfers.

- **Good:** safe with no protocol change. Whether the listing was
  complete is known by then.
- **Bad:** the flag is not real. Space is freed only at the end of the
  run, not as it goes.
- **Cost to build:** none beyond `--delete-after`.
- **Cost to reverse:** small. It was reversed twelve days later.

#### Option 2: Report listing gaps inline, and delete per directory

Each listing reports a gap at its place in path order. The receiver then
knows, at any point of the merge, whether what it has seen so far is
complete, and can delete directory by directory.

- **Good:** the mode does what its name says, and keeps the guarantee.
- **Bad:** a new frame in the listing; the planner has to stop and wait
  for each pass.
- **Cost to build:** the walk (`scan`), the listing stream, the planner,
  the receiver's main loop and the delete pass, all in what is now
  `irsync-engine`, plus one frame in `irsync-proto`.
- **Cost to reverse:** not recorded at the time.

#### Option 3: rsync's exact timing

Delete a directory's extraneous entries before its own files are
requested. Named as a non-goal: irsync only knows a directory's contents
in full when the merge leaves it.

### A push with `--delete` and filters

#### Option 1: Refuse it without `--delete-excluded`

R22 as first written (2026-10-17). The daemon did not see the client's
filters, so on a push it could not protect what they exclude. Refusing
was the safe answer.

- **Good:** nothing excluded is deleted by surprise.
- **Bad:** a common command does not work.

#### Option 2: Send the filters to the daemon

The rules travel in `Hello`, and the daemon protects what they exclude,
like any receiver.

- **Good:** a push behaves like a pull and like rsync.
- **Bad:** a protocol field, which
  [ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md) holds.

### Leftover temporaries in a directory to delete

Not recorded at the time. The record holds only the fix that was chosen.

## Decision

### 1. Deletion is off by default, runs after the transfer, and is guarded (2026-10-17)

We delete only when a `--delete` flag is given. `--delete` means
`--delete-after`: the pass runs after every file is placed, and before
the directory pass, so a directory that lost entries gets its mtime set
again. `--delete-before` buffers the merged listing, deletes once both
listings have ended, and only then plans the transfers.
`--delete-excluded` also deletes destination paths the filters exclude,
and implies `--delete`; without it, excluded paths and the directories
above them are protected.

The guards, as `crates/irsync-engine/src/delete.rs` lists them today:

- The pass is refused when either listing was incomplete, unless
  `--ignore-errors`. The first design named only the sender's listing;
  the code has checked both sides since the first commit.
- It never follows a symlink. Each path is removed by name through its
  parent directory.
- Directories go deepest first, and only when empty. A directory that
  still holds something is an error for that path, never a recursive
  removal.
- It stops at `--max-delete`.
- On a dry run it only lists what it would delete.

The first version also refused the pass outright when a listing arrived
out of order. Today an out-of-order listing from the peer is a protocol
error that ends the session
(`crates/irsync-engine/src/session/listing_stream.rs`), so no pass runs
on one.

Note the difference from rsync, where a bare `--delete` means
`--delete-during`. The book lists it under "rsync spelling, different
meaning" in `book/src/reference/command-line.md`.

### 2. Exit code 25 when `--max-delete` stopped the pass (R20, 2026-10-17)

A run that stopped deleting at `--max-delete` exits with 25, as rsync
does. R20 in `IRSYNC_DECISIONS.md` set the order of the combined exit
code as 25 > 23 > 1 > 0: 25 took precedence over 23.

R20 wrote the order loosely. The code never ranked 1 below 23:
`combine_exit_codes`, added the same day (commit `730dc4b9`), gives 1
when every session failed and nothing got through, and has done so
since. Only then does the order apply: 25 outranks 23, and 23 outranks
0. Exit code 24 came later with `--paranoid` and sits between 23 and 0
([ADR-0015](ADR-0015-source-changes-during-sync.md)). The function is
now in `crates/irsync-cli/src/program.rs`, and the book states the
same order.

### 3. `--delete-during` runs as `--delete-after` (R21, 2026-10-17; reversed)

First, `--delete-during` ran as `--delete-after`, because an incomplete
listing was only known at `ListingEnd`. See decision 5 for what replaced
it.

### 4. A push with `--delete` and filters is refused (R22, 2026-10-17; reversed)

First, a push with `--delete` plus any include or exclude filter was
refused unless `--delete-excluded` was also given, because the daemon
did not see the filters.

Reversed on 2026-10-29 by R38: the client's filter rules travel in
`Hello`, and a receiving daemon protects what they exclude like any
receiver. The push is no longer refused.
[ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md) holds R38.

### 5. `--delete-during` deletes per directory, guarded by inline gaps (R21 rewritten, 2026-10-29)

We will make the mode real, and keep the guarantee, by reporting gaps in
a listing inline.

**Inline gaps.** The walk reports a directory it could not read, or an
entry it could not stat, as a gap at that path's position in the sorted
stream. A directory's gap comes right after the directory's own entry.
The summary at the end still says "incomplete" and lists the errors, so
other users of the walk did not change. On the wire, a gap is a
`PathError` frame in the listing stream, in order with the entries. The
design called this message `ListingError`; in today's
`crates/irsync-proto/proto/irsync/v1/control.proto` it is the `error`
member of `ListingFrame`. The sender ignores the receiver's gaps. The
receiver feeds the sender's gaps, and its own, into the planner.

**Why this is safe.** The merge pulls each listing in order and looks at
most one entry ahead. So a gap is known before the merge yields any path
after it. A candidate for deletion is always at or after the gap that
could explain its absence: an entry that could not be stat'ed is its own
gap, and an unreadable directory's gap comes before everything below it.

**The passes.** Whenever the merge crosses a directory boundary (the
parent of the current path changes), the planner takes the candidates
that are ready: those that are neither the current path nor an ancestor
of it. It hands them to the receiver's main loop as one pass and waits
for the reply before it goes on. The main loop runs the pass at once; it
does not wait for its own walk to end, because the planner's progress
depends on it. It replies with the deleted paths, so the planner marks
their parents for the directory pass.

**Refusal.** The design described a shared flag that any gap sets. The
code as committed is a little finer: it keeps the path of the first gap,
and a pass is incomplete when that gap is at or before the pass's last
candidate. The merge may already have pulled a gap that lies past the
current path, and such a gap explains nothing before it. Once a pass is
refused, every later one is too, since later candidates sort after the
gap. A refused pass drops its candidates. The refusal is reported once
per session. Deletions already made stand, as with rsync.
`--ignore-errors` deletes anyway.

**The final pass.** Candidates that are not ready stay with the planner.
These are ancestors of the current path, so in practice root-level
entries whose subtree is still being merged. They go into the final
pass, which runs after the transfers exactly as `--delete-after` does,
and is refused when either listing ended incomplete.

**Shared guards.** Protected paths keep their ancestors out of every
pass: the set of kept directories is shared by all passes of a run.
`--max-delete` counts across passes through the session's stored
deletion count, so a limit reached in one pass stops the next. Progress
events report the session's deletions so far, with a total only for the
final pass.

Option 1 lost because it left the flag in name only. Option 3 was never
a goal.

### 6. Clear irsync's own leftovers before removing a directory (2026-11-07)

The first full network-fault sweep showed a second problem beside the
one it was looking for. In the run `dsl-video-pull-2`:

- Iteration 3 failed and left three `.part` files.
- Later syncs picked up two of them and finished them.
- The third belonged to a file the source then deleted. It stayed, since
  the client's garbage collection only removes parts older than 7 days.
  `fileset check` flagged it in iterations 4 to 9.
- In iteration 10 the source removed the whole directory. irsync failed
  to delete it on the destination with `Directory not empty`, exit 23.

This does not need a bad network. Any interrupted sync, followed by the
source deleting that file's directory, should show it. irsync never
lists its own temporaries, so the delete pass could not see what kept
the directory.

We will have the delete pass, before it removes a directory, remove
irsync's own temporaries from it (`.irsync.<name>.part` and
`.irsync.<name>.tmp`), under two conditions:

- they are all the directory holds; and
- no running writer holds one of the `.part` files. Each is locked while
  it is written, so the pass tries the lock on every one before it
  removes any.

Otherwise they stay, and the directory is reported as not empty, as
before. The progress records of the removed parts go at the next garbage
collection. A leftover `.part` in a directory that stays is still kept
until the garbage collection removes it after 7 days.

The code is `clear_temporaries` in `crates/irsync-engine/src/delete.rs`.

### Later changes in the code

These came after the records above, and the old files did not hold them:

- Giving two of `--delete-before`, `--delete-during` and
  `--delete-after` is refused. Before, they combined silently and the
  first one won. rsync refuses the combination too ([#303](https://github.com/irsync-dev/irsync/pull/303)).
- A single-file copy turns deletion off on both sides. The rule is
  older; [#306](https://github.com/irsync-dev/irsync/pull/306) only wrote it once per side, as
  `SyncOptions::without_deletion` for the client and
  `RoleOpts::without_deletion` for the daemon.
- The deleter goes through the platform layer and runs on Windows
  ([#270](https://github.com/irsync-dev/irsync/pull/270), [#291](https://github.com/irsync-dev/irsync/pull/291)). On a destination that ignores case, a new
  name that differs only by case from one already there fails. The name
  already there, and everything below it, is kept from deletion in that
  run (`DeletePass::protect_tree`).

## Consequences

### What gets better

- `--delete-during` frees space as the run goes, in both directions.
- The guarantee is the same in all three timings: nothing is deleted
  that might merely have been unreadable.
- A push with `--delete` and filters works, and protects excluded paths.
- A directory the source removed goes away even after an interrupted
  sync left temporaries in it.

### What gets worse, or harder

- With `--delete-during`, a gap late in the listing leaves a half-done
  deletion: what came before the gap is gone, what comes after stays.
  With the other two timings a gap means nothing is deleted at all.
- Root-level entries are not deleted during the run. They wait for the
  final pass.
- irsync's timing differs from rsync's in two ways: `--delete` means
  after, not during, and `--delete-during` acts when the run leaves a
  directory, not when it enters it.
- The planner waits for each pass, so planning pauses while a directory's
  extras are removed.

### Risks

- A gap reported at the wrong place in the order would let a pass delete
  what was only unreadable. The walk's tests pin where a gap is emitted,
  and the end-to-end test checks that nothing after a gap is deleted.
- Removing temporaries could take a file a writer still needs. The lock
  check on every `.part` guards against it; a held lock leaves the whole
  directory alone.
- A user's own file named like a temporary, alone in a directory that the
  source removed, goes with it. irsync never lists or accepts such names,
  so it treats them as its own. The record of 2026-11-07 did not name
  this risk; it was read from `clear_temporaries` when this ADR was
  written.

### Open points

- [#398](https://github.com/irsync-dev/irsync/issues/398): `DeletePass::in_kept_tree` checks every protected tree for
  each delete candidate. It is fine for a handful of case clashes and
  may be slow for thousands. Open; measure first.
- Several sources with `--delete` can delete what an earlier source
  copied, because each source is its own session.
  `book/src/reference/limitations.md` records it.

## Impact

- **Users:** `--delete`, `--delete-before`, `--delete-during`,
  `--delete-after`, `--delete-excluded`, `--max-delete N`,
  `--ignore-errors` and `-n`. Exit code 25 when `--max-delete` stopped
  the deletions. A refused pass adds the error "deletions skipped: a file
  listing was incomplete (--ignore-errors deletes anyway)".
- **Wire protocol:** a listing frame can carry a `PathError` as a gap.
  The deletion mode, `delete_excluded`, `max_delete` and `ignore_errors`
  travel with the client's options, and `SessionDone` reports
  `max_delete_reached` and the deleted paths; see
  [ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md).
- **Stored state:** the session keeps a count of its deletions, so
  `--max-delete` holds across passes. A deleted file's index row is
  forgotten.
- **Security:** a peer cannot make the receiver delete outside the
  destination; see [ADR-0014](ADR-0014-receiver-write-containment.md).
- **Platforms:** the same on all. On a destination that ignores case,
  see [ADR-0010](ADR-0010-windows-port-and-platform-crate.md).
- **Dependencies:** None.
- **Performance:** None measured. `--delete-during` frees space earlier;
  no numbers were recorded.
- **Documentation:** "Deletions" and the flag tables in
  `book/src/reference/command-line.md`, the exit codes on the same page,
  and `book/src/reference/protocol.md`.

## Implementation

All of it is in place. The first passes landed on 2026-10-17, the
per-directory mode and the filter change on 2026-10-29, and the leftover
fix on 2026-11-07, each straight on `main` with no flag in front.

- The pass and its guards: `crates/irsync-engine/src/delete.rs`
  (`DeletePass`, `split_ready`, `clear_temporaries`).
- Gaps from the walk: `ScanEvent::Gap` in
  `crates/irsync-engine/src/scan.rs`.
- The planner's side: `delete_during` and `delete_before` in
  `crates/irsync-engine/src/session/receiver/planner.rs`.
- The receiver's side: `Done::DeleteDuring` in
  `crates/irsync-engine/src/session/receiver.rs`, and `run_deletes` in
  `crates/irsync-engine/src/session/receiver/delete.rs`.
- Temporary names: `crates/irsync-engine/src/fs/temp_name.rs`.

### How we know it works

- `crates/irsync/tests/delete.rs` runs the passes end to end. Among its
  tests: `delete_during_deletes_each_directory_as_the_merge_leaves_it`,
  `delete_during_stops_at_a_gap_in_the_source_listing` (with and without
  `--ignore-errors`), `delete_refused_when_listing_incomplete`,
  `max_delete_stops_and_exit_25` and
  `excluded_dst_files_are_protected_without_delete_excluded`.
- `delete_removes_a_directory_holding_only_leftover_parts` in the same
  file is the regression test for decision 6. It failed with
  `Directory not empty` before the fix. It runs a push and a pull with
  `--delete`.
- The unit tests in `crates/irsync-engine/src/delete.rs` cover
  `split_ready` and the temporaries, and
  `crates/irsync-engine/src/scan.rs` covers where a gap is emitted.
- The stress and network-fault harnesses sync with `--delete` and judge
  each round by manifest; see [ADR-0020](ADR-0020-stress-harness.md) and
  [ADR-0025](ADR-0025-network-fault-testing.md).

### When to revisit

- If users need rsync's exact `--delete-during` timing, or a bare
  `--delete` that deletes during the run.
- If [#398](https://github.com/irsync-dev/irsync/issues/398) measures a real cost.
- If leftover `.part` files in directories that stay turn out to bother
  users before the 7-day garbage collection takes them.

## References

- [ADR-0001](ADR-0001-sessions-that-outlive-connections.md): the first
  design this area comes from.
- [ADR-0005](ADR-0005-session-index-and-gc.md): the garbage collection of
  old partial files.
- [ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md): R38, the
  filters in `Hello`, which reversed R22.
- [ADR-0014](ADR-0014-receiver-write-containment.md): removal through
  directory handles that follow no links.
- [ADR-0025](ADR-0025-network-fault-testing.md): the sweep that found the
  leftover `.part` problem.
- `book/src/reference/command-line.md`: the flags, the "Deletions"
  section and the exit codes.
- [#293](https://github.com/irsync-dev/irsync/issues/293): the review of the whole codebase that [#303](https://github.com/irsync-dev/irsync/pull/303) and [#306](https://github.com/irsync-dev/irsync/pull/306)
  belong to.
- [#398](https://github.com/irsync-dev/irsync/issues/398): the open point on protected trees.

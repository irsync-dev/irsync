# fileset check across Unix and Windows

Issue: #408. Date: 2026-12-03.

## Why

`fileset check` refuses a manifest made on the other platform, so a copy
irsync made between Unix and Windows cannot be checked with the tool meant to
prove it exact. The book promises it can.

## Goal

`fileset check --manifest M TREE` works when `M` was made on the other
platform. It passes for an exact irsync copy in both directions, fails on a
real difference, and forgives exactly what irsync does not carry
(`book/src/reference/limitations.md`, "Between Unix and Windows"), no more.

Non-goals: `fileset update` across platforms (it keeps refusing; a manifest
must not mix entries of two systems). Anti-goal: fileset importing or copying
irsync code. The rules below are written again in fileset, on fileset's own
types; irsync's `family.rs` is only the reference for what they must say.

## Approaches

1. **Teach `compare::diff` about the other platform:** cut both times to
   100 ns and treat `/` and `\` as the same in a target. Small, but looser
   than irsync: a separator difference is forgiven in either direction.
2. **Translate the stored entry first, then compare as usual** (chosen):
   each stored entry becomes what irsync would have made of it on this
   system; `diff` stays as it is. Matches irsync exactly, one direction at a
   time.
3. **A `--cross-platform` flag:** dropped; the manifest records its
   platform, so `check` can tell by itself.

Chosen: 2, because it holds `check` to exactly what irsync carries.

## Design

`usable_here` goes. `check` and `list` accept a manifest of either
platform; `update` keeps the refusal (with its own wording, no "yet").

When the manifest's platform differs from the running one, `check`:

- **Translates each stored entry** (one function in fileset, e.g.
  `compare::as_on(manifest, running, &mut Entry)`):
  - *mtime*, when running on Windows: cut to steps of 100 ns and moved into
    the range NTFS holds, as irsync's receiver does. From Windows to Unix the
    stored time is already in 100 ns steps and is kept.
  - *symlink target*: relative as the manifest's platform reads it (Unix: not
    starting with `/`; Windows: not starting with `\`, `/` or a drive letter
    and `:`): Unix to Windows turns `/` into `\`, Windows to Unix turns `\`
    into `/`. Absolute targets are kept as they are.
- **Leaves out of the comparison** what is never carried: mode, uid, gid,
  nlink and xattrs, whatever the tier. `--require FIELD` still adds one back.
- **Special files recorded on Unix and checked on Windows** (FIFOs, sockets,
  character and block devices) that are not in the tree are not `DEL`. They
  get a line of their own, `NOP PATH kind=fifo` ("not possible on this
  system"), a `notpossible=N` count in the summary, and do not make the check
  fail. irsync skips them with a warning and the sync succeeds, so the check
  passes too.
- **Names Windows cannot hold and case-only clashes** stay `DEL`: irsync
  fails those entries, so the copy is incomplete and the check says so.

Same-platform checks do not change.

## Tests

- Unit tests for the translation (both directions, relative and absolute
  targets, times with nanoseconds, a time before 1601) and for the selection.
- One test per direction that writes a manifest marked as the other
  platform, with entries as irsync would have made them, and checks a tree
  that is an exact copy (passes) and one with a real difference (fails).
  Unix to Windows also covers a FIFO (`NOP`, passes) and a bad name (`DEL`,
  fails). These run where they can (the Windows direction in Windows CI).

## Docs

`book/src/fileset/verify-irsync.md` and the limitations page: `check` works
across platforms, what it leaves out, and the `NOP` line.

## Left to the builder

How a test marks a manifest as the other platform; the exact wording of the
`update` refusal; where `NOP` lines sit in the output order.

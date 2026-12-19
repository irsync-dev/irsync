# ADR-0053: Add `--modify-window` with rsync's meaning

- **Status:** Accepted
- **Date:** 2026-12-19
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-cli`, `irsync-engine`, `irsync-proto`, `area:client`, `area:protocol`
- **Issues:** [#891](https://github.com/irsync-dev/irsync/issues/891)
- **Pull requests:** [#907](https://github.com/irsync-dev/irsync/pull/907)
- **Supersedes:** none

## Summary

irsync takes rsync's `--modify-window=NUM` (`-@ NUM`): two modification
times count as the same when their whole seconds differ by no more than
`NUM`. It is a tolerance on whole seconds, as in rsync, not a rounding of
both times to a step. The receiver applies it, whichever side that is.

## Context

- [ADR-0052](ADR-0052-whole-second-volumes.md) made the receiver notice a
  volume that keeps whole seconds, from its root folder's own times. Some
  volumes still slip through: network shares, whose server may round
  times; a session root on a mount below the export root; steps coarser
  than a second (FAT, 2 seconds). On those, every run sets every time
  again, and the user had no way to stop it
  ([#891](https://github.com/irsync-dev/irsync/issues/891)).
- rsync's answer is `--modify-window=NUM`: timestamps are equal if they
  differ by no more than `NUM` seconds. rsync compares whole seconds;
  with `0`, its default, it ignores the part of a second, and a negative
  value makes it compare nanoseconds too. With `-u`, a destination file
  counts as newer only when it is newer by more than the window.
- irsync compares times in one place, `Families::same_mtime` and
  `Families::later_mtime` (`crates/irsync-engine/src/session/family.rs`),
  at the session's grain: 1 ns between Unix sides, 100 ns with Windows,
  1 s on a whole-second volume.

### Requirements

- Must: `--modify-window=1` stops the repeated time updates on a volume
  that keeps 1-second or 2-second steps (as rsync's does on FAT).
- Must: without the flag, nothing changes.
- Should: an rsync user's command line works as they expect.

### Out of scope

- Changing irsync's default. irsync compares as finely as both sides keep
  times; rsync's `0` ignores parts of a second. That stays.

## Options considered

### Option 1: A tolerance on whole seconds, as rsync

Same when `|a.sec - b.sec| <= NUM`; later when `a.sec - b.sec > NUM`.

- **Good:** what rsync users know and what its manual tells them to use
  for FAT. One comparison, no rounding rules per file system.
- **Bad:** with `NUM > 0` the parts of a second are not looked at, so two
  times 1.9 s apart can count as the same with `NUM = 1`.

### Option 2: Round both times to a step of `NUM` seconds

- **Good:** fits the grain irsync already has.
- **Bad:** two times either side of a step boundary differ however close
  they are; and it means something else than rsync's flag of the same
  name.

### Option 3: Do nothing

- **Bad:** a user with a volume irsync cannot see through has no fix.

## Decision

We will add `--modify-window NUM` and `-@ NUM` with rsync's meaning
(option 1). `0`, the default, leaves the comparison as it was; a
negative `NUM` (rsync's `-1`, nanoseconds) is taken as `0`, which
already compares nanoseconds. The client sends it in
`SyncRequest.modify_window`; a receiving daemon honours it, a sending one
ignores it, as for the other receiver-side options. It is part of the
session key when set, so a run with another window does not resume a
stored session.

## Consequences

### What gets better

- Network shares and FAT on Linux and macOS can be synced without the
  times being set again on every run.

### What gets worse, or harder

- One more flag, and one more protocol field.

### Risks

- A large window hides real changes that keep the size. That is what
  the user asked for; `-c` still compares content.

## Impact

- **Users:** new flag `--modify-window NUM` (`-@ NUM`).
- **Wire protocol:** new field `modify_window = 30` in `SyncRequest`. An
  older daemon ignores it, and compares as before.
- **Stored state:** a session key includes the window when it is set.
- **Security:** none.
- **Platforms:** the same on all.
- **Dependencies:** none.
- **Performance:** none.
- **Documentation:** `book/src/reference/command-line.md`,
  `protocol.md`, `limitations.md`; the man page `irsync(1)` and the
  Windows text pages.

## Implementation

- `SyncArgs::modify_window` in `crates/irsync-cli/src/cli.rs`;
  `SyncOptions::modify_window`; `SyncRequest.modify_window`.
- `Families::with_modify_window`, applied where the client and the
  daemon settle their families; `same_mtime` and `later_mtime` use it.

### How we will know it works

- Unit tests of the rule in `family.rs`, of the parsing in
  `crates/irsync/tests/cli.rs`, and a push and a pull in
  `crates/irsync/tests/push_options.rs`.

### When to revisit

- If users ask for a window below a second.

## References

- [#891](https://github.com/irsync-dev/irsync/issues/891), and
  [#873](https://github.com/irsync-dev/irsync/issues/873) before it.
- rsync(1), `--modify-window`.

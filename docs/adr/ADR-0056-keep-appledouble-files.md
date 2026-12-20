# ADR-0056: Keep macOS's `._NAME` files when deleting

- **Status:** Accepted
- **Date:** 2026-12-20
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-platform`, `irsync-engine`, `irsync-cli`, `irsync-proto`, `area:platform`, `area:protocol`
- **Issues:** [#938](https://github.com/irsync-dev/irsync/issues/938)
- **Pull requests:** [#948](https://github.com/irsync-dev/irsync/pull/948)
- **Supersedes:** none

## Summary

On FAT32 and exFAT, macOS keeps the extended attributes of `NAME` in a
second file, `._NAME` (the AppleDouble format). When a Mac receives onto such a
volume, deletion now leaves `._NAME` alone while `NAME` is there. A new
flag, `--delete-system-files`, deletes them as before.

## Context

- The source does not have these files, so `--delete` removed them. The
  attributes of files that were still there were lost.
- macOS makes the ones of folders again, so a second run with nothing to do
  still deleted some: about one run per folder level until it was quiet
  ([ADR-0054](ADR-0054-fat-volumes-on-unix.md)).

### Requirements

- Must: `--delete` keeps `._NAME` while `NAME` is there, in every deletion mode
  and on a dry run.
- Must: `._NAME` goes when `NAME` is gone, so that no strays collect and an
  extraneous folder can be removed.
- Must: a flag brings the old behaviour back.
- Must: nothing changes on other volumes or systems.

### Out of scope

- `._NAME` files on a stick that Linux or Windows receives onto. There they
  are files like any other.
- Other volumes where macOS does the same, such as some network shares.
- Other files a system makes, such as `.DS_Store`. They are not tied to one
  file, and `--exclude` protects them.

## Options considered

### Option 1: Keep `._NAME` while `NAME` is at the destination

- **Good:** no attribute of a file that stays is lost, and no stray stays.
- **Bad:** deletion has to know whether `NAME` goes first, though
  `._NAME` usually sorts before it.

### Option 2: Never delete `._*` there

- **Good:** simple, a rule on the name alone.
- **Bad:** strays stay for good, and keep their extraneous folder from
  being removed.

### Option 3: Leave `._*` out of the walk on such volumes

- **Good:** they never show up anywhere.
- **Bad:** a `._NAME` the source does have would no longer be synced or
  compared, and Option 2's strays stay too.

## Decision

Option 1. `Volume::side_files` says that the system keeps such files on the
volume. `DeletePass` handles a `._NAME` after the other names of its folder
and keeps it if `NAME` is still there. With `--delete-during` it waits until
the run has passed `NAME`.

- A `._NAME` the source has too is not extraneous. It is synced like any
  other file, as before.
- `._.` at the top of the tree holds the attributes of a volume's top folder and
  always stays.
- `--delete-system-files` implies `--delete`, as `--delete-excluded`
  does. A push sends it to the daemon, which has the volume.

## Consequences

### What gets better

- Attributes survive a sync with `--delete`, and a second run with nothing to do
  deletes nothing.

### What gets worse, or harder

- A user's own file named `._NAME` next to `NAME` is kept there too. macOS
  treats such a file as its own as well.

### Risks

- A `._NAME` the source once had and then removed stays at the destination
  while `NAME` does. Nothing tells it from one macOS made.

## Impact

- **Users:** one new flag.
- **Wire protocol:** `SyncRequest.delete_system_files` (31).
- **Stored state:** the flag is part of the session key, only when set.
- **Security, dependencies:** none.
- **Performance:** one `stat` per extraneous `._NAME`, on such a volume only.

### How we will know it works

- Unit tests in `delete.rs`, on every system.
- `crates/irsync/tests/volumes.rs` on macOS, on real FAT32 and exFAT volumes.

### When to revisit

- A report of lost attributes on another kind of volume.

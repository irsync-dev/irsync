# ADR-0054: Round times on FAT32 and exFAT as each system does

- **Status:** Accepted
- **Date:** 2026-12-19
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-platform`, `irsync-engine`, `area:platform`, `area:protocol`
- **Issues:** [#892](https://github.com/irsync-dev/irsync/issues/892)
- **Pull requests:** [#901](https://github.com/irsync-dev/irsync/pull/901)
- **Supersedes:** none

## Summary

On Linux, macOS and FreeBSD, the receiver asks the system for the file
system's type when a session starts. On FAT32 and exFAT it rounds the
sender's times the way that system's driver stores them, leaves modes and
owners alone, and makes a hard link as a copy. Times go from 1980 to 2099
on Unix, as macOS garbles later ones. `Volume` now says which
rounding applies, in place of two yes/no flags.

## Context

- A second run to a FAT32 or exFAT volume on Linux set every odd-second
  time again (FAT32), or every time finer than 10 ms (exFAT). Both also
  set the permissions again on each run, as the volume holds none. With `-H`,
  a hard-linked file's second name never arrived: `hard link: Operation
  not permitted`.
- [ADR-0052](ADR-0052-whole-second-volumes.md) left FAT on Unix out of
  scope. Its check takes a FAT32 volume for a whole-second one.
- Windows already handled both file systems, with one rule: 2-second steps,
  rounded up, from 1980 to 2107 (`Volume::fat_times`,
  [ADR-0010](ADR-0010-windows-port-and-platform-crate.md), decision 8).
- The systems do not agree. Measured on mounted images, also after a
  remount:

| System | FAT32 | exFAT |
| --- | --- | --- |
| Windows | 2 s, up | 2 s, up |
| Linux 7.0 | 2 s, down | 10 ms, down |
| macOS 26 | 2 s, down | 10 ms, down |

- macOS 26 stores times from 2100 on wrongly: on FAT32 2107 comes back as
  1980. It makes symlinks on both, where Linux and Windows refuse them.

### Requirements

- Must: a second run with `-a` to such a volume finds nothing to do.
- Must: with `-H`, every file arrives.
- Must: nothing changes on other volumes, or on Windows.
- Should: no new flag.

### Out of scope

- FAT through a FUSE driver (`exfat-fuse`): the system says `fuse`, not
  what is behind it.
- A volume that moves between Windows and another system: the two round
  differently, so the first sync after a move can set times again.
  `--modify-window=2` prevents that.
- FAT32 keeps local time, so a change of time zone or daylight saving
  time can shift its times by an hour (ADR-0010, decision 8).

## Options considered

### Option 1: Know the file system by its type, with a rule per system

- **Good:** exact, no guess, one `fstatfs`, no writes.
- **Bad:** the rules are the drivers', so they have to be measured, and a
  driver could change.

### Option 2: Compare with a tolerance of 2 seconds

What `--modify-window=2` does ([ADR-0053](ADR-0053-modify-window-as-rsync.md)),
but by default on these volumes.

- **Good:** one rule for every system, and a volume that moves between
  systems stays quiet.
- **Bad:** a real change of up to 2 seconds with the same size is missed,
  on exFAT on Linux too, which keeps such a change.

### Option 3: Write a file and read its time back

- **Good:** follows whatever the driver does.
- **Bad:** writes into the user's tree on every session, which ADR-0052
  already turned down.

## Decision

Option 1. `Volume::times` is one of `Fine`, `Seconds`, `FatUp`,
`FatDown` and `FatHundredths`, and `kept_time` in
`crates/irsync-engine/src/session/family.rs` holds the rounding for all.
The type is looked at before ADR-0052's guess. `Volume::no_links` is now set
on Unix too, and the new `Volume::no_perms` turns `-p`, `-o` and `-g`
off on the receiver, as Windows always does.

## Consequences

### What gets better

- Repeat syncs to USB sticks and SD cards do nothing when nothing changed.
- `-H` delivers every file there.
- On macOS, files arrive on such a volume at all. Before, each failed with
  `was replaced while it was written`: macOS gives an empty file there a
  stand-in inode number, and the real one at its first write. The check
  before the rename now asks the open file for its number at that moment.
- On Linux a symlink fails with words that say why, as on Windows.

### What gets worse, or harder

- The read-only bit, the one permission FAT32 and exFAT hold, is not set
  from the source's mode.

### Risks

- A driver that changes its rounding brings the repeated syncs back, with no
  other harm. CI runs the tests on real volumes on Linux and macOS.

## Impact

- **Users:** no new flag. The book's "Known limitations" says what such a
  volume keeps.
- **Wire protocol, stored state, security, dependencies:** none.
- **Performance:** one `fstatfs` per session.

### How we will know it works

- `crates/irsync/tests/volumes.rs`, until now for Windows only, runs on
  every system on the volumes named by `IRSYNC_TEST_FAT32` and
  `IRSYNC_TEST_EXFAT`. CI makes them on Linux and macOS.
- Unit tests in `family.rs` for each rounding.

### When to revisit

- A report of repeated syncs to FAT through a FUSE driver, or of trouble
  with a stick shared with Windows that `--modify-window` does not solve.

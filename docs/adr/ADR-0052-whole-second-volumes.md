# ADR-0052: Tell a whole-second volume from the destination folder's own times

- **Status:** Accepted
- **Date:** 2026-12-19
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-platform`, `irsync-engine`, `area:platform`, `area:protocol`
- **Issues:** [#873](https://github.com/irsync-dev/irsync/issues/873)
- **Pull requests:** [#888](https://github.com/irsync-dev/irsync/pull/888)
- **Supersedes:** none

## Summary

On Linux, macOS and FreeBSD, the receiver looks at its root folder's
change time and modification time when a session starts. If neither has
a part of a second, it takes the volume to keep whole seconds only, takes
in the sender's times without their part of a second, and compares times
to the second. Nothing is written to find this out.

## Context

- Some file systems keep a file's time only to the whole second: ext4
  made with 128-byte inodes (the inode has no room for the extra time
  field), ext3, HFS+. Setting a time of `…:123456789` there leaves
  `…:0`.
- Between two Unix sides, irsync compares mtimes to the nanosecond
  (`Families::mtime_grain` in `crates/irsync-engine/src/session/family.rs`).
  So every run after the first sees every file's time as changed, and
  updates it again ([#873](https://github.com/irsync-dev/irsync/issues/873)).
- Windows already has the same problem with FAT32 and exFAT, which keep
  steps of 2 seconds. There, `check_root` reads the file system's name,
  sets `Volume::fat_times`, and `Families::mtime_in` rounds a peer's
  time the way the volume will store it. On Unix, `check_root` returned
  `Volume::default()` and looked at nothing.
- No call on Linux or macOS says how finely a volume keeps times. The
  file system's type (`statfs`) says ext4, not the inode size; the inode
  size is in the superblock, which only root can read.
- rsync compares times to the second unless both sides keep nanoseconds,
  and has `--modify-window` for the rest.

### Requirements

- Must: a second run to a whole-second volume finds nothing to do.
- Must: nothing changes on a volume that keeps finer times, which is
  almost every volume.
- Must: no writes into the user's tree to find out, and none on a dry run.
- Should: no new flag for the user to know about.

### Out of scope

- `--modify-window`, for a volume a check cannot see through (some
  network file systems). It can come later as an issue of its own.
- FAT on Linux and macOS (2-second steps). It would fit the same place,
  with a grain of 2 seconds, but nobody has asked.

## Options considered

### Option 1: Read the root folder's own times

Stat the root once. Only the kernel sets a change time, from a clock that
is almost never on a whole second. If the change time and the modification
time both have no part of a second, the volume keeps whole seconds.

- **Good:** one `stat`, no writes, works on a daemon's export folder and
  on a dry run.
- **Bad:** a guess. On a volume with finer times, a change time on a whole
  second comes about once in a billion. That session then compares to the
  second, which is what rsync does by default.
- **Cost to build:** small: `irsync-platform` (`check_root`,
  `Volume`) and `Families` in `irsync-engine`.
- **Cost to reverse:** small; nothing is stored.

### Option 2: Write a test file and read its time back

Create a scratch file in the root, set a time with nanoseconds, read it
back, delete it.

- **Good:** exact.
- **Bad:** writes into the user's destination on every session, leaves a
  file behind if irsync is killed at that moment, and cannot run on a dry
  run or a read-only tree.
- **Cost to build:** small, plus the clean-up.
- **Cost to reverse:** small.

### Option 3: Do nothing; add `--modify-window`

- **Good:** rsync users know it.
- **Bad:** the user has to know the volume is the cause, and every run
  is wrong until they find out.

## Decision

We will read the root folder's own times (option 1), on the receiver,
on every Unix system. A whole-second volume sets `Volume::whole_seconds`.
With it, `Families::mtime_in` drops the part of a second from the
sender's times, as the kernel will, and `Families::mtime_grain` is one
second. Option 2 lost because it writes into the user's tree; option 3
because it leaves the default broken.

## Consequences

### What gets better

- Syncs to old ext4, ext3 and HFS+ volumes stop re-sending times on every
  run.

### What gets worse, or harder

- `check_root` on Unix now opens the root and stats it. A root it cannot
  open or stat counts as keeping finer times, so nothing that worked
  before is refused.

### Risks

- A wrong guess on a fine volume (about once in a billion sessions):
  that session misses a change of less than a second in a file's time
  alone. The log says `this side's volume keeps times in whole seconds`
  at the start of such a session.
- A session root on another volume than the export root it is checked
  from (a mount below the export): the check reads the export root, as
  on Windows.

## Impact

- **Users:** no new flag. The book's "Known limitations" says what happens.
- **Wire protocol:** none.
- **Stored state:** none.
- **Security:** none; one more `stat` of a folder irsync opens anyway.
- **Platforms:** Unix only. Windows keeps its own check by file system
  name (`fat_times`).
- **Dependencies:** none.
- **Performance:** one `stat` per session.
- **Documentation:** `book/src/reference/limitations.md`, and so the
  man page `irsync(1)` and the Windows text pages.

## Implementation

- `keeps_whole_seconds` and `Volume::whole_seconds` in
  `crates/irsync-platform/src/lib.rs`; `check_root` and
  `check_root_dir` in `crates/irsync-platform/src/unix.rs`.
- `Families::mtime_in` and `Families::mtime_grain` in
  `crates/irsync-engine/src/session/family.rs`.

### How we will know it works

- Unit tests in `family.rs`: the rounding, the grain, and that a time
  set and read back matches the next run.
- Tests in `crates/irsync-platform/src/dir_tests.rs`: the rule on both
  times, and that the temporary folder on each CI system keeps finer
  times.
- By hand: an ext4 image made with `mkfs.ext4 -I 128`, mounted, synced
  to twice; the second run transfers nothing.

### When to revisit

- A report of a volume the check misses, or of needless syncs on a
  volume that keeps finer times. Then `--modify-window`, or option 2 as
  a fallback.

## References

- [#873](https://github.com/irsync-dev/irsync/issues/873): the report.
- [ADR-0010](ADR-0010-windows-port-and-platform-crate.md): the platform
  crate, where the check lives.

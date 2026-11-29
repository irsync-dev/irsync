# Fewer opens per file on the receiving side

Issue: #381. Date: 2026-11-29.

## Why

On a one-CPU server (aragorn), a push of 63,000 small files keeps the CPU
busy, and the daemon then drops packets and holds the client up (about
1m30s of waiting in a 3-minute push). `perf` puts about 15% of all CPU in
the safe path walk (`crates/irsync/src/fs/safe.rs`). `strace` counted
112,000 `openat` and 112,000 `close` calls in 20 s for about 2,100 finished
files: about 53 opens per file.

The walk exists for a good reason: a path from the other side is opened one
directory at a time from a root this side trusts, never following a symlink,
so a directory swapped for a symlink can't lead a write out of the export.
Every `Beneath` operation (`parent`, `lstat`, `open`, `unlink`,
`rename_to`) and every `open_parent_beneath` and `lstat_beneath` call
repeats that walk from the root. A file's life on the receiver (make the
part file's parent, open the part file, check it, set mode, owner and times,
rename it into place) does it many times over.

## Goals

- Far fewer `openat`/`close` calls per received file, measured on aragorn
  with `strace -c` and timed with the same push as in #375.
- The same protection as today: no symlink below the root is followed, and
  nothing leads outside the root.

## Non-goals

- Index writes (SQLite, ~9%), allocation and page faults (~12%), QUIC
  (~8%). Later, each on its own.
- The sending side's walk. It reads, and the listing already uses
  `DirStack`.
- macOS, FreeBSD and Windows get B only, not A.

## Anti-goals

- Weakening the symlink protection to save calls, for example by keeping
  directories open across files (approach C below).

## Approaches

- **A. Let the kernel walk (Linux).** `openat2` with
  `RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS | RESOLVE_NO_MAGICLINKS` opens
  `root/dir` in one call with the same guarantee: any symlink on the way, or
  any step outside the root, fails. N+1 opens become 2 (the root, then the
  directory).
- **B. Walk once per file.** A file's operations on the receiver use one
  parent directory, opened once when the file's work starts, instead of
  walking again for each step. Works on every system.
- **C. Keep directories open across files** (a per-session cache). Saves the
  most, but a directory moved elsewhere while cached keeps taking writes
  through its handle, possibly outside the export. Rejected.

The user picked A and B.

## Design

**A.** On Linux, `open_dir_beneath` (and `create_dir_all_beneath`'s
look-ups of existing directories) opens the root as today with
`Dir::open_root`, then the rest with one `openat2` call through nix 0.32's
`nix::fcntl::openat2` (`OFlag::O_DIRECTORY | O_RDONLY | O_CLOEXEC`, the
three resolve flags). An empty `dir` stays the root itself. The errors
keep their meaning: `ELOOP` (a symlink on the way) and `EXDEV` (outside
the root) become today's "a path component is a symlink or not a directory"
refusal, and `ENOENT` and `ENOTDIR` stay as they are, so callers that
create missing directories behave the same. If `openat2` isn't there
(`ENOSYS`: kernels before 5.6, or a seccomp filter that blocks it, which
some container runtimes have, with `EPERM`), the process falls back to
today's walk for good. It checks once, remembers the answer in a static, and
logs it at debug level. Other systems keep today's walk.

**B.** The receiver works on a file through one value that holds the parent
directory, opened (by the walk) when the file's work starts, and the
file's name in it. One for the destination and one for its part file, which
lives under the part root. The part file's create, open, size check, the
metadata calls (`fs::meta` already has `Target::At(dir, name)`), the final
`lstat` and the rename into place all go through those two directories. A
later file opens its own. `Beneath` itself stays for code that does one
thing to a path.

**What B changes about the protection.** Today each step walks again, so a
directory swapped for a symlink between two steps of one file makes the
later step fail. With B, the later steps go on in the directory opened at the
start. That directory was reached without following any symlink and was
inside the root then. Someone who moves it elsewhere during that file's
transfer could have that one file finished there. Moving a directory needs
write access to both places, so they could have written the file there
themselves. The window is one file's life, typically under a second, not a
whole session as with C. The book's threat model
(`book/src/explanation/threat-model.md`) should say so in a sentence.

## Measuring

Before and after, on aragorn (1 vCPU) with the limits at 16 MiB:
`strace -c -f -p <daemon>` for 20 s during the push of `~/tmp/xxx/usr`,
and the push's wall time and `waiting peer` from `-vv`. Expected: opens
per finished file from ~53 to under 10.

## Left to the builder

- The names and where the per-file value lives (likely next to
  `part_file::Verified` and the receiver's `file_io`).
- Tests: on Linux, `openat2` refuses a symlinked component and a
  `..`-free path that leaves the root through a symlink, the same cases
  `open_dir_beneath_refuses_symlinked_components` covers for the walk; the
  fallback path is forced in a test (a test hook that says "no openat2"). A
  test that swaps a directory for a symlink between a file's steps now
  expects the file to land in the original directory, not an error; any
  existing test that expects the error changes, with a note.
- Whether the sender's `open_regular_beneath` also uses A (cheap, same
  function).

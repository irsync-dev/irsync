# ADR-0036: Run filegen and fileset on Windows, and check manifests across Unix and Windows

- **Status:** Accepted
- **Date:** 2026-11-22
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `fileset`, `filegen`, `area:fileset`, `area:platform`, `os:windows`
- **Issues:** [#408](https://github.com/irsync-dev/irsync/issues/408), [#484](https://github.com/irsync-dev/irsync/issues/484), [#494](https://github.com/irsync-dev/irsync/issues/494), [#311](https://github.com/irsync-dev/irsync/issues/311), [#293](https://github.com/irsync-dev/irsync/issues/293), [#174](https://github.com/irsync-dev/irsync/issues/174), [#344](https://github.com/irsync-dev/irsync/issues/344), [#399](https://github.com/irsync-dev/irsync/issues/399), [#400](https://github.com/irsync-dev/irsync/issues/400), [#551](https://github.com/irsync-dev/irsync/issues/551), [#549](https://github.com/irsync-dev/irsync/issues/549)
- **Pull requests:** [#259](https://github.com/irsync-dev/irsync/pull/259), [#260](https://github.com/irsync-dev/irsync/pull/260), [#262](https://github.com/irsync-dev/irsync/pull/262), [#265](https://github.com/irsync-dev/irsync/pull/265), [#267](https://github.com/irsync-dev/irsync/pull/267), [#296](https://github.com/irsync-dev/irsync/pull/296), [#487](https://github.com/irsync-dev/irsync/pull/487), [#488](https://github.com/irsync-dev/irsync/pull/488), [#563](https://github.com/irsync-dev/irsync/pull/563)
- **Supersedes:** none

This record was written after the fact, on 2026-12-10. It is built from two
design specs (`docs/superpowers/specs/2026-11-22-windows-tooling-design.md`
and `docs/superpowers/specs/2026-12-03-fileset-cross-platform-check-design.md`)
and from the Windows rulings in the two tools' decision files
(`docs/FILESET_DECISIONS.md`, rulings 44 to 49 and 52 to 54, and
`docs/FILEGEN_DECISIONS.md`, rulings 51 to 60). Those files no longer
exist. It covers how the two test tools came to run on Windows, and how
`fileset check` came to read a manifest made on the other family of
systems. The old ruling numbers are kept so that citations can be traced.

## Summary

`filegen` and `fileset` run on Windows. Each keeps its system calls in a
platform module of its own, stores names as WTF-8 with `/` between
components, and follows no reparse point. A fileset manifest and a filegen
state record the platform that made them. Since 2026-12-04 `fileset check`
reads a manifest of the other family: it first turns each stored entry into
what `irsync` would have made of it here, then compares as usual, so the
check forgives exactly what `irsync` does not carry and no more.

## Context

On 2026-11-22 nothing in the repository built on Windows. The maintainer's
goals for the whole Windows effort were:

- **Windows to Windows:** a copy as detailed as the current user's
  permissions allow.
- **Unix to Windows and back:** usable, carrying as much as maps sensibly.
  The copy is lossy, and the book says what is lost.

The effort was split into five steps, each with its own design and pull
requests:

1. **Tooling:** `filegen` and `fileset` run on Windows. The tests of every
   later step need them. This ADR.
2. **Port:** `irsync` builds and passes its tests on Windows
   ([ADR-0010](ADR-0010-windows-port-and-platform-crate.md)).
3. **Cross-platform mapping:** what a Unix to Windows sync does with mode
   bits, names, symlinks and special files (ADR-0010), and how `fileset`
   checks a tree against a manifest from the other family (this ADR).
4. **NTFS fidelity:** security descriptors, attributes, creation time,
   alternate data streams and junctions, Windows to Windows. Not done.
5. **Operations:** Windows service, onboarding over ssh, release files.

At the start, `filegen` and `fileset` called `nix`, `libc` and
`std::os::unix` directly in 19 source files, with almost no `cfg` gates,
and both stored file names as raw bytes. About 70 lines touched a Unix API
in `filegen` and about 30 in `fileset`.

The second half of this ADR came from use. The first real sync between
Linux and Windows, done for
[#400](https://github.com/irsync-dev/irsync/issues/400),
could not be checked with `fileset`:
a manifest made on one family refused to open on the other. Each direct copy
had to be checked with a hand-written listing instead. `fileset` worked
only on round trips, where manifest and tree are on the same system again.
The book promised more than that.
[#408](https://github.com/irsync-dev/irsync/issues/408) asked for the check.

### Requirements

From the tooling design of 2026-11-22:

- Must: `filegen`, `fileset` and `irsync-glob` build and pass their tests
  on `x86_64-pc-windows-msvc` and `aarch64-pc-windows-msvc`, on NTFS, on
  Windows 10, Windows 11 and the matching Server versions.
- Must: behaviour on Linux, macOS and FreeBSD does not change. The same
  seed gives the same `filegen` run as before.
- Must: on Windows the tools cover what the two worlds share: files,
  directories, content, sizes, mtime, hard links, sparse files, and
  symlinks where the user may create them.
- Must: the manifest, state and log formats record the platform, so that
  later steps add to them without a format break.
- Must: every guarantee `fileset` gives about a manifest that came with
  someone else's tree holds on Windows too.
- Must: CI builds and tests the three crates on both Windows architectures.
- Must not (anti-goal): share code between `filegen`, `fileset` and
  `irsync`. `fileset` checks `irsync` with code that shares nothing with
  it, and `filegen` shares no code with either. A shared platform crate
  would let one bug hide from the tool meant to find it.
- Must not (anti-goal): guess at names. Bytes that are not a valid stored
  name are an error, never repaired or replaced.
- Must not (anti-goal): follow links. Nothing on Windows opens, walks or
  hashes through a reparse point of any kind.

From the cross-platform check design of 2026-12-03
([#408](https://github.com/irsync-dev/irsync/issues/408)):

- Must: `fileset check --manifest M TREE` works when `M` was made on the
  other family. It passes for an exact `irsync` copy in both directions and
  fails on a real difference.
- Must: it forgives exactly what `irsync` does not carry
  (`book/src/reference/limitations.md`, "Between Unix and Windows"), no
  more.
- Must not (anti-goal): import or copy `irsync` code into `fileset`.

Constraints that shaped the work:

- **`unsafe`:** use a wrapper crate where one does the job. Where none
  does, call Win32 through `windows-sys` inside the tool's
  `platform/windows.rs`, with the `// SAFETY:` comment clippy requires.
- **Miri** cannot make system calls and its job runs on Linux, so those
  blocks are covered by their tests only.
- **Supply chain:** each new dependency is recorded and vetted by
  `cargo deny`, and a release less than a week old is not taken
  ([ADR-0030](ADR-0030-dependencies-and-pinned-tools.md)).
- **The checks live in the CI script,** not in the workflow.
- **Path length:** the MSVC linker fails on a path over 260 characters, so
  the checkout and the build directory are kept short in CI.
- **Line endings:** the repository had no `.gitattributes`, and Git for
  Windows checks text files out with CRLF by default. bash refuses a
  `tools/ci.sh` with CRLF endings, and a test that compares a file byte for
  byte can fail.

### Out of scope

- `irsync` itself on Windows, its platform crate and the rules of a mixed
  session: [ADR-0010](ADR-0010-windows-port-and-platform-crate.md).
- What a manifest is, the verbs, what `check` reports and the built-in
  excludes: [ADR-0016](ADR-0016-fileset-manifest-and-verbs.md). The Windows
  list of built-in excludes (`System Volume Information` and
  `$RECYCLE.BIN`, was ruling 51 in `FILESET_DECISIONS.md`) and the fix that
  made `check`'s second pass stat a path with the walk's own call (was
  ruling 50) came out of the same Windows work but were not among this
  ADR's sources; a line on each is under "Bugs found and their fixes".
- The walk, hashing and the three stores:
  [ADR-0017](ADR-0017-fileset-walk-hash-and-stores.md).
- filegen's seeded model and its volume limits:
  [ADR-0018](ADR-0018-filegen-seeded-workload-model.md). Its config, log,
  state and signals on Unix:
  [ADR-0019](ADR-0019-filegen-config-log-and-resume.md).
- The stress harnesses on Windows:
  [ADR-0020](ADR-0020-stress-harness.md). Their port is
  [#549](https://github.com/irsync-dev/irsync/issues/549).
- The vetting of the new Windows-only crates:
  [ADR-0030](ADR-0030-dependencies-and-pinned-tools.md).
- Non-goals of the tooling step, as written on 2026-11-22:
  - NTFS-specific metadata in either tool: security descriptors, the
    read-only and other attributes, creation time, alternate data streams.
    Junctions and other reparse points are recognised and never followed,
    but not generated and not recorded beyond their kind. That is step 4.
  - ReFS, FAT and exFAT, network shares, and the folders a virtual machine
    shares with its host. For `filegen` this changed on 2026-12-04; see
    "Hard links are a capability" below.
  - The GNU toolchain (`*-pc-windows-gnu`) and 32-bit Windows.
  - A polite stop of `filegen` from another process on Windows. The
    stress harness got one later; see "Ctrl-C on Windows" below.
- Non-goal of the cross-platform check: `fileset update` across families.

## Options considered

### Where the platform code lives (2026-11-22)

#### Option 1: A platform module in each tool

All platform code sits behind one small interface per crate: plain
functions, one implementation per build.

- **Good:** the scattered Unix calls shrink to one file per platform. That
  interface is where step 4 adds the NTFS operations.
- **Bad:** a refactor of working Unix code, guarded only by the tests that
  existed.
- **Cost to build:** two pull requests that only move code, one per tool.
- **Cost to reverse:** Not recorded at the time.

#### Option 2: `cfg` gates at each call site

- **Good:** a smaller diff.
- **Bad:** platform logic stays scattered through operation code, and every
  later addition repeats the scatter.
- **Cost to build / to reverse:** Not recorded at the time.

#### Option 3: One platform crate for all three programs

- **Bad:** ruled out by the first anti-goal: shared code would let one bug
  hide from the tool meant to find it.

Option 1 was chosen.

### How to check across the families (2026-12-03, [#408](https://github.com/irsync-dev/irsync/issues/408))

#### Option 1: Teach `compare::diff` about the other platform

Cut both times to 100 ns and treat `/` and `\` as the same in a symlink
target.

- **Good:** small.
- **Bad:** looser than `irsync`: a separator difference is forgiven in
  either direction.

#### Option 2: Translate the stored entry first, then compare as usual

Each stored entry becomes what `irsync` would have made of it on this
system; `diff` stays as it is.

- **Good:** matches `irsync` exactly, one direction at a time.
- **Bad:** the rules are written a second time, in `fileset`.

#### Option 3: A `--cross-platform` flag

- **Bad:** dropped. The manifest records its platform, so `check` can tell
  by itself.

Option 2 was chosen, because it holds `check` to exactly what `irsync`
carries. Costs to build and to reverse were not recorded at the time.

### Smaller choices

- **A schema bump for the `platform` key** lost against a new meta key
  with `SCHEMA_VERSION` left at 1; see "Each manifest records its
  platform".
- **`OsStr::as_encoded_bytes` for names** lost against WTF-8; see "Names".
- **A Windows special case for `rename_over`** lost against one rule for
  every platform; see "`rename_over` takes regular files only".

## Decision

We will run `filegen` and `fileset` on Windows through a platform module
in each tool, with nothing shared between them or with `irsync`; and we
will let `fileset check` read a manifest of the other family by translating
each stored entry to what `irsync` makes of it. The parts follow in the
order they were decided.

### A platform module in each tool (2026-11-22)

Was ruling 51 in `FILEGEN_DECISIONS.md`; the same design holds for
`fileset`.

- Every call into the operating system is in the tool's own
  `src/platform/`: `unix.rs` and `windows.rs`, with the interface in
  `src/platform.rs` next to the folder. The design and the first pull
  requests had the interface in `platform/mod.rs`;
  [#563](https://github.com/irsync-dev/irsync/pull/563) moved it when
  the repository gave up `mod.rs` files
  ([#344](https://github.com/irsync-dev/irsync/issues/344)).
- The interface is plain functions and constants (in `filegen`:
  `MAX_LINKS`, `EDGE_NAMES`, `name_ok` and others). A build has one
  implementation, so nothing dispatches at run time.
- A test in each tool, `tests/platform_rule.rs`, fails when a file outside
  `platform/` names `nix`, `libc`, `xattr`, `std::os::unix`,
  `std::os::windows`, `std::os::fd`, `windows_sys`, `winapi_util`,
  `cpu_time` or `ctrlc`.
- Dependencies are target-specific in each `Cargo.toml`: `nix`, `libc` and
  `xattr` under `cfg(unix)` in `filegen`, `libc` and `xattr` in `fileset`
  (it never used `nix`), and the Windows crates under `cfg(windows)`.
- On Unix each `filegen` constant leaves the tool as it was, so seeds give
  the runs they always gave.
- Cost if wrong, as recorded: a refactor of working Unix code, guarded by
  the tests that existed.

What each interface holds, as designed:

| Function group | `filegen` | `fileset` |
| --- | --- | --- |
| Name to and from stored bytes | yes | yes |
| Read an entry's metadata: kind, size, mtime, change time, link identity, sparse | yes | yes |
| Is this a link of any kind | yes | yes |
| Open a regular file without following a link | no | yes |
| Set mtime without following a link | yes | no |
| Create a symlink, a hard link | yes | no |
| Punch a hole | yes | no |
| POSIX-only: chmod, chown, mkfifo, mknod, xattrs | Unix only | xattr read, Unix only |
| Which capabilities this machine has | yes | no |
| Interrupt handling | yes | no |
| Thread CPU time | no | yes |

How Windows is called, as designed:

| Need | How | `unsafe` of ours |
| --- | --- | --- |
| Metadata, attributes, mtime, symlink and hard link creation, setting times, opening without following | standard library | no |
| File identity and link count | `winapi-util` (already in `Cargo.lock`) | no |
| Ctrl-C | `ctrlc` (new) | no |
| Thread CPU time | `cpu-time` (new) | no |
| Mark a file sparse and zero a range | `windows-sys`: `DeviceIoControl` with `FSCTL_SET_SPARSE` and `FSCTL_SET_ZERO_DATA` | yes |
| Change time | `windows-sys`: `GetFileInformationByHandleEx` | yes |

### Names are WTF-8, and `/` separates stored paths (2026-11-22)

Was ruling 44 in `FILESET_DECISIONS.md`.

- Outside `platform/` a name is bytes, as before. On Unix they are the raw
  name. On Windows they are WTF-8: plain UTF-8 for a well-formed name, and
  a lossless three-byte form for an unpaired surrogate, which NTFS allows
  and UTF-8 cannot hold. A well-formed name therefore has the same bytes in
  a Windows manifest as in a Unix one.
- Bytes that are not valid WTF-8 are an error. So is a surrogate pair
  written as two three-byte forms, so every name has exactly one stored
  form.
- `OsStr::as_encoded_bytes` is not used: its encoding is documented as
  unspecified, and the way back is `unsafe`.
- The conversion works on 16-bit units and is safe, platform-neutral code
  in each tool's `src/wtf8.rs`. It is compiled and tested on every platform
  and runs under Miri. Only the last step, between units and an `OsString`,
  is in `platform/windows.rs`.
- Stored paths use `/` on both platforms. `platform/windows.rs` translates
  at the filesystem boundary.
- Every path is opened in the extended form (`\\?\`), so the 260-character
  limit does not apply and names the shell refuses work.
- A symlink's target is content, not a path: it is stored as it is on disk,
  in WTF-8, with its own separators.
- Cost if wrong, as recorded: the form is in every Windows manifest, so a
  change means a migration.

### No reparse point is followed (2026-11-22)

Were rulings 47 and 53 in `FILESET_DECISIONS.md`.

- The walk does not descend through a symlink, a junction or any other
  reparse point. A symlink is `symlink`; any other reparse point is
  `other` and is not entered.
- **A reparse point of any kind is refused for an in-tree manifest**
  (ruling 47). Where Unix refuses a manifest at the root that is a symlink,
  and a fjall manifest with a symlink inside, Windows refuses any reparse
  point. A junction redirects a directory as a symlink does and needs no
  privilege to create, so refusing only symlinks would leave the hole open
  on the platform where it is easiest to use. The message is the existing
  one (`is a symbolic link`), because the way out is the same: name a
  manifest elsewhere with `--manifest`. Cost if wrong: a manifest that is a
  legitimate junction or mount point must be named with `--manifest`.
- Hashing opens a file without following a reparse point and checks that it
  is not one, so a link swapped in after the walk is an error, not another
  file's hash.
- **Reparse points that hold data are `other`** (ruling 53). A cloud
  placeholder (OneDrive Files On-Demand) or a deduplicated file is a reparse
  point that is not a symlink, so it is recorded as `other` and not hashed,
  like a junction. Opening a placeholder to read it can make the system
  download its data. A check compares little for such an entry. Telling the
  tags that hold data apart is left for the NTFS step. None of this has
  been tested with OneDrive. Cost if wrong: the content of such files is
  not verified.

### What fileset records on Windows (2026-11-22, corrected 2026-11-23)

| Manifest field | Value on Windows |
| --- | --- |
| `kind` | `dir`, `file`, `symlink`; any other reparse point is `other` |
| `size`, `mtime`, `blake3`, `target` | as on Unix; a symlink's size is 0 |
| `ino`, `dev`, `nlink` | file index, volume serial number, link count |
| `ctime` | the NTFS change time |
| `mode`, `uid`, `gid`, `rdev`, xattrs | zero or empty, never a difference |

**`update` decides by size, `mtime` and file identity, on every platform;
the change time is not part of it** (was ruling 48). The first text of the
design said `update` uses the change time to decide whether to hash a file
again. On `main` it never did. A commit on the branch made `ctime` part of
the rule; it was reverted on 2026-11-23, with the test built on it, because
the Windows work must not change behaviour on Unix, and the design text was
corrected
([#262](https://github.com/irsync-dev/irsync/pull/262)).
So a file rewritten with its old mtime put back is
not hashed again on Unix either, which is why the book says to check before
updating. `ctime` is recorded but no tier compares it. Cost if wrong: none
that differs from Unix.

**`check` fails on a stored path that is not a valid name here, and does
not call it deleted** (was ruling 49). `rel_to_path` refuses bytes that are
not WTF-8, a component Windows would read as a drive, `.`, `..` or more
than one component. A component with a character NTFS does not allow in a
name (`< > : " | ? *` or one below U+0020) is refused the same way: `ab:c`
would name an alternate data stream of `ab`, not an entry. Reporting such a
path as deleted would hide a manifest that this system cannot name from the
check meant to find it. The error exits 2 and names the path. Cost if
wrong: a manifest with one bad path fails the whole `check`. Since
2026-12-04 this holds for a manifest of the same family only; see "Check
across the families" for the other case.

**Names that differ only in case are documented, not handled** (was ruling
52). On NTFS, and on a case-insensitive macOS volume, a manifest that holds
`a` and `A` (made where they were two names) cannot be checked reliably: a
missing one of the two is not reported, because the other answers to its
name, and a rename that changes only the case shows as an added entry.
Handling it needs a case-aware comparison, which was left to the
cross-platform step. Cost if wrong: such a check passes, or reports only an
addition, where a name is missing. The cross-platform check of 2026-12-04
does look at case (below); a check within one family still does not.

**Known blind spot until step 4:** the read-only attribute and the security
descriptor are not recorded, so a change to either is not reported.

### Each manifest records its platform (2026-11-22, changed 2026-11-25)

Was ruling 45 in `FILESET_DECISIONS.md`.

- A manifest has a `platform` meta key, `unix` or `windows`, in all three
  stores (SQLite, fjall, redb). `init` writes it and `update` keeps it.
  The protobuf `Entry` is unchanged.
- `SCHEMA_VERSION` stays 1. A bump would have made `check` refuse every
  existing manifest until `update` had run, and that `update` would absorb
  the drift the check was meant to find.
- The key is read from a manifest that may come from someone else. It can
  only cause a refusal, never relax a check, and a value other than `unix`
  or `windows` is refused (`parse_platform` in
  `crates/fileset/src/store.rs`).
- Cost if wrong, as recorded: a `fileset` from before the key, on Unix,
  does not refuse a Windows manifest and reports false differences in
  `mode`, `uid` and `gid`. The book says to use a current `fileset` on
  both sides.

As first decided, a manifest without the key was a Unix manifest, which was
true of every manifest that existed. That changed on 2026-11-25: the
codebase review
([#293](https://github.com/irsync-dev/irsync/issues/293),
[#296](https://github.com/irsync-dev/irsync/pull/296))
removed backward-compatibility
code, since irsync had no users yet. Every manifest `fileset` writes has
the key, so one without it is now refused with `manifest meta key
'platform' missing`.

### The refusal across platforms is one function (2026-11-22; replaced 2026-12-04)

Was ruling 46 in `FILESET_DECISIONS.md`.

The tooling step refused a manifest of the other family. `usable_here`
took the manifest's platform and the running one, and `check`, `update`
and `list` all called it. It stopped with exit code 2 and one message
naming both: `this manifest was made on unix, and this is windows; fileset
cannot use a manifest across the two yet`. It was one function so that the
cross-platform step could replace the refusal with comparison rules without
a format change, because the origin was already recorded. Cost if wrong, as
recorded: none for the format; one function and its callers' tests change.

That is what happened. `usable_here` is gone; see the next section.

### Check across the families: translate, then compare (2026-12-03, [#408](https://github.com/irsync-dev/irsync/issues/408))

Was ruling 54 in `FILESET_DECISIONS.md`; it replaces the refusal above for
`check` and `list`. Merged on 2026-12-04 in
[#488](https://github.com/irsync-dev/irsync/pull/488).

When the manifest's platform differs from the running one, `check`:

- **Translates each stored entry** to what `irsync` would have made of it
  on this system (`as_on` in `crates/fileset/src/cross.rs`):
  - *mtime*, when running on Windows: cut to steps of 100 ns and moved
    into the range NTFS holds, as `irsync`'s receiver does. From Windows to
    Unix the stored time is already in 100 ns steps and is kept.
  - *symlink target*, when it is relative as the manifest's platform reads
    it (Unix: not starting with `/`; Windows: not starting with `\`, `/`
    or a drive letter and `:`): Unix to Windows turns `/` into `\`,
    Windows to Unix turns `\` into `/`. Absolute targets are kept as they
    are.
  - *a symlink's size* as this system reports it: the target's length on
    Unix, 0 on Windows. The design did not have this; the ruling added it.
- **Leaves out of the comparison** what is never carried: `mode`, `uid`,
  `gid`, `nlink` and xattrs, whatever the tier (`NEVER_CARRIED`).
  `--require FIELD` still adds one back.
- **Special files recorded on Unix and checked on Windows** (FIFOs,
  sockets, character and block devices) that are not in the tree are not
  `DEL`. They get a line of their own, `NOP PATH kind=fifo` ("not possible
  on this system"), and a `notpossible=N` count in the summary, and do not
  make the check fail. `irsync` skips them with a warning and the sync
  succeeds, so the check passes too.
- **Names Windows cannot hold and case-only clashes** are `DEL`, with
  everything recorded below them: `irsync` fails those entries, so the copy
  is incomplete and the check says so. To see a case clash, `check` asks
  whether the name on disk is spelled as the manifest has it
  (`name_matches_on_disk`). One exception: a FIFO, socket or device whose
  name clashes only by case is `NOP`, not `DEL`, because `irsync` skips a
  special file before it looks for a clash (`check.rs`, test
  `a_fifo_that_clashes_by_case_is_not_possible_here`). Neither source
  document named this case.

`update` keeps refusing (`updatable_here` in `crates/fileset/src/engine.rs`):
a manifest must not mix entries of two systems. Its message is now `this
manifest was made on unix, and this is windows; update needs a manifest made
on this system`. Checks within one family do not change.

The rules are written again in `fileset`, on its own types; `irsync`'s
rules for a mixed session were only read as the reference for what they
must say.

One more change came with it: on Windows `fileset` now reads a symlink's
target from the name Windows shows (the print name), not the one it
follows. That is the target as `irsync` wrote it, so an absolute Unix
symlink such as `/etc/x` copied to Windows checks clean. It also changes
what a Windows manifest records for a symlink.

Cost if wrong, as recorded: a check passes where `irsync` carried something
it should not have, or fails on what it never could carry.

### A missing `other` entry is `NOP` (2026-12-11, [#494](https://github.com/irsync-dev/irsync/issues/494))

A junction, or another reparse point that is not a symlink, is recorded as
`other`. `irsync` skips these on every system, so a check of an `irsync`
copy reported each as `DEL` and failed, on Windows and, since
[#408](https://github.com/irsync-dev/irsync/issues/408), on Unix. In a
OneDrive folder with Files On-Demand most of the folder could show as
deleted.

`check` now reports a stored `other` entry that is missing from the tree
as `NOP`, on any platform and for a manifest of either family, and counts
it under `notpossible` (`skipped_by_irsync` in
`crates/fileset/src/engine/check.rs`). The count is printed whenever it is
not zero, and as before always for a manifest of the other family.

Cost if wrong: a junction deleted from the original tree no longer makes a
re-check fail. That loss is small, because `fileset` never looks inside a
junction anyway.

Rejected: a flag that says "this is an `irsync` copy", so that only such a
check relaxes. One more option to learn and to forget.

### filegen on Windows (2026-11-22)

| Group | Operations | On Windows |
| --- | --- | --- |
| Content | `create_file`, `append`, `truncate`, `overwrite_range`, `rewrite` | yes |
| Sparse | `punch_hole` | yes, if the volume takes sparse files |
| Tree | `mkdir`, `rmdir`, `remove_tree`, `delete_file`, `rename` | yes |
| Replace | `rename_over` | regular files only |
| Links | `hardlink` | yes, up to 1023 links per file (since 2026-12-04: if the volume takes hard links) |
| Symlinks | `symlink`, `repoint_symlink`, `delete_symlink` | if the capability is there |
| Time | `set_mtime` | yes, in steps of 100 ns (since 2026-12-04: in the volume's steps) |
| POSIX-only | `chmod`, `chown`, `mkfifo`, `mknod`, `set_xattr` | disabled |

- **Symlinks:** Windows has file symlinks and directory symlinks.
  `filegen` creates the kind matching the target, and a file symlink for a
  dangling target. Targets are written with `\`.
- **Names:** never the characters NTFS forbids (`< > : " | ? * \` and code
  points below 32); a name's length counted in 16-bit units, 255 at most
  (`names.max_len`); a path kept under 32,767 units, the system's limit.
  The design counted both in units. The code counts a path in bytes
  (`max_path_len`, plus the root), which is never fewer than its units, so
  the limit holds; no two names in a directory that differ only by case or
  normalization, which the model already ensured.
- **The log:** step lines keep their shape. `mode` in the post-step stat
  is 0 on Windows. Name escaping is unchanged: it works on bytes, and the
  bytes of an unpaired surrogate are escaped like a non-UTF-8 name on Unix.
- A read-only file already in the tree is off limits, as a file without
  owner write is on Unix
  ([#265](https://github.com/irsync-dev/irsync/pull/265)).

#### Capabilities, and weight 0 for what cannot run

Was ruling 52 in `FILEGEN_DECISIONS.md`.

- `Caps` (`crates/filegen/src/caps.rs`) first had `symlinks` (this user
  may create one, which needs Developer Mode, an elevated process or the
  symlink privilege) and `sparse`.
- They are found once, at the start, by trying: in the tree for a real run,
  in the output directory for a dry run, which must not write to the tree.
  On different volumes a dry run may not predict the real run. On Unix
  nothing is tried and every capability is taken to be there.
- A kind that cannot run (`caps::disabled`) gets weight 0 in every row and
  one notice, `filegen: not available here, weight set to 0: ...`, so one
  YAML config runs on both systems. If zeroing leaves a row with nothing,
  the error says so.
- Reproducibility is per platform family and capability set: the same seed
  gives the same run on any Windows machine with the same capabilities, and
  a different run from Unix.
- Cost if wrong, as recorded: a config written for Windows that relies on a
  disabled kind runs without it.

#### State `format_version` 4

Was ruling 53 in `FILEGEN_DECISIONS.md`.

- The state adds `platform` and `caps`; `format_version` goes from 3 to 4.
- A resume refuses a state from the other platform or with other
  capabilities, since the run would no longer be the one the seed gave.
- A version 3 state is read as a Unix state with every capability, so runs
  in progress resume unchanged. Any other version is refused (`expected 3
  or 4`). This still holds in `crates/filegen/src/state.rs`.
- The `# run` log line gains `platform=` and `caps=`, and no existing
  field changes, so readers that skip fields they do not know keep working.
  The capabilities are spelled by name, joined with `,`, or `-` for none.
- Cost if wrong, as recorded: an older `filegen` cannot read a version 4
  state.

#### The reparse tag is read through a third `unsafe` place

Was ruling 54 in `FILEGEN_DECISIONS.md`.

The design counted two places for `unsafe`: the change time in `fileset`
and hole punching in `filegen`. `filegen` needed a third. To tell a symlink
from a junction or a mount point, which the standard library does not
distinguish, it reads the reparse tag with `GetFileInformationByHandleEx`.
It is one block in `crates/filegen/src/platform/windows.rs` beside the
`DeviceIoControl` one that marks a file sparse and zeroes a range. Each has
its `// SAFETY:` comment. `punch_hole` is crate-private, because the second
block is sound only for handles the crate opens itself (no overlapped I/O).
Miri cannot check either block. Cost if wrong: two calls to replace.

The count has grown since. Today `fileset`'s `platform/windows.rs` also
calls `FindFirstFileW` (for the case of a name on disk) and
`DeviceIoControl` (to read a symlink's print name), both from
[#488](https://github.com/irsync-dev/irsync/pull/488), and
`filegen`'s calls the volume functions that
[#487](https://github.com/irsync-dev/irsync/pull/487) added. Each block
has its `// SAFETY:` comment.

#### `rename_over` takes regular files only, on every platform

Was ruling 55 in `FILEGEN_DECISIONS.md`.

Windows cannot rename over a directory and refuses to rename one name of a
file over another, so the operation is never asked to. It already picked
two regular files that are not names of one inode; the platform constants
`RENAME_OVER_DIRS` and `RENAME_OVER_SAME_FILE` document why that is enough.
A Windows special case was not taken: one rule keeps the draws the same and
the log comparable. Cost if wrong: `rename_over` never exercises replacing
a directory, on any system.

#### Edge names at a configurable rate, on Windows only

Was ruling 56 in `FILEGEN_DECISIONS.md`.

`names.edge_rate` (default 0.02) is the share of names that are an unpaired
surrogate or a reserved device name (`CON`, `PRN`, `AUX`, `NUL`, `COM1`,
`LPT1`, with an extension half the time). They are legal on NTFS and
`irsync` has to carry them. They are the counterpart of the non-UTF-8
names made on Unix. Where `EDGE_NAMES` is off (Unix) the key is read but
nothing is drawn from it, so a seed's names there do not change. A trailing
dot or space needs no key: the `awkward` class already makes them on both
systems. Cost if wrong: one more key in the config and state.

#### An absolute symlink target is written in the form `read_link` returns

Was ruling 57 in `FILEGEN_DECISIONS.md`.

`std::fs::read_link` drops the `\\?\` prefix when the path is short and
means the same without it, and keeps it otherwise. The target is written,
logged and compared in that form, so the bytes agree at each step. The test
`absolute_targets_read_back_as_written` holds the standard library to it. A
long target has to keep the prefix anyway: Windows refuses a symlink to a
long path without it. For a device name this form depends on the Windows
build. Cost if wrong: a Windows build that changes `read_link` shows up as
a failing test, not as bad data.

#### Ctrl-C on Windows is the `ctrlc` crate, with its limits

Was ruling 58 in `FILEGEN_DECISIONS.md`.

The handler receives every console event and does not say which, so the log
names them all `Ctrl-C` and the status is 130. For Ctrl-C and Ctrl-Break
the step in flight finishes and the state is saved; a second event exits at
once. For window close, logoff and shutdown Windows ends the process
shortly after the handler returns, so a saved state is not guaranteed; the
checkpoints are what a resume then starts from. On Unix nothing changes.
The ruling left the polite stop from another process to the stress
harness's design: Ctrl-Break to a process group, a stop file, or closed
standard input. Since [#580](https://github.com/irsync-dev/irsync/pull/580)
the harness sends Ctrl-Break to the process group `filegen` leads, which
works when the two share a console;
[ADR-0020](ADR-0020-stress-harness.md) has the decision.

#### A failed step's log line uses `/` in its paths (2026-11-23)

Was ruling 59 in `FILEGEN_DECISIONS.md`. See "Bugs found and their fixes".

#### Hard links are a capability (2026-12-04, [#484](https://github.com/irsync-dev/irsync/issues/484))

Was ruling 60 in `FILEGEN_DECISIONS.md`.

FAT32 and exFAT have no hard links, and older ReFS versions neither.
`probe_caps` tries one, as it tries a sparse file, and `hardlink` gets
weight 0 without it. The symlink probe takes "Incorrect function" (FAT's
answer) as no symlinks, as it takes a missing privilege. Before, every run
on FAT32 or exFAT stopped before its first step. A state without the
`hardlinks` key was written when every run made hard links, so it reads as
having them. Cost if wrong: none; the key is new.

This came with
[#487](https://github.com/irsync-dev/irsync/pull/487),
which lifted the tooling step's non-goal for
`filegen`: it now runs on a local NTFS, ReFS, FAT32 or exFAT volume, so
that
[#399](https://github.com/irsync-dev/irsync/issues/399)
had trees on them to test `irsync` with. The other rulings
of that pull request (the recorded file system, times and limits per
volume, the space check) belong to filegen's volume limits in
[ADR-0018](ADR-0018-filegen-seeded-workload-model.md).

## Consequences

### What gets better

- The tests of the Windows port had their tools: trees made by `filegen`
  on Windows and judged by `fileset`.
- One YAML config and one seed serve both systems, each with a
  reproducible run per platform family and capability set.
- A copy `irsync` made between Unix and Windows can be checked with the
  tool meant to prove it exact, in both directions.
- A well-formed name has the same bytes in a manifest whatever system made
  it.
- A second platform is one file per tool, and a test keeps it that way.

### What gets worse, or harder

- Three WTF-8 conversions exist: in `fileset`, in `filegen` and in
  `irsync` (today `crates/irsync-platform/src/wtf8.rs`). They began as
  copies of the same code, held so by a test, which
  [#311](https://github.com/irsync-dev/irsync/issues/311)
  pointed out was shared code in all but name, against the first
  anti-goal. Since #311 each is written its own way, and a shared file of
  test cases, `testdata/wtf8.txt`, fixes the format all three must pass.
  Each crate keeps an identical copy, so its tests run from its published
  files too (#762).
- The rules of a mixed session are written twice, in `irsync` and in
  `crates/fileset/src/cross.rs`. When `irsync` changes what it carries,
  `fileset` must follow by hand.
- A `filegen` run on Windows is not the run the same seed gives on Unix.
- `rename_over` never replaces a directory, on any system.
- `Cargo.lock` and `deny.toml` now cover Windows-only crates.

### Risks

- **A check that passes where it should not.** If `as_on` is looser than
  `irsync`, a wrong copy checks clean; if stricter, a right one fails. The
  tests in `crates/fileset/tests/cross_platform.rs` pin both directions.
- **Case-only names within one family** are not reported reliably (ruling
  52 above). The book says so.
- **Data-holding reparse points** are not hashed, and nothing was tested
  with OneDrive or Data Deduplication.
- **A `fileset` from before the `platform` key** does not refuse a Windows
  manifest. The book says to use a current one on both sides.
- **Window close, logoff and shutdown** may lose `filegen`'s final state;
  a resume starts from the last checkpoint.

### Open points

- [#311](https://github.com/irsync-dev/irsync/issues/311)
  (open): keep `fileset` independent of `irsync` without copies
  a test holds identical.
- Step 4, NTFS fidelity, has not started: security descriptors, the
  read-only and other attributes, creation time, alternate data streams,
  and telling the reparse tags that hold data apart.
- Whether the name conversion gets a fuzz target was left to the builder.
  `fuzz/fuzz_targets/` has none today.
- The design asked the builder to confirm that the stress harness's replay
  ignores `# run` fields it does not know. The outcome was not recorded.
- Not checked at the time, needing a person at a console: Ctrl-C on
  Windows ([#265](https://github.com/irsync-dev/irsync/pull/265)).
- Not tested
  ([#487](https://github.com/irsync-dev/irsync/pull/487)):
  FAT32's limit of about 65,000 entries in one
  directory, and the refusal of a network share.

## Impact

- **Users:** `fileset` and `filegen` run on Windows. `fileset check` and
  `list` accept a manifest of either family; `update` exits 2 on one of
  the other family. `check` can print `NOP` lines and `notpossible=N`, and
  lists a missing junction as `NOP` on any system.
  `check` exits 2 on a stored path that is not a valid name here. New
  `filegen` config key `names.edge_rate`. `filegen` prints one notice for
  kinds set to weight 0.
- **Wire protocol:** None. Neither tool speaks it.
- **Stored state:** a fileset manifest has the meta key `platform`;
  `SCHEMA_VERSION` stays 1; a manifest without the key is refused since
  2026-11-25. A filegen state has `format_version` 4 with `platform` and
  `caps`; version 3 still reads. The `# run` log line has `platform=` and
  `caps=`.
- **Security:** the rules for a manifest that came with someone else's
  tree hold on Windows, with any reparse point refused where Unix refuses a
  symlink. The `platform` key can only cause a refusal.
- **Platforms:** Windows on x86_64 and ARM64, MSVC toolchain only.
  `fileset` expects the tree on NTFS; `filegen` takes local NTFS, ReFS,
  FAT32 and exFAT. Linux, macOS and FreeBSD behave as before. Each tool's
  platform calls are in its own `src/platform/`, not in
  `crates/irsync-platform/src/`, on purpose.
- **Dependencies:** Windows-only `winapi-util`, `windows-sys`, `cpu-time`
  (`fileset`) and `ctrlc` (`filegen`). `ctrlc` was first pinned to 3.5.2,
  because 3.5.3 was under a week old on 2026-11-23; that needed a temporary
  `skip` for `nix@0.31` in `deny.toml`. Both are gone: `Cargo.lock` holds
  a later `ctrlc`. With the Windows targets in `deny.toml`,
  RUSTSEC-2026-0543 (`chrono`, unmaintained, only in the Windows build
  through iroh) was accepted;
  [#174](https://github.com/irsync-dev/irsync/issues/174) tracks it.
- **Performance:** in `fileset`, the check for a link inside a fjall
  manifest reads each entry's metadata since
  [#259](https://github.com/irsync-dev/irsync/pull/259): one more `lstat`
  per entry when the store opens. No numbers were recorded.
- **Documentation:** `book/src/fileset/reference.md` ("Windows"),
  `book/src/fileset/verify-irsync.md` ("Between Unix and Windows"),
  `book/src/fileset/how-it-works.md`, `book/src/contributing/filegen.md`
  ("On Windows"), `book/src/contributing/filegen-internals.md`
  ("Platforms") and `book/src/contributing/setup.md` ("Windows").

## Implementation

The tooling step went in as five pull requests, all merged on 2026-11-23:

1. [#259](https://github.com/irsync-dev/irsync/pull/259):
   `fileset`'s platform module, Unix only, a pure move. Also
   `.gitattributes`, which keeps LF line endings in every checkout.
2. [#260](https://github.com/irsync-dev/irsync/pull/260):
   the same for `filegen`.
3. [#262](https://github.com/irsync-dev/irsync/pull/262):
   `fileset` on Windows: the name conversion,
   `platform/windows.rs`, the `platform` key and the refusal.
4. [#265](https://github.com/irsync-dev/irsync/pull/265):
   `filegen` on Windows: the same parts, capabilities, state
   version 4, the log fields, edge names, interrupts.
5. [#267](https://github.com/irsync-dev/irsync/pull/267):
   the Windows CI job, `deny.toml`, the book, and the fixes
   from a final review of the whole work.

Then
[#296](https://github.com/irsync-dev/irsync/pull/296)
(2026-11-25) made the `platform` key required,
[#487](https://github.com/irsync-dev/irsync/pull/487)
(2026-12-04,
[#484](https://github.com/irsync-dev/irsync/issues/484))
took `filegen` beyond NTFS, and
[#488](https://github.com/irsync-dev/irsync/pull/488)
(2026-12-04,
[#408](https://github.com/irsync-dev/irsync/issues/408))
added the check across families.

The code is in `crates/fileset/src/platform.rs` and
`crates/fileset/src/platform/`, `crates/fileset/src/wtf8.rs`,
`crates/fileset/src/cross.rs` and `crates/fileset/src/engine/check.rs`;
and in `crates/filegen/src/platform.rs` and `crates/filegen/src/platform/`,
`crates/filegen/src/wtf8.rs`, `crates/filegen/src/caps.rs` and
`crates/filegen/src/state.rs`.

CI, as decided and as it is now:

- `tools/ci.sh check` runs on Windows in Git Bash. At first it covered a
  list of three crates (`filegen`, `fileset`, `irsync-glob`) and ended
  with a smoke run of the two tools together: `filegen` fills and mutates
  a tree, then `fileset init`, `check`, `update`, `check`. It was a
  script step, because the tools must not depend on each other. It needs
  cargo-nextest, and no pandoc, mandoc or rsync. Today it covers the whole
  workspace and the smoke run also pulls the tree with `irsync`
  (`tools/ci.py`).
- `.github/workflows/ci.yml` has a `windows` job on `windows-latest`
  (x86_64) and `windows-11-arm` (ARM64). At first it reported and did not
  block. Today `CI result` needs it.
- `deny.toml` lists both Windows targets.
- Miri also runs `fileset`'s name-conversion tests (`MIRI_PACKAGES` in
  `tools/ci.py`; the design called the list `miri_packages`, its name when
  it was in `tools/ci.sh`).

### Bugs found and their fixes

From the final review of the tooling step
([#267](https://github.com/irsync-dev/irsync/pull/267), 2026-11-23):

- **`fileset check` reported a clean result for a file it could not stat,
  on Windows.** With read access to one file denied by its ACL, the walk
  warned, but the second pass used `symlink_metadata`, which on Windows
  falls back to the directory listing, and concluded nothing was wrong. It
  now calls `platform::lstat`, as the walk does, and the file is
  `unverified` (was ruling 50 in `FILESET_DECISIONS.md`). No change on
  Unix.
- **`filegen`: a failed step logged its paths with `\` on Windows**
  (`path="a\\b\\c"` where every other step logs `path="a/b/c"`). The
  paths of a failed step come from the OS path of the operation, stripped
  of the root. `platform::rel_bytes` now joins the names below the root
  with `/` on Windows; on Unix it is the expression used before, so the
  bytes do not change there. Cost if wrong: none; a log reader sees one
  path form (was ruling 59 in `FILEGEN_DECISIONS.md`).
- **Both tools refuse a stored name NTFS cannot hold** (`ab:c`, `a*b`,
  control characters) instead of passing it on.
- **`fileset`: built-in excludes for the top of an NTFS volume**
  (`System Volume Information` and `$RECYCLE.BIN`; was ruling 51 in
  `FILESET_DECISIONS.md`).
- **`filegen`:** a stale probe file is named in the error; `--prefix`
  refuses `\` on Windows.

From [#262](https://github.com/irsync-dev/irsync/pull/262):

- **A redb manifest held by a writer.** On Windows the lock covers the
  whole file, so `fileset` said "not a fileset manifest". It now says the
  manifest is open in another fileset, as on Unix.
- The design's wrong statement about `ctime` and `update`; see "What
  fileset records on Windows".

### How we know it works

Run results recorded at the time, all on Windows 11 ARM64, for both
targets:

| Pull request | Result |
| --- | --- |
| [#262](https://github.com/irsync-dev/irsync/pull/262) | 415 tests pass; clippy and fmt clean; `cargo deny` passes |
| [#265](https://github.com/irsync-dev/irsync/pull/265) | 617 tests pass across `filegen`, `fileset` and `irsync-glob` |
| [#267](https://github.com/irsync-dev/irsync/pull/267) | 624 tests pass; `tools/ci.sh check` exits 0 |

Until
[#267](https://github.com/irsync-dev/irsync/pull/267)
the Windows tests ran on a development machine only, and
the pure moves
([#259](https://github.com/irsync-dev/irsync/pull/259),
[#260](https://github.com/irsync-dev/irsync/pull/260))
were written on Windows, so CI was
their first build on Unix. One comparison was named as not done before
[#260](https://github.com/irsync-dev/irsync/pull/260)
merged: one fixed seed run for a few thousand steps on `main`
and on the branch, with the logs' step lines compared.

The tests that hold the decisions:

- `crates/fileset/tests/platform_rule.rs` and
  `crates/filegen/tests/platform_rule.rs`: no platform API outside
  `platform/`.
- The unit tests of each `src/wtf8.rs`, which read the shared cases in
  the crate's `testdata/wtf8.txt` (`crates/irsync/tests/packed_copies.rs`
  holds the copies equal): round trips, invalid WTF-8, a pair written as two
  three-byte forms. On every platform, and under Miri for
  `fileset`.
- `crates/fileset/tests/windows.rs`: a tree deeper than 260 characters,
  names the shell refuses, hard links, the three symlink kinds, a junction
  recorded as `other` and not entered, a manifest that is a junction, a
  fjall manifest with a junction inside, hashing a file swapped for a
  symlink, a file held without sharing, a file the user may not stat.
- `crates/fileset/tests/cross_platform.rs` and the unit tests of
  `crates/fileset/src/cross.rs`: both directions, relative and absolute
  targets, times with nanoseconds and outside the NTFS range, `NOP` for a
  FIFO, `DEL` for a bad name and a case clash, `--require mode`. The
  Windows-only ones had only been compiled when
  [#488](https://github.com/irsync-dev/irsync/pull/488) was opened; its
  Windows CI run was their first.
- `crates/filegen/tests/windows.rs`: a default run and its resume, the
  same seed twice, real holes, hard links, mtime steps, edge names on disk,
  the symlink kinds, a run without the symlink capability, `rename_over`
  on files only. Its ReFS, FAT32 and exFAT runs need volumes named by
  `FILEGEN_TEST_REFS`, `FILEGEN_TEST_FAT32` and `FILEGEN_TEST_EXFAT`;
  without them they print `skipping:` and pass. CI has no such volumes.
  They passed locally on all three
  ([#487](https://github.com/irsync-dev/irsync/pull/487)).
- `crates/filegen/src/state.rs`: a version 3 state reads; another version
  is refused.
- Tests that need a symlink skip, with a line that starts `skipping:`,
  when the user may not create symlinks, and fail when `CI` is set, so CI
  cannot pass by skipping.

### When to revisit

- When step 4 (NTFS fidelity) starts: it adds to both platform interfaces
  and to the formats, and must tell data-holding reparse tags apart.
- When `irsync` changes what it carries between Unix and Windows:
  `crates/fileset/src/cross.rs` must say the same.
- When
  [#494](https://github.com/irsync-dev/irsync/issues/494)
  is taken up: what a missing `other` entry means.
- If a Windows build changes what `read_link` returns:
  `absolute_targets_read_back_as_written` fails.

## References

- [#408](https://github.com/irsync-dev/irsync/issues/408):
  why the refusal across platforms had to go, and how it came
  up in a real Linux and Windows sync.
- [#484](https://github.com/irsync-dev/irsync/issues/484):
  `filegen` on ReFS, FAT32 and exFAT, with what each volume
  did.
- [#494](https://github.com/irsync-dev/irsync/issues/494):
  junctions and other reparse points showing as `DEL`.
- [#311](https://github.com/irsync-dev/irsync/issues/311):
  the three WTF-8 copies.
- [#293](https://github.com/irsync-dev/irsync/issues/293):
  the codebase review that made the `platform` key required.
- [#259](https://github.com/irsync-dev/irsync/pull/259),
  [#260](https://github.com/irsync-dev/irsync/pull/260),
  [#262](https://github.com/irsync-dev/irsync/pull/262),
  [#265](https://github.com/irsync-dev/irsync/pull/265),
  [#267](https://github.com/irsync-dev/irsync/pull/267): the tooling step.
- [#487](https://github.com/irsync-dev/irsync/pull/487),
  [#488](https://github.com/irsync-dev/irsync/pull/488):
  beyond NTFS, and the check across families.
- [ADR-0010](ADR-0010-windows-port-and-platform-crate.md): the port of
  `irsync` and the rules of a mixed session that `cross.rs` follows.
- [ADR-0016](ADR-0016-fileset-manifest-and-verbs.md),
  [ADR-0017](ADR-0017-fileset-walk-hash-and-stores.md): fileset itself.
- [ADR-0018](ADR-0018-filegen-seeded-workload-model.md),
  [ADR-0019](ADR-0019-filegen-config-log-and-resume.md): filegen itself.
- [ADR-0020](ADR-0020-stress-harness.md): the harness that uses both.
- [ADR-0030](ADR-0030-dependencies-and-pinned-tools.md): how the
  Windows-only crates were admitted.
- `book/src/fileset/reference.md` and `book/src/contributing/filegen.md`:
  what a user of either tool sees on Windows.

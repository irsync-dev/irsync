# ADR-0010: Port to Windows by having each side state its platform, with system calls behind one platform layer

- **Status:** Accepted
- **Date:** 2026-10-17
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-platform`, `irsync-engine`, `irsync`, `area:platform`, `os:windows`, `dependencies`
- **Issues:** [#304](https://github.com/irsync-dev/irsync/issues/304),
  [#368](https://github.com/irsync-dev/irsync/issues/368),
  [#369](https://github.com/irsync-dev/irsync/issues/369),
  [#377](https://github.com/irsync-dev/irsync/issues/377),
  [#395](https://github.com/irsync-dev/irsync/issues/395),
  [#396](https://github.com/irsync-dev/irsync/issues/396),
  [#397](https://github.com/irsync-dev/irsync/issues/397),
  [#399](https://github.com/irsync-dev/irsync/issues/399),
  [#400](https://github.com/irsync-dev/irsync/issues/400),
  [#405](https://github.com/irsync-dev/irsync/issues/405),
  [#408](https://github.com/irsync-dev/irsync/issues/408),
  [#410](https://github.com/irsync-dev/irsync/issues/410),
  [#416](https://github.com/irsync-dev/irsync/issues/416),
  [#417](https://github.com/irsync-dev/irsync/issues/417),
  [#418](https://github.com/irsync-dev/irsync/issues/418),
  [#448](https://github.com/irsync-dev/irsync/issues/448),
  [#463](https://github.com/irsync-dev/irsync/issues/463),
  [#478](https://github.com/irsync-dev/irsync/issues/478),
  [#493](https://github.com/irsync-dev/irsync/issues/493),
  [#494](https://github.com/irsync-dev/irsync/issues/494),
  [#496](https://github.com/irsync-dev/irsync/issues/496),
  [#549](https://github.com/irsync-dev/irsync/issues/549),
  [#550](https://github.com/irsync-dev/irsync/issues/550),
  [#574](https://github.com/irsync-dev/irsync/issues/574),
  [#592](https://github.com/irsync-dev/irsync/issues/592)
- **Pull requests:** [#259](https://github.com/irsync-dev/irsync/pull/259),
  [#260](https://github.com/irsync-dev/irsync/pull/260),
  [#262](https://github.com/irsync-dev/irsync/pull/262),
  [#265](https://github.com/irsync-dev/irsync/pull/265),
  [#267](https://github.com/irsync-dev/irsync/pull/267),
  [#270](https://github.com/irsync-dev/irsync/pull/270),
  [#273](https://github.com/irsync-dev/irsync/pull/273),
  [#291](https://github.com/irsync-dev/irsync/pull/291),
  [#292](https://github.com/irsync-dev/irsync/pull/292),
  [#305](https://github.com/irsync-dev/irsync/pull/305),
  [#373](https://github.com/irsync-dev/irsync/pull/373),
  [#376](https://github.com/irsync-dev/irsync/pull/376),
  [#378](https://github.com/irsync-dev/irsync/pull/378), [#401](https://github.com/irsync-dev/irsync/pull/401),
  [#404](https://github.com/irsync-dev/irsync/pull/404),
  [#406](https://github.com/irsync-dev/irsync/pull/406),
  [#414](https://github.com/irsync-dev/irsync/pull/414),
  [#444](https://github.com/irsync-dev/irsync/pull/444),
  [#447](https://github.com/irsync-dev/irsync/pull/447),
  [#449](https://github.com/irsync-dev/irsync/pull/449),
  [#465](https://github.com/irsync-dev/irsync/pull/465),
  [#471](https://github.com/irsync-dev/irsync/pull/471),
  [#473](https://github.com/irsync-dev/irsync/pull/473),
  [#482](https://github.com/irsync-dev/irsync/pull/482),
  [#486](https://github.com/irsync-dev/irsync/pull/486),
  [#488](https://github.com/irsync-dev/irsync/pull/488),
  [#495](https://github.com/irsync-dev/irsync/pull/495),
  [#504](https://github.com/irsync-dev/irsync/pull/504),
  [#507](https://github.com/irsync-dev/irsync/pull/507),
  [#559](https://github.com/irsync-dev/irsync/pull/559),
  [#562](https://github.com/irsync-dev/irsync/pull/562),
  [#619](https://github.com/irsync-dev/irsync/pull/619)
- **Supersedes:** none

This record was written after the fact, on 2026-12-10. It is built from
the platform paragraph of the first design
(`docs/superpowers/specs/2026-10-17-irsync-design.md`), the design of the
Windows port (`docs/superpowers/specs/2026-11-23-windows-irsync-port-design.md`),
the Windows rulings in `docs/IRSYNC_DECISIONS.md` and the Windows crate
entries in `docs/SUPPLY_CHAIN_DECISIONS.md`. Those files no longer exist;
they are named here as history. The date above is that of the first
design's platform paragraph, the earliest source, which also sets this
record's number; the port to Windows itself was decided on 2026-11-23. It
covers how irsync came to run on
Windows, the platform layer that holds every system call, the rules of a
sync between Unix and Windows, and the small crates the Windows code calls
the system through. Where the code has moved on since a source was
written, this record says what is true on 2026-12-10.

## Summary

irsync runs on Windows as client and daemon. Every call into the operating
system sits in one place, the `irsync-platform` crate, behind a directory
type (`Dir`) that means the same on Unix and Windows. Each side of a
session states in the handshake whether it is Unix or Windows, and the
Windows side does nearly all the adapting, so nothing changes between two
Unix sides. Windows system calls go through a few small, well-kept crates
(`windows-sys`, `winapi-util`, `cpu-time`, `ctrlc`), each with a
written reason.

## Context

The first design (2026-10-17) named the platforms in one paragraph: Linux
and macOS, x86_64 and aarch64, both as client and daemon. The daemon was
to run in the foreground under systemd or launchd with logs on stderr, and
never to daemonise itself. Logging went through `tracing`, with
`RUST_LOG` honoured and `-v`/`-q` mapped to levels. Windows was not
in it.

Two early rulings about platforms came with version one:

- **Tests that make non-UTF-8 file names skip when the file system refuses
  the name** (APFS, for one) and stay mandatory on Linux. With `CI` set,
  the GNU rsync comparison panics instead of skipping when rsync is not
  usable. This was R29 in `IRSYNC_DECISIONS.md`. It still holds; the
  helper is in `crates/irsync/tests/common/mod.rs`.
- **CI ran Linux and macOS** (fmt, clippy with `-D warnings`, the full
  test suite). macOS was never compiled locally while version one was
  built; it was compiled only in CI.

In November 2026 the maintainer set the goal that irsync support Windows
and NTFS:

- **Windows to Windows:** a copy as detailed as the current user's
  permissions allow.
- **Unix to Windows and back:** usable, carrying as much as maps sensibly.
  The copy is lossy, and the book says what is lost.

The work was cut into five steps:

1. Tooling: `filegen` and `fileset` on Windows. Done first; see
   [ADR-0036](ADR-0036-test-tools-on-windows-and-cross-platform.md).
2. The port: `irsync` builds and passes its tests on Windows, as client
   and daemon, carrying the metadata the protocol has today. This is the
   step this record is about (design of 2026-11-23).
3. Cross-platform mapping: what a mixed sync does beyond the simple rules
   set here, and how `fileset` checks across families.
4. NTFS fidelity: security descriptors, attributes, creation time,
   alternate data streams and junctions, Windows to Windows.
5. Operations: a Windows service, onboarding over ssh, release files.

When step 2 began, every dependency of `irsync` built on Windows, but
`irsync` did not: 35 of its source files named `nix`, `libc`,
`std::os::unix` or `std::os::fd`, about 280 times, and 75 of its 78
test files used something Unix-only. The receiver, the deleter, the
scanner and the daemon were written against open directories and the
`openat` family of calls.

### Requirements

Goals of the port (design of 2026-11-23):

- Must: `irsync` builds and passes its tests on
  `x86_64-pc-windows-msvc` and `aarch64-pc-windows-msvc`, on NTFS, on
  Windows 10 version 1809 or later, Windows 11 and the matching Server
  versions. Version 1809 is the floor because it brought replacing and
  deleting files that are open elsewhere, and ignoring the read-only
  attribute.
- Must: client and daemon both work on Windows: files, directories,
  content, mtime, hard links, symlinks where the user may create them,
  `--delete`, resume, the index, config and identity.
- Must: containment is as strong as on Unix. Nothing below a root is
  reached through a link of any kind, and swapping a directory for a link
  while a sync runs cannot redirect a write, a delete or a read.
- Must: a session between a Unix side and a Windows side works, with the
  simple rules under "Mixed sessions" below.
- Must: behaviour on Linux, macOS and FreeBSD does not change. The design
  also asked that the wire format an existing peer sees stay the same;
  that part was given up (see "Each side states its platform").

Anti-goals:

- No code shared with `filegen` or `fileset`. They check irsync with an
  independent reading of the file system.
- No following of links. Below a root, nothing on Windows opens, walks,
  writes or deletes through a reparse point (Windows' general mechanism
  for links, junctions and cloud placeholders).
- No guessing at names. Bytes that are not a valid name on this platform
  are an error for that entry, never repaired.
- No owner taken from a side that has none.

Constraints:

- `unsafe` only in the platform layer, each call wrapped in one small
  function with a safe signature and a `// SAFETY:` comment that is true
  of that signature.
- Miri cannot check the native calls. Review and tests on real NTFS cover
  them, and the tests must attack them.
- Supply chain: the design expected no new dependency, only more features
  of `windows-sys`; tokio's Windows signal support was already in the
  tree. If one were needed, the rules of step 1 applied: a written entry,
  a release at least a week old, and no second version of a crate.
- The checks live in `tools/ci.sh`, and a change to it is tested.

### Out of scope

Non-goals of step 2, as the design listed them:

- NTFS-specific metadata: security descriptors, the read-only and other
  attributes, creation time, alternate data streams. Step 4.
- Doing better than the simple rules in a mixed session: mapping modes and
  owners, resolving case clashes, special files. Step 3.
- ssh onboarding on or from Windows, a Windows service, reloading a
  running daemon's config, release files and installers. Step 5.
- `irsync-stress` and `irsync-netstress` on Windows.
- ReFS, FAT and exFAT, network shares, and the folders a virtual machine
  shares with its host. (ReFS, exFAT and FAT32 were let in on 2026-12-04;
  see below.)
- The GNU toolchain and 32-bit Windows.

Left to other records:

- How `Dir` keeps every write inside a root, the attack tests, and the
  ruling that containment on Windows is handle-relative native calls
  (R49): [ADR-0014](ADR-0014-receiver-write-containment.md).
- What metadata irsync carries between Unix sides:
  [ADR-0007](ADR-0007-metadata-and-special-files.md).
- `filegen` and `fileset` on Windows, and `fileset check` across
  Unix and Windows: [ADR-0036](ADR-0036-test-tools-on-windows-and-cross-platform.md).
- The general rules for taking in a dependency (`cargo deny`, pins,
  delayed updates): [ADR-0030](ADR-0030-dependencies-and-pinned-tools.md).
- The split of `crates/irsync` into crates:
  [ADR-0038](ADR-0038-one-job-per-crate.md).
- Reload on SIGHUP and the refusal to run as root on Unix:
  [ADR-0022](ADR-0022-daemon-reload-and-no-root.md).
- Keys and identity in general:
  [ADR-0002](ADR-0002-peer-identity-and-grants.md). ssh onboarding:
  [ADR-0011](ADR-0011-pairing-and-first-use-over-ssh.md).

## Options considered

### How the code reaches the file system on both systems (2026-11-23)

#### Option 1: An open-directory type in a platform module, on handle-relative native calls (chosen)

The platform module gives the receiver, deleter, scanner and daemon one
type, `Dir`, that means the same on both systems. On Windows it is built
on `NtCreateFile` relative to a directory handle, the exact counterpart
of `openat`, and on rename, delete and link by handle.

- **Good:** a directory handle keeps pointing at its directory whatever
  happens to the name, so the safety reasoning of the Unix code holds
  unchanged. The Rust standard library uses the same calls inside
  `remove_dir_all` on Windows, to close the same kind of race.
- **Bad:** it needs `unsafe` native calls that Miri cannot check.
- **Cost to build:** the whole port: six pull requests.
- **Cost to reverse:** the Windows half of the platform layer is
  rewritten; the rest of the code only sees `Dir`.

#### Option 2: Path-based access, with directories held open so they cannot be renamed

- **Good:** it needs almost no `unsafe`.
- **Bad:** its guarantee rests on reading Windows' sharing rules
  correctly, and it stops other programs from renaming directories while a
  sync runs.

#### Option 3: The `cap-std` crate

- **Good:** it offers this kind of directory on both platforms.
- **Bad:** it would put a large dependency tree on the security-critical
  path and take the guarantee out of our hands.

#### Option 4: Platform crates (`irsync-unix`, `irsync-windows`)

- **Good:** a crate boundary would let the compiler enforce the rule.
- **Bad:** the file system layer was built on irsync's own types, which
  would have had to move, and two crates have no single definition of
  their interface. A module with a rule test had done the job in step 1.

This option lost on 2026-11-23. On 2026-12-02 the platform module did
become a crate of its own, but one crate for both systems, as part of the
crate split ([#465](https://github.com/irsync-dev/irsync/pull/465),
[ADR-0038](ADR-0038-one-job-per-crate.md)). The objection above was to two
crates.

### How a mixed session knows what the other side is (2026-11-23, changed 2026-11-28)

- **The design:** one optional field in `Hello` and `HelloAck`. A peer
  that does not send it is Unix, "which is true of every irsync that
  exists", and `PROTOCOL_VERSION` stays (the design said 5). An older
  irsync on Unix would then work with a Windows peer unchanged, with one
  exception: an older Unix client asking a Windows daemon for `-o` or
  `-g` would be refused, with a message to drop them or to update.
- **What shipped:** a required field and a protocol bump. See the
  decision below for why.

### How to compare times on volumes that keep them coarsely (2026-12-04)

- **Chosen:** store each incoming time the way the volume will keep it,
  so the comparison stays exact.
- **Not chosen:** a time window in the comparison, as rsync's
  `--modify-window`. Equal times after rounding need none.

### Other decisions

For the owner rule, the key location, reload and link kinds, no
alternatives were recorded at the time beyond what each decision below
says.

## Decision

### 1. One platform layer holds every system call (2026-11-23)

We put every platform-specific call behind one interface and ban platform
APIs everywhere else.

- **The layer.** It began as `crates/irsync/src/platform/` ([#270](https://github.com/irsync-dev/irsync/pull/270),
  a pure move on Unix, 2026-11-24; [#273](https://github.com/irsync-dev/irsync/pull/273) added the Windows half the
  same day). Since 2026-12-02 it is the crate `crates/irsync-platform/`
  ([#465](https://github.com/irsync-dev/irsync/pull/465)): `src/lib.rs` holds the interface and the shared types,
  `src/unix.rs` with `src/unix/` the Unix code, `src/windows.rs` with
  `src/windows/` the Windows code. One of the two is built.
  `irsync-engine` re-exports it as `irsync_engine::platform`.
- **`Dir`.** One type: a directory held open. Everything done below a
  root goes through it, by a single name: descend (open or create a
  subdirectory), files (open, create new), look (stat without
  following, read a link, list the names),
  change (remove a file, remove an empty directory, rename into another
  `Dir`, hard link from another `Dir`), create (a symlink; on Unix
  also a FIFO or device), metadata (set mtime; on Unix also mode and
  owner). No operation follows a link, and each takes a single name but
  one: `open_beneath` opens a directory several components down in one
  call where the system has a call that refuses every link on the way
  (`openat2` on Linux, `O_NOFOLLOW_ANY` on macOS), and elsewhere tells
  the caller to walk. The Unix-only operations exist on Windows too and
  answer *not supported*. Walking a `RelPath` below a root stays in
  `crates/irsync-engine/src/fs/safe.rs`, written once on top of `Dir`.
  [ADR-0014](ADR-0014-receiver-write-containment.md) holds the safety
  argument.
- **Errors by meaning.** The layer turns system errors into a small set
  that callers match on (`Cause` in `crates/irsync-platform/src/lib.rs`):
  link refused, not there, already there, not a directory, is a
  directory, not empty, cross-device, out of handles, in use, not
  supported. About 40 places that matched Unix error numbers now match
  these. *In use* was new: a Windows sharing violation.
- **The rule test.** `crates/irsync/tests/platform_rule.rs` fails when a
  file of another irsync crate, in `src/` or `tests/`, names `nix`,
  `libc`, `std::os::unix`, `std::os::windows`, `std::os::fd`,
  `windows_sys` or `winapi_util` (the shared helpers in
  `tests/common` are exempt). Since [#465](https://github.com/irsync-dev/irsync/pull/465) it also fails when another
  crate lists `nix`, `libc`, `windows-sys` or `winapi-util` as a
  dependency. Since [#449](https://github.com/irsync-dev/irsync/pull/449) (2026-12-01, [#448](https://github.com/irsync-dev/irsync/issues/448)) it fails when a file
  in `src/` names `target_os`: a choice by system gets a name in the
  platform crate instead. That closed two leaks found in review: the
  service manager picked with `cfg!(target_os)` ([#396](https://github.com/irsync-dev/irsync/issues/396), [#447](https://github.com/irsync-dev/irsync/pull/447))
  and the ssh refusal that named Windows directly ([#397](https://github.com/irsync-dev/irsync/issues/397), [#444](https://github.com/irsync-dev/irsync/pull/444)).
  `filegen`, `fileset`, `irsync-stress` and `irsync-netstress` are
  standalone tools with system calls of their own, on purpose, and stay
  out of the rule.
- **`unsafe`.** The irsync crates carry `#![deny(unsafe_code)]`; the
  platform crate is the exception. On Windows every `unsafe` block is in
  `crates/irsync-platform/src/windows/native.rs`, one small function per
  call; `windows.rs` itself denies `unsafe`. One other block is allowed
  by name: a SQLite call for tests in the index, which is not a system
  call.
- **Dependencies by target.** `nix` is built under `cfg(unix)`, the
  Windows crates under `cfg(windows)`.

### 2. Names, roots and files in flight on Windows (2026-11-23)

- **Names.** A path stays `RelPath`: bytes with `/` between
  components, no `.`, `..` or NUL, sorted bytewise so both ends walk in
  the same order. On Unix the bytes are the raw name. On Windows they are
  WTF-8: plain UTF-8 for a well-formed name, and a lossless three-byte
  form for an unpaired surrogate. irsync has its own copy of the
  conversion (`crates/irsync-platform/src/wtf8.rs`), safe, tested on
  every platform and under Miri.
- **A name Windows cannot hold fails that entry:** bytes that are not
  valid WTF-8, any of `< > : " | ? * \`, or a character below 32. The
  entry counts as failed, the message names it, and the session goes on.
- **Legal but awkward names** (a trailing dot or space, `CON`,
  `NUL.txt`) are created as they are. Handle-relative native calls do
  not apply the Win32 name rules.
- **Case.** NTFS directories ignore case by default. On Windows the
  receiver refuses an entry whose name matches an existing sibling by
  case only and not exactly. That entry fails; nothing is overwritten.
- **Roots.** A root (destination, source or export) is opened by name and
  may itself be a link, as on Unix. It is resolved to the extended form
  (`\\?\`) once. A root that is not on an allowed local volume is
  refused at the start with a message that says so (`check_root`).
- **Reparse points in a source tree.** A symlink is sent as a symlink
  when `-l` asks for links. Any other reparse point (a junction, a
  mounted folder, a cloud placeholder) is not followed and not sent; one
  warning gives the count. So a OneDrive folder with files kept online
  cannot be copied in this step. The book says so.
- **Change detection** uses the size, the mtime, the NTFS change time,
  and the file index with the volume serial number. Mode and owner are
  constant on Windows.
- **The part file** (`.irsync.<name>.part`) is created in the
  destination's `Dir`, written by offset and locked, as on Unix. Placing
  it is a rename by handle that replaces the destination in one step,
  with the options that allow replacing a file another program has open
  and that ignore the read-only attribute. Deletes use the matching
  options.
- **Files in use.** A destination held so that it cannot be replaced
  fails by itself with a message that says the file is in use. Antivirus
  and the indexer open files the moment they appear, so an operation that
  fails as *in use* is retried for about a second first
  (`crates/irsync-engine/src/fs/transient.rs`). Source files are opened
  so that other programs can still read, write and delete them.
- **Reflinks.** Seeding a part file from a reflink keeps its fallback: on
  Windows the old file is copied. `--paranoid` works as on any system
  without reflinks.

### 3. Each side states its platform, and the Windows side adapts (2026-11-28)

Was R50 in `IRSYNC_DECISIONS.md`. [#373](https://github.com/irsync-dev/irsync/pull/373).

`Hello.platform` and `HelloAck.platform` say `unix` or `windows`
(`PlatformFamily` in
`crates/irsync-proto/proto/irsync/v1/common.proto`).

The design made the field optional, a missing one meaning Unix, and kept
the protocol version. What shipped is different: `PROTOCOL_VERSION` went
from 9 to 10 with the field (it is 11 today), a `Hello` without a
platform is refused with `BAD_REQUEST`, and an ack without one is a
failed start. The reason: both sides of a session always run the same
protocol version, so a peer that leaves the field out is broken, not old,
and there is no older client to make room for.

Every decision a session takes about the two families is one function of
`crates/irsync-engine/src/session/family.rs` (owners, modes, special
files, the mtime grain, sent modes, link targets). Callers ask it and
test no platform themselves. A test can make one side act as the other
family (`SideHooks::local_family`, `crates/irsync/tests/mixed.rs`).

All adapting is done by the Windows side. Between two Unix sides nothing
changes. The same rules hold Windows to Windows.

| Carried | Windows receiving | Windows sending |
| --- | --- | --- |
| Content, size | as on Unix | as on Unix |
| mtime (`-t`) | kept in steps of 100 ns, compared at that grain, clamped to NTFS's range | as stored |
| Mode (`-p`) | ignored | `0644` for files, `0755` for directories, `0777` for symlinks |
| Owner, group (`-o`, `-g`) | never applied | never sent |
| Symlinks (`-l`) | created if the user may; each fails by itself if not | sent, with the target |
| Hard links (`-H`) | kept (the design noted up to 1023 names per file) | found by file index and volume |
| FIFOs, devices (`-D`) | skipped; one warning gives the count | none exist |
| Sparse (`-S`) | the content arrives; the file is not made sparse | not reported |

- Comparing mtime at 100 ns means a file is not sent again because NTFS
  dropped the last two digits. The clamp to NTFS's range (1601 to its
  last step) was not in the design.
- Skipped special files do not make the session fail.
- A relative link target has `/` turned into `\` on the way into
  Windows, and back on the way out. An absolute target is kept as text.

Cost if wrong, as recorded: a protocol bump.

### 4. Owners and groups are carried only between two Unix sides (2026-11-28)

Was R51. [#373](https://github.com/irsync-dev/irsync/pull/373).

With a Windows side, in either direction, and between two Windows sides,
no owner or group is sent or applied, whatever `-o` and `-g` say.
Windows has none to send, and a Unix receiver running as root would make
every file root's.

The design also had a refusal for an older Unix client asking a Windows
daemon for `-o`. With decision 3 that client cannot exist, so there is
no code for it. The design applied the rule to mixed sessions; the code
also applies it Windows to Windows.

Cost if wrong, as recorded: owners mapped onto Windows rights, a later
step of the port.

### 5. On Windows the client key is `%USERPROFILE%\.irsync\id_ed25519`, and `.ssh` is never used (2026-11-28)

Was R52. [#376](https://github.com/irsync-dev/irsync/pull/376).

On Unix irsync then fell back to `~/.ssh/id_ed25519` when its own key
was missing, as ssh tries it first (dropped by ADR-0046). On Windows its key is looked for and
made in `.irsync` in the profile, and `.ssh` is neither read nor
written: irsync's keys usually have no passphrase and do not belong
beside the user's ssh keys.

| File | Location on Windows |
| --- | --- |
| Config | `%APPDATA%\irsync\irsync.toml` |
| Daemon key | beside the config (`%APPDATA%\irsync\daemon_ed25519`) |
| State (index, locks) | `%LOCALAPPDATA%\irsync` |
| Client key | `%USERPROFILE%\.irsync\id_ed25519` |

`identity` in the config and `--identity` still name another file.
On Unix the defaults are where they were, with two changes made during
the port: `XDG_CONFIG_HOME` is honoured for the config as
`XDG_STATE_HOME` already was for the state, and without a home
directory there is no default location, where the current directory
used to stand in (`default_locations` in
`crates/irsync-platform/src/unix.rs`). On Windows a variable that is
unset is replaced by the folder Windows reports, never by the current directory
(`default_locations` in `crates/irsync-platform/src/windows.rs`).
Before [#376](https://github.com/irsync-dev/irsync/pull/376) the key was made under `%APPDATA%\irsync`.

Cost if wrong, as recorded: one more place looked in.

### 6. No reload on Windows in this step (2026-11-28)

Was R53. [#376](https://github.com/irsync-dev/irsync/pull/376).

Unix reloads the daemon's `[daemon]` settings on SIGHUP
([ADR-0022](ADR-0022-daemon-reload-and-no-root.md)). Windows has no such
signal, and a control channel to ask a running daemon belongs with the
Windows service, a later step. The daemon there is restarted to apply a
change; exports, grants and clients still apply from the next connection,
as on Unix. Ctrl-C, Ctrl-Break and closing the console stop it cleanly,
through tokio's Windows signal support.
`the_daemon_does_not_reload` in `crates/irsync/tests/windows.rs` holds
it to that.

Cost if wrong, as recorded: none beyond a restart.

Other process matters the design settled the same day:

| Unix | Windows in this step |
| --- | --- |
| Refuses a config, key or passphrase file that others can read | Not checked. The files are created inside the user's profile. |
| Daemon refuses to run as root without `allow_root` | Not checked. |
| Raises the open-file limit and sizes its window from it | A fixed window. |
| CPU time and peak memory in telemetry | The design said: where `sysinfo` provides them, otherwise left out. What shipped: they read 0, as does the page-fault count added later. |

The first two rows are known gaps, written down in the book. ssh
onboarding is refused on Windows with a clear message. The design also
listed a refusal for "legacy service-file handling"; that command no
longer existed when [#376](https://github.com/irsync-dev/irsync/pull/376) was written, so only `irsync pair` and
`irsync ssh-setup` are refused. The daemon lock and the address file
work as on Unix.

### 7. A Windows link has a kind, and some targets are never looked up (2026-11-28)

Was R54. [#373](https://github.com/irsync-dev/irsync/pull/373).

Windows makes a file link or a directory link, and the protocol does not
carry which. A link gets the kind its target has when it is made, and a
file link when there is none yet. Links made as file links are looked at
again at the end of the session. Every later run also remakes an
up-to-date link of the wrong kind; the design had only the first of the
two.

A target Windows would read as a network or device path (`\\server`,
`\\?\`, `\??\`) is never made into a link, since following it would
make this system open that path. A target relative to a drive's current
folder (`C:x`) is made but never looked up. A target on a mapped network
drive letter cannot be told from a local one and is looked up.

Later ([#592](https://github.com/irsync-dev/irsync/issues/592),
[#619](https://github.com/irsync-dev/irsync/pull/619), 2026-12-11): the
long form of a path on a drive (`\\?\C:\…`, also written with `/`) is
made and looked up like `C:\…`. Windows makes a link to a path of 260
characters or more only in that form, and gives its target back in it,
so refusing it left such links impossible to copy. Every other
`\\?\` target (`\\?\UNC\…`, `\\?\Volume{…}\…`) is still refused.

Open, as recorded: the repair at the end of a resumed session has no
test. Cost if wrong: a link's kind carried in the protocol, a later step.

### 8. ReFS, exFAT and FAT32 roots on Windows (2026-12-04)

Was R55. [#504](https://github.com/irsync-dev/irsync/pull/504), [#399](https://github.com/irsync-dev/irsync/issues/399).

The port first took only local NTFS: a root on anything else (a network
share, a mapped drive, ReFS, FAT) was refused at the start, because the
handle calls, reparse points, file ids and rename options are NTFS's.
This ruling widened that.

- **ReFS** (Windows 11's Dev Drive) has every call the Windows code
  makes. It only needed to be allowed.
- **exFAT and FAT32** (USB sticks, SD cards) lack four newer information
  classes and answer `ERROR_INVALID_PARAMETER`. For each an older class
  stands in, only after that answer, so NTFS and ReFS keep the newer
  meaning:
  - the attributes without a reparse tag (these volumes have no reparse
    points);
  - the volume serial from `GetVolumeInformationByHandleW`;
  - the plain delete, which needs a read-only file's attribute cleared
    first;
  - the plain rename, which replaces neither an empty directory nor a
    read-only file, and lets a directory replace a file. So the
    destination is looked at first and Unix `rename`'s rules applied:
    two steps instead of one. A file open elsewhere is not replaced
    there.
- **What the volume keeps.** The root check (`check_root`) now also says
  what the volume keeps (`Volume`), and the receiver keeps it in
  `Families`. On exFAT and FAT32 the receiver takes each incoming time
  as Windows stores it there (`fat_time`: steps of 2 s, rounded up,
  clamped to 1980-01-02..2107-12-30, inside the range Windows takes in
  every time zone). The comparison stays exact and a second run is quiet.
- **Links.** On exFAT and FAT32 a hard link (`-H`) is made as a copy. A
  symlink fails by itself, in words.

Today `check_root` accepts NTFS, ReFS, exFAT and FAT32 on a fixed or
removable disk or a RAM disk, and refuses the rest (network shares,
mapped drives, optical drives, FAT12 and FAT16) with
`ROOT is not on a local NTFS, ReFS, exFAT or FAT32 volume`.

Open, as recorded: FAT32 keeps local time, so a change to or from
daylight saving time shifts the times Windows reports there by an hour,
and the next run takes those files as changed. Cost if wrong: the
fallbacks are in `crates/irsync-platform/src/windows.rs` and the time
rule in `crates/irsync-engine/src/session/family.rs`.

### 9. Windows system calls go through small trusted crates (2026-11-23 onwards)

These four entries were decisions 27 to 30 (R27 to R30) in
`SUPPLY_CHAIN_DECISIONS.md`. The first uses were in `fileset` and
`filegen` (step 1: [#262](https://github.com/irsync-dev/irsync/pull/262), [#265](https://github.com/irsync-dev/irsync/pull/265), [#267](https://github.com/irsync-dev/irsync/pull/267)); `irsync` joined
with [#273](https://github.com/irsync-dev/irsync/pull/273). All four are built only for Windows.

**`winapi-util` reads a file's identity** (decision 27, 2026-11-23,
`fileset` and `filegen`, version 0.1.11). `fileset` records each
file's file index, volume serial number and link count, as it records
inode, device and link count on Unix. `filegen` reads the same for its
hard-link bookkeeping and its post-step stats.
`winapi-util::file::information` reads all three from an open handle
with no `unsafe` of ours. Why this crate: it was already in
`Cargo.lock` (through `walkdir` and `same-file`), is a thin safe
layer over `windows-sys`, and is maintained by Andrew Gallant
(BurntSushi), who also maintains `walkdir` and `ripgrep`. Cost if
wrong: one call to replace with a `windows-sys` call and a
`// SAFETY:` comment.

**`windows-sys` for the calls no safe crate makes** (decision 28,
2026-11-23, version 0.61.2).

- `fileset` reads the NTFS change time and a reparse point's tag with
  `GetFileInformationByHandleEx`, in
  `crates/fileset/src/platform/windows.rs`. The standard library does
  not expose the change time, which `fileset` records as `ctime`, as
  on Unix. No comparison tier uses it and `update` does not decide by
  it: a file is hashed again when its size, mtime or file identity
  differ.
- `filegen` reads a reparse point's tag the same way, and punches holes
  with `DeviceIoControl` (`FSCTL_SET_SPARSE`,
  `FSCTL_SET_ZERO_DATA`), in
  `crates/filegen/src/platform/windows.rs`.
- Since 2026-11-24 `irsync` uses it too. Its open directory works on
  handles, through the native calls (`Wdk`) the standard library also
  uses in `remove_dir_all` on Windows: `NtCreateFile` relative to a
  directory handle, `NtQueryInformationFile`, `NtSetInformationFile`
  (rename, hard link and delete by handle), `NtQueryDirectoryFile` and
  `NtFsControlFile` (reading and setting a reparse point), plus
  `RtlNtStatusToDosError` and `WaitForSingleObject`. Every `unsafe`
  block of it is in `crates/irsync-platform/src/windows/native.rs`, one
  per call.
- Why this crate: it is Microsoft's own generated binding to the Win32
  API (the `windows-rs` project), with no code beyond the declarations,
  and 0.61.2 was the newest version already in `Cargo.lock`, so no new
  copy came in.
- Cost if wrong: a binding generated wrong would be wrong for much of the
  Rust ecosystem too; each block's comment lists what its soundness rests
  on.

The feature lists have grown since the entry was written. Today
(`Cargo.toml` of each crate; the workspace asks for `windows-sys`
`0.61`):

| Crate | `windows-sys` features |
| --- | --- |
| `fileset` | `Win32_Foundation`, `Win32_Storage_FileSystem`, `Win32_System_IO`, `Win32_System_Ioctl`, `Win32_System_SystemServices` |
| `filegen` | those, and `Win32_System_WindowsProgramming` |
| `irsync-platform` | `Wdk_Foundation`, `Wdk_Storage_FileSystem`, `Wdk_System_SystemServices`, `Win32_Foundation`, `Win32_Media`, `Win32_Security`, `Win32_Storage_FileSystem`, `Win32_System_IO`, `Win32_System_Ioctl`, `Win32_System_SystemServices`, `Win32_System_Threading`, `Win32_System_WindowsProgramming` |
| `irsync-stress` | `Win32_Foundation`, `Win32_Storage_FileSystem` (since [#559](https://github.com/irsync-dev/irsync/pull/559), 2026-12-09) |

`Win32_Media` came with `timeBeginPeriod` (see "Later additions"),
`Win32_System_WindowsProgramming` with the drive kinds `GetDriveTypeW`
answers (`DRIVE_FIXED` and the rest), for the root check.

**`cpu-time` for a thread's CPU time** (decision 29, 2026-11-23,
`fileset`, version 1.0.0). `fileset` measures the CPU time each
hashing thread spends on a file, for the progress line; on Unix it reads
`CLOCK_THREAD_CPUTIME_ID`. `cpu_time::ThreadTime` wraps
`GetThreadTimes`, so we write no `unsafe` for it. Why this crate: it
is small, has no dependencies beyond `libc` and `winapi`, both already
in `Cargo.lock`, and does this one thing. It is maintained by Paul
Colomiets (tailhook); its last release is from 2019, which for a wrapper
over a stable system call is not a worry by itself. Cost if wrong: if it
is abandoned with a bug, the replacement is one `windows-sys` call
(`GetThreadTimes`) in `platform/windows.rs`.

**`ctrlc` for Ctrl-C** (decision 30, 2026-11-23, `filegen`, version
3.5). `filegen` stops a run cleanly on an interrupt: the step in flight
finishes, the state is saved, and it exits with 130; a second interrupt
exits at once. On Unix it installs SIGINT and SIGTERM handlers through
`nix`; on Windows `ctrlc` registers a console control handler, so we
write no `unsafe` for it. Its handler receives every console event
(Ctrl-C, Ctrl-Break, closing the console window, logoff, shutdown) and
does not say which arrived, so the log names each one `Ctrl-C`. For
Ctrl-C and Ctrl-Break the process carries on and saves its state; for
close, logoff and shutdown Windows ends the process shortly after the
handler returns, so a state save is not guaranteed there. Why this crate:
it is the common choice for this one job, small, and on Windows depends
only on `windows-sys` 0.61, already in `Cargo.lock`. It is maintained
by Antti Keränen (Detegr). Cost if wrong: the replacement is one
`SetConsoleCtrlHandler` call through `windows-sys`, with a
`// SAFETY:` comment.

Pin history: `ctrlc` was pinned to 3.5.2 at first, because 3.5.3 was
under a week old on 2026-11-23. Since 3.5.3 it takes the same `nix`
0.32 as the rest of the workspace, and the pin went on 2026-12-09
([#562](https://github.com/irsync-dev/irsync/pull/562)). `Cargo.lock` holds 3.5.4 today.

`irsync` itself uses neither `ctrlc` nor `cpu-time` nor
`winapi-util`: it stops through tokio's Windows signals, and the rule
test bans `winapi_util` outside the platform crate.

## Consequences

### What gets better

- irsync runs on Windows 10 version 1809 or later and Windows Server 2019
  or later, on x86_64 and ARM64, as client and daemon, and syncs with
  Linux and macOS in both directions.
- A new platform is one new file in one crate. No other crate can call
  the system by accident: a test fails.
- The rules of a mixed session are in one file, and a test on any system
  can play the other family.
- Between two Unix sides nothing changed.

### What gets worse, or harder

- The copy between Unix and Windows is lossy. From Windows to Unix,
  `-p` sets `0644` and `0755` on every run, which takes the execute
  bit off scripts. Owners and groups are never carried. Special files are
  skipped.
- The protocol version went up with the platform field, so client and
  daemon had to be updated together.
- The native calls are `unsafe` and outside Miri's reach. Only review
  and tests on real volumes cover them.
- Junctions, mounted folders and cloud placeholders in a source are
  skipped. A OneDrive folder with Files On-Demand may be mostly skipped.
- A name that differs only by case from a sibling fails on Windows, also
  for a rename by case only.
- Two Unix safety checks have no Windows counterpart yet (see "Open
  points").

### Risks

- **A wrong reading of a native call.** Reduced by one small function per
  call with a `// SAFETY:` comment, and by the attack tests on real
  NTFS in CI. One behaviour is observed, not documented by Microsoft:
  Windows lets a reparse point be set on an empty directory that irsync
  holds open; every operation through the held handle then fails in the
  kernel, and nothing is redirected.
  `crates/irsync-platform/src/dir_tests/windows.rs` pins it (seen on
  Windows 11 26200, [#273](https://github.com/irsync-dev/irsync/pull/273)).
- **Drift between the design and the code.** The docs pull request
  ([#404](https://github.com/irsync-dev/irsync/pull/404)) listed eight places where the pages follow the code, not the design.
  The planned review of the whole port against its design never ran; [#418](https://github.com/irsync-dev/irsync/issues/418) tracks it.
- **A small dependency goes stale** (`cpu-time`'s last release is from
  2019). Each has a written one-call replacement.

### Open points

- **Who can read the config, key and passphrase files is not checked on
  Windows, and a daemon run elevated is not refused.** The Unix checks
  have no Windows counterpart yet (NTFS security descriptors, a later
  step). `unsafe_config_allowed` changes nothing there.
- **8.3 short names.** When the Windows CI first ran all of irsync
  ([#378](https://github.com/irsync-dev/irsync/pull/378)), it found that an export configured with a short name
  (`C:\Users\RUNNER~1`) refused a request in the long spelling. The
  fix matched only short names with a `~`. A short name set by hand
  without one was still refused: safe, but wrong ([#395](https://github.com/irsync-dev/irsync/issues/395)). [#486](https://github.com/irsync-dev/irsync/pull/486)
  (2026-12-04) fixed that with `long_path_name` in the platform crate,
  and the limit left the book's limitations page.
  The review of the whole port ([#418](https://github.com/irsync-dev/irsync/issues/418)) then found the same gap in the
  receiver: a new name from the peer that was another entry's short
  name was written through into that entry
  ([#1232](https://github.com/irsync-dev/irsync/issues/1232)). The planner now looks a new name up in its directory
  where names may alias, and refuses one the directory answers to but
  does not list.
- **The special-files warning is not repeated** when a session whose plan
  was complete resumes; the next run shows it.
- **`process_cpu_seconds_total`, `process_max_resident_memory_bytes` and
  `process_minor_page_faults_total` are 0 on Windows:** `sysinfo` gives
  the sum of user and kernel time and the current memory there, but not
  the split or the peak, so the platform crate reports no usage at all on
  Windows. The page-fault metric came later (see
  [ADR-0023](ADR-0023-telemetry-spans-metrics-sinks.md)) and reads 0 for
  the same reason.
- **The link repair at the end of a resumed session has no test** (from
  decision 7).
- **FAT32 and daylight saving time** (from decision 8).
- **A real sync between a Mac and a Windows machine** has not been done.
  The run before the docs merged
  ([#400](https://github.com/irsync-dev/irsync/issues/400)) was between Linux
  and Windows instead, on 2026-11-29: a daemon on each side, push and pull
  both ways with `-a` and `-aH`. Each direct copy was compared by a
  listing (type, size, mtime, SHA-256, link target); `fileset` checked
  only the two round trips, because it could not yet compare across Unix
  and Windows ([#408](https://github.com/irsync-dev/irsync/issues/408)).
  Everything matched the limitations page.
  [#417](https://github.com/irsync-dev/irsync/issues/417) records that run and
  tracks the Mac run.
- **The whole-port review** ([#418](https://github.com/irsync-dev/irsync/issues/418)), as above.
- **chown paths are untested** (they need root). This was a deferred
  minor of version one, with "macOS compiled only in CI".
- **The stress harnesses on Windows.** They build and pass their unit
  tests there since [#559](https://github.com/irsync-dev/irsync/pull/559) ([#550](https://github.com/irsync-dev/irsync/issues/550)), and run with their end-to-end
  tests since [#553](https://github.com/irsync-dev/irsync/issues/553) ([#549](https://github.com/irsync-dev/irsync/issues/549)).
- **Later steps.** Step 3: modes, owners, case clashes, special files,
  and a link's kind carried in the protocol. Step 4: NTFS metadata, and
  the checks of who can read a key or config file; also what to do with
  cloud placeholders and other reparse points that carry data, which are
  treated as links here and never followed. Step 5: the service, a
  control channel with reload, elevation handling, onboarding. Release
  files for Windows have shipped since ([#507](https://github.com/irsync-dev/irsync/pull/507); [#369](https://github.com/irsync-dev/irsync/issues/369) is still
  open).

## Impact

- **Users:** irsync runs on Windows. `irsync pair` and
  `irsync ssh-setup` are refused there with exit code 2. The daemon is
  restarted to apply `[daemon]` changes. A root that is not on a local
  NTFS, ReFS, exFAT or FAT32 volume is refused at the start. The
  limitations page lists the rest.
- **Wire protocol:** `Hello.platform` and `HelloAck.platform`, both
  required; `PROTOCOL_VERSION` went from 9 to 10. Warnings from a
  daemon travel back to the client (`SessionDone.warnings`, and the
  `foreign_links` counts of the listing). An older client and a newer
  daemon cannot talk.
- **Stored state:** on Windows the config is in `%APPDATA%\irsync`, the
  state in `%LOCALAPPDATA%\irsync`, the client key in
  `%USERPROFILE%\.irsync`. On Unix the config now follows
  `XDG_CONFIG_HOME`, and nothing is put under the current directory
  when there is no home. The file
  lock on Windows takes one byte far past the end, so the locked file
  stays readable; file formats did not change.
- **Security:** containment on Windows is as on Unix
  ([ADR-0014](ADR-0014-receiver-write-containment.md)). No owner is
  taken from a side that has none. Links to network or device paths are
  never made. The two unchecked gaps are named above.
- **Platforms:** Linux, macOS and FreeBSD behave as before. Windows on
  x86_64 and ARM64 with the MSVC toolchain; no GNU toolchain, no 32-bit.
- **Dependencies:** `windows-sys` (more features), and for the test
  tools `winapi-util`, `cpu-time` and `ctrlc`, all Windows-only.
  `irsync-platform` also takes `jiff` on Windows for the local time
  zone; it was already in the workspace.
- **Performance:** the receiver's window of open files is fixed on
  Windows (`HANDLE_WINDOW` in
  `crates/irsync-platform/src/windows/process.rs`). See also "Later
  additions" for the timer.
- **Documentation:** `book/src/reference/limitations.md` ("Windows" and
  "Between Unix and Windows"), `book/src/reference/files-and-state.md`,
  `book/src/reference/protocol.md`, and "The platform module" in
  `book/src/contributing/testing.md` ([#404](https://github.com/irsync-dev/irsync/pull/404)).

## Implementation

The port went in as six pull requests, in the order the design set:

1. [#270](https://github.com/irsync-dev/irsync/pull/270) (2026-11-24): the platform module on Unix. `Dir`, errors
   by meaning, everything moved, no behaviour change. It carried the
   design.
2. [#273](https://github.com/irsync-dev/irsync/pull/273) (2026-11-24): the Windows platform file and the name
   conversion. `irsync` builds on Windows; 1039 of 1424 tests passed
   there. 266 tests that need modes, owners, FIFOs, signals, rsync or the
   ssh fixtures became `#[cfg(unix)]`; no test body changed.
3. [#291](https://github.com/irsync-dev/irsync/pull/291) (2026-11-28): receiver, deleter, scanner and daemon paths on
   Windows: names, case, files in use, roots.
4. [#373](https://github.com/irsync-dev/irsync/pull/373) (2026-11-28): the platform field and the mixed-session
   rules.
5. [#376](https://github.com/irsync-dev/irsync/pull/376) (2026-11-28): process handling, file locations, refused
   features.
6. [#378](https://github.com/irsync-dev/irsync/pull/378) (2026-11-29): CI checks all of irsync on Windows.
   [#404](https://github.com/irsync-dev/irsync/pull/404) (2026-11-29, [#400](https://github.com/irsync-dev/irsync/issues/400)): the book, and the rulings R49 to
   R54.

Points the design left to the builder, and how they came out:

- How a root is checked: `check_root` reads the file system's name
  through the open directory and the drive's kind from its final path.
- The fixed window on Windows: `4 * 4096 + 256` handles.
- The retry for *in use*: about a second, in
  `crates/irsync-engine/src/fs/transient.rs`.
- The daemon's stop also covers the console being closed.
- The time zone is read through `jiff`; the host name comes from
  `COMPUTERNAME`.
- The capture tap is ported, not refused: the recorder's tests in
  `crates/irsync-engine/src/net/tap/capture.rs` and
  `crates/irsync/tests/capture.rs` run on Windows too. Only the checks of
  the capture file's mode are Unix-only.

Later additions to the platform layer:

- **Type-checking every platform from one machine**
  (`tools/ci.sh typecheck`, `tools/typecheck-targets`): [#292](https://github.com/irsync-dev/irsync/pull/292),
  [#305](https://github.com/irsync-dev/irsync/pull/305) ([#304](https://github.com/irsync-dev/irsync/issues/304)), [#471](https://github.com/irsync-dev/irsync/pull/471), [#473](https://github.com/irsync-dev/irsync/pull/473) ([#368](https://github.com/irsync-dev/irsync/issues/368)), [#482](https://github.com/irsync-dev/irsync/pull/482)
  ([#478](https://github.com/irsync-dev/irsync/issues/478)). It runs clippy for Linux musl, macOS, FreeBSD and Windows,
  x86_64 and arm64 each.
- **A fix after the port:** [#401](https://github.com/irsync-dev/irsync/pull/401) broke the Windows tests on `main`
  ([#405](https://github.com/irsync-dev/irsync/issues/405)); [#406](https://github.com/irsync-dev/irsync/pull/406) repaired them.
- **The timer resolution.** At Windows' default timer of about 15.6 ms a
  Windows sender ran at about 4 MB/s where Linux reached 30 MB/s
  ([#416](https://github.com/irsync-dev/irsync/issues/416)). [#495](https://github.com/irsync-dev/irsync/pull/495) raises the resolution to 1 ms
  (`raise_timer_resolution`). It is a kludge; [#496](https://github.com/irsync-dev/irsync/issues/496) tracks its
  removal.

### How we know it works

- `crates/irsync-platform/src/dir_tests.rs` tests each `Dir` operation
  on every platform; `crates/irsync-platform/src/dir_tests/windows.rs`
  adds junctions, names the Win32 layer refuses, files held open, long
  paths.
- The attack tests swap a directory for a link while operations run below
  it, on Unix with a symlink, on Windows with a junction, which needs no
  privilege ([ADR-0014](ADR-0014-receiver-write-containment.md)). They
  get 90 s on Windows; [#493](https://github.com/irsync-dev/irsync/issues/493) tracks one that misses that limit under
  load.
- `crates/irsync/tests/windows.rs` runs real syncs on Windows: long
  paths, `CON`, names ending in a dot or space, lone surrogates, a
  refused name, case-only clashes, held and read-only files, junctions
  under `--delete`, roots, link kinds, the key location, the refused
  ssh commands, Ctrl-Break, the daemon lock, no reload.
- `crates/irsync/tests/mixed.rs` runs mixed sessions in one process on
  every platform, with one side told to act as the other family.
- `crates/irsync/tests/volumes.rs` runs on real volumes named by
  `IRSYNC_TEST_REFS`, `IRSYNC_TEST_EXFAT` and `IRSYNC_TEST_FAT32`.
  CI has none, so they skip there. They passed on a ReFS, an exFAT and a
  FAT32 drive ([#504](https://github.com/irsync-dev/irsync/pull/504)).
- Tests that need a symlink skip, with a line that starts `skipping:`,
  when the user may not create symlinks, and fail when `CI` is set.
- CI's `windows` job (`windows-latest` and `windows-11-arm`) runs
  `tools/ci.sh check` and blocks a merge since [#378](https://github.com/irsync-dev/irsync/pull/378). It ends with a
  smoke run: `filegen` makes a tree, `irsync` pulls it from a daemon
  on loopback, and `fileset check` compares the copy with the tree's
  manifest. On Windows ARM64 the first full run passed 2418 tests, none
  skipped.
- Miri runs irsync's name conversion (`irsync-platform --lib wtf8::` in
  `tools/ci.py`).
- Unix regression: `tools/ci.sh check` on Linux and macOS in CI. The
  design also asked for the hand-started FreeBSD workflow before the last
  pull request merged. That run, on the docs branch on 2026-11-29, failed
  for a reason outside the port: the FreeBSD VM had no uv since
  [#402](https://github.com/irsync-dev/irsync/pull/402)
  ([#410](https://github.com/irsync-dev/irsync/issues/410)).
  [#404](https://github.com/irsync-dev/irsync/pull/404) merged without it. The
  workflow passed an hour later on the branch that fixed the VM
  ([#414](https://github.com/irsync-dev/irsync/pull/414)), which held the whole
  port, and again on 2026-12-09
  ([#574](https://github.com/irsync-dev/irsync/issues/574)).

### When to revisit

- When step 3 or 4 of the Windows work starts: the simple rules of
  decision 3, the owner rule and the link-kind rule are meant to be
  replaced there.
- When a Windows service is built: reload (decision 6) and the elevation
  check belong with it.
- If one of the small crates is abandoned or a second version of
  `windows-sys` would come in for our crates.
- If another file system or a network share must be a root.

## References

- `crates/irsync-platform/src/lib.rs`: the interface (`Platform`,
  `Cause`, `Volume`, `Locations`).
- `crates/irsync-platform/src/windows/native.rs`: every native call.
- `crates/irsync-engine/src/session/family.rs`: the rules of a mixed
  session.
- `crates/irsync/tests/platform_rule.rs`: the rule test.
- `book/src/reference/limitations.md`: what a user sees on Windows.
- `book/src/contributing/testing.md`, "The platform module".
- [ADR-0014](ADR-0014-receiver-write-containment.md): containment and
  `Dir`'s safety argument (R49).
- [ADR-0036](ADR-0036-test-tools-on-windows-and-cross-platform.md): the
  test tools on Windows (step 1) and checks across platforms.
- [ADR-0030](ADR-0030-dependencies-and-pinned-tools.md): how a
  dependency is admitted.
- [ADR-0038](ADR-0038-one-job-per-crate.md): the crate split that made
  the platform module a crate.

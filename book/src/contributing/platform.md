# The platform crate

Every call irsync makes into the operating system is in
[`irsync-platform`](../../../crates/irsync-platform/src). The rest of the
code asks this crate, and never the system itself. So irsync's logic is
written once for every system, and a new system means new code here and
nowhere else. [ADR-0010](../../../docs/adr/ADR-0010-windows-port-and-platform-crate.md)
says why it was built this way, and
[ADR-0014](../../../docs/adr/ADR-0014-receiver-write-containment.md) why
every write goes through a directory held open.

## What is in it

[`lib.rs`](../../../crates/irsync-platform/src/lib.rs) holds the interface
and the types every system shares. [`unix.rs`](../../../crates/irsync-platform/src/unix.rs)
and the folder [`unix/`](../../../crates/irsync-platform/src/unix) hold
the Unix code, [`windows.rs`](../../../crates/irsync-platform/src/windows.rs)
and [`windows/`](../../../crates/irsync-platform/src/windows) the Windows
code. Only one of the two is built, and `lib.rs` re-exports it, so a
caller writes `platform::cause(&e)` on every system.

At its centre is `Dir`, a directory held open. Everything irsync does below a
root goes through one, by a single name: open or create a subdirectory or
a file, stat, read a link, list, remove, rename and hard link into another
`Dir`, make a symlink, set a time, and on Unix a mode, an owner, a FIFO or a
device. No operation takes a path of more than one name, and none follows
a link. On Unix it is the `openat` family. On Windows it is a handle from
`NtCreateFile` relative to the directory's handle, with reparse points
never followed, and rename, delete and link act on handles. A handle keeps
pointing at its directory whatever happens to the name, so the safety
reasoning is the same on both. Walking a relative path below a root is in
the engine's [`fs/safe.rs`](../../../crates/irsync-engine/src/fs/safe.rs),
written once for both on top of `Dir`.

Errors come back as meanings that callers match on (`Cause`: link
refused, not there, in use and so on), not as error numbers. A caller asks
`platform::cause(&e)` and never looks at `raw_os_error`.

`Platform` answers what the rest of the code asks about the system it runs
on, such as whether files carry permissions (`has_modes`). The other end of a
session states its own kind in the handshake, and the engine's
[`session/family.rs`](../../../crates/irsync-engine/src/session/family.rs)
decides what to do when the two differ.

Besides `Dir`, the crate holds the other things that differ by system:
cloning a file, positional reads and writes, locking a file, the
private folders irsync keeps its state in, starting the daemon in the
background, process usage, and UDP buffer sizes. [`wtf8.rs`](../../../crates/irsync-platform/src/wtf8.rs)
and [`paths.rs`](../../../crates/irsync-platform/src/paths.rs) turn the
system's names into the bytes that travel on the wire, and back.

## The rule

[`platform_rule.rs`](../../../crates/irsync/tests/platform_rule.rs) holds
the other crates to it. It fails when:

- a file of another crate, in `src/` or `tests/`, names `nix`, `libc`,
  `std::os::unix`, `std::os::windows`, `std::os::fd`, `windows_sys` or
  `winapi_util`. The shared test helpers in `tests/common` are the
  exception;
- another crate lists `nix`, `libc`, `windows-sys` or `winapi-util` as a
  dependency;
- a file in the `src/` of another crate names `target_os`.

`filegen`, `fileset` and the two stress harnesses are left out. They
make their own system calls, and stand outside irsync's crates on purpose.

The `target_os` ban means that code which behaves differently by system
asks a question of the platform crate, by name, instead of testing the
system itself: `platform::tar_writes_xattrs()`, `platform::FD_COUNT`,
`Platform::has_modes`. The name says what the difference is, so the code
that uses it reads as a reason, and the next system only has to answer the
question. Tests may still be switched on or off by system with
`#[cfg(target_os = ...)]`.

## What belongs here

Put code in the platform crate when it:

- calls the operating system through anything but the plain, portable
  `std` API;
- behaves differently on one system, even when `std` would compile
  everywhere. Give the difference a name and put the answer here;
- needs `unsafe`. The other crates deny `unsafe` code; here each
  `unsafe` block has a `// SAFETY:` comment that says why the call is
  sound. The Windows code keeps all of its `unsafe` blocks in
  [`windows/native.rs`](../../../crates/irsync-platform/src/windows/native.rs),
  one small function per native call.

Keep it out of the platform crate when it is logic that holds on every
system. Such code goes in the engine, on top of the crate's functions, as
`fs/safe.rs` sits on top of `Dir`. A function here does one thing the
system offers, and leaves the decisions to its caller.

## Adding a platform, or a call

A new call gets a function in both `unix.rs` and `windows.rs` with the
same signature, and a test in [`dir_tests.rs`](../../../crates/irsync-platform/src/dir_tests.rs),
which runs on every system. When one system has nothing to do, its
function does nothing, or returns an answer that says so; it does not
leave the caller to check the system first.

The Unix systems share `unix.rs`. Inside the crate they may differ by
`#[cfg(target_os = ...)]`, as Linux, macOS and FreeBSD do where their
calls differ. A system that is neither Unix nor Windows would get a
module of its own beside the two, picked in `lib.rs`.

Every system irsync builds for is listed in
[`tools/typecheck-targets`](../../../tools/typecheck-targets), and
`tools/ci.sh typecheck` runs clippy for each of them from one machine.
Run it after any change here: it finds what does not compile on a system
you are not on. Add a new system to that file too; `tools/dev-setup.sh`
then installs its Rust target. A system's tier
([ADR-0043](../../../docs/adr/ADR-0043-target-tiers.md)) says whether CI
also runs its tests.

## Its tests

[Tests of the platform crate](testing.md#tests-of-the-platform-crate)
lists them: the tests of each `Dir` operation on every system, the attack
tests that swap a directory for a link while an operation runs below it,
and the tests of a session between a Unix side and a Windows side. The
attack tests must pass on Linux, macOS and Windows.

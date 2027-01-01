# Testing

This page is the start of the testing pages. For the case made to users, that
a finished sync leaves the destination exactly like the source under the
conditions stated there, and what backs it, see [How we verify irsync's correctness](../explanation/correctness.md).
This section is for people who change irsync and need to know which test to
add or run.

## The layers

There are four layers. They go from fast and narrow to slow and broad.

1. **Engine tests.** Each runs a sender and a receiver inside one test
   process and checks the result. They live in [`crates/irsync/tests/`](../../../crates/irsync/tests) and
   run with `cargo test`. With the `test-hooks` feature (see [Cargo
   features](#cargo-features)) a test can inject a fault, slow a step or read
   the receiver's event log. They catch logic bugs in one feature: the
   planner, the receiver, deletes, resume, filters. Reach for them first. A
   fix without one is not finished.
2. **The loopback stress loop.** [`irsync-stress`](stress.md) changes a
   source tree with [filegen](filegen.md), syncs it, and checks the copy with
   `fileset check`, over and over. It catches what no one thought to write a
   test for: odd mixes of files, renames, links, long names and big trees. It
   takes minutes.
3. **netstress.** [`irsync-netstress`](netstress.md) runs the same loop
   through a simulated bad network: slow, lossy, and cut for up to a minute.
   It catches bugs in sessions, reconnect, resume and the transport. It takes
   many minutes and needs its own build.
4. **Campaigns.** [Hunting bugs](bug-hunting.md) turns the stress loop into
   a search: many seeds, with the settings aimed at one part of irsync per
   row of a matrix. It catches the bugs a default run is too gentle to hit. It
   takes hours, so run it before a release or after a risky change, not on
   every push.

## Which test for which change

| You changed | Add or run |
| --- | --- |
| The receiver, the planner, delta or chunk handling | An engine test in [`crates/irsync/tests/`](../../../crates/irsync/tests). Existing ones to extend: [`tests/delta.rs`](../../../crates/irsync/tests/delta.rs), [`plan.rs`](../../../crates/irsync/tests/plan.rs), [`recv.rs`](../../../crates/irsync/tests/recv.rs), [`inplace.rs`](../../../crates/irsync/tests/inplace.rs), [`content_equal.rs`](../../../crates/irsync/tests/content_equal.rs). See [Receiving a changed file](#receiving-a-changed-file). |
| Deletes, filters or options | An engine test: [`delete.rs`](../../../crates/irsync/tests/delete.rs), [`filter.rs`](../../../crates/irsync/tests/filter.rs), [`filters_e2e.rs`](../../../crates/irsync/tests/filters_e2e.rs), [`push_options.rs`](../../../crates/irsync/tests/push_options.rs). |
| Code that walks or writes the tree: scan, index, metadata, links, renames | An engine test, then a stress run in both directions: `irsync-stress --direction push` and `--direction pull`. |
| A call into the operating system, or a `Dir` operation | A test in [`dir_tests.rs`](../../../crates/irsync-platform/src/dir_tests.rs), which runs on every platform, and in [`dir_tests/windows.rs`](../../../crates/irsync-platform/src/dir_tests/windows.rs) for what only Windows has. See [Tests of the platform crate](#tests-of-the-platform-crate). |
| What a session does between Unix and Windows | An engine test in [`mixed.rs`](../../../crates/irsync/tests/mixed.rs), or in [`windows.rs`](../../../crates/irsync/tests/windows.rs) when it needs a real Windows disk. |
| Sessions, reconnect, resume or the transport | An engine test ([`resume.rs`](../../../crates/irsync/tests/resume.rs)), then a netstress run, for example `--profile 4g-vehicle`. |
| Anything risky, or something a default stress run barely touches (hard links, sparse files, odd timestamps, huge listings) | A row of the [campaign matrix](bug-hunting.md#the-campaign-matrix), run with [`matrix.sh`](../../../crates/irsync-stress/tools/matrix.sh). |

A bug that stress or netstress finds should end as an engine test that fails
before the fix and passes after it. The stress run found the bug; the engine
test keeps it from coming back. CI runs the whole test suite on every
push, which includes the engine tests and a short end-to-end test of each
rig. The long stress, netstress and campaign runs are done by hand.

For everyday work, run the suite with the features CI uses:

```sh
cargo test -q --workspace --all-features --no-fail-fast
```

This skips five slow network-fault tests (marked `#[ignore]`) in
[`e2e.rs`](../../../crates/irsync-netstress/tests/e2e.rs). They run the real fault binaries on real
time, take a few minutes together, and the first run also builds those
binaries. The check to run
[before pushing](setup.md#before-pushing) is `tools/ci.sh quick`, which runs
only the tests closest to the change. The full regression, which CI uses,
runs the five too:

```sh
tools/ci.sh check
```

`tools/ci.sh check` also runs `cargo package`, which reads the crates.io
index, so it needs the network. Just before, it runs `cargo clean -p` on
every workspace crate: cargo takes a packed crate of an unchanged version
to be unchanged, and would otherwise build on what an earlier pack
compiled. For the same reason it removes the crates an earlier pack of
this worktree unpacked into `~/.cargo/registry/src`. On GitHub the pack
builds in a folder under `RUNNER_TEMP`, outside `target/`, so that what
it compiles stays out of the Rust cache. It does not run it on Windows, where the
second build fills the disk of GitHub's runner, nor on GitHub's slow macOS
runner. On GitHub only the arm64 Linux job packs: the result is the same
on both Linux jobs, and the x86_64 one is most often the one a run waits for.

With plain `cargo test`, `-- --include-ignored` adds them. No other test is
ignored, so it adds exactly these five.

On Windows, CI builds and tests the whole workspace, with the same
command. The stress harnesses pass their unit tests there; their
end-to-end tests need Unix still:

```sh
cargo test -q --workspace --all-features --no-fail-fast
```

There, `tools/ci.sh check` in Git Bash is the full regression
([Windows](setup.md#windows)). The Unix-only tests are behind
`#[cfg(unix)]`.

The syncs through the fault layer in [`netsim.rs`](../../../crates/irsync/tests/netsim.rs) are
not ignored, though they need minutes of network time: they run client
and daemon in one process on tokio's paused clock, over an in-memory
network (`with_netsim` in [`crates/irsync/tests/common`](../../../crates/irsync/tests/common)). Whenever every
task waits on a timer, the clock jumps to the next one, so they finish in
about a second. Write a new test of irsync through the fault layer that
way. A test that runs the real fault binaries is ignored like the five.

The profile's outages come on a timetable, or after enough traffic. To
lose packets at a moment the test picks, call `cut_link_from` (in the
same file) with an endpoint's address and a length of time: everything
that endpoint sends is dropped for that long, starting now. The tests
in [`daemon_auth.rs`](../../../crates/irsync/tests/daemon_auth.rs) that
cut the daemon off while it answers use it.

That relies on everything with a deadline reading tokio's clock
(`tokio::time::Instant`), not `std::time::Instant`. irsync's reconnect,
`--bwlimit` and persistence timers do; telemetry and loops in blocking
threads keep the real clock, since paused time stands still there. So
does QUIC inside iroh, from 1.6.0 on
([n0-computer/iroh#4677](https://github.com/n0-computer/iroh/pull/4677)).
[Before pushing](setup.md#before-pushing) lists the other checks.

### Temporary folders

A test must leave no temporary folder behind: `tools/ci.sh check` fails when
the tests pass but one stays. `tempfile` removes a folder when it is dropped,
but says nothing when it cannot, and Windows does not let go of an index that is
still open. So drop the folder last:

- For a daemon that is a process of its own, put the `TempDir` field after it
  in the test's struct. Rust drops fields from the first to the last.
- In an async test, a task may use the index for a moment after the test's
  last line. Give the folder of an index or a daemon there to
  `until_test_ends` in
  [`testdir.rs`](../../../crates/irsync-platform/src/testdir.rs). It keeps the
  folder until the tasks are gone. The `Harness` in `tests/common` does this.
- When a test takes the access to a folder away (mode 000), give it back at the
  end, in the copy too.

The message names the test that left each folder. For that, `check` starts
every test through
[`own_temp_dir.rs`](../../../crates/irsync-stress/examples/own_temp_dir.rs),
which gives it a temporary folder of its own, `N`, and writes the test's name
into `N.test` beside it.

A run that fails keeps the tests' files in `irsync-` and eight characters in
the system's temporary folder. The next run in the same checkout removes them.

## Cargo features

- `otel` (on by default) builds the OpenTelemetry export. The clippy run
  with `--no-default-features` keeps the build without it compiling.
- `test-hooks` (tests only; irsync's dev-dependency on itself turns it on)
  adds the test fields of `SideHooks` ([`hooks.rs`](../../../crates/irsync-engine/src/session/hooks.rs)):
  injected faults, slowed steps, a cap on files in flight, and the
  receiver's event log, which [`tests/delta.rs`](../../../crates/irsync/tests/delta.rs) checks the
  order of steps against (see [Receiving a changed
  file](#receiving-a-changed-file) below).
- `netsim` builds the fault layer that `irsync-netstress` drives. It needs
  its own build; see [The fault build](netstress.md#the-fault-build).

To check by hand that a build without `otel` ignores the telemetry
settings:

```sh
OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318 \
  cargo run -p irsync --no-default-features -- -a src/ HOST:export/
```

stderr starts with `irsync: built without OpenTelemetry support; ignoring
[telemetry]`, and the sync runs as usual.

## Platform skips

Tests that create non-UTF-8 file names skip when the filesystem refuses the
name (APFS does); on Linux they always run. See "Context" in
[ADR-0010](../../../docs/adr/ADR-0010-windows-port-and-platform-crate.md).
The rsync comparison test skips without GNU rsync 3.1 or newer, and fails
instead when `CI` is set ([Requirements](setup.md#requirements)).

On Windows, a test that needs a symlink skips with a line that starts
`skipping:` when the user may not create symlinks, and fails instead when
`CI` is set, so CI cannot pass by skipping. Developer Mode, an elevated
process or the symlink privilege lets those tests run
([Windows](setup.md#windows)). Tests of POSIX-only behaviour (`chmod`,
`chown`, FIFOs, devices, extended attributes) are compiled on Unix only. A
test that needs a file nobody can read holds it open with sharing denied.

irsync on ReFS (Windows only), exFAT and FAT32 is tested on real volumes,
and only when `IRSYNC_TEST_REFS`, `IRSYNC_TEST_EXFAT` and `IRSYNC_TEST_FAT32` each name
a directory on such a volume, for example `R:\`. Each test checks that the
directory is on that file system, and fails when it is not. One whose
variable is not set prints a `skipping:` line and passes. CI's Windows
jobs look for a ReFS volume with 2 GB free and, if there is one, set
`IRSYNC_TEST_REFS` to a folder on it. The runner images have none so
far, nor an exFAT or FAT32 volume, so these tests skip on Windows in CI. On
Linux and macOS, CI makes a FAT32 and an exFAT image and mounts them (the
step "Make FAT32 and exFAT volumes" in
[`check.yml`](../../../.github/workflows/check.yml)); a Linux runner whose
kernel has no exFAT driver leaves that one out. The FreeBSD run makes a
FAT32 volume, in GitHub's VM and on the dedicated runners alike
([`freebsd-vm.sh`](../../../.github/scripts/freebsd-vm.sh)) and runs only
the tests of `dir_tests/fat.rs` on it: FreeBSD's kernel has no exFAT
driver. Beside them it runs the tests of
[`unix/udp.rs`](../../../crates/irsync-platform/src/unix/udp.rs), how FreeBSD
reports its UDP sockets; nothing else is tested there. The tests are
`every_operation_on_refs_exfat_and_fat32` in
[`dir_tests/windows.rs`](../../../crates/irsync-platform/src/dir_tests/windows.rs),
those in [`dir_tests/fat.rs`](../../../crates/irsync-platform/src/dir_tests/fat.rs)
on Unix, which hold what each system's driver answers (the volume the root
check finds, the error for a link, how a time is rounded), and those in
[`tests/volumes.rs`](../../../crates/irsync/tests/volumes.rs):

```sh
IRSYNC_TEST_REFS='R:\' IRSYNC_TEST_EXFAT='E:\' IRSYNC_TEST_FAT32='F:\' \
  cargo test -p irsync-platform -p irsync --all-features exfat_and_fat32
```

"Testing on other file systems" in [filegen](filegen.md) says how to make
such volumes on Windows. On Linux, `udisksctl` mounts an image without
root, and prints where:

```sh
truncate -s 64M fat32.img && mkfs.vfat -F 32 fat32.img   # or mkfs.exfat
udisksctl loop-setup -f fat32.img                        # prints /dev/loopN
udisksctl mount -b /dev/loopN
IRSYNC_TEST_FAT32=/run/media/$USER/... \
  cargo test -p irsync --all-features --test volumes
```

The daemon as a Windows service (ADR-0071) is tested by installing a real
one, which needs an admin and changes the machine. So
[`tests/windows_service.rs`](../../../crates/irsync/tests/windows_service.rs)
installs, starts, stops and removes the service only when
`IRSYNC_TEST_SERVICE=1`, once with the service's own virtual account and
once with a throwaway local user, and prints a `skipping:` line otherwise.
Its setup test also puts an older program in `%ProgramFiles%\irsync` and
checks that setup restarts a second service that ran it.
CI's x86_64 Windows job sets it; its runner runs as an admin. To run them
yourself, from an admin prompt:

```sh
IRSYNC_TEST_SERVICE=1 cargo test -p irsync --test windows_service
```

The macOS CI job leaves out [`backpressure.rs`](../../../crates/irsync/tests/backpressure.rs),
[`blocking_pool.rs`](../../../crates/irsync/tests/blocking_pool.rs) and [`e2e.rs`](../../../crates/irsync-netstress/tests/e2e.rs),
through the `ci-macos` profile in [`nextest.toml`](../../../.config/nextest.toml). The macOS runners
are slow and have 3 cores, and these tests take over a third of the test
time there, while the code they test works the same on every OS. Linux CI
runs them on every push, and a local run on a Mac runs them too. A test that
checks something macOS-specific belongs in none of these files.

The Windows CI jobs leave out `backpressure.rs` and `blocking_pool.rs` in
the same way, through the `ci-windows` profile: on `windows-latest` each
of their slow tests took over a minute, and that job is the slowest in CI. A
local run on Windows runs them. A test that checks something Windows-specific
belongs in neither file.

## Tests of the platform crate

[The platform crate](platform.md) says what it holds and which rule keeps
every system call in it. Its tests:

- [`dir_tests.rs`](../../../crates/irsync-platform/src/dir_tests.rs) tests each operation of `Dir` on every platform: that none
  follows a link and that each error has its meaning.
  [`dir_tests/windows.rs`](../../../crates/irsync-platform/src/dir_tests/windows.rs) adds what only Windows has: junctions, names the
  Win32 layer refuses, files held open by others, long paths.
- **The attack tests** swap a directory on the way for a link to a
  directory outside the root and back, many times a second, while an
  operation runs below it over and over. On Unix the link is a symlink, on
  Windows a junction, which needs no privilege. Each test goes on until it
  has seen its operation both succeed and be refused because of the link,
  so it cannot pass without meeting the attack, and nothing outside may be
  read, written or removed. They are in `dir_tests.rs` (`Dir` itself), in
  the `attack` module of [`containment.rs`](../../../crates/irsync/tests/containment.rs) (reads, writes, renames, deletes and
  the cleanup of temporary files below a root) and in the receiver's planner
  (`session/receiver/planner.rs`).
- [`mixed.rs`](../../../crates/irsync/tests/mixed.rs) runs sessions between a Unix side and a Windows side in
  one process: the test hook `SideHooks::local_family` makes the client or
  the daemon act as the other kind of system, so these run on every
  platform.
- [`windows.rs`](../../../crates/irsync/tests/windows.rs) holds the end-to-end tests that need Windows: case clashes,
  files in use, long and awkward names, junctions in a source, links,
  roots, the key's location, the refused ssh commands, Ctrl-Break and the
  daemon that does not reload.

## Workload and stress tools

Three crates in the workspace exist to test irsync: `filegen`,
`irsync-stress` and `irsync-netstress`. They are described in the layers
above and on their own pages: [filegen](filegen.md), [Stress
testing](stress.md) and [Network stress with netstress](netstress.md). None
of them links irsync; they drive it through its command line.
`irsync-netstress` reuses the `irsync-stress` crate's library. filegen also makes
reproducible trees for benchmarks ([Performance](performance.md#method)).

The end-to-end tests of `stress` and `netstress` run the real binaries.
`cargo test -p irsync-stress` does not build the other binaries it needs: run
`cargo build --workspace` first, or use `cargo test --workspace`. The
`netstress` end-to-end tests run only with `-- --include-ignored`; they
build the fault binaries into `target/netsim/debug` themselves the first
time, which takes a few minutes. `tools/ci.sh check` gives them the tests'
own build instead (`IRSYNC_NETSIM_BIN_DIR`, see
[Network stress](netstress.md)).

## Fuzzing

Fuzzing feeds a function millions of made-up inputs and watches for a
crash. The fuzzer, libFuzzer, keeps each input that reaches code no input
before it reached, and builds new inputs from those. The kept inputs are
the *corpus*.

What is fuzzed is the code that reads bytes from a peer or from another
program. There is one *target* (a small program around one entry point)
per file in [`fuzz/fuzz_targets/`](../../../fuzz/fuzz_targets):

| Target | What it reads | Checks beyond "no crash" |
| --- | --- | --- |
| `frame` | a stream of frames, through `read_body`, each decoded as every message type irsync reads off the wire | a decoded message encodes and decodes to the same value |
| `delta` | an old file and a `DataChunk`, rebuilt with `delta::decode` | `decode(encode(new, basis), basis) == new` |
| `glob` | a pattern and a path, split at a NUL byte, through `Glob::new` and `matches` | the match ends; a pattern with no wildcards matches itself |
| `manifest` | a file opened as `.fileset.sqlite` the way `fileset list` opens it, then every entry | none |
| `redb_manifest` | a file opened as `.fileset.redb` the same way, then every entry | none |
| `pbwalk` | bytes as a capture file, listed with `pbwalk --full`, unwrapped and as-is, then as one message and as a stream of messages | none |
| `relpath` | bytes given to `RelPath::new` | an accepted path is not absolute and has no empty, `.` or `..` component and no NUL |

A target fails on a panic, a crash, an input that takes over 10 seconds
or memory over 2 GiB.

[`fuzz/`](../../../fuzz) is a project of its own, outside the workspace. cargo-fuzz needs a
nightly Rust, so it builds with the nightly named in
[`fuzz/rust-toolchain.toml`](../../../fuzz/rust-toolchain.toml); everything else stays on the stable version.
[`dev-setup.sh`](../../../tools/dev-setup.sh) installs that nightly and cargo-fuzz. [`fuzz/`](../../../fuzz) has its
own [`Cargo.lock`](../../../fuzz/Cargo.lock). `cargo deny` does not check it, because those crates are
only built for fuzzing and never shipped.

[`fuzz/Cargo.lock`](../../../fuzz/Cargo.lock) follows the main [`Cargo.lock`](../../../Cargo.lock), so that the fuzzed code is
built with the same dependencies as the released code. After any change to
[`Cargo.lock`](../../../Cargo.lock), run:

```sh
tools/sync-fuzz-lock.sh
```

and commit both files. It writes [`fuzz/Cargo.lock`](../../../fuzz/Cargo.lock) again from a copy of
[`Cargo.lock`](../../../Cargo.lock). `tools/ci.sh check` runs `tools/sync-fuzz-lock.sh --check`
(except on GitHub's Windows runners, which leave it to the Linux run),
which fails if the two files have a crate at different versions, or if
[`fuzz/Cargo.lock`](../../../fuzz/Cargo.lock) is out of date. Neither needs the nightly.

To build every target and run each on its *seeds*, the inputs checked in
under `fuzz/seeds/<target>/`. The seeds of `pbwalk` and `manifest` are in
[`crates/pbwalk/testdata/fuzz-seeds/`](../../../crates/pbwalk/testdata/fuzz-seeds) and
[`crates/fileset/testdata/fuzz-seeds/`](../../../crates/fileset/testdata/fuzz-seeds) instead, because
tests of those crates read them too, and a published crate holds only its
own files:

```sh
tools/ci.sh fuzz-build
```

CI runs this on every pull request that changes code. The first build
takes a few minutes. To fuzz each target for five minutes:

```sh
FUZZ_SECONDS=300 tools/ci.sh fuzz
```

Without `FUZZ_SECONDS` it is one minute each. The corpus grows in
`fuzz/corpus/<target>/`, which git ignores, and the next run starts from
it. The nightly workflow ([`nightly.yml`](../../../.github/workflows/nightly.yml)) does the same
for ten minutes per target, every night, and keeps the corpus in the
Actions cache.

To run one target by hand until you stop it with Ctrl-C:

```sh
nightly=$(sed -n 's/^channel = "\(.*\)"/\1/p' fuzz/rust-toolchain.toml)
host=$(rustup run "$nightly" rustc -vV | sed -n 's/^host: //p')
cargo +$nightly fuzz run --target "$host" relpath \
    fuzz/corpus/relpath fuzz/seeds/relpath
```

`host` is your machine's target, as [`ci.sh`](../../../tools/ci.sh) finds it; this works on
Linux and on a Mac. Always pass it. Without it, the cargo-fuzz that
[`dev-setup.sh`](../../../tools/dev-setup.sh) downloads on Linux builds for musl, which the
address checks libFuzzer builds in do not support.

### Adding a target

1. Write `fuzz/fuzz_targets/NAME.rs` around one public function, and add a
   `[[bin]]` for it to [`fuzz/Cargo.toml`](../../../fuzz/Cargo.toml). If the function is private, add a
   small `#[doc(hidden)] pub` entry point rather than copying the code.
2. Put at least three real inputs in `fuzz/seeds/NAME/`: bytes the code
   reads in normal use, such as a real encoded message. Fuzzing then starts
   deep in the code, not at its first check. If a crate's own tests read
   them too, put them in that crate and name the folder in `CRATE_SEEDS`
   in [`ci.py`](../../../tools/ci.py).
3. Run it for a minute. libFuzzer's `cov:` number (how much code the
   inputs reach) must rise above its value on the `INITED` line, which is
   what the seeds alone reach. If it does not, the target misses the code.

[`ci.sh`](../../../tools/ci.sh) finds every file in [`fuzz/fuzz_targets/`](../../../fuzz/fuzz_targets).

### When a target fails

libFuzzer writes the failing input to `fuzz/artifacts/<target>/`. A failed
nightly run uploads that directory as the `fuzz-artifacts` artifact of the
run. To run the input again, with `nightly` and `host` set as above:

```sh
cargo +$nightly fuzz run --target "$host" relpath \
    fuzz/artifacts/relpath/crash-...
```

A crash in the nightly run is public. The repository is public, so anyone
can read the run's log and download its artifact. The log shows the input
too: libFuzzer prints a short input in hex and Base64, with the panic
message and the stack trace.

So first decide whether someone could exploit it: memory unsafety, a write
outside the destination tree, or a small input from a peer that makes
irsync use memory or CPU without bound. If it looks exploitable:

1. Download the artifact, then delete the whole run, not just the
   artifact: `gh run delete <run id>`.
2. Tell the maintainer privately, as
   [SECURITY.md](../../../SECURITY.md)
   says.
3. Do not open a public issue. Keep the input and any description of it
   out of issues, pull requests and commits.

Otherwise fix it like any bug, with a test in the crate's own tests that
fails before the fix. Add the input to the target's seeds too:
`fuzz-build` then keeps it fixed.

## Static analysis

Three tools read the code and the workflows for security bugs, and two
lints guard unsafe code: one in the compiler, one in clippy.

**Unsafe code.** Rust code marked `unsafe` can do what the compiler cannot
check, such as call the operating system. Two workspace lints (in the root
[`Cargo.toml`](../../../Cargo.toml)) guard it. The compiler's `unsafe_op_in_unsafe_fn` asks for an
`unsafe` block around each unsafe call, also inside an `unsafe fn`.
Clippy's `undocumented_unsafe_blocks` refuses an `unsafe` block without a
`// SAFETY:` comment above it. The comment says why that call is sound: which rule
holds, and what in the code keeps it. Six crates forbid unsafe code, which
nothing inside them can switch off: `irsync-glob`, `irsync-proto`,
`irsync-netstress`, `irsync-multicall`, `pbcap` and `pbwalk`. The irsync
crates outside the platform crate deny it: `irsync-engine`,
`irsync-client`, `irsync-daemon`, `irsync-cli`, `irsync-tui`,
`irsync-telemetry`, `irsync-telemetry-sinks` and the `irsync` binary. Deny,
unlike forbid, lets one block be allowed with a reason; `irsync-engine` has
the only one, a call into SQLite in `index.rs`. Where a crate does hold
unsafe code, its safe modules deny it too: all of `irsync-platform`'s
Windows module but `native.rs`, and the name conversion (`wtf8.rs`) in
`irsync-platform`, `fileset` and `filegen`. `tools/ci.sh
check` runs clippy. The Windows code of `fileset` and `filegen` has three
such blocks, all calls into Win32 that no wrapper crate makes: one in
`fileset` (`GetFileInformationByHandleEx`, for the change time and a reparse
point's tag) and two in `filegen` (the same call for the tag, and
`DeviceIoControl` for sparse files and zeroing a range). They are in
[`fileset/src/platform/windows.rs`](../../../crates/fileset/src/platform/windows.rs) and [`filegen/src/platform/windows.rs`](../../../crates/filegen/src/platform/windows.rs). `irsync`'s Windows code keeps all of
its unsafe blocks in [`native.rs`](../../../crates/irsync-platform/src/windows/native.rs), one small function per
native call. Miri cannot check them, so their tests cover them, on real NTFS
in the `windows` CI job (see [Tests of the platform crate](#tests-of-the-platform-crate)).

**zizmor** looks for security problems in the GitHub workflows, such as a
token left on disk after a checkout or a workflow with more permissions
than it needs. It runs in the `workflows` job, next to actionlint:

```sh
tools/ci.sh workflows
```

[`dev-setup.sh`](../../../tools/dev-setup.sh) installs it. Fix what it finds. If a finding is wrong
for us, ignore it in [`zizmor.yml`](../../../.github/zizmor.yml), with the reason on the same
line. Findings in [`release.yml`](../../../.github/workflows/release.yml) are ignored there, because dist writes
that file.

**CodeQL**, GitHub's code analysis, reads the Rust code and the workflows
([`codeql.yml`](../../../.github/workflows/codeql.yml)). It runs on every pull request that
changes more than Markdown, the book or the site, on every push to
`main` and once a week. It does not run on your machine. Its
findings show under the repository's **Security** tab, in **Code
scanning**, and on the changed lines of a pull request. It is not part of
`CI result` yet.

**Miri** runs tests in an interpreter that stops at *undefined behaviour*:
memory use the language does not allow, such as reading past the end of a
buffer. A normal test run can pass right over it. Miri is about a hundred
times slower, and it cannot make most system calls. So it runs only the
tests that need none: `irsync-glob`, `irsync-proto`, the delta codec
tests ([`sub_chunk.rs`](../../../crates/irsync/tests/sub_chunk.rs)), the parts of `fileset`
that compare, escape and match names, and the Windows name conversion in
`fileset` and `irsync-platform`. The list, and what is left out
and why, is `MIRI_PACKAGES` in [`ci.py`](../../../tools/ci.py). It uses the nightly from
[`fuzz/rust-toolchain.toml`](../../../fuzz/rust-toolchain.toml), which [`dev-setup.sh`](../../../tools/dev-setup.sh) installs with
Miri:

```sh
tools/ci.sh miri
```

It takes a few minutes, so it is not in a run of every job. The nightly
workflow runs it every night. A test that is too slow under Miri, or
makes a system call, is marked
`#[cfg_attr(miri, ignore = "reason")]`.

## Coverage

*Coverage* is the share of the code that the tests run. It shows which
code no test reaches. It does not show that the code it counts is tested
well: a line counts as soon as a test runs it, whether or not anything
checks the result.

```sh
tools/ci.sh coverage
```

This runs every test, the slow ones too, in a build that counts each line
as it runs ([cargo-llvm-cov](https://github.com/taiki-e/cargo-llvm-cov)). It builds everything again, in
`target/llvm-cov-target`, so the first run takes a few minutes and about
10 GB. It writes two files into `target/coverage`:

- `summary.md`: the share of lines the tests run, then the lines per
  crate. The job prints this too.
- `lcov.info`: the count for every line, in the lcov format that editors
  and coverage viewers read.

To see the lines themselves, with the ones no test ran in red, build the
pages from the same run:

```sh
cargo llvm-cov report --html     # then open target/llvm-cov/html/index.html
```

These pages come straight from cargo-llvm-cov, so they still count the
test modules that the two files leave out (see below), and their totals
are a little higher.

The nightly workflow runs the job every night. The summary is on the
run's page, and both files are in its `coverage` artifact. It also
sends `lcov.info` to [Codecov](https://app.codecov.io/gh/irsync-dev/irsync), which keeps the history and
shows the lines no test runs, file by file. The job reports and fails
nothing: there is no lowest allowed number, and it is not part of a run
of every job or of a pull request. Codecov adds no checks and no
comments to pull requests either (`.github/codecov.yml`), and it only
sees `main`, once a night.

What the number leaves out, and what it counts that you might not expect:

- Test code is not counted: the files under `tests/`, those named
  `*_tests.rs`, and the test modules inside source files. A test module
  is a `#[cfg(test)]` followed by `mod NAME {`, up to its closing brace
  at the same indent. cargo-llvm-cov counts these modules; the job takes
  them out of `lcov.info` afterwards, because they run whenever their
  tests do and would only make the share look higher (by about a point
  in December 2026). Other test-only code, such as a `#[cfg(test)] fn`
  outside a test module, is still counted.
- The doc tests are not run. Counting them needs a nightly compiler.
- Only the Linux run is counted. Code for Windows and macOS alone is not
  in the total at all, tested or not.
- The fault binaries that the slow netstress tests build
  (`target/netsim`) are not counted. The same code is counted where the
  other tests run it; adding the fault binaries moved the total by a
  hundredth of a percent.
- A process that a test kills writes no counts. What a daemon ran before
  a test killed it is missing.

[`dev-setup.sh`](../../../tools/dev-setup.sh) installs cargo-llvm-cov and the `llvm-tools` component of
Rust, which reads the counts.

## Receiving a changed file

The properties described in
[Receiving a changed file](../explanation/receiving-a-changed-file.md) are
pinned by end-to-end syncs between two engines in [`crates/irsync/tests/`](../../../crates/irsync/tests). They
read the receiver's event log (`SideHooks::event`, behind the `test-hooks`
feature), which records `prehash`, `plan`, `chunklist`, `need`, `chunk` (a
network chunk written), `copied` (the local copy task finished), `basis`,
`ops` (a chunk verified from operations), `identical`, `clone`, `inplace` and
`append`, each with the path. [`tests/delta.rs`](../../../crates/irsync/tests/delta.rs) checks the order of the steps (the
request leaves before the local copies, which a 150 ms delay per copy makes
visible), a stale local chunk that is re-requested, and that the old file is
hashed once from plan time; [`sub_chunk.rs`](../../../crates/irsync/tests/sub_chunk.rs) tests the block codec in
`irsync_engine::delta` on its own; [`sub_chunk_delta.rs`](../../../crates/irsync/tests/sub_chunk_delta.rs) measures the bytes of the
sub-chunk delta and its fallbacks; [`inplace.rs`](../../../crates/irsync/tests/inplace.rs) covers the cloned `.part`,
`--inplace` and `--append` (the clone tests skip, and say so, where `target/`
is on a filesystem that cannot clone); [`content_equal.rs`](../../../crates/irsync/tests/content_equal.rs) covers settling in
place and `-c`; [`warm.rs`](../../../crates/irsync/tests/warm.rs) covers same-size candidates and `irsync index`;
[`recv.rs`](../../../crates/irsync/tests/recv.rs) holds the writer-level tests; [`plan.rs`](../../../crates/irsync/tests/plan.rs) pins the planner's
`--append` and `--append-verify` decisions; [`change_detection.rs`](../../../crates/irsync/tests/change_detection.rs) covers a
source that changes mid-send, including a re-request that crosses the new
chunk list (`stale_rerequest_is_dropped`).

To find the code for a step: the early hash is the `Delta` arm of
[`planner.rs`](../../../crates/irsync-engine/src/session/receiver/planner.rs); opening, comparing, partitioning and choosing bases are
in [`file_io.rs`](../../../crates/irsync-engine/src/session/receiver/file_io.rs) (`open_writer`, `unchanged_file`, `local_sources`,
`basis_specs`, `offer_bases`, `rebuild`, `copy_local_chunks`, `finish_unit`,
`settle_identical`, `finalize`, the in-place `Gate`); dispatch and re-requests
are in [`receiver.rs`](../../../crates/irsync-engine/src/session/receiver.rs) (`on_opened`, `on_drained`, `MAX_REREQUESTS`);
the sender's use of a basis is [`sender.rs`](../../../crates/irsync-engine/src/session/sender.rs) (`on_basis`) and
[`data_stream.rs`](../../../crates/irsync-engine/src/data_stream.rs) (`payload`); the codec is [`src/delta.rs`](../../../crates/irsync-engine/src/delta.rs); the writer, cloning and
adoption are [`part_file.rs`](../../../crates/irsync-engine/src/part_file.rs) (`FileWriter`, `reflink`); the folded whole-file hash
is [`tree_hash.rs`](../../../crates/irsync-engine/src/tree_hash.rs); chunk lists in parts are [`parts.rs`](../../../crates/irsync-engine/src/session/parts.rs); the test hooks
are the fields of `SideHooks` in [`hooks.rs`](../../../crates/irsync-engine/src/session/hooks.rs).

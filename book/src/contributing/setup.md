# Set up a development checkout

irsync is developed at
[github.com/irsync-dev/irsync](https://github.com/irsync-dev/irsync). Clone it
and build the workspace:

```sh
git clone https://github.com/irsync-dev/irsync
cd irsync
cargo build --workspace
```

The workspace holds irsync itself and the tools that test it: `fileset`
([reference](../fileset/reference.md)), `filegen`
([Generating test trees](filegen.md)), `irsync-stress`
([Stress testing](stress.md)) and `irsync-netstress`
([Network stress](netstress.md)).

## Requirements

[`dev-setup.sh`](../../../tools/dev-setup.sh) sets most of this up and checks the rest. It installs
rustup, the toolchain with rustfmt and clippy, the musl target on Linux, the
Rust targets of every platform `tools/ci.sh typecheck` checks, the
nightly the fuzz targets build with, the `llvm-tools` component, uv, and
cargo-nextest, cargo-deny, cargo-fuzz, cargo-llvm-cov, zizmor, dist,
actionlint, shellcheck, mdbook, mdbook-d2, d2, Zola, vl-convert and the
pandoc that builds the text man pages. The nightly
is a large download, and only fuzzing and Miri need it. Those fourteen tools
are downloaded from their release pages and checked against SHA-256s kept
in the script. Cargo builds a tool only where its project has no binary for
your machine, or when the script's hashes are for another version than
CI's. There is no shellcheck or d2 binary for FreeBSD; there the script names
what to install. Zola and vl-convert have none for FreeBSD or for Windows on
arm64, and the site and the offline book cannot be built there. They are held to the
versions CI uses: if you have another version, it is replaced. mdbook-d2 is the exception: it prints no version,
so a copy you already have is kept. It points git at the repo's hooks. System tools
such as rsync, Python and a C compiler it only checks, naming the package
to install. `tools/dev-setup.sh --check` reports without changing anything.
Run it again whenever you like.

It works on Linux, macOS and FreeBSD, and names the package for each one's
package manager (`apt`, `brew`, `pkg`). On Windows it runs in Git Bash and
checks other things; see [Windows](#windows).

- **uv**, which runs the repository's Python programs and fetches the Python
  they pin (see [The scripts](#the-scripts)). [`dev-setup.sh`](../../../tools/dev-setup.sh)
  downloads it at CI's version and checks it against a SHA-256 kept in the
  script. A newer uv you already have will do; `uv self update` updates
  one you installed with uv's own installer. `tools/ci.sh check` stops
  without it. uv has no build of itself or of Python for FreeBSD: there,
  install both with `pkg` (`sudo pkg install uv python315`), and uv uses
  that Python.
- **Rust.** [`rust-toolchain.toml`](../../../rust-toolchain.toml) pins an exact Rust version, which rustup
  picks up; CI and releases use the same file. To move to a newer Rust, change
  the version there and run the full regression.
- **GNU rsync 3.1 or newer on `PATH`**, for [`rsync_compare.rs`](../../../crates/irsync/tests/rsync_compare.rs),
  which compares irsync's result with rsync's. Without it the test prints a
  line and passes, which `cargo test -q` hides, so it checks nothing. With
  the `CI` environment variable set, the test fails instead of skipping. On
  macOS the bundled rsync (2.6.9 or openrsync) is too old:
  `brew install rsync`.
- **zsh and fish**, for [`press_tab.rs`](../../../crates/irsync/tests/press_tab.rs),
  which presses Tab in each shell irsync completes in. Without one of them
  its test prints a line and passes; with the `CI` environment variable set,
  it fails instead.
- **`curl`, and a `tar` that writes and reads `.tar.xz`**, for
  [`ssh_release.rs`](../../../crates/irsync/tests/ssh_release.rs), which builds a small release
  tarball and downloads it from a local directory. GNU tar needs the `xz`
  program for that (`sudo apt install xz-utils`); macOS's tar has xz built in.
- **pandoc and mandoc**, for the man pages: `tools/build-man.sh OUTDIR`
  builds them from the book with pandoc, and the tests in [`tools/tests`](../../../tools/tests)
  check them with mandoc. [`dev-setup.sh`](../../../tools/dev-setup.sh) checks both and says how to
  install them. The `check` job fails without them. The Windows build
  shows text copies of the pages, checked in under
  [`crates/irsync-man/pages`](../../../crates/irsync-man/pages). Another pandoc version wraps
  text differently, so they are built and compared with the book only
  under the version named in its `pandoc-version` file. [`dev-setup.sh`](../../../tools/dev-setup.sh)
  puts that pandoc next to the cargo tools, on Linux and macOS, beside
  the system's own; `build-man.sh` finds it there. After a change to a
  chapter the pages are built from, rebuild them:
  `tools/build-man.sh --format text --platform windows crates/irsync-man/pages`.
  The [pre-commit hook](#the-hooks) refuses a commit that leaves them
  out of date, and `tools/ci.sh check` fails. Without that pandoc
  (FreeBSD has no download) the comparison is skipped, and CI makes it.
- **dx, npm and the `wasm32-unknown-unknown` target**, for the web
  admin panel (ADR-0059). Its source is the workspace in
  [`web/`](../../../web), and the built page is checked in under
  [`crates/irsync-web/app`](../../../crates/irsync-web/app), so a build of
  irsync needs none of them. After a change under `web/`, or to the
  site's tokens or Tailwind and daisyUI versions, rebuild it:
  `tools/build-web-app.sh`, and commit the result. CI's `web-app` job
  (`tools/ci.sh web-app`) builds it again and fails when it differs. The
  build gives the same bytes on Linux and macOS; on Windows it is untried.
  [`dev-setup.sh`](../../../tools/dev-setup.sh) installs dx, at the
  version it pins, and the target, on Linux and macOS. On a Mac it takes
  irsync's build of dx from
  [irsync-dev/dioxus](https://github.com/irsync-dev/dioxus/releases), the
  same version with OpenSSL compiled in: Dioxus's own needs Homebrew's
  OpenSSL to start (#1082).
- **groff**, optional. `test_groff_renders_without_warnings` renders each
  page with it and skips without it. It runs on Linux CI. On a Mac,
  `nix-shell -p groff` is one way to get it.
- **minisign 2 or newer**, optional. Maintainers sign releases with it
  ([The release signing key](release-signing-key.md)), and it makes the
  signature test files. Releases get two signatures, an Ed25519 one and a
  post-quantum one, and only minisign 2 makes the second kind. The [`sign-release.sh`](../../../.github/scripts/sign-release.sh) tests also run with the real minisign
  when it is there; with the `CI` environment variable set, they fail
  instead of skipping without it. CI installs minisign 2.0.1 with
  [`install-minisign.sh`](../../../.github/scripts/install-minisign.sh), on Linux, on the Macs and on Windows.

## Windows

The workspace builds and tests on Windows, on x86_64 and ARM64. The stress
harnesses, `irsync-stress` and `irsync-netstress`, run there too, with
their end-to-end tests; their campaign scripts have `.cmd` stand-ins, such
as `crates\irsync-stress\tools\breadth.cmd`. The Unix-only tests are
behind `#[cfg(unix)]`. The test run is the same
as elsewhere:

```sh
cargo test -q --workspace --all-features --no-fail-fast
```

What you need:

- **Git Bash,** which comes with Git for Windows, to run
  [`dev-setup.sh`](../../../tools/dev-setup.sh) and [`ci.sh`](../../../tools/ci.sh). The
  repository's [`.gitattributes`](../../../.gitattributes) keeps the shell scripts with LF line
  endings in the working tree, which bash needs.
- **The MSVC build tools.** Install Visual Studio Build Tools with the C++
  tools and a Windows SDK:

  ```sh
  winget install Microsoft.VisualStudio.2022.BuildTools --override "--wait --passive --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
  ```

  Only the `x86_64-pc-windows-msvc` and `aarch64-pc-windows-msvc` targets
  are used, not the GNU toolchain and not 32-bit Windows.
- **The rest from `tools/dev-setup.sh`,** run in Git Bash. It installs
  rustup for the MSVC toolchain, the toolchain in
  [`rust-toolchain.toml`](../../../rust-toolchain.toml), the targets for `tools/ci.sh typecheck`, uv,
  cargo-nextest and the other tools that have Windows builds, each checked
  against its SHA-256 as on the other platforms. It leaves out cargo-fuzz
  and the nightly, which only the Linux fuzz jobs use. Instead of the Unix
  system tools it checks the MSVC build tools, git, curl, Developer Mode
  and a short target directory, and says what to do about each one that is
  missing. `tools/ci.sh check` needs no Python there (uv fetches the one the
  scripts pin), pandoc, mandoc or rsync.
- **Developer Mode,** for the symlink tests. Making a symlink needs Developer
  Mode, an elevated process or the symlink privilege. Without it, a test that
  needs a symlink prints a line that starts `skipping:` and passes. With the
  `CI` environment variable set, it fails instead, as the rsync comparison
  test does ([Requirements](#requirements)). `filegen` finds the same thing at
  the start of a run and leaves the symlink operations out (see
  [On Windows](filegen.md#on-windows)).
- **A short checkout path and a short `CARGO_TARGET_DIR`.** The MSVC linker
  fails on a path over 260 characters. CI sets `CARGO_TARGET_DIR` to
  `C:\t`. Clone somewhere like `C:\w\irsync`.
- **Trees on an NTFS drive.** The tests make their trees in the temporary
  directory, so that drive has to be NTFS too: many tests make links or
  set times finer than exFAT and FAT32 keep. The tests of ReFS, exFAT and
  FAT32 run on volumes you name ([Platform skips](testing.md#platform-skips)).

The full regression, in Git Bash:

```sh
tools/ci.sh check
```

On Windows it runs `cargo fmt --all --check`, the fuzz lock check (not on
GitHub, where Linux checks it), one clippy
run (not on GitHub, where `typecheck` runs it), nextest and the doc tests for those crates, and then a smoke run:
`filegen` fills and changes a tree, and `fileset` records it and checks it.
Then an `irsync` daemon on loopback exports the tree, `irsync` pulls it into
a copy, and `fileset` checks the copy against the tree's manifest. Then
`filegen` changes the tree, `fileset` records the changes, and `irsync`
pulls again into the same copy, which `fileset` checks once more. The
daemon and the client keep their config, state and keys in the smoke run's
temporary directory. Last, it runs each Python program's `.cmd` stand-in
with `--help`. After the format checks, it also runs the workflow rule and
release script tests in `.github/scripts/tests`, as on macOS, but not on
GitHub, where a job of their own does
([Continuous integration](#continuous-integration)). A bare [`ci.sh`](../../../tools/ci.sh) runs `check` only, and prints that
on Windows only `check` runs. `tools/ci.sh workflows` runs by name, as
elsewhere; it needs actionlint and zizmor.

## The scripts

The repository's scripts are Python programs run by uv
([#389](https://github.com/irsync-dev/irsync/issues/389)), so that they
behave the same on Linux, macOS, FreeBSD and Windows. Each program `foo` is
three files:

- `foo.py`, the program. It starts with `#!/usr/bin/env -S uv run --script`
  and an inline script block that pins Python, the same in every program:

  ```python
  # /// script
  # requires-python = "==3.15.*"
  # dependencies = []
  # ///
  ```

  uv reads the block, fetches that Python if it is not there yet, and runs
  the program with it. Third-party packages go into `dependencies`.
- `foo.sh`, a short stand-in that runs `foo.py` under uv, so the command
  people type stays as it was, for example `tools/bench-link.sh`.
- `foo.cmd`, the same stand-in for Windows' `cmd.exe`. It is not
  PowerShell, because Windows' execution policy often blocks `.ps1` files.
  [`.gitattributes`](../../../.gitattributes) gives `.cmd` files CRLF line
  endings, which `cmd.exe` needs.

[`test_uv_programs.py`](../../../tools/tests/test_uv_programs.py) holds
them to this: every `.py` file that starts with that line has both
stand-ins, exactly as the test writes them, every program pins the same
Python, and each one answers `--help`. To move to a newer Python, change the
pin in every program at once. A program may import a module beside it, a
`.py` file without that first line: `breadth.py` and `sweep.py` share
[`crates/irsync-stress/tools/runs.py`](../../../crates/irsync-stress/tools/runs.py).

Three kinds of script stay shell: the installers
([`site/install.sh`](../../../site/install.sh) and the one in
[`packaging/installer`](../../../packaging/installer)), which run on
machines that may have no uv, and are tested under both dash and bash (their
Windows twins, `site/install.ps1` and `irsync-installer.ps1.in`, are
PowerShell for the same reason); the
scripts that install uv itself; and the small fake programs the tests put
on `PATH`, such as the stand-in compiler in
[`tools/typecheck-stubs`](../../../tools/typecheck-stubs).

Two scripts install uv:
[`.github/scripts/freebsd-vm.sh`](../../../.github/scripts/freebsd-vm.sh),
which stays shell, and [`tools/dev-setup.sh`](../../../tools/dev-setup.sh).
`dev-setup.sh` is the first stage only: it finds or fetches uv (on
FreeBSD, it asks for uv and Python from `pkg`), then hands over to
[`tools/dev-setup.py`](../../../tools/dev-setup.py), which checks and
installs the rest. It is the one program without the standard stand-ins,
and it has no `.cmd`: on Windows it runs in Git Bash.

[`tools/ci.sh`](../../../tools/ci.sh) is a stand-in too: the jobs are the
`job_*` functions in [`tools/ci.py`](../../../tools/ci.py). uv puts its
own Python first on `PATH` while a program runs; `ci.py` and
`dev-setup.py` take it out again, so the `python3` they run is the
system's. The tests in `.github/scripts/tests` run under uv instead, as a
small uv project of their own: `uv run --locked --project
.github/scripts/tests python tools/run-unittests.py -s .github/scripts/tests`.
Their `uv.lock` pins PyYAML by hash, and Dependabot updates it. They run
on Linux, macOS and Windows. Windows cannot start a `.sh` file, so there
the tests start each script's Python program instead, under the same
Python.

[`tools/run-unittests.py`](../../../tools/run-unittests.py) runs a test
folder as `python -m unittest discover` would, with the same `-s`, `-p`
and `-t`, but on every core: the tests mostly wait for the shells and
programs they start, so four workers take about a third of the time (#1078).
Each test is a job of its own in one of the worker processes, except that a
module with `setUpModule` and a class with `setUpClass` stay together, so
what they build is built once. It needs only the standard library, so it
runs under whichever Python starts it. `-j N` sets the number of workers,
`-v` prints a line per test and `--durations N` lists the slowest jobs.
`python -m unittest` still runs the same tests one at a time.

The release programs start `gh`, `git`, `cargo` and the rest
through `program()` in `releaselib.py`, which finds them on `PATH` as a
shell would. On Windows that is also how the tests' fake programs, written
as `gh.py` and so on, are found.

The release programs in [`.github/scripts`](../../../.github/scripts) share
[`releaselib.py`](../../../.github/scripts/releaselib.py): the checks of
tags and versions, the calls to `gh`, and the `::error::` lines. A
workflow job that runs one of them installs uv first, at the version in
`ci.yml`.

## Continuous integration

The workflow in [`ci.yml`](../../../.github/workflows/ci.yml) runs on GitHub for every push to
`main` and every pull request, on Linux and Windows, with the Mac beside it in
[`macos.yml`](../../../.github/workflows/macos.yml). The workflow installs
the tools; the checks themselves are in [`ci.sh`](../../../tools/ci.sh), one job there per job
in the workflow, so the same script runs them on your machine:

```sh
tools/ci.sh                  # every job
tools/ci.sh check            # one job
tools/ci.sh --help
```

To change what CI checks, change [`ci.sh`](../../../tools/ci.sh).

The jobs that build Rust keep their build in GitHub's Actions cache, but
only a run on `main` saves it. A pull request starts from `main`'s newest
cache for each job, so one that changes `Cargo.lock` builds its new
dependencies on every run until it is merged.

The `check` job installs GNU rsync and runs, in this order:

```sh
cargo fmt --all --check
python3 tools/run-unittests.py -s tools/tests  # tests tools/dev-setup.sh and the man pages
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo clippy --locked --workspace --all-targets --no-default-features -- -D warnings
cargo nextest run --locked --workspace --all-features --profile ci --run-ignored all
cargo test --locked --workspace --all-features --doc
```

`--locked` makes the run fail if [`Cargo.lock`](../../../Cargo.lock) is out of date, as the release
build would.

The `windows` job runs `tools/ci.sh check` on `windows-latest` (x86_64) and
`windows-11-arm` (ARM64), in Git Bash, with `CARGO_TARGET_DIR` set to `D:\t`,
on the checkout's drive so that the cache can hold it.
It covers the workspace without `stress` and `netstress`, as above. A release
runs it too, since it ships Windows builds. The `windows-scripts` job runs
the tests in `.github/scripts/tests` beside it, with `tools/ci.sh
script-tests`, on x86_64 only, when the change touches `.github/`, `tools/` or
`packaging/`.

Each target irsync is built for has a tier, which says when it is tested
or built and what a failure stops
([ADR-0043](../../../docs/adr/ADR-0043-target-tiers.md)):

| Tier | Tested | A failure blocks | Targets |
| --- | --- | --- | --- |
| 1 | on every pull request and push to `main` | the merge and the release | `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl`, `x86_64-pc-windows-msvc`, `aarch64-pc-windows-msvc`, `aarch64-apple-darwin` |
| 2 | in every prerelease run and in the release gate | the release | `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu` |
| 3 | never: only built, in a prerelease-extra run, by hand | nothing | `x86_64-apple-darwin`, `x86_64-unknown-freebsd`, `aarch64-unknown-freebsd` |

Every target of every tier also compiles on every pull request: the
`typecheck` job runs `tools/ci.sh typecheck`, clippy for each line of
[`tools/typecheck-targets`](../../../tools/typecheck-targets), and a failure
there blocks the merge.

A prerelease run ([`prerelease.yml`](../../../.github/workflows/prerelease.yml))
tests Tier 1 and 2 as the release gate does, and builds every release file
with `release.yml` as a dry run, without publishing anything.
[`candidate.yml`](../../../.github/workflows/candidate.yml) starts one each night
for a [release candidate](releasing.md#release-candidates) made from `main`. On a `release-X.Y` branch you start it by hand
when you make a release. Start one yourself to try a branch's release files:

```sh
gh workflow run prerelease.yml --ref release-1.2
gh run download <run-id>
```

Tier 3 is built, and only when you start
[`prerelease-extra.yml`](../../../.github/workflows/prerelease-extra.yml):
`gh workflow run prerelease-extra.yml --ref BRANCH`. It runs the release
build script for each target, which also runs `irsync --version`, and runs
no tests. A Tier 3 job that fails shows red, but the run passes.

The `release-build` job runs the release build itself for the two
Linux targets (x86_64 and arm64 musl) and the two Windows targets (x86_64
and ARM64 MSVC): `dist build`, which runs
[`build.py`](../../../packaging/dist/build.py), on the same runners as a release. It checks that [`release.yml`](../../../.github/workflows/release.yml) is what
`.github/scripts/release-yml.sh write` makes, that each tarball holds the three man pages, and
that our installer, run on the tarball with a temporary home, installs a
working `irsync` and pages that `man` finds. Before that it runs the same
smoke run as `check` on Windows, with the tarball's `irsync` and
`fileset` and a debug build of `filegen`: the tests run a debug build,
so this is the one place the optimised programs copy files. Then it runs
it again with `strace` refusing the `getrandom` system call, as Linux
before 3.17 does (#1420). A change that
would break a release fails here, before anyone tags it: on its pull
request when it touches what the release build is made from, otherwise
on `main` after the merge (#1019). On your machine it
builds the one musl target that matches it and needs dist, `musl-gcc` and `strace`.
On Windows, `tools/ci.sh release-build` (by name: a bare `tools/ci.sh`
runs `check` only) builds the zip for the machine's own target and checks
that it holds `irsync.exe` and `fileset.exe` and no man pages (Windows has
no man; its `man/` folder is empty, as dist puts the folder in every
archive), runs the smoke run with the zip's programs, then has our PowerShell installer install that zip into a
temporary `LOCALAPPDATA`, with a registry key of its own in place of your
`PATH`, and runs the installer's tests; it needs dist and pwsh. `build.py` builds the Windows programs with the C runtime
inside (`crt-static`), so they run without the Visual C++ Redistributable,
and refuses a program that still needs its DLLs.

The `freebsd-build` job builds the FreeBSD tarball with the same build
script. It runs on FreeBSD x86_64 and arm64, and CI does not run it. GitHub
runs it, for x86_64 only, in a workflow you start by hand; a core
maintainer's run builds arm64 too, on a dedicated arm64 FreeBSD runner
(ADR-0069-dedicated-arm64-runners). See
[Building a version on FreeBSD](releasing.md#building-a-version-on-freebsd).

The `freebsd-cross` job builds the arm64 FreeBSD tarball on Linux, since
no GitHub runner can run an arm64 FreeBSD VM at full speed. It downloads
FreeBSD's own base system for arm64, checks it against its pinned SHA-256,
and keeps it in `target/freebsd-sysroot`. Then clang and lld compile and
link against it, through the same build script and packing as
`freebsd-build`. The programs never run: the build script checks that they
are arm64 FreeBSD programs of this version instead. It needs clang, lld,
pandoc and mandoc (`sudo apt install clang lld` for the first two), and
runs only when named. A prerelease-extra run runs it.

The `fuzz-build` job builds the fuzz targets in [`fuzz/`](../../../fuzz) with their pinned
nightly and runs each on its checked-in inputs. The long fuzz runs are in a
nightly workflow; see [Fuzzing](testing.md#fuzzing).

The `miri` job runs the tests that can run under Miri, which catches
undefined behaviour in unsafe code. It is slow, so it runs only when you
name it, and every night on GitHub; see
[Static analysis](testing.md#static-analysis).

The `coverage` job runs every test in a build that counts which lines
run, and writes the share the tests reach. It only reports. It runs when
you name it, and every night on GitHub; see
[Coverage](testing.md#coverage).

The `deny` job checks the dependencies with `cargo deny`, for the platforms
irsync is built for and for both Windows targets, so it also checks the crates
only a Windows build uses. The `deny-license-check` job checks the licenses of
every platform's dependencies; on GitHub it is a step of the `deny` job, and
its failure blocks a release, not a pull request: there it shows as a
warning. The `workflows` job runs the workflow rule tests, the
release script tests, actionlint and zizmor, which needs uv, actionlint and zizmor
([Supply chain](supply-chain.md),
[Static analysis](testing.md#static-analysis)). It runs on Linux. On macOS,
`check` runs the workflow rule and release script tests too, and on Windows
the `windows-scripts` job does, so CI runs them on every system you may run
them on. On macOS and Windows only when a pull request touches `.github/`,
`tools/` or `packaging/`: nothing else can make them behave differently
there than on Linux. A push to `main` runs them everywhere. The exception is the Intel Mac of a Tier 3 run, which minisign has
no build for; the arm64 Mac covers macOS. On your own machine:

| Command | Linux | macOS | Windows (Git Bash) |
|---|---|---|---|
| `tools/ci.sh workflows` | workflow rule tests, release script tests, actionlint, zizmor | the same | the same |
| `tools/ci.sh check` | Rust, Python tools tests | Rust, Python tools tests, workflow rule and release script tests | Rust, smoke run, workflow rule and release script tests |

In CI, the `workflows` job runs the first row on Linux, and the `check`
jobs of the arm64 Mac and of both Windows targets run the second, on Windows
without the workflow rule and release script tests.

The `shell-scripts` job runs shellcheck on every shell script, on every pull
request; on GitHub it is a step of the `workflows` job. A warning that is wrong for one line is turned off on that line,
with the reason in a comment.

Two things run only on GitHub: the macOS, Windows and arm64 runs, and the
dependency review of a pull request.

The tests run with [cargo-nextest](https://nexte.st), which runs each test
in its own process and tests from all files side by side. That makes the
run faster than `cargo test`, which runs one test file after another. The
`ci` profile in [`nextest.toml`](../../../.config/nextest.toml) runs every test even after a failure
and kills a test that runs longer than 5 minutes, naming it. `--run-ignored
all` adds the slow network-fault tests that an everyday `cargo test` skips
([Testing](testing.md)). nextest does not run doc tests, so `cargo test
--doc` runs those.

On macOS and Windows, CI uses the `ci-macos` or `ci-windows` profile
instead. Each leaves out a few slow tests that work the same on every OS,
which Linux CI still runs (see
[Platform skips](testing.md#platform-skips)).

The second clippy run keeps the build without the `otel` feature compiling
(see [Cargo features](testing.md#cargo-features)).

For everyday work you don't need nextest: `cargo test` runs the same
tests. `tools/ci.sh check` needs it; [`dev-setup.sh`](../../../tools/dev-setup.sh) installs it.

## The hooks

Two git hooks catch a slip before CI sees it. Install them once per clone
([`dev-setup.sh`](../../../tools/dev-setup.sh) does it):

```sh
git config core.hooksPath .githooks
```

[`pre-push`](../../../.githooks/pre-push) refuses a push whose commits are not rustfmt-clean.
Every commit being pushed is
checked with `cargo fmt --all -- --check` in a throwaway worktree: what counts
is what the remote receives, not the state of the working tree.

[`pre-commit`](../../../.githooks/pre-commit) refuses a commit that leaves the Windows text man
pages out of date. It only acts when the commit touches what they are built
from (a reference chapter, `packaging/man/`, `tools/build-man.py`) or
the pages themselves. Then it builds the pages from what is staged with
`tools/build-man.sh --check` and compares. It needs the pinned pandoc and
refuses without it; `tools/dev-setup.sh` installs it.

## Before pushing

Clippy and the tests are not part of the hook. Run them yourself:

```sh
tools/ci.sh quick
```

This takes about half a minute in a checkout that is already built. It runs
the formatting check, clippy, the unit tests of the crates you changed, and
the integration test files you changed, which it stops after 30 seconds. It
looks at everything since your branch left `origin/main`, also what is not
committed. For a branch on top of another branch, name that one:
`tools/ci.sh quick --base BRANCH`. At the end it says what it left to CI.

After a change that is not Rust, run the job for it: `tools/ci.sh workflows`
for [`.github/`](../../../.github), or `tools/ci.sh deny` for the dependencies. CI runs all of
them on the pull request.

The full regression is the script CI's `check` job runs. It takes many
minutes. Run it when a change is risky, or to look into a failure in CI:

```sh
tools/ci.sh check
```

To check that a change still compiles on the other platforms, most useful
after one to `irsync-platform` or behind a `#[cfg]`:

```sh
tools/ci.sh typecheck
```

This runs clippy, with warnings as errors, for Linux (x86_64 and arm64
musl), macOS, FreeBSD and Windows, each on x86_64 and arm64. It needs no
compiler for those platforms: [`typecheck-target.sh`](../../../tools/typecheck-target.sh) hands the C
build scripts a stand-in that writes empty files, since a check never
links. It finds code that does not compile there, such as a mistake behind
`#[cfg(windows)]`, in a few minutes instead of a CI round. It runs
nothing, so CI still runs the tests. At the end it checks Linux once more
without the tests, to find a crate feature that compiles only with what the
tests turn on. It checks every crate of the workspace, so a new crate is checked
everywhere. The list of platforms, and the crates each one leaves out, is
[`typecheck-targets`](../../../tools/typecheck-targets); today none
leaves any out.
[`dev-setup.sh`](../../../tools/dev-setup.sh) installs the Rust targets. On Windows, run it in Git
Bash, as `ci.sh`. A run of every job leaves
`typecheck` out.

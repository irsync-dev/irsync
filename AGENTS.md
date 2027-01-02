# Working on irsync

The contributor guide is the book under `book/src/contributing/`. Start with
`setup.md` and `testing.md`. This file lists the working rules and commands. Releases:
`book/src/contributing/releasing.md`.

## Product and design

Before you change the landing page or the book's look, read
[`docs/PRODUCT.md`](docs/PRODUCT.md) (who irsync is for, what it claims,
and what must not be made up) and [`docs/DESIGN.md`](docs/DESIGN.md) (the
colours, type, components and rules of the site and the book). The tokens
themselves live in `site/tokens.json`; `DESIGN.md` describes them.

## Issues

#24 ("File transfers still break when the network does") is the
project's foundational issue: the goal the rest of the work serves. It
stays open and has no status block on purpose. Do not suggest it, or flag
it, when looking for the next thing to work on.

## Labels

The labels live in `.github/labels.toml`, and each one's description is
its rule. Whenever you create or change an issue, give it exactly one
`type:` and at least one `area:`, and add `os:`, `blocked:upstream`,
`needs:hardware` or `size:` where they fit. #24 has `area:foundational`
and nothing else. When you show an issue draft before filing it, as
`/maw:capture` does, name its labels. Then run `tools/labels.sh check`;
it only reads, and lists any open issue that breaks these rules.

- Put every new issue in the nearest release: the open milestone for
  the lowest version, such as `irsync-0.1.0 stable`. Milestones that are
  not a release, such as `Post 1.0 Ideas`, do not count. Use another
  milestone, or none, only when the maintainer says so. To list the
  open milestones:
  `gh api repos/irsync-dev/irsync/milestones --jq '.[].title'`.
- A flaky test gets `type:flaky`, the `area:` of the code it tests (not
  `area:tests`, which is for the test harnesses), and `os:` only when it
  fails on one system alone. If it turns out to catch a real bug in
  irsync, switch it to `type:bug`.
- The parts of a feature are sub-issues of its parent issue. When a
  feature grows too large for one parent issue, suggest a GitHub project
  for it, as the Windows port has.
- A new or changed label goes through the file, in a pull request; once it
  is merged, `tools/labels.sh apply` puts it on GitHub.

## Links to GitHub

When you tell the user about an issue, pull request, repository,
commit, workflow run or anything else on GitHub, write a Markdown link
whose text is the short name and whose target is the full URL:

```markdown
The fix for [#123](https://github.com/irsync-dev/irsync/issues/123) is in review.
```

The user's terminal shows the short name and opens the URL on a click.
Do not add footnotes or bare URLs as well. This is about what you say in
the conversation;
files keep their own conventions, such as `[#123]` alone in
`CHANGELOG.md`.

## Pull requests

All work goes through a pull request. Work on a branch, push the branch,
and open a PR against `main`. Never push to `main` directly unless you are
explicitly asked to.

If the work is for an issue, the PR must close it: put `Closes #N` in the
PR description, where `N` is the issue number.

When a PR has merged, also by auto-merge, clean up: delete its branch on the
remote and locally, and switch back to an up-to-date `main` unless the
worktree still holds a stack.

If CI fails on a PR whose branch is behind `main`, first check whether
`main` already fixes the problem, before you try to fix it on the branch.
If it does, pull `main` and bring the branch up to date, then push. That
starts a fresh CI run that includes the fixes from `main`.

- If nobody has reviewed the PR yet and it is not part of a stack, rebase
  the branch onto `main` and push with `git push --force-with-lease`.
- If the PR is part of a stack, or already has review comments or
  approvals, merge `main` into
  the branch instead and push normally. A rebase and force-push would mark
  inline comments as outdated and break the reviewer's "changes since
  your last review" view.

### Drafts wait their turn

CI runs on GitHub's free plan, about 20 jobs at once for the whole
project, and on the dedicated runners below; one pull request that
changes code needs 21 jobs. A draft pull request runs no CI: its
`CI result` fails at once and says why. So open every pull request as a
draft, and let **at most eight** pull requests, by anyone, have CI jobs
running or queued at a time. A ready pull request
whose run has finished, failed or passed, does not count: it holds no
runner.

```sh
gh pr create --draft ...
# how many have jobs running or queued?
gh pr list --search 'draft:false' --json number,statusCheckRollup --jq \
  '[.[] | select(any(.statusCheckRollup[]; .status == "QUEUED" or .status == "IN_PROGRESS" or .state == "PENDING"))] | length'
gh pr ready N    # fewer than eight: start its CI
```

- **Mark your own drafts ready**, the oldest first, never another agent's.
  Check again whenever you look at your pull requests and when one of them
  merges.
- **At the limit, wait for your turn yourself.** When eight already have
  jobs running or queued, do not stop and leave it to the user to mark
  your drafts ready later. Keep watching: count again every few minutes
  (a loop that sleeps and checks, or a scheduled wake-up), and as soon as
  fewer than eight are running, mark your oldest draft ready and turn on
  auto-merge. Go on with other work in between, and keep at it until
  every draft of yours has had its turn.
- **A pull request that changes only Markdown, `book/` or `site/`** skips
  the builds and takes minutes: open it ready.
- **A draft's red `CI result` is expected.** It is not a failure to fix.
- **The Mac's tests are a run of their own, `macOS`** (`macos.yml`, #1107).
  When GitHub never started its Mac job, that run is red but CI stays green,
  with a warning: do not run it again for that. When the Mac job ran and
  failed, `CI result` fails too, and it is a real failure. To run it again:
  first the macOS run's failed job, then `CI result`. A prerelease run does
  need its Mac.
- **A core maintainer's runs use dedicated runners** for the Linux jobs
  (x86_64 and arm64), the arm64 Windows tests, the short checks, the Mac and
  a FreeBSD build started by hand, x86_64 and arm64 (ADR-0066-dedicated-runners,
  ADR-0069-dedicated-arm64-runners,
  ADR-0078-dedicated-arm64-windows-runners): the repository
  variable `DEDICATED_RUNNER_USERS` lists who, and everyone else's jobs run
  on GitHub's runners as above. Those runs take fewer of GitHub's slots,
  but the limit of eight still holds. When the dedicated runners are down,
  their jobs wait in the queue: `gh variable set DEDICATED_RUNNERS --body
  off` sends new runs to GitHub's runners, `--body on` back.
- **Turn auto-merge on after `gh pr ready`**; GitHub refuses it on a draft.
  In a stack, mark the pull requests ready from the bottom up, like
  auto-merge.
- **Give the turn back** with `gh pr ready N --undo` when a ready pull
  request waits for the maintainer or for a fix below it. That cancels its
  run.

### Stacks

Do not wait for CI before you start a change that builds on an open PR
(ADR-0061). Start its branch from that PR's branch, in the same worktree:
one worktree holds the whole stack. Independent changes keep a worktree each.

- **The base is always `main`**, never the branch below: `CI result` is
  required only for `main`.
- **The description** says `Stacked on #N` and links to the change alone:
  `https://github.com/irsync-dev/irsync/compare/LOWER...UPPER`.
- **To fix a lower PR:** turn auto-merge off on every PR above it
  (`gh pr merge N --disable-auto`), commit the fix on the lower branch, merge
  that branch into the next one up, and so on to the top. Push them all, then
  turn auto-merge on again from the bottom up.
- **Never rebase, squash or force-push a stack.** It makes new commits, and
  every branch above then conflicts.
- **When an upper PR merges first,** GitHub marks every PR below it as
  merged too, and closes the issues their `Closes #N` lines name: the
  merge commit holds their commits (checked with `--merge` in #1020). It
  does not delete their branches; clean those up as for any merged PR.
- **A draft ADR stops CI** for its own PR and every PR above it. Give it its
  number as soon as the maintainer has accepted the design.

### Auto-merge

When you are done with a PR and it is ready (see "Drafts wait their
turn"), turn on auto-merge and go on with the next change:

```sh
gh run list --workflow ci.yml --branch main --limit 5   # is main green?
gh pr merge N --auto --merge
```

- **Leave it off** when the maintainer wants to read the PR first, and on a
  release PR. Ask when you are unsure.
- **A hold covers everything above it.** An upper PR brings the lower ones
  with it when it merges. So turn auto-merge on from the bottom up, and only
  when every PR below has it or has merged. When a hold comes later, turn it
  off on every PR above too.
- **When the newest finished run of `main` failed** (skip the cancelled
  ones: a newer push took their place), do not turn on
  auto-merge until you know why. If no issue covers the failure, file one, or
  fix it when your change is the cause.
- **Keep watching your PRs.** A failed run comes before new work on the
  stack (a draft's does not count). For a flaky test, file its issue and run
  the job again.

## Dependencies

Dependabot opens one grouped pull request per ecosystem each week
(`.github/dependabot.yml`), and only for releases that are 7 days old.
It cannot run our scripts, so its pull requests usually fail CI until
someone fixes them up. When you see one open and red, tell the user and
offer to fix it. The rules behind all this are in
`book/src/contributing/supply-chain.md` and ADR-0030.

### Fixing up a Dependabot pull request

Work on Dependabot's own branch, in a worktree named after the pull
request, such as `.claude/worktrees/1250-cargo-group`:

```sh
git fetch origin BRANCH
git worktree add -B BRANCH .claude/worktrees/N-NAME origin/BRANCH
```

Read the failed jobs first, then add one commit with the fixes and push it
normally. Never rebase or force-push the branch. These pull requests are
not drafts: each push starts CI at once and counts toward the eight of
"Drafts wait their turn". Merge only when the user says so, then check
that the branch is gone from GitHub and delete it if it is not.

The cargo pull request (#1250 is an example):

- **`check` fails at `tools/sync-fuzz-lock.sh --check`.** Dependabot
  updates `Cargo.lock` but not the crates `fuzz/Cargo.lock` shares with
  it. Run `tools/sync-fuzz-lock.sh` and commit `fuzz/Cargo.lock`.
- **`deny` finds a crate in two versions.** Usually Dependabot raised a
  version in `Cargo.toml` (tower-http from `0.6` to `0.7`) while another
  crate still needs the older one. Follow "Accepting a second version of
  a crate" in `supply-chain.md`, and check with `tools/ci.sh deny`. The
  same run fails on a `skip` entry in `deny.toml` that no longer matches:
  remove it.
- **A new version does not compile or fails a test.** Change our code in
  the same pull request. When that is more than a small change, keep that
  one crate where it was instead: put its line in `Cargo.toml` back,
  run `cargo update -p NAME --precise OLD_VERSION`, say why in the
  commit message, and file an issue for the upgrade. Sync the fuzz lock
  file again afterwards.

The Actions pull request (#1251 is an example):

- **`test_uv_pins_agree` fails** in `workflows`, `windows-scripts` and
  `Release tooling`. Dependabot reads the workflows, not
  `.github/build-setup.yml`, which dist copies into `release.yml`. Copy
  the new `taiki-e/install-action` commit and its version comment from
  `ci.yml` into `build-setup.yml`, run
  `.github/scripts/release-yml.sh write`, and commit both files.
- **It moves an Action that `[dist.github-action-commits]` in
  `dist-workspace.toml` names.** Dependabot leaves `release.yml` alone,
  so set the same commit and version in that table and write
  `release.yml` again as above.
- Check with `tools/ci.sh workflows`.

### Our forks of iroh and noq

Before you change `irsync-dev/iroh` or `irsync-dev/noq-perf`, or move to a
new release of iroh or noq, read `book/src/contributing/forks.md`. In short:
our commits live on `v1.7.0-irsync`, named after the release they start
from, one commit for each fix; every branch we push there ends in
`-irsync`; and nothing goes to n0-computer's repositories without the
maintainer's yes to that very report.

### Upgrading a dependency by hand

- **A newer version that fits `Cargo.toml`:** `cargo update -p NAME`, or
  a bare `cargo update` for all of them. **A breaking one** (`0.6` to
  `0.7`, `1` to `2`): change the version in the root `Cargo.toml`, then
  fix what no longer compiles.
- **After any change to `Cargo.lock`:** run `tools/sync-fuzz-lock.sh` and
  commit both lock files, then run `tools/ci.sh deny` and the tests. Add
  `tools/ci.sh typecheck` when a crate that differs by system moved
  (`windows-sys`, `nix`, `libc`).
- **Dependabot's 7-day wait does not cover you.** A `cargo update` takes
  releases of today (ADR-0030, decision 11). Say in the pull request
  that the update was made by hand.
- **`web/` has a `Cargo.lock` of its own that Dependabot does not
  update.** After a change there, rebuild the panel's app with
  `tools/build-web-app.sh` and commit it.
- **An Action by hand:** pin it by commit with the version as a comment,
  the same in every workflow, in `.github/build-setup.yml` and in
  `[dist.github-action-commits]`, then run
  `.github/scripts/release-yml.sh write`.

## Release notes

Once a release is published, move `main` past it with
`.github/scripts/bump-version.sh --dev`, in a pull request of its own
(ADR-0047, "Main between releases" in `releasing.md`).

A release is made from a release candidate, which is built from `main` every
night (`.github/scripts/candidates.sh` lists them, see
`book/src/contributing/releasing.md`). It needs its notes in `CHANGELOG.md` on
`main` before the release gate starts. They are no part of the build
(ADR-0075), so they can be written after the candidate was made:

1. List what was merged since the last release: `gh pr list --state merged
   --base main --search "merged:>=DATE"`, with the date of the last
   release, or `git log --merges vLAST..CANDIDATE`: what was merged after the
   candidate was made is not in the release. For a stable release, start
   at the last stable release, so the betas in between are covered.
2. Read each pull request's description, not only its title. Look for what
   someone who runs irsync will notice: new flags and config keys, changed
   defaults, anything that now refuses to start or fails where it worked
   before, security fixes, and changes to the protocol or to stored state.
3. Add a section to `CHANGELOG.md`, above the older ones, under the
   heading `## vX.Y.Z` exactly as the version is written. When the file
   starts with a `## Next release` section, rename that one instead and keep
   its lines: notes collect there between releases. Start with one or
   two sentences on what the release is about. Then, each only when it has
   something in it: `### Upgrading` (what to do or know before upgrading,
   first because it matters most), `### New`, `### Fixed`, and one short
   `### Behind the scenes` for tests, tooling and dependencies. Name flags
   and config keys as the user types them. When a change belongs to an
   issue, name the issue in square brackets at the end of its line, like
   `[#123]`. Do not list pull requests one by one: GitHub adds that list
   below the section.
4. Write it in the book's style: short sentences, plain words, for people
   who use irsync and have not read the code. For a security fix, say what
   is safer now, and leave out how the problem could have been used.
5. Commit it (`git commit -m 'Release notes for vX.Y.Z' -- CHANGELOG.md`)
   in a pull request to `main`, also for a patch of an older line.
   Say in it that the section wants a read. The maintainer reviews it there.

The release gate refuses a version without its section
(`.github/scripts/changelog-section.sh`). CI does not check it.

The bump script also sets the version that the READMEs and the book tell
people to install (`.github/scripts/install-versions.sh`): they can't be
changed once the release is published. When it lists lines such as "Until
v0.1.0 is out", rewrite those: on `main` before a stable candidate is made, or
on the bump branch of a release without a candidate. CI and the release gate refuse the release
until that is done. Before a release, also read the
install pages for anything else the release makes untrue.

## Setup

`tools/dev-setup.sh` installs the Rust tooling (rustup, toolchain, the
nightly in `fuzz/rust-toolchain.toml`, uv, cargo-nextest, cargo-deny,
cargo-fuzz, cargo-llvm-cov, zizmor, dist, mdbook, mdbook-d2), actionlint, shellcheck,
d2, Zola and vl-convert, at CI's
versions, and checks the system tools; `tools/dev-setup.sh --check` only
reports. The shell script only gets uv, then runs `tools/dev-setup.py`,
which does the rest. On Windows it runs in Git Bash and checks only what
the Windows jobs need; see "Windows" in `book/src/contributing/setup.md`.

Run `tools/dev-setup.sh --check` before any `tools/ci.sh` job, and do
not run the job unless the tools are in shape: the check must end with
`Ready.` (exit 0), and no line marked `missing ... (optional)` may name
a tool that job needs. Such a line says what the tool is for; the pinned
pandoc (`pandoc 3.15, for the text man pages`), for example, is optional
for setup but `check` fails without it. When something is missing, run
`tools/dev-setup.sh` to install it, then check again. If it cannot
install it (a system tool, or no network), stop and tell the user what is
missing. Never work around a missing tool to get a run through, for
example with `MAN_TEXT_REQUIRED=0`, and never report a run with parts
skipped for want of a tool as passing.

## Scripts

New scripts are Python, run by uv: `foo.py` (shebang
`#!/usr/bin/env -S uv run --script` and an inline script block pinning the
same Python as the others), plus the stand-ins `foo.sh` and `foo.cmd` that
run it. `tools/tests/test_uv_programs.py` holds them to that; "The
scripts" in `book/src/contributing/setup.md` describes it. Shell stays
only where uv may be missing: the installers (`site/install.sh`,
`packaging/installer/`, plain `/bin/sh`, and their PowerShell twins for
Windows), `.github/scripts/freebsd-vm.sh`
and the first stage of `tools/dev-setup.sh` (both install uv), and the
fake programs the tests use.

## Tests

A change that touches only Markdown files, `book/` or `site/` needs no
tests, clippy or fmt; CI skips them too. The exception is what the man
pages are built from: the book chapters named in `tools/build-man.py` and
`packaging/man/`. Run `python3 -m unittest discover -s tools/tests` for those;
they need pandoc and mandoc. `tools/build-man.sh OUTDIR` builds the three
pages into `OUTDIR` to look at. The book and site are still built and
checked: on a pull request by CI's `site` job, which runs the build of
`.github/workflows/site.yml` and blocks the merge when it fails, and after
the push to `main` by the site workflow itself, which then deploys.

Everyday run, while working on a change:

```sh
cargo test -q --workspace --all-features --no-fail-fast
```

This skips five slow network-fault (netstress) tests, marked `#[ignore]`.
They take a few minutes, and the first run builds the fault binaries into
`target/netsim/debug`.

Before you push:

```sh
tools/ci.sh quick
```

It takes about half a minute in a worktree that is already built:
formatting, clippy on the workspace, the unit tests of the crates the
change touches, and the integration test files it touches, stopped after
30 seconds. In a stack, add `--base BRANCH` with the branch below. It ends
with what it left to CI, which runs everything on every pull request. Do not
wait for CI before you go on, and do not report `quick` as the full run. If
the change is not Rust, run the job for what you changed, such as
`tools/ci.sh workflows` after a change under `.github/` or
`python3 -m unittest tools/tests/test_NAME.py` after one in `tools/`.

Full regression, when a change is risky or to look into a failure in CI:

```sh
tools/ci.sh check
```

For the other platforms, worth a run after a change to `irsync-platform` or
to code behind a `#[cfg]`:

```sh
tools/ci.sh typecheck
```

It runs clippy for every platform in `tools/typecheck-targets` (Linux
musl, macOS, FreeBSD and Windows, x86_64 and arm64 each) from this
machine, and takes a few minutes. It is not part of `check` or of a bare
`tools/ci.sh`, so run it by name. CI runs it on every pull request. It checks the whole workspace; each
line names a platform, then the crates to leave out there. Add a platform
there; `tools/dev-setup.sh` installs its Rust target.

`check` is the script CI runs: formatting, the tests of `tools/dev-setup.sh`
and of the man page build (it builds the pages and checks them), clippy
with and without OpenTelemetry, every test including those five slow ones
(no other test is ignored), the doc tests, and the check that every flag the
book, the landing page and the README show on an `irsync` command line
exists (`site/tools/check.py --irsync BINARY`). It needs cargo-nextest,
pandoc and mandoc. On GitHub, `check` leaves the clippy with all features
to `typecheck`, and of the two Linux jobs only the x86_64 one runs the
tests of `tools/` and `cargo package` (#1065, #1076); your own run does
all of it.

`tools/ci.sh` with no job runs CI's other jobs too: `deny` (dependencies),
`deny-license-check` (licenses for every platform; blocks a release only),
`workflows` (after a change under `.github/`; the tests in
`.github/scripts/tests`, actionlint and zizmor; on every system, Windows
included),
`shell-scripts` (shellcheck on every shell script), `fuzz-build` (builds
the fuzz targets in `fuzz/` and runs their seeds; Linux only) and
`release-build` (after a change to the release build or packaging; Linux,
or on Windows by name: `tools/ci.sh release-build`).

On Windows, CI builds and tests the whole workspace, the stress
harnesses' end-to-end tests included (#553). The tests that stop a
harness or a child with Ctrl-Break give the test a console first where it
has none, as on a CI runner (`sys::ensure_console`). The Unix-only tests
are behind `#[cfg(unix)]`. The everyday run is the same as elsewhere:

```sh
cargo test -q --workspace --all-features --no-fail-fast
```

and the full run is `tools/ci.sh check` in Git Bash, which covers the same
crates and ends with a smoke run: `filegen` makes a tree, `fileset` records
it, and `irsync` pulls it from a daemon on loopback into a copy that
`fileset` checks against the tree's manifest; then once more after
`filegen` changes the tree. `tools/ci.sh release-build` runs the same
smoke run with the release archive's `irsync` and `fileset`. On Windows
and macOS, `check` also runs the tests in `.github/scripts/tests`, which
on Linux only the `workflows` job runs (#720). On GitHub's Windows runners
`check` leaves them to the `windows-scripts` job (`tools/ci.sh script-tests`)
and clippy to `typecheck` (#988). On a pull request that touches none of
`.github/`, `tools/` and `packaging/`, CI runs these tests on Linux only:
the macOS `check` skips them (`CI_SKIP_SCRIPT_TESTS`) and so does
`windows-scripts` (#1068). It needs
cargo-nextest and uv, not Python, pandoc, mandoc or rsync. A bare `tools/ci.sh` runs
`check` only. Tests that need a symlink skip, with a line that starts
`skipping:`, when the user may not create symlinks, and fail when `CI` is set;
Developer Mode lets them run. Keep the checkout path and `CARGO_TARGET_DIR`
short (CI uses `D:\t`), because the MSVC linker fails on a path over 260
characters.

`tools/ci.sh typecheck` is built on `tools/typecheck-target.sh TARGET`,
which checks one platform, for example
`tools/typecheck-target.sh x86_64-unknown-linux-gnu` from Windows. irsync
has dependencies with C code, so a plain `cargo check --target` stops for
want of a C compiler for that platform. A check never links, so the script
gives those build scripts a stand-in compiler that writes empty files, and
runs clippy with warnings as errors on irsync and all its tests. Install the
target first (`rustup target add TARGET`). It finds what does not compile or
lint there; it runs nothing, so CI still has to run the tests. Run it
alone to check one platform quickly. `tools/dev-setup.sh` installs the
targets in `tools/typecheck-targets`, on Windows too (in Git Bash).

`FUZZ_SECONDS=300 tools/ci.sh fuzz` fuzzes each target for that long; it
runs only when named. See "Fuzzing" in `book/src/contributing/testing.md`.

`tools/ci.sh miri` runs the tests in `MIRI_PACKAGES` (in `tools/ci.py`)
under Miri, which catches undefined behaviour in unsafe code. It is slow
and runs only when named; the nightly workflow runs it too. See "Static
analysis" in `book/src/contributing/testing.md`.

`tools/ci.sh coverage` runs every test under cargo-llvm-cov and writes how
much of the code they run into `target/coverage` (`summary.md` and
`lcov.info`), without the test modules inside source files. It reports
and fails nothing, and runs only when named; the nightly workflow runs it
too and sends `lcov.info` to Codecov. See "Coverage" in
`book/src/contributing/testing.md`.

Every `unsafe` block needs a `// SAFETY:` comment saying why that call is
sound; clippy refuses one without.

`tools/ci.sh freebsd-cross` cross-builds the arm64 FreeBSD tarball on Linux,
with clang and lld against FreeBSD's pinned base system; its binary never
runs. `prerelease-extra.yml` runs it (#718).

`tools/ci.sh freebsd-build` builds the FreeBSD tarball, on FreeBSD x86_64
or arm64. CI does not run it; `freebsd.yml` does, started by hand or from
`prerelease-extra.yml` (see `book/src/contributing/releasing.md`). In the
VM and on the dedicated runners it first runs the tests of `crates/irsync-platform/src/dir_tests/fat.rs`
on a FAT32 volume that `freebsd-vm.sh` makes, and those of
`crates/irsync-platform/src/unix/udp.rs` (#1355), the only tests FreeBSD
gets (#1304); a failure there stops the build.
`prerelease-extra.yml` also packs the Intel Mac tarball, and
`release-extra.yml` adds both tarballs to a draft release (ADR-0045).

A new test of irsync through the fault layer should run in-process on
tokio's paused clock (`with_netsim` in `crates/irsync/tests/common`, as
in `tests/netsim.rs`), which takes seconds, rather than be ignored. Mark
a test that runs the real fault binaries with
`#[ignore = "slow: netsim; run with --include-ignored"]`.

To run only the netsim tests:

```sh
cargo test -p irsync --features netsim          # irsync
cargo test -p irsync-engine --features netsim   # the fault layer's own tests
cargo test -p irsync-netstress -- --include-ignored
```

## Things that trip people up

- **CI runs on GitHub** (`.github/workflows/ci.yml`, Linux and Windows,
  and `macos.yml`) for every push to `main` and every pull request. Its jobs run
  `tools/ci.sh` (its jobs are in `tools/ci.py`), so change a check there, not in the workflow. Run it locally
  first anyway: a macOS-only failure is cheaper to find here. Each
  target has a tier (`docs/adr/ADR-0043-target-tiers.md`). A pull
  request tests Tier 1 (the musl, MSVC and `aarch64-apple-darwin`
  targets) and compiles every tier (`typecheck`). Tier 2 (the two
  `-linux-gnu` targets) runs in `prerelease.yml`, nightly or by hand,
  and in the release gate. Tier 3 (`x86_64-apple-darwin`, x86_64 and arm64 FreeBSD) is only built, never
  tested (but for FreeBSD's tests on a FAT32 volume and of its UDP sockets, #1304 and #1355), in `prerelease-extra.yml`, by hand, where a red job leaves the run
  green: look at the jobs themselves, and tell the user about such a
  failure rather than call the run passing.
- **Every platform-specific call goes in
  `crates/irsync-platform/src/`**, behind `Dir` and the crate's other
  functions: `crates/irsync/tests/platform_rule.rs` fails when a file of
  another crate names `nix`, `libc`, `std::os::unix`, `std::os::windows`, `std::os::fd`,
  `windows_sys` or `winapi_util` (the shared helpers in `tests/common` are
  exempt), or when a file in `src/` names `target_os`: give a choice by
  system a name in the platform crate instead. The test also fails when
  another crate lists `nix`, `libc`, `windows-sys` or `winapi-util` as a
  dependency. Test a change there in
  `crates/irsync-platform/src/dir_tests.rs`, which runs on every platform. The attack
  tests (`dir_tests.rs`, the `attack` module of `tests/containment.rs` and
  the receiver's planner in `session/receiver/planner.rs`) must still pass on Linux, macOS and Windows. See
  `book/src/contributing/platform.md`.
- **No new `mod.rs`.** A module `foo` lives in `foo.rs`, next to the
  `foo/` folder for its children, so files are easy to tell apart. The
  only `mod.rs` files are the `tests/common/mod.rs` of a crate, because a
  `tests/common.rs` would build as a test of its own. clippy's
  `mod_module_files` lint refuses any other, and
  `crates/irsync/tests/module_file_rule.rs` does the same for the whole
  repository, `fuzz/` included.
- **No `setup`, `update`, `install` or `patch` in the name of a test
  file, binary or crate.** Windows takes such a program for an installer
  and will not start it without admin rights, which stops the whole test
  run for a developer there; CI has admin rights and does not see it.
  `crates/irsync/tests/program_name_rule.rs` refuses such a name on
  every system. Use another word (`set_up_e2e.rs`, `upgrade_e2e.rs`).
- **GNU rsync 3.1 or newer must be on `PATH`.** Without it,
  `crates/irsync/tests/rsync_compare.rs` passes without checking anything.
  macOS ships an older rsync: `brew install rsync`.
- **`fuzz/` has a `Cargo.lock` of its own.** After any change to
  `Cargo.lock`, run `tools/sync-fuzz-lock.sh` and commit both files.
  `tools/ci.sh check` fails if they differ.
- **`cargo test -p irsync-stress` alone does not build the binaries it needs.** Use
  `cargo test --workspace`, or run `cargo build --workspace` first.
- **The site holds the book once per release channel**, and `/book/` is
  the released one, not `main`. Read "The books" in
  `book/src/contributing/website.md` before you link to a new book page
  from the landing page.
- **Formatting is checked on push** by `.githooks/pre-push`. Install it once
  per clone: `git config core.hooksPath .githooks`.
- **The web admin panel's app is checked in** (`crates/irsync-web/app`), built
  from the workspace in `web/` (ADR-0059), which has a `Cargo.lock` of its
  own and is not part of `cargo test --workspace`. After a change under
  `web/`, to `crates/irsync-web-api`, or to `site/tokens.json` or
  `site/package-lock.json`, rebuild it on Linux with
  `tools/build-web-app.sh` and commit it. `tools/ci.sh web-app` runs the
  checks of `web/` and fails when the page differs from a fresh build.
- **The Windows text man pages are checked in** (`crates/irsync-man/pages`)
  and must match the book. After a change to a chapter named in
  `tools/build-man.py` or to `packaging/man/`, rebuild them with
  `tools/build-man.sh --format text --platform windows crates/irsync-man/pages`
  and commit them too. That needs the pandoc in
  `crates/irsync-man/pages/pandoc-version`, which `tools/dev-setup.sh`
  installs. `.githooks/pre-commit` refuses a commit that leaves them out
  of date, and `tools/ci.sh check` fails.

# ADR-0027: Release from a branch per release line, with the tag pushed last

- **Status:** Accepted; its test step and the pinned branch are superseded by [ADR-0045](ADR-0045-release-from-a-prerelease-run.md)
- **Date:** 2026-11-11
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `area:ci`, `area:packaging`, `os:freebsd`, `github_actions`
- **Issues:** [#322](https://github.com/irsync-dev/irsync/issues/322), [#89](https://github.com/irsync-dev/irsync/issues/89), [#369](https://github.com/irsync-dev/irsync/issues/369), [#389](https://github.com/irsync-dev/irsync/issues/389), [#238](https://github.com/irsync-dev/irsync/issues/238), [#253](https://github.com/irsync-dev/irsync/issues/253), [#313](https://github.com/irsync-dev/irsync/issues/313), [#410](https://github.com/irsync-dev/irsync/issues/410), [#423](https://github.com/irsync-dev/irsync/issues/423), [#574](https://github.com/irsync-dev/irsync/issues/574), [#330](https://github.com/irsync-dev/irsync/issues/330), [#516](https://github.com/irsync-dev/irsync/issues/516), [#517](https://github.com/irsync-dev/irsync/issues/517), [#518](https://github.com/irsync-dev/irsync/issues/518), [#523](https://github.com/irsync-dev/irsync/issues/523), [#542](https://github.com/irsync-dev/irsync/issues/542), [#370](https://github.com/irsync-dev/irsync/issues/370), [#578](https://github.com/irsync-dev/irsync/issues/578), [#581](https://github.com/irsync-dev/irsync/issues/581)
- **Pull requests:** [#9](https://github.com/irsync-dev/irsync/pull/9), [#13](https://github.com/irsync-dev/irsync/pull/13), [#14](https://github.com/irsync-dev/irsync/pull/14), [#15](https://github.com/irsync-dev/irsync/pull/15), [#22](https://github.com/irsync-dev/irsync/pull/22), [#59](https://github.com/irsync-dev/irsync/pull/59), [#60](https://github.com/irsync-dev/irsync/pull/60), [#65](https://github.com/irsync-dev/irsync/pull/65), [#94](https://github.com/irsync-dev/irsync/pull/94), [#102](https://github.com/irsync-dev/irsync/pull/102), [#107](https://github.com/irsync-dev/irsync/pull/107), [#131](https://github.com/irsync-dev/irsync/pull/131), [#136](https://github.com/irsync-dev/irsync/pull/136), [#150](https://github.com/irsync-dev/irsync/pull/150), [#152](https://github.com/irsync-dev/irsync/pull/152), [#228](https://github.com/irsync-dev/irsync/pull/228), [#229](https://github.com/irsync-dev/irsync/pull/229), [#232](https://github.com/irsync-dev/irsync/pull/232), [#242](https://github.com/irsync-dev/irsync/pull/242), [#323](https://github.com/irsync-dev/irsync/pull/323), [#414](https://github.com/irsync-dev/irsync/pull/414), [#420](https://github.com/irsync-dev/irsync/pull/420), [#425](https://github.com/irsync-dev/irsync/pull/425), [#428](https://github.com/irsync-dev/irsync/pull/428), [#507](https://github.com/irsync-dev/irsync/pull/507), [#522](https://github.com/irsync-dev/irsync/pull/522), [#571](https://github.com/irsync-dev/irsync/pull/571), [#575](https://github.com/irsync-dev/irsync/pull/575), [#579](https://github.com/irsync-dev/irsync/pull/579), [#582](https://github.com/irsync-dev/irsync/pull/582). The first design, of 2026-11-11, predates the project's pull requests.
- **Supersedes:** none

This ADR is written after the fact. It records how an irsync release is
made, and how that changed in four steps between 2026-11-11 and
2026-11-26. Its sources are four design specifications that no longer
exist: `docs/superpowers/specs/2026-11-11-release-automation-design.md`,
`docs/superpowers/specs/2026-11-15-release-branches-and-tag-last-design.md`,
`docs/superpowers/specs/2026-11-16-freebsd-manual-build-design.md` and
`docs/superpowers/specs/2026-11-26-release-branch-per-line-design.md`.
It also draws on the pull requests that carried them out. Where later
work changed a detail, the text says so, and says what the code does
today. The step-by-step guide is `book/src/contributing/releasing.md`.

## Summary

A maintainer starts a release by hand, with a version. GitHub Actions
checks the version, runs the full test suite on the commit, and only then
builds that exact commit. The tag `vX.Y.Z` is created last, together with
the public GitHub Release, so a release that fails leaves no tag and its
number can be tried again. Every release of a line `X.Y` (alphas, betas,
`X.Y.0`, patches) is cut from one branch, `release-X.Y`. FreeBSD is not a
release target yet: one hand-started workflow tests a version there and
hands back a tarball, and it can never block a merge or a release.

## Context

On 2026-11-11 the only way to get irsync was `cargo install --git`,
which needs a Rust toolchain. The README and the book said "Release
binaries will be provided once the beta starts." There were no tags. The
workspace version lived in the root `Cargo.toml`
(`[workspace.package]`), and every crate inherited it.

Facts the design had to live with:

- `.github/workflows/ci.yml` ran on Linux and macOS: fmt, both clippy
  runs, and every test, the slow network-fault tests included (six then;
  five today).
- The build bakes in the git commit (`crates/irsync/build.rs` then,
  esh-version in `irsync-engine` today, see ADR-0040), so a release build must run
  from a real checkout of the released commit.
- The `irsync` crate's default features were `["otel"]`. Release builds
  use the defaults. The `netsim` and `test-hooks` features must never be
  in a release build.
- irsync.org is a Cloudflare Worker with static assets, built from
  `site/` by `.github/workflows/site.yml`: staging on a push to `main`,
  production by a hand-started promotion.
- Over ssh, the client copied its own binary to the server when both ran
  the same system and CPU. So the released Linux binary has to run on
  whatever Linux the server runs, not only on the client's.
- `fileset` "shares no code with irsync" (README then), so it can check
  irsync's copies without inheriting its bugs. Neither crate may depend
  on the other. (Today that still holds for the two crates themselves.
  `fileset` uses two small shared crates: `irsync-glob`, the wildcard
  matcher of `fileset list`, and `irsync-man`, which shows the manual
  pages and depends on no other irsync crate; see
  [ADR-0032](ADR-0032-man-pages.md). The code that records and checks a
  tree is fileset's own.)

Three things came up later and forced the next decisions:

- **Used-up version numbers (2026-11-15).** A release started when
  someone pushed a `v*` tag. The tag rules make every `v*` tag permanent.
  A release that failed after the push used up its number. That happened
  twice: `v0.1.0-alpha.1` and `v0.1.0-alpha.2` are tags with no release.
  For a stable release, which users see in Homebrew, apt and dnf, a gap
  between 1.1.x and 1.2.1 was judged not acceptable. Also, every release
  was cut from `main`, so a fix for a released version could only ship
  together with everything else on `main`.
- **FreeBSD (2026-11-16).** irsync has to run on a few FreeBSD storage
  boxes, and should later be in FreeBSD's ports collection. Nobody had
  built or tested it there.
- **Releases with no branch (2026-11-26,
  [#322](https://github.com/irsync-dev/irsync/issues/322)).** Only `X.Y.0`
  created `release-X.Y`, and only patches were
  cut from it. `0.1.0-alpha.4` and `0.1.0-beta.6` had no branch. The book
  of each release should be able to link to the branch it came from, and
  a fix should be able to go into a line before its stable release.

Constraints that are not ours to change:

- A published GitHub Release is immutable here. A file built afterwards
  cannot be attached to it.
- A hand-started workflow run uses the workflow file of the ref it starts
  on, and a hand-started workflow only exists once it is on `main`.
- The built-in `GITHUB_TOKEN` cannot be given a ruleset bypass.
- A ruleset bypass cannot name one deploy key; it lets every deploy key
  of the repository past (`tools/github_settings.py`).

### Requirements

From the first design (2026-11-11):

- Must: a release of `vX.Y.Z` produces a GitHub Release for that version
  with no further manual steps. (Changed on 2026-11-18: the maintainer
  now signs and publishes a draft; see "What changed later".)
- Must: nothing is published unless the full CI regression passes on the
  released commit.
- Must: there is one definition of "the CI tests", in `ci.yml`. A second,
  hand-copied one that can drift counts as failure.
- Must: no release, tap update or package-repo update for a commit whose
  tests did not all pass, or for an untagged push.
- Must: a release needs no site deploy or promotion, and the site never
  serves a stale installer.
- Must: no package files in the history of the main `irsync` repository.
- Must: release platforms Linux x86_64, Linux aarch64 and macOS aarch64.
- Must: five ways to install, fed by the same release: tarballs with
  checksums, a one-line installer at `https://irsync.org/install.sh`,
  Homebrew (`brew install irsync-dev/tap/irsync`), an apt repository at
  `https://dist.irsync.org/apt` and a dnf repository at
  `https://dist.irsync.org/rpm`. apt and dnf users add the repository
  once; upgrades then arrive by `apt upgrade` and `dnf upgrade`.
- Must: the release setup is generated and kept up with cargo dist, and
  no generated file is edited by hand.

From the tag-last design (2026-11-15):

- Must: a failed release that has not yet created its GitHub Release
  leaves no tag. Running it again with the same version works.
- Must: the tag points at exactly the commit the full test suite passed
  on, even if someone pushes to the branch while the tests run.
- Must: a tag and its GitHub Release are created together or not at all.
- Must: the tag protection is not weakened. Nobody, admins included, can
  move or delete a `v*` tag.
- Must: `release.yml` stays generated; no path publishes without the full
  test suite.
- Must: `release-X.Y` branches are protected like `main`: changes only
  through a pull request, `CI result` must pass, no force push, no
  deletion.
- Should: GitHub refuses a hand-pushed `v*` tag. If that is not possible
  without editing `release.yml`, a hand-pushed tag is caught instead.

From the FreeBSD design (2026-11-16):

- Must: one command starts a run that tests a chosen version in a FreeBSD
  VM and says pass or fail.
- Must: a passing run hands back `irsync-x86_64-unknown-freebsd.tar.xz`,
  laid out like the release tarballs, with a SHA-256 file.
- Must: the run never starts on a push or a pull request, and never
  becomes part of `CI result`. A red FreeBSD run blocks nothing.
- Must: no FreeBSD-only commands live in the workflow file, so they can
  be run on a FreeBSD machine by hand.

From the branch-per-line design (2026-11-26):

- Must: every release, alpha and beta included, comes from `release-X.Y`.
- Must: the tested commit is the released commit.
- Must: only one workflow ever force-pushes a release branch, through a
  narrow exception for that workflow alone. No person gets a bypass.
- Must: the gate refuses a release whose order on the line is wrong, also
  when the preparing step was skipped.

### Out of scope

Non-goals named in the sources:

- Publishing crates to crates.io. All workspace crates stay unpublished.
  (Changed on 2026-12-12: every crate is published, see
  [ADR-0041](ADR-0041-publish-crates-to-crates-io.md).)
- Shipping the test tools (`irsync-stress`, `irsync-netstress`,
  `filegen`). A release holds exactly two programs, `irsync` and
  `fileset`.
- macOS x86_64 and other Linux architectures. Windows was a non-goal on
  2026-11-11; it became a release target later (see "What changed
  later").
- macOS code signing and notarisation. Downloads by curl and Homebrew
  are not quarantined, so the channels above did not need them (now
  tracked in [#370](https://github.com/irsync-dev/irsync/issues/370)).
- Automatic version bumping, changelog writing or tag creation by hand.
- Changing what CI does for pushes to `main` and pull requests.
- More than one stable line at a time. Once 1.3.0 is out, `release-1.2`
  gets no more releases. The process does not stop you, but nothing is
  built for it.
- Automating the cherry-pick from `main` to a release branch.
- Recovering a version number after the GitHub Release exists.
- Deleting old release branches. The `Release branches` rule forbids
  deletion, so that work will need its own exception.
- Rebasing a release branch after `X.Y.0`; releasing from anything but
  `release-X.Y`.
- For FreeBSD: a tarball on the release page, `curl | sh` on FreeBSD,
  the ssh upload to a FreeBSD server, the port, a `pkg add` package, a
  build with the ports tree's own Rust, arm64, and an attestation for the
  tarball.

Held by other ADRs:

- The `release` environment that holds every secret, attestations, the
  offline minisign key and how anyone verifies a download:
  [ADR-0031](ADR-0031-release-gate-and-verifiable-files.md).
- The rulesets as code and `tools/github_settings.py`:
  [ADR-0029](ADR-0029-repository-governance-and-hardening.md).
- Pinned Actions and pinned tools:
  [ADR-0030](ADR-0030-dependencies-and-pinned-tools.md).
- The man pages in the tarballs and packages, and irsync's own
  installer: [ADR-0032](ADR-0032-man-pages.md).
- The install over ssh and how it matches `install.sh`:
  [ADR-0011](ADR-0011-pairing-and-first-use-over-ssh.md).
- The site, and the book per release channel that reads the
  `release-X.Y` branches: [ADR-0026](ADR-0026-website-and-book.md) and
  [ADR-0034](ADR-0034-docs-per-release-channel.md).
- The Windows port itself:
  [ADR-0010](ADR-0010-windows-port-and-platform-crate.md).

## Options considered

### How the test gate hooks into cargo dist (2026-11-11)

**Option 1: Patch dist's generated `release.yml` by hand.** This was the
first attempt. It needed hand patches to a generated file, and the
maintainer then ruled that no generated file is ever edited by hand.
Dropped the same day.

**Option 2: Our own gate workflow that launches `release.yml`
(chosen).** dist generates `release.yml` with `dispatch-releases = true`,
so it starts only when launched. `release-gate.yml` calls `ci.yml` as a
reusable workflow and launches `release.yml` only when every job passed.

- **Good:** one definition of the tests; the generated file stays
  generated.
- **Bad:** anyone with write access can launch `release.yml` by hand from
  the Actions tab and skip the gate. The maintainer accepted this gap;
  the guide says never to do it.

### Linux libc (2026-11-11)

**glibc builds.** A glibc binary built on GitHub's current Ubuntu runners
needs a recent glibc and fails on older servers (RHEL 9 and its clones
ship glibc 2.34). Lost, because the client copies itself to the server
over ssh.

**Static musl builds (chosen, the maintainer's decision).** One static
binary serves the tarball, the installer, Homebrew on Linux, the `.deb`
and the `.rpm` alike.

- **Bad:** musl's default memory allocator can be slow under heavy
  multithreaded allocation. Measuring that, and switching to another
  allocator such as mimalloc if needed, was named a follow-up and not
  part of the work. Measured since: mimalloc saves a daemon CPU but costs a client
  too much memory ([ADR-0024](ADR-0024-performance-and-durability-defaults.md), decision 14); jemalloc costs far less, and the
  musl builds use it (decision 20).

### Two programs in one release package (2026-11-11)

cargo dist puts the binaries of one Cargo package into one archive, and
`irsync` and `fileset` are separate crates that must stay independent.

**A release-only crate** (`crates/irsync-release`, with two thin `main`
functions) was the designer's recommendation. The builder was free to
pick another mechanism, as long as the two stay independent and there is
one release package.

**A generic dist package (built).** `packaging/dist/dist.toml` is a
non-Cargo package whose build script (`packaging/dist/build.py`) builds
both crates. Neither crate depends on the other, and no extra crate
exists. Why the builder preferred it was not recorded at the time.

### Where `install.sh` comes from (2026-11-11)

**A redirect** from `irsync.org/install.sh` to the newest release's
installer was discussed first. It lost: a redirect cannot choose between
stable, beta and alpha.

**A small version-independent script (chosen).** `site/install.sh` names
no version, so it never goes stale and a release needs no site deploy.

### Hand-pushed tags: block or catch (2026-11-15)

**Block.** A "restrict creations" rule for `refs/tags/v*`, with the
workflow's built-in token as the only exception. The design said to try
this first. It turned out that GitHub cannot let only the workflow's
built-in token create tags without editing `release.yml`
([#22](https://github.com/irsync-dev/irsync/pull/22)).

**A GitHub App, or a patch to `release.yml`.** Ruled out in advance:
keeping `release.yml` untouched wins.

**Catch (built).** Tag creation stays open. A pushed tag no longer starts
anything, so a stray tag can release nothing; at worst it uses up a
number. The gate refuses to run while a `v*` tag without a release
exists, and `tools/github_settings.py check` reports such tags.

### FreeBSD (2026-11-16)

**A. A hand-started run, with the tarball as a download from the run
(chosen).** It cannot block anything, it gets binaries onto the boxes,
and it shows whether FreeBSD works before releases depend on it.

**B. FreeBSD as a fourth release target.** The tarball is on the release
page and the install script works. But it builds on every release, and a
FreeBSD failure stops the release. Planned as the next step, once a few
betas have passed with A.

**C. Like A, plus a native package for `pkg add`.** Dropped: the port
will do this job.

### Bringing work onto `release-X.Y` (2026-11-26)

**1. Fast-forward only, and refuse commits of the branch's own for
now.** The smallest change; the released commit is the tested one on
`main`; no force push. Rejected by the maintainer: the machinery for
commits on the branch should be in place now.

**2. A real rebase (chosen).** Handles commits on the branch from the
start. It costs a force push to a protected branch, a rebase that can
stop on a conflict, and a released commit that may differ from `main`'s.
The gate's full test run covers that commit.

**A rebase inside the gate** was also weighed and lost. The gate tests
`GITHUB_SHA`, the commit it was started on, and pins exactly that
commit. A rebase inside the gate would make a new commit the run never
tested. With the branch prepared first, the gate stays as it is.

## Decision

### 1. Release automation (2026-11-11)

We will build releases with cargo dist and GitHub Actions, behind a gate
of our own that runs the full CI suite first. Decided by the maintainer:

- cargo dist plus GitHub Actions; distribution through GitHub.
- Only a tag starts a release, and only when all CI tests pass. (The
  trigger changed on 2026-11-15; the test rule did not.)
- Platforms: Linux amd64, Linux arm64, macOS arm64. Linux binaries are
  static musl builds. Linux arm64 builds on GitHub's native arm runners
  (`ubuntu-24.04-arm`).
- Channels: tarball, `curl | sh` installer, Homebrew, an apt repository
  and a dnf repository. apt and dnf are proper repositories, hosted on
  GitHub Pages from a separate repository `irsync-dev/packages`, at
  `dist.irsync.org`.
- The version bump is made by hand; everything else is automatic.
- The gate reruns the full suite even if the same commit already passed
  on `main`. That costs a few minutes and avoids relying on an earlier
  run's result.
- The gate also runs the full suite on the shipped Linux targets. An
  input of `ci.yml` (`plan`, any non-empty value) adds matrix entries for
  `x86_64-unknown-linux-musl` and `aarch64-unknown-linux-musl`, so the
  tested binary matches the shipped one. On ordinary pushes and pull
  requests the input is unset.
- Every package holds both `irsync` and `fileset`. There is no separate
  fileset package. Only `irsync` is copied to servers over ssh.
- The `.deb` and `.rpm` packages are made from the binaries dist built,
  not from a second compile. They install `/usr/bin/irsync` and
  `/usr/bin/fileset` and, at the time, nothing else: no systemd unit, no
  config files.
- Pre-releases: `vX.Y.Z-beta.N` and `vX.Y.Z-alpha.N`. They go through the
  same gate and produce a GitHub Release marked as a pre-release. They do
  not go to Homebrew, apt or dnf.
- `install.sh` picks the latest stable release by default. `--beta`
  picks the newest beta if it is newer than the latest stable. `--alpha`
  (the designer's call) picks the newest release of any kind, so it never
  installs something older than `--beta` would. "Newer" compares versions
  in semver order, not publish dates. The script needs only `sh`, `curl`
  or `wget` and standard tools, no `jq`.
- The package maintainer and signing identity is
  `irsync releases <releases@irsync.org>`.
- Updates of the package repository are serialised, and old versions are
  pruned so the site stays well under GitHub Pages' limit of about 1 GB.

What the builder settled, of the points left open: dist 0.34.0 with a
`dist-workspace.toml`; nfpm (`packaging/nfpm.yaml`) for both package
formats; `apt-ftparchive` and `createrepo_c` for the metadata
(`packaging/update-repo.py`); the newest 3 versions kept; the flags
`--beta` and `--alpha`.

### 2. The tag comes last, and patches come from release branches (2026-11-15)

We will start a release with a workflow run that is given the version,
and create the tag only together with the GitHub Release
([#22](https://github.com/irsync-dev/irsync/pull/22)). Decided in the
conversation:

- Tag last. The gate checks, tests and builds without any tag existing.
  dist's `release.yml` ended with `gh release create`, which creates a
  missing tag at the commit of its own run, together with the release.
  That made tag-last possible without editing the generated file.
- Release branches are named `release-X.Y`. All `X.Y.Z` patch releases
  are cut from them.
- A fix lands on `main` first, through a pull request, and is then copied
  down with `git cherry-pick` through a pull request into the branch.
- Hand-pushed `v*` tags are blocked if GitHub allows it with
  `release.yml` untouched; otherwise they are caught. They are caught.

Calls the designer made without asking, marked so at the time:

- The workflow derives the source branch from the version, instead of
  taking a branch as a second input.
- Pre-releases always come from `main`; a `1.2.1-beta.1` from
  `release-1.2` is not supported. (The first half changed on 2026-11-26.)
- The bump branches are named `bump-vX.Y.Z`, not `release-vX.Y.Z`
  (the name [#13](https://github.com/irsync-dev/irsync/pull/13) gave them), so
  they cannot be confused with
  `release-X.Y`.
- The tag-push trigger is removed completely, not kept alongside.
- `main` is not bumped automatically after `X.Y.0`.

How the open problems were solved:

- **Pinning.** The gate makes a short-lived branch `pinned/vX.Y.Z` at the
  tested commit and launches `release.yml` there, so a push during the
  tests cannot change what is released. A ruleset, `Pinned release
  commits`, lets the gate create and delete these branches and lets
  nobody move one.
- **The `release` environment** opens only for runs on a `v*` tag. So
  packages, Homebrew and notes run in `release-resume.yml` on the new
  tag, not in the gate, which runs on a branch.
- **Who may start a release.** The design left this open, with one rule:
  do not make it weaker. Nothing changed then: anyone with write access
  can start the gate, and no approval comes before the GitHub Release. No
  record of the choice was found. Today the gate ends at a draft that
  only the maintainer's offline signature makes public (since
  2026-11-18), and the approval of `release` covers the packages,
  Homebrew and winget. See
  [ADR-0031](ADR-0031-release-gate-and-verifiable-files.md).
- **Release branches and CI.** `ci.yml` also runs on pushes to
  `release-*`, and the `Release branches` ruleset gives them the rules of
  `main`.
- **Release notes.** For a stable release the change list starts at the
  previous stable release, picked by version, which is also right for a
  patch.

### 3. A FreeBSD run, started by hand (2026-11-16)

We will test FreeBSD with a hand-started workflow and no release target
yet ([#59](https://github.com/irsync-dev/irsync/pull/59)). Decided with the
maintainer: approach A, x86_64 only, the
ssh upload left out. The rest were the designer's calls:

- `.github/workflows/freebsd.yml` has `workflow_dispatch` as its only
  trigger, with the inputs `ref` (tag or branch) and `freebsd` (default
  `14`). It runs from `main` and takes the version to test as an input,
  because older tags do not have the workflow file.
- FreeBSD 14 by default: a binary built on the oldest supported release
  also runs on newer ones, and not the other way round.
- Rust comes from rustup, not from the `rust` package: that gives the
  version in `rust-toolchain.toml`, the one every other platform is
  tested with.
- The VM action runs as root, and the daemon refuses to start as root,
  so the run creates an ordinary user for the tests.
- The work is done by the scripts of the tested version:
  `.github/scripts/freebsd-vm.sh`, then `tools/ci.sh check
  freebsd-build`. A version from before this change cannot be tested.
- `check` runs on FreeBSD as elsewhere. A slimmer test set there would be
  a nextest profile chosen by `uname`, not a change in the workflow.
  None was needed: `.config/nextest.toml` has no FreeBSD profile.
- Nothing is cached in the VM. The time limit is two hours.
- The work has two parts: first a run that starts and reports honestly,
  even if red; then fixes until it is green. A small fix goes in. Anything
  that changes how irsync behaves on FreeBSD, or that leaves a test out
  there, goes back to the maintainer first. The design had part 1 merge
  first and part 2 follow in its own pull requests, because a
  hand-started workflow exists only once it is on `main`. In the end
  both parts shipped in
  [#59](https://github.com/irsync-dev/irsync/pull/59): the run was tried
  from a scratch branch with a temporary push trigger, so the fixes could
  go in before the merge.

### 4. A branch for every release line (2026-11-26)

We will cut every release of `X.Y` from `release-X.Y`
([#322](https://github.com/irsync-dev/irsync/issues/322),
[#323](https://github.com/irsync-dev/irsync/pull/323)):

```
release-1.3:  1.3.0-alpha.1 -> alpha.2 -> 1.3.0-beta.1 -> beta.2 -> 1.3.0 -> 1.3.1
```

- The first release of `X.Y` creates the branch.
- Order, checked before anything is built: an alpha follows a lower
  alpha or starts the line; a beta follows an alpha or a lower beta; a
  stable follows an alpha, a beta or a lower stable. Anything else is
  refused.
- A line may start with a beta or a stable. That passes with a
  `::warning::` that it is not the usual order.
- Pre-releases are only of `X.Y.0`. `1.3.1-beta.1` is refused (the
  designer's call, from the order above).
- While `main` is on the line and `X.Y.0` is not out, each release first
  rebases `release-X.Y` onto `main`. Commits of the branch's own are
  carried along. Including `X.Y.0` in this phase was the designer's call.
- After `X.Y.0` the branch is no longer rebased. Patches land through
  pull requests.
- Lines overlap. `main` may move on to `1.4.0-alpha.1` before `1.3.0` is
  out. From the moment `main`'s version is no longer `X.Y.*`, the branch
  is no longer rebased: its remaining betas and `X.Y.0` are bumped with a
  pull request to `release-X.Y`, like a patch. So a bump goes to `main`
  for a pre-release or `X.Y.0` while `main` is on `X.Y`, and to
  `release-X.Y` otherwise.
- The preparing step refuses while a draft release or a `pinned/vX.Y.*`
  branch of the line exists, so a release half-way out is never rebased
  under (the designer's call).
- A rebase that stops on a conflict changes nothing. The maintainer
  rebases by hand into a branch of their own, outside `release-*`, and
  hands it in. The workflow checks that it sits directly on `main`'s tip
  and that its commits are the old branch's own, in order, by subject and
  author (not by content: resolving the conflict changes content). A
  commit that `main` already has may be missing; nothing may be added.
- Fixes go to lines still before their `X.Y.0`, and to the newest stable
  line (the designer's call; it replaced "only the newest `release-X.Y`
  branch gets fixes").
- `release-resume.yml` no longer creates branches.
- Moving over: `release-0.1` is created once, by hand, at
  `v0.1.0-beta.6`.

The exception for the force push, of the options the design left open (a
deploy key or a GitHub App): a deploy key, `RELEASE_BRANCH_KEY`, in a new
environment `release-branch` that only `main` can use and that needs the
maintainer's approval. The `Release branches` ruleset lets every deploy
key past, so `tools/github_settings.py check` insists that this is the
only one.

### What changed later, and what is true today

- **2026-11-15: packages are not attached to the release.** The first
  design attached the `.deb` and `.rpm` files to the GitHub Release. The
  supply chain work ([#9](https://github.com/irsync-dev/irsync/pull/9)) took
  them off; they get attestations and
  live in `irsync-dev/packages`. The same work moved the Homebrew push
  from dist into `.github/workflows/publish-homebrew.yml`, so
  `release.yml` needs no secret (`publish-jobs = []` in
  `dist-workspace.toml`). See
  [ADR-0031](ADR-0031-release-gate-and-verifiable-files.md).
- **2026-11-16: the installer is our own.** dist's shell installer gave
  way to `irsync-installer.sh`, built by `packaging/installer/`, so the
  man pages can be installed too
  ([ADR-0032](ADR-0032-man-pages.md)). `installers` in
  `dist-workspace.toml` is now `["homebrew"]` only. The tarballs and the
  packages also carry the man pages.
- **2026-11-18: the gate ends at a draft, and publishing creates the
  tag** ([#94](https://github.com/irsync-dev/irsync/pull/94), part of
  [#89](https://github.com/irsync-dev/irsync/issues/89)). As built on
  2026-11-15,
  `release.yml` created the tag and the release together at its end.
  Now it creates a draft, which has no tag. The maintainer signs the
  files offline with `.github/scripts/sign-release.sh` and publishes with
  `--publish` ([#102](https://github.com/irsync-dev/irsync/pull/102));
  publishing creates the tag and starts
  `release-resume.yml`. Tag-last still holds, one step later. Two
  earlier rules bent with it: "no further manual steps" no longer holds,
  and dist no longer manages `release.yml` (`allow-dirty = ["ci"]`).
  `.github/scripts/release-yml.sh write` regenerates the file with dist
  and makes the release a draft, and `release-yml.sh check` replaces
  `dist generate --check`. The file is still never edited by hand.
  Between this change and 2026-11-26, `release-resume.yml` created
  `release-X.Y` for a new `X.Y.0`.
- **2026-11-20: a missing file.** Both `v0.1.0-beta.6` drafts came out
  without `dist-manifest.json`, and `sign-release.sh` refused them. The
  artifact listing in dist's `host` job had not caught up with an upload
  made seconds before. `release-yml.sh` now copies the file the job
  itself wrote ([#152](https://github.com/irsync-dev/irsync/pull/152)).
- **2026-11-22: release notes.** Every release needs a section in
  `CHANGELOG.md`; a test and the gate refuse a version without one
  ([#228](https://github.com/irsync-dev/irsync/pull/228),
  [#229](https://github.com/irsync-dev/irsync/pull/229),
  [#232](https://github.com/irsync-dev/irsync/pull/232)).
- **2026-11-29 and 30: Python.** The release programs in
  `.github/scripts/` and `tools/ci.sh` moved to Python under uv, with
  `.sh` and `.cmd` stand-ins
  ([#425](https://github.com/irsync-dev/irsync/pull/425),
  [#428](https://github.com/irsync-dev/irsync/pull/428),
  [#389](https://github.com/irsync-dev/irsync/issues/389)). The
  packaging scripts moved the same way
  ([#420](https://github.com/irsync-dev/irsync/pull/420)).
- **2026-12-05 and 06: Windows.** Windows became a release target:
  `x86_64-pc-windows-msvc` and `aarch64-pc-windows-msvc` zips,
  `site/install.ps1` and winget
  ([#507](https://github.com/irsync-dev/irsync/pull/507),
  [#522](https://github.com/irsync-dev/irsync/pull/522),
  [#369](https://github.com/irsync-dev/irsync/issues/369)).
  winget takes every release, betas and alphas in their own packages.
- **2026-12-09: `release.yml` hardened.** Its top-level token is
  read-only, and dist is installed from a checked archive
  ([#579](https://github.com/irsync-dev/irsync/pull/579),
  [#582](https://github.com/irsync-dev/irsync/pull/582)).
- The prepare workflow does not share a concurrency group per line with
  the gate, as the design said. It has one group of its own
  (`release-prepare`), and `.github/scripts/prepare-check.sh` refuses
  while a gate run is going.

## Consequences

### What gets better

- People install irsync without a Rust toolchain, through the channel
  they already use.
- A failed release costs nothing: no tag, no gap in the numbers, and the
  same version can be run again.
- A patch `X.Y.Z` can ship with only a fix, while `main` carries
  unfinished work.
- Every released version has a branch that the books and a later fix can
  point at.
- FreeBSD is tested on demand without slowing down everyday work.

### What gets worse, or harder

- A release has more steps: a bump pull request, the prepare run, the
  gate, signing, publishing, the approval of `release`, and the site
  promotion.
- The prepare workflow force-pushes a protected branch, and a rebase can
  stop on a conflict that the maintainer resolves by hand.
- A released commit on `release-X.Y` may differ from any commit on
  `main`. Only the gate's test run vouches for it.
- The gate reruns the whole suite for every release.
- `irsync-dev/packages` grows with every release, because git keeps the
  pruned files in its history. The guide says how to squash it.
- A FreeBSD run builds everything from scratch, and its tarball is not on
  the release page and has no attestation.

### Risks

- Someone launches `release.yml` by hand and skips the tests. Accepted;
  the guide forbids it.
- Someone pushes a `v*` tag by hand. It cannot be deleted and uses up its
  number. The gate then stops every release until a later version is
  released. `v0.1.0-alpha.1` and `v0.1.0-alpha.2` are the only tags the
  check accepts without a release (`.github/scripts/stray-tags.py`).
- A change to a workflow file lands on the branch while the gate runs.
  GitHub then refuses to let the gate create the `pinned/` branch.
- A second deploy key would also pass the `Release branches` ruleset.
  `tools/github_settings.py check` reports any other key.
- Starting the gate twice for one version: the second run deletes the
  draft the first one made.

### Open points

- Tag protection for `v*` was "recommended but not required" on
  2026-11-11. It is required now (the `Release tags` ruleset).
- FreeBSD as a fourth release target (approach B) waits until a few
  betas have passed the hand-started run. It needs a way for dist to
  build there, and a decision on whether a FreeBSD failure stops a
  release. The port, arm64 FreeBSD and an rc.d service hint are open too
  (`TODO.md`, "Open items from the FreeBSD work").
- Left over from the final review of
  [#323](https://github.com/irsync-dev/irsync/pull/323), recorded in
  [#322](https://github.com/irsync-dev/irsync/issues/322): a
  fixed branch may drop any commit of the branch's own; branch creation
  is a plain push; a rebase that fails without a conflict shows git's raw
  error; the conflict message says `version=VERSION`; a failed delete of
  the fixed branch turns the job red; the message is confusing when only
  `dist.toml` is off; `X.Y.1` may follow a beta without `X.Y.0`.
- Deleting old release branches, such as alpha-only lines.
- Alpha and beta channels for Homebrew, apt and dnf
  ([#523](https://github.com/irsync-dev/irsync/issues/523)), and
  testing a release before it is public
  ([#542](https://github.com/irsync-dev/irsync/issues/542),
  [#516](https://github.com/irsync-dev/irsync/issues/516),
  [#517](https://github.com/irsync-dev/irsync/issues/517)).
- A release-notes-only push to a bump pull request reruns full CI
  ([#330](https://github.com/irsync-dev/irsync/issues/330)). `sha256.sum` ends
  with an empty line
  ([#518](https://github.com/irsync-dev/irsync/issues/518)).

## Impact

- **Users:** release files for Linux x86_64 and arm64, macOS on Apple
  Silicon and, since 2026-12-05, Windows x64 and arm64. `install.sh` with
  `--beta` and `--alpha`. Stable releases in Homebrew, apt and dnf;
  every release in winget.
- **Wire protocol:** None.
- **Stored state:** None.
- **Security:** only the gate starts a release, and nothing is public
  before the tests pass. Tags are permanent. Secrets, attestations and
  signatures are in
  [ADR-0031](ADR-0031-release-gate-and-verifiable-files.md).
- **Platforms:** Linux release binaries are static musl builds. FreeBSD
  x86_64 has a hand-started test run and tarball, and is not a release
  target.
- **Dependencies:** cargo dist 0.34.0, nfpm, `apt-ftparchive`,
  `createrepo_c` and, for FreeBSD, `vmactions/freebsd-vm`. The FreeBSD
  work added the `sysinfo` crate for the open-file count.
- **Performance:** the musl builds use jemalloc, not musl's allocator,
  which cost a daemon 7% more CPU on a first copy and over a third more
  on a re-sync ([ADR-0024](ADR-0024-performance-and-durability-defaults.md), decisions 14 and 20).
- **Documentation:** `book/src/contributing/releasing.md` is the guide.
  The README and the book's introduction list the ways to install.

## Implementation

The code holds the detail. Where to look:

- The gate: `.github/workflows/release-gate.yml`, with
  `.github/scripts/release-start-check.py`, `release-line.py` (the order
  on a line), `pin-release.py` and `stray-tags.py`.
- The build: `dist-workspace.toml`, `packaging/dist/`, the generated
  `.github/workflows/release.yml` and `.github/scripts/release-yml.py`.
- The branch: `.github/workflows/release-prepare.yml`, with
  `prepare-check.py`, `prepare-busy.py`, `prepare-branch.py` and
  `bump-branch.py` (the one place that says where a bump goes) in
  `.github/scripts/`.
- The bump: `.github/scripts/bump-version.py`.
- After publishing: `.github/workflows/release-resume.yml`,
  `packages.yml`, `publish-homebrew.yml`, `publish-winget.yml` and
  `release-notes.yml`; `packaging/build-packages.py` and
  `packaging/update-repo.py`.
- The installer entry points: `site/install.sh` and `site/install.ps1`.
- FreeBSD: `.github/workflows/freebsd.yml`,
  `.github/scripts/freebsd-vm.sh`, the `freebsd-build` job in
  `tools/ci.py` and `packaging/tarball.py`.
- The settings: `tools/github_settings.py` (rulesets `Release tags`,
  `Release branches`, `Pinned release commits`; environments `release`
  and `release-branch`).

History of the first releases. `v0.1.0-alpha.1` and `v0.1.0-alpha.2`
were tagged on 2026-11-12 and have no release. `v0.1.0-alpha.3`,
`alpha.4` and `beta.1` followed with the tag-push flow, their bump
commits pushed straight to `main`. `beta.2` and `beta.3`, both of
2026-11-15, still started with a pushed tag, but their bumps were merged
through pull requests, and
[#13](https://github.com/irsync-dev/irsync/pull/13) made the bump script
work that way. `0.1.0-beta.4` was named as the rehearsal of the
tag-last flow. The draft and signing flow merged on 2026-11-18, after
which each release is a signed draft before it is public.

### How we know it works

- `.github/scripts/tests/test_release_scripts.py` tests the release
  programs against a fake `gh` (`fake_gh.py`).
  `.github/scripts/tests/test_workflow_policy.py` holds the workflows to
  their rules: `freebsd.yml` starts only by hand and no other workflow
  calls it; every Action is pinned to a commit.
  CI's `workflows` job (`tools/ci.sh workflows`) runs both on every pull
  request. `.github/workflows/release-tooling.yml` runs them again, with
  the packaging and installer tests, on pull requests that touch the
  release tooling.
- `tools/tests/test_github_settings.py` tests the settings tool, and
  `tools/github_settings.py check` compares GitHub with the file.
- `crates/irsync/tests/release_version.rs` fails when `Cargo.toml` and
  `packaging/dist/dist.toml` differ, or the changelog section is missing.
- CI's `release build` jobs run the release build for the Linux and
  Windows targets on every pull request that changes code, the way the
  release will.
- `site/tools/test_install.py` tests `install.sh`'s choice of a version
  with `--beta` and `--alpha`.
- [#22](https://github.com/irsync-dev/irsync/pull/22) had run nothing on live
  GitHub when it merged; the rehearsal
  with `0.1.0-beta.4`, with a deliberate failure and a retry of the same
  version, was to be the real test.
- FreeBSD, from [#59](https://github.com/irsync-dev/irsync/pull/59): on
  FreeBSD 14.5 the run passed all 1835 tests
  and built the tarball with both programs and the three man pages. It
  was tried through a scratch branch with a temporary push trigger.

What the first FreeBSD runs found, all fixed in
[#59](https://github.com/irsync-dev/irsync/pull/59):

- The open-file limit code did not compile: `rlim_t` is signed there.
- A refused symlink was reported as "Too many links": FreeBSD answers an
  `O_NOFOLLOW` open of a symlink with `EMLINK`, not `ELOOP`.
- FIFOs could not be created: FreeBSD's `mknod` makes device nodes only.
  FIFOs are now made with `mkfifo` on every system.
- The ssh setup called FreeBSD "an unknown OS". A FreeBSD client can now
  set up a FreeBSD server with its own binary.
- The open-file count in the usage report was missing. It now comes from
  `sysinfo`. It was a few too high on FreeBSD (8 against 5 in one run)
  until [#571](https://github.com/irsync-dev/irsync/pull/571) made it exact
  ([#313](https://github.com/irsync-dev/irsync/issues/313)).

Still open or seen since on FreeBSD:

- Socket files cannot be created there (`TODO.md`).
- Timing-sensitive tests sometimes fail on a slow VM. Of nine full runs,
  five took 550 to 640 s of test time and passed. Four took over 800 s:
  one passed, and three failed with "connection lost", each in
  `netsim::a_dead_zone_forces_a_reconnect_and_the_session_resumes`. The
  cause is not understood. Related reports:
  [#238](https://github.com/irsync-dev/irsync/issues/238) (fixed by
  [#242](https://github.com/irsync-dev/irsync/pull/242)),
  [#253](https://github.com/irsync-dev/irsync/issues/253) (closed) and
  [#423](https://github.com/irsync-dev/irsync/issues/423) (fixed).
- The VM lost `uv` when the scripts moved to Python
  ([#410](https://github.com/irsync-dev/irsync/issues/410),
  [#414](https://github.com/irsync-dev/irsync/pull/414)), and the tool tests
  picked up a fake `python3` there
  ([#574](https://github.com/irsync-dev/irsync/issues/574),
  [#575](https://github.com/irsync-dev/irsync/pull/575)).

### When to revisit

- A few betas have passed the FreeBSD run: decide on FreeBSD as a fourth
  release target.
- A second stable line needs fixes at the same time as the newest one.
- GitHub lets a ruleset bypass name one deploy key, or lets the built-in
  token create tags under a "restrict creations" rule: the stray-tag
  check and the single-deploy-key rule could then go.
- cargo dist can make a draft release, or can build on FreeBSD:
  `release-yml.sh` or the `freebsd-build` job could shrink.
- Old release branches pile up and need deleting.

## References

- `book/src/contributing/releasing.md`: the guide to cutting a release,
  what to do when a step fails, and the one-time setup.
- `book/src/contributing/supply-chain.md`: the tokens, secrets and
  settings behind the release.
- [#322](https://github.com/irsync-dev/irsync/issues/322) and
  [#323](https://github.com/irsync-dev/irsync/pull/323): a branch for every
  release line.
- [#22](https://github.com/irsync-dev/irsync/pull/22): the tag last, and
  release branches for patches.
- [#59](https://github.com/irsync-dev/irsync/pull/59): the FreeBSD run, and
  what it found.
- [#94](https://github.com/irsync-dev/irsync/pull/94) and
  [#89](https://github.com/irsync-dev/irsync/issues/89): the draft release and
  offline signing.
- [#369](https://github.com/irsync-dev/irsync/issues/369),
  [#507](https://github.com/irsync-dev/irsync/pull/507) and
  [#522](https://github.com/irsync-dev/irsync/pull/522): Windows as a release
  target.
- [ADR-0029](ADR-0029-repository-governance-and-hardening.md),
  [ADR-0030](ADR-0030-dependencies-and-pinned-tools.md) and
  [ADR-0031](ADR-0031-release-gate-and-verifiable-files.md): the rules,
  pins and secrets this flow runs under.
- [ADR-0032](ADR-0032-man-pages.md) and
  [ADR-0034](ADR-0034-docs-per-release-channel.md): the man pages in the
  release files, and the books that follow the release branches.

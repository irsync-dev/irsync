# ADR-0030: Admit dependencies through cargo-deny, and pin tools and Actions to exact hashes

- **Status:** Accepted
- **Date:** 2026-11-15
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `dependencies`, `github_actions`, `area:ci`, `area:security`
- **Issues:** [#35](https://github.com/irsync-dev/irsync/issues/35), [#124](https://github.com/irsync-dev/irsync/issues/124), [#154](https://github.com/irsync-dev/irsync/issues/154), [#174](https://github.com/irsync-dev/irsync/issues/174), [#209](https://github.com/irsync-dev/irsync/issues/209), [#368](https://github.com/irsync-dev/irsync/issues/368), [#389](https://github.com/irsync-dev/irsync/issues/389), [#581](https://github.com/irsync-dev/irsync/issues/581), [#585](https://github.com/irsync-dev/irsync/issues/585), [#587](https://github.com/irsync-dev/irsync/issues/587), [#1093](https://github.com/irsync-dev/irsync/issues/1093)
- **Pull requests:** [#9](https://github.com/irsync-dev/irsync/pull/9), [#10](https://github.com/irsync-dev/irsync/pull/10), [#73](https://github.com/irsync-dev/irsync/pull/73), [#74](https://github.com/irsync-dev/irsync/pull/74), [#79](https://github.com/irsync-dev/irsync/pull/79), [#90](https://github.com/irsync-dev/irsync/pull/90), [#92](https://github.com/irsync-dev/irsync/pull/92), [#96](https://github.com/irsync-dev/irsync/pull/96), [#97](https://github.com/irsync-dev/irsync/pull/97), [#101](https://github.com/irsync-dev/irsync/pull/101), [#131](https://github.com/irsync-dev/irsync/pull/131), [#132](https://github.com/irsync-dev/irsync/pull/132), [#135](https://github.com/irsync-dev/irsync/pull/135), [#142](https://github.com/irsync-dev/irsync/pull/142), [#148](https://github.com/irsync-dev/irsync/pull/148), [#166](https://github.com/irsync-dev/irsync/pull/166), [#168](https://github.com/irsync-dev/irsync/pull/168), [#234](https://github.com/irsync-dev/irsync/pull/234), [#252](https://github.com/irsync-dev/irsync/pull/252), [#267](https://github.com/irsync-dev/irsync/pull/267), [#412](https://github.com/irsync-dev/irsync/pull/412), [#428](https://github.com/irsync-dev/irsync/pull/428), [#473](https://github.com/irsync-dev/irsync/pull/473), [#480](https://github.com/irsync-dev/irsync/pull/480), [#491](https://github.com/irsync-dev/irsync/pull/491), [#521](https://github.com/irsync-dev/irsync/pull/521), [#530](https://github.com/irsync-dev/irsync/pull/530), [#531](https://github.com/irsync-dev/irsync/pull/531), [#562](https://github.com/irsync-dev/irsync/pull/562), [#582](https://github.com/irsync-dev/irsync/pull/582), [#586](https://github.com/irsync-dev/irsync/pull/586), [#589](https://github.com/irsync-dev/irsync/pull/589)
- **Supersedes:** none

This ADR is written after the fact. Its sources are nine rulings of the
project's supply chain decision file (`docs/SUPPLY_CHAIN_DECISIONS.md`,
decisions 8 to 11, 17, 19, 26, 31 and 32) and one specification of
2026-11-18 (`docs/superpowers/specs/2026-11-18-dev-setup-prebuilt-tools-design.md`).
Neither file exists any more. It covers how a crate gets into the build,
how GitHub Actions and developer tools are pinned, and how updates to them
arrive. Where later work changed a detail, the text says so, and says what
the code does today.

## Summary

Every crate in the build must pass `cargo deny`: no advisory, no
unmaintained or yanked crate, no license off the list, no source but
crates.io, and no second version of a crate. An exception is one line in
`deny.toml` with a reason, and it fails the check as soon as it no longer
matches anything, so it cannot outlive its cause. Every GitHub Action is
pinned to a commit, every developer tool is downloaded at CI's version and
checked against a SHA-256 kept in the repository, and Dependabot proposes
an update only after it has been public for 7 days.

## Context

irsync is built from several hundred crates it does not write, by GitHub
Actions it does not write, with tools (cargo-nextest, cargo-deny, dist,
mdbook, actionlint and others) it does not write. Each is a way for code
nobody here reviewed to reach a user's machine or a release secret. The
supply chain work of November 2026
([#9](https://github.com/irsync-dev/irsync/pull/9)) set out to close the main
ones: a repository takeover, a bad dependency, and a swapped binary. This
ADR holds the "bad dependency" and "swapped tool" parts.

Before [#9](https://github.com/irsync-dev/irsync/pull/9), nothing checked
the dependency tree, Actions were named by version tag, which their owner
can move, and `tools/dev-setup.sh` built its tools from source with
`cargo install`.

The forces:

- irsync has one maintainer. A rule must not need a second person, and an
  exception must not need someone to remember it.
- Most of the tree comes through iroh, OpenTelemetry and fjall. irsync
  cannot change what they depend on; it can only see it and decide.
- irsync is built for several platforms. A crate built only for a platform
  irsync is not built for is not in any binary, yet `Cargo.lock` lists it.
- A fresh developer machine should be ready in a short time
  ([#35](https://github.com/irsync-dev/irsync/issues/35)), but a faster
  setup must not mean trusting an unchecked download.

### Requirements

- Must: a known advisory against a crate in the build fails CI, on a pull
  request and daily on `main`.
- Must: every exception names what it accepts and why, and stops being
  valid when its cause is gone.
- Must: every license in the tree is compatible with irsync's MIT license.
- Must: an Action or a tool cannot change under a name that stays the
  same.
- Must: a tool download with the wrong hash is refused, and never turns
  quietly into something else, such as a build from source.
- Should: a fresh machine compiles none of the developer tools.
- Should: no new tool to install or trust.

### Out of scope

- Who may merge, branch rules, the settings check and the OpenSSF
  Scorecard:
  [ADR-0029](ADR-0029-repository-governance-and-hardening.md).
- The release environment, attestations and signed release files:
  [ADR-0031](ADR-0031-release-gate-and-verifiable-files.md).
- How a release is cut, and how dist writes `release.yml`:
  [ADR-0027](ADR-0027-release-flow-and-branches.md).
- zizmor, CodeQL, Miri and fuzzing as checks of the code:
  [ADR-0033](ADR-0033-fuzzing-and-static-analysis.md). This ADR only
  covers how their tools are installed.
- The choice of single crates: aws-lc-rs and ssh-key in
  [ADR-0035](ADR-0035-cryptography-and-key-exchange.md), the small Windows
  crates in [ADR-0010](ADR-0010-windows-port-and-platform-crate.md).
- `cargo-vet`, reproducible builds and signed commits. The decision file
  listed them as left open, "not now".

## Options considered

Options were recorded for some decisions only. They are listed here in
the order of the Decision section.

### Advisories, licenses and Action pins (decisions 8 to 11, and 19)

Not recorded at the time. The records give each rule's reason and its
"cost if wrong", but name no alternatives.

### What to do about `chrono` (decision 31)

- **Option 1: accept the advisory in `deny.toml`, with the reason.**
  Chosen. The entry names one advisory and no other, so a real
  vulnerability in `chrono` would still be reported.
- **Option 2: keep Windows out of `deny.toml` until irsync itself builds
  there.** Rejected: it would have left the Windows builds of `filegen`
  and `fileset` unchecked.

### How to accept a duplicate crate version (decision 26)

- **Option 1: `multiple-versions = "warn"`.** What
  [#9](https://github.com/irsync-dev/irsync/pull/9) shipped. Rejected in
  [#209](https://github.com/irsync-dev/irsync/issues/209): a new duplicate
  was easy to miss in the CI log, and duplicates built up unnoticed.
- **Option 2: `deny`, with `skip-tree` entries.** Rejected: `skip-tree`
  accepts a crate and all it depends on, and would hide the next duplicate
  in that tree, for example in iroh's or OpenTelemetry's part.
- **Option 3: `deny`, with one `skip` entry per version.** Chosen.

### How to install the developer tools (decision 17)

From the specification for [#35](https://github.com/irsync-dev/irsync/issues/35):

- **Option 1: direct downloads, hashes in the script.** Chosen. It is
  what the script already did for actionlint, adds nothing to trust, and
  refuses a tampered download. Cost: 16 hash lines (at the time) to
  replace by hand when versions move.
- **Option 2: cargo-binstall.** Much less script, and it falls back to
  compiling by itself. It can verify minisign signatures, but only for a
  tool whose own `Cargo.toml` names a signing key
  (`[package.metadata.binstall.signing]`). None of the four tools did at
  the pinned versions, so it would have checked nothing beyond HTTPS.
  Rejected for that, and because it is one more tool to install and trust.
  Worth another look if the tools start signing.
- **Option 3: keep compiling, with a shared build cache.** Rejected: it
  still compiles on a fresh machine, which was the complaint.

The issue's first idea, to let rustup install the tools, was not an
option: rustup only handles toolchains, components and targets.

## Decision

We will admit a crate only through `cargo deny`, pin every Action and
tool to an exact commit or hash, and take updates only after a delay. The
parts follow in the order they were decided. The old ruling numbers are
those of the supply chain decision file.

### Every Action is pinned to a commit (decision 8, 2026-11-15)

Hand-written workflows name each Action by commit, with a `# vX.Y.Z`
comment, and Dependabot updates them. `release.yml` is written by dist,
which cannot write the comment. It gets its pins from
`[dist.github-action-commits]` in `dist-workspace.toml`, and Dependabot
leaves that workflow alone (`exclude-paths` in `.github/dependabot.yml`),
because an edit there would fail `.github/scripts/release-yml.sh check`.
Cost if wrong: the dist table is bumped by hand.

### cargo-deny fails on any advisory; exceptions need a reason (decision 9, 2026-11-15)

`cargo deny --locked check` runs on every change (job `deny`), and the
advisory check runs daily (`.github/workflows/advisories.yml`), so a new
advisory against code nobody touched is still noticed. Unmaintained and
yanked crates fail too. Crates come from crates.io, except a fix that
waits for an upstream release (below). An accepted
advisory goes under `[advisories]` `ignore` in `deny.toml`, with its ID
and the real reason. Cost if wrong: a known hole ships.

The first `deny.toml` allowed one git source besides crates.io: irsync's
fork of iroh, pinned to a commit, and from 2026-11-20 the upstream iroh
repository instead ([#168](https://github.com/irsync-dev/irsync/pull/168)). That entry went on 2026-12-06,
when iroh 1.6 came from crates.io
([#521](https://github.com/irsync-dev/irsync/pull/521)). From 2026-12-22
the noq crates come from irsync-dev's fork of noq, pinned to a commit on
its branch `irsync-1.7`: noq 1.7.0 plus a fix for the ACKs on paths
opened later
([#1093](https://github.com/irsync-dev/irsync/issues/1093)). That entry
goes when a noq release has the fix.

What changed after the first version:

- **2026-11-18, only the platforms we build for count**
  ([#74](https://github.com/irsync-dev/irsync/pull/74)). At first the check
  looked at every crate in `Cargo.lock`, for every platform. On
  2026-11-17 an advisory against a Windows-only crate, `chrono`
  (RUSTSEC-2026-0543), failed CI on every branch, although irsync was not
  built for Windows then. [#73](https://github.com/irsync-dev/irsync/pull/73)
  accepted it; one day later
  [#74](https://github.com/irsync-dev/irsync/pull/74) removed the cause and
  the exception: `deny.toml` got a `targets` list (the three release
  targets, Linux glibc on x86_64 and arm64, and FreeBSD x86_64; Intel
  macOS was not on it), and crates built only for other platforms are
  left out of every check. Their licenses are still checked, by a second
  config with no target list, `deny-license-check.toml`. Its job (first
  `licenses-all`, renamed `deny-license-check` in
  [#79](https://github.com/irsync-dev/irsync/pull/79)) shows a failure on a
  pull request without blocking it, and blocks a release. Cost if wrong: a
  platform we build for but forgot to list goes unchecked.
- **2026-11-23, Windows joins the targets**: see decision 32 below.

Advisories that were accepted and are gone:

| Advisory | Crate | Why accepted | How it left |
| --- | --- | --- | --- |
| RUSTSEC-2026-0459 | bundled SQLite | marked "TEMPORARY": the fix, rusqlite 0.41, was held back by a re-prepare regression | rusqlite was upgraded; the stale entry was removed on 2026-11-19 ([#132](https://github.com/irsync-dev/irsync/pull/132)) |
| RUSTSEC-2024-0449 | `unsafe-libyaml` | unmaintained, not vulnerable; only `filegen` used it | `filegen` moved to a YAML library written in safe Rust, `serde-saphyr`, on 2026-11-20 ([#166](https://github.com/irsync-dev/irsync/pull/166)) |
| RUSTSEC-2024-0436 | `paste` | unmaintained, not vulnerable; a build-time macro reached through iroh's `netwatch` | iroh 1.5 brought a `netwatch` that no longer uses it, on 2026-11-20 ([#168](https://github.com/irsync-dev/irsync/pull/168)) |

One advisory is accepted today: `chrono` (decision 31 below).

### Licenses: today's set, all compatible with MIT (decision 10, 2026-11-15)

`deny.toml` allows the licenses in the tree and no others. Crates
offering a GPL or LGPL alternative (`self_cell`, `r-efi`) are used under
their MIT or Apache option. MPL-2.0 (`attohttpc`, `option-ext`) is
allowed: it is file-level copyleft, and crates.io keeps the sources
available. Cost if wrong: one entry to remove.

Since [#74](https://github.com/irsync-dev/irsync/pull/74) the same list is
in `deny-license-check.toml`, and a test keeps the two equal. Since
2026-12-08 `deny.toml` alone sets `unused-allowed-license = "allow"`
([#530](https://github.com/irsync-dev/irsync/pull/530)): BSD-1-Clause is
used only by `fiat-crypto`, which is built only for platforms
`deny.toml` leaves out, and the job warned about it. The all-platform
check still warns about a license no crate uses.

### Dependabot waits 7 days (decision 11, 2026-11-15)

Dependabot runs weekly, with one grouped pull request per ecosystem, and
proposes a release only 7 days after it came out. Security updates do not
wait. Why: most hijacked releases are found and pulled within days. Cost
if wrong: a wanted update arrives a week later.

Today `.github/dependabot.yml` has three entries: cargo for the
workspace, cargo for `fuzz/` (which has a `Cargo.lock` of its own), and
github-actions. Each is weekly, has a 7-day cooldown and one group.

Two notes from later use:

- The first grouped cargo update, opened on 2026-11-15, proposed
  noq-proto 1.4.0, which closed connections under backpressure. It was
  closed unmerged. On 2026-11-19 `dependabot.yml` got an ignore entry
  for that one version, so the same bump would not come back every week
  ([#101](https://github.com/irsync-dev/irsync/pull/101)). The entry is
  gone today; the workspace is on noq-proto 1.6.
- A full upgrade by hand on 2026-12-09
  ([#562](https://github.com/irsync-dev/irsync/pull/562)) took about 30
  versions that were less than 7 days old. The cooldown binds Dependabot,
  not a maintainer who runs `cargo update`.

### Developer tools are downloaded and checked against hashes in the repo (decision 17, 2026-11-18)

`tools/dev-setup.sh` built cargo-nextest, cargo-deny, cargo-dist and
mdbook from source with `cargo install`: several minutes on a fresh
machine, and again at every version bump
([#35](https://github.com/irsync-dev/irsync/issues/35)). Since
[#90](https://github.com/irsync-dev/irsync/pull/90) it downloads each
project's release binary at the pinned version and refuses one whose
SHA-256 is not the one in the script, as it already did for actionlint.

The design decisions:

- **A wrong hash never turns into a compile.** The tool is reported as
  `refused` and left missing.
- **A failed download (offline) is reported too**, with the command to
  run again, and is not made up for by compiling. A silent five-minute
  build is a worse surprise than a clear message.
- **Cargo builds a tool only where there is no binary for the machine**,
  or where the hashes in the script are for another version than CI's. In
  the second case the script says so; a test fails first, so a version
  bump that forgets the hashes does not pass CI.
- **The versions stay where they were:** nextest and deny in `ci.yml`,
  dist in `dist-workspace.toml`, mdbook in `MDBOOK_VERSION` in
  `site.yml`. The hashes live next to the version they are for.
- **Where the hashes come from:** nextest, deny and dist publish
  `.sha256` files on their releases. mdbook publishes none, so its hashes
  are computed from our own first download.
- **mdbook is held to one version**, like the others. Until then any
  mdbook was accepted locally.
- **CI is not looser than a developer's machine:** `site.yml` checks its
  mdbook download against the same Linux x86_64 hash, and a test holds the
  two equal.
- **Non-goal:** CI's own installs of nextest, deny and dist stayed as
  they were; they already used prebuilt binaries.
- `--check` still changes nothing.

What was downloaded at first (Linux uses the static musl builds, so the
host's libc does not matter; any other platform compiles):

| Tool | Linux x86_64, arm64 | macOS x86_64, arm64 | FreeBSD x86_64 |
| --- | --- | --- | --- |
| cargo-nextest 0.9.151 | musl `.tar.gz` | one universal `.tar.gz` | `.tar.gz` |
| cargo-deny 0.20.2 | musl `.tar.gz` | `.tar.gz` | compile |
| cargo-dist 0.34.0 | musl `.tar.xz` | `.tar.xz` | compile |
| mdbook 0.5.2 | musl `.tar.gz` | `.tar.gz` | compile |

Cost if wrong: the hashes are replaced by hand on each bump, and mdbook's
are only as good as our first download. Revisit if the tools start
signing.

What changed afterwards:

- **2026-11-18, the site build checks mdbook after all.** The
  specification had as a non-goal that no version check comes back into
  `site/build.sh` or `site/serve.sh`. The same day
  [#96](https://github.com/irsync-dev/irsync/pull/96) made `site/build.sh`
  warn on another mdbook, and
  [#97](https://github.com/irsync-dev/irsync/pull/97) made it stop, for a
  deterministic build. That is what the code does today
  (`check_mdbook` in `site/build.py`).
- **2026-11-18, follow-ups from the review**
  ([#92](https://github.com/irsync-dev/irsync/pull/92)): a failed download
  says why; a tool already in `~/.cargo/bin` but hidden by `PATH` is not
  downloaded again; the temporary directory is removed when the script is
  stopped.
- **More tools the same way:** shellcheck on 2026-11-19
  ([#131](https://github.com/irsync-dev/irsync/pull/131)), cargo-fuzz
  ([#135](https://github.com/irsync-dev/irsync/pull/135)) and zizmor
  ([#142](https://github.com/irsync-dev/irsync/pull/142)). cargo-fuzz,
  zizmor and shellcheck publish no hash files; theirs are the ones GitHub
  shows on the release page.
- **2026-11-30, the script is split**
  ([#428](https://github.com/irsync-dev/irsync/pull/428), for
  [#389](https://github.com/irsync-dev/irsync/issues/389)): `tools/dev-setup.sh`
  is a short shell first stage that fetches uv, checked against a hash in
  that script, and `tools/dev-setup.py` does the rest. The tables are
  `TOOL_HASHES_FOR`, `TOOL_SHA256`, `ACTIONLINT_SHA256` and
  `SHELLCHECK_SHA256` there.
- **2026-12-04, Windows**
  ([#473](https://github.com/irsync-dev/irsync/pull/473), for
  [#368](https://github.com/irsync-dev/irsync/issues/368)): the same tools are
  downloaded as Windows builds and checked the same way, in Git Bash.
  cargo-fuzz is left out there: only the Linux fuzz jobs use it.
- **2026-12-09, the release workflow uses the same hashes**
  ([#582](https://github.com/irsync-dev/irsync/pull/582), for
  [#581](https://github.com/irsync-dev/irsync/issues/581)): `release.yml` no
  longer pipes dist's installer into a shell. It installs dist from the
  release archive, checked against the cargo-dist lines of `TOOL_SHA256`.
- **2026-12-10, mdbook-d2 and d2, for the book's diagrams.** mdbook-d2
  0.3.10 (a crate) and d2 0.11.0 (a Go program, so `D2_SHA256`, like
  actionlint) are pinned in `site.yml` and checked against the same hashes
  there, in `tools/dev-setup.py` and, for d2's version, in
  `site/build.py`. d2 0.11.0 was a day old when it was pinned: the
  maintainer took it on purpose, an exception to the 7-day rule (decision
  11). mdbook-d2 publishes its
  SHA-256s on the release page; d2 publishes a `SHA256SUMS` file. One
  exception to "held to one version": mdbook-d2 has no `--version`, so a
  copy that is already there is taken as it is. CI is not affected: it
  always installs the pinned archive.
- **2026-12-10, mdbook 0.5.4** ([#589](https://github.com/irsync-dev/irsync/pull/589), for [#587](https://github.com/irsync-dev/irsync/issues/587)): the pin moved
  from 0.5.2, with the hashes from mdbook's release page. The pages of
  all four books came out the same, apart from the names of mdbook's own
  CSS and JavaScript files.
- **2026-12-10, the pandoc for the text man pages** ([#586](https://github.com/irsync-dev/irsync/pull/586), for
  [#585](https://github.com/irsync-dev/irsync/issues/585)): `tools/dev-setup.py` downloads pandoc at the version in
  `crates/irsync-man/pages/pandoc-version` into `~/.cargo/bin`, on Linux
  and macOS, checked against `PANDOC_SHA256`; a test holds that table to
  the hash `ci.yml` uses. It is optional: only a change to the man pages'
  sources needs it ([ADR-0032](ADR-0032-man-pages.md)).
- **2026-12-31, an update of ten tools**
  ([#1398](https://github.com/irsync-dev/irsync/issues/1398)): each went to
  its newest release that was at least 7 days old. cargo-deny has no
  release binary for Intel Macs since 0.21, so cargo builds it there.

Today eleven tools are installed this way: cargo-nextest, cargo-deny,
cargo-fuzz, cargo-llvm-cov ([#596](https://github.com/irsync-dev/irsync/issues/596), its version in `nightly.yml`), zizmor,
dist, actionlint, shellcheck, mdbook, mdbook-d2 and d2, plus uv in the
first stage and the pandoc for the text man pages.

### A stale advisory exception fails the check (decision 19, 2026-11-19)

`cargo deny` runs with `-D advisory-not-detected`, in the `deny` job
(`job_deny` in `tools/ci.py`) and in `advisories.yml`. Why: an exception
that no longer matches anything would stay for ever and hide the next
advisory against that crate. The case that showed it: the "TEMPORARY"
SQLite exception was still in `deny.toml` after rusqlite had been
upgraded, and `cargo deny` only warned
([#132](https://github.com/irsync-dev/irsync/pull/132)). Cost if wrong: a
crate's fix can make the check fail until the exception is removed, which
is a one-line change.

### A second version of a crate fails the check (decision 26, 2026-11-23)

`deny.toml` sets `multiple-versions = "deny"` and lists each duplicate
we accept under `skip`, one entry per version, with the crate that pulls
it in as the reason ([#209](https://github.com/irsync-dev/irsync/issues/209),
[#252](https://github.com/irsync-dev/irsync/pull/252)). `cargo deny` runs
with `-D unmatched-skip -D unnecessary-skip`, so an entry that no longer
matches fails the check, as a stale advisory exception does. Versions are
written without the last part (`aes-gcm@0.10`), so a patch release needs
no change. The first list had 25 entries (29 today), almost all from
crates irsync does not control: iroh's QUIC stack (the older AES-GCM crates),
OpenTelemetry and the metrics crates (`rand` 0.9), fjall, prost-build,
tonic, and proc macros still on `syn` 2. Cost if wrong: a routine
`cargo update` can fail the check and need a `skip` entry or a fix, and
an upstream fix needs an entry removed.

### One advisory accepted: `chrono` is unmaintained (decision 31, 2026-11-23)

Adding the Windows targets (decision 32) made `cargo deny` look at every
Windows-only crate of the workspace, iroh's included, and it found
RUSTSEC-2026-0543 again. `chrono` is in the build only on Windows,
through `netwatch` (iroh) and `wmi`; no Linux, macOS or FreeBSD build
has it. The advisory says `chrono` is unmaintained, not that it holds a
vulnerability. It is accepted in `deny.toml` with that reason. We asked
upstream to drop it; [#174](https://github.com/irsync-dev/irsync/issues/174)
tracks that and is open. Cost if wrong: if a real vulnerability appears
in `chrono`, the daily check still reports it. Remove the entry when
iroh no longer builds `chrono` on Windows: from then on it matches
nothing, and the check fails until it is removed.

This is the second time the advisory was accepted: first for one day on
2026-11-17 ([#73](https://github.com/irsync-dev/irsync/pull/73), undone by
[#74](https://github.com/irsync-dev/irsync/pull/74)), then for good with the
Windows targets ([#267](https://github.com/irsync-dev/irsync/pull/267)).

### Windows joins the targets in `deny.toml` (decision 32, 2026-11-23)

`filegen` and `fileset` were built for `x86_64-pc-windows-msvc` and
`aarch64-pc-windows-msvc`, so an advisory, a license or a duplicate in a
crate only they use would otherwise have gone unseen
([#267](https://github.com/irsync-dev/irsync/pull/267)). The check now covers
the Windows-only crates of the whole workspace. Since then irsync itself
builds and is tested on Windows
([ADR-0010](ADR-0010-windows-port-and-platform-crate.md)), so the targets
cover shipped code too.

The wider check also showed a second `nix`: `ctrlc` 3.5.2 asked for
`nix` 0.31 while the rest was on 0.32. No single target built both, but
`Cargo.lock` held both and cargo-deny counted them. `ctrlc` 3.5.3, which
takes 0.32, was under a week old on 2026-11-23, so `nix@0.31` got a
temporary `skip`. The skip left `deny.toml` on 2026-12-06
([#491](https://github.com/irsync-dev/irsync/pull/491)).

Cost if wrong: a Windows-only crate we do not answer for can fail the
check after a routine `cargo update`, and then needs the usual fix or
entry.

## Consequences

### What gets better

- A known advisory, a yanked crate, a new license, a new crate source or
  a new duplicate stops a pull request instead of scrolling past in a
  log.
- Exceptions clean themselves up. Every exception that has left
  `deny.toml` so far left because it no longer matched anything: three
  advisories whose crate was upgraded or dropped (SQLite,
  `unsafe-libyaml`, `paste`), the first `chrono` entry when the target
  list took Windows-only crates out of the check, and the `nix` 0.31 skip
  when `ctrlc` caught up. The check now forces that.
- An Action or tool cannot be swapped under a tag or a file name.
- A fresh Linux or macOS machine compiles none of the four tools of
  [#35](https://github.com/irsync-dev/irsync/issues/35). One tool added later is still built there on
  arm64: cargo-fuzz has binaries for x86_64 Linux and Intel Macs only.
- CI, a developer's machine and the release workflow install the same
  bytes of mdbook and dist.

### What gets worse, or harder

- `main` and every open pull request go red for reasons nobody here
  caused: a new advisory or a yanked crate. It has happened: `chrono` on
  2026-11-17, `pin-project-lite` 0.2.18 yanked on 2026-12-02
  ([#480](https://github.com/irsync-dev/irsync/pull/480)), two `serde_json`
  advisories on 2026-12-08
  ([#531](https://github.com/irsync-dev/irsync/pull/531)). Each needs a small
  pull request before other work can merge.
- A routine `cargo update` can need `skip` entries added or removed.
- A tool bump means replacing its hash lines by hand, on every platform.
- The Action pins in `dist-workspace.toml` are bumped by hand when
  Dependabot bumps the other workflows.
- A wanted update arrives a week later through Dependabot.

### Risks

- **A platform we build for is missing from `targets`.** Its crates
  would go unchecked. A test fails when a release target or a Windows
  target is missing; FreeBSD and Linux glibc are listed by hand.
- **A crate in `Cargo.lock` that is never built still counts
  elsewhere.** OpenSSF Scorecard reads the lock file and counted
  advisories `cargo deny` rightly ignores
  ([#154](https://github.com/irsync-dev/irsync/issues/154)). `chrono` stays
  in `Cargo.lock` as an optional part of `wmi` even after the upstream
  fix, until `wmi` is gone.
- **Four tools have no hash file of their own.** mdbook's hashes are
  computed from our own first download; cargo-fuzz's, zizmor's and
  shellcheck's are the ones GitHub shows on the release page. None is a
  file the project signs. A download that was already bad when the hash
  was taken would be trusted.
- **The cooldown can be walked around by hand**, as in
  [#562](https://github.com/irsync-dev/irsync/pull/562).

### Open points

- [#174](https://github.com/irsync-dev/irsync/issues/174): `chrono` in the
  Windows build, waiting on upstream. The `ignore` entry stays until
  then.
- Look at cargo-binstall again if the tools start signing their
  releases.
- `cargo-vet`, reproducible builds and signed commits were left open.
- The first run of [#90](https://github.com/irsync-dev/irsync/pull/90) noted
  that it was not run on a real Mac or FreeBSD machine.

## Impact

- **Users:** none directly. A release cannot be cut while a license in
  the tree, on any platform, is off the list.
- **Wire protocol:** none.
- **Stored state:** none.
- **Security:** this is the dependency and tooling half of the supply
  chain guard. It does not review what a crate does; it checks advisories,
  licenses, sources, duplicates and exact bytes.
- **Platforms:** `targets` in `deny.toml` lists macOS arm64, Linux musl
  and glibc on x86_64 and arm64, FreeBSD x86_64, and Windows on x86_64 and
  arm64. Developer tools are downloaded on Linux, macOS and Windows; on
  FreeBSD only some have a binary, and the rest is compiled or comes from
  `pkg`.
- **Dependencies:** no new crates. New tools in the process: cargo-deny,
  Dependabot.
- **Performance:** none for irsync. Setting up a machine no longer takes
  minutes of compiling.
- **Documentation:** `book/src/contributing/supply-chain.md` ("What
  guards what", "Accepting an advisory", "Accepting a second version of a
  crate") and `book/src/contributing/setup.md`.

## Implementation

- The rules: `deny.toml`, `deny-license-check.toml`,
  `.github/dependabot.yml`, `[dist.github-action-commits]` in
  `dist-workspace.toml`.
- Where they run: `job_deny` and `job_deny_license_check` in
  `tools/ci.py` (started as `tools/ci.sh deny` and
  `tools/ci.sh deny-license-check`), the same jobs in
  `.github/workflows/ci.yml`, and `.github/workflows/advisories.yml`.
- The tools: `tools/dev-setup.sh` (uv) and `tools/dev-setup.py` (the
  rest); the mdbook check in `.github/workflows/site.yml` and
  `site/build.py`; the dist install that
  `.github/scripts/release-yml.sh` writes into `release.yml`.
- Rollout was straight in, with [#9](https://github.com/irsync-dev/irsync/pull/9),
  then tightened step by step as told above. The first Dependabot pull
  request for the Actions followed the same day
  ([#10](https://github.com/irsync-dev/irsync/pull/10)); later ones include
  [#234](https://github.com/irsync-dev/irsync/pull/234),
  [#412](https://github.com/irsync-dev/irsync/pull/412) and
  [#491](https://github.com/irsync-dev/irsync/pull/491).

### How we know it works

- `.github/scripts/tests/test_workflow_policy.py` fails when an Action
  is not pinned to a commit, when `dependabot.yml` loses the weekly
  schedule, the 7-day cooldown or a group, when the `deny` job loses one
  of its `-D` flags, when a `skip` entry has no reason, when the two
  license lists differ, when a Windows target is missing, when the one
  accepted advisory is not `chrono` with [#174](https://github.com/irsync-dev/irsync/issues/174) in its
  reason, when a workflow has a `pip install` without hashes
  ([#148](https://github.com/irsync-dev/irsync/pull/148)), or when
  something downloaded is piped into a shell.
- `tools/tests/test_dev_setup.py` covers: a tampered download is refused
  and nothing is compiled, an offline run reports and does not compile, a
  platform without a binary compiles, a good download installs without
  calling cargo, the hash versions match the pins, and `site.yml` uses
  the same mdbook hash.
- For [#252](https://github.com/irsync-dev/irsync/pull/252): removing one
  `skip` entry failed the check (`error[duplicate]`), and so did an
  entry for a crate that is not in the tree or has only one version.
- For [#90](https://github.com/irsync-dev/irsync/pull/90): all 16 archives
  of the first hash table were downloaded once; every hash matched and
  every archive held the binary where the script expects it. The opt-in
  test `DEV_SETUP_NETWORK=1` downloaded and ran the real tools on Linux
  x86_64.

### When to revisit

- A developer tool starts signing its releases: look at cargo-binstall,
  or check the signature instead of our own hash.
- iroh stops building `chrono` on Windows: the check fails, remove the
  entry and close [#174](https://github.com/irsync-dev/irsync/issues/174).
- irsync starts building for a new platform: add it to `targets`.
- More maintainers join, or the tree grows past what a list of `skip`
  entries can carry: look at `cargo-vet`.

## References

- [#9](https://github.com/irsync-dev/irsync/pull/9): the first version:
  pinned Actions, cargo-deny, Dependabot with a cooldown.
- [#74](https://github.com/irsync-dev/irsync/pull/74): the target list and
  the all-platform license check.
- [#132](https://github.com/irsync-dev/irsync/pull/132): stale advisory
  exceptions fail.
- [#209](https://github.com/irsync-dev/irsync/issues/209) and
  [#252](https://github.com/irsync-dev/irsync/pull/252): duplicate versions
  fail.
- [#267](https://github.com/irsync-dev/irsync/pull/267): Windows targets,
  `chrono` accepted, the `nix` 0.31 skip.
- [#35](https://github.com/irsync-dev/irsync/issues/35) and
  [#90](https://github.com/irsync-dev/irsync/pull/90): downloaded tools with
  hashes in the repository.
- [#174](https://github.com/irsync-dev/irsync/issues/174): `chrono` upstream.
- [#154](https://github.com/irsync-dev/irsync/issues/154): advisories for
  crates in `Cargo.lock` that are never built.
- [#124](https://github.com/irsync-dev/irsync/issues/124): the Scorecard work
  that [#132](https://github.com/irsync-dev/irsync/pull/132) and
  [#148](https://github.com/irsync-dev/irsync/pull/148) belonged to; see
  [ADR-0029](ADR-0029-repository-governance-and-hardening.md).
- `book/src/contributing/supply-chain.md`: what is in place, and how to
  accept an advisory or a duplicate.
- `book/src/contributing/setup.md`: what `tools/dev-setup.sh` installs.

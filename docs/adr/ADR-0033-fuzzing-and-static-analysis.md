# ADR-0033: Check the code with fuzzing and layered static analysis, new checks advisory first

- **Status:** Accepted
- **Date:** 2026-11-19
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `fuzz`, `irsync-proto`, `irsync-engine`, `area:tests`, `area:ci`, `area:security`
- **Issues:** [#124](https://github.com/irsync-dev/irsync/issues/124), [#126](https://github.com/irsync-dev/irsync/issues/126), [#210](https://github.com/irsync-dev/irsync/issues/210), [#329](https://github.com/irsync-dev/irsync/issues/329), [#596](https://github.com/irsync-dev/irsync/issues/596), [#607](https://github.com/irsync-dev/irsync/issues/607)
- **Pull requests:** [#129](https://github.com/irsync-dev/irsync/pull/129), [#135](https://github.com/irsync-dev/irsync/pull/135), [#142](https://github.com/irsync-dev/irsync/pull/142), [#150](https://github.com/irsync-dev/irsync/pull/150), [#218](https://github.com/irsync-dev/irsync/pull/218), [#230](https://github.com/irsync-dev/irsync/pull/230), [#237](https://github.com/irsync-dev/irsync/pull/237), [#372](https://github.com/irsync-dev/irsync/pull/372), [#426](https://github.com/irsync-dev/irsync/pull/426), [#428](https://github.com/irsync-dev/irsync/pull/428), [#450](https://github.com/irsync-dev/irsync/pull/450)
- **Supersedes:** none

This ADR is written after the fact. Its sources are two entries of the
supply chain decision record (decisions 20 and 21 in
`docs/SUPPLY_CHAIN_DECISIONS.md`), the design they came from
(`docs/superpowers/specs/2026-11-19-security-hardening-scorecard-design.md`),
and the pull requests that built them. Those files no longer exist. It
covers the fuzz targets, the static analysis layers, and the rule for how
a new check is brought in. Where the code has moved on since, the text
says what is true on 2026-12-10.

## Summary

irsync fuzzes every entry point that reads bytes from a peer or from
another program, with cargo-fuzz in `fuzz/`: the seeds on every pull
request, ten minutes per target every night. Static analysis comes in
layers: lints that make every `unsafe` block say why it is sound, zizmor
on the workflows, CodeQL on the Rust code and the workflows, and Miri on
the tests it can run. A slow check runs at night, and a check that may
raise false alarms starts advisory and becomes required only once it has
proved quiet.

## Context

On 2026-11-19 the maintainer looked for gaps in the project's security.
The supply chain side was already in place
([ADR-0029](ADR-0029-repository-governance-and-hardening.md),
[ADR-0030](ADR-0030-dependencies-and-pinned-tools.md),
[ADR-0031](ADR-0031-release-gate-and-verifiable-files.md)). Two of the
gaps found that day are the subject of this ADR:

- Nothing fed hostile input to the code that parses what the other end
  sends, or to `fileset`, which opens a manifest that may come from
  someone else.
- There was no static analysis and no code scanning. About 17 `unsafe`
  blocks shipped, checked by no tool.

The forces:

- irsync reads bytes from a peer it may not trust. A crash, a hang or
  runaway memory in a parser is a way to attack a daemon.
- `CI result` is the one required check on `main`. A check that is
  slow, flaky or wrong there blocks every pull request.
- cargo-fuzz and Miri need a nightly Rust. Everything else builds on the
  pinned stable toolchain.
- Most of irsync's `unsafe` code calls the operating system. Miri cannot
  run such calls.
- The repository is public, so a nightly run's log and artifacts are
  public too.

### Requirements

- Must: fuzz each entry point that reads bytes from a peer or another
  program.
- Must: a target that no longer builds, or fails on a checked-in input,
  fails the pull request.
- Must: no fuzz or analysis job makes a pull request slow or flaky. Long
  runs go on a schedule. (An anti-goal of the design.)
- Must: the nightly Rust is pinned to a date and used only for fuzzing
  and Miri.
- Must: every `unsafe` block says why it is sound.
- Must: tool versions live in one place, and `tools/dev-setup.sh`
  installs them
  ([ADR-0030](ADR-0030-dependencies-and-pinned-tools.md)).
- Should: a new check does not block merges until it is known to be
  quiet.

### Out of scope

- The repository rules, the settings check and OpenSSF Scorecard, which
  counts fuzzing and code scanning among its checks:
  [ADR-0029](ADR-0029-repository-governance-and-hardening.md). The
  design behind this ADR was one plan of six pull requests
  ([#129](https://github.com/irsync-dev/irsync/pull/129)); fuzzing was the second and static analysis the third.
  ADR-0029 holds the plan as a whole.
- `cargo deny`, pinned Actions and pinned tools:
  [ADR-0030](ADR-0030-dependencies-and-pinned-tools.md).
- Private vulnerability reporting and the reply time, which say where a
  crash that looks exploitable is reported:
  [ADR-0029](ADR-0029-repository-governance-and-hardening.md).
- The written threat model and the manual review of remote path
  handling ([#126](https://github.com/irsync-dev/irsync/issues/126)). The design left them out on purpose, as easier
  once fuzzing had narrowed where to look. That issue was closed on
  2026-11-22; the threat model is now
  `book/src/explanation/threat-model.md`.
- What the fuzzed code itself must refuse: paths in
  [ADR-0014](ADR-0014-receiver-write-containment.md), peer limits in
  [ADR-0013](ADR-0013-bounded-queues-and-peer-limits.md).
- The other test layers: the stress harness
  ([ADR-0020](ADR-0020-stress-harness.md)) and network-fault testing
  ([ADR-0025](ADR-0025-network-fault-testing.md)).
- The platform crate that now holds irsync's system calls, and with them
  most of its `unsafe` code:
  [ADR-0010](ADR-0010-windows-port-and-platform-crate.md).

## Options considered

The sources recorded options for five questions. Each is told here as it
was recorded; the costs to build and to reverse were not recorded unless
given.

### Whether to fuzz now

The design weighed three sizes of the hardening work.

- **A, full, in risk order.** Fuzzing included. Chosen by the maintainer.
  **Good:** covers the gap most likely to hide a real bug. **Bad:** the
  biggest job, mostly because of fuzzing.
- **B, lean.** The same without fuzzing, which would become its own
  issue. **Good:** quick, and scores well on Scorecard. **Bad:** leaves
  the parsers untested against hostile input.
- **C, deep.** A, plus a threat model and a manual review of remote path
  handling. **Bad:** the review is open-ended, and easier after A has
  narrowed where to look. Filed as [#126](https://github.com/irsync-dev/irsync/issues/126) instead.

### Where fuzzing runs

- **cargo-fuzz in the repository, run by GitHub Actions.** Chosen.
- **OSS-Fuzz or another hosted fuzzing service.** A non-goal of the
  design: "Later, if at all." Decision 20 kept that: "No hosted fuzzing
  service for now." The reason it lost was not recorded beyond that.
  **Cost to reverse:** none recorded; the decision names when to look
  again (see "When to revisit").

### What happens to a failing input of the nightly run

- **Upload it as a public artifact.** Chosen by the maintainer. **Good:**
  a red run is useless without the input. Anyone can run the same public
  fuzzer on the same code, so hiding the input hides little. **Bad:** an
  input that shows a hole is public until the run is deleted.
- **Do not upload it.** Lost for the reason above.

### Whether CodeQL blocks a merge from its first day

- **Advisory first.** Chosen. CodeQL runs and reports, but is not part
  of `CI result` until it has been quiet for a few weeks. **Good:** a
  check that cries wolf on its first day would block every pull request.
  **Cost to reverse:** a settings change, plus one change in
  `.github/workflows/codeql.yml` (see "Open points").
- **Required at once.** Lost for the reason above.

### When Miri runs

- **Every night.** Chosen. **Bad:** undefined behaviour in unsafe code
  is found a day late.
- **On every pull request.** Lost: Miri is about a hundred times slower
  than a normal test run.

For the unsafe lints and for zizmor no alternatives were recorded at the
time.

## Decision

### Fuzz with cargo-fuzz, in `fuzz/` (2026-11-19)

Was decision 20 in `SUPPLY_CHAIN_DECISIONS.md`. Built in [#135](https://github.com/irsync-dev/irsync/pull/135).

We fuzz with cargo-fuzz, in a project of its own in `fuzz/`, with one
target per entry point that reads bytes from a peer or another program.

- **Outside the workspace.** The root `Cargo.toml` excludes `fuzz`, so
  the stable build never sees the targets. They build with the one
  nightly the repository uses, pinned in `fuzz/rust-toolchain.toml`.
  Stable stays the toolchain for everything else.
- **Seeds on every pull request.** The inputs checked in under
  `fuzz/seeds/` (for `manifest` and `pbwalk`, in the crate whose tests
  read them too, [#771](https://github.com/irsync-dev/irsync/issues/771))
  run in the `fuzz-build` job (`tools/ci.sh fuzz-build`),
  which `CI result` needs. It catches a target that no longer compiles,
  and keeps every input that once failed fixed.
- **Ten minutes per target every night.** `.github/workflows/nightly.yml`
  runs `tools/ci.sh fuzz` with `FUZZ_SECONDS: 600`, on a corpus kept in
  the Actions cache. The design had proposed ten minutes as a start and
  left the time, the nightly date and the corpus caching to the builder.
  It had also named the workflow `fuzz.yml`; it was built as
  `nightly.yml`, which Miri shares.
- **A crash fails the run, and the failing inputs are public.** They are
  uploaded as the `fuzz-artifacts` artifact. The maintainer chose to
  keep the upload: a red run is useless without the input, and anyone
  can run the same public fuzzer on the same code. The book says what to
  do with a crash that looks exploitable: download the artifact, delete
  the whole run, report privately, and keep the input out of issues,
  pull requests and commits.
- **No hosted fuzzing service for now.**

Cost if wrong, as recorded: an input that shows a hole is public until
the run is deleted.

The first targets, as [#135](https://github.com/irsync-dev/irsync/pull/135) listed them:

| Target | Code under test | Checks beyond "no crash" |
| --- | --- | --- |
| `frame` | `read_body` and decoding of every message a peer can send | a decoded message encodes and decodes to the same value |
| `delta` | rebuilding a chunk from a delta | encode then decode gives back the input; operations that do not add up are refused |
| `glob` | compiling and matching a pattern | matching finishes within the time limit |
| `manifest` | opening a `.fileset.sqlite` written by someone else | none |
| `relpath` | `RelPath::new` | an accepted path has no `..`, is not absolute, has no empty component |

These are the five the design named, most exposed first. Two choices
made while building:

- `delta` and `glob` read their input in a fixed byte layout, not
  through the `arbitrary` crate, so the seeds can be real encoded data.
- A private function gets a small `#[doc(hidden)] pub` entry point; the
  code is not copied into the target. (The design also allowed a
  `fuzzing` feature.)

The design also ruled, as the builder's call, what to do with a crash
found while building the targets: a small fix goes in the same pull
request with the input as a seed, a larger one in its own pull request
first, and a target with a crash that looks exploitable is left out
until its fix lands, with the maintainer told privately. No target
crashed in the local runs, so none of this was needed.

### Static analysis in layers, with CodeQL advisory first (2026-11-19)

Was decision 21 in `SUPPLY_CHAIN_DECISIONS.md`. Built in [#142](https://github.com/irsync-dev/irsync/pull/142).

We check the code with four layers, each where it costs least.

- **Unsafe lints, on every pull request.** The compiler's
  `unsafe_op_in_unsafe_fn` and clippy's `undocumented_unsafe_blocks`
  are set to `deny` for the whole workspace in the root `Cargo.toml`.
  Every `unsafe` block has a `// SAFETY:` comment that says why that
  call is sound. Crates with no unsafe code forbid it.
- **zizmor, on every pull request.** It lints the GitHub workflows in
  the `workflows` job (`tools/ci.sh workflows`), next to actionlint.
  Exceptions go in `.github/zizmor.yml`, and each gives its reason.
- **CodeQL, advisory.** It reads the Rust code and the workflows
  (`.github/workflows/codeql.yml`) on pull requests, on pushes to
  `main` and once a week. It is not part of `CI result` until it has
  been quiet for a few weeks. Why: a check that cries wolf on its first
  day would block every pull request.
- **Miri, every night.** It runs the tests it can run, on the crates
  that need no system calls (`tools/ci.sh miri`, in `nightly.yml`). Why
  not on every pull request: it is about a hundred times slower.

Cost if wrong, as recorded: undefined behaviour in unsafe code is found
a day late.

### The rule for a new check

The two decisions share one rule, which the design set as an anti-goal
("no fuzz or analysis job that makes a pull request slow or flaky") and
decision 21 applied to CodeQL:

- A check that is fast and exact is required from the start (the unsafe
  lints, zizmor, the fuzz seeds).
- A check that is slow runs on a schedule (the fuzzing itself, Miri,
  and since 2026-12-10 the coverage count).
- A check that may raise false alarms starts advisory. It reports, and
  becomes part of `CI result` only once it has been quiet for a few
  weeks (CodeQL).

### Amendment: the lock file of `fuzz/` (2026-11-20 and 2026-11-22)

Being outside the workspace gives `fuzz/` a `Cargo.lock` of its own.
`fuzz-build` has failed on a stale one since [#135](https://github.com/irsync-dev/irsync/pull/135), but nothing kept
it in step with the main one.

- 2026-11-20: the version bump for v0.1.0-beta.6 failed `fuzz-build`,
  because `.github/scripts/bump-version.sh` updated only the main lock
  file. The script now updates `fuzz/Cargo.lock` too ([#150](https://github.com/irsync-dev/irsync/pull/150)).
- 2026-11-22: [#210](https://github.com/irsync-dev/irsync/issues/210) asked to make a stale `fuzz/Cargo.lock` harder
  to miss, and noted that the two files could pick different versions,
  so that the fuzzed code is not exactly the released code. [#218](https://github.com/irsync-dev/irsync/pull/218)
  added `tools/sync-fuzz-lock.sh`, which writes `fuzz/Cargo.lock` again
  from a copy of `Cargo.lock`, and `--check`, which the `check` job
  runs on the stable toolchain. The issue named the check plus a note as
  the smallest useful step; the pull request built all four of its
  ideas. The script became Python under uv in [#426](https://github.com/irsync-dev/irsync/pull/426).

Dependabot also updates `fuzz/Cargo.lock` (`.github/dependabot.yml`).
`cargo deny` does not check it: those crates are built only for fuzzing
and never ship.

### Amendment: two more targets (2026-11-22)

One target per entry point held as new readers of outside bytes arrived:

- `pbwalk`: bytes as a capture file, listed as `pbwalk --full` does
  ([#230](https://github.com/irsync-dev/irsync/pull/230); see
  [ADR-0028](ADR-0028-protocol-capture-and-pbwalk.md)).
- `redb_manifest`: a file opened as `.fileset.redb` the way
  `fileset list` opens it ([#237](https://github.com/irsync-dev/irsync/pull/237); see
  [ADR-0017](ADR-0017-fileset-walk-hash-and-stores.md)).

There are seven targets today. The table under "Fuzzing" in
`book/src/contributing/testing.md` is the current list, with today's
checks. Two have grown since the table above: `relpath` also refuses a
`.` component and a NUL, and `glob` also checks that a pattern with no
wildcards matches itself.

### Amendment: CodeQL leaves the integration tests out (2026-11-28)

[#372](https://github.com/irsync-dev/irsync/pull/372). CodeQL no longer reads `crates/*/tests/`. Every alert it had
raised there was a test's assert message printing the test's own
arguments and temporary paths, such as the path of a throwaway
passphrase file: ten alerts dismissed by hand as "used in tests", and
one more on a later pull request. Those tests never ship. The product
code is still read in full, its unit tests under `src/` included, and
the cleartext-logging query stays on, so a secret printed by product
code is still found.

### Amendment: CodeQL skips pull requests with no code (2026-12-01)

[#329](https://github.com/irsync-dev/irsync/issues/329), [#450](https://github.com/irsync-dev/irsync/pull/450). CodeQL's Rust analysis spent about 8 minutes on
pull requests that changed only Markdown, the book or the site. Its
`pull_request` trigger now ignores `**/*.md`, `book/**` and `site/**`,
the list `ci.yml` uses on push. Pushes to `main` still run it.

This is safe only while CodeQL is advisory. A required check that never
reports blocks the merge. So decision 21 was extended the same day:
making CodeQL required is a settings change plus one change in
`codeql.yml`, where the skip has to move into a job, as `ci.yml` does
with its `changes` job.

### Amendment: test coverage is measured every night (2026-12-10)

[#596](https://github.com/irsync-dev/irsync/issues/596). Nobody measured how much of the code the tests run, so
nobody could say which parts were untested. `tools/ci.sh coverage` now
runs every test under cargo-llvm-cov and writes the count: a summary per
crate, and the per-line data as an lcov file.

- **Where it runs: every night**, in `nightly.yml`, and on your machine
  when you name it. It builds and runs every test a second time, so by
  the rule above it is a slow check and stays off pull requests.
- **It reports and fails nothing.** There is no lowest allowed number. A
  number that must not fall invites tests written for the number.
- **No outside service.** The summary goes on the run's page and into an
  artifact. Codecov and its like need a token and a third-party GitHub
  App ([ADR-0029](ADR-0029-repository-governance-and-hardening.md)), for a number that one line of the log already gives.
- **Left out:** the doc tests, which only a nightly compiler can count,
  and what the netstress tests' fault binaries run. Those are built into
  a folder of their own, which the report does not read; counting them
  by hand moved the total by a hundredth of a percent.

cargo-llvm-cov is pinned and hash-checked like the other tools
([ADR-0030](ADR-0030-dependencies-and-pinned-tools.md)).

### Amendment: the coverage goes to Codecov (2026-12-11)

[#607](https://github.com/irsync-dev/irsync/issues/607). The number on each night's run page had no history, and
nobody looked at the lines behind it. The nightly coverage job now also
sends its lcov file to Codecov. This replaces "No outside service" in
the amendment above.

- **No token.** The upload uses OIDC: GitHub vouches for the job, and
  Codecov trusts that. Only the coverage job gets `id-token: write`.
  No secret is added, as [ADR-0029](ADR-0029-repository-governance-and-hardening.md) requires.
- **A third-party GitHub App.** Codecov needs its app installed, for this
  repository only. It reads the code to show it next to the counts.
  Accepted by the maintainer.
- **Reports only.** `.github/codecov.yml` turns off its checks and its
  pull request comments, and a failed upload does not fail the run.
  Codecov sees `main` once a night, not pull requests.
- **Pinned.** The action is pinned to a commit, and the uploader it
  downloads to a version; the action checks the uploader's signature
  ([ADR-0030](ADR-0030-dependencies-and-pinned-tools.md)).
- **Test modules are not counted.** cargo-llvm-cov counts the
  `#[cfg(test)] mod tests` blocks inside source files, which run
  whenever their tests do. `tools/ci.sh coverage` takes them out of the
  lcov file and the summary, so the published share is about the code.
  On the data of 2026-12-10 that turned 93.4% of lines into 92.2%.
  Skipping them in the compiler instead (`coverage(off)`) would need a
  nightly compiler and a line in each of the 164 modules.

### What the code does today (2026-12-10)

- `tools/ci.sh` is a stand-in for `tools/ci.py` since [#428](https://github.com/irsync-dev/irsync/pull/428); the
  jobs `fuzz-build`, `fuzz`, `miri` and `workflows` are functions
  there. The Miri list is `MIRI_PACKAGES` in `tools/ci.py`.
- The nightly is `nightly-2026-11-10`. The comment in
  `fuzz/rust-toolchain.toml` says to move it on purpose, to a nightly at
  least a week old on which `cargo fuzz build` and `cargo miri setup`
  both work.
- A target fails on a panic, a crash, an input that takes over 10
  seconds, or memory over 2 GiB. `fuzz` alone runs each target for one
  minute; `FUZZ_SECONDS` changes that.
- Miri runs `irsync-glob`, `irsync-proto`, the delta codec tests
  (`crates/irsync/tests/sub_chunk.rs`), the parts of `fileset` that
  compare, escape and match names, and the Windows name conversion in
  `fileset` and `irsync-platform`. That takes about three minutes after
  the first build. A test that is too slow under Miri, or makes a
  system call, is marked `#[cfg_attr(miri, ignore = "reason")]`. The
  design's starting list was `irsync-glob`, `irsync-proto`,
  `fileset`'s pure parts and `delta`.
- `#![forbid(unsafe_code)]` is in `irsync-glob`, `irsync-proto`,
  `irsync-netstress`, `irsync-multicall`, `pbcap` and `pbwalk`.
  `#![deny(unsafe_code)]` is in `irsync-engine`, `irsync-client`,
  `irsync-daemon`, `irsync-cli`, `irsync-tui`, `irsync-telemetry`,
  `irsync-telemetry-sinks` and the `irsync` binary. `irsync-engine` has
  one allowed block, a call into SQLite in
  `crates/irsync-engine/src/index.rs`. Decision 21 said "forbid"; these
  eight deny instead, so that a block can be allowed with a reason, as
  their comment says: unsafe code is `irsync-platform`'s work, and
  anywhere else it needs its own allow. Single modules deny it too:
  `paths.rs`, `wtf8.rs` and `windows.rs` in `irsync-platform` (with one
  allow, for `windows/native.rs`), and `wtf8.rs` in `fileset` and
  `filegen`.
- `.github/zizmor.yml` ignores, file-wide and each with its reason: the
  build cache in `ci.yml`; three rules in `release.yml`, which dist
  writes; the kept deploy key in `release-prepare.yml`;
  `secrets: inherit` in `release-resume.yml`; and a style hint that
  actionlint rejects, in `release-gate.yml` and `release-resume.yml`.
- CodeQL is still advisory. `tools/github_settings.py` names
  `CI result` as the only required check.

## Consequences

### What gets better

- Hostile input reaches the parsers before an attacker's does: every
  night, on a corpus that grows from run to run.
- A fuzz target cannot rot. `fuzz-build` fails the pull request that
  breaks it.
- An input that once failed stays fixed, once it is added to the seeds.
- Every `unsafe` block carries its own argument, and a new one without
  it does not compile under clippy.
- A workflow mistake, such as a token left on disk after a checkout, is
  caught in the pull request that makes it.
- A new check cannot stop all work on its first day.

### What gets worse, or harder

- A second toolchain. The nightly is used only for fuzzing and Miri, but
  it has to be installed, pinned and moved by hand.
- A second lock file. After any change to `Cargo.lock`,
  `tools/sync-fuzz-lock.sh` must run and both files be committed.
- `fuzz-build` runs on Linux only. A broken target shows on a Mac only
  after the push.
- Miri covers little of the `unsafe` code. Most of it calls the
  operating system, which Miri cannot run; tests on real file systems
  cover those calls instead.
- An advisory check can be ignored. Nothing but the maintainer's eye
  turns a CodeQL finding into a fix.

### Risks

- **A public crash shows a hole.** Reduced by the steps in the book:
  delete the run, report privately. Not removed: the input is public
  until someone does that. Accepted by the maintainer.
- **The nightly run finds nothing because it reaches nothing.** Watched
  when a target is added: libFuzzer's `cov:` number must rise above
  what the seeds alone reach.
- **The corpus is lost.** It lives only in the Actions cache. A lost
  corpus costs the coverage the nights before grew; the seeds remain.
- **CodeQL stays advisory for ever.** See "Open points".
- **An exception in `.github/zizmor.yml` hides a new finding.** The
  ignores are file-wide on purpose, because a line number moves with
  every edit. Each has its reason, and the rule is to fix a finding
  rather than add it there.

### Open points

- **CodeQL is not yet required.** "A few weeks" have passed since
  2026-11-19 without a recorded decision. To make it required: add it
  to the required checks, and first move the Markdown skip in
  `codeql.yml` from `paths-ignore` into a job, as `ci.yml` does.
- **No hosted fuzzing service.** Parked, with the conditions under "When
  to revisit".
- **No number for "quiet".** The sources say "a few weeks" and give no
  count of alerts or weeks.
- **What the nightly runs have found** since 2026-11-19 is not recorded
  in the sources.

## Impact

- **Users:** None. No flag, config key or output changes.
- **Wire protocol:** None. The `frame` target reads the messages; it
  changes none.
- **Stored state:** None.
- **Security:** The code that reads a peer's bytes, a manifest or a
  capture file is fuzzed. Unsafe code is documented and linted. A crash
  found by the nightly run is public. The book says how to handle one
  that looks exploitable, and `SECURITY.md` says how to report it
  privately.
- **Platforms:** `fuzz-build`, the nightly fuzzing and Miri run on
  Linux. The targets can be run by hand on a Mac. The Windows `unsafe`
  blocks are native calls that Miri cannot check; the `windows` CI job
  tests them on real NTFS.
- **Dependencies:** `fuzz/` adds `libfuzzer-sys`, in its own lock file,
  never shipped and not checked by `cargo deny`. The tools cargo-fuzz
  (0.13.2 today) and zizmor (1.32.0 today) are pinned, and
  `tools/dev-setup.sh` installs them with the nightly.
- **Performance:** None for irsync. For CI: `fuzz-build` on every pull
  request that changes code; about 8 minutes of CodeQL on the same (as
  measured in [#329](https://github.com/irsync-dev/irsync/issues/329) on pull requests with no code; the Rust analysis reads
  the whole repository either way); ten minutes per target and about
  three minutes of Miri each night.
- **Documentation:** "Fuzzing", "Static analysis" and "Coverage" in
  `book/src/contributing/testing.md`; a summary in
  `book/src/contributing/supply-chain.md`; the rules in `AGENTS.md`.

## Implementation

Done. The steps were the second and third of the six pull requests of
the hardening plan ([#129](https://github.com/irsync-dev/irsync/pull/129)), both merged on 2026-11-19 and both "for
[#124](https://github.com/irsync-dev/irsync/issues/124)": fuzzing in [#135](https://github.com/irsync-dev/irsync/pull/135), static analysis in [#142](https://github.com/irsync-dev/irsync/pull/142). The
amendments followed in [#150](https://github.com/irsync-dev/irsync/pull/150), [#218](https://github.com/irsync-dev/irsync/pull/218), [#230](https://github.com/irsync-dev/irsync/pull/230), [#237](https://github.com/irsync-dev/irsync/pull/237),
[#372](https://github.com/irsync-dev/irsync/pull/372) and [#450](https://github.com/irsync-dev/irsync/pull/450).

What [#142](https://github.com/irsync-dev/irsync/pull/142) found when the layers were first turned on:

- No unsound `unsafe` block.
- Two `unsafe` `geteuid` calls in the stress tool, replaced by nix's
  safe function.
- zizmor: three checkout steps without `persist-credentials: false`
  (the `check` job of `ci.yml`, and `site.yml`), and no top-level
  `permissions` block in `ci.yml`. All fixed.

How to add a target, and what to do when one fails, is in the book
("Adding a target" and "When a target fails" in
`book/src/contributing/testing.md`).

### How we know it works

- The planted-crash check, done locally for [#135](https://github.com/irsync-dev/irsync/pull/135): a planted panic
  makes `tools/ci.sh fuzz` fail, the other targets still run, and the
  input is saved.
- Each first target's coverage grew past what its seeds reach, and none
  crashed in the local runs.
- `.github/scripts/tests/test_workflow_policy.py` holds the workflows to
  the decision: `fuzz-build` runs on pull requests and is needed by
  `CI result`; the nightly fuzz job runs ten minutes per target, keeps
  the corpus and uploads `fuzz/artifacts`; Miri runs nightly; CodeQL's
  skip list matches `ci.yml`'s, pushes to `main` keep running it, and
  its config leaves out `crates/*/tests/**` and nothing else.
- `tools/ci.sh check` fails on a stale `fuzz/Cargo.lock` and on a fuzz
  target that is not formatted.
- A failure looks like: a red `fuzz-build` on the pull request; a red
  nightly run, which GitHub emails about, with the input in
  `fuzz-artifacts`; a clippy error for an `unsafe` block without its
  comment; a CodeQL alert under the Security tab.

### When to revisit

- The nightly run finds too little, or the maintainer wants crashes kept
  private: look at a hosted fuzzing service again. (From decision 20.)
- CodeQL has been quiet for a few weeks: make it required, after moving
  its skip into a job.
- A new entry point reads bytes from a peer or another program: it gets
  a target.
- Miri learns to run more system calls, or more of the code becomes
  free of them: extend `MIRI_PACKAGES`.

## References

- [#129](https://github.com/irsync-dev/irsync/pull/129): the design and plan of the hardening work.
- [#135](https://github.com/irsync-dev/irsync/pull/135): the fuzz project, the first five targets, the nightly run.
- [#142](https://github.com/irsync-dev/irsync/pull/142): the unsafe lints, zizmor, CodeQL and Miri, with what each
  found.
- [#150](https://github.com/irsync-dev/irsync/pull/150), [#210](https://github.com/irsync-dev/irsync/issues/210), [#218](https://github.com/irsync-dev/irsync/pull/218), [#426](https://github.com/irsync-dev/irsync/pull/426): keeping `fuzz/Cargo.lock`
  in step.
- [#230](https://github.com/irsync-dev/irsync/pull/230), [#237](https://github.com/irsync-dev/irsync/pull/237): the `pbwalk` and `redb_manifest` targets.
- [#372](https://github.com/irsync-dev/irsync/pull/372): CodeQL leaves the integration tests out.
- [#329](https://github.com/irsync-dev/irsync/issues/329), [#450](https://github.com/irsync-dev/irsync/pull/450): CodeQL skips pull requests with no code.
- [#428](https://github.com/irsync-dev/irsync/pull/428): `tools/ci.sh` moved to `tools/ci.py`.
- [#124](https://github.com/irsync-dev/irsync/issues/124): OpenSSF Scorecard, which the two pull requests worked
  towards. [#126](https://github.com/irsync-dev/irsync/issues/126): the threat model, left out of this work.
- [ADR-0029](ADR-0029-repository-governance-and-hardening.md),
  [ADR-0030](ADR-0030-dependencies-and-pinned-tools.md),
  [ADR-0031](ADR-0031-release-gate-and-verifiable-files.md): the rest of
  the supply chain decisions.
- `book/src/contributing/testing.md`, "Fuzzing" and "Static analysis":
  how to run each check today.
- `fuzz/`, `.github/workflows/nightly.yml`,
  `.github/workflows/codeql.yml`, `.github/zizmor.yml`, `tools/ci.py`:
  the code.

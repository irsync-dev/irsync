# ADR-0029: Guard the repository with rules one maintainer can live with, kept as code

- **Status:** Accepted
- **Date:** 2026-11-14
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `area:security`, `area:ci`, `github_actions`
- **Issues:** [#124](https://github.com/irsync-dev/irsync/issues/124), [#126](https://github.com/irsync-dev/irsync/issues/126), [#174](https://github.com/irsync-dev/irsync/issues/174), [#329](https://github.com/irsync-dev/irsync/issues/329), [#325](https://github.com/irsync-dev/irsync/issues/325), [#334](https://github.com/irsync-dev/irsync/issues/334), [#335](https://github.com/irsync-dev/irsync/issues/335), [#578](https://github.com/irsync-dev/irsync/issues/578), [#581](https://github.com/irsync-dev/irsync/issues/581)
- **Pull requests:** [#9](https://github.com/irsync-dev/irsync/pull/9), [#19](https://github.com/irsync-dev/irsync/pull/19), [#20](https://github.com/irsync-dev/irsync/pull/20), [#129](https://github.com/irsync-dev/irsync/pull/129), [#132](https://github.com/irsync-dev/irsync/pull/132), [#135](https://github.com/irsync-dev/irsync/pull/135), [#142](https://github.com/irsync-dev/irsync/pull/142), [#148](https://github.com/irsync-dev/irsync/pull/148), [#149](https://github.com/irsync-dev/irsync/pull/149), [#151](https://github.com/irsync-dev/irsync/pull/151), [#159](https://github.com/irsync-dev/irsync/pull/159), [#168](https://github.com/irsync-dev/irsync/pull/168), [#175](https://github.com/irsync-dev/irsync/pull/175), [#326](https://github.com/irsync-dev/irsync/pull/326), [#350](https://github.com/irsync-dev/irsync/pull/350), [#450](https://github.com/irsync-dev/irsync/pull/450), [#579](https://github.com/irsync-dev/irsync/pull/579), [#582](https://github.com/irsync-dev/irsync/pull/582)
- **Supersedes:** none

This ADR is written after the fact. Its sources are two specifications
(`docs/superpowers/specs/2026-11-14-supply-chain-security-design.md` and
`docs/superpowers/specs/2026-11-19-security-hardening-scorecard-design.md`)
and the entries of a decisions file (`docs/SUPPLY_CHAIN_DECISIONS.md`,
decisions 1, 2, 14, 22 and 23, its introduction and its "Left open"
list). None of these files exists any more. The ADR covers how the
repository itself is guarded: the threats named, the plan made against
them, the rules for a project with one maintainer, the settings kept as
code, vulnerability reporting, and the OpenSSF Scorecard. Where the code
has moved on since, the text says so and says what is true today.

## Summary

irsync guards the way from a commit to a user's install against three
threats: a repository takeover, a bad dependency and a swapped binary.
Every rule works for a single maintainer, and nobody can bypass one,
admins included. The rules are settings held in
`tools/github_settings.py`, which can check them at any time, so they do
not drift unseen. The OpenSSF Scorecard was added last, after the real
gaps were closed: the score describes the project, and nothing is changed
only to raise it.

## Context

irsync is a file sync tool. People run it on machines that hold their
data, often as a daemon. A backdoored irsync would be a backdoor into all
of them. On 2026-11-14 the maintainer named three threats:

1. **Repo takeover.** Someone gets control of `irsync-dev/irsync` (a
   stolen login or token, a crafted pull request, a compromised Action)
   and changes the code or the release process.
2. **Bad dependencies.** A crate irsync links against, directly or
   through another crate, turns malicious, or a known vulnerable version
   stays in.
3. **Tampered binaries.** Users install something other than what CI
   built, through a man-in-the-middle or a takeover of a download source.

One person maintains irsync and is the only admin of the `irsync-dev`
organisation. A small group of maintainers is expected to join later.

### The state on 2026-11-14

Already good, and kept:

- The default workflow token was read-only, and workflows declared narrow
  `permissions` per job.
- No workflow used `pull_request_target`. First-time contributors needed
  approval before their pull requests ran CI.
- `Cargo.lock` was committed and CI used `--locked`. The iroh fork was
  pinned to a commit (`irsync-dev/iroh?rev=28466cc…`).
- The dist, actionlint and nfpm downloads in workflows were checked by
  SHA-256.
- The apt and rpm repositories (`dist.irsync.org`) were GPG-signed.
  `install-updater = false`, so no auto-update.
- All downloads users make went over HTTPS.
- Vulnerability alerts were on.

Gaps:

- `main` had no branch protection and no ruleset.
- The `Release tags` ruleset (`refs/tags/v*`: creation, update, deletion,
  non-fast-forward) had an admin bypass set to `always`. With one admin,
  it stopped nothing.
- The organisation did not require two-factor login.
- All seven secrets were repo-level, and no environments existed:
  `PACKAGES_GPG_PRIVATE_KEY`, `PACKAGES_GPG_PASSPHRASE`,
  `PACKAGES_REPO_TOKEN`, `HOMEBREW_TAP_TOKEN`,
  `CLOUDFLARE_API_TOKEN_DEV`, `CLOUDFLARE_API_TOKEN_PUB` and
  `CLOUDFLARE_ACCOUNT_ID`.
- Actions used movable version tags (`actions/checkout@v6`,
  `Swatinem/rust-cache@v2`, `taiki-e/install-action@v2` and others). The
  Actions setting allowed all actions and did not require SHA pinning.
- Secret scanning and push protection were off.
- Dependabot security updates were off. There was no
  `.github/dependabot.yml`, no `cargo-deny` and no `cargo-audit`.
- There were no build attestations, and immutable releases were off.
- `site/install.sh` downloaded with plain `curl -fsSL` and `wget -qO-`,
  so a redirect could drop to plain HTTP.

### The state on 2026-11-19

After the first round was built ([#9](https://github.com/irsync-dev/irsync/pull/9), merged 2026-11-15),
[#124](https://github.com/irsync-dev/irsync/issues/124) asked for the OpenSSF Scorecard: a scheduled GitHub job that
grades a repository on about 18 security habits and gives a score out of
10. The supply chain side was strong by then. A look on 2026-11-19 found
five gaps of another kind:

1. `deny.toml` still ignored RUSTSEC-2026-0459 (SQLite), marked
   "TEMPORARY". `cargo deny --locked check advisories` warned that no
   crate matched it: `Cargo.lock` had rusqlite 0.42.0 and libsqlite3-sys
   0.40.0. The exception was stale.
2. Nothing fuzzed the code that reads untrusted input.
3. There was no static analysis and no code scanning. About 17 `unsafe`
   blocks shipped, checked by no tool.
4. GitHub's private vulnerability reporting was off. `SECURITY.md` gave
   only an email address.
5. Workflow leftovers: `ci.yml` had no top-level `permissions` block
   (each job had one), and it installed PyYAML with an unpinned
   `pip install`.

### Requirements

- Must: every control works for a solo maintainer now. No rule may need a
  second person. A setting that would lock the maintainer out of merging
  or releasing is wrong.
- Must: moving to a group of maintainers is a change of settings, not a
  redesign.
- Must: the release process keeps working: the gate, the generated
  `release.yml`, the packages and notes workflows, the resume path and
  dry runs.
- Must: no hand edit that dist overwrites. `release.yml` is generated by
  dist; changes go through dist's config or through the script that
  regenerates the file.
- Must: no noise. Dependabot and the checks must not make a stream of
  pull requests or red builds that the maintainer learns to ignore.
- Must: settings changed through the GitHub API are recorded in the
  repository, so they can be checked or applied again.
- Must (2026-11-19): no change made only to raise the Scorecard score. A
  check that is low for a reason we accept stays low, and the reason is
  written down.
- Must (2026-11-19): no fuzz or analysis job that makes a pull request
  slow or flaky. Long runs go on a schedule.
- Must (2026-11-19): no new secret, and no token with more than it needs.
- Must (2026-11-19): every new check runs from `tools/ci.sh` where it
  can, and every new workflow follows the existing rules: Actions pinned
  by commit, least permissions, `persist-credentials: false`, covered by
  `.github/scripts/tests/test_workflow_policy.py`.

### Out of scope

- How dependencies are admitted (`cargo-deny`, licences, sources,
  Dependabot's 7-day wait), pinned Actions and pinned developer tools:
  [ADR-0030](ADR-0030-dependencies-and-pinned-tools.md). That includes
  decisions 8 to 11, 17, 19, 26, 31 and 32 of the old decisions file.
  Decisions 27 to 30, the crates for the Windows calls, are in
  [ADR-0010](ADR-0010-windows-port-and-platform-crate.md).
- The `release` environment and its secrets, attestations, immutable
  releases, the Homebrew formula, the offline keys, minisign signatures
  and `site/install.sh`:
  [ADR-0031](ADR-0031-release-gate-and-verifiable-files.md). This ADR
  keeps only the plan they came from and the rule that they share.
- How a release is cut, release branches and the tag pushed last:
  [ADR-0027](ADR-0027-release-flow-and-branches.md).
- The fuzz targets and the layers of static analysis:
  [ADR-0033](ADR-0033-fuzzing-and-static-analysis.md). This ADR keeps
  why they were done before the Scorecard, and in which order.
- The cryptography crates:
  [ADR-0035](ADR-0035-cryptography-and-key-exchange.md).

## Options considered

### For the first round (2026-11-14)

Not recorded at the time as competing options. The specification named
single controls and rejected some of them; those are under "Non-goals"
in the Decision below.

During review, three conflicts in the plan came up. The maintainer took
the recommended way out of each:

1. Immutable releases against packages attached after publishing: the
   `.deb` and `.rpm` files live on `dist.irsync.org` only.
2. A resume workflow that ran from `main` against secrets that open only
   from tags: resume runs from the tag.
3. One approval per release was really two, and dist's Homebrew job can't
   use an environment: two clicks were accepted, and the Homebrew job was
   replaced with our own.

What became of these is in
[ADR-0031](ADR-0031-release-gate-and-verifiable-files.md).

### For the hardening round (2026-11-19)

#### Option A: Full, in risk order

One plan, six pull requests: the SQLite exception, fuzzing, static
analysis, reporting, workflow leftovers, Scorecard.

- **Good:** covers the gap most likely to hide a real bug (parsers never
  tested against hostile input).
- **Bad:** the biggest job, mostly because of fuzzing.

#### Option B: Lean

The same without fuzzing, which becomes its own issue.

- **Good:** quick, and scores well.
- **Bad:** leaves the parsers untested against hostile input.

#### Option C: Deep

Option A, plus a written threat model and a manual review of remote path
handling.

- **Good:** covers what no tool can do.
- **Bad:** the review is open-ended, and easier after A has narrowed
  where to look.

#### Scorecard first

Run the Scorecard first and use its findings as the to-do list. Not
considered further: the maintainer wanted it last.

The maintainer chose A. C's extra part was filed as [#126](https://github.com/irsync-dev/irsync/issues/126).

## Decision

### 1. One plan against three threats (2026-11-14)

We will close the ways bad code could reach what users install, using
what GitHub offers, in three groups. The plan was built in [#9](https://github.com/irsync-dev/irsync/pull/9).

**Against a repo takeover:**

- Two-factor login required for the `irsync-dev` organisation. The
  maintainer uses a passkey or a hardware key, not SMS.
- A ruleset on `main` (decision 2 below) and one on release tags
  (decision 3).
- A `release` environment for the signing key and the publishing tokens,
  open only from `v*` tags and only after the maintainer approves. Two
  approval clicks per stable release were accepted on 2026-11-14.
- A `site` environment for the Cloudflare secrets, open only from
  `main`. The plan left open where `CLOUDFLARE_API_TOKEN_DEV` goes; it
  went into `site` with the other two.
- Every Action pinned to a full commit SHA, and the repository setting
  that requires it turned on.
- Secret scanning and push protection on.
- The same account and branch rules for the other repositories that feed
  users: `irsync-dev/iroh`, `irsync-dev/homebrew-tap` and
  `irsync-dev/packages`. In the iroh fork the pinned commit lived on a
  branch `irsync-1.3.0`, so `irsync-*` branches are protected from
  deletion and force-push; a newer upstream version gets a new
  `irsync-*` branch, so a rebase never needs a force-push. The release
  jobs push to the tap and packages repositories directly, so those have
  no pull request rule, only no force-push and no deletion.

**Against bad dependencies:** `cargo-deny` as a required check with a
committed `deny.toml`, a daily advisory run on `main`, GitHub's
dependency review on pull requests, and Dependabot for `cargo` and
`github-actions`, weekly, grouped, with a 7-day cooldown that security
updates skip. The details and what changed later are in
[ADR-0030](ADR-0030-dependencies-and-pinned-tools.md).

**Against tampered binaries:** build attestations for every archive,
installer and package; immutable releases; `site/install.sh` refusing
plain HTTP; fine-grained tokens limited to one repository each with contents
write only; the GPG primary key offline with only a signing subkey on
GitHub; and verification documented, not enforced by the install script. The
details and what changed later are in
[ADR-0031](ADR-0031-release-gate-and-verifiable-files.md).

**Non-goals, with the reasons recorded:**

- `cargo-vet` (recording a review of every crate). Too much for one
  person with about 594 crates. Revisit once there is a group.
- `site/install.sh` refusing to install without a verified attestation.
- Signed commits required on `main`.
- Reproducible builds.
- Auto-update. It stays off.

No reason was recorded for the last four. The decisions file listed
`cargo-vet`, reproducible builds and signed commits again as "left open:
not now".

**Who decided what.** The maintainer named the threats, accepted the two
approval clicks and settled the three review conflicts. These calls were
proposed during the design and not objected to, or settled while writing the
specification: the 7-day Dependabot cooldown with weekly grouped updates;
a manual approval on each release through the `release` environment;
protecting `irsync-*` branches in the iroh fork; duplicate crate versions
warning rather than failing (changed later, see
[ADR-0030](ADR-0030-dependencies-and-pinned-tools.md)); attestations for
the `.deb` and `.rpm` files too; the `site` environment; the same
protections on the `iroh`, `homebrew-tap` and `packages` repositories;
and the documentation and the settings script.

### 2. Rules a single maintainer can live with (2026-11-15)

Was decision 1 in `SUPPLY_CHAIN_DECISIONS.md`.

`main` takes changes only through a pull request that passed `CI
result`, with 0 required approvals, and nobody can bypass that, admins
included. No force-push, no deletion. The `release` environment lets the
maintainer approve their own release (`prevent_self_review` is off).

Why: irsync has one maintainer, and a rule that needs a second person
would block all work.

Cost if wrong: a stolen account can still merge its own pull request.
Two-factor login is the guard there.

The plan named the CI jobs and the `cargo-deny` check as required status
checks. It also saw the trap: `ci.yml` skipped changes to Markdown,
`book/` and `site/` through `paths-ignore`, so such a pull request would
never report the required checks and could never merge. What was built
is one required check, `CI result` (the job `ci-result` in
`.github/workflows/ci.yml`), which needs every other CI job and reports
on every pull request, docs-only ones included. The `pull_request`
trigger has no `paths-ignore`; a policy test holds that
(`test_pull_request_has_no_paths_ignore`, `test_ci_result_needs_every_job`).

When maintainers join, three things change, all of them settings:

- the `main` ruleset requires one approving review;
- a `CODEOWNERS` file makes `.github/`, `packaging/`,
  `dist-workspace.toml`, `site/install.sh` and `deny.toml` need a
  maintainer's review;
- the `release` environment gets `prevent_self_review`. The record said
  this was not enough alone, because the resume run was started by
  `github-actions[bot]`. Since [#94](https://github.com/irsync-dev/irsync/pull/94) the person who signs and
  publishes a release starts it with their own `gh` login
  ([ADR-0031](ADR-0031-release-gate-and-verifiable-files.md)), so the
  setting would stop that person from approving their own release.

The hardening round confirmed this on 2026-11-19: requiring an approving
review on `main` was a non-goal there, and the ruleset stays at zero
approvals.

### 3. Release tags can be created but never moved or deleted (2026-11-15)

Was decision 2 in `SUPPLY_CHAIN_DECISIONS.md`.

The `Release tags` ruleset covers `refs/tags/v*`. Creating a tag is
allowed. Update, deletion and force-push are blocked, with no bypass for
anyone. Before, the ruleset also blocked creation and had an admin bypass
set to `always`, which with one admin stopped nothing.

Why: a published version must always mean the same commit.

Cost if wrong: a mistaken tag can't be cleaned up. The answer is the next
version. The release guide's old recovery step, "delete the tag and tag
again", was removed for that reason.

### 4. Settings as code (2026-11-15)

Was decision 14 in `SUPPLY_CHAIN_DECISIONS.md`.

`tools/github_settings.py` holds the desired state for the four
repositories and can check it at any time: `check` prints every
difference and changes nothing, `apply` sets them and needs an
organisation admin.

Why: settings changed by hand drift unseen.

The organisation's two-factor requirement has no API to set it, so the
script only reports it.

### 5. Close the real gaps first, in risk order (2026-11-19)

For [#124](https://github.com/irsync-dev/irsync/issues/124), we will first close the gaps that matter for a tool that
takes data from other machines, and add the Scorecard last. The
maintainer wants the score to describe the project, not to be the goal.
The design is [#129](https://github.com/irsync-dev/irsync/pull/129). Six steps, each its own pull request, each
merged once `CI result` is green, with no stacked branches:

| Step | What | Pull request |
| --- | --- | --- |
| 1 | Drop the stale SQLite exception, and make a stale exception fail from then on | [#132](https://github.com/irsync-dev/irsync/pull/132) |
| 2 | Fuzz the code that reads untrusted input | [#135](https://github.com/irsync-dev/irsync/pull/135) |
| 3 | Static analysis: unsafe lints, zizmor, CodeQL, Miri | [#142](https://github.com/irsync-dev/irsync/pull/142) |
| 4 | Private vulnerability reporting and the security policy | [#149](https://github.com/irsync-dev/irsync/pull/149) |
| 5 | Workflow leftovers | [#148](https://github.com/irsync-dev/irsync/pull/148) |
| 6 | Scorecard and the README badge | [#151](https://github.com/irsync-dev/irsync/pull/151) |

Steps 1 to 5 mention [#124](https://github.com/irsync-dev/irsync/issues/124) without closing it; step 6 closes it.

Design decisions made for the steps, kept here because they set rules:

- **Step 1.** rusqlite had been at 0.42 since commit `e9a5a85`, so the
  exception for RUSTSEC-2026-0459 went. The test
  `lookups_are_never_re_prepared` stayed. `cargo deny` reports a stale
  exception as `advisory-not-detected`; that warning became an error.
  [ADR-0030](ADR-0030-dependencies-and-pinned-tools.md) holds the rule
  (it was decision 19).
- **Step 2.** A cargo-fuzz project in `fuzz/`, outside the workspace so
  the stable build never sees it. The targets planned, most exposed
  first: frames, delta decoding, glob compile and match, the fileset
  manifest, and relative paths. A target fails on a panic, a crash, a
  hang or memory growing without bound, and checks the round trip where
  a function has an inverse. Every checked-in seed passes, always:
  `fuzz-build` is needed by `CI result`. Each target also runs for a
  fixed time every night. A crash found while building the step is a
  real bug: a small fix goes in the same pull request with the input as
  a seed, a larger one gets its own pull request first. A crash that
  looks exploitable is not put in a public issue or pull request: the
  target is left out, the maintainer is told privately, and the other
  work goes on. [ADR-0033](ADR-0033-fuzzing-and-static-analysis.md)
  holds what was built.
- **Step 3.** CodeQL for Rust and for the workflows is not part of `CI
  result` at first; it becomes required once a few weeks show it is
  quiet. zizmor runs in the `workflows` job of `tools/ci.sh` next to
  actionlint. Miri runs on the tests it can run, on a schedule. The
  workspace turns on `unsafe_op_in_unsafe_fn` and clippy's
  `undocumented_unsafe_blocks`. The plan was that crates with no
  `unsafe` forbid it. Today six crates forbid it and most of the others
  only deny it; the list is in
  [ADR-0033](ADR-0033-fuzzing-and-static-analysis.md).
- **Step 5.** A top-level `permissions: contents: read` in `ci.yml`, and
  a policy test that every workflow has a top-level block with no write
  permission, with `release.yml` (written by dist) as the one listed
  exception. PyYAML comes pinned with a hash or from the Ubuntu archive;
  the archive was chosen as simpler. Whatever zizmor and a local
  Scorecard run still flag gets fixed only if it is a real weakness.

Constraints recorded with the plan: the toolchain is pinned to stable
1.100.0 in `rust-toolchain.toml`, cargo-fuzz and Miri need nightly, so
nightly is pinned to a date and used only for those jobs
(`fuzz/rust-toolchain.toml`). Tool versions live in one place and
`tools/dev-setup.sh` installs them with checked hashes.

Non-goals of this round:

- A written threat model and a manual review of remote path handling.
  That is [#126](https://github.com/irsync-dev/irsync/issues/126).
- Requiring an approving review on `main`.
- OSS-Fuzz or any hosted fuzzing service. Later, if at all.
- The OpenSSF Best Practices badge (a self-assessment form). Later.
- Changing `release.yml`. dist writes it, and its piped installs of dist
  and rustup stay. The reason given: the dist one is fetched from a fixed
  version URL, and the rustup one runs only in a container without cargo.
  This was reversed later; see "What changed later".

**Who decided what.** The maintainer chose option A, wanted the
Scorecard last, set the merge rule (each pull request merged once `CI
result` is green, no stacked branches) and the 7-day reply time. The
specification marks these as settled while writing it: what to do with a crash
found while building the fuzz step, and with one that looks exploitable;
CodeQL not required at first; leaving `release.yml` alone; and the
follow-up rule for the Scorecard table.

### 6. Private vulnerability reporting, answered within 7 days (2026-11-20)

Was decision 22 in `SUPPLY_CHAIN_DECISIONS.md`. Built in [#149](https://github.com/irsync-dev/irsync/pull/149).

Private vulnerability reporting is on. `SECURITY.md` offers GitHub's
**Report a vulnerability** button and `security@irsync.org`, and says a
report is answered within 7 days. The 7 days is the maintainer's number.

Why: a reporter should have a private place that is not an email address,
and a reply time makes the policy something people can rely on.

`tools/github_settings.py` holds the setting and `check` reports it if
it is off, so it can't drift unseen. Turning it on needs an organisation
admin, so the pull request was held until the setting was on: otherwise
the policy would point at a button that is not there.

Cost if wrong: one maintainer has to keep to 7 days.

The same pull request changed the README badge from "alpha" to "beta",
to match the version (`0.1.0-beta.5` then) and the README's own text.

### 7. Scorecard comes last, and we do not chase the score (2026-11-20)

Was decision 23 in `SUPPLY_CHAIN_DECISIONS.md`. Built in [#151](https://github.com/irsync-dev/irsync/pull/151),
which closed [#124](https://github.com/irsync-dev/irsync/issues/124).

The OpenSSF Scorecard runs weekly, on pushes to `main` and when branch
protection changes (`.github/workflows/scorecard.yml`). It publishes its
result for the README badge and uploads its findings to code scanning.
It was added after the other five changes, so that what it measures was
already fixed or decided. The score describes the project; we change
nothing only to raise it. Checks that stay low are listed in the book
with the reason for each.

Why: a number we work to raise can drift away from what protects users.

Cost if wrong: a visitor may read a middling score as neglect. The table
in the book is there to answer that.

Scorecard publishes results only from a workflow that meets its rules:
it runs on the default branch, has no top-level `env`, `defaults` or
write permission, the job has only `id-token: write` and
`security-events: write`, and it uses only Actions from Scorecard's
approved list, with no `run` steps. The workflow's header says so, and
`test_scorecard` holds it.

Two checks were known to stay low before the first run, and we do not
work around them: "Maintained" gives nothing to a repository younger
than 90 days (created 2026-11-08), and "Code-Review" needs a second
reviewer.

The table in the book was written from a local Scorecard run, since the
published result exists only after the merge. The rule set then: after
the first run on `main`, read the published result; if it differs, a
small follow-up corrects the table, and a real weakness becomes a fix or
an issue. [#175](https://github.com/irsync-dev/irsync/pull/175) was that follow-up.

### What changed later

- **2026-11-15, the Homebrew job.** The plan wanted our own publish job
  wired in through dist's custom publish-jobs setting. dist 0.34.0 can't
  call a local custom publish job, so the release gate pushes the formula
  itself and `release.yml` holds no secrets ([#9](https://github.com/irsync-dev/irsync/pull/9);
  [ADR-0031](ADR-0031-release-gate-and-verifiable-files.md)). Today the
  gate has no job in the `release` environment: the resume run
  (`.github/workflows/release-resume.yml`) calls
  `.github/workflows/publish-homebrew.yml`.
- **2026-11-20, iroh.** irsync took iroh 1.5 from upstream instead of the
  fork ([#168](https://github.com/irsync-dev/irsync/pull/168)). Today `Cargo.toml` names iroh by version and
  `deny.toml` allows crates.io only. `tools/github_settings.py` still
  holds the `irsync-*` ruleset for `irsync-dev/iroh`, though nothing
  links that fork any more.
- **Tags.** A release tag is now created by GitHub when a maintainer
  publishes the draft release, not by a push
  ([ADR-0027](ADR-0027-release-flow-and-branches.md)). The ruleset still
  allows creation, so anyone with write access can push a `v*` tag by
  hand. That is caught, not blocked: a tag with no release stops the next
  gate run, and `tools/github_settings.py check` reports it.
- **More rules of the same shape.** `release-*` branches take changes
  only through a pull request that passed `CI result`, with 0 approvals,
  like `main`. The one way past is a deploy key, `release-branch`, whose
  private half lives in a `release-branch` environment that opens only
  on `main` after the maintainer approves. A ruleset can't name one
  deploy key, so it lets every deploy key past, and the settings check
  reports any key but this one. `pinned/*` branches can't be moved
  (until [ADR-0045](ADR-0045-release-from-a-prerelease-run.md) retired
  them; the ruleset went in [#741](https://github.com/irsync-dev/irsync/issues/741)). The
  settings script also holds: no repo-wide secret at all, and the
  dependency graph on (the dependency review needs it; no API turns it
  on). It checks one more setting of the organisation: whether
  repositories may have deploy keys, which `apply` turns on
  ([#325](https://github.com/irsync-dev/irsync/issues/325), [#326](https://github.com/irsync-dev/irsync/pull/326)). [ADR-0027](ADR-0027-release-flow-and-branches.md) and
  [ADR-0031](ADR-0031-release-gate-and-verifiable-files.md) hold the
  reasons.
- **2026-11-28, `SECURITY.md`.** It now also says that releases are
  signed with minisign and shows the public key ([#335](https://github.com/irsync-dev/irsync/issues/335), [#350](https://github.com/irsync-dev/irsync/pull/350)).
- **2026-12-01, CodeQL.** It skips pull requests that touch only
  Markdown, `book/` or `site/` ([#329](https://github.com/irsync-dev/irsync/issues/329), [#450](https://github.com/irsync-dev/irsync/pull/450)). It is still not
  part of `CI result`.
- **2026-12-09, `release.yml`.** The non-goal "do not change
  `release.yml`" was given up, in two steps.
  `.github/scripts/release-yml.sh` regenerates the file with dist and
  then applies our changes. It now turns dist's top-level
  `contents: write` into `contents: read`, so
  `test_top_level_permissions_read_only` no longer exempts any workflow
  ([#578](https://github.com/irsync-dev/irsync/issues/578), [#579](https://github.com/irsync-dev/irsync/pull/579)). The jobs that publish still ask for write
  rights themselves. It also installs dist from a release archive
  checked against the SHA-256 in `tools/dev-setup.py`, not by a script
  piped into a shell, and drops the rustup step, which only a build in
  a container runs ([#581](https://github.com/irsync-dev/irsync/issues/581), [#582](https://github.com/irsync-dev/irsync/pull/582)). Both were real weaknesses
  (every job in the file got a token that could write; an installer ran
  unchecked), so they do not break the rule against chasing the score.
- **2026-12-31, the forks.** irsync takes iroh from its fork again, and noq
  from a fork too. The pinned commits now live on branches named after the
  release they start from, with `-irsync` at the end, such as
  `v1.7.0-irsync`, so they can't clash with a branch of upstream's. The
  ruleset covers those as well as `irsync-*`, in both forks.
  `book/src/contributing/forks.md` says how to work with them.

## Consequences

### What gets better

- A change reaches `main` only through a pull request that passed every
  CI job. Nobody can push or force-push, admins included.
- A published version always means the same commit.
- The settings can be checked with one command, and a setting changed by
  hand shows up as a difference.
- A reporter has a private channel and a reply time.
- A visitor can see a public score, and a table that explains every low
  check.
- Growing to a group of maintainers is a change in
  `tools/github_settings.py` and one new file.

### What gets worse, or harder

- No second pair of eyes is required. A stolen account can merge its own
  pull request; two-factor login is the only guard there.
- A mistaken tag can't be removed. It costs a version number.
- The solo maintainer has to answer reports within 7 days.
- The Scorecard shows a middling score, and some of it will not rise
  while there is one maintainer.
- Several steps need a person and can't be scripted: two-factor
  enrolment, the tokens, the key split, turning on the dependency graph.
  They are listed under "Maintainer steps" in
  `book/src/contributing/supply-chain.md`.

### Risks

- **The settings script and GitHub drift apart.** Nothing runs `check`
  on a schedule: it needs an organisation admin's login. The book says
  to run it now and then, and after changing a setting by hand.
- **A low score is read as neglect.** Reduced by the table in the book,
  which `SECURITY.md` points to.
- **A check added only for the score.** Watched by the rule itself:
  every low check has a written reason, and a change has to name the
  weakness it fixes.

### Open points

- `cargo-vet`, reproducible builds and signed commits on `main`: not
  now. `cargo-vet` is to be looked at again once there is a group.
- The OpenSSF Best Practices badge, and OSS-Fuzz or another hosted
  fuzzing service: later, if at all.
- CodeQL is not a required check yet. It becomes one once it has been
  quiet for a few weeks; then its `paths-ignore` has to go, as the header
  of `.github/workflows/codeql.yml` says.
- `ossf/scorecard-action` v2.6.0 added `fail_on_publish_error`.
  [#151](https://github.com/irsync-dev/irsync/pull/151) called it worth turning on once Dependabot proposed that
  version. The workflow is on v2.6.0 today and does not set it.
- The deferred review findings of 2026-11-15, recorded in `TODO.md`
  ([#20](https://github.com/irsync-dev/irsync/pull/20)) and open there today:
  - The `release` reviewer is whoever runs `apply`. A second maintainer
    running it would replace the first. Keep the list in the file
    instead.
  - `two_factor_requirement_enabled` is visible only to organisation
    owners; for anyone else the check wrongly reports two-factor login
    as off.
  - The required `CI result` check has no `integration_id`, so any app
    with write access could post it. Pin it to GitHub Actions (15368).
  - `repos/{repo}/rulesets` lists organisation rulesets too; one with
    the same name as a repository ruleset would make `apply` write to
    the wrong one.
  - A tag on any commit, not only on `main`, can start a release, and a
    pre-release is public before any approval. Fine with one maintainer.
    For the group phase, add a tag ruleset with a `creation` rule and a
    maintainer bypass.
- `SECURITY.md` grew piece by piece and half-repeats the book.
  [#334](https://github.com/irsync-dev/irsync/issues/334) is open for that. Its two broken links were fixed on
  2026-12-10.
- One advisory is accepted, `chrono` unmaintained (RUSTSEC-2026-0543),
  which holds the Scorecard's Vulnerabilities check below 10.
  [#174](https://github.com/irsync-dev/irsync/issues/174) tracks it upstream.

## Impact

- **Users:** none in irsync itself. `SECURITY.md` gives two ways to
  report a vulnerability and a 7-day reply time. The README carries the
  Scorecard badge and says "beta".
- **Wire protocol:** none.
- **Stored state:** none.
- **Security:** this is the decision's subject. See the Decision.
- **Platforms:** none.
- **Dependencies:** none of irsync's. One more workflow Action,
  `ossf/scorecard-action`, pinned by commit and updated by Dependabot.
- **Performance:** none for irsync. The Scorecard and the scheduled jobs
  do not run on pull requests.
- **Documentation:** `book/src/contributing/supply-chain.md` (what
  guards what, the Scorecard table, checking the settings, maintainer
  steps, "When more maintainers join"), `SECURITY.md`,
  `book/src/contributing/releasing.md` and
  `book/src/how-to/verify-a-download.md`.

## Implementation

- The first round is [#9](https://github.com/irsync-dev/irsync/pull/9), merged 2026-11-15, with [#19](https://github.com/irsync-dev/irsync/pull/19) (the
  packages key fingerprint in `SECURITY.md`) and [#20](https://github.com/irsync-dev/irsync/pull/20) (the open
  items) right after. The order was left to the builder with one rule:
  settings that would block the builder's own pull requests, such as the
  `main` ruleset with its required check, come last, once the checks
  they name exist. `apply` keeps that rule: it creates the `main`
  ruleset, and today the `Release branches` one too, only once the
  checked-out commit has a passing `CI result`.
- The hardening round is [#129](https://github.com/irsync-dev/irsync/pull/129) (the design) and the six pull
  requests in the table under decision 5, merged 2026-11-19 and
  2026-11-20.
- The settings live in `desired()` in `tools/github_settings.py`. A
  setting GitHub has but the file does not mention is left alone.
- The threat model that Option C asked for is
  `book/src/explanation/threat-model.md` ([#159](https://github.com/irsync-dev/irsync/pull/159), merged
  2026-11-20; [#126](https://github.com/irsync-dev/irsync/issues/126), closed 2026-11-22).

### How we know it works

- `tools/github_settings.py check` prints "All settings match." and
  exits 0 when GitHub matches the file. It prints one line per
  difference and exits 1 otherwise, also for a stray `v*` tag, a
  repo-wide secret, an extra deploy key, or two-factor login not
  required.
- `tools/tests/test_github_settings.py` tests the script without
  GitHub: the `main` ruleset needs `CI result`, tags allow creation, the
  `release` environment opens for tags only and `site` for `main` only,
  private vulnerability reporting is wanted on the main repository only,
  and a bypass actor or an extra rule is reported.
- `.github/scripts/tests/test_workflow_policy.py` fails CI when a
  workflow breaks a rule: `test_top_level_permissions_read_only`,
  `test_no_unpinned_pip_install`, `test_third_party_actions_pinned`,
  `test_no_pull_request_target`, `test_ci_result_needs_every_job`,
  `test_pull_request_has_no_paths_ignore` and `test_scorecard`.
- The Scorecard runs, as measured:

  | When | Run | Score |
  | --- | --- | --- |
  | 2026-11-19 | Local, Scorecard 5.6.0, `main` before the static analysis change ([#148](https://github.com/irsync-dev/irsync/pull/148)) | 5.1 |
  | 2026-11-19 | Local, for [#151](https://github.com/irsync-dev/irsync/pull/151) | about 5.4 |
  | 2026-11-20 | Published, for `main` ([#175](https://github.com/irsync-dev/irsync/pull/175)) | 6.0 |

  The checks below 10, in each run ("-" means 10, or not listed):

  | Check | 5.1 run | 5.4 run | Published, 2026-11-20 | Why, and the verdict |
  | --- | --- | --- | --- | --- |
  | Maintained | 0 | 0 | 0 | Repository younger than 90 days. Rises by itself in February 2027. |
  | Code-Review | 0 | 0 | 0 | One maintainer, no second reviewer. Accepted. |
  | Contributors | 0 | 0 | 0 | All contributors belong to one organisation. Accepted. |
  | CII-Best-Practices | 0 | 0 | 0 | No Best Practices badge. Later. |
  | Token-Permissions | 0 | 0 | 0 | First `ci.yml` had no top-level block (fixed in [#142](https://github.com/irsync-dev/irsync/pull/142)); then `release.yml`'s top-level `contents: write`, accepted at the time and fixed in [#579](https://github.com/irsync-dev/irsync/pull/579). |
  | Signed-Releases | 1 | 1 | 3 | Scorecard looks at the last five releases; one, then two, were signed. Rises with each signed release. |
  | Branch-Protection | 3 | 3 | 3 | No required approvals, and no "branch up to date" rule, which would mean a rebase for every pull request. Accepted. |
  | Vulnerabilities | 5 | 5 | 9 | First five advisories in `Cargo.lock`, three for crates not built for the shipped platforms; one left, `chrono` ([#174](https://github.com/irsync-dev/irsync/issues/174)). |
  | SAST | 0 | 7 | - | No code scanning on `main`, then CodeQL new. Rose by itself. |
  | Pinned-Dependencies | 8 | 8 | 8 | The PyYAML install (fixed in [#148](https://github.com/irsync-dev/irsync/pull/148)), piped installs in `release.yml` and `tools/dev-setup.sh`. The `release.yml` ones are gone since [#582](https://github.com/irsync-dev/irsync/pull/582), and the book's table lists 9 since then. |

  Every other check scored 10 or "not applicable" (Packaging: irsync has
  no package registry). The live numbers are at scorecard.dev; the book's
  table says that Token-Permissions and Pinned-Dependencies should rise
  with the next scan.

### When to revisit

- A second maintainer joins: turn on the three settings under decision
  2, fix the `release` reviewer list, add the tag `creation` rule, and
  look at `cargo-vet` again.
- CodeQL has been quiet for a few weeks: make it a required check.
- GitHub gains an API for the two-factor requirement or the dependency
  graph: let `apply` set them.
- A Scorecard check drops for a reason not in the book's table: find out
  whether it is a real weakness. If so, fix it or file an issue. If not,
  write the reason down.
- February 2027: the repository is 90 days old and "Maintained" should
  rise. If it does not, read why.

## References

- [#124](https://github.com/irsync-dev/irsync/issues/124): the request for the OpenSSF Scorecard.
- [#126](https://github.com/irsync-dev/irsync/issues/126): the threat model and the review of remote path handling,
  split off as Option C. [#159](https://github.com/irsync-dev/irsync/pull/159) added the threat model page.
- [#325](https://github.com/irsync-dev/irsync/issues/325), [#326](https://github.com/irsync-dev/irsync/pull/326): the settings script checks and turns on deploy
  keys for the organisation.
- [#9](https://github.com/irsync-dev/irsync/pull/9): the first round, with its "before merging" steps.
- [#129](https://github.com/irsync-dev/irsync/pull/129): the design of the hardening round.
- [#148](https://github.com/irsync-dev/irsync/pull/148), [#151](https://github.com/irsync-dev/irsync/pull/151), [#175](https://github.com/irsync-dev/irsync/pull/175): the Scorecard runs and their tables.
- [#578](https://github.com/irsync-dev/irsync/issues/578), [#579](https://github.com/irsync-dev/irsync/pull/579): `release.yml`'s top-level token made read-only.
- [#581](https://github.com/irsync-dev/irsync/issues/581), [#582](https://github.com/irsync-dev/irsync/pull/582): dist installed in `release.yml` from a checked
  archive.
- `book/src/contributing/supply-chain.md`: what is in place today, the
  live Scorecard table and the maintainer steps.
- `tools/github_settings.py`: the settings themselves.
- [ADR-0027](ADR-0027-release-flow-and-branches.md),
  [ADR-0030](ADR-0030-dependencies-and-pinned-tools.md),
  [ADR-0031](ADR-0031-release-gate-and-verifiable-files.md),
  [ADR-0033](ADR-0033-fuzzing-and-static-analysis.md): the neighbouring
  decisions.
- [OpenSSF Scorecard](https://scorecard.dev) and the
  [workflow restrictions](https://github.com/ossf/scorecard-action#workflow-restrictions)
  for publishing a result.

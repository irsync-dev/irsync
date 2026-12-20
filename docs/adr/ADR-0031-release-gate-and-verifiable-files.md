# ADR-0031: Publish through an approved release environment, with files anyone can verify

- **Status:** Accepted
- **Date:** 2026-11-15
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `area:security`, `area:ci`, `area:packaging`
- **Issues:** [#51](https://github.com/irsync-dev/irsync/issues/51), [#89](https://github.com/irsync-dev/irsync/issues/89), [#334](https://github.com/irsync-dev/irsync/issues/334), [#335](https://github.com/irsync-dev/irsync/issues/335), [#369](https://github.com/irsync-dev/irsync/issues/369), [#370](https://github.com/irsync-dev/irsync/issues/370), [#516](https://github.com/irsync-dev/irsync/issues/516), [#523](https://github.com/irsync-dev/irsync/issues/523), [#542](https://github.com/irsync-dev/irsync/issues/542), [#558](https://github.com/irsync-dev/irsync/issues/558), [#569](https://github.com/irsync-dev/irsync/issues/569), [#578](https://github.com/irsync-dev/irsync/issues/578), [#581](https://github.com/irsync-dev/irsync/issues/581)
- **Pull requests:** [#9](https://github.com/irsync-dev/irsync/pull/9), [#14](https://github.com/irsync-dev/irsync/pull/14), [#15](https://github.com/irsync-dev/irsync/pull/15), [#19](https://github.com/irsync-dev/irsync/pull/19), [#22](https://github.com/irsync-dev/irsync/pull/22), [#54](https://github.com/irsync-dev/irsync/pull/54), [#94](https://github.com/irsync-dev/irsync/pull/94), [#98](https://github.com/irsync-dev/irsync/pull/98), [#102](https://github.com/irsync-dev/irsync/pull/102), [#109](https://github.com/irsync-dev/irsync/pull/109), [#113](https://github.com/irsync-dev/irsync/pull/113), [#117](https://github.com/irsync-dev/irsync/pull/117), [#131](https://github.com/irsync-dev/irsync/pull/131), [#152](https://github.com/irsync-dev/irsync/pull/152), [#350](https://github.com/irsync-dev/irsync/pull/350), [#425](https://github.com/irsync-dev/irsync/pull/425), [#507](https://github.com/irsync-dev/irsync/pull/507), [#522](https://github.com/irsync-dev/irsync/pull/522), [#570](https://github.com/irsync-dev/irsync/pull/570), [#579](https://github.com/irsync-dev/irsync/pull/579), [#582](https://github.com/irsync-dev/irsync/pull/582)
- **Supersedes:** none

This ADR is written after the fact. Its source is the project's record of
supply-chain decisions (`docs/SUPPLY_CHAIN_DECISIONS.md`, which no longer
exists), of which it holds ten: decisions 3, 4, 5, 6, 7, 12, 13, 15, 16 and
18. The pull requests and issues named above fill in dates and what went
wrong on the way. It covers two things: the `release` environment that
holds every release secret, and the ways a user can check a release file
without trusting GitHub alone. Where later work changed a detail, the text
says so, and says what the code does today.

## Summary

Every secret a release needs lives in a GitHub environment named `release`.
It opens only for a workflow run on a `v*` tag, and only after a maintainer
approves. A change merged to `main` cannot reach the secrets. What a
release publishes can be checked three ways: a build attestation on every
file that the workflows build, a published release that can no longer
change, and, since v0.1.0-beta.5, a minisign signature on every file, made
with a key that never goes to GitHub.

## Context

irsync runs on machines that hold people's data, often as a daemon. A
backdoored release would be a backdoor into all of them. The first
supply-chain work
([#9](https://github.com/irsync-dev/irsync/pull/9), merged 2026-11-15) looked at three ways bad code could reach a
user: someone takes over the repository, a dependency goes bad, or someone
swaps a binary. This ADR holds the answers to the first and the third as
far as a release goes.

Before that work:

- The release secrets were stored repo-wide: the GPG key that signs the
  apt and dnf repositories, its passphrase, and the tokens for the packages
  repository and the Homebrew tap. Any workflow run could ask for them.
- dist (the tool that writes `.github/workflows/release.yml`) pushed the
  Homebrew formula itself, with the tap token, from `release.yml`.
- The `.deb` and `.rpm` files were attached to the GitHub Release.
- `site/install.sh` did not refuse a redirect to plain HTTP.
- Nothing but GitHub vouched for a release.

Things that are not ours to change:

- dist 0.34.0 writes `uses: $/.github/workflows/<job>.yml` for a local
  custom publish job, which GitHub can't run. Its built-in Homebrew job
  can't use an environment.
- dist's default attests only the per-target archives.
- dist's Homebrew formula puts every leftover file in `pkgshare`, where
  `man` doesn't look, and dist has no hook to change that. dist's shell
  installer can't install man pages either.
- A job in a called workflow gets its environment's secrets only when the
  caller passes `secrets: inherit`.
- A GitHub environment can be limited to tags or branches by name, so a
  job that needs the `release` environment must run on the tag.
- BusyBox wget, Alpine's default, has no `--https-only`.
- irsync has one maintainer. A rule that needs a second person would block
  every release
  ([ADR-0029](ADR-0029-repository-governance-and-hardening.md)).

### Requirements

- Must: a change merged to `main` can't reach a release secret.
- Must: a tag alone publishes nothing that needs a secret. A person
  approves first.
- Must: `.github/workflows/release.yml` holds no secret.
- Must: once published, no file of a release can be replaced, by anyone.
- Must: every file the workflows build for a release can be traced to the
  commit and the workflow that built it.
- Must: an install never downloads over plain HTTP.
- Must (added 2026-11-18, [#89](https://github.com/irsync-dev/irsync/issues/89)): a user can check a release file with
  no `gh` and no GitHub account, against a key that nothing on GitHub can
  use.
- Should: a leaked package signing key can be replaced without every user
  trusting a new key.

### Out of scope

- The rules for `main`, the tag ruleset (tags can be created, never moved
  or deleted), two-factor login, the settings kept as code in
  `tools/github_settings.py` and the OpenSSF Scorecard:
  [ADR-0029](ADR-0029-repository-governance-and-hardening.md). That ADR
  also holds the rule that the person who starts a release may approve it.
- Actions pinned to commits, cargo-deny, Dependabot's 7-day wait and the
  hash-checked developer tools:
  [ADR-0030](ADR-0030-dependencies-and-pinned-tools.md).
- How a release is cut: release branches, the `pinned/vX.Y.Z` branch, the
  tag created last, the FreeBSD build:
  [ADR-0027](ADR-0027-release-flow-and-branches.md).
- How the man pages are built and what the installer and the formula
  install: [ADR-0032](ADR-0032-man-pages.md). This ADR keeps only the
  supply-chain side of the formula and the installer.
- `irsync pair` installing over ssh, which checks the same signature:
  [ADR-0011](ADR-0011-pairing-and-first-use-over-ssh.md).
- `cargo-vet`, reproducible builds and signed commits. They were left
  open as non-goals of the first design and still are.

## Options considered

The record named few alternatives. They are listed here per decision;
where none was named, this says so.

### Who pushes the Homebrew formula (decision 5)

#### Option 1: dist's built-in Homebrew job

- **Good:** nothing of ours to maintain.
- **Bad:** it can't use an environment, so the tap token would have to be
  readable by `release.yml` without an approval.

#### Option 2: a local custom publish job called by dist

- **Good:** dist stays in charge of the order; the tap updates before the
  release is announced.
- **Bad:** dist 0.34.0 writes `uses: $/.github/workflows/<job>.yml` for
  it, which GitHub can't run.

#### Option 3: our own workflow, in the `release` environment (chosen)

- **Good:** `release.yml` needs no secrets, and one approval covers the
  packages and the formula.
- **Bad:** the tap updates minutes after the release is announced, not
  before.
- **Cost to reverse:** set `publish-jobs` in `dist-workspace.toml` again
  once dist fixes its template.

### Where attestations are checked (decision 7)

#### Option 1: `install.sh` checks the attestation

- **Bad:** it would need `gh` on every user's machine. Rejected for that
  reason.

#### Option 2: users check by hand with `gh attestation verify` (chosen)

- **Good:** `install.sh` needs only curl or wget.
- **Bad:** an install through `install.sh` trusts GitHub's release
  storage, as before. Decision 18 later closed this gap another way.

### Which files dist attests (decision 7, amended)

#### Option 1: dist's default

- **Bad:** attests only the per-target archives. The installer, the
  Homebrew formula and the checksum files go without. This is what shipped
  up to v0.1.0-beta.2.

#### Option 2: `github-attestations-phase = "host"` (chosen)

- **Good:** dist attests `artifacts/*` in its host job, just before it
  creates the release, so every file it builds gets one.

### The shell installer (decision 16)

#### Option 1: dist's shell installer

- **Bad:** it can't install the man pages.

#### Option 2: our own `irsync-installer.sh` (chosen)

- **Good:** installs the man pages; carries the tarballs' SHA-256
  checksums; is attested like the other files.
- **Bad:** we maintain a small POSIX shell script ourselves, and a change
  to the tarball names must change it too.

### Publishing after signing (decision 18, amended)

#### Option 1: `sign-release.sh` publishes unless told `--no-publish`

- **Bad:** publishing can't be undone: it creates the tag and makes the
  release immutable. The maintainer had to remember a flag to look at the
  signed draft first. This is what [#94](https://github.com/irsync-dev/irsync/pull/94) shipped.

#### Option 2: it publishes only with `--publish` (chosen, [#102](https://github.com/irsync-dev/irsync/pull/102))

- **Good:** the default stops at a signed draft that can be looked at.
- **Bad:** two runs of the script per release.

### The other decisions

For decisions 3, 4, 6, 12, 13 and 15, and for the choice of minisign and
of an offline key in decision 18: alternatives were not recorded at the
time. Each decision below gives the cost that was written down with it.

## Decision

We will keep every release secret in one environment that opens only for
an approved run on a `v*` tag, and we will publish files that a user can
check without trusting GitHub alone. The decisions follow in time order.
The numbers are those of the old supply-chain decisions file.

### The `release` environment (decision 3, 2026-11-15)

Release secrets live in a `release` environment, limited to `v*` tags,
with one approval ([#9](https://github.com/irsync-dev/irsync/pull/9)).

Why: a change merged to `main` can't reach the signing key or the tokens,
and a tag alone isn't enough without the click. Cost if wrong: one manual
step per stable release.

**Amended the same day ([#15](https://github.com/irsync-dev/irsync/pull/15)).** The resume dry run on v0.1.0-beta.2
failed at the key import: `PACKAGES_GPG_PRIVATE_KEY` arrived empty, though
the job named the `release` environment itself. A called workflow's job
sees its environment's secrets only when the caller passes
`secrets: inherit`. The callers of `packages.yml` and
`publish-homebrew.yml` now pass it. `inherit` also passes repo-wide
secrets, so there must be none: `tools/github_settings.py` holds
`"repo_wide_secrets": []` and reports any it finds. Because the resume
run takes its workflow files from the tag, the fix could only be proven on
a new tag, v0.1.0-beta.3.

**What is true now.** The record said "the gate and resume" call the two
workflows. Since [#22](https://github.com/irsync-dev/irsync/pull/22) and [#94](https://github.com/irsync-dev/irsync/pull/94) the gate ends at a draft and holds
no job in the `release` environment; only
`.github/workflows/release-resume.yml` calls them. A third job joined on
2026-12-06 ([#522](https://github.com/irsync-dev/irsync/pull/522), [#369](https://github.com/irsync-dev/irsync/issues/369)): `.github/workflows/publish-winget.yml`
runs in the same environment with `WINGET_TOKEN`, a classic token of a
separate account that is not a member of the organisation. The secrets in
the environment today are `HOMEBREW_TAP_TOKEN`, `PACKAGES_REPO_TOKEN`,
`WINGET_TOKEN`, `PACKAGES_GPG_PRIVATE_KEY` and
`PACKAGES_GPG_PASSPHRASE`. The environment's reviewer is the maintainer,
with `prevent_self_review` off. The winget job runs for alphas and betas
too, so the cost is no longer one step per stable release: every release
now waits for the approval click.

### The resume workflow runs on the tag (decision 4, 2026-11-15)

`release-resume.yml` runs on the tag, not on `main`.

Why: the `release` environment opens only for tags. Cost if wrong: a fix
to a release script on `main` doesn't reach a release already tagged. That
release gets finished by hand, or the next version carries the fix.

Today `.github/scripts/resume-check.sh` also refuses a run that is not on
the tag itself.

### Our workflow pushes the Homebrew formula (decision 5, 2026-11-15)

`dist-workspace.toml` sets `publish-jobs = []`.
`.github/workflows/publish-homebrew.yml` fetches the `irsync.rb` that
dist attached to the release and pushes it to `irsync-dev/homebrew-tap`,
in the `release` environment.

Why: `release.yml` needs no secrets, and one approval covers both the
packages job and the formula. The two dist routes lost for the reasons
under Options. Cost if wrong: the tap updates minutes after the release is
announced, not before. Revisit when dist fixes the template.

**What is true now.** The record had the gate run `publish-homebrew.yml`
next to the packages job. Since [#22](https://github.com/irsync-dev/irsync/pull/22) the resume run does, on the new
tag, for a stable release.

### Immutable releases; packages not attached (decision 6, 2026-11-15)

Once published, a release's files can't change. So the `.deb` and `.rpm`
files live only in the apt and dnf repository at dist.irsync.org, each
with an attestation.

Why: nobody, a maintainer included, can swap a file on a release. Cost if
wrong: people who downloaded packages from the release page now use
dist.irsync.org.

### Attestations, verified by hand (decision 7, 2026-11-15)

dist attests the release files, and `.github/workflows/packages.yml`
attests the packages. `install.sh` doesn't check them, because that would
need `gh` on every user's machine. Cost if wrong: an install through
`install.sh` trusts GitHub's release storage, as before.

**Amended the same day ([#14](https://github.com/irsync-dev/irsync/pull/14)).** The v0.1.0-beta.2 rehearsal showed
that dist's default attests only the per-target archives. The installer,
`irsync.rb` and the checksum files had no attestation, and the book
wrongly said the installer had one. `github-attestations-phase = "host"`
makes dist attest every file it builds, in its host job. Releases up to
v0.1.0-beta.2 have attestations for the archives only.

**Amended 2026-11-18.** The `.minisig` signatures of decision 18 are
added later, by hand, and have no attestation. The record's text pointed
to "17" for this; it meant decision 18.

### `install.sh` refuses plain HTTP (decision 12, 2026-11-15)

It uses curl with `--proto =https`, or wget with `--https-only`. BusyBox
wget has no such flag, so with only that the script asks for curl. Cost if
wrong: Alpine users without curl install it first.

Today the curl call also sets `--tlsv1.2`, and `site/install.ps1`
([#507](https://github.com/irsync-dev/irsync/pull/507)) follows the same rule on Windows: it refuses any URL, also
after a redirect, whose scheme is not `https`.

### The package key's primary part stays offline (decision 13, 2026-11-15)

This is the GPG key that signs the apt and dnf repositories. GitHub holds
only a signing subkey. Users trust the primary fingerprint.

Why: a leaked subkey can be revoked and replaced without every user
importing a new key. Cost if wrong: one more step when making the key.

The record left one point open on 2026-11-15: the key's fingerprint was to
go into `SECURITY.md` "with the first stable release". [#19](https://github.com/irsync-dev/irsync/pull/19) put it
there the same day, so users can compare the key they import against it.

### The tap formula is the attested `irsync.rb` plus two lines (decision 15, 2026-11-16)

`publish-homebrew.yml` runs `.github/scripts/formula-man-pages.sh` on
the formula it downloads from the release, before it pushes to the tap
([#54](https://github.com/irsync-dev/irsync/pull/54), [#51](https://github.com/irsync-dev/irsync/issues/51)). The script inserts a `man1.install` and a
`man5.install` line ahead of dist's `leftover_contents` line.
Since [#558](https://github.com/irsync-dev/irsync/issues/558) (2026-12-14) it inserts a third line,
`doc.install`, for the HTML copies of the man pages.

Why: dist has no hook for this, and its formula puts every leftover file
in `pkgshare`, where `man` doesn't look.

Two rules protect the tap token:

- The script comes from the release's own tag, so a release is published
  with the script as it was then.
- It runs before the tap is checked out, so no repository code runs while
  `HOMEBREW_TAP_TOKEN` is on disk.

The script fails if dist's template changes and the anchor line goes
missing. Cost if wrong: someone comparing the tap to the release's
`irsync.rb` sees a difference. The script and its test show exactly
which lines.

### `irsync-installer.sh` is ours, not dist's (decision 16, 2026-11-16)

Since the release after 0.1.0-beta.3,
`packaging/installer/build-installer.sh` generates the installer. dist
runs it through `extra-artifacts` in the `build-global-artifacts` job.
The installer has the SHA-256 checksums of the three tarballs written into
it, and it is attested with the other release files, as before ([#54](https://github.com/irsync-dev/irsync/pull/54)).

Why: dist's installer can't install the man pages. Cost if wrong: we
maintain a small POSIX shell script ourselves, and a change to the tarball
names must change it too.

**What is true now.** The same generator also writes
`irsync-installer.ps1`, with the checksums of the two Windows zips
([#507](https://github.com/irsync-dev/irsync/pull/507)). On any error it leaves no output file, so a release cannot
carry a broken installer.

### Release files are signed with an offline minisign key (decision 18, 2026-11-18)

A maintainer signs every file on the draft release on their own computer
with `.github/scripts/sign-release.sh`, then publishes the draft
([#89](https://github.com/irsync-dev/irsync/issues/89), [#94](https://github.com/irsync-dev/irsync/pull/94)). The public key is in
`packaging/signing/release-keys.pub`. Every signature has the trusted
comment `irsync vX.Y.Z`, so an older release's signed files can't be
passed off as a newer one.

Why the key is offline: until then only GitHub vouched for a release,
through attestations and checksums. Whoever takes over the organisation, a
maintainer's token or a compromised Action can build and publish a release
that passes both. The installer checks its downloads against checksums
written into it, but it comes from the same release. A key that never
touches GitHub closes that gap: nothing that happens on GitHub can make a
valid signature. It also gives users a check that needs no `gh` and no
GitHub account.

The flow: `release.yml` makes a draft, and the gate ends there. The
script signs the draft and publishes it, which creates the tag, and then
starts the resume run. A draft takes new files even with immutable
releases on, and has no tag, so a failed run leaves nothing behind.

Cost if wrong: every release needs the maintainer, with the USB stick, at
their computer. Losing the key means a new key and a changed
`release-keys.pub`. A second maintainer can add their own key to that
file.

What followed, in order:

- **2026-11-18, [#94](https://github.com/irsync-dev/irsync/pull/94).** `release.yml` creates a draft. dist no longer
  manages that file (`allow-dirty = ["ci"]`);
  `.github/scripts/release-yml.sh` regenerates and checks it. Before it
  signs, `sign-release.sh` checks that the draft holds exactly the
  expected files, that the checksums match, and that every file has an
  attestation from `release.yml` on `pinned/vX.Y.Z` at the draft's
  commit. The real key is `0F3B26C3050A9E7A`. The checks were tried
  read-only against v0.1.0-beta.4 and passed.
- **2026-11-19, [#102](https://github.com/irsync-dev/irsync/pull/102).** The script publishes only with `--publish`.
  `--no-publish` is gone.
- **2026-11-19, [#98](https://github.com/irsync-dev/irsync/pull/98).** irsync checks the signatures itself. The
  release keys are built in, a hidden `irsync verify-signature` command
  checks a file, and the install over ssh checks `sha256.sum.minisig`
  before it trusts `sha256.sum`
  ([ADR-0011](ADR-0011-pairing-and-first-use-over-ssh.md)). Only
  prehashed signatures are accepted.
- **2026-11-19, [#109](https://github.com/irsync-dev/irsync/pull/109), closing [#89](https://github.com/irsync-dev/irsync/issues/89).** `install.sh` checks the
  installer's signature before it runs it, with `irsync verify-signature`
  if the irsync on `PATH` has it, else with `minisign`. With neither it
  warns and goes on; `--require-signature` makes it fail. The reasoning
  from [#89](https://github.com/irsync-dev/irsync/issues/89): nothing shipped in a release can vouch for that release,
  so the check and the public key must come from outside it, from
  `install.sh` on irsync.org and from an irsync already installed. The
  one signature on the installer covers the tarballs too, through the
  checksums written into it. v0.1.0-beta.5 is the first signed release.
- **2026-11-19, [#113](https://github.com/irsync-dev/irsync/pull/113).** After a good check `install.sh` says so and
  prints the trusted comment.
- **2026-11-19, [#117](https://github.com/irsync-dev/irsync/pull/117).** A final review found two ways to get an
  installer run without a passing check, for someone who can change the
  repository's releases. Both are fixed; see "Bugs found" below.
- **2026-11-28, [#350](https://github.com/irsync-dev/irsync/pull/350), [#335](https://github.com/irsync-dev/irsync/issues/335).** `SECURITY.md` says that releases
  are signed and shows the public key. A test keeps it in step with
  `release-keys.pub`.

**What is true now.** The script is `.github/scripts/sign-release.py`,
run through the stand-in `sign-release.sh` ([#425](https://github.com/irsync-dev/irsync/pull/425)). The other
scripts named in this ADR (`release-yml.sh`, `resume-check.sh`,
`formula-man-pages.sh`, `build-installer.sh`) are stand-ins of the same
kind, each for a `.py` file next to it. The key file has
a second copy, `crates/irsync-engine/src/release-keys.pub`, and the check
is in `crates/irsync-engine/src/signature.rs`. `site/install.ps1` does
the same check for `irsync-installer.ps1`, with `-RequireSignature`.

## Consequences

### What gets better

- A pull request merged to `main`, or a workflow on any branch, can't
  read a release secret. `release.yml`, the file dist writes, holds none.
- A stolen token or a taken-over organisation can build a release, but
  can't sign it.
- A published release can't be changed, by anyone.
- Every file the workflows build names its commit and workflow.
- A user can check a download with `minisign` alone, or with an installed
  irsync.

### What gets worse, or harder

- Every release needs the maintainer, with the USB stick, at their
  computer. A stable release also needs one approval click; since the
  winget job ([#522](https://github.com/irsync-dev/irsync/pull/522)), so does an alpha or a beta.
- A fix to a release script on `main` doesn't reach a release already
  tagged.
- The tap updates minutes after the release is announced.
- The `.deb` and `.rpm` files are no longer on the release page.
- The tap's formula differs from the release's `irsync.rb` by three lines
  (five since #367: tab completion, ADR-0054).
- We maintain our own installers, and `release.yml` through
  `release-yml.sh` rather than through dist alone.
- Alpine users without curl install it first.

### Risks

- **The minisign key is lost or leaks.** A new key and a changed
  `release-keys.pub`, and every copy of the key with it. The steps are in
  `book/src/contributing/release-signing-key.md`.
- **A repo-wide secret appears.** `secrets: inherit` would pass it to the
  called workflows. `tools/github_settings.py check` reports one.
- **dist changes its formula template.** `formula-man-pages.sh` fails,
  and the formula is not pushed, until someone looks.
- **A user has neither irsync nor minisign.** `install.sh` warns and
  relies on HTTPS and checksums, unless `--require-signature` is given.
- **A user runs `irsync-installer.sh` straight from the release page.**
  Nothing checks its signature then. The book says so.
- **One maintainer approves their own release.** Accepted; see
  [ADR-0029](ADR-0029-repository-governance-and-hardening.md).

### Bugs found, and their fixes

- **Environment secrets arrived empty** in called workflows (found on the
  v0.1.0-beta.2 resume dry run). Fix: `secrets: inherit`, and no
  repo-wide secret ([#15](https://github.com/irsync-dev/irsync/pull/15)).
- **The installer, the formula and the checksum files had no
  attestation** up to v0.1.0-beta.2. Fix:
  `github-attestations-phase = "host"` ([#14](https://github.com/irsync-dev/irsync/pull/14)).
- **Huge version numbers on BusyBox awk.** A number above 2^31-1 turned
  negative there, so a release named like `v2147483648.0.0` counted as
  older than the first signed release and skipped the check, while the
  tag picker still chose it as the newest. Fix: version numbers longer
  than 9 digits are ignored ([#117](https://github.com/irsync-dev/irsync/pull/117)).
- **Downgrade with `--beta` or `--alpha`.** With the signed releases
  deleted, the script picked an old unsigned beta and installed it with
  only a warning. Fix: the releases from before signing
  (`v0.1.0-alpha.*`, `v0.1.0-beta.1` to `.4`) are listed by name and
  refused. The version comparison that decided whether a release was
  signed is gone; the script still compares versions to pick the newest
  tag ([#117](https://github.com/irsync-dev/irsync/pull/117)).
- **Both v0.1.0-beta.6 drafts lacked `dist-manifest.json`**, so
  `sign-release.sh` refused to sign them. The host job's artifact listing
  had not caught up with an upload made seconds before. Fix:
  `release-yml.sh` copies the manifest the same job wrote into
  `artifacts/`, before the attest step ([#152](https://github.com/irsync-dev/irsync/pull/152)).
- **An HTTP error on the signature download read "has no signature"**
  in the ssh install, even for an outage or a rate limit. The message now
  says both ([#131](https://github.com/irsync-dev/irsync/pull/131)).
- **CI could not install minisign with apt** on the Ubuntu 26.04 runners
  ([#569](https://github.com/irsync-dev/irsync/issues/569)). It now comes from minisign's GitHub release ([#570](https://github.com/irsync-dev/irsync/pull/570)).

### Open points

- `cargo-vet`, reproducible builds and signed commits: not now.
- Nothing installs a draft the way a user would before it is sealed
  ([#542](https://github.com/irsync-dev/irsync/issues/542), [#516](https://github.com/irsync-dev/irsync/issues/516)).
- Alphas and betas go only to the GitHub Release and winget, not to
  Homebrew, apt or dnf ([#523](https://github.com/irsync-dev/irsync/issues/523)). The decision there is that they will
  wait for the same `release` approval.
- The formula does not install the HTML copies of the man pages
  ([#558](https://github.com/irsync-dev/irsync/issues/558)).
- The macOS build is not signed or notarized by Apple ([#370](https://github.com/irsync-dev/irsync/issues/370)).
- `SECURITY.md` as a whole is due a rework ([#334](https://github.com/irsync-dev/irsync/issues/334)).

## Impact

- **Users:** every release file has a `.minisig` next to it. `install.sh`
  checks the installer's signature and has `--require-signature`;
  `install.ps1` has `-RequireSignature`. Both refuse plain HTTP.
  `install.sh` refuses the releases from before signing. `install.ps1`
  refuses every release up to v0.1.0-beta.7 by name, because they have
  no Windows build; that covers the unsigned ones too. Packages come
  from dist.irsync.org only. The hidden command `irsync verify-signature`
  checks a download.
- **Wire protocol:** None.
- **Stored state:** None on a user's machine. On GitHub, the secrets moved
  from the repository into the `release` environment.
- **Security:** this is the subject of the ADR. Two keys exist: the
  minisign release key, offline, and the GPG package key, whose subkey is
  in the `release` environment.
- **Platforms:** Linux (x86_64 and arm64) and macOS on Apple silicon
  install through `install.sh`, Windows through `install.ps1` or
  winget. Homebrew, apt and dnf get stable releases only. FreeBSD is
  not a release target: its tarball is built by hand, is not on the
  release page, and has no attestation and no signature
  ([ADR-0027](ADR-0027-release-flow-and-branches.md)). `install.sh`
  stops there with "there is no irsync build".
- **Dependencies:** `minisign-verify` 0.3 (MIT) in irsync, and the
  `minisign` crate for tests only ([#98](https://github.com/irsync-dev/irsync/pull/98)). The maintainer needs
  minisign 0.10 or newer.
- **Performance:** None.
- **Documentation:** `book/src/contributing/supply-chain.md`,
  `book/src/contributing/releasing.md`,
  `book/src/contributing/release-signing-key.md`,
  `book/src/how-to/verify-a-download.md`, `SECURITY.md` and the README.

## Implementation

All of it is in place. Where to look:

- The environment, its tag rule, immutable releases and the empty list of
  repo-wide secrets: `tools/github_settings.py`.
- The gate, which ends at a draft: `.github/workflows/release-gate.yml`.
- The jobs behind the approval: `.github/workflows/release-resume.yml`,
  which calls `packages.yml`, `publish-homebrew.yml` and
  `publish-winget.yml`.
- Attestation settings, `publish-jobs = []` and the two
  `extra-artifacts`: `dist-workspace.toml`.
- Signing: `.github/scripts/sign-release.py` and
  `packaging/signing/release-keys.pub`.
- The installers: `packaging/installer/`, `site/install.sh` and
  `site/install.ps1`.
- The maintainer's one-time steps (splitting the GPG key, the tokens, the
  environment secrets): "Maintainer steps" in
  `book/src/contributing/supply-chain.md`.

Later hardening of the generated `release.yml`, on 2026-12-09: its
top-level token is read-only ([#578](https://github.com/irsync-dev/irsync/issues/578), [#579](https://github.com/irsync-dev/irsync/pull/579)), and it installs dist
from an archive checked against a SHA-256 ([#581](https://github.com/irsync-dev/irsync/issues/581), [#582](https://github.com/irsync-dev/irsync/pull/582)). The
reasons for the first are in
[ADR-0029](ADR-0029-repository-governance-and-hardening.md), for the
second in [ADR-0030](ADR-0030-dependencies-and-pinned-tools.md).

### How we know it works

- `.github/scripts/tests/test_workflow_policy.py` fails CI when a
  workflow breaks a rule of this ADR. Among its tests:
  `test_release_secrets_only_in_release_env`,
  `test_release_env_callers_inherit_secrets`,
  `test_gate_has_no_release_env_jobs`, `test_dist_homebrew_replaced`,
  `test_homebrew_job_in_release_env`, `test_winget_job_in_release_env`,
  `test_every_release_file_attested`,
  `test_packages_attested_not_uploaded`, `test_release_creates_a_draft`
  and `test_security_md_shows_every_release_key`.
- `.github/scripts/tests/test_release_scripts.py` tests the release
  scripts, `sign-release.sh` and `formula-man-pages.sh` among them, with
  a fake `gh` and a fake minisign, and again with the real minisign where
  it is installed.
- `tools/github_settings.py check` prints every difference between the
  settings on GitHub and the ones in the file.
- Rehearsals on real tags: the resume dry run on v0.1.0-beta.2 found the
  empty secrets, and the same rehearsal found the missing attestations.
  v0.1.0-beta.5 was the first release signed with the real key.
- A resume run with `-f dry-run=true` builds and signs the packages for
  any release and checks the packages token, but publishes nothing.

### When to revisit

- dist fixes its template for local custom publish jobs: the formula
  could be pushed before the release is announced.
- dist gains a hook for man pages in the formula or the installer.
- More maintainers join: a second key in `release-keys.pub`, and
  `prevent_self_review` on the `release` environment. The record said
  the setting alone would not be enough, because the gate started the
  resume run as `github-actions[bot]`. Since
  [#94](https://github.com/irsync-dev/irsync/pull/94) `sign-release.py` starts it with the maintainer's own
  `gh` login, so the setting would stop the person who signs and
  publishes a release from approving it too.
- Pre-releases get package channels ([#523](https://github.com/irsync-dev/irsync/issues/523)).

## References

- [#9](https://github.com/irsync-dev/irsync/pull/9): the first supply-chain work; the environment, the formula
  workflow, attestations, immutable releases, HTTPS-only installs.
- [#14](https://github.com/irsync-dev/irsync/pull/14), [#15](https://github.com/irsync-dev/irsync/pull/15): the two fixes from the v0.1.0-beta.2 rehearsal.
- [#19](https://github.com/irsync-dev/irsync/pull/19): the package key's fingerprint in `SECURITY.md`.
- [#22](https://github.com/irsync-dev/irsync/pull/22): tag last; the secret-holding jobs move to the resume run.
- [#54](https://github.com/irsync-dev/irsync/pull/54): the formula's man page lines and our own installer.
- [#89](https://github.com/irsync-dev/irsync/issues/89) and [#94](https://github.com/irsync-dev/irsync/pull/94), [#98](https://github.com/irsync-dev/irsync/pull/98), [#102](https://github.com/irsync-dev/irsync/pull/102), [#109](https://github.com/irsync-dev/irsync/pull/109), [#113](https://github.com/irsync-dev/irsync/pull/113),
  [#117](https://github.com/irsync-dev/irsync/pull/117): release signing, from the draft to the install scripts.
- [#152](https://github.com/irsync-dev/irsync/pull/152): the missing `dist-manifest.json`.
- [#507](https://github.com/irsync-dev/irsync/pull/507), [#522](https://github.com/irsync-dev/irsync/pull/522): Windows installers and winget.
- [ADR-0027](ADR-0027-release-flow-and-branches.md),
  [ADR-0029](ADR-0029-repository-governance-and-hardening.md),
  [ADR-0030](ADR-0030-dependencies-and-pinned-tools.md),
  [ADR-0032](ADR-0032-man-pages.md): the neighbouring decisions.
- `book/src/how-to/verify-a-download.md`: how a user checks a file.

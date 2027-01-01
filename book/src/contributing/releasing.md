# Releasing

You start a release by hand, with one command. GitHub Actions tests the
commit and builds the files, and leaves a draft GitHub Release. Then you sign
the files on your own computer with an offline key, and publish the draft.
Publishing creates the tag. You never push a release tag. This page says how
to cut a release, what the workflows do, what to do when one fails, and what
to set up once.

Only three kinds of version release anything:

| Version | What it is | Where it goes |
| --- | --- | --- |
| `X.Y.Z` | A stable release | GitHub Release, container image (`latest`, `X.Y`, `X`, `beta` and `alpha` when newest), Homebrew (`irsync`, `irsync-beta` and `irsync-alpha`), apt and dnf (channels `stable`, `beta` and `alpha`), Synology packages (sources `stable` and `beta`), winget (`irsync.irsync`, `.beta` and `.alpha`), crates.io |
| `X.Y.Z-beta.N` | A beta | GitHub Release, container image (`beta` and `alpha` when newest), Homebrew (`irsync-beta` and `irsync-alpha`), apt and dnf (`beta` and `alpha`), Synology packages (`beta`), winget (`irsync.irsync.beta` and `.alpha`), crates.io |
| `X.Y.Z-alpha.N` | An alpha | GitHub Release, container image (`alpha` when newest), Homebrew (`irsync-alpha`), apt and dnf (`alpha`), winget (`irsync.irsync.alpha`), crates.io |

A channel serves its own releases and those above it, the way
`install.sh --beta` and `--alpha` pick releases: `beta` has betas and
stable releases, `alpha` all three.

crates.io gets every release from v0.1.0-beta.9 on. The distribute run
publishes the crates once the GitHub Release is out (see
[Publishing to crates.io](#publishing-to-cratesio)).

The tag is the version with a `v` in front: `vX.Y.Z`. Any other version
stops the gate with an error within seconds, before the tests. Nothing is
published. Between releases `main` holds a version that releases nothing,
such as `1.2.3-beta.4.dev`; see [Main between releases](#main-between-releases).

## Where a release is cut from

Every release of the line `X.Y` is cut from the branch `release-X.Y`:
its alphas, its betas, `X.Y.0` and its patches. A line goes through these
steps, in this order:

1. `X.Y.0-alpha.1`, `X.Y.0-alpha.2`, …
2. `X.Y.0-beta.1`, `X.Y.0-beta.2`, …
3. `X.Y.0`, then the patches `X.Y.1`, `X.Y.2`, …

A beta follows an alpha or a lower beta. A stable release follows an alpha,
a beta or a lower stable release. Going back is refused: no alpha after a
beta, no beta after `X.Y.0`. A line may skip steps and start with a beta
or with `X.Y.0`. The gate allows that, with a warning that it is not the
usual order. Pre-releases are only of `X.Y.0`: there is no
`X.Y.1-beta.1`.

Until `X.Y.0` is out, `release-X.Y` follows `main`. Before each alpha,
beta and `X.Y.0`, the workflow [`release-prepare.yml`](../../../.github/workflows/release-prepare.yml) creates
`release-X.Y` at a [release candidate](#release-candidates), or moves it
there. A candidate is `main` plus one commit that sets the version. Once
`X.Y.0` is out, the branch no longer moves with `main`, and only takes
fixes.

`main` and every `release-X.Y` branch only take changes through a pull
request that passed the `CI result` check. The one exception is
[`release-prepare.yml`](../../../.github/workflows/release-prepare.yml), which pushes `release-X.Y` with a deploy key (see
[One-time setup](#one-time-setup)). The gate refuses to run on the wrong
branch, and refuses a version out of the line's order.

## Cutting a release

A pre-release or `X.Y.0` is made from a [release candidate](#release-candidates),
which was built and tested already
([ADR-0075](../../../docs/adr/ADR-0075-nightly-release-candidates.md)). The
release gets the very files of its run. For a patch, and for a line `main` has
left, see [Releasing without a candidate](#releasing-without-a-candidate).

1. Pick a candidate that is `ready`:

   ```sh
   .github/scripts/candidates.sh
   ```

   The list links to the run of each. Try its files: `gh run download <run-id>`
   puts them in folders named after the targets.
2. Write the release notes: a section `## v1.3.0-beta.4` in [`CHANGELOG.md`](../../../CHANGELOG.md),
   above the older ones, in a pull request to `main`. They are no part of the
   build, so nothing is built again for them. Cover what was merged up to the
   candidate's commit, and leave notes on later changes under
   `## Next release`. See [The release notes](#the-release-notes).
3. Move `release-X.Y` to the candidate. Start [`release-prepare.yml`](../../../.github/workflows/release-prepare.yml)
   on `main`, with the candidate's name:

   ```sh
   gh workflow run release-prepare.yml --ref main -f candidate=candidate-1.3-20261231
   ```

   It checks that the candidate is ready, that its version may come next and
   that nothing of the line is being released. Then it waits for you to approve
   the `release-branch` environment. It pushes nothing when `release-1.3` has a
   commit the candidate lacks; see
   [If the release branch has a fix of its own](#if-the-release-branch-has-a-fix-of-its-own).
4. Start the release gate on `release-X.Y`, with the version:

   ```sh
   gh workflow run release-gate.yml --ref release-1.3 -f version=1.3.0-beta.4
   ```

   It takes the newest green prerelease run of the branch's tip, which is the
   candidate's. To release a particular run, add `-f run=<run-id>`. In the
   browser: Actions, Release gate, Run workflow, pick the branch, enter the
   version.
5. When the gate is done, it prints `Draft ready. Sign it:` and the
   commands. Plug in the USB stick with the release key and sign the draft,
   with the version:

   ```sh
   K=/media/$USER/irsync-key
   .github/scripts/sign-release.sh --key $K/irsync-release.key --pq-key $K/irsync-release-pq.key 1.3.0-beta.4
   ```

   It checks the draft, asks you to confirm, asks for each key's password
   once, signs every file with both keys and uploads the signatures. The release stays a
   draft. Look at it on GitHub. To add the Intel Mac and FreeBSD tarballs
   to this release, do that before you sign: see
   [Tier 3 files on a release](#tier-3-files-on-a-release). To install the
   draft the way users will before you publish it, see
   [Trying the draft](#trying-the-draft), and
   [Testing a release](release-testing.md) for everything to check, on the
   draft and after publishing.
6. Publish it by running the same command with `--publish`:

   ```sh
   .github/scripts/sign-release.sh --key $K/irsync-release.key --pq-key $K/irsync-release-pq.key --publish 1.3.0-beta.4
   ```

   It signs again, publishes the release and starts the distribute run. It
   also re-runs the newest staging build of the site, which now reads the
   release from its tag. See [Signing the release](#signing-the-release).
7. Put the new version on irsync.org. The script ends by printing the
   command. Wait for the staging run it started, check that
   [dev.irsync.org](https://dev.irsync.org/) shows the version and that
   `/book/` there documents it, then run:

   ```sh
   gh workflow run site.yml --ref main
   ```

   See [Promoting to irsync.org](website.md#promoting-to-irsyncorg).
8. Move `main` past the release, with a pull request of its own (see
   [Main between releases](#main-between-releases)). The publish step
   prints these commands too:

   ```sh
   git switch main && git pull --ff-only && git fetch --tags
   .github/scripts/bump-version.sh --dev
   git push -u origin dev-after-v1.3.0-beta.4
   gh pr create --fill --base main
   ```

   Merge it once `CI result` passes. After a patch of an older line there is
   nothing to do, and the script says so.

### Releasing without a candidate

Here the version is bumped with a pull request, and you start the prerelease run
yourself. Where the bump goes depends on the release:

- **A patch** (`X.Y.Z` with `Z` above 0): to `release-X.Y`.
- **`main` has left the line**, such as when it holds `1.4.0-alpha.1` while
  `1.3` is still in beta: to `release-X.Y`, which does not move with `main`
  any more.
- **`main` is on the line**: to `main`. Use this only when no candidate can be
  made.

[`bump-version.sh`](../../../.github/scripts/bump-version.sh) works out which case it is, from the version and from
`origin/main`, and prints the right commands.

1. Fetch, and switch to the branch the bump goes to, up to date and with no
   uncommitted changes. Run the bump script with the new version, without
   the `v`:

   ```sh
   git fetch origin
   git switch main && git pull --ff-only     # or release-1.2
   .github/scripts/bump-version.sh 1.2.3
   ```

   It stops if you are on the wrong branch, and names the right one. It sets the version in
   [`Cargo.toml`](../../../Cargo.toml) (`[workspace.package]`) and [`dist.toml`](../../../packaging/dist/dist.toml), and
   updates [`Cargo.lock`](../../../Cargo.lock) and [`fuzz/Cargo.lock`](../../../fuzz/Cargo.lock) to match. It also sets the
   version the documentation tells people to install (see
   [The versions in the documentation](#the-versions-in-the-documentation)).
   It commits these files as `Release v1.2.3` on a new branch,
   `bump-v1.2.3`. It doesn't push or tag. It prints the commands for the
   next steps, and any line of the documentation you have to rewrite first.
2. Open a pull request against the branch the bump goes to. Use `--base`:

   ```sh
   git push -u origin bump-v1.2.3
   gh pr create --fill --base main           # or release-1.2
   ```

3. Wait for its `CI result` check to pass. That includes the `release build`
   jobs, which run the Linux release build the way the release will. Then
   merge it: `gh pr merge --merge`. On `main`, the merge also rebuilds the
   site: [dev.irsync.org](https://dev.irsync.org/) shows the new version
   and its documentation from then on, before it is published (see
   [The release versions](website.md#the-release-versions) and
   [The books](website.md#the-books)). Until the release is published,
   the site cannot be promoted to irsync.org.
4. Only if the bump went to `main`, bring `release-X.Y` up to `main`:

   ```sh
   gh workflow run release-prepare.yml --ref main -f version=1.3.0-beta.1
   ```

   After your approval it creates `release-1.3` at `main`, or rebases it onto
   `main`. If the rebase conflicts, it pushes nothing; see
   [If the rebase conflicts](#if-the-rebase-conflicts).
5. Start a prerelease run on `release-X.Y` and wait for it to pass. It runs
   the full tests and builds every release file:

   ```sh
   gh workflow run prerelease.yml --ref release-1.2
   gh run watch "$(gh run list --workflow prerelease.yml --branch release-1.2 --limit 1 --json databaseId --jq '.[0].databaseId')"
   ```

   An earlier green run of the branch will do too, if nothing was added to
   the branch since.
6. Write the release notes on `main`, also for a patch, and go on with step 4
   of [Cutting a release](#cutting-a-release).

A bump that lands on `release-X.Y` does not rebuild the site, but
publishing the release does.

### The next release

The file [`packaging/next-release`](../../../packaging/next-release) says in
one line what `main` works towards:

| In the file | The next version |
|---|---|
| `1.3.0-beta` | the next beta, one above the highest beta of `1.3.0` that has a tag |
| `1.3.0-alpha` | the next alpha, counted the same way |
| `1.3.0` | the stable release |

The [release candidates](#release-candidates) get this version. To see what it
is now:

```sh
GH_REPO=irsync-dev/irsync .github/scripts/next-version.sh       # such as 1.3.0-beta.4
```

Change the file in a pull request when `main` starts to work towards
something else: from the betas to the stable release, and after that to the
next line. Before the stable release, rewrite in the same pull request what
the documentation says about it as still to come, such as "Until v1.3.0 is
out". No candidate is made while such a line is left. To list them:

```sh
.github/scripts/install-versions.sh check 1.3.0
```

It also lists the places that name the version to install. Leave those:
the candidate's commit sets them.

### Release candidates

Every night [`candidate.yml`](../../../.github/workflows/candidate.yml) makes a
release candidate from `main`
([ADR-0075](../../../docs/adr/ADR-0075-nightly-release-candidates.md)): a
branch such as `candidate-1.3-20261231`, with one commit on top of `main` that
sets [the next version](#the-next-release). A prerelease run then tests it in
full and builds every release file, with the Mac ones signed and notarized. So
each morning shows whether a release can be made from `main`. List the
candidates with:

```sh
.github/scripts/candidates.sh
```

| Result | What it means |
|---|---|
| `ready` | every job passed |
| `failed` | a job failed; the list names it and links to the run |
| `incomplete` | GitHub never had a runner for a job, mostly a Mac. Nothing else is wrong |
| `running` | no result yet, or the jobs without a runner are being tried again |

[`candidate-result.yml`](../../../.github/workflows/candidate-result.yml)
looks every hour for runs that have ended and writes their result. It starts
jobs that never got a runner again, up to three times, before it calls the
candidate incomplete. When you start the failed jobs of a candidate's run again
yourself, it looks at that run again too. To not wait for the hour:

```sh
gh workflow run candidate-result.yml --ref main
```

To make one now, such as after a fix:

```sh
gh workflow run candidate.yml --ref main
```

Once its files are built, the run also tries what comes after the build
([`candidate-trial.yml`](../../../.github/workflows/candidate-trial.yml)), without publishing anything and
without any secret:

- **Release:** dist writes the release's page with placeholder notes. The Mac
  signatures and the checksums are checked.
- **Packages:** the `.deb` and `.rpm` files go into a repo signed with a
  throwaway key. apt on Debian and dnf on Fedora install from it. The Synology
  packages and their sources are built, but not installed: that takes a NAS.
- **Container:** the image is built, started and checked.
- **Homebrew:** the formula is made and installed, on Linux.
- **Installers:** both run, on Linux and on Windows, and uninstall again.

It builds with the same scripts as the workflows that publish, and a test
fails when one of them starts to use a script the trial does not. The
installing is done by [`trial.sh`](../../../packaging/trial.py), which also runs
on your own computer with the files of a run. These are only seen on release
day: winget, the formula on a Mac, and the pushes themselves.

There is no new candidate when the newest ready one was made from the same
commit of `main` with the same version. Candidate branches never change and are
deleted after 14 days.

To release one, see [Cutting a release](#cutting-a-release). To look at a candidate's commit on your own computer, without
pushing it: `.github/scripts/bump-version.sh --candidate 1.3.0-beta.4`.

### Main between releases

Once a release is published, `main` moves to a version that is never
released ([ADR-0047](../../../docs/adr/ADR-0047-dev-version-after-each-release.md)):
`X.Y.Z-beta.N.dev` after a pre-release such as `X.Y.Z-beta.N`, and
`X.Y.(Z+1)-dev` after a stable `X.Y.Z`. `bump-version.sh --dev` makes
the change, and sets the version the documentation tells people to install to
the release. With releases made from candidates, `main` goes from one such
version to the next and never holds the version of a release.

The reason is crates.io. CI packs every crate and builds each one from its
packed files. When a crate's version is already on crates.io, `cargo
package` builds the crates that use it against that published copy, not
the one in the checkout. So while `main` holds a published version, a
change that one crate makes and another uses fails CI. A dev version is
never on crates.io, so the packed crates build against each other.

A dev version needs no release notes: the test that asks for them skips
it. It is not shaped like a release, so the site ignores it, and
`irsync --version` on a build from `main` shows it, which tells it apart
from the release.

For a pre-release, use a version such as `1.3.0-beta.1` or `1.3.0-alpha.1`.

### If the release branch has a fix of its own

[`release-prepare.yml`](../../../.github/workflows/release-prepare.yml) moves `release-X.Y` to a candidate only when no fix
gets lost. When it names a commit that the candidate lacks, copy that fix to
`main` with `git cherry-pick -x <commit>` in a pull request, and release a
candidate made after the merge. The line `-x` writes into the message tells the
workflow that the two are the same fix, also when you had to change it.

### If the rebase conflicts

This can only happen [without a candidate](#releasing-without-a-candidate).

When `release-X.Y` has commits of its own that clash with `main`,
[`release-prepare.yml`](../../../.github/workflows/release-prepare.yml) stops and pushes nothing. Its error names the files.
Rebase the branch by hand into a branch of your own, then hand that in:

```sh
git fetch origin
git switch -c fix-1.3 origin/release-1.3
git rebase origin/main      # resolve each conflict, git add, git rebase --continue
git push origin fix-1.3
gh workflow run release-prepare.yml --ref main -f version=1.3.0-beta.2 -f fixed-branch=fix-1.3
```

The workflow checks the fixed branch: it must start at the current `main`,
have no merge commits, and hold only commits of `release-1.3`, in the same
order (a commit `main` already has may be left out). Then it makes it
`release-1.3` and deletes `fix-1.3`. If someone moved `release-1.3`
meanwhile, it pushes nothing; start it again.

Don't start the gate twice for the same version while one run is going. The
second run deletes the draft the first one made.

## The release notes

Every release has a section in [`CHANGELOG.md`](../../../CHANGELOG.md), at the root of the
repository, under a heading that is exactly `## v` and the version:

```markdown
## v1.2.3

One or two sentences on what this release is about.

### Upgrading

- What someone who runs the previous release has to do or know.

### New

### Fixed
```

It is written for people who run irsync, not for people who read the code:
what is new, what changes for them, what was fixed. Leave out a part that
has nothing in it. A stable release sums up the betas and alphas before
it, since most people go from one stable release to the next.

dist reads the section and puts it at the top of the GitHub Release, under
`Release Notes`, so it is in the draft you look at and sign. The full list
of changes still follows it (see below).

The notes are no part of the build
([ADR-0075](../../../docs/adr/ADR-0075-nightly-release-candidates.md)):

- The release gate takes [`CHANGELOG.md`](../../../CHANGELOG.md) from `main`, not from the
  commit it releases. So you can write and change the notes after the
  prerelease run, without building anything again. The notes of a patch go to
  `main` too, even when its bump goes to `release-X.Y`.
- The archives don't hold [`CHANGELOG.md`](../../../CHANGELOG.md). The source code at the
  release's tag may lack the notes of that release.
- Only the gate checks them. It stops within seconds when the section is
  missing or empty ([`changelog-section.sh`](../../../.github/scripts/changelog-section.sh)).
  CI doesn't ask for them.

To change the notes once the gate has made the draft, change them on `main`
and start the gate again, before you sign: it makes a new draft from the same
files.

A change merged after the notes were written and before the gate starts is
in the release and not in the section. The full list below it has it.

## The versions in the documentation

The README, the README of each crate and the book name a version in
`cargo install irsync@1.2.3` and in the name of the container image. A
release takes these files along: crates.io shows the READMEs, and the book
is built from the tag. Once the release is published they can't be changed,
so they have to name the new version before that.

[`install-versions.sh`](../../../.github/scripts/install-versions.py) does this:

- [`bump-version.sh`](../../../.github/scripts/bump-version.sh) runs it to set the version everywhere.
- CI runs it on every pull request, and the release gate before it does
  anything. Both stop when a place names another version. Between releases,
  the documentation goes on naming the last release.
- Both also stop when the text speaks of a stable release as still to come
  after it is out, such as "Until v0.1.0 is out". Those lines you rewrite by
  hand, on `main` before the first stable candidate, or on the bump branch.
  To see them ahead of time:

  ```sh
  .github/scripts/install-versions.sh check 0.1.0
  ```

It does not read these contributor chapters, where versions are examples.

After a bump on `main`, and until that release is published, the README there
names a version that crates.io does not have yet. A release made from a
candidate leaves `main` alone: `bump-version.sh --dev` sets the version there
once it is published.

## Changing the version by hand

If you change the version by hand instead, keep all four files in step.
These checks catch a mismatch:

- A test ([`release_version.rs`](../../../crates/irsync/tests/release_version.rs)) fails if [`Cargo.toml`](../../../Cargo.toml) and
  [`dist.toml`](../../../packaging/dist/dist.toml) differ.
- CI builds with `--locked`, so it fails if [`Cargo.lock`](../../../Cargo.lock) is out of date. The
  release build uses `--locked` too, and would fail later. The `check` and
  `fuzz-build` jobs do the same for [`fuzz/Cargo.lock`](../../../fuzz/Cargo.lock).
- The release gate stops within seconds if the two files don't hold the
  version you gave it.

## Copying a fix to a release branch

Fixes go to the lines that have not reached `X.Y.0` yet, and to the
newest stable line. Land the fix on `main` first. Before `X.Y.0`, a line
whose branch still follows `main` gets the fix with the next
[`release-prepare.yml`](../../../.github/workflows/release-prepare.yml) run, and needs nothing else. For any other line,
copy the fix to its branch with a pull request (here for `release-1.2`):

```sh
git switch release-1.2 && git pull --ff-only
git switch -c fix-short-name
git cherry-pick -x <commit>
git push -u origin fix-short-name
gh pr create --fill --base release-1.2
```

`-x` writes the original commit into the message. Merge the pull request
once `CI result` passes. Then release the patch as above, from
`release-1.2`.

Before `X.Y.0`, the next candidate replaces what is on `release-X.Y`. So a fix
there has to be on `main` too, or [`release-prepare.yml`](../../../.github/workflows/release-prepare.yml) refuses to move
the branch.

## What the workflow does

You start [`release-gate.yml`](../../../.github/workflows/release-gate.yml) by hand. It is the only way a
release starts. It does this, in order:

1. **Check.** It checks the version, that it runs on the right branch, and
   that the version in [`Cargo.toml`](../../../Cargo.toml) and [`dist.toml`](../../../packaging/dist/dist.toml) is the
   one you gave. It checks that [`CHANGELOG.md`](../../../CHANGELOG.md) has the release notes of
   that version on `main` (see [The release notes](#the-release-notes)). It checks that the tag doesn't exist yet and that there are
   no stray release tags (see
   [Protecting the release tags](#protecting-the-release-tags)). It checks
   that `release-X.Y` exists and that the version follows the line's
   earlier releases (see
   [Where a release is cut from](#where-a-release-is-cut-from)). This takes
   seconds.
2. **Pick the prerelease run.** The gate builds and tests nothing itself
   ([ADR-0045](../../../docs/adr/ADR-0045-release-from-a-prerelease-run.md)).
   A prerelease run ([`prerelease.yml`](../../../.github/workflows/prerelease.yml))
   has already run the full tests, Tier 1 and 2, and built every release
   file with [`release.yml`](../../../.github/workflows/release.yml): `irsync` and `fileset` for Linux,
   Windows and macOS on Apple Silicon. Each tarball also holds the man pages
   `irsync(1)`, `fileset(1)` and `irsync.toml(5)`, built from the book with
   pandoc, and each archive the whole book for reading offline, in
   `doc/book/`, with the man pages as HTML inside it. The job `book`
   ([`book.yml`](../../../.github/workflows/book.yml)) builds the book once, on
   Linux, with [`tools/build-book.sh`](../../../tools/build-book.py), and every
   build takes it from there
   ([ADR-0051](../../../docs/adr/ADR-0051-ship-the-book-offline.md)).
   [`promote-check.sh`](../../../.github/scripts/promote-check.py)
   takes the run you named, or the newest green one of the branch's tip,
   and checks it: a green run of `prerelease.yml`, on `release-X.Y` or on the
   branch of a [release candidate](#release-candidates), of the commit the gate runs on, which is still the branch's tip, and with every
   file still there (GitHub keeps them 90 days). It also deletes a draft
   release left over for the tag.
3. **Draft.** It downloads the run's files, has dist write the release
   notes and title from them and `main`'s [`CHANGELOG.md`](../../../CHANGELOG.md), puts the
   Homebrew formula of the release's channel into the notes
   ([`formula-channel.sh`](../../../.github/scripts/formula-channel.sh)), attests every file, and
   creates a **draft** GitHub Release at that commit with the tarballs and
   zips, checksums, our installers and the Homebrew formula. (The
   signatures added later have no attestation.) A draft is not public and
   has no tag. It still takes new files. The gate then prints the command
   that signs and publishes the draft. It ends there.

You then run [`sign-release.sh`](../../../.github/scripts/sign-release.sh), on your own computer (see
[Signing the release](#signing-the-release)). It signs the files and
publishes the draft. Publishing creates the tag `vX.Y.Z`. That is the point
of no return: the release is immutable from then on, and no file on it can
be replaced or added. The script then starts
[`release-distribute.yml`](../../../.github/workflows/release-distribute.yml) on the new tag. That run does the
rest, because the secrets of the `release` environment open only for runs
on a `v*` tag:

- **Packages and Homebrew** (every release, in its channels). Both jobs wait for
  you to approve the `release` environment. Open the distribute run, click
  "Review deployments", tick `release` and approve: one click lets both
  start.
  - [`packages.yml`](../../../.github/workflows/packages.yml) builds the `.deb` and `.rpm` files
    from the released Linux tarballs. It signs the `.rpm` files, adds
    everything to `irsync-dev/packages`, signs the apt and dnf metadata
    and pushes. [`update-repo.sh`](../../../packaging/update-repo.sh) puts a
    stable release into all three channels (apt suites `stable`, `beta` and
    `alpha`; dnf repos `rpm/ARCH`, `rpm/beta/ARCH` and `rpm/alpha/ARCH`), a
    beta into `beta` and `alpha`, and an alpha into `alpha`. Each channel
    keeps its newest 3 versions. GitHub Pages serves the
    result at `dist.irsync.org`. The packages get attestations, but are
    not attached to the release.
  - For a stable or beta release, the same job builds two Synology packages
    from the x86_64 tarball, for DSM 7 and DSM 6
    ([`build-spk.sh`](../../../packaging/build-spk.sh)), and
    [`update-spk-source.sh`](../../../packaging/update-spk-source.sh) adds them to
    the package sources Package Center reads: `synology/dsm7.json` and
    `synology/dsm6.json` for stable releases, `synology/beta/` for
    stable and beta ones. An alpha gets none. CI can check only their
    structure, so the maintainer installs and updates them by hand on a
    DSM 7 and a DSM 6.2 NAS for the first stable release, whenever
    `packaging/synology/` or `build-spk.py` changes, and after a DSM
    update (ADR-0079-synology-packages).
  - [`publish-homebrew.yml`](../../../.github/workflows/publish-homebrew.yml) pushes the formula from the
    release to `irsync-dev/homebrew-tap`. First it runs
    [`formula-man-pages.sh`](../../../.github/scripts/formula-man-pages.sh), which adds five lines to the
    formula (`man1.install`, `man5.install`, `doc.install` and a
    `generate_completions_from_executable` for each program), so brew
    puts the man pages where `man` looks, the offline book in
    `share/doc/irsync/book`, where `irsync man --html` looks, and the tab
    completion scripts where bash, zsh and fish look. This happens before the tap is checked out
    with its token. The script fails if dist's formula template changed,
    so look at the formula then. Then
    [`formula-channel.sh`](../../../.github/scripts/formula-channel.sh) names
    the formula for the release's channel: `irsync` for a stable release,
    `irsync-beta` for a beta, `irsync-alpha` for an alpha, each with
    `conflicts_with` lines for the other two, since all three install the
    same programs. Only that formula changes in the tap.
- **Container image** (every release). This job waits for the same
  approval of `release`.
  [`publish-container.yml`](../../../.github/workflows/publish-container.yml)
  builds the image from the release's two Linux tarballs, after checking
  their attestations, for `linux/amd64` and `linux/arm64`
  ([ADR-0055](../../../docs/adr/ADR-0055-container-image.md)). It pushes it
  to `ghcr.io/irsync-dev/irsync` by digest, pulls it and checks it with
  [`image.sh smoke`](../../../packaging/container/image.py), then gives it
  the tags [`container-tags.sh`](../../../.github/scripts/container-tags.py)
  prints: the version, and the moving tags (`latest`, `X.Y`, `X`,
  `beta`, `alpha`) the release is the newest for. It signs it with
  cosign (keyless, with the run's identity) and attests it. It needs no
  secret: the job's own token pushes. To try a build on your own computer, with the
  release's tarballs in `ARCHIVES`:

  ```sh
  packaging/container/image.sh context ARCHIVES target/container
  packaging/container/image.sh build target/container 1.2.3 "$(git rev-parse v1.2.3)" \
    "$(git log -1 --format=%ct v1.2.3)" --load irsync:test
  packaging/container/image.sh smoke irsync:test 1.2.3
  ```
- **winget** (every release). This job waits for the same approval of
  `release`; the one click starts it with the others.
  [`publish-winget.yml`](../../../.github/workflows/publish-winget.yml) runs
  [`winget-manifests.py`](../../../packaging/winget/winget-manifests.py),
  which writes the winget manifests for the release's Windows zips, then
  [komac](https://github.com/russellbanks/Komac) brings the `WINGET_TOKEN`
  account's fork of `microsoft/winget-pkgs` up to date and opens one pull
  request per package from it. A stable release goes to `irsync.irsync`, `irsync.irsync.beta` and
  `irsync.irsync.alpha`, a beta to the last two, an alpha to the last one,
  as `install.sh --beta` and `--alpha` pick releases. winget's moderators
  and bots check and merge the pull requests; watch them for questions. A
  package's first version waits in a long queue, oldest first (about two
  months in December 2026); later versions are usually merged within a day
  or two. While a package has an open pull request, at any version, the job
  leaves that package out, so the pull request keeps its place in the
  queue: the release after the merge sends the version it has then. Don't
  close an open pull request to make room for a newer one. Each package
  links to the book of the release's channel, since the zips have no man
  pages. When the run shows the warning "The winget fork was not synced",
  [sync the fork by hand](#the-winget-fork-was-not-synced) before the next
  release.
- **crates.io** (every release). This job waits for the same approval of
  `release`. [`publish-crates.yml`](../../../.github/workflows/publish-crates.yml)
  publishes every workspace crate at the release's version, from the tag's
  commit. See [Publishing to crates.io](#publishing-to-cratesio).
- **Notes.** It adds GitHub's list of changes to the release notes, below
  what the draft already has, under the heading `## What's changed`. For a stable release the list starts
  at the previous stable release, so it covers the betas in between too.

The release tag is a lightweight tag made by GitHub, not an annotated one.

The install script [`install.sh`](../../../site/install.sh) (served as `irsync.org/install.sh`)
picks the newest release for its channel: stable by default, `--beta` for
betas and stable, `--alpha` for all. `--require-signature` makes it fail
when it cannot check the installer's minisign signature (with irsync,
minisign or OpenSSL). Other arguments
go to the installer `irsync-installer.sh` on the release, which
[`release.yml`](../../../.github/workflows/release.yml) built. It puts the programs in `~/.local/bin` and the three man
pages in `~/.local/share/man/man1` and `man5`, and has no updater. It writes no
receipt. It writes shell files into `~/.local/share/irsync/shell` and
adds a line that loads them to the login shell's startup file, which puts
`~/.local/bin` on `PATH` and turns on tab completion (ADR-0054);
`--no-modify-path` leaves the startup files alone and prints the line to
add instead. `--uninstall` removes the two programs, the three pages, the
shell files and the line. Before it places
anything, it checks that it can write to `~/.local/bin` and both man
directories. If it cannot write to `~/.local/bin`, it stops and changes
nothing. If it cannot write to a man directory, it installs the programs
without the pages and prints a warning that names the directory.

It accepts the flags dist's installer took (`--no-modify-path`, `--quiet`,
`-q`, `--verbose`, `-v`) and `IRSYNC_NO_MODIFY_PATH`, and ignores them, so
scripts written for dist's installer keep working; `-h` is `--help`. dist's
install directory variables (`IRSYNC_INSTALL_DIR`,
`CARGO_DIST_FORCE_INSTALL_DIR` and `IRSYNC_UNMANAGED_INSTALL`) are refused:
when one is set, the installer stops before it does anything, since it
always installs under `~/.local`. On an Apple Silicon Mac under
Rosetta it installs the Apple Silicon build. Intel Macs are not supported.
Its source is [`irsync-installer.sh.in`](../../../packaging/installer/irsync-installer.sh.in).

Windows has the same two stages in PowerShell.
[`install.ps1`](../../../site/install.ps1) (served as `irsync.org/install.ps1`,
run with `irm https://irsync.org/install.ps1 | iex`) picks the release the
same way (`-Beta`, `-Alpha`, `-RequireSignature`), refuses the releases
from before the Windows builds, and checks the signature of
`irsync-installer.ps1` with irsync or minisign. It then runs that installer's
text as a script block, not as a file, so Windows' script execution policy
does not stop it. `-NoModifyPath` and `-Uninstall` go on to it. The installer
puts `irsync.exe` and `fileset.exe` in `%LOCALAPPDATA%\Programs\irsync`
and adds that folder to the user `PATH` (in the registry, keeping
`%VARIABLES%` as they are), unless `-NoModifyPath` is given. It replaces a
running `irsync.exe` by renaming it first. `-Uninstall` removes both
programs, the folder if it is empty, and the `PATH` entry. Both scripts run in
Windows PowerShell 5.1 and in PowerShell 7, are ASCII only (5.1 reads a file
without a byte order mark in the system's code page), and never call
`exit`, which would close a window that runs them through `iex`. Its
source is [`irsync-installer.ps1.in`](../../../packaging/installer/irsync-installer.ps1.in).

## The release workflow is generated

[`release.yml`](../../../.github/workflows/release.yml) is made by
[`release-yml.sh`](../../../.github/scripts/release-yml.sh) from what `dist generate` writes (cargo
dist 0.34.0), with these changes: `--draft`, so the release is created as a
draft; a read-only token at the top of the workflow, as in every other one;
and dist installed from its release archive, checked against the SHA-256 in
[`dev-setup.py`](../../../tools/dev-setup.py) (`TOOL_SHA256`), in place of
dist's installer script, which runs unchecked. dist's rustup step goes too:
only a build in a container runs it, and `release-yml.sh` refuses a
`container` in the config.
dist does not manage the file any more (`allow-dirty = ["ci"]` in
[`dist-workspace.toml`](../../../dist-workspace.toml)). Never edit it by hand. The settings are in
[`dist-workspace.toml`](../../../dist-workspace.toml), and the package is described in
[`dist.toml`](../../../packaging/dist/dist.toml). After you change [`dist-workspace.toml`](../../../dist-workspace.toml), run:

```sh
.github/scripts/release-yml.sh write
```

and commit the result. `.github/scripts/release-yml.sh check` says whether
the file is up to date; CI runs it. When you change `cargo-dist-version`,
update dist's hashes in [`dev-setup.py`](../../../tools/dev-setup.py) too:
`release-yml.sh` refuses a version it has no hashes for.

The installers are not dist's. [`dist-workspace.toml`](../../../dist-workspace.toml) lists
`irsync-installer.sh` and `irsync-installer.ps1` under `extra-artifacts`, and dist builds
them with [`build-installer.py`](../../../packaging/installer/build-installer.py), which fills in the version and the
checksums of the three tarballs, or of the two Windows zips. The man pages get into the tarballs through
[`build.py`](../../../packaging/dist/build.py), which runs [`build-man.py`](../../../tools/build-man.py). The build
runners need pandoc, which [`dist-workspace.toml`](../../../dist-workspace.toml) lists as a dependency.
They also need uv, which runs both programs: the steps in
[`.github/build-setup.yml`](../../../.github/build-setup.yml) install it. dist adds those
steps to the `build-local-artifacts` job only (`github-build-setup`), so
`release-yml.sh write` adds them to `build-global-artifacts`, where the
installer is built.
This needed no change to [`release.yml`](../../../.github/workflows/release.yml): the workflow
reads the runners' packages and the extra artifact from `dist plan` when it
runs.

[`release.yml`](../../../.github/workflows/release.yml) only builds. It has no trigger of its own:
[`prerelease.yml`](../../../.github/workflows/prerelease.yml) calls it as a
dry run, which keeps the files on the prerelease run, and the release gate
makes the release from them. Its `host` job, which would create a
release, never runs.

## If a release fails

The tag is created when you publish the draft, so a failure before that
leaves no tag behind. Fix the cause and start the gate again with the same
version. It deletes a leftover draft.

**The site cannot be promoted.** From the moment `release-X.Y`, or
`main` after a bump there, holds the new version until the release is
published, the promote refuses a staging build made in between: it shows a
version nobody can install yet. Publish the release, or, if the release is
abandoned, land the next bump or promote with `allow-unpublished` (see
[Promoting to irsync.org](website.md#promoting-to-irsyncorg)).

**The check failed.** Nothing ran. Read the error. Usually the version in
the two files does not match, [`CHANGELOG.md`](../../../CHANGELOG.md) on `main` has no notes for the version,
or you are on the wrong branch, or the branch `release-X.Y` is missing
(run [`release-prepare.yml`](../../../.github/workflows/release-prepare.yml) first), or the version is out of the line's
order. Fix it and start the gate again.
A stray tag is different: see
[Protecting the release tags](#protecting-the-release-tags).

**The prerelease run failed.** Nothing was published, and no tag exists.
If it was a flaky test, use "Re-run failed jobs" on the prerelease run. If
the failure is real, fix it on the branch through a pull request, then
start a new prerelease run.

**The gate found no run to release.** The error says which check failed:
no green prerelease run of the branch's tip, a run of another workflow,
branch or commit, a branch that moved on since the gate started, or files
that have expired or are missing. Usually the fix is a new prerelease run
of the branch's tip, then the gate again.

**The draft step failed.** Nothing was published, and there is no tag.
Fix the cause, then start the gate again with the same version and the
same run. It deletes the leftover draft.

**Signing failed.** See [Signing the release](#signing-the-release).

**The tag exists, but the release is not finished.** The gate refuses to
start again, since the tag can't be reused. Finish the release with the
distribute workflow (see below).

**The packages, Homebrew, winget or crates.io step failed.** Fix the cause (often a
token in the `release` environment), then re-run that job from the distribute
run, or start a new distribute run. Both are safe to run again. If the packages
repo already has this version, the packages job builds nothing and changes
nothing there. If the tap already has the formula, the Homebrew job pushes
nothing. The winget job leaves out each package that `winget-pkgs` already
has at this version, or has an open pull request for at any version. The crates.io job
leaves out each crate that crates.io already has at this version.

<a id="the-winget-fork-was-not-synced"></a>
**The winget job warns "The winget fork was not synced", or fails with
"Sync the winget fork by hand".** Before it opens the pull requests, the job
brings the bot account's fork of `microsoft/winget-pkgs` up to date. GitHub
refuses that when it brings in a change to one of winget-pkgs' workflow
files, because `WINGET_TOKEN` has no `workflow` scope
([why](#one-time-setup)). The job then goes on with the fork as it is,
which works while the fork is only a little behind. Either way, sign in to
GitHub as the account that owns `WINGET_TOKEN`, open its fork of
`winget-pkgs` and click "Sync fork". After the warning that is all; after
the failure, re-run the winget job.

**The notes step failed.** Re-run that job, or start a new distribute run. It
does nothing if the heading is already there.

**The release is out, but the packages, Homebrew, winget, crates.io or the
notes did not happen.** This is what you see if the distribute run was cancelled, or
[`sign-release.sh`](../../../.github/scripts/sign-release.sh) could not start it. Start the
distribute run by hand:

```sh
gh workflow run release-distribute.yml --ref v1.2.3 -f tag=v1.2.3
```

One trap:

- **Starting the gate twice for the same version** makes the second run
  delete the first run's draft. Don't.

### Finishing a release with the distribute workflow

[`release-distribute.yml`](../../../.github/workflows/release-distribute.yml) is the second half of every release:
[`sign-release.sh`](../../../.github/scripts/sign-release.sh) starts it on the new tag. You start it yourself to
finish a release that already exists but whose distribute run failed or never
ran. It runs the same packages, container image, Homebrew, winget, crates.io
and notes steps. It never
builds or publishes a release. Start it **on the tag**, so the `release`
environment opens. In the browser, go to Actions, Distribute release, Run
workflow, and pick the tag under "Use workflow from". Or run:

```sh
gh workflow run release-distribute.yml --ref v1.2.3 -f tag=v1.2.3
```

It stops with an error if it runs on anything but that tag. It checks that
the tag is a release tag and that its GitHub Release exists and is
published. For every release it runs the packages, container image,
Homebrew, winget and crates.io steps (after you approve `release`) and the
notes; the first four in the release's channels. A stable tag whose release is marked as a
pre-release gets only the notes. It runs the scripts as they were at the tag. A fix to a release
script on `main` reaches the next release, not this one. Tags up to
`v0.1.0-beta.9` hold this workflow under its old name: finish one of
those with `release-resume.yml` instead.

With `-f dry-run=true` it builds and signs the packages, for any release,
pre-releases too. It checks that the token may push to the packages repo,
builds the container image for `linux/amd64` and checks it, and packs the
crates that crates.io does not have yet, but publishes nothing: no push,
no image, no Homebrew, no winget, no crates, no notes. The packages and the
updated repo are kept as artifacts of the run, for you to look at. Use it
on a release to look at the packages and the repo tree before they go
out.

## Trying the draft

Once published, a release can't change. Before that, install the draft
through the same install scripts users run, on each system you can reach,
and look at it: `irsync --version`, `man irsync`, a sync, `--uninstall`.

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://irsync.org/install.sh | sh -s -- --untrusted-release-testing 1.2.3
```

```powershell
& ([scriptblock]::Create((irm https://irsync.org/install.ps1))) -UntrustedReleaseTesting 1.2.3
```

Give the version without the `v`. The flag needs [gh](https://cli.github.com/),
logged in as a maintainer, since only maintainers can see a draft. It
downloads the draft's installer and tarballs (zips on Windows) with gh and
runs that installer on them; the installer still checks each tarball
against its checksum. No signature is checked, because the draft has none
until you sign it, and the script says so in capitals. It refuses
`--require-signature` and a release that is already published. Pass
`--uninstall` after the version to remove it again. Until the site is
promoted with the change that added the flag, run `site/install.sh` (or
`site/install.ps1`) from a checkout instead.

This is for maintainers only: the user-facing install steps leave it out.
[Testing a release](release-testing.md) is the full list of checks, on the
draft and after publishing.

## Signing the release

Every file on a release gets a [minisign](https://jedisct1.github.io/minisign/)
signature, `FILE.minisig`, made with a key that never goes near GitHub. The
`.sha256` files are signed too. Someone who takes over the GitHub
organisation or a workflow can build a release, but can't sign it. The
reasons are in [Supply chain security](supply-chain.md). The one-off key
setup is in [The release signing key](release-signing-key.md).

[`sign-release.sh`](../../../.github/scripts/sign-release.sh) runs on your computer, with the key's USB stick plugged
in. It stops at the first check that fails:

1. The draft holds exactly the files a release should have.
2. Every checksum matches, and every file has an attestation from
   [`release-gate.yml`](../../../.github/workflows/release-gate.yml), made
   on `release-X.Y` from the draft's commit.
3. You confirm the list of files.
4. minisign signs all files twice, and asks for each key's password once:
   with the post-quantum key into `FILE.minisig2`, then with the Ed25519
   key into `FILE.minisig`
   ([ADR-0076](https://github.com/irsync-dev/irsync/blob/main/docs/adr/ADR-0076-minisign2-signatures.md)). The
   trusted comment of every signature is `irsync vX.Y.Z`.
5. Every signature checks out against a key of its kind in
   [`release-keys.pub`](../../../packaging/signing/release-keys.pub). A wrong key is caught here.
6. It uploads the `.minisig` and `.minisig2` files and checks that every
   file has both.
7. It checks that the tag still does not exist. Then it publishes the
   draft, which creates the tag, checks that the release is immutable and
   starts [`release-distribute.yml`](../../../.github/workflows/release-distribute.yml) on the tag. Then it re-runs the newest
   staging build of the site, so the site reads this release from its tag.
   If that cannot be started, for example because that run is still going,
   it prints the commands to do it by hand; the release is published either
   way. GitHub lets a run be re-run for 30 days. After that, a push to
   `main` that touches [`site/`](../../../site) or [`book/`](../../../book) rebuilds the site. It ends by printing the command that promotes the site to
   irsync.org; it does not run it.

Step 7 only happens with `--publish`. Without it, the script stops after
step 6 and the release stays a signed draft: look at it, then run the
script again with `--publish`. Publishing can't be undone, so it never
happens by accident.

`--key PATH` names the Ed25519 secret key file. Without it, minisign uses
`~/.minisign/minisign.key`. `--pq-key PATH` names the post-quantum one;
without it, the script uses `~/.minisign/minisign2.key`. Signing needs
minisign 2.

**Where the key lives.** The secret key is a password-protected file on a
USB stick, and a copy is on a second stick kept somewhere else. The password
is in a password manager. Nothing of it is on GitHub. The public key is in
[`release-keys.pub`](../../../packaging/signing/release-keys.pub).

**A second key.** Another maintainer makes their own key, as in
[A second key](release-signing-key.md#a-second-key), and a pull request
adds their public key to [`release-keys.pub`](../../../packaging/signing/release-keys.pub) below the first one. Change the copy in
`crates/irsync-engine/src/release-keys.pub` too, and the `packed_copies` test
fails until they match. A release
signed with either key passes. The new key can sign from the first release
that lists it.

**If signing fails.** Nothing is public until the last step, and the script
only uploads files to the draft.

- A check fails before the upload (files, checksums, attestations, the
  key): read the message, fix the cause and run the script again.
- Something fails after the upload but before the publish: run the script
  again. It replaces the signatures.
- You can't fix it, or the build itself is wrong: delete the draft
  (`gh release delete vX.Y.Z`) and start the gate again with the same
  version. It deletes a leftover draft anyway.
- The release is published, but the distribute run did not start: start it by
  hand (see
  [Finishing a release with the distribute workflow](#finishing-a-release-with-the-distribute-workflow)).
  Never run the script on a published release: it refuses.

Once the release is published, its files can't change. A wrong signature
means a new version.

## Publishing to crates.io

Every crate of the workspace goes to crates.io, at the release's version
([ADR-0041](../../../docs/adr/ADR-0041-publish-crates-to-crates-io.md)).
The distribute run publishes them, after you approve `release`
([ADR-0044](../../../docs/adr/ADR-0044-publish-crates-from-the-distribute-run.md)).
[`publish-crates.yml`](../../../.github/workflows/publish-crates.yml) checks
out the tag, so each crate records the tag's commit. `irsync pair` relies
on that: a build from crates.io downloads the release of its own commit for
a server of another OS or CPU.

The job builds nothing. The release gate already packed every crate and
built it from its packed files, from the same commit, so `cargo publish`
runs with `--no-verify`. It publishes the crates in the order they depend
on each other, and waits until each one is in the index before the next.

It logs in to crates.io with *trusted publishing*: GitHub vouches for the
run, and crates.io gives it a token that lasts 30 minutes and is revoked
when the job ends. No crates.io token is stored in GitHub. crates.io
accepts only a run of `release-distribute.yml` in this repository, in the
environment `release`. It checks the workflow the run started with, not
the called `publish-crates.yml`. So if you rename `release-distribute.yml` or
move the job to another environment, change every crate's trusted
publisher on crates.io first, or the next release fails to publish.

If the job stops halfway, fix the cause and run the distribute workflow again
([Finishing a release with the distribute workflow](#finishing-a-release-with-the-distribute-workflow)).
Its other steps are safe to run again too. crates.io refuses a version it
already has, so the job leaves out every crate whose version is already
there ([`crates-to-publish.py`](../../../.github/scripts/crates-to-publish.py)).

Then check one install from crates.io, `cargo install irsync@X.Y.Z`, and
that `irsync --version` names the tag's commit.

A version on crates.io can't be deleted or replaced, only yanked
(`cargo yank --version X.Y.Z CRATE`), which stops new projects from picking
it. A wrong crate means a new version.

### Setting up trusted publishing

Once per crate, an owner of the crate opens its page on crates.io,
Settings, Trusted Publishing, and adds a GitHub publisher:

| Field | Value |
| --- | --- |
| Repository owner | `irsync-dev` |
| Repository name | `irsync` |
| Workflow filename | `release-distribute.yml` |
| Environment | `release` |

crates.io adds a publisher only for an owner with a verified email
(Account Settings).

To set up every crate at once, make a crates.io API token (Account
Settings, API Tokens) with the scope `trusted-publishing` only and a short
expiry, and run this from a checkout of `main`. It types the token in
without echo, so it stays out of your shell's history:

```sh
read -rs CRATES_TOKEN && export CRATES_TOKEN
for c in $(cargo metadata --no-deps --format-version 1 |
           python3 -c 'import json, sys; print(*(p["name"] for p in json.load(sys.stdin)["packages"]))'); do
  curl -fsS -X POST https://crates.io/api/v1/trusted_publishing/github_configs \
    -H "Authorization: $CRATES_TOKEN" -H "Content-Type: application/json" \
    -A "irsync-maintainer-setup" \
    -d "{\"github_config\":{\"crate\":\"$c\",\"repository_owner\":\"irsync-dev\",\"repository_name\":\"irsync\",\"workflow_filename\":\"release-distribute.yml\",\"environment\":\"release\"}}" \
    >/dev/null && echo "ok      $c" || echo "FAILED  $c"
done
unset CRATES_TOKEN
```

Every line should say `ok`, and crates.io sends a mail for each new
publisher. A crate that already has this publisher fails; check it on its
settings page. Then delete the token on crates.io.

Once trusted publishing works, no crates.io token is needed for a release.
Log out of the one you published by hand with (`cargo logout`) and
delete it under API Tokens.

### Trusted publishing only

Every crate accepts trusted publishing only (#698), so a leaked crates.io
token can't publish a version that skipped the release gate. This went on
after v0.1.0-beta.10, the first release whose distribute run published all
the crates that way. Publishing a crate by hand means turning it off for
that crate first, on its settings page (Trusted Publishing, "Only allow
trusted publishing"), and on again afterwards.

To turn it on for every crate, as for the publishers above: a token with
the scope `trusted-publishing` only and a short expiry, made by an owner of
every crate with a verified email. From a checkout of `main`:

```sh
read -rs CRATES_TOKEN && export CRATES_TOKEN
for c in $(cargo metadata --no-deps --format-version 1 |
           python3 -c 'import json, sys; print(*(p["name"] for p in json.load(sys.stdin)["packages"]))'); do
  curl -fsS -X PATCH "https://crates.io/api/v1/crates/$c" \
    -H "Authorization: $CRATES_TOKEN" -H "Content-Type: application/json" \
    -A "irsync-maintainer-setup" \
    -d '{"crate":{"trustpub_only":true}}' \
    >/dev/null && echo "ok      $c" || echo "FAILED  $c"
done
unset CRATES_TOKEN
```

Every line should say `ok`, and crates.io mails each owner about each
crate. Then delete the token on crates.io. To check, with no token:

```sh
for c in $(cargo metadata --no-deps --format-version 1 |
           python3 -c 'import json, sys; print(*(p["name"] for p in json.load(sys.stdin)["packages"]))'); do
  printf '%-24s ' "$c"
  curl -fsS -A "irsync-maintainer-setup" "https://crates.io/api/v1/crates/$c" |
    python3 -c 'import json, sys; print(json.load(sys.stdin)["crate"]["trustpub_only"])'
  sleep 1
done
```

Each crate should say `True`.

Add the other maintainers as owners too (`cargo owner --add`).

### A new crate

crates.io accepts trusted publishing only for a crate it already has. So
the first release with a new workspace crate fails to publish it, and the
crates that depend on it. Publish the new crate by hand, from the release
tag, set up its trusted publisher as above, turn on trusted publishing only
for it (its settings page, or the loop above), then run the distribute
workflow again to publish the rest. A crate crates.io doesn't have yet has
no such setting, so the first upload by hand is not stopped by it.

To publish by hand, make a crates.io API token on your own account, with
the scope `publish-new`, limited to the new crate's name. Then, in a clean
checkout:

```sh
git fetch origin --tags
git switch --detach vX.Y.Z
git status --short                  # must print nothing
cargo login
cargo publish -p CRATE --locked
cargo logout
```

Then delete the token on crates.io.

## Building a version on FreeBSD

FreeBSD is Tier 3 ([ADR-0043](../../../docs/adr/ADR-0043-target-tiers.md)):
not a release target yet, built but not tested, and never blocking. The
one exception: the build starts with a few tests of what only FreeBSD can
show, such as what its FAT driver answers, on a FAT32 volume the script makes
([Platform skips](testing.md#platform-skips)); when one fails, there is no
tarball. A
prerelease-extra run builds the x86_64 FreeBSD tarball through
[`freebsd.yml`](../../../.github/workflows/freebsd.yml), which you can also
start alone to get a tarball of a version to try. Nothing starts it on a
schedule.

Start it with the tag or branch to build, then fetch the result:

```sh
gh workflow run freebsd.yml -f ref=v0.1.0-beta.4
gh run watch
gh run download <run-id> -n irsync-x86_64-unknown-freebsd
```

Without `-f ref=...` it builds the branch the run starts on, `main` by
default. The download holds `irsync-x86_64-unknown-freebsd.tar.xz`, laid out
like the release tarballs, and its `.sha256` file.

The arm64 FreeBSD tarball is not built in a VM: GitHub has no runner that
can run an arm64 FreeBSD VM without emulating it, and emulated it took over
two hours. A prerelease-extra run cross-builds it on Linux instead, with
`tools/ci.sh freebsd-cross`, which you can also run on your own Linux
machine. That binary never runs before it ships. On an arm64 FreeBSD
machine, `tools/ci.sh freebsd-build` builds the tarball natively.

The run builds on FreeBSD 14: a binary built on 14 also runs on newer
releases, and not the other way round. `-f freebsd=15` picks another
release.

Inside the VM it runs `tools/ci.sh freebsd-build` as an ordinary user,
with the Rust version in [`rust-toolchain.toml`](../../../rust-toolchain.toml): the few tests above,
then the release build, which runs `irsync --version` once. No other test
runs, so the tarball itself is untested. Nothing is cached in the VM, so every
run builds from scratch.

The limits:

- A version from before this workflow existed can't be built. The run
  uses the scripts of the version under test, and stops with a message
  when they are missing.
- A tarball from a run started alone stays on that run. A release gets
  the FreeBSD and Intel Mac tarballs of a prerelease-extra run through
  `release-extra.yml`; see [Tier 3 files on a release](#tier-3-files-on-a-release).
- irsync does not upload itself to a FreeBSD server over ssh. Install the
  two programs there by hand.

## Tier 3 files on a release

A release can carry tarballs for the Tier 3 targets as well: Intel Macs
(`x86_64-apple-darwin`) and FreeBSD on x86_64 and arm64
([ADR-0045](../../../docs/adr/ADR-0045-release-from-a-prerelease-run.md)).
They are never needed: a release without them is complete, and nothing
waits for them. The installers, `irsync pair`, Homebrew and winget don't
know them; users download them from the release page.

A published release is immutable, so they go onto the draft, after the
gate and before you sign it:

1. Start a prerelease-extra run of the branch, at the commit the draft is
   at, and wait for it. The run passes even when a target fails.

   ```sh
   gh workflow run prerelease-extra.yml --ref release-1.2
   ```

   Each target that built leaves its tarball on the run, as
   `irsync-TARGET`. These targets are built, not tested. The Intel Mac's
   comes from the release build script (`packaging/dist/build.sh`) and
   `packaging/tarball.sh`, FreeBSD's from `tools/ci.sh freebsd-build` (x86_64,
   in a VM) and `tools/ci.sh freebsd-cross` (arm64, cross-built on Linux, and
   never run), since dist builds only its own targets.
2. Add them to the draft:

   ```sh
   gh workflow run release-extra.yml --ref release-1.2 -f version=1.2.3
   ```

   It takes the newest green prerelease-extra run of the draft's commit
   (or `-f run=<run-id>`), and refuses a published release, a draft at
   another commit, and a run of another commit or branch. It adds the
   tarballs the run has and the draft doesn't, each with its `.sha256`,
   checked and attested, and writes the section "Best-effort builds" of the
   notes, which lists them. It never replaces a file on the draft. Its
   summary names the targets the run had no tarball for. Started again
   after a new prerelease-extra run, it adds those that were missing.
3. Sign and publish as usual. `sign-release.sh` accepts each Tier 3
   tarball with its `.sha256` (one without the other is refused), checks
   their attestations from `release-extra.yml`, and signs them with the
   rest.

A Tier 3 target that is broken on the day misses that release; its fix
ships with the next one.

## One-time setup

Do this once, before the first release.

**Repositories.** Create two public repositories in the `irsync-dev`
organisation. Create both with a README, so they have a `main` branch:

- `homebrew-tap`, for the Homebrew formula.
- `packages`, for the apt and dnf repo.

**GitHub Pages.** In the `packages` repository, turn on Pages and serve the
default branch. Set the custom domain to `dist.irsync.org` and turn on
"Enforce HTTPS". You don't fill the repository by hand. Each release
writes the page (below) into it, copies [`irsync.repo`](../../../packaging/repo/irsync.repo),
[`irsync-beta.repo`](../../../packaging/repo/irsync-beta.repo),
[`irsync-alpha.repo`](../../../packaging/repo/irsync-alpha.repo) and
[`CNAME`](../../../packaging/repo/CNAME), and exports the public key as `irsync.asc` (for dnf) and `irsync.gpg`
(for apt).

**The page at dist.irsync.org.** It is built like the pages of irsync.org,
with Zola, from [`dist.html`](../../../site/theme/templates/dist.html) and the shared templates, with the same stylesheet
(ADR-0063, ADR-0073): `site/build.sh --dist` builds it once per channel into
`target/site-dist/CHANNEL/`, each copy with its stylesheet, fonts and icon
(see "The pages" in [The website](website.md)). The commands are for the
channel, so they switch from beta to stable with the first stable
release, and the beta note goes away.

The packages workflow builds it from `main`, not from the release tag, in
a job of its own that has no secrets: npm never runs next to the signing
key. The job that signs takes the built pages as an artifact, and
[`repo_page.py`](../../../packaging/repo_page.py) copies the page of the most stable channel that has a
package into the packages repo. It does that on every run, also when the
repo already has the version, so running the workflow again publishes a
changed page. To look at the page:

```sh
packaging/repo_page.sh target/repo-page     # builds it; then open target/repo-page/index.html
packaging/repo_page.sh --channel stable target/repo-page
```

A change to the page goes live with the next run of the packages
workflow. To publish it without one, write it into a checkout of the
`packages` repository and push that. The page is not signed, so this needs no signing key, only push
access. Merge the change into `main` first, or the next release
overwrites it, and don't do this while a release is running: it pushes to
the same repository. From an up-to-date `main`:

```sh
gh repo clone irsync-dev/packages target/packages -- --depth 1
packaging/repo_page.sh --channel beta target/packages
git -C target/packages add -A
git -C target/packages status --short     # nothing under apt/ or rpm/
git -C target/packages commit -m "Update the page"
git -C target/packages push
```

Here you name the channel yourself: `beta` until there is a stable release,
`stable` after that. GitHub Pages takes a minute or so to publish the push,
and browsers may keep the old page for ten minutes more.

**DNS.** Add a `CNAME` record that points `dist.irsync.org` at
`irsync-dev.github.io`. If the DNS is on Cloudflare, set the record to
"DNS only" (grey cloud), so GitHub can issue the HTTPS certificate.

**Signing key.** Make a GPG key with the user ID
`irsync releases <releases@irsync.org>`, step by step in
[Making the signing key](#making-the-signing-key). Set up the
`releases@irsync.org` mailbox too, so mail to that address reaches someone.
The workflow uses the fingerprint of the key it imports as `GPG_KEY_ID`, so
there is nothing else to set.

**Release signing key.** Make the minisign key that signs every file on a
release, step by step in
[The release signing key](release-signing-key.md). It stays offline, on a
USB stick, and never goes into GitHub.

**Tokens and secrets.** Make one fine-grained token per repository, and put
the secrets in the `release` environment, not the repository. Step by step
in [Supply chain security](supply-chain.md#maintainer-steps), steps 2 to 5:

| Secret (environment `release`) | What it holds |
| --- | --- |
| `PACKAGES_GPG_PRIVATE_KEY` | The signing **subkey** only: `private-subkey.asc` |
| `PACKAGES_GPG_PASSPHRASE` | The key's passphrase: `passphrase.txt`, with no newline at the end |
| `PACKAGES_REPO_TOKEN` | A token that can push to `irsync-dev/packages` and nothing else |
| `HOMEBREW_TAP_TOKEN` | A token that can push to `irsync-dev/homebrew-tap` and nothing else |
| `WINGET_TOKEN` | A classic token (`public_repo`) of a separate account that owns a fork of `microsoft/winget-pkgs` |

**Container image.** GitHub's own token pushes to ghcr.io, so the image
needs no secret, but the first push makes the package
`ghcr.io/irsync-dev/irsync` private. After the first release that has an
image, open the package under the organisation's Packages, and in its
settings make it public and check that it is linked to
`irsync-dev/irsync` (the image's `org.opencontainers.image.source` label
links it).

**winget.** [`publish-winget.yml`](../../../.github/workflows/publish-winget.yml) opens pull requests on
`microsoft/winget-pkgs` from a fork, which needs a classic token with the
`public_repo` scope: a fine-grained token cannot open a pull request in a
repository its owner does not own. A classic token reaches every public
repository of its account, so make it on a separate GitHub account that
is not a member of `irsync-dev`, not on yours. With that account, fork
`microsoft/winget-pkgs`, make the token, and store it
([Supply chain security](supply-chain.md#maintainer-steps), steps 3 and 4).
Leave the `workflow` scope off: with it, a leaked token could change the
workflows of that account's repositories. The price is that GitHub now
and then refuses to bring the fork up to date, and
[you sync it by hand](#the-winget-fork-was-not-synced).
Then send the first version of the packages by hand, from a checkout of
`main`, with [komac](https://github.com/russellbanks/Komac) installed
(`winget install RussellBanks.Komac` on Windows). Write the manifests
first, while `gh` still uses your own login, then give komac the token in
`GITHUB_TOKEN` for these two commands, typed in without echo so it stays out
of your shell's history, and remove it afterwards. In Git Bash or another
Unix shell:

```sh
packaging/winget/winget-manifests.sh v0.1.0-beta.8 winget-out
read -rs GITHUB_TOKEN && export GITHUB_TOKEN
komac sync
komac submit winget-out --all
unset GITHUB_TOKEN
```

In PowerShell 7:

```powershell
packaging\winget\winget-manifests.cmd v0.1.0-beta.8 winget-out
$env:GITHUB_TOKEN = Read-Host -MaskInput "winget token"
komac sync
komac submit winget-out --all
Remove-Item Env:GITHUB_TOKEN
```

In Windows PowerShell 5.1, which has no `-MaskInput`, read the token with
`$env:GITHUB_TOKEN = [Net.NetworkCredential]::new('', (Read-Host -AsSecureString "winget token")).Password`
instead.

This opens a "New package" pull request for `irsync.irsync.beta` and
`irsync.irsync.alpha`. Answer the moderators there if they ask. Each
later release updates them by itself. `irsync.irsync` starts with
v0.1.0.

**Old `release-*` branches.** Before you apply the settings, delete every
remote branch that matches `release-*` and is not a `release-X.Y` release
branch. Examples are old PR branches like `release-v0.1.0-beta.3` and
`release-via-pr`. The `Release branches` ruleset would make them
undeletable. List them with:

```sh
git ls-remote --heads origin 'release-*'
```

and delete each one with `git push origin --delete <name>`.

**Mac signing.** The Mac builds of a prerelease run on a `release-X.Y` or
`candidate-*` branch sign `irsync` and `fileset` with a Developer ID certificate and
have Apple notarize them
([ADR-0048](../../../docs/adr/ADR-0048-sign-and-notarize-macos-builds.md)).
The certificate, the App Store Connect API key and the six secrets they
need go in the `macos-signing` environment, which only `release-*` and
`candidate-*` branches can open. Step by step in
[`docs/APPLE_DEVELOPER_SETUP.md`](../../../docs/APPLE_DEVELOPER_SETUP.md):

| Secret (environment `macos-signing`) | What it holds |
| --- | --- |
| `CODESIGN_CERTIFICATE` | The Developer ID Application certificate and its key, as base64 of the `.p12` |
| `CODESIGN_CERTIFICATE_PASSWORD` | The `.p12` password |
| `CODESIGN_IDENTITY` | `Developer ID Application: NAME (TEAMID)` |
| `NOTARY_KEY` | The App Store Connect API key (`.p8`), as it is or as base64 |
| `NOTARY_KEY_ID` | The API key's Key ID |
| `NOTARY_ISSUER` | The API key's Issuer ID |

The team ID also goes in
[`packaging/signing/apple-team-id`](../../../packaging/signing/apple-team-id).
The release gate and `release-extra.yml` refuse a Mac tarball unless both
binaries are signed for that team, with the hardened runtime and a secure
timestamp (`.github/scripts/macos-signature.sh`). A prerelease run of
such a branch without the secrets fails at the Mac build, saying which
are missing. Runs on `main` and pull requests don't sign. The certificate
lasts five years; renew it as the setup guide says, before it runs out.

**Release branch key.** [`release-prepare.yml`](../../../.github/workflows/release-prepare.yml) pushes `release-X.Y` with a
deploy key. The `Release branches` ruleset lets every deploy key of the
repository past, so this must be the only one; `tools/github_settings.py
check` reports any other. Make the key, add it, store its private half in
the `release-branch` environment, and delete both files:

```sh
ssh-keygen -t ed25519 -N '' -C release-branch -f release-branch
gh repo deploy-key add release-branch.pub --title release-branch --allow-write
gh secret set RELEASE_BRANCH_KEY --env release-branch < release-branch
rm release-branch release-branch.pub
```

Run `tools/github_settings.py apply` first, so the environment exists.
It also turns on deploy keys for the `irsync-dev` organisation: they are
off in a new organisation, and `gh repo deploy-key add` then fails with
"Deploy keys are disabled for this repository". Applying never creates the
key, so the private half never passes through that tool.

**Candidate App.** The release candidates of
[ADR-0075](../../../docs/adr/ADR-0075-nightly-release-candidates.md) are
built on branches named `candidate-*`, and their Mac builds are signed. So
only a GitHub App of our own may make such a branch:
[`candidate.yml`](../../../.github/workflows/candidate.yml) uses it.

1. As an owner of `irsync-dev`, open
   [New GitHub App](https://github.com/organizations/irsync-dev/settings/apps/new)
   and fill in:
   - **GitHub App name:** `irsync-candidates`. The settings tool looks for
     this name.
   - **Homepage URL:** `https://irsync.org`.
   - **Webhook:** untick **Active**.
   - **Repository permissions:** set **Contents** to **Read and write**.
     GitHub adds **Metadata: Read-only** by itself. Leave the rest at
     **No access**.
   - **Where can this GitHub App be installed?** **Only on this account**.
2. Click **Create GitHub App**. On the App's page, under **Private keys**,
   click **Generate a private key**. Your browser downloads a `.pem` file.
3. Under **Install App**, install it on `irsync-dev`. Choose **Only select
   repositories** and pick `irsync` alone.
4. Apply the settings. This makes the `candidate-branch` environment, and
   the rule that lets only the App make a `candidate-*` branch:

   ```sh
   tools/github_settings.py apply
   ```

5. Store the App's client ID and its key, then delete the file. Use the name
   of the file you downloaded:

   ```sh
   id=$(gh api orgs/irsync-dev/installations \
     --jq '.installations[] | select(.app_slug == "irsync-candidates").client_id')
   gh variable set CANDIDATE_APP_CLIENT_ID --env candidate-branch --body "$id"
   gh secret set CANDIDATE_APP_KEY --env candidate-branch < irsync-candidates.DATE.private-key.pem
   rm irsync-candidates.DATE.private-key.pem
   ```

The key does not expire. To replace it, or when it may have leaked, generate
a new one on the App's page, store it as in step 5, and delete the old one
there.

**Repository settings.** `tools/github_settings.py apply` sets the
rulesets (including [the release tags](#protecting-the-release-tags) and
the release branches), the environments, secret scanning and immutable
releases. See [Checking the settings](supply-chain.md#checking-the-settings).

## Creating `release-X.Y` by hand

[`release-prepare.yml`](../../../.github/workflows/release-prepare.yml) creates `release-X.Y`. A line released before it
existed has no branch: create it at the line's newest release. For the
`0.1` line:

```sh
git push origin v0.1.0-beta.6:refs/heads/release-0.1
```

The `Release branches` ruleset refuses to create the ref for a person. An
admin disables that ruleset for a moment, pushes the branch, and turns the
ruleset on again with `tools/github_settings.py apply`.

**Watch the first prepare run.** The first run of [`release-prepare.yml`](../../../.github/workflows/release-prepare.yml) is
the first push through the deploy key. If the ruleset blocks it, check
`tools/github_settings.py check`: the `Release branches` ruleset must let
deploy keys past, and the key must have write access.

**Watch the first release from a prerelease run.** The first release the
gate makes from a prerelease run's files
([ADR-0045](../../../docs/adr/ADR-0045-release-from-a-prerelease-run.md))
should be watched: check that the draft's files have the same checksums as
the run's, and that `sign-release.sh` accepts their attestations.

## The first release

Do the one-time setup first. Then:

1. **Merge to `main`.** (Done.) A workflow can only be started by hand once it is on
   the default branch, so the merge comes first. The install steps in the
   README and the book go live with it. They say that Homebrew, apt and dnf
   start with v0.1.0, and that `--alpha` works before that. (Since #523
   the `beta` and `alpha` channels get each pre-release too.)
2. **Put the install script on irsync.org.** (Done.) The merge deploys the site,
   with [`install.sh`](../../../site/install.sh), to staging. Check that
   `https://dev.irsync.org/install.sh` is there, then promote the site (see
   [Promoting to irsync.org](website.md#promoting-to-irsyncorg)).
3. **Rehearse with a pre-release.** Done: `0.1.0-alpha.1` was rehearsed
   this way, with the old flow. Its tag exists and it has no release, so
   the start check refuses that version now. The next rehearsal uses the
   next pre-release, for example `0.1.0-beta.4`. Follow
   [Cutting a release](#cutting-a-release) with that version, including the
   signing step, and test it as in [Testing a release](release-testing.md),
   before and after you publish. Publishing the draft creates the tag.
4. **Dry-run the packages on the pre-release.** Only needed for a
   pre-release from before #523, which skipped Homebrew, apt and dnf. Once
   the rehearsal release from step 3 is published, run them without
   publishing:

   ```sh
   gh workflow run release-distribute.yml --ref v0.1.0-beta.4 -f tag=v0.1.0-beta.4 -f dry-run=true
   ```

   This uses the GPG secrets, the packages repo token, nfpm and Ubuntu's
   rpm. Check that the run passes. Download its two artifacts and look at
   them: the `.deb` files list `/usr/bin/irsync` and `/usr/bin/fileset`
   and the three man pages under `/usr/share/man` (`dpkg-deb -c`), and the `.rpm` files are signed (`rpm -Kv`, after
   `rpm --import` of `irsync.asc` from the repo artifact).
5. **Check the Homebrew token.** Only if no pre-release has been published
   since #523: until then nothing has used `HOMEBREW_TAP_TOKEN`.
   Push a throwaway branch to the tap with it, then delete the branch. When
   git asks, give any user name and the token as the password. The
   `credential.helper=` setting stops git from using your own login instead:

   ```sh
   git clone https://github.com/irsync-dev/homebrew-tap
   cd homebrew-tap
   git -c credential.helper= push origin HEAD:refs/heads/token-check
   git -c credential.helper= push origin --delete token-check
   ```

6. **Cut v0.1.0.** Follow [Cutting a release](#cutting-a-release) with the
   version `0.1.0`, and test it as in
   [Testing a release](release-testing.md).

## The packages repo grows

Every release adds a commit with new package files to `irsync-dev/packages`.
Pruning removes old files from the tree, but git keeps them in the history,
so the repository keeps growing. Pages serves only the current tree, so the
history is not needed. Once in a while, when no release is running, replace
it with a single commit:

```sh
git clone https://github.com/irsync-dev/packages
cd packages
git checkout --orphan fresh
git commit -m "Packages, history squashed"
git push --force origin fresh:main
```

If `main` is protected against force pushes, allow it for this push.

## Protecting the release tags

Release tags are created by GitHub when [`sign-release.sh`](../../../.github/scripts/sign-release.sh) publishes the
draft release. That is not a push. **Never push a `v*` tag yourself.** The
`Release tags` ruleset, set by [`github_settings.py`](../../../tools/github_settings.py), makes every `v*`
tag permanent once it exists:

| Rule | What it stops |
| --- | --- |
| Restrict updates | Moving an existing tag to another commit |
| Restrict deletions | Deleting a tag |
| Block force pushes | Overwriting a tag with `git push --force` |

Nobody can bypass it, admins included. Creating tags is allowed, and
publishing a draft creates one, so the ruleset doesn't get in the way. A
release still publishes nothing beyond the GitHub Release until a
maintainer approves the `release` environment.

A tag pushed by hand has no GitHub Release. It is a stray tag. It can't be
deleted, and it uses up its number. The gate checks for stray tags and
stops every release until you have dealt with them: release a later
version. The two old alpha tags, `v0.1.0-alpha.1` and `v0.1.0-alpha.2`, were
pushed before releases came with the tag. They are the only ones the check
accepts without a release.

One more ruleset, `Release branches`, protects the branches a release runs
on: `release-*`. Like `main`, a branch there takes changes only through a
pull request that passed `CI result`, and can't be deleted or force-pushed.

Check all of it, stray tags included, with:

```sh
tools/github_settings.py check
```

## Making the signing key

The key signs the apt and dnf repositories at `dist.irsync.org`. The steps
below make it, test it the way the workflow uses it, and leave you with the
files for the two GPG secrets. They take about ten minutes.

The key is RSA 4096, can only sign, has no subkeys and never expires:

- RSA works with every apt and rpm we care about, including older RHEL rpm
  versions that can't check newer key types.
- The workflow signs with the first secret key it finds, so one key with
  no subkeys is all it needs.
- apt users keep the public key in a file on their machine. If the key
  expired, `apt update` would fail for everyone until they downloaded it
  again. The revocation certificate covers a lost or leaked key instead.

The passphrase is long and random. Nobody types it; it lives only in the
secret and in your backup.

**1. A separate keyring.** Use a machine you trust, and keep the key out of
your everyday keyring. `GNUPGHOME` tells gpg which keyring to use, for this
terminal only, so run every later step in the same terminal:

```sh
umask 077
mkdir ~/irsync-signing-key
cd ~/irsync-signing-key
export GNUPGHOME="$PWD/gnupg"
mkdir -m 700 "$GNUPGHOME"
gpg --list-secret-keys    # prints nothing: the keyring is empty
```

**2. The passphrase.** 40 random characters, with no newline at the end.
The workflow uses the secret byte for byte, so a trailing newline would
become part of the passphrase and signing would fail:

```sh
gpg --gen-random --armor 1 30 | tr -d '\n' > passphrase.txt
wc -c passphrase.txt      # 40
```

**3. The key.** `rsa4096` is the key type, `sign` means it can only sign,
and `never` is the expiry date. `--pinentry-mode loopback` with
`--passphrase-file` takes the passphrase from the file instead of a
password prompt:

```sh
gpg --batch --pinentry-mode loopback --passphrase-file passphrase.txt \
    --quick-generate-key 'irsync releases <releases@irsync.org>' rsa4096 sign never
FPR=$(gpg --list-secret-keys --with-colons | awk -F: '$1 == "fpr" { print $10; exit }')
echo "$FPR"
gpg --list-keys
```

`FPR` is the fingerprint, the key's 40-character ID. `gpg --list-keys`
shows one `rsa4096` key with usage `[SC]`, no expiry, and the user ID
`irsync releases <releases@irsync.org>`.

**4. Export the files.**

```sh
gpg --batch --pinentry-mode loopback --passphrase-file passphrase.txt \
    --armor --export-secret-keys "$FPR" > private-key.asc
gpg --armor --export "$FPR" > public-key.asc
cp "$GNUPGHOME/openpgp-revocs.d/$FPR.rev" revocation.rev
head -1 private-key.asc   # -----BEGIN PGP PRIVATE KEY BLOCK-----
```

| File | What it is | Where it goes |
| --- | --- | --- |
| `private-key.asc` | The private key, still protected by the passphrase | Your backup only. GitHub gets a signing subkey, `private-subkey.asc`, made in [Supply chain security](supply-chain.md#maintainer-steps) step 2 |
| `passphrase.txt` | The passphrase | `PACKAGES_GPG_PASSPHRASE`, and your backup |
| `revocation.rev` | Declares the key dead, even without the private key | Your backup only |
| `public-key.asc` | The public key | Your records; every release publishes it as `irsync.asc` and `irsync.gpg` |

gpg made the revocation certificate together with the key. Anyone who has
it can kill the key, so it never goes into GitHub.

**5. Test the files the way the workflow uses them.** First make the
signing subkey ([Supply chain security](supply-chain.md#maintainer-steps)
step 2). The workflow imports `private-subkey.asc` into an empty keyring,
takes the first fingerprint it finds (the primary key's, whose secret part
isn't there) and signs with the passphrase, which uses the subkey. Do the
same in a second empty keyring:

```sh
export GNUPGHOME="$PWD/ci-test"
mkdir -m 700 "$GNUPGHOME"
gpg --batch --import private-subkey.asc
TEST_FPR=$(gpg --batch --list-secret-keys --with-colons | awk -F: '$1 == "fpr" { print $10; exit }')
[ "$TEST_FPR" = "$FPR" ] && echo "fingerprint matches"
echo test > test.txt
gpg --batch --yes --pinentry-mode loopback --passphrase-file passphrase.txt \
    --local-user "$TEST_FPR" --clearsign -o test.txt.asc test.txt
gpg --verify test.txt.asc
```

You should see `fingerprint matches` and `Good signature from "irsync
releases <releases@irsync.org>"`. A warning that the key is not certified
with a trusted signature is normal. Then remove the test keyring:

```sh
gpgconf --kill gpg-agent
rm -rf "$GNUPGHOME" test.txt test.txt.asc
export GNUPGHOME="$PWD/gnupg"
```

**6. The secrets.** Reading from a file keeps the passphrase out of your
shell history:

```sh
gh secret set PACKAGES_GPG_PRIVATE_KEY --env release --repo irsync-dev/irsync < private-subkey.asc
gh secret set PACKAGES_GPG_PASSPHRASE  --env release --repo irsync-dev/irsync < passphrase.txt
gh secret list --env release --repo irsync-dev/irsync
```

In the browser instead (Settings, Environments, `release`), paste the whole
of `private-subkey.asc`, including the
`BEGIN` and `END` lines, and the 40 passphrase characters with nothing
after them. GitHub never shows a secret again, so if you are unsure you
pasted it right, set it again.

**7. Back up, then clean up.** Keep `private-key.asc`, `passphrase.txt` and
`revocation.rev` somewhere safe outside GitHub, such as a password manager
that takes attachments or an encrypted USB stick. Write the fingerprint
(`echo "$FPR"`) next to them: it is how anyone checks that a downloaded
`irsync.asc` is the real key. Without the backup, losing the secret means a
new key, and every user has to import it again.

Once you have checked that you can open the backup, delete the working
folder:

```sh
gpgconf --kill gpg-agent
cd ~
rm -rf ~/irsync-signing-key
unset GNUPGHOME
```

**8. Check it on a real run.** An alpha doesn't sign anything, so the
first real use of the key is the dry run in
[The first release](#the-first-release), step 4. A wrong passphrase
secret fails there. After the first stable release, check that the
published key is yours:

```sh
curl -fsSL https://dist.irsync.org/irsync.asc | gpg --show-keys
```

The fingerprint it shows must match the one you wrote down.

**If the key leaks,** mark it revoked where users fetch it, then rotate to
a new key (below). In a throwaway keyring, import the public key and the
revocation certificate, and export the result:

```sh
gpg --import public-key.asc revocation.rev
gpg --armor --export "$FPR" > irsync.asc
gpg --export "$FPR" > irsync.gpg
```

Commit these two files to the `packages` repository by hand. Anyone who
fetches the key from then on gets it marked revoked, and the next
release replaces both files with the new key. Users who already have the
old key keep trusting it until they import the new one, so tell them
(rotation step 4). **If the key is lost** with no backup, make a new key
and rotate.

## Rotating the signing key

1. Make the new key, with the same user ID, as in
   [Making the signing key](#making-the-signing-key).
2. Put the new key's signing subkey and passphrase into the
   `PACKAGES_GPG_PRIVATE_KEY` and `PACKAGES_GPG_PASSPHRASE` secrets of the
   `release` environment
   ([Supply chain security](supply-chain.md#maintainer-steps), steps 2 and 4).
   If only the subkey leaked, replace the subkey instead and keep the key.
3. Cut a release. It signs the metadata with the new key and
   publishes the new public key as `irsync.asc` and `irsync.gpg`.
4. Tell users to import the new key again. For apt, that means downloading
   `irsync.gpg` again to `/etc/apt/keyrings/`. For dnf, the `.repo` file
   fetches the key from `irsync.asc`; dnf asks to trust the new one.

Old packages stay signed with the old key until they are pruned from the
repo (after 3 newer versions). Until then, users who have not re-imported the
key may see signature errors on those files.

## The user-facing install steps

The README, the book's introduction and the fileset introduction list the
ways to install, and what the install script does and how to uninstall.
Keep the three in step. The apt and dnf commands are in [`dist.html`](../../../site/theme/templates/dist.html)
(the page at `dist.irsync.org`). If you change them there, change them in
the docs too.

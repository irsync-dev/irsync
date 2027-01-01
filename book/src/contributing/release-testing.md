# Testing a release

Every release gets the same checks, in two rounds. The first round runs
on the draft, after the gate and before you publish. Nothing is public
yet, so a problem found here costs only a new gate run. The second round
runs after you publish, on what only exists from then on: the packages,
Homebrew, winget and crates.io. A problem found then needs a new version.

This page is the routine for both rounds. [Releasing](releasing.md) says
how to cut the release itself; the steps below slot into it between
`Draft ready. Sign it:` and `--publish`, and after the distribute run.

The examples use the version `1.2.3`. Use yours, without the `v`.

## What you need

- [gh](https://cli.github.com/), logged in as a maintainer, on every
  machine you test on. Only maintainers can see a draft.
- A Linux machine, a Mac with Apple Silicon and a Windows machine. Test
  on x86_64 and arm64 where you can. A FreeBSD machine helps if the
  release carries a FreeBSD tarball.
- A second machine you can reach with ssh, for a real sync.
- [minisign](https://jedisct1.github.io/minisign/) 2 or newer, to check
  both kinds of signature (`minisign -v` says which version you have).

Use machines you can wipe. The draft is installed without a signature
check, and the packages change the system's package sources.

## Before you publish

Start when the gate prints `Draft ready. Sign it:`. If the release gets
the Intel Mac and FreeBSD tarballs, add them first, as in
[Tier 3 files on a release](releasing.md#tier-3-files-on-a-release), so
you test what you will sign.

### 1. Look at the draft

```sh
gh release view v1.2.3 --json isDraft,isPrerelease,assets --jq '.isDraft, .isPrerelease, .assets[].name'
```

It should be a draft, and a pre-release exactly when the version has
`-alpha` or `-beta` in it. The files are the installers
(`irsync-installer.sh`, `irsync-installer.ps1`), a tarball for each
Linux and Mac target, a zip for each Windows target, a `.sha256` file for
each tarball and zip, `irsync.rb`, `dist-manifest.json`, `sha256.sum`
and `source.tar.gz` with its `.sha256`. There are no `.minisig` or
`.minisig2` files yet. Read the notes on the draft's page, too.

### 2. Install the draft on Linux and macOS

On each machine, install the draft through the real install script (see
[Trying the draft](releasing.md#trying-the-draft) for what the flag does):

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://irsync.org/install.sh | sh -s -- --untrusted-release-testing 1.2.3
```

It prints four `WARNING:` lines, since no signature is checked. Then it
runs `irsync setup` as for users. Anything after the version goes to the
installer, so on the machine that will be the server add
`--daemon=yes`.

Check that:

- `irsync --version` and `fileset --version` print `1.2.3`;
- `man irsync` shows `1.2.3` in its footer, and `man fileset` and
  `man irsync.toml` open;
- `irsync man --html` opens the page in the offline book.

On a Mac, run the install once more in a Rosetta shell. It should say
`this shell runs under Rosetta, so installing the Apple Silicon build`.
The tests only fake this:

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://irsync.org/install.sh | arch -x86_64 sh -s -- --untrusted-release-testing 1.2.3
```

### 3. Install the draft on Windows

In PowerShell, with gh logged in:

```powershell
& ([scriptblock]::Create((irm https://irsync.org/install.ps1))) -UntrustedReleaseTesting 1.2.3
```

Open a new terminal, so it sees the new `PATH`. Check that
`irsync --version` and `fileset --version` print `1.2.3`, and that
`irsync man` shows the manual.

### 4. Install the draft on FreeBSD

Only if the draft has `irsync-x86_64-unknown-freebsd.tar.xz`. No script
installs it, so do what a user would:

```sh
gh release download v1.2.3 --repo irsync-dev/irsync --pattern 'irsync-x86_64-unknown-freebsd.tar.xz*'
sha256 -c "$(cut -d' ' -f1 irsync-x86_64-unknown-freebsd.tar.xz.sha256)" irsync-x86_64-unknown-freebsd.tar.xz
tar -xJf irsync-x86_64-unknown-freebsd.tar.xz
mkdir -p ~/.local/bin
cp irsync-x86_64-unknown-freebsd/irsync irsync-x86_64-unknown-freebsd/fileset ~/.local/bin/
~/.local/bin/irsync --version
```

FreeBSD is Tier 3: the tarball was built, never tested. A failure here
does not stop the release (see
[Building a version on FreeBSD](releasing.md#building-a-version-on-freebsd)).

### 5. Sync between two machines

With the draft on both machines, pair them and copy a tree each way, as in
[Your first sync](../tutorial/first-sync.md). `pair` finds the same
version on the server and installs nothing:

```sh
irsync pair myserver
irsync -av ~/Photos/ myserver:/srv/photos/
irsync -av myserver:/srv/photos/ ~/Photos-copy/
```

Interrupt the first copy with Ctrl-C and run it again: it should resume.
Use a client and a server on different systems where you can, such as a
Mac client and a Linux server.

### 6. Uninstall

Pass `--uninstall` after the version:

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://irsync.org/install.sh | sh -s -- --untrusted-release-testing 1.2.3 --uninstall
```

```powershell
& ([scriptblock]::Create((irm https://irsync.org/install.ps1))) -UntrustedReleaseTesting 1.2.3 -Uninstall
```

The programs and the man pages should be gone, and a daemon that
`irsync setup` set up should be stopped. Leave one machine with no
irsync on it for step 9.

### 7. Sign, then check the signatures

Sign without `--publish`, as in step 5 of
[Cutting a release](releasing.md#cutting-a-release). The release stays a
draft. Every file now has two signatures: `FILE.minisig` (Ed25519) and
`FILE.minisig2` (post-quantum). Download a few files with both and check
each kind the way users will, as in
[Verify a download](../how-to/verify-a-download.md):

```sh
gh release download v1.2.3 --repo irsync-dev/irsync --pattern 'irsync-x86_64-unknown-linux-musl.tar.xz*' --pattern 'irsync-installer.sh*'
# post-quantum: minisign takes the .minisig2 for this key
minisign -Vm irsync-x86_64-unknown-linux-musl.tar.xz -P U0yReumm9aZu5BRF+vrLUJPu/aBsSRrv9s1AwK7jTDD5gBtNyQOXOQG2
minisign -Vm irsync-installer.sh -P U0yReumm9aZu5BRF+vrLUJPu/aBsSRrv9s1AwK7jTDD5gBtNyQOXOQG2
# Ed25519: the .minisig
minisign -Vm irsync-x86_64-unknown-linux-musl.tar.xz -P RWR6ngoFwyY7D9i4MAL2T4n1UkGwrCdSGA/SMowtANaffYWkTZdrAtAZ
minisign -Vm irsync-installer.sh -P RWR6ngoFwyY7D9i4MAL2T4n1UkGwrCdSGA/SMowtANaffYWkTZdrAtAZ
gh attestation verify irsync-x86_64-unknown-linux-musl.tar.xz \
  --repo irsync-dev/irsync \
  --signer-workflow irsync-dev/irsync/.github/workflows/release-gate.yml
```

Each `minisign` should print `Trusted comment: irsync v1.2.3`, with this
version. Then check the post-quantum one with the draft's own irsync, on a
machine that still has it from step 2:

```sh
irsync verify-signature --trusted-comment "irsync v1.2.3" \
  --signature irsync-x86_64-unknown-linux-musl.tar.xz.minisig2 \
  irsync-x86_64-unknown-linux-musl.tar.xz
```

It should exit 0. `sign-release.sh` already checked every signature; this checks
them from a user's side.

Then publish, with `--publish`.

## After you publish

Publishing starts the distribute run. Approve the `release` environment
and wait for the run. Homebrew, apt and dnf have the release a few minutes
after it ends; winget takes a day or two, or months for a package's first
version (see step 11).

### 8. The release and the install script

```sh
gh release view v1.2.3 --json isDraft,isPrerelease,tagName
```

The release is no longer a draft, the tag `v1.2.3` exists, and every file
has its `.minisig` and `.minisig2`. Once the notes step has run, the notes end with
`## What's changed`.

Install with the normal script, with the flag of the release's channel:
none for a stable release, `--beta` for a beta, `--alpha` for an alpha.
Install minisign 2 first, so the script checks the post-quantum signature
(on a Mac it would otherwise check none):

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://irsync.org/install.sh | sh -s -- --beta
```

It should print `good post-quantum signature on irsync-installer.sh
(checked with minisign)`, with the trusted comment `irsync v1.2.3`, and
install `1.2.3`. Run it once more on a Linux machine that has neither
minisign nor irsync: it checks the Ed25519 signature with OpenSSL, prints
`good signature on irsync-installer.sh (checked with openssl)`, and adds
that this release also has a post-quantum signature. A channel below the
release's must not pick it up: after an alpha, the script with `--beta`
still installs the last beta. Until the first stable release, the script
without a flag should say there is no stable release yet. Do the same with
`install.ps1` on Windows (`-Beta`, `-Alpha`).

### 9. irsync pair on a new server

On the machine from step 6 with no irsync, `pair` now finds a published
release and installs it there:

```sh
irsync pair myserver
```

It should report `installed irsync 1.2.3` and `(the server downloaded the
release)`. Sync once more, as in step 5. See
[What gets installed, and from where](../how-to/pair.md#what-gets-installed-and-from-where).

### 10. Homebrew, apt and dnf

Each channel has its own formula and package source. Test the release's
own channel: `irsync` and `stable` for a stable release, `irsync-beta`
and `beta` for a beta, `irsync-alpha` and `alpha` for an alpha.
Remove the install script's copy first, so you test the package's.

On a Mac (or Linux with Homebrew):

```sh
brew install irsync-dev/tap/irsync-beta
irsync --version
man -w irsync fileset irsync.toml
irsync man --html
brew uninstall irsync-beta
```

`man -w` should print a path under Homebrew's `share/man` for each
page.

On Debian or Ubuntu, and on Fedora or RHEL, set up the channel with the
commands on [dist.irsync.org](https://dist.irsync.org). Check the key's
fingerprint as in
[The apt and dnf signing key](../how-to/verify-a-download.md#the-apt-and-dnf-signing-key).
Then install, check `irsync --version` and `man irsync`, and remove it
with `sudo apt remove irsync` or `sudo dnf remove irsync`.

### 11. winget

The distribute run opens a pull request on `microsoft/winget-pkgs` for
each winget package of the release, except a package that still has an
open pull request from an earlier release: the run says so, and leaves
that pull request alone. Watch them: winget's moderators may ask
questions. Test the release here once its own pull request is merged; a
package left out gets this release's version with a later release. On
Windows:

```powershell
winget install irsync.irsync.beta
```

Use `irsync.irsync` for a stable release, `.beta` for a beta and
`.alpha` for an alpha. In a new terminal, check `irsync --version` and
`irsync man`, then `winget uninstall irsync.irsync.beta`.

### 12. crates.io and the site

`cargo info irsync@1.2.3` and `cargo info fileset@1.2.3` should find
the version. Once you promoted the site (step 7 of
[Cutting a release](releasing.md#cutting-a-release)), check that
[irsync.org](https://irsync.org/) shows the version and that its
`/book/` documents it.

## When a check fails

**Before you publish.** Nothing is public, and there is no tag. Remove
what you installed and delete the draft (`gh release delete v1.2.3`). Then
fix the cause on `main`, make a new candidate (`gh workflow run
candidate.yml --ref main`) and release that one with the same version. For a
patch, fix it on `release-X.Y` through a pull request, start a new prerelease
run and start the gate again. Then test the new draft from step 1. See [If a release fails](releasing.md#if-a-release-fails).

**After you publish.** The release, its files and its tag can't change.

- The packages, Homebrew, winget or crates.io did not get it, or the
  notes are missing: that is a failed distribute job. Re-run it, as in
  [If a release fails](releasing.md#if-a-release-fails).
- A package installs, but is wrong (a missing man page, a bad
  `.deb`): the fix goes into the scripts on `main`, and reaches the
  next release.
- irsync itself is wrong: open an issue with `type:bug`, fix it, and
  cut a new version: a patch for a stable release, the next alpha or
  beta for a pre-release. Say what was wrong in that release's notes.

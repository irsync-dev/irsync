# Verify a download

Every irsync release is built by GitHub Actions from a tagged commit. GitHub
signs a record of that build, called an attestation: which file, which
commit, which workflow. You can check any file you downloaded against it.
Doing so shows that the file was built by irsync's own release workflow, and
not swapped somewhere on the way to you.

Every file on a release is also signed with irsync's release keys. The keys
are kept offline, away from GitHub, so a signature is the stronger proof. The
minisign check below is the simplest, and needs no GitHub account.

The attestation checks need the [GitHub CLI](https://cli.github.com/)
(`gh`), logged in with `gh auth login`.

## Check the signature with minisign

Every file has two signatures, of two kinds:

- `FILE.minisig`, made with an Ed25519 key. Every signed release has it,
  and minisign 0.10 and newer can check it.
- `FILE.minisig2`, made with a post-quantum key, meant to stay safe against
  quantum computers. Releases from v0.1.0-beta.13 on have it, and only
  minisign 2 can check it.

Install [minisign](https://jedisct1.github.io/minisign/)
(`apt install minisign`, `dnf install minisign`, `brew install minisign`;
on Windows, its Windows build from the minisign releases page).
`minisign -v` says which version you have. Download the file and its
signature, which has the same name with `.minisig2` or `.minisig` added,
from the [releases page](https://github.com/irsync-dev/irsync/releases).

With minisign 2, check the post-quantum signature:

```sh
minisign -Vm irsync-x86_64-unknown-linux-musl.tar.xz -P U0yReumm9aZu5BRF+vrLUJPu/aBsSRrv9s1AwK7jTDD5gBtNyQOXOQG2
```

Given this key, minisign looks for the `.minisig2` file by itself. With
minisign 0.10 or newer, or for a release older than v0.1.0-beta.13, check
the Ed25519 signature:

```sh
minisign -Vm irsync-x86_64-unknown-linux-musl.tar.xz -P RWR6ngoFwyY7D9i4MAL2T4n1UkGwrCdSGA/SMowtANaffYWkTZdrAtAZ
```

`-P` is one of irsync's public keys, the lines above. They are the same
keys as in the
[README](https://github.com/irsync-dev/irsync#verify-a-download) and in
[`release-keys.pub`](../../../packaging/signing/release-keys.pub) in the repository.
One good signature is enough; there is no need to check both.

A good file prints `Signature and comment signature verified`, and a line
`Trusted comment: irsync vX.Y.Z`. **Check that the trusted comment names the
version you downloaded.** Otherwise someone could give you an older release's
signed files. A failure means: don't use the file, and please
[report it](../../../SECURITY.md).

The same works for every file on the release, the checksum files included.
On Windows, check the zip the same way in PowerShell, for example
`irsync-x86_64-pc-windows-msvc.zip` (`aarch64` on ARM64).
Releases from before signing started have no `.minisig` files; use the
checks below for them.

## Check the signature with irsync

An installed irsync can check a download too, with the release keys built in:

```sh
irsync verify-signature --trusted-comment "irsync vX.Y.Z" irsync-x86_64-unknown-linux-musl.tar.xz
```

The signature file, `.minisig` added to the name, must be next to the file.
An irsync from v0.1.0-beta.13 on checks the post-quantum signature too; name
it with `--signature`:

```sh
irsync verify-signature --trusted-comment "irsync vX.Y.Z" \
  --signature irsync-x86_64-unknown-linux-musl.tar.xz.minisig2 \
  irsync-x86_64-unknown-linux-musl.tar.xz
```

Exit status 0 means a good signature, 1 a bad or missing one. This command is
hidden from `irsync --help`.

## The install script

`install.sh` checks the signature of the installer it downloads, using irsync
(if the installed one has `verify-signature`), minisign, or OpenSSL 1.1.1 or
newer, which most Linux systems have. It stops without
running anything if the check fails. After a good check it says so, with
the signature's trusted comment:

```text
irsync: good post-quantum signature on irsync-installer.sh (checked with minisign), trusted comment: irsync v0.1.0-beta.13
```

For a release from v0.1.0-beta.13 on, it checks the post-quantum signature
when it can: with minisign 2 or an irsync from v0.1.0-beta.13 on, which it
picks first. Then that signature must be there and good; the other one is
not looked at. With an older irsync, minisign 0.x or OpenSSL it checks the
Ed25519 signature, and says that minisign 2 or a newer irsync would check
the post-quantum one.

With none of them it warns; add `--require-signature` to make it fail
instead. A Mac has no such OpenSSL (it ships LibreSSL), so on a first
install there, without minisign, the script warns. If you run `irsync-installer.sh` straight from the release page,
nothing checks its signature. Check it yourself as above.

On Windows, `install.ps1` checks the signature of `irsync-installer.ps1`
the same way, with irsync or minisign, but not with OpenSSL. With
neither it warns `cannot check the installer's signature (install minisign
to check it); relying on HTTPS and checksums`; add `-RequireSignature` to
make it stop instead. The installer then checks the zip against the SHA-256
written into it, and installs nothing when they differ.

## An archive or the installer

Download the file from the
[releases page](https://github.com/irsync-dev/irsync/releases), then:

```sh
gh attestation verify irsync-x86_64-unknown-linux-musl.tar.xz \
  --repo irsync-dev/irsync \
  --signer-workflow irsync-dev/irsync/.github/workflows/release-gate.yml
```

For a release made before the release gate took its files from a
prerelease run (v0.1.0-beta.9 and older), name
`irsync-dev/irsync/.github/workflows/release.yml` instead: that workflow
both built and attested the files then.

`--signer-workflow` matters: without it, a file attested by any workflow in
the repository would pass, including one someone pushed on a branch. A good
file prints `Verification succeeded!` and the commit it was built from. That commit
is the one the release tag points to. The attestation is made before the
tag exists, on the branch `release-X.Y` (on a temporary branch,
`pinned/vX.Y.Z`, for the older releases), so it names that branch and not
the tag. Don't use `--source-ref refs/tags/vX.Y.Z`: it will not match. A
failure means: don't use the file, and please
[report it](../../../SECURITY.md).

The same works for every other file on the release: the other archives,
the Windows zips, `irsync-installer.sh`, `irsync-installer.ps1`,
`irsync.rb` and the checksum files. Releases up to
v0.1.0-beta.2 have attestations for the archives only.

## The Apple signature on a Mac

The Mac binaries are signed with irsync's Developer ID and notarized by
Apple, so Gatekeeper lets them run, even from a tarball downloaded in a
browser. Releases made before the Mac signing started carry only an ad-hoc
signature. To look at the signature of an installed `irsync`:

```sh
codesign --verify --strict --verbose=2 "$(command -v irsync)"
codesign --display --verbose=2 "$(command -v irsync)"
```

The first prints `valid on disk` and `satisfies its Designated
Requirement`. The second shows `Identifier=org.irsync.irsync`, an
`Authority=Developer ID Application:` line with irsync's team, and
`flags=0x10000(runtime)`. `fileset` is the same, with
`Identifier=org.irsync.fileset`. The team is the one in
[`packaging/signing/apple-team-id`](../../../packaging/signing/apple-team-id).
This checks Apple's signature, which says who built the binary. The
minisign signature and the attestation above check the whole download.

## The Windows programs

`irsync.exe` and `fileset.exe` carry no Authenticode signature, Windows'
own signature for programs, so Windows shows no publisher for them. Check
the zip with minisign or its attestation, as above, before you unpack it.

## A `.deb` or `.rpm` package

The packages live in the apt and dnf repository at
[dist.irsync.org](https://dist.irsync.org), not on the GitHub release. apt
and dnf already check every download against the repository's signing key.
To check a package file by hand as well:

```sh
gh attestation verify irsync_1.2.3_amd64.deb \
  --repo irsync-dev/irsync \
  --signer-workflow irsync-dev/irsync/.github/workflows/packages.yml
```

## The apt and dnf signing key

apt and dnf trust whatever key you imported. Check its fingerprint once,
when you add the repository:

```sh
curl --proto '=https' --tlsv1.2 -fsSL https://dist.irsync.org/irsync.asc | gpg --show-keys
```

Compare the 40-character fingerprint it prints with the one in
[SECURITY.md](../../../SECURITY.md#release-signing-keys).
The two must match exactly.

If irsync's signing key ever changes its subkey, apt and dnf need the key
file again: download `irsync.gpg` (apt) or `irsync.asc` (dnf) as when you
added the repository. The fingerprint stays the same.

## Homebrew

The formula in `irsync-dev/tap` pins the SHA-256 of each archive, and
`brew` refuses a download that doesn't match. To check the archive itself,
find it in Homebrew's cache and verify it as above:

```sh
gh attestation verify "$(brew --cache irsync)" \
  --repo irsync-dev/irsync \
  --signer-workflow irsync-dev/irsync/.github/workflows/release-gate.yml
```

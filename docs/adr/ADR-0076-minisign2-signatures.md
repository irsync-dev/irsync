# ADR-0076: Sign releases with minisign 2's post-quantum format too

- **Status:** Accepted
- **Date:** 2026-12-24
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `area:security`, `area:packaging`
- **Issues:** [#767](https://github.com/irsync-dev/irsync/issues/767)
- **Pull requests:** [#1161](https://github.com/irsync-dev/irsync/pull/1161) (this ADR),
  [#1350](https://github.com/irsync-dev/irsync/pull/1350) (the key)
- **Supersedes:** none; it adds to decision 18 of
  [ADR-0031](ADR-0031-release-gate-and-verifiable-files.md)

## Summary

Every file on a release gets a second signature, `FILE.minisig2`, made
with a new post-quantum key, next to the `FILE.minisig` it has today.
From v0.1.0-beta.13 on, a checker that knows the new kind relies on
`FILE.minisig2` alone: it must be there and good, and then
`FILE.minisig` is not needed. Older checkers keep using `FILE.minisig`. The
installers and the book keep the Ed25519 signature working for everyone
who checks with older tools. When to stop making the Ed25519 signatures
is left to a later decision.

## Context

### What minisign 2 changed

minisign 2 (2.0.0 on 2026-12-05, 2.0.1 on 2026-12-08) adds signatures
made with SLH-DSA-SHA2-128s, a signature scheme meant to stay safe against
quantum computers. It is minisign 2's default for new keys. The two kinds
differ:

| | Ed25519 (today) | SLH-DSA (new) |
| --- | --- | --- |
| Signature file | `FILE.minisig`, 275 bytes | `FILE.minisig2`, about 10.5 KB |
| Public key starts with | `RW` | `U0` |
| Checked by | minisign 0.10 and newer, OpenSSL 1.1.1 and newer (by hand), every irsync with `verify-signature` | minisign 2, `minisign-verify` 0.3.2 |

Measured here with minisign 2.0.1: making a key pair of each kind takes
no time worth noting, and signing a 20 MB file with the SLH-DSA key took
0.14 seconds. `minisign -Vm FILE -P KEY` with an SLH-DSA key looks for
`FILE.minisig2` by itself. Checking an SLH-DSA signature against an
Ed25519 key fails with a clear message.

### Where irsync stands

Step 1 of #767 is done ([#776](https://github.com/irsync-dev/irsync/pull/776)):
CI and the maintainer use the minisign 2 program, and
`sign-release.sh` asks it for the Ed25519 kind. Every release is signed
with the one Ed25519 key `0F3B26C3050A9E7A` (decision 18 of
[ADR-0031](ADR-0031-release-gate-and-verifiable-files.md)).

These check that signature:

- **irsync itself**, with the keys in
  `crates/irsync-engine/src/release-keys.pub` built in: `irsync
  verify-signature` (hidden, used by the installers), and the install
  over ssh, which checks `sha256.sum.minisig` before it trusts
  `sha256.sum` ([ADR-0011](ADR-0011-pairing-and-first-use-over-ssh.md)).
  It uses the `minisign-verify` crate. `main` has 0.3.2, which checks
  SLH-DSA signatures too, and so has v0.1.0-beta.12; every release up to
  v0.1.0-beta.11 has 0.3.0, which cannot. No release has the new key
  built in yet.
- **`site/install.sh` and `site/install.ps1`**, with the public key
  written into them. They check the installer's `.minisig` with an
  installed irsync, else minisign, else (`install.sh` only) OpenSSL.
- **People**, following `book/src/how-to/verify-a-download.md`, which
  asks for minisign 0.10 or newer. Many systems still get minisign 0.x
  from their package manager.

### Why now, when nothing is broken

A signature is not like encrypted traffic: nobody can record it today and
break it later to any gain. A forged signature needs a working quantum
computer at the time of the attack. So there is no hurry for the
signatures themselves.

The hurry is for the key. irsync trusts only the keys built into it, and
an installed irsync checks every later release it fetches over ssh. A key
that is to protect those checks one day has to be inside the irsync
people run long before that day. v0.1.0 stable is the first release many
people will install and keep. Putting the new key into it costs little
now; adding it after people rely on irsync means waiting for them all to
upgrade.

## Decision

### 1. A second release key, of the new kind

The maintainer makes an SLH-DSA key pair with minisign 2 (`minisign -G`,
without `-E`), with a password of its own, not the Ed25519 key's, and
keeps it like the first: a
password-protected file on the USB stick, a copy on the second stick, the
password in the password manager. Its public key goes into
`packaging/signing/release-keys.pub` and its copy in
`crates/irsync-engine/src/release-keys.pub`, below the Ed25519 key, and
into `SECURITY.md` and `README.md` next to it.

Two passwords rather than one: someone who learns one password and has
one stick still can't make both signatures, and the install over ssh
needs both.

The Ed25519 key stays as it is and keeps signing.

### 2. Every release file is signed with both keys

`sign-release.sh` signs every file twice: with the Ed25519 key into
`FILE.minisig`, as today, and with the new key into `FILE.minisig2`. Both
carry the trusted comment `irsync vX.Y.Z`. A new `--pq-key PATH` names
the new secret key; without it minisign 2 uses
`~/.minisign/minisign2.key`. minisign asks for each key's password once.

Each step that knows about `.minisig` today learns about `.minisig2` too:
the check of every signature against `release-keys.pub`, the upload, the
check that every file has its signatures, and the digests compared after
publishing. The script refuses to sign when the new key is missing, so a
release never goes out with only one of the two.

### 3. irsync trusts the new key, and requires it where it can

From the next release on, irsync has both keys built in.

- **`irsync verify-signature`** checks the signature file it is given,
  of either kind, against the keys of that kind. Today
  `signature::verify_file` gives up at the first key whose kind differs
  from the signature's (`minisign-verify` reports that as an error, not
  as another key's id); it must skip such keys instead. Its default stays
  `FILE.minisig`. Its help text names `.minisig2`, so a script can tell
  that this irsync checks the new kind.
- **The install over ssh**, for a release from v0.1.0-beta.13 on (the
  first one signed both ways, decision 6), downloads
  `sha256.sum.minisig2` and checks it. A good one is enough. A missing or
  bad one stops the install: there is no falling back to
  `sha256.sum.minisig`. For an older release it checks
  `sha256.sum.minisig`, as today.

### The rule every checker follows

A checker that knows the new kind:

- for a release from v0.1.0-beta.13 on, requires a good `.minisig2` and
  needs nothing else;
- for an older release, requires a good `.minisig`.

A checker that doesn't know the new kind requires a good `.minisig`, as
today.

Not falling back is what makes the new key worth having. If a missing
`.minisig2` sent the checker to `.minisig`, someone who could forge the
Ed25519 signature would simply leave the `.minisig2` out. Requiring
both would close that gap too, but adds nothing against that attacker
once `.minisig2` is required, and costs every checker a second check.

### 4. The installers and the book keep the Ed25519 path

`install.sh` and `install.ps1` keep checking `irsync-installer.*.minisig`
with the Ed25519 key, with irsync, minisign or OpenSSL as today. The new
key is **not** added to their key list: an irsync up to v0.1.0-beta.11
given an SLH-DSA key with `--public-key` stops with a usage error, and
`install.sh` reads that as "could not check" and refuses to install.
v0.1.0-beta.12 reads the key, but gives up when it meets it before the
Ed25519 one.

When the tool they use knows the new kind (an irsync whose
`verify-signature --help` names `.minisig2`, or minisign 2), they follow
the rule above instead: for a release from v0.1.0-beta.13 on they check
`.minisig2` with the new key, and only that. They prefer such a tool:
with an older irsync and minisign 2 both installed, minisign 2 checks.
With only an older irsync, minisign 0.x or OpenSSL they check the
Ed25519 signature and say so.

`verify-a-download.md` shows both checks: `minisign -Vm FILE -P <new
key>` for minisign 2, and the Ed25519 one for minisign 0.10 and newer.

### 5. Tests

- The Rust tests make an SLH-DSA test key pair while they run, next to
  the Ed25519 ones in `crates/irsync/tests/common/signing.rs` (the
  `minisign` crate 0.11 makes both). New tests: a good `.minisig2`; a
  release signed both ways with the `.minisig2` missing, bad, or made by
  the wrong key, which the install over ssh refuses; the same release
  with `.minisig` missing, which it installs; an older release
  with only `.minisig`, which it still installs.
- `site/tools/fixtures/minisign/regen.py` makes `.minisig2` fixtures with
  minisign 2, and `test_install.py` and `test_install_ps1.py` cover the
  installers' new check, including an old irsync that must not be given
  the new key.
- `.github/scripts/tests` cover the second signature in
  `sign-release.sh`: both files made, both uploaded, refusal without the
  new key.

### 6. v0.1.0-beta.13 is the first release signed both ways

The next beta, v0.1.0-beta.13, is the first release with `.minisig2`
files, and the first irsync with the new key built in. The install over
ssh and the installers require the second signature from that version
on, and the version is named in their code.

So the key, its line in both copies of `release-keys.pub`, and the
second signature in `sign-release.sh` are all on `main` before
v0.1.0-beta.13 is built: `sign-release.sh` checks that the keys at the
release's commit are the ones it signs with. The checkers can follow in
the same release or a later one; a release that already has both
signatures loses nothing by being checked for both later.

## Not part of this

- **Stopping the Ed25519 signatures.** Both are made until a later
  decision says otherwise. It would be worth deciding when most irsync
  installs know the new key, when the distributions ship minisign 2, or
  sooner if Ed25519 is found weaker than thought.
- **OpenSSL as a checker of the new kind.** OpenSSL 3.5 has SLH-DSA, but
  few systems have it yet, and checking minisign's format by hand in
  `install.sh` is another thing to get right. The OpenSSL path keeps
  checking the Ed25519 signature only.
- **The GPG key of the apt and dnf repositories,** and the attestations
  GitHub makes. Neither is a minisign signature.

## Considered

- **Switch to the new kind alone, now.** Every irsync released so far,
  minisign 0.x and the OpenSSL path in `install.sh` could no longer check
  a release. People would get warnings or refusals for something that
  protects them only against an attack nobody can make today.
- **Keep Ed25519 alone, switch later.** Cheapest now. But the new key
  would then reach installed irsyncs only after the switch is needed, and
  every irsync installed before it could never check the new signatures.
- **Accept either signature.** Then a forged Ed25519 signature is
  enough, and the new key protects nothing.
- **Require both signatures.** Guards against a bug in minisign's new
  SLH-DSA code, which is weeks old, at the cost of a second check in
  every checker. Not chosen: `.minisig2` alone is what checkers rely on
  once Ed25519 goes, so it is better to rely on it, and find its
  problems, now.

## Consequences

### What gets better

- An irsync that knows the new key installs a new release over ssh only
  with a good post-quantum signature: a working quantum computer does not
  get a forged release past it.
- Checkers that know the new kind already work the way they will after
  Ed25519 is gone; dropping it later changes nothing for them.
- Anyone with minisign 2 can check a download against a post-quantum key.
- When Ed25519 has to go, the key that replaces it is already in the
  irsync people run, and the release scripts already use it.

### What gets worse, or harder

- A second secret key to make, keep and not lose, with its own password
  typed at every release.
- Twice as many signature files on each release page, each new one about
  10.5 KB.
- `install.sh`, `install.ps1` and the install over ssh each get a second
  check, and a rule for which releases need it.
- Until people upgrade, a forged Ed25519 signature still fools older
  irsyncs, minisign 0.x and the OpenSSL path. Nothing on our side changes
  that.

### Risks

- **The new key is lost.** Releases can't be signed both ways until a
  new key is made and built into irsync, and every irsync that knows only
  the lost key refuses those releases over ssh. The two sticks are the
  guard, as for the Ed25519 key.
- **A release goes out with one signature only.** `sign-release.sh`
  refuses to sign without both keys, and its checks after uploading look
  for both files.
- **SLH-DSA in minisign or `minisign-verify` has a bug.** Checkers that
  know the new kind rely on it alone, so a bug that lets a bad signature
  pass would let a forged release through them. Both are small, from the
  same author, and their tests include NIST's test vectors for
  SLH-DSA; a fix
  reaches irsync like any other dependency update.

## Left to the builder

- The order of the work: the key and `release-keys.pub` first, then the
  signing script, then the checkers (decision 6).
- Updates to `book/src/contributing/release-signing-key.md`,
  `releasing.md` ("Signing the release"), `release-testing.md`,
  `explanation/security.md` and `supply-chain.md`.

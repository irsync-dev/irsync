# Security policy

## Report a vulnerability

There are two ways to report a vulnerability. Please do not open a public
GitHub issue for a security problem.

- On GitHub, open the repository's **Security** tab and press **Report a
  vulnerability**. The report stays private between you and the maintainers.
- Or email **security@irsync.org**.

We answer within 7 days.

Say what you found, which irsync version (`irsync --version`) and OS it
affects, and how to reproduce it. We will confirm we got your report and keep
you posted while we work on a fix.

## Supported versions

irsync is beta software. Only the latest commit on `main` gets security
fixes.

## How irsync protects data

How keys, grants and relays work is explained in
[Identity and trust](https://irsync.org/book/explanation/identity-and-trust)
and [Connections](https://irsync.org/book/explanation/connections).

Who can send irsync data, what stops each of them, and what irsync does not
defend against is in the
[Threat model](https://dev.irsync.org/dev/explanation/threat-model).

## How releases are built

Every release is built by GitHub Actions. Publishing the release
creates its tag, and the tag can't be moved or deleted afterwards. Each
archive, installer and package carries a signed
attestation of the commit and workflow that built it, and a published
release can't be changed. To check a download, see
[Verify a download](https://irsync.org/book/how-to/verify-a-download).

Every file on a release is also signed with
[minisign](https://jedisct1.github.io/minisign/). The key that makes those
signatures is kept offline, never on GitHub, and a maintainer signs each
release on their own machine. So someone who takes over the GitHub
organisation or a workflow still can't make a release that passes the
check. The public key:

```text
RWR6ngoFwyY7D9i4MAL2T4n1UkGwrCdSGA/SMowtANaffYWkTZdrAtAZ
```

Check a file with `minisign -Vm FILE -P <key>`, and make sure the trusted
comment reads `irsync vX.Y.Z` for your version. irsync and `install.sh`
check this signature themselves.

The apt and dnf repositories at dist.irsync.org are signed with a different
key, the GPG key `irsync releases <releases@irsync.org>`, with this fingerprint:

```
58A0 F740 B554 8CE7 3D16  1CCD ABDF 7107 434D F0E0
```

The signatures come from a signing subkey of that key. The primary key is
kept offline.

The project's OpenSSF Scorecard result is at
[scorecard.dev](https://scorecard.dev/viewer/?uri=github.com/irsync-dev/irsync).
The low checks we accept are listed in
[Supply chain security](https://dev.irsync.org/dev/contributing/supply-chain).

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

## Release signing keys

Every file on a release is signed with
[minisign](https://jedisct1.github.io/minisign/). The public key, for
`FILE.minisig`:

```text
RWR6ngoFwyY7D9i4MAL2T4n1UkGwrCdSGA/SMowtANaffYWkTZdrAtAZ
```

From v0.1.0-beta.13 on, every file is also signed with a post-quantum key,
for `FILE.minisig2`, which minisign 2 checks:

```text
U0yReumm9aZu5BRF+vrLUJPu/aBsSRrv9s1AwK7jTDD5gBtNyQOXOQG2
```

Check a file with `minisign -Vm FILE -P <key>`, and make sure the trusted
comment reads `irsync vX.Y.Z` for your version. irsync and `install.sh`
check this signature themselves.

The apt and dnf repositories at dist.irsync.org are signed with the GPG key
`irsync releases <releases@irsync.org>`, with this fingerprint:

```
58A0 F740 B554 8CE7 3D16  1CCD ABDF 7107 434D F0E0
```

[Verify a download](https://irsync.org/book/how-to/verify-a-download) shows
every check, step by step.

## More

What irsync protects, how its releases are built and signed, and what it
does not defend against: [Security](https://irsync.org/book/explanation/security)
in the book.

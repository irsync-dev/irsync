# Security

This page is the place to start on irsync's security. It says in short what
irsync protects, how its releases are built and signed, and how to report a
problem, and links to the pages that go into detail.

## What irsync protects

- **Data on the way.** Every connection is encrypted end to end. Nobody
  between the client and the daemon can read or change it, a relay
  included.
- **Who you talk to.** A client reaches the daemon whose key it named, or
  nobody.
- **Who gets in.** A key reaches only the exports it has a grant for, and
  only in the way the grant allows: reading, or reading and writing.
- **Everything outside the sync.** A sync changes files only inside its
  destination directory, whatever the other side sends.

Four pages go into this:

- [Identity and trust](identity-and-trust.md): the keys, why a client
  trusts nothing it has not been given, and the grants.
- [Connections](connections.md): how a client finds the daemon, what a relay
  can and cannot see, and what keeps a connection going.
- [Which outside servers irsync contacts](outside-servers.md): what each can
  see, and how to do without them.
- [Threat model](threat-model.md): who can send irsync data, what stops each
  of them, and what irsync does not defend against.

## How releases are built

Every release is built by GitHub Actions. Publishing the release creates its
tag, and the tag can't be moved or deleted afterwards. Each archive,
installer and package carries a signed attestation of the commit and
workflow that built it, and a published release can't be changed.

Every file on a release is also signed with
[minisign](https://jedisct1.github.io/minisign/), twice: with an Ed25519
key (`FILE.minisig`), and, from v0.1.0-beta.13 on, with a post-quantum key
(`FILE.minisig2`), whose signatures stay safe even against a future quantum
computer. The keys that make those signatures are kept offline, never on
GitHub, and a maintainer signs each release on their own machine. So
someone who takes over the GitHub organisation or a workflow still can't
make a release that passes the check.

irsync, `install.sh` and `install.ps1` check these signatures themselves.
Where they can check the post-quantum one (an irsync from v0.1.0-beta.13
on, or minisign 2), they require it for every release that has one, and
don't fall back to the Ed25519 signature. Older tools check the Ed25519
signature. Why there are two kinds, and for how long, is in
[ADR-0076](https://github.com/irsync-dev/irsync/blob/main/docs/adr/ADR-0076-minisign2-signatures.md).

The apt and dnf repositories at dist.irsync.org are signed with a different
key, a GPG key whose primary key is also kept offline.

- [Verify a download](../how-to/verify-a-download.md) shows how to check a
  file you downloaded, and where to find both keys.
- [Supply chain security](../contributing/supply-chain.md) says how the
  build is guarded, from pinned tools to the release gate, and which of the
  [OpenSSF Scorecard](https://scorecard.dev/viewer/?uri=github.com/irsync-dev/irsync)
  checks we accept as low.
- [The release signing key](../contributing/release-signing-key.md) says
  how the minisign keys are made and kept.

## Report a problem

Do not open a public issue for a security problem. Use the **Report a
vulnerability** button on the repository's Security tab, or email
[security@irsync.org](mailto:security@irsync.org). The
[security policy](../../../SECURITY.md) says what to include and which
versions get fixes.

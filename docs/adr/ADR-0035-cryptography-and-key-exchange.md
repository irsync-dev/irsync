# ADR-0035: Use aws-lc-rs and ssh-key 0.7, and offer a hybrid post-quantum key exchange first

- **Status:** Accepted
- **Date:** 2026-11-20
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-engine`, `irsync-daemon`, `irsync-client`, `irsync-cli`, `irsync-telemetry-sinks`, `area:security`, `area:network`, `area:perf`, `dependencies`
- **Issues:** [#154](https://github.com/irsync-dev/irsync/issues/154), [#211](https://github.com/irsync-dev/irsync/issues/211), [#219](https://github.com/irsync-dev/irsync/issues/219), [#240](https://github.com/irsync-dev/irsync/issues/240), [#241](https://github.com/irsync-dev/irsync/issues/241), [#254](https://github.com/irsync-dev/irsync/issues/254), [#255](https://github.com/irsync-dev/irsync/issues/255), [#434](https://github.com/irsync-dev/irsync/issues/434), [#441](https://github.com/irsync-dev/irsync/issues/441), [#442](https://github.com/irsync-dev/irsync/issues/442), [#506](https://github.com/irsync-dev/irsync/issues/506), [#539](https://github.com/irsync-dev/irsync/issues/539), [#576](https://github.com/irsync-dev/irsync/issues/576), [#918](https://github.com/irsync-dev/irsync/issues/918), [#933](https://github.com/irsync-dev/irsync/issues/933), [#993](https://github.com/irsync-dev/irsync/issues/993)
- **Pull requests:** [#172](https://github.com/irsync-dev/irsync/pull/172), [#239](https://github.com/irsync-dev/irsync/pull/239), [#244](https://github.com/irsync-dev/irsync/pull/244), [#248](https://github.com/irsync-dev/irsync/pull/248), [#257](https://github.com/irsync-dev/irsync/pull/257), [#285](https://github.com/irsync-dev/irsync/pull/285), [#435](https://github.com/irsync-dev/irsync/pull/435), [#562](https://github.com/irsync-dev/irsync/pull/562), [#577](https://github.com/irsync-dev/irsync/pull/577), [#903](https://github.com/irsync-dev/irsync/pull/903)
- **Supersedes:** none

This record was written after the fact. It is built from two entries of the
project's supply-chain decision log (`docs/SUPPLY_CHAIN_DECISIONS.md`,
decisions 24 and 25) and from the design spec for the post-quantum key
exchange
(`docs/superpowers/specs/2026-11-22-post-quantum-key-exchange-design.md`).
Those files no longer exist. It covers irsync's cryptography crates (the TLS
crypto library and the crate that reads and writes identity keys), the hybrid
post-quantum key exchange, and the settings `pq_key_exchange` and `ciphers`.

## Summary

irsync reads and writes its identity keys with `ssh-key` 0.7, and runs all its
TLS on aws-lc-rs in place of ring. Every endpoint offers the hybrid key
exchange `X25519MLKEM768` first, so a recording of a connection between two
current irsyncs stays safe from a future quantum computer. A side that sets
`pq_key_exchange = "require"` refuses any connection that did not get the
hybrid; the default, `prefer`, still lets an older peer connect. A machine
whose CPU has no AES instructions uses ChaCha20-Poly1305 instead of AES.

## Context

Three things came up within four days in November 2026.

**The key crate carried known-weak code in the lock file.** irsync keeps its
identities as Ed25519 keys in the OpenSSH format
([ADR-0002](ADR-0002-peer-identity-and-grants.md)), read and written by the
`ssh-key` crate. `ssh-key` 0.6 lists the old `rsa` and `crypto-bigint` crates
as optional parts. irsync never builds them, but they sat in `Cargo.lock` with
open advisories (RUSTSEC-2023-0071, RUSTSEC-2026-0387), next to a second,
older copy of the curve crates that iroh already brings.
[#154](https://github.com/irsync-dev/irsync/issues/154) collected such
advisories for crates that are locked but never built.

**A recorded connection could be decrypted later.** Someone who records an
irsync connection today could decrypt it once a large enough quantum computer
exists. The key exchange irsync used then, X25519, does not hold against that.
The threat model promised that nobody between the client and the daemon can
read the data, and said nothing about this case
([#219](https://github.com/irsync-dev/irsync/issues/219)).

**The fix needed another crypto library.** iroh 1.5 lets the caller pass a
rustls crypto provider (`Endpoint::builder(..).crypto_provider(..)`). A
provider whose key exchange list starts with `X25519MLKEM768` gives the
hybrid: it stays safe as long as either X25519 or ML-KEM holds. ML-KEM needs
iroh's `tls-aws-lc-rs` feature. ring, which irsync used until then, has no
ML-KEM.

Constraints that are not ours to change:

- iroh uses the same crypto provider for its TLS to relays and lookup servers.
  n0's relays and lookup servers did not support the hybrid at the time. (By
  December 2026 they did; see decision 8.)
- The hybrid key share is about 1.2 KB, so the first handshake message no
  longer fits in one QUIC datagram.
- Identity keys are Ed25519, and a new key type would have to come from iroh,
  not from irsync.
- Every irsync up to 0.1.0-beta.6 is built on ring and cannot do the hybrid.

### Requirements

- Must: no crate with an open advisory in `Cargo.lock` because of the key
  crate, and one copy of the curve crates.
- Must: identity keys stay in the OpenSSH format, readable by older irsync
  versions and by `ssh-keygen`.
- Must: two current irsyncs negotiate a key exchange that holds against a
  quantum computer.
- Must: an older irsync, n0's relays and the lookup servers keep working by
  default.
- Must: a user can turn the best effort into a guarantee, and the refused side
  is told why.
- Must: a key without a grant learns nothing new from a daemon.
- Should: one crypto library in the build, not two.
- Should: the negotiated group is visible in the output and the logs.

### Out of scope

- **Identity stays Ed25519.** A future quantum attacker could forge a daemon
  or client key. That matters only once such a machine exists, and needs a new
  key type in iroh. The keys and grants themselves are in
  [ADR-0002](ADR-0002-peer-identity-and-grants.md).
- **Who talks to whom** is as visible as before.
- Release signatures and fileset manifests are a separate matter; release
  signing is in [ADR-0031](ADR-0031-release-gate-and-verifiable-files.md).
- The rules that admit a dependency (`cargo deny`, the ban on a second version
  of a crate, pinned tools) are in
  [ADR-0030](ADR-0030-dependencies-and-pinned-tools.md). This record keeps
  only the two cryptography choices.
- Relays and lookups as such are in
  [ADR-0009](ADR-0009-discovery-relays-and-isolated-networks.md); the choice
  between BBR and Cubic is in
  [ADR-0024](ADR-0024-performance-and-durability-defaults.md); the TLS key log
  (`SSLKEYLOGFILE`) is in [ADR-0028](ADR-0028-protocol-capture-and-pbwalk.md).

## Options considered

### The key crate (2026-11-20)

The log named two: stay on `ssh-key` 0.6, or move to 0.7 while it was still a
release candidate.

- **`ssh-key` 0.6.** Good: a stable release. Bad: `rsa` and `crypto-bigint`
  with open advisories in the lock file, and a second copy of the curve
  crates.
- **`ssh-key` 0.7.** Good: uses the fixed versions and shares iroh's copy of
  the curve crates; fewer crates. Bad: a young major release, at first only a
  release candidate, of the crate that reads and writes identity keys.

The log recorded no other option.
[#154](https://github.com/irsync-dev/irsync/issues/154) named two for the
case that no newer `ssh-key` dropped the old crates:

- **List the advisories in an `osv-scanner.toml`**, each with its reason, so
  the OpenSSF Scorecard stops counting them and a new advisory still shows
  up. The crates would stay in the lock file.
- **Leave the Scorecard's score as it is** and keep the reason in the book.

Neither was needed, because 0.7 dropped the old crates.

### Post-quantum key exchange (2026-11-22)

The four options of [#219](https://github.com/irsync-dev/irsync/issues/219):

#### Option 1: Do nothing, document it

Add a line to the threat model.

- **Good:** no work, no new dependency.
- **Bad:** no protection.

#### Option 2: Prefer the hybrid, always on

Switch to aws-lc-rs and put `X25519MLKEM768` first. An older irsync still
connects, with the classical key exchange.

- **Good:** two current irsyncs are protected without any setting.
- **Bad:** costs the same as option 3 and gives no guarantee: a peer can
  simply not offer the hybrid.

#### Option 3: Option 2 plus a "require" setting

A daemon or client setting that refuses a connection without the hybrid.

- **Good:** a guarantee for whoever asks for it; older peers and n0's servers
  keep working by default.
- **Bad:** one more setting, and a new way for a connection to be refused.

#### Option 4: Hybrid only

Offer nothing but the hybrid.

- **Good:** simplest to reason about.
- **Bad:** breaks older peers. It also breaks n0's relays and lookup servers,
  which do not support the hybrid yet, because iroh uses the same crypto
  provider for them.

The issue's starting guess was option 2 first, and option 3 once the
negotiated group could be read. The measurements showed that it can be read,
so option 3 was chosen at once.

### The crypto library (2026-11-22)

- **Keep ring.** It has no ML-KEM, so no hybrid.
- **ring and aws-lc-rs side by side.**
  [#219](https://github.com/irsync-dev/irsync/issues/219) asked whether to
  carry both, since OpenTelemetry's exporter installed ring too. The
  measurements showed it is not needed: `opentelemetry-otlp` has a
  `tls-aws-lc` feature.
- **aws-lc-rs everywhere.** One library, and the one rustls itself defaults
  to. More C code than ring has.

### How "require" is enforced (2026-11-23)

- **A shorter offer:** the requiring side offers only the hybrid, and the
  handshake fails otherwise. This breaks relay and lookup TLS, which share the
  provider. The refused side gets no reason: a requiring daemon fails a
  classical client's handshake at once, and a requiring client hangs against a
  classical-only daemon until it times out
  ([#241](https://github.com/irsync-dev/irsync/issues/241) names this as one
  reason for the check).
- **A check after the handshake:** both sides keep offering the classical
  groups, and the requiring side looks at the negotiated group before any
  irsync message. Chosen; the reasons are under Decision.

## Decision

### 1. `ssh-key` 0.7, not 0.6 (2026-11-20)

This was decision 24 in `SUPPLY_CHAIN_DECISIONS.md`.

We use `ssh-key` 0.7. Why: fewer crates, and no known-weak code in the lock
file. Keys stay in the OpenSSH format, with the same cipher and key
derivation. [#172](https://github.com/irsync-dev/irsync/pull/172) made the
move, as part of [#154](https://github.com/irsync-dev/irsync/issues/154):
`rsa` and `crypto-bigint` left both lock files, and the main one had 19 crates
fewer.

Cost if wrong, as recorded: a young major release can carry a bug in how
identity keys are read and written.

We took release candidates, pinned exactly (`=0.7.0-rc.12`), from 2026-11-20.
[#211](https://github.com/irsync-dev/irsync/issues/211) tracked the final
release. 0.7.0 came out on 2026-12-05, and since
[#562](https://github.com/irsync-dev/irsync/pull/562) (merged 2026-12-09) it
is an ordinary `"0.7"` requirement in `Cargo.toml`. `Cargo.lock` holds 0.7.0
today.

### 2. Prefer the hybrid, plus a "require" setting (2026-11-22)

We chose option 3 of [#219](https://github.com/irsync-dev/irsync/issues/219),
recorded with [#239](https://github.com/irsync-dev/irsync/pull/239):

- irsync offers `X25519MLKEM768` first. A peer that does not know it, such as
  an older irsync, still connects, with X25519. (Since decision 7, with P-384.)
- A daemon or a client can be set to refuse a connection that did not
  negotiate the hybrid. Without the setting the hybrid is a best effort.

"Do nothing" gives no protection. "Prefer only" costs the same and gives no
guarantee. "Hybrid only" breaks older peers and n0's relays and lookup
servers.

The work was split in two steps: step 1, the hybrid offered first
([#240](https://github.com/irsync-dev/irsync/issues/240)), and step 2, the
setting ([#241](https://github.com/irsync-dev/irsync/issues/241)).

### 3. aws-lc-rs in place of ring (2026-11-22)

This was decision 25 in `SUPPLY_CHAIN_DECISIONS.md`, carried out with
[#240](https://github.com/irsync-dev/irsync/issues/240) in
[#244](https://github.com/irsync-dev/irsync/pull/244).

aws-lc-rs is the TLS crypto library for everything: iroh, noq, rustls and the
OTLP exporter. Why: the hybrid needs ML-KEM and ring has none; and one crypto
library, not two, the one rustls itself defaults to.

Six crates came in: `aws-lc-rs`, `aws-lc-sys` (AWS's fork of BoringSSL, C and
assembly, compiled from source by `cc`; no cmake or nasm is needed), and the
build helpers `cmake`, `dunce`, `fs_extra` and `jobserver`.

Cost if wrong, as recorded: more C code than ring has; the binary is about 4%
larger and a CPU-bound transfer about 5% slower on x86_64. Going back is a
change of features in `Cargo.toml`, and loses the hybrid.

The key exchange list is set by irsync itself, in this order:
`X25519MLKEM768`, `X25519`, `SECP256R1`, `SECP384R1` (decision 7 moved
`SECP384R1` to second place). rustls puts the hybrid
first only when it is built with `prefer-post-quantum`, so irsync does not
rely on rustls's order. The list lives in `crypto_provider` in
`crates/irsync-engine/src/net/endpoint.rs`.

The negotiated group is shown: at info level in the logs (`handshake done` on
the client, `connection accepted` on the daemon, each with a `key_exchange`
field), and in the client's `-vv` summary after `direct` or `relay`.

**What is true now.** The source said that ring "leaves the build completely".
That still holds for everything that ships: no normal or build dependency of
the workspace reaches ring. ring 0.17 is in `Cargo.lock` again, but only
through a dev-dependency: iroh's `test-utils` feature brings iroh's own relay
server for `crates/irsync/tests/relay_guard.rs`. That server and its
certificate crates (`rcgen`, `tokio-rustls-acme`, `x509-parser`,
`rustls-webpki`, `tokio-websockets`) use ring, and they turn on the ring
feature of rustls and noq-proto. So a test build holds both crypto libraries;
a shipped build holds aws-lc-rs alone. `deny.toml` says so next to the
exceptions it needs.

Since iroh 1.7.0 (2026-12-10), aws-lc-rs is no longer the only way to the
hybrid: iroh's feature `tls-ring-ml-kem` keeps ring and takes ML-KEM from the
`ml-kem` crate. irsync stays on aws-lc-rs. The `ml-kem` crate says that it has
never been independently audited, bulk speed is the same with both libraries on
the machine where they could differ most, and the one cost found there, a slower
start, has a build switch (see the measurements of
[#442](https://github.com/irsync-dev/irsync/issues/442)).

### 4. `pq_key_exchange`: a check after the handshake (2026-11-23)

The design of step 2 was approved by the maintainer on 2026-11-23 and carried
out with [#241](https://github.com/irsync-dev/irsync/issues/241) in
[#248](https://github.com/irsync-dev/irsync/pull/248).

**The name.** The setting is `pq_key_exchange`, with the values `prefer` and
`require`. It was first proposed as `key_exchange`; the longer name says what
it is about.

**A check, not a shorter offer.** Both sides keep offering the classical
groups. The side that requires the hybrid looks at the negotiated group before
it sends or reads any irsync message. This

- keeps relay and lookup TLS working, which share the provider and cannot do
  the hybrid yet (n0's can now; see decision 8),
- lets the refusing side say why, instead of a failed handshake,
- and is as safe as a shorter offer: nothing is sent before the check, and TLS
  1.3 signs the whole handshake, so nobody on the path can remove the hybrid
  from the offer without breaking the handshake.

**Where it lives.**

- Daemon: `[daemon] pq_key_exchange`, for the whole daemon. The key exchange
  happens once per connection, before any path is named, and one rule is
  easier to reason about than a mix. The daemon reads the setting at every
  connection, so a reload applies it
  ([ADR-0022](ADR-0022-daemon-reload-and-no-root.md)).
- Client: the flag `--pq-key-exchange`, else the server's entry, else the
  client-wide table. When this was decided the tables were `[client]` and the
  host entry. Today they are `[defaults]` and `[servers.NAME]`
  ([ADR-0003](ADR-0003-zero-config-single-config-file.md)).
- The default is `prefer` on both sides, "for now". `require` as the default
  would lock out every irsync up to 0.1.0-beta.6.

**The error.**

- The daemon checks the grant first, as before, so a stranger still learns
  nothing. A granted client without the hybrid gets the connection closed,
  before any `Hello` is read, with a reason that the client prints: "this
  daemon requires post-quantum key exchange; upgrade irsync on the client"
  (`PQ_REQUIRED_CLOSE` in `crates/irsync-engine/src/net/endpoint.rs`).
- The close uses the code for a rejected connection (2). Every client, older
  ones too, takes it as final and prints the reason. Another code would make
  an older client redial for its whole reconnect window
  ([ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md)).
- A client that requires the hybrid and did not get it closes the connection
  and says the same about the daemon, with the group it got and the hint to
  upgrade the daemon or to use `--pq-key-exchange prefer`
  (`check_pq_key_exchange` in
  `crates/irsync-engine/src/session/reconnect.rs`). The refusal is final and
  is not redialled. The exit code is that of other connection errors.
- The client's check runs before the first message of a sync and of the
  one-shot exchanges, such as an export listing.

**Left for later: a finer setting on the daemon.** A setting per export or per
grant can be added without changing this one. The daemon knows the negotiated
group for the whole connection and learns the export from `Hello`, so it would
refuse there, with an error message instead of a closed connection. `[daemon]
pq_key_exchange = "require"` would stay the stricter rule that needs no
`Hello`.

### 5. Two gaps closed (2026-11-24)

[#255](https://github.com/irsync-dev/irsync/issues/255), in
[#285](https://github.com/irsync-dev/irsync/pull/285):

- `irsync server add` takes `--pq-key-exchange prefer|require`, so the
  per-server setting no longer needs a second `irsync config set`. (The issue
  says `host add`; the command was renamed in between.) A `--congestion` flag
  was considered there and left out, because no command has one.
- Tests for a resumed connection, which the first version lacked.

### 6. ChaCha20-Poly1305 on CPUs without AES instructions (2026-12-20)

[#933](https://github.com/irsync-dev/irsync/issues/933). rustls puts
AES-256-GCM first on every CPU. Without AES instructions that halves the speed
(see the measurements). The maintainer chose the setting and that
`irsync setup` fills it in.

**The client orders its list by its CPU.** With AES instructions: AES-256-GCM,
ChaCha20-Poly1305, AES-128-GCM. Without: ChaCha20-Poly1305 first. All three
stay on offer. `has_aes_instructions` in `irsync-platform` asks the CPU.

**The daemon has a setting.** A rustls server follows the client's order, so a
slow daemon would get AES from a fast client. rustls can let the server decide
(`ignore_client_order`), but iroh 1.7 does not expose that. So `[daemon]
ciphers = "chacha20"` takes AES-256-GCM off the daemon's list, and the fast
client's second choice, ChaCha20, wins. The default is `all`.

**`irsync setup` sets it** when it sets up a daemon on a CPU without AES
instructions and the file has no `ciphers` yet. A value in the file is the
admin's and stays. We chose a setting over a silent rule so that the admin can
see it and change it.

**AES-128-GCM stays on the list.** QUIC encrypts the first packets of every
connection with it, and noq takes it from the same list. So `chacha20` is not
strictly "ChaCha20 only": a client that lists AES-128 before ChaCha20, as
every irsync before this change does, gets AES-128 from such a daemon.

**Security.**

- Both ciphers are standard in TLS 1.3, have 256-bit keys and no known
  practical attack. AES-128, which only an older client gets, is secure too,
  with a smaller margin against a quantum computer.
- Nobody on the path can force another cipher: TLS signs the whole handshake.
- ChaCha20 runs in constant time by design, which AES without instructions
  reaches only with care.
- The list is readable on the path. ChaCha20 first hints that the client has a
  small CPU. We accept that.
- noq enforces the limits of RFC 9001 per key, with rustls's numbers: for
  ChaCha20 at most 2^36 packets that fail the check, and no limit on packets
  sent; for AES-GCM 2^52 and 2^23, after which it changes the key.

### 7. P-384 before X25519 (2026-12-20)

[#993](https://github.com/irsync-dev/irsync/issues/993). From 0.23.49, a rustls server no longer follows the client's order of key
exchange groups. It takes the most secure one the client offers, by its own
ranking: post-quantum groups, then P-384, then X25519 and P-256. A connection
without the hybrid would get P-384 whatever our list said.

**The list is now** `X25519MLKEM768`, `SECP384R1`, `X25519`, `SECP256R1`. This
is also rustls's own default choice for the first message. The hybrid stays
first, so two current irsyncs still agree on it.

**Why the order still matters.** A client sends key shares for the hybrid and
for the first classical group on its list. With X25519 there, a peer without
the hybrid that runs the new rustls asks for P-384 in a second message, which
costs a round trip. With P-384 there, it does not.

**What it costs.** The X25519 share came free with the hybrid. A P-384 share is
a key of its own, so every connect takes a little more CPU, also between two
current irsyncs (see the measurements). A peer without the hybrid that lists
X25519 first pays the extra round trip when it dials us. Our list cannot change
that. Keeping X25519 first would save the CPU time, and cost the round trip on
each fallback. Staying on rustls 0.23.48 would mean no more fixes.

### 8. `require` stays a check after the handshake (2026-12-24)

[#918](https://github.com/irsync-dev/irsync/issues/918). n0's public
relays and lookup server now support the hybrid. On 2026-12-19 and again on
2026-12-24, `use1-1`, `usw1-1`, `euc1-1` and `aps1-1.relay.n0.iroh.link` and
`dns.iroh.link` all negotiated `X25519MLKEM768`:

```sh
openssl s_client -connect HOST:443 -tls1_3 -groups X25519MLKEM768:X25519
```

So the main reason against a shorter offer, where the requiring side offers
nothing but the hybrid, is gone for n0's servers. We keep the check from
decision 4 all the same:

- A relay or lookup server that someone runs themselves may be on an older
  version without the hybrid. A shorter offer would cut it off, because iroh
  uses the same crypto provider for it.
- The check tells the refused side why. A shorter offer gives a failed
  handshake or a timeout.
- A shorter offer is no safer: nothing is sent before the check, and TLS signs
  the whole handshake.

## Consequences

### What gets better

- A machine without AES instructions syncs about twice as fast, as the client
  always, as the daemon with `ciphers = "chacha20"`.

- A recording of a connection between two current irsyncs stays safe as long
  as X25519 or ML-KEM holds. With `require`, a user can rely on it instead of
  reading `-vv`.
- An older irsync, the relays and the lookup servers keep working.
- One crypto library in every shipped binary.
- No crate with an open advisory in the lock file on account of the key crate,
  and one copy of the curve crates.

### What gets worse, or harder

- More C code in the build than with ring, and six more crates.
- The release binary grew from 18.5 MB to 19.2 MB (+4%), and a CPU-bound
  transfer on x86_64 Linux is about 5% slower. On Apple silicon there is no
  difference (see the measurements).
- The first handshake flight needs two datagrams, not one. With `congestion =
  "cubic"` that cost up to about 26 ms per connection until noq 1.7
  ([#434](https://github.com/irsync-dev/irsync/issues/434)).
- Since decision 7, each connect also makes a P-384 key: about 0.6 ms more on a
  fast x86_64 machine. A slow CPU will take longer; that was not measured.
- With `prefer`, a peer without the hybrid gets P-384 alone, without a
  warning. Only `-vv` and the logs show it.

### Risks

- **A bug in a young `ssh-key` release** in how identity keys are read and
  written. Reduced by a hand check on 2026-11-20 (see below) and by the
  identity tests. The hand check was not repeated for the final 0.7.0
  ([#562](https://github.com/irsync-dev/irsync/pull/562)); the tests pass.
- **Lost handshake datagrams.** Two datagrams give more chances for a loss on
  a poor link, and each loss costs a timeout. Measured: the hybrid is delayed
  about twice as often, but mostly for a shorter time, so on average it is not
  clearly slower ([#441](https://github.com/irsync-dev/irsync/issues/441)).
- **aws-lc's start-up randomness.** aws-lc gathers its first randomness by
  timing the CPU. That slows every start, by about 0.14 s on a Raspberry Pi 4
  ([#442](https://github.com/irsync-dev/irsync/issues/442)). On some ARM
  boards and virtual machines the check of that randomness fails, and aws-lc
  ends the program (aws/aws-lc#3865). It did not happen on the Pi.
- **A lost close reason.** Under load, noq can let a stateless reset replace
  the daemon's close reason, so a refused client may see a reset and not the
  message (n0-computer/noq#919;
  [#506](https://github.com/irsync-dev/irsync/issues/506),
  [#576](https://github.com/irsync-dev/irsync/issues/576)).

### Open points

- [#539](https://github.com/irsync-dev/irsync/issues/539) collects what was
  measured and tuned.
- aws-lc's slower start, and the aborts reported upstream: whether to build
  with `AWS_LC_SYS_NO_JITTER_ENTROPY=1`.
- iroh does not expose rustls's `ignore_client_order`. With it, a slow daemon
  could keep AES-256 on its list and still choose ChaCha20 (decision 6).
- [#576](https://github.com/irsync-dev/irsync/issues/576): make the tests
  require the daemon's close reason again once irsync is on a noq release with
  noq#924.
- A `pq_key_exchange` setting per export or per grant: left for later, no
  issue.
- `require` as the default: not now; `prefer` was chosen "for now".
- One thing seen and not followed up: a client that offers *only* the hybrid
  hangs against a classical-only server until it times out, while the reverse
  fails at once with `NoKxGroupsInCommon`. The spec said the design does not
  depend on it; [#241](https://github.com/irsync-dev/irsync/issues/241) counts
  it as one more reason for the check after the handshake. With the check,
  irsync never makes such an offer.

## Impact

- **Users:** every connection offers the hybrid first, from v0.1.0-beta.7.
  New: `pq_key_exchange` in `[defaults]`, `[servers.NAME]` and `[daemon]`, the
  flag `--pq-key-exchange`, also on `irsync server add`. With `require`, a
  connection without the hybrid is refused where it worked before. `-vv` shows
  the group a connection got.
  New since [#933](https://github.com/irsync-dev/irsync/issues/933): `ciphers`
  in `[daemon]`, which `irsync setup` may write.
- **Wire protocol:** no change to the irsync messages. The TLS handshake
  offers one more group. An older client and a newer daemon still talk, with
  P-384 (X25519 before decision 7), unless one side requires the hybrid.
- **Stored state:** identity key files keep the OpenSSH format. Keys written
  by either `ssh-key` version are read by the other. `irsync.toml` gains the
  optional `pq_key_exchange` keys and `[daemon] ciphers`.
- **Security:** recorded traffic between two current irsyncs is covered by the
  threat model's "data on the way"; with `require` it is a guarantee. Identity
  is still Ed25519, which a quantum computer could forge; that stays under
  "what is left". A daemon tells only a client with a grant that it requires
  the hybrid.
- **Platforms:** aws-lc-rs builds for x86_64 Linux (glibc and musl), macOS,
  aarch64 Linux and FreeBSD 14. On x86_64 Linux it was checked that a C
  compiler is enough (no cmake, no nasm). On Windows it is built and tested by
  the `windows` CI job like the rest of the workspace.
- **Dependencies:** `aws-lc-rs`, `aws-lc-sys`, `cmake`, `dunce`, `fs_extra`,
  `jobserver` came in; `rsa`, `crypto-bigint` and the second copy of the curve
  crates went out. `cargo deny --locked check` passed unchanged after the
  switch to aws-lc-rs. ring stays in the lock file for one dev-dependency
  only.
- **Performance:** see the measurements below.
- **Documentation:** `book/src/explanation/threat-model.md`,
  `book/src/explanation/networking.md` (the key exchange),
  `book/src/reference/configuration.md` ("Post-quantum key exchange"),
  `book/src/reference/command-line.md`, `book/src/reference/management.md`,
  and the v0.1.0-beta.7 section of `CHANGELOG.md`.

## Implementation

Done. The steps, in order:

1. [#172](https://github.com/irsync-dev/irsync/pull/172) (2026-11-20):
   `ssh-key` `=0.7.0-rc.12`. The random source for making and encrypting a key
   now comes from `getrandom`, the same system source as before; a key's
   comment is bytes in the crate's interface and irsync reads it as text.
2. [#239](https://github.com/irsync-dev/irsync/pull/239) (2026-11-22): the
   decision on [#219](https://github.com/irsync-dev/irsync/issues/219), and
   the threat model lines.
3. [#244](https://github.com/irsync-dev/irsync/pull/244) (2026-11-22):
   aws-lc-rs and the hybrid first
   ([#240](https://github.com/irsync-dev/irsync/issues/240)). `Cargo.toml`
   takes iroh without its default features (they bring `tls-ring`) and with
   `tls-aws-lc-rs`; noq-proto, rustls and `opentelemetry-otlp` take their
   aws-lc features. The OTLP exporter installs the aws-lc-rs provider in
   `crates/irsync-telemetry-sinks/src/otel.rs`.
4. [#248](https://github.com/irsync-dev/irsync/pull/248) (2026-11-23):
   `pq_key_exchange`
   ([#241](https://github.com/irsync-dev/irsync/issues/241)). The daemon's
   check is in `handle` in `crates/irsync-daemon/src/daemon.rs`; the setting
   is `PqKeyExchange` in `crates/irsync-engine/src/config/settings.rs`.
5. [#257](https://github.com/irsync-dev/irsync/pull/257) (2026-11-23): the
   design record brought up to date.
6. [#285](https://github.com/irsync-dev/irsync/pull/285) (2026-11-24): the
   `server add` flag and the resume tests
   ([#255](https://github.com/irsync-dev/irsync/issues/255)).
7. [#435](https://github.com/irsync-dev/irsync/pull/435) (2026-12-01):
   measurements on real links and on Apple silicon, and the probe
   `crates/irsync/examples/kx_probe.rs`
   ([#254](https://github.com/irsync-dev/irsync/issues/254)).
8. [#562](https://github.com/irsync-dev/irsync/pull/562) (2026-12-09):
   `ssh-key` `"0.7"`
   ([#211](https://github.com/irsync-dev/irsync/issues/211)).
9. [#577](https://github.com/irsync-dev/irsync/pull/577) (2026-12-09): the
   tests accept a reset where the close reason can be lost
   ([#506](https://github.com/irsync-dev/irsync/issues/506)).
10. [#933](https://github.com/irsync-dev/irsync/issues/933) (2026-12-20): the
    order of the ciphers, in `crypto_provider_for` in
    `crates/irsync-engine/src/net/endpoint.rs`; the setting `Ciphers` in
    `crates/irsync-engine/src/config/settings.rs`; `prefer_chacha20` in
    `crates/irsync-cli/src/program/setup.rs`.
11. [#993](https://github.com/irsync-dev/irsync/issues/993) (2026-12-20):
    rustls 0.23.49, and P-384 before X25519 in `crypto_provider_for`.

No migration was needed. Both steps went straight in, with `prefer` as the
default.

### How we know it works

**Keys.** Checked by hand on 2026-11-20: irsync 0.1.0-beta.3 and `ssh-keygen`
read keys the new build writes, and the new build reads theirs, plain and
encrypted. A review that read both versions of the crate found the same key
generation (32 bytes from the system), the same encryption (AES-256-CTR with
bcrypt-pbkdf, 16 rounds), the same error for a wrong passphrase, and the same
parsing of public key lines
([#172](https://github.com/irsync-dev/irsync/pull/172)). The identity tests
are in `crates/irsync/tests/identity.rs`.

**Measured for the decision** on 2026-11-22, on x86_64 Linux, with iroh 1.5.0
(commit 970c569), iroh's `tls-aws-lc-rs` feature in place of `tls-ring`, and
the hybrid first in the key exchange list:

| Question | Finding |
| --- | --- |
| Build | aws-lc-rs builds for x86_64 Linux, glibc and musl, with only a C compiler: no cmake, no nasm. |
| One backend or two | One. ring leaves the dependency tree, also for OpenTelemetry (`opentelemetry-otlp` has a `tls-aws-lc` feature). |
| Supply chain | Six new crates in `Cargo.lock`: aws-lc-rs, aws-lc-sys, cmake, dunce, fs_extra, jobserver. `cargo deny --locked check` passes unchanged. |
| Binary size | 18.5 MB to 19.2 MB (+4%), release build, glibc. |
| Build time | About the same: 4m18s with ring (glibc), 4m28s with aws-lc-rs (musl), both clean. |
| Bulk speed | About 5% slower. A 3 GB pull over loopback, five interleaved runs each: 13.3 to 13.6 s with ring, 13.8 to 14.4 s with aws-lc-rs. CPU time 3 to 4% higher on both sides. |
| Negotiated group | Readable on both sides: `Connection::handshake_data()`, downcast to `noq_proto::crypto::rustls::HandshakeData`, field `negotiated_key_exchange_group`. |
| Handshake | Hybrid on both sides negotiates `X25519MLKEM768`. If either side is classical only, X25519. No difference in connect time that loopback could show. |
| Poor links | Every irsync test passes with the hybrid on, including the in-process netsim tests (`cargo test -p irsync --features netsim`). |
| Resumed connections | A resumed connection reports its own negotiated group. TLS 1.3 as rustls implements it does a fresh key exchange on every resumed handshake (not tested then; it follows from the protocol). irsync does not use 0-RTT, which would send data under an older session's keys. |

Loopback is the worst case for the bulk speed, because there the CPU is the
limit.

Not checked then: macOS, aarch64 Linux and FreeBSD builds; `tools/ci.sh
release-build`; the five slow netstress tests; real relays; connect time on a
real link; bulk speed on aarch64.

**Checked with [#240](https://github.com/irsync-dev/irsync/issues/240).** The
builds for macOS, aarch64 Linux and FreeBSD 14, `tools/ci.sh release-build`
and the netstress tests all pass. A pull between the new build and a ring
build of `main` (fa05736) works with either as the daemon, and the logs show
`X25519`; two new builds show `X25519MLKEM768`. Through n0's relay (euc1-1)
the hybrid is negotiated and an older irsync still connects with X25519. The
hybrid handshake through the relay took about 93 ms (62 to 113 ms; four of
five runs 92 to 94 ms) against 67 to 68 ms for X25519.
[#254](https://github.com/irsync-dev/irsync/issues/254) found where that time
went.

**Checked with [#241](https://github.com/irsync-dev/irsync/issues/241).** By
hand, with a ring build as the older irsync. An older client refused by a
requiring daemon exits with 1 and prints:

```text
irsync: DEST: the daemon closed the connection: this daemon requires post-quantum key exchange; upgrade irsync on the client
```

A requiring client against an older daemon exits with 1 and prints:

```text
irsync: DEST: the daemon 442c7edbe1 does not offer post-quantum key exchange (the connection got X25519), and pq_key_exchange = "require" refuses such a connection. Upgrade irsync on the daemon's machine, or allow it with --pq-key-exchange prefer
```

**Measured with [#254](https://github.com/irsync-dev/irsync/issues/254)** on
2026-12-01, between two machines on one LAN: an x86_64 Linux desktop and an
Apple M4 Max on macOS 26.6. Connect times come from
`crates/irsync/examples/kx_probe.rs`, which dials a fresh endpoint each time,
alternates the hybrid and X25519, and counts the datagrams each handshake
takes. `KX_CC=bbr` gives it irsync's own transport settings.

*The hybrid costs no connect time with irsync's settings.* irsync uses BBR
unless `congestion = "cubic"` is set. Median of 10 to 20 connects each,
leaving out the first connect of each run (80 to 90 ms, the same for both):

| Path | Hybrid | X25519 | Hybrid client, X25519-only server |
| --- | --- | --- | --- |
| LAN, direct (under 1 ms round trip) | 1.4 ms | 1.3 ms | 1.4 ms |
| n0's relay, euc1-1 (about 21 ms round trip) | 21.6 ms | 21.5 ms | 21.6 ms |

*The slower relay handshake came from the pacer, not the key exchange.* The
pacer is the part of QUIC that spreads packets out over time. With Cubic,
before the connection has measured its round trip, noq's pacer assumes 333 ms
and lets only one datagram out at once. The hybrid's ClientHello needs two
datagrams (about 1,500 bytes of TLS), so the second one waits about 26 ms, or
until the server's first ACK arrives if that is sooner. The server's first
answer is also two datagrams with the hybrid, and waits the same way. BBR
starts with a high pacing rate and sends both at once. With Cubic on both
sides, through the same relay:

| Cubic, relay | Hybrid | X25519 | Hybrid client, X25519-only server |
| --- | --- | --- | --- |
| Connect | 48 to 51 ms | 21 to 22 ms | 41 to 42 ms |

On the LAN the same wait is one round trip, under a millisecond: 2.1 ms
against 1.2 ms. The probe of
[#240](https://github.com/irsync-dev/irsync/issues/240) used iroh's default
transport, which is Cubic, so its 93 against 67 ms is likely the same effect.
On a long link it would cost up to about 26 ms per connection, and only with
`congestion = "cubic"`.
[#434](https://github.com/irsync-dev/irsync/issues/434) removed the wait; see
the next measurement.

*Falling back to an older peer costs no round trip.* rustls 0.23.46 sends two
key shares: the hybrid, and the X25519 part of it on its own. A server without
the hybrid picks the X25519 share, and no HelloRetryRequest is sent. The 57 ms
seen in one earlier probe was the Cubic pacer again.

*Bulk speed on Apple silicon is the same.* A pull of 2.5 GiB in 862 files over
loopback on the M4 Max, ten interleaved runs each, `e4c7852` (ring) against
`b73a6444` (aws-lc-rs, the merge of
[#240](https://github.com/irsync-dev/irsync/issues/240), right after it):

| Build | Wall, median | Client CPU, median | Daemon CPU, median |
| --- | --- | --- | --- |
| ring | 10.67 s (10.45 to 10.86) | 42.8 s | 17.9 s |
| aws-lc-rs | 10.58 s (10.38 to 10.76) | 42.4 s | 17.7 s |

The difference is within the noise. On x86_64 aws-lc-rs was about 5% slower;
on this machine it is not.

**Measured with [#434](https://github.com/irsync-dev/irsync/issues/434)** on
2026-12-19: the Cubic wait is gone with noq 1.7.0, which iroh 1.7.0 brings.
Until a connection has measured its round trip, the pacer now lets the whole
initial window out at once (n0-computer/noq#922), as RFC 9002 allows. The two
other ways out, a lower `initial_rtt` in irsync's transport settings and
documenting the cost, were not needed. Connect times from `kx_probe` on one
x86_64 Linux machine, through a UDP forwarder that adds 20 ms each way (40 ms
round trip, no loss); median of 19 connects each:

| Both sides on | Version | Hybrid | X25519 | Hybrid client, X25519-only server |
| --- | --- | --- | --- | --- |
| Cubic | noq 1.6.0 | 70.8 ms | 42.5 ms | 69.3 ms |
| Cubic | noq 1.7.0 | 44.3 ms | 41.8 ms | 41.8 ms |
| BBR | noq 1.6.0 | 42.3 ms | 41.9 ms | 42.1 ms |
| BBR | noq 1.7.0 | 42.2 ms | 42.0 ms | 42.2 ms |

`cubic_does_not_hold_back_the_first_flight_of_a_hybrid_handshake` in
`crates/irsync/tests/netsim.rs` guards it: over a simulated link of 90 ms round
trip, the handshake took 119 ms with Cubic on noq 1.6.0 against 93 ms with BBR,
and must now stay within 5 ms of BBR.

**Measured with [#441](https://github.com/irsync-dev/irsync/issues/441)** on
2026-12-19, with noq 1.7.0: connect times on a link with delay and loss.
`kx_probe` dialled a hybrid server on the same x86_64 Linux machine through a
UDP forwarder that adds half the round trip each way and drops each datagram
at random, independently, in both directions. 499 connects per key exchange
and row. "Delayed" counts the connects that took longer than one and a half
round trips plus 10 ms, which means that they waited for a resend.

*Without loss the hybrid costs nothing here either:* at 10, 50 and 150 ms round
trip, with BBR and with Cubic, its median is within 0.3 ms of X25519's, and no
connect was delayed. The medians stay within 1 ms up to 10% loss.

*With loss the hybrid is delayed more often, but mostly for a shorter time:*

| Congestion control | Round trip | Loss | Hybrid: delayed | mean | p99 | X25519: delayed | mean | p99 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| BBR | 10 ms | 1% | 3% | 12 ms | 44 ms | 1% | 23 ms | 1012 ms |
| BBR | 10 ms | 5% | 15% | 40 ms | 1022 ms | 7% | 86 ms | 1022 ms |
| BBR | 10 ms | 10% | 26% | 78 ms | 1024 ms | 17% | 213 ms | 2022 ms |
| BBR | 50 ms | 1% | 5% | 57 ms | 204 ms | 1% | 64 ms | 1051 ms |
| BBR | 50 ms | 5% | 16% | 86 ms | 810 ms | 11% | 166 ms | 1109 ms |
| BBR | 50 ms | 10% | 37% | 155 ms | 1109 ms | 19% | 278 ms | 2103 ms |
| BBR | 150 ms | 1% | 4% | 167 ms | 755 ms | 1% | 164 ms | 1152 ms |
| BBR | 150 ms | 5% | 18% | 245 ms | 1303 ms | 10% | 267 ms | 1322 ms |
| BBR | 150 ms | 10% | 35% | 388 ms | 2303 ms | 23% | 430 ms | 2302 ms |
| Cubic | 10 ms | 1% | 2% | 12 ms | 44 ms | 2% | 33 ms | 1011 ms |
| Cubic | 10 ms | 5% | 13% | 26 ms | 1012 ms | 9% | 112 ms | 1023 ms |
| Cubic | 10 ms | 10% | 28% | 86 ms | 1056 ms | 20% | 225 ms | 2010 ms |
| Cubic | 50 ms | 1% | 3% | 56 ms | 205 ms | 2% | 74 ms | 1102 ms |
| Cubic | 50 ms | 5% | 20% | 90 ms | 416 ms | 8% | 138 ms | 1103 ms |
| Cubic | 50 ms | 10% | 35% | 190 ms | 2050 ms | 16% | 242 ms | 2103 ms |
| Cubic | 150 ms | 1% | 4% | 170 ms | 606 ms | 2% | 176 ms | 1302 ms |
| Cubic | 150 ms | 5% | 19% | 247 ms | 1152 ms | 7% | 230 ms | 1321 ms |
| Cubic | 150 ms | 10% | 38% | 413 ms | 2562 ms | 19% | 361 ms | 1325 ms |

A handshake with the hybrid has more datagrams to lose, so it is delayed about
twice as often. But most delayed X25519 connects took about a second longer,
while most delayed hybrid connects took only a few round trips longer. This
fits how QUIC resends: before the first round trip is measured, a sender waits
about a second (three times the assumed 333 ms). With X25519 the client's first
message is one datagram, and losing it costs that second. With the hybrid the
other datagram usually arrives, its ACK gives the first measurement, and the
resend follows soon. The explanation was not checked in a trace.

On average the hybrid is therefore faster at 10 and 50 ms round trip. At
150 ms the two are about equal: the differences in the mean are up to 52 ms
either way, less than twice their standard error. The clearest cost is in the
worst row, Cubic at 150 ms and 10% loss, where the slowest 1% of hybrid connects
took about 2.6 s against 1.3 s. Nothing needs to change.
Real links often lose packets in bursts, which this test does not imitate.

**Measured with [#442](https://github.com/irsync-dev/irsync/issues/442)** on
2026-12-19, on aarch64 Linux: a Raspberry Pi 4 (Cortex-A72 at 1.5 GHz, 4 cores,
Debian 12), whose CPU has no crypto extensions. The binaries were static musl
builds, cross-compiled on x86_64 with `zig cc`. The official v0.1.0-beta.11
binary ran beside them as a check and behaved the same.

*The hybrid costs under a millisecond.* Median of 59 connects with `kx_probe`
and BBR, leaving out the first of each run:

| Path, server with the hybrid | Hybrid | X25519 |
| --- | --- | --- |
| Loopback on the Pi | 4.8 ms | 4.1 ms |
| LAN, x86_64 desktop dials the Pi | 2.4 ms | 2.1 ms |
| LAN, the Pi dials the x86_64 desktop | 3.9 ms | 3.4 ms |

*Bulk speed is the same with ring and aws-lc-rs.* A pull of 632 MB in 305 files
over loopback, in memory, eight interleaved runs each, medians. ring is
`e4c78521` and aws-lc-rs `b73a6444`, as in
[#254](https://github.com/irsync-dev/irsync/issues/254):

| Build | Wall | Client CPU | Daemon CPU |
| --- | --- | --- | --- |
| ring | 46.8 s (44.6 to 50.9) | 44.3 s | 38.9 s |
| aws-lc-rs | 47.6 s (40.4 to 50.0) | 44.5 s | 39.1 s |
| `main` (`fb8a1b7c`) | 47.3 s (45.8 to 50.9) | 39.8 s | 38.2 s |
| `main`, ChaCha20-Poly1305 first | 20.2 s (19.7 to 23.6) | 23.3 s | 22.7 s |

*The cipher matters far more than the library.* rustls puts AES-256-GCM first on
every CPU, and without AES instructions that is slow. The last row is an
experiment that only moved ChaCha20-Poly1305 to the front of the list: the pull
was 2.3 times as fast.

*aws-lc-rs makes every start slower.* A pull of one small file, 60 runs each:

| Build | Wall, median |
| --- | --- |
| ring | 0.063 s |
| aws-lc-rs | 0.200 s |
| v0.1.0-beta.11, as released | 0.206 s |
| `main` | 0.205 s |
| `main` with `AWS_LC_SYS_NO_JITTER_ENTROPY=1` | 0.069 s |

aws-lc seeds its random numbers by timing the CPU, with code that is compiled
without optimization, once in each process. The first connect to a daemon that
has just started pays twice, 0.35 s. This is likely also why the first connect of each
`kx_probe` run took 80 to 90 ms on the faster machines of
[#254](https://github.com/irsync-dev/irsync/issues/254). With the build switch,
aws-lc takes its seed from the operating system instead. None of 500 starts of
the released binary on the Pi ended in the abort that aws/aws-lc#3604 reports
from another board with this CPU.

A trap for whoever repeats this: `zig cc` adds its own runtime checks to code
built without optimization, which made this start-up take 2.5 s.
`-fno-sanitize=all` turns them off.

**Measured with [#933](https://github.com/irsync-dev/irsync/issues/933)** on
2026-12-20: the same 632 MB between the Pi and an x86_64 desktop over a gigabit
LAN, in memory on both sides, five interleaved runs each, medians:

| Who dials | Sync | AES-256-GCM | ChaCha20-Poly1305 |
| --- | --- | --- | --- |
| The Pi | Pull | 26.5 s (26.4 to 28.1) | 13.3 s (13.0 to 13.7) |
| The Pi | Push | 31.6 s (31.1 to 34.0) | 16.7 s (16.3 to 16.8) |
| The desktop | Pull | 31.7 s (31.0 to 32.3) | 16.8 s (16.6 to 19.4) |
| The desktop | Push | 26.9 s (26.7 to 27.3) | 13.4 s (13.4 to 15.5) |

The Pi's client was `main` (`a8b5264a`) for AES and the new build for ChaCha20.
When the desktop dialled, only the daemon's `ciphers` changed, and
`irsync setup` had written `chacha20` there itself. Tests in `endpoint.rs`
check which cipher each pair of sides agrees on.

**Measured with [#993](https://github.com/irsync-dev/irsync/issues/993)** on
2026-12-20: connect times from `kx_probe`, optimized builds with BBR, over
loopback on one x86_64 Linux machine. "Before" is `main` (`721ba083`, rustls
0.23.48), "after" is rustls 0.23.49 with the new order, each on both sides.
Median of 300 connects:

| Client | Server | Before | After |
| --- | --- | --- | --- |
| Hybrid | Hybrid | 0.8 ms | 1.4 ms |
| Hybrid | Classical only | 0.8 ms (X25519) | 3.0 ms (P-384) |
| Classical only | Hybrid | 0.8 ms (X25519) | 3.2 ms (P-384) |

Loopback has no delay to speak of, so this is CPU time and does not show the
extra round trip of the last row. The test
`only_a_dial_from_a_peer_without_the_hybrid_takes_an_extra_round_trip` in
`endpoint.rs` shows it: rustls reports which handshakes needed a second request.

**Tests.** `crates/irsync/tests/pq_key_exchange.rs` holds the tests of the
setting: a requiring daemon closes a classical-only client before it reads a
`Hello` and tells a stranger nothing; `prefer` serves everyone; a requiring
client refuses a classical-only daemon and does not redial; a resumed
connection gets the hybrid, or is refused without it; the binaries sync with
`require` on both sides. The resume tests dial the second time through
`Connecting::into_0rtt()`, which succeeds only with a session ticket, so they
fail if the dial did not resume. `crates/irsync/tests/net.rs` checks what two
endpoints negotiate.

**A flaky test, and what it showed**
([#506](https://github.com/irsync-dev/irsync/issues/506),
[#577](https://github.com/irsync-dev/irsync/pull/577)). One of the resume
tests saw a reset where it expected the daemon's close. The close does reach
the client. On a busy machine the client answers it after the daemon has
forgotten the connection, the daemon replies with a stateless reset, and noq
lets the reset replace the close reason (n0-computer/noq#919; the fix,
noq#924, was approved but not released). It has nothing to do with resuming
and is not macOS-only: in a loaded loop on macOS (2000 runs, 32 at a time) the
test failed 20 times, 3 of them on the first connection. The tests now accept
a reset through the helper `closed_by_peer`, and check the code and reason
whenever the close frame survives. After the change the same loop had no
failure in 2000 runs. [#576](https://github.com/irsync-dev/irsync/issues/576)
puts the strict check back.

### When to revisit

- iroh can take a crypto provider for relays and lookups apart from the one for
  peers, and can pass on the reason for a failed handshake: a shorter offer
  would then lose nothing (decision 8).
- Few irsyncs up to 0.1.0-beta.6 are left in use: `require` could become the
  default.
- iroh offers a post-quantum identity key type.
- Someone needs `require` for one export or one grant only.
- iroh exposes `ignore_client_order`: `ciphers = "chacha20"` can then keep
  AES-256 on the list.
- The `ml-kem` crate that iroh's `tls-ring-ml-kem` uses is audited, or
  aws-lc-rs stops building on a platform irsync ships for.

## References

- [#219](https://github.com/irsync-dev/irsync/issues/219): the question, the
  four options and the questions the measurements answered.
- [#240](https://github.com/irsync-dev/irsync/issues/240),
  [#241](https://github.com/irsync-dev/irsync/issues/241): the two steps.
  [#255](https://github.com/irsync-dev/irsync/issues/255): the `server add`
  flag and the resume tests.
- [#254](https://github.com/irsync-dev/irsync/issues/254): the measurements on
  real links. [#539](https://github.com/irsync-dev/irsync/issues/539), with
  [#434](https://github.com/irsync-dev/irsync/issues/434),
  [#441](https://github.com/irsync-dev/irsync/issues/441) and
  [#442](https://github.com/irsync-dev/irsync/issues/442): what is left to
  measure and tune.
- [#933](https://github.com/irsync-dev/irsync/issues/933): ChaCha20 on CPUs
  without AES instructions.
- [#154](https://github.com/irsync-dev/irsync/issues/154),
  [#211](https://github.com/irsync-dev/irsync/issues/211): the advisories
  behind the move to `ssh-key` 0.7, and the wait for its release.
- [#918](https://github.com/irsync-dev/irsync/issues/918): n0's relays and
  lookup server support the hybrid.
- [#506](https://github.com/irsync-dev/irsync/issues/506),
  [#576](https://github.com/irsync-dev/irsync/issues/576): the lost close
  reason.
- [ADR-0002](ADR-0002-peer-identity-and-grants.md): the identity keys.
- [ADR-0003](ADR-0003-zero-config-single-config-file.md): where settings live.
- [ADR-0009](ADR-0009-discovery-relays-and-isolated-networks.md): relays and
  lookups, which share the crypto provider.
- [ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md): which closes a
  client takes as final.
- [ADR-0024](ADR-0024-performance-and-durability-defaults.md): BBR as the
  default and Cubic as an option.
- [ADR-0030](ADR-0030-dependencies-and-pinned-tools.md): how dependencies are
  admitted.
- `book/src/explanation/threat-model.md` and
  `book/src/explanation/networking.md`: what a user is promised, and how the
  key exchange works.
- `book/src/reference/configuration.md`, "Post-quantum key exchange": the
  setting.
- [FIPS 203](https://csrc.nist.gov/pubs/fips/203/final): ML-KEM.

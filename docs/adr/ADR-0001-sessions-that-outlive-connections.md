# ADR-0001: Make a sync a session that outlives its connections, carried over iroh

- **Status:** Accepted
- **Date:** 2026-10-17
- **Deciders:** Michael Wildpaner
- **Issue:** [#24](https://github.com/irsync-dev/irsync/issues/24)
- **Supersedes:** none

This ADR is written after the fact. It records the decision that the
original design (`docs/superpowers/specs/2026-10-17-irsync-design.md`)
was built on, and that the rest of the project serves. Where later work
changed a detail, the text says so.

## Summary

irsync treats a sync as a session: a job with a plan and a record of
progress, kept on disk on both sides. A network connection is only the
current way of moving the session forward. Connections run over iroh, so
two machines reach each other by key, through NATs and firewalls, with no
open ports. A dropped connection or a killed process pauses the session;
it never ends it.

## Context

[#24](https://github.com/irsync-dev/irsync/issues/24) states the problem:
a file copy is only as reliable as the worst moment of the connection
carrying it. Wi-Fi drops, a laptop sleeps, an address changes, and the
transfer dies. And before the first byte moves, the user has often had to
open a port, set up a VPN, or hand the data to someone else's cloud.

The case that started the project: mirroring a large photo library from a
laptop abroad onto a home server with `rsync -a` over ssh. It fails in two
ways that make each other worse:

1. **The connection is the session.** rsync runs over one TCP stream. When
   it dies, the whole run dies with it.
2. **Every restart pays for the whole scan again.** Both sides walk the
   tree and exchange the full listing, only to find that a few percent of
   the files changed. On a slow link, the scan and the listing alone can
   take longer than the Wi-Fi stays up.

rsync solved *what to copy*. Nothing in common use solved *surviving the
trip* without asking the network for favours.

### Requirements

From [#24](https://github.com/irsync-dev/irsync/issues/24) and the design:

- Must: a network failure is a pause, not an error. Roaming between
  networks, a short outage and a dropped connection need no human.
- Must: running the same command again resumes an interrupted sync. It
  never starts over, and does not rescan or resend what is already done.
- Must: no open ports, no port forwarding, no VPN, no dynamic DNS. The
  data is encrypted end to end, and each side trusts only the keys it was
  given.
- Must: a finished sync is an exact copy, and the user can check that
  independently.
- Must: it feels like rsync. Same flags where the meaning is the same, the
  `host:path` shape, one way only.
- Should: fill the link when it is good, and be no slower than rsync in
  the common case.
- Should: when there is no direct path, fall back to a relay rather than
  fail.

### Out of scope

- Two-way sync, conflict resolution or merging. irsync is a mirror; one
  side is the truth.
- Being a drop-in rsync replacement. Both ends must run irsync.
- The details of the wire protocol, the index, chunking and metadata.
  Later design documents and the book cover them.

## Options considered

### Option 1: Wrap rsync in a retry loop

Run rsync with `--partial` (or `--append-verify`) in a loop that restarts
it after each failure, over ssh as today.

- **Good:** no new tool. rsync is everywhere and well understood.
- **Bad:** every restart walks both trees and exchanges the full listing
  again: the second failure from the Context. The loop also sees nothing
  of the network, so it cannot tell a dead link from a refusal. It still
  needs an open ssh port, or a tunnel to one.
- **Cost to build:** small.
- **Cost to reverse:** none.

### Option 2: rsync through a connection that hides drops

Keep rsync, and put something under it that survives network changes: a
VPN or mesh network, or a reconnecting tunnel.

- **Good:** rsync is untouched. Short drops can be hidden from it.
- **Bad:** it needs setup outside the tool, and often an account or a
  service run by someone else, which #24 rules out. A drop longer than the
  layer can hide, a sleeping laptop or a killed process still ends the
  rsync run, with a full rescan after it.
- **Cost to build:** none in this project; the cost falls on each user.
- **Cost to reverse:** none.

### Option 3: A new tool whose session lives above the connection, over iroh

Build a sync tool in the mould of rsync, running on both ends, in which:

- the session (plan and progress) is stored on disk on both sides and has
  an id that a new connection names to pick it up;
- each side keeps an index, so unchanged files are not read again and a
  resumed session continues from its stored plan;
- files move in hashed chunks, and the receiver records which chunks it
  has verified, so an interrupted file continues where it stopped;
- connections run over iroh: QUIC, reached by Ed25519 key, with hole
  punching, relays, and multipath that moves between networks without a
  new connection;
- a separate tool, `fileset`, checks that a copy is exact.

- **Good:** meets every requirement directly, rather than by hiding
  failures. Rescans and resends are avoided by design. Reaching a machine
  by key removes ports, DNS and tunnels.
- **Bad:** a new protocol, new stored state and a new daemon to get right
  and keep secure. Both ends must run irsync. It depends on iroh and on
  relays for setting up connections.
- **Cost to build:** large: the whole project.
- **Cost to reverse:** it is the project; reversing it means dropping
  irsync.

### Option 4: Do nothing

- **Good:** no work.
- **Bad:** #24 stays true.

### Comparison

| Requirement | 1: rsync in a loop | 2: rsync over a tunnel | 3: sessions over iroh |
| --- | --- | --- | --- |
| A failure is a pause | Restarts, with a full rescan | Short drops only | Yes |
| Same command resumes | Partial files only; scans again | No | Yes, from the stored plan |
| No open ports or accounts | No (ssh port) | Needs a VPN or service | Yes |
| Exact copy, checkable | rsync's own checks | rsync's own checks | Hashes per chunk and file, plus `fileset` |
| Feels like rsync | It is rsync | It is rsync | rsync's flags where they match |

## Decision

We will build irsync as a new tool in which a sync is a session that
outlives any single connection, carried over iroh (option 3).

A session is one sync job, named by what the command means: the server's
key, both locations, and the flags that change the result. Both sides keep
its plan and progress in their index under `state_dir`. When a connection
drops, the client dials again with backoff for up to `--reconnect` (24
hours by default) and sends the same session id; both sides carry on from
what they stored. When the process dies, the next run of the same command
finds the session and resumes it. Only chunks that were verified count as
received.

The two cheaper options both keep the connection as the session. A loop
around rsync makes each failure a restart rather than a pause, and pays
for a full scan each time. A tunnel hides short drops but not a sleeping
laptop or a killed process, and needs setup or a service that #24 rules
out. Only a session that lives above the connection meets the first two
requirements, and only reaching the other side by key meets the third.

## Consequences

### What gets better

- A dropped connection, a change of network or an outage shorter than
  `--reconnect` needs no human.
- A killed or crashed run costs only the restart. Done files are not sent
  again, and a partly sent file continues from its last verified chunk.
- Nothing has to be opened on either side's network, and no account is
  needed.
- Correctness can be stated as one claim (a completed `-a --delete` sync
  of a source that is not changing is an exact copy) and checked with
  `fileset`.

### What gets worse, or harder

- Both ends must run irsync. It does not talk to an rsync daemon.
- irsync owns a protocol (`crates/irsync-proto/proto/`), stored state
  (sessions, the index, `.part` files) and a daemon. Each must be kept
  correct, secure and, after 1.0, stable.
- Stored sessions take disk space and need clean-up. Dormant sessions are
  dropped after `dormant_session_timeout` (7 days by default), and a
  client key may leave only `max_dormant_sessions_per_key` of them in an
  export.
- Resume must not change what the user asked for. The session key holds
  every flag that changes the result, so a different command starts a
  fresh session.
- Testing a network that fails on purpose takes its own harnesses: netsim
  on tokio's paused clock, the netstress fault binaries and the stress
  harnesses.

### Risks

- **iroh changes or goes away.** irsync depends on iroh for connecting,
  hole punching, relays and multipath. Kept down by pinning to iroh's
  stable 1.x line, keeping network code in `crates/irsync-engine/src/net/`,
  and running iroh's relay ourselves where needed.
- **A resumed session goes wrong silently.** That would break the
  correctness claim. Kept down by verifying every chunk and every file
  with BLAKE3, by `fileset`, and by the test loops in
  `book/src/explanation/correctness.md`.
- **Stored state is an attack surface.** A client could try to pile up
  sessions or partial files on the daemon. Kept down by the limits above
  and by the threat model in `book/src/explanation/threat-model.md`.

### Open point: relays

#24 asks that a sync "fall back to a relay rather than fail". Since then,
irsync uses n0's shared public relays only to help the two sides connect,
not to carry the data: a sync waits up to `direct_timeout` for a direct
path and stops if none comes. Carrying data through a relay needs a relay
of your own or `--relay transfer` (see
`book/src/how-to/direct-and-relay.md`). So the requirement holds only
when the user opts in. A later ADR should settle whether that is the
lasting answer.

## Impact

- **Users:** irsync takes rsync's flags where the meaning matches, and
  adds `--reconnect`, `--no-resume`, `--relay` and `--direct-timeout`.
  Both ends need irsync, and the server side needs a daemon.
- **Wire protocol:** a new one, in Protocol Buffers, so other
  implementations can read it. A session id in `Hello` lets a new
  connection pick up a session.
- **Stored state:** sessions, the index and `.part` files under
  `state_dir`, on both sides (`book/src/reference/files-and-state.md`).
- **Security:** each side is identified by an Ed25519 key, and the daemon
  grants access per key and export. Relays forward encrypted packets and
  cannot read them.
- **Platforms:** Linux and macOS first. Windows, extended attributes and
  ACLs are still open in #24's checklist.
- **Dependencies:** iroh, tokio, BLAKE3, FastCDC and a local store for the
  index.
- **Performance:** a rescan after a failure reads only what changed. The
  aim is to fill a good link and be no slower than rsync; this ADR makes
  no measured claim.
- **Documentation:** `book/src/explanation/sessions-and-resume.md`,
  `connections.md`, `networking.md` and `correctness.md`.

## Implementation

Built as irsync v1 from the original design and its plan. Later design
documents in `docs/superpowers/specs/` refined it, and
`docs/IRSYNC_DECISIONS.md` records the rulings made on the way.

### How we will know it works

The test in [#24](https://github.com/irsync-dev/irsync/issues/24): two
machines behind different NATs, neither with an open port, a large sync,
and then:

1. switch one side from Wi-Fi to a phone hotspot;
2. pull the connection entirely for a few minutes;
3. suspend the laptop for an hour;
4. kill the process, then run the same command again.

`fileset` reports an exact copy, and no step needed a human except the
deliberate kill. It must pass on Linux, macOS and Windows, with all
metadata intact. Until then, the netsim tests, netstress and the stress
harnesses cover each step on their own.

### When to revisit

- iroh stops being maintained, or changes in a way that breaks resume or
  connecting.
- A user hits a failure that resume cannot cover, so that a restart from
  scratch was the only way out.
- The relay question above is settled differently.

## References

- [#24](https://github.com/irsync-dev/irsync/issues/24): the problem this
  decision answers, and the test for when it is solved.
- `docs/superpowers/specs/2026-10-17-irsync-design.md`: the original
  design, including goals, non-goals and anti-goals.
- `docs/IRSYNC_DECISIONS.md`: rulings made while building v1.
- `docs/PRODUCT.md`: who irsync is for and what it claims.
- `book/src/explanation/sessions-and-resume.md`: how sessions are stored,
  found again and resumed.
- `book/src/explanation/networking.md`: what irsync uses from iroh, and
  the relay choice.
- `book/src/explanation/correctness.md`: the correctness claim and how it
  is checked.
- [iroh](https://www.iroh.computer/docs): the networking library.

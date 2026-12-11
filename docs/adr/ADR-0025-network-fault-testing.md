# ADR-0025: Test over a simulated bad network with a seeded fault layer inside iroh

- **Status:** Accepted
- **Date:** 2026-11-06
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-netstress`, `irsync-engine`, `area:tests`, `area:network`
- **Issues:** [#24](https://github.com/irsync-dev/irsync/issues/24), [#223](https://github.com/irsync-dev/irsync/issues/223), [#253](https://github.com/irsync-dev/irsync/issues/253), [#271](https://github.com/irsync-dev/irsync/issues/271), [#281](https://github.com/irsync-dev/irsync/issues/281), [#317](https://github.com/irsync-dev/irsync/issues/317), [#458](https://github.com/irsync-dev/irsync/issues/458), [#461](https://github.com/irsync-dev/irsync/issues/461), [#526](https://github.com/irsync-dev/irsync/issues/526), [#549](https://github.com/irsync-dev/irsync/issues/549), [#550](https://github.com/irsync-dev/irsync/issues/550), [#553](https://github.com/irsync-dev/irsync/issues/553)
- **Pull requests:** [#266](https://github.com/irsync-dev/irsync/pull/266), [#279](https://github.com/irsync-dev/irsync/pull/279), [#287](https://github.com/irsync-dev/irsync/pull/287), [#303](https://github.com/irsync-dev/irsync/pull/303), [#409](https://github.com/irsync-dev/irsync/pull/409), [#432](https://github.com/irsync-dev/irsync/pull/432), [#464](https://github.com/irsync-dev/irsync/pull/464), [#469](https://github.com/irsync-dev/irsync/pull/469), [#536](https://github.com/irsync-dev/irsync/pull/536), [#559](https://github.com/irsync-dev/irsync/pull/559), [#563](https://github.com/irsync-dev/irsync/pull/563), [#629](https://github.com/irsync-dev/irsync/pull/629)
  (the rig itself was built on 2026-11-06 and 2026-11-07, before the
  project's pull requests)
- **Supersedes:** none

This record was written after the fact, on 2026-12-10. It is built from the
design spec of the rig (`docs/superpowers/specs/2026-11-06-network-faults-design.md`)
and from the rig's decisions file (`docs/NETSTRESS_DECISIONS.md`, its numbered
"calls" and one run result). Both files no longer exist. It covers the
network-fault test rig: the `netsim` fault layer inside irsync, the
`irsync-netstress` command that drives it, and the network profiles with
their dead zones. Every statement about today's code was checked against
the code on that date.

## Summary

irsync is tested over a simulated bad network by a fault layer that sits
inside iroh as a custom transport. It exists only in builds with the cargo
feature `netsim`, shapes and drops every packet between client and daemon
by a named profile, and draws its faults from the run's seed. A separate
rig, `irsync-netstress`, runs the sync-and-verify loop of the stress
harness through it and passes only when each dead zone ended in the same
session being resumed. We chose this over a proxy, the operating system's
traffic shaping and a whole-process simulator because it needs no root, no
extra process, and tests the real binaries.

## Context

Until 2026-11-06 every run of the stress harness
([ADR-0020](ADR-0020-stress-harness.md)) crossed a perfect network:
loopback, no loss, no delay, no outage. The bugs it had found were all in
planning and placing files. The code that copes with a bad network
(congestion control, the idle watchdog, reconnecting, resuming a session,
adopting `.part` files) had never run in such a loop at all. That code is
the point of the project ([#24](https://github.com/irsync-dev/irsync/issues/24),
[ADR-0001](ADR-0001-sessions-that-outlive-connections.md)).

The maintainer's priorities, highest first, were: a lossy network, a
network that drops out, the client being killed, the daemon crashing. This
decision covers the first two. The other two need a rig that kills and
restarts processes, not a faulty network.

What "intact" means, in the maintainer's words: a network drop is long
enough to force irsync to reconnect and resume the session; neither the
client nor the daemon may crash; the experience is seamless, except for
warnings and the extra time spent.

Constraints that were not ours to change:

- iroh's custom transport hook, `Builder::add_custom_transport` (traits
  `CustomTransport`, `CustomEndpoint`, `CustomSender`), is behind iroh's
  feature `unstable-custom-transports`. iroh marks it unstable: it may
  change in any iroh release without a major version bump. The spec was
  written against iroh 1.3; the workspace is on iroh 1.6 today.
- The faults happen in real time against real processes. A 1 Mbit/s uplink
  really is 1 Mbit/s.
- macOS and Linux, as the rest of irsync at the time.

### Requirements

- Must: every QUIC packet between client and daemon goes through the fault
  layer. No second path (a direct IP path iroh found on its own, a relay)
  may remain, or the run means nothing.
- Must: a normal irsync build contains none of the fault code, and no
  configuration or environment variable can turn faults on in such a
  build.
- Must: fault builds never replace the normal binaries.
  `target/release/irsync`, which the stress harness and everyday use rely
  on, is never a fault build.
- Must: the rig runs the real `irsync` binaries as separate processes (a
  daemon and one client per iteration) on loopback, as `irsync-stress`
  does.
- Must: the faults are driven by the run's seed, as filegen's operations
  are, on a stream separate from filegen's. A seed then makes the same
  trees here as in `irsync-stress`, so a failure can be compared with the
  same seed over a perfect network.
- Must: a run cannot pass because the faults never bit.
- Must: an iteration passes when the client exits 0, the manifests are
  equal and `fileset check` is clean, as in `irsync-stress`, and also the
  daemon is still running and the network checks hold.
- Must: `irsync-stress` stays as it is: its command line, output, exit
  codes, tests, sweep tools and results. Moving code into its library to
  share it is fine as long as it behaves identically.
- Should: a run fits in about 10 minutes (the maintainer's limit), with
  each profile's default tree size chosen for that.
- Should: more profiles can be added later as presets of the same link
  model, without changing the fault layer.

### Out of scope

- Killing the client mid-sync and crashing the daemon. This was named as a
  second project with a rig that restarts processes. It is still open.
- Bit-for-bit reproducible network behaviour (a non-goal, see "Seeds").
- NAT, relays, address changes, path migration, and anything above the
  packet level (DNS, discovery). The fault layer only decides what happens
  to packets on the one path between client and daemon. A test of the
  fall-back to a relay is still open ([#458](https://github.com/irsync-dev/irsync/issues/458)); how irsync treats
  relays is in
  [ADR-0009](ADR-0009-discovery-relays-and-isolated-networks.md).
- What the rig's runs and sweeps found in irsync itself, and the fixes:
  the sender's fixed 60 s limit, the idle watchdog and the reconnect rules
  are in [ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md); the
  congestion controller (BBR or cubic), the ACK settings, and the
  `long-rtt` and `test-wan` measurements are in
  [ADR-0024](ADR-0024-performance-and-durability-defaults.md).
- The stress loop itself, its child processes and its `--concurrent` mode:
  [ADR-0020](ADR-0020-stress-harness.md). The rig reuses them.

## Options considered

The spec named four ways to put faults between the two peers. It recorded
reasons, not costs; where a line says "Not recorded", none was written
down at the time.

### Option 1: A fault layer inside iroh, as a custom transport

iroh hands every datagram to a transport of ours, which decides its fate
and carries it over a loopback UDP socket. The maintainer chose this.

- **Good:** no root, no extra process, the real binaries, both peers stay
  separate processes with real disk I/O.
- **Bad:** the iroh API is unstable and may break in any release.
- **Cost to build:** one module in the engine, kept small and in one
  place; today about 1,800 lines under
  `crates/irsync-engine/src/net/netsim/` with its tests.
- **Cost to reverse:** drop the feature and the module; a normal build is
  not touched.

### Option 2: An external proxy

- **Good:** Not recorded at the time.
- **Bad:** the maintainer ruled it out; no further reason was recorded.

### Option 3: The operating system's traffic shaping

`pf` with dummynet on macOS, `tc netem` on Linux.

- **Good:** Not recorded at the time.
- **Bad:** the tools need root.

### Option 4: turmoil, or another whole-process simulation

- **Good:** Not recorded at the time.
- **Bad:** it needs both peers in one process on a simulated clock, with
  tokio-shaped sockets. irsync talks through iroh and its QUIC stack `noq`,
  which have their own sockets, and does real, blocking disk I/O that a
  simulated clock does not cover.

On 2026-11-12 irsync's own netsim tests did move into one process on
tokio's paused clock, but through the fault layer of option 1, not through
a simulator (see "In-process tests on the paused clock" below).

## Decision

We will inject network faults through an iroh custom transport that exists
only behind the cargo feature `netsim`, and drive it from a separate rig,
`irsync-netstress`, that runs the stress loop under a named, seeded
network profile.

The spec fixed the frame and left the details "to the builder". The
builder's choices were recorded as numbered calls in the rig's decisions
file. They are told below by topic, each with its old number ("was call
N"). Where the code and the spec differed, the code was what shipped.

### The fault layer (2026-11-06 and 2026-11-07)

**One link model, one preset per profile.** Each profile is a preset of
one link model, applied separately to each direction. The client is the
home or vehicle end and the daemon the far end; "up" is client to daemon.
Per direction the model has a rate (possibly varying), a finite queue in
bytes with tail drop, cross traffic, a base delay with jitter, bursty
random loss (a two-state good/bad model), occasional reordering and
duplication, and outages. Each side shapes only what it sends, so the
queue lives on the sender's side of each direction. The model is in
`crates/irsync-engine/src/net/netsim/link.rs`; the book page
`book/src/contributing/netstress-internals.md` explains it.

**The client owns the outages.** During an outage the client's transport
drops every packet it would send and every packet it receives. That cuts
both directions without the daemon knowing the schedule. The outage
timeline starts with each client process, which is what lets every sync
get its own dead zone. The daemon's fault layer only shapes its own
direction. The client logs `netsim: dead zone open` and `netsim: dead zone
closed`, so the rig can tie what irsync did to the outage that caused it.

**The feature (left to the builder).** The cargo feature is `netsim`. It
starts in `crates/irsync-engine/Cargo.toml`, where it turns on
`iroh/unstable-custom-transports`, and the client, daemon, CLI and binary
crates pass it on. With the fault layer on, the endpoint clears iroh's IP
and relay transports (`crates/irsync-engine/src/net/endpoint.rs`), so no
packet can go around it.

**The settings reach a process through an environment variable (was call
6).** `IRSYNC_NETSIM=profile=<name>,side=<client|daemon>,seed=<n>,stream=<n>`,
all four keys required. A build without the feature never reads it. So a
normal irsync ignores the variable; it does not refuse it. The spec's test
list had asked that a profile given to such a build be "refused, not
ignored". What shipped: the refusal is the rig's, which will not start
with an irsync whose `--version` lacks ` [netsim]` (test
`a_normal_irsync_is_refused` in `crates/irsync-netstress/tests/e2e.rs`).
The spec had left open a hidden CLI option, an environment variable or a
config key; why the variable won was not recorded. Since 2026-11-09 the
variable also takes an optional fifth key, `acks=`, for the measurements
in [ADR-0024](ADR-0024-performance-and-durability-defaults.md). A bad
value is an error, not ignored.

**Addresses (was call 7).** `CustomAddr` comes from `iroh_base`, which iroh
does not re-export. The transport's id is `0x6e65_7473_696d` ("netsim" in
ASCII). An address is the IPv4 address's 4 bytes, then the port's 2 bytes,
big-endian. So the layer works over IPv4 only; the client's `--address` is
turned into the custom address.

**The `[netsim]` marker is on `--version` only (was call 8).** It is not
on irsync's startup lines or in `run.toml` fields of irsync. The rig reads
`irsync --version` and refuses to start unless it ends with ` [netsim]`,
printing the build command. The `netsim active` line in each log then
proves the profile was applied.

**The fault build has its own target directory (was call 9).** The command
is:

```sh
cargo build --release --workspace --features netsim --target-dir target/netsim
```

The implementation plan's `--features irsync/netsim` builds irsync
*without* the feature, because irsync lists itself as a dev-dependency.
`--features netsim` with `--workspace` turns it on in the packages that
have it. The separate target directory keeps `target/release` free of
fault code.

**Seeds and streams (was call 5).** The fault layer's random streams come
from the run's seed and a stream number. The daemon is stream 0, the ping
client is stream 0 as well, and iteration *i*'s client is stream *i*. Each
generator's seed is the run seed, the side, the stream number and the
purpose (link or outages), folded together through splitmix64, one part
after another (`fault_seed` in `crates/irsync-engine/src/net/netsim.rs`).
Why: the processes must not make correlated decisions, and an iteration's
faults should not depend on how many earlier iterations ran.

The first version XORed the parts with fixed tags. That made streams
collide: client iteration 3's uplink drew the same numbers as the daemon's
downlink, and seeds 1 to 10 times iterations 1 to 10 gave only 16 distinct
client fault schedules. The final review found it and it was fixed on
2026-11-07 (commit `5f4642d4`). The test `fault_seeds_do_not_collide` now
checks that 10 seeds by 10 streams give 100 distinct seeds for each
purpose.

**Seeds do not make runs repeat bit for bit (was call 11; a non-goal of
the spec).** The link model does not make every random draw for every
packet: a packet that finds the queue full is dropped and returns before
the later draws (loss, reorder, duplicate, jitter). And the faults run on
the real clock against real threads, so which packet falls into an outage
depends on timing. The seed fixes the fault schedule and the draws, not
the interleaving. A failure is reproduced by running the seed again,
possibly several times, not by replay.

**Datagram counts (was call 13, added 2026-11-07, commit `76c3c0b5`).**
Each process's transport counts the datagrams iroh handed it to send
(`sent`), those dropped because the queue was full (`queue_drops`), by
random loss (`loss_drops`), by an outage in either direction
(`outage_drops`, client only), the sends the socket refused
(`send_errors`), and received datagrams larger than iroh's buffer
(`truncated`; found by reading into a buffer one byte larger, and
dropped). It logs them at `warn` as `netsim: counts sent=… queue_drops=…
loss_drops=… outage_drops=… send_errors=… truncated=…` every 10 s while
traffic flows and once when the transport is dropped. The last line is
best effort: a process that exits without dropping its endpoint skips it.
The first send error is logged at `warn`, later ones at `debug`. Why:
before, losses outside the model were invisible, and there was no way to
compare a failing sync's losses with what the profile should give. The rig
does not judge the counts; they are for a person reading a failure.

### The rig (2026-11-07)

**A separate crate and command.** The command is `irsync-netstress
--profile <NAME> --direction <push|pull> [OPTIONS] <ROOT> [-- <CLIENT
ARGS>...]`. It mirrors `irsync-stress` where the two overlap (`--seed`,
`--iterations`, `--steps`, the size limits, `--keep-going`, the tool
paths, the root layout, `run.toml`, the logs), so a developer who knows
one knows the other. It reuses the stress crate's run helpers instead of
copies. Its output is that of `irsync-stress`, with a `network:` line in
the header naming the profile, the number of dead zones on each iteration
line (`outages N`), and the total in the footer. `run.toml` gains a
`[network]` section with the profile, the client's idle timeout and the
reconnect window. The crate was `crates/netstress` at first and became
`crates/irsync-netstress` on 2026-12-02 ([#464](https://github.com/irsync-dev/irsync/pull/464),
[ADR-0038](ADR-0038-one-job-per-crate.md)).

**What counts as a reconnect.** From the maintainer's "reconnect and
resume the session": a session interrupted by a dead zone and then
resumed, the same session, after it. A redial log line is not proof on its
own: irsync logs `connection lost; reconnecting` once per retry, and also
on an ordinary failed first dial before any session exists. The rig reads
each client log (`crates/irsync-netstress/src/netlog.rs`) and counts a
dead zone as resumed only when it is followed by `session started` with
`resumed=true` and the first session's id.

**What fails an iteration.**

- A dead zone opened and the session was not resumed after it. The outage
  was meant to force that.
- A reconnect with no dead zone open (under `dsl-video`, or caused by a
  handover alone). This was the builder's call; the spec noted that the
  maintainer may relax it to a warning. It has not been relaxed. A slow
  but working link that makes irsync give up is the kind of weakness the
  rig exists to find.

**Exit codes.** 0, 1, 2 and 130 mean what they mean in `irsync-stress`.
The rig adds:

- A leftover `.irsync.*.part` in either tree after a run gives exit 1:
  interrupted transfers are where a stranded `.part` would come from.
- A daemon that died is exit 2, with its log kept.
- A client log without `netsim active` is exit 2 as well, and the run
  stops there: a binary that silently ignored the profile is the rig not
  working, not a failed iteration. The spec had it as an iteration
  failure.
- Exit 2 for a client exit other than 0 or 23, as in `irsync-stress` (was
  call 10). A client that exits 1 or 10, say, is the rig not working, not
  a failed iteration. A client exit of 23 is an iteration failure.
- Exit 3, "faults did not bite": the profile has dead zones but no sync of
  the run hit one. A single sync that ended before its dead zone was due
  is noted, not failed. The spec left the number to the builder.
- Exit 4 came later with the `--concurrent` mode (2026-11-12): no changed
  file was placed. That mode belongs to
  [ADR-0020](ADR-0020-stress-harness.md).

**The client's `--reconnect` and timeout (was call 4).** `irsync-stress`
passes `--reconnect 0`. Here the client gets `--reconnect 5m`, so it can
outlast a 60 s dead zone with room to spare. The idle timeout is the
profile's: `10` for the real profiles, `2` for `test-blackout`. It is
placed before the passthrough arguments, so a user's value after `--`
wins. 10 s is longer than the 2 s worst handover and shorter than the 20 s
shortest dead zone, so a dead zone always forces a reconnect and a
handover never does. The flag was `--timeout` when this was decided; it
has been `--idle-timeout` since 2026-11-25 ([#303](https://github.com/irsync-dev/irsync/pull/303)), and the rig passes
that.

**A sweep tool of its own.** `crates/irsync-netstress/tools/sweep.sh`
runs many seeds, both real profiles and both directions, a few runs at a
time, and keeps only failing roots. The stress harness's sweep tools were
not changed for it. The script has been Python under uv since [#409](https://github.com/irsync-dev/irsync/pull/409)
(`sweep.py`, with `sweep.sh` and `sweep.cmd` as stand-ins).

### The profiles (2026-11-07)

The maintainer chose the two real profiles. The numbers are the builder's
proposal, not measurements (was call 1). They follow the spec's
descriptions and live in one table,
`crates/irsync-engine/src/net/netsim/profile.rs`. Cost if wrong: the
profiles mislead; retuning is cheap.

| | `4g-vehicle` down | `4g-vehicle` up | `dsl-video` down | `dsl-video` up |
| --- | --- | --- | --- | --- |
| rate | 2 to 30 Mbit/s | 0.7 to 10 Mbit/s | 16 Mbit/s | 1 Mbit/s |
| rate redrawn | every 2 to 6 s | same | fixed | fixed |
| queue | 512 KiB | 256 KiB | 1536 KiB | 64 KiB |
| delay, one way | 30 ms, 20 ms jitter | same | 10 ms, 2 ms jitter | same |
| loss | bursty, see below | same | 0.01% random | same |
| reordering | 0.5% | same | none | none |
| duplication | 0.1% | same | none | none |
| cross traffic | none | none | video, see below | none |

- `4g-vehicle` loss: good state 0.2%, bad state 20%, with a 0.4% chance of
  going bad and 10% of recovering, per packet. That is about 1% overall,
  in bursts.
- `4g-vehicle` outages: handovers every 30 to 90 s lasting 0.2 to 2 s, on
  a realistic timetable, and one dead zone of 20 to 60 s.
- `dsl-video` cross traffic, downlink only: a burst of 1 to 2 s every 2 to
  4 s. No outages.

Run defaults, chosen by estimate to fit about 10 minutes
(`crates/irsync-netstress/src/profile.rs`):

| profile | iterations | max total size | max file size |
| --- | --- | --- | --- |
| `4g-vehicle` | 10 | 256M | 32M |
| `dsl-video` | 10 | 32M | 4M |

The `dsl-video` sizes are set for the slow direction, the push.

**Every sync gets a dead zone (the maintainer's choice).** A realistic
every-few-minutes timetable would often fall between syncs and test
nothing. So each sync gets one dead zone, at a random point while data is
moving. Handovers keep their realistic timetable.

**The dead zone opens after traffic, not time (was call 3).** It opens
after 256 KiB to 4 MiB of traffic, drawn per client process. Why: the spec
wants the outage "at a random point while data is moving"; counting
traffic puts it in the middle of the transfer however fast or slow the
link is. Cost: a sync with under 256 KiB to move never gets one. That is
noted, not failed; a whole run without one exits 3.

**`dsl-video`'s cross traffic leaves room for irsync (was call 12, changed
2026-11-07, commit `08ff86d5`).** The first version had the video arrive
at twice the link rate into the shared queue. Once the queue was full,
every irsync packet was dropped: 100% loss for up to about 1.2 s in every
2 to 4 s cycle, not the spec's "clumps of a few percent while full". Now,
during a burst, the video fills the queue at twice the link rate up to a
standing 1280 KiB (about 650 ms at 16 Mbit/s) and then holds it there,
taking 10 of the 16 Mbit/s. The remaining 6 Mbit/s and the last 256 KiB of
the queue are irsync's: its packets queue behind the video (delay 650 to
790 ms) and are dropped only when irsync itself sends faster than its
share. Why: a real video stream is a responsive flow that backs off rather
than overfilling the buffer forever, and the spec asks for a few percent
of loss while full. A test sends 8 Mbit/s for 60 s and checks 0.5% to 5%
overall loss with fewer than 100 drops in a row; seeds 0 to 29 gave 0.6%
to 3%. Cost if wrong: the profile is gentler than a real overloaded line;
`hold_bytes` and `share` in `profile.rs` tune it.

**`4g-vehicle`'s queues are kept, and give seconds of delay at the lowest
rates (was call 14).** 256 KiB up at 0.7 Mbit/s is about 3 s of queueing
delay; 512 KiB down at 2 Mbit/s is about 2 s. This is kept as a known
property: cellular links are known for multi-second bufferbloat, and a
queue small enough for 500 ms at the lowest rate (about 43 KiB up) would
hold only 35 ms at 10 Mbit/s and drop most bursts at the higher rates.
Both delays are under the client's 10 s idle timeout. Cost if wrong: syncs
under `4g-vehicle` see longer delays than a real link might give; shrink
`queue_bytes` in `profile.rs` if that turns out to matter.

### Test-only profiles (was call 2; 2026-11-07 to 2026-11-24)

- `test-blackout` (2026-11-07): no shaping, no loss, one 6 s dead zone
  after 256 KiB of traffic, client idle timeout 2 s, 3 iterations of
  8M/1M. Why: the end-to-end tests need an outage that fits in seconds.
  The rig offers it; it is not for campaigns.
- `test-slow` (2026-11-07): irsync's own. A clean 256 kbit/s uplink for a
  regression test of a push that takes over a minute. It came with the
  removal of the sender's fixed 60 s limit
  ([ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md)). The rig does
  not offer it.
- `test-wan` (2026-11-09): 100 Mbit/s each way and 80 ms round trip,
  clean, for measuring `--parallel` (was open point 2.1 item 7 in
  `IRSYNC_DECISIONS.md`; see
  [ADR-0024](ADR-0024-performance-and-durability-defaults.md)). The rig
  does not offer it.
- `test-dead-zones` (2026-11-24, for [#271](https://github.com/irsync-dev/irsync/issues/271), [#279](https://github.com/irsync-dev/irsync/pull/279)):
  `test-slow`'s link with a 6 s dead zone every 512 KiB, repeated, so that
  a big push needs several connections. 512 KiB is below the largest chunk
  (1 MiB): since [#281](https://github.com/irsync-dev/irsync/issues/281) ([#287](https://github.com/irsync-dev/irsync/pull/287)) a chunk continues where the last
  connection left it, so one that no connection can carry whole still
  arrives. The rig does not offer it. The gap was 1.5 MiB at first, when
  [#279](https://github.com/irsync-dev/irsync/pull/279) added the profile; [#287](https://github.com/irsync-dev/irsync/pull/287) lowered it to 512 KiB the same day, and
  `profile.rs` has 512 KiB today.

A further real profile, `long-rtt`, was added on 2026-11-09 with the
rig's `--acks` and `--congestion` options, for the ACK measurement. The
rig offers it. Its story is in
[ADR-0024](ADR-0024-performance-and-durability-defaults.md).

### In-process tests on the paused clock (2026-11-12 onwards)

The spec asked for an irsync integration test through the fault layer
with a short scripted outage that "must not take minutes". At first these
tests ran real processes on the real clock. On 2026-11-11 the slow netsim
tests were set to be skipped by default, and on 2026-11-12 the syncs moved
onto tokio's paused clock (commit `3bfb6c91`). The transport gained a
second carrier beside the UDP socket: `WireChoice::Memory`, a port on an
in-process `Switchboard`
(`crates/irsync-engine/src/net/netsim/transport.rs`). Nothing in it waits
on the operating system, so the clock jumps ahead whenever every task
waits for a timer, and a sync that needs minutes of network time takes
about a second. Tests use it through `with_netsim` in
`crates/irsync/tests/common/mod.rs`.

This is now the rule in `AGENTS.md`: a new test of irsync through the
fault layer runs in-process on the paused clock. Only tests that run the
real fault binaries are marked `#[ignore]`; there are five, in
`crates/irsync-netstress/tests/e2e.rs`, and `tools/ci.sh check` runs
them.

Two things followed:

- The test `a_dead_zone_forces_a_reconnect_and_the_session_resumes` failed
  about once in 960 runs under load ([#223](https://github.com/irsync-dev/irsync/issues/223)). The cause, found in
  [#266](https://github.com/irsync-dev/irsync/pull/266): the directory walk runs on threads tokio cannot see, so the
  paused clock ran ahead while the runtime waited for them, up to 86 s of
  virtual time before the first connection loss. That used up the test's
  60 s reconnect window. The fix holds the clock while a walk thread runs
  (`scan::clock_hold`). It also showed a real weakness in irsync, fixed in
  the same pull request: the outage budget was counted from the start of
  the run. That rule is in
  [ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md).
- Other tests reuse the in-process layer: a cut link in one direction
  (`cut_link_from`, [#317](https://github.com/irsync-dev/irsync/issues/317), [#432](https://github.com/irsync-dev/irsync/pull/432)) and two backpressure tests
  moved onto the paused clock ([#526](https://github.com/irsync-dev/irsync/issues/526), [#536](https://github.com/irsync-dev/irsync/pull/536)).

## Consequences

### What gets better

- The reconnect and resume path runs in a loop against lossy, slow and
  dropping links, with the same manifest check as the stress harness.
- A pass means something: the fault layer was active, each dead zone ended
  in the same session resumed, and at least one dead zone bit.
- No root, no proxy, no second machine. The rig runs on a developer's
  laptop.
- The same layer gives fast, in-process tests of outages for the everyday
  test run.

### What gets worse, or harder

- The fault layer depends on an unstable iroh API. An iroh upgrade that
  breaks it shows up as a build failure of the `netsim` feature only.
- Two builds: the fault binaries must be rebuilt into `target/netsim`
  after every change to irsync, or the rig tests old code.
- Runs are slow because the faults are in real time. A full default sweep
  takes over three hours (`book/src/contributing/netstress.md`).
- A failure is not replayed, only repeated by seed, possibly several
  times.
- Code that is only used under `netsim` can produce warnings in a build
  without it that CI, which builds with all features, does not see
  ([#461](https://github.com/irsync-dev/irsync/issues/461), open).

### Risks

- The profile numbers are a proposal, not measurements. A profile can be
  too harsh (it fails healthy code) or too gentle (it finds nothing). The
  datagram counts and the single table of numbers are the guard.
- The model simplifies: the queue is a byte count, the two directions are
  independent, outages exist only on the client, IPv4 and loopback only.
  The list is under "Simplifications" in
  `book/src/contributing/netstress-internals.md`.
- Nothing checks that a cross-traffic preset keeps `hold_bytes` below
  `queue_bytes`; a preset that breaks it blacks out the link.

### Open points

- After the fixes of 2026-11-07, `dsl-video` in the pull direction "may
  now be too gentle to find much; a sweep would say more" (see the run
  result below). The later sweeps are in
  [ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md) and
  [ADR-0024](ADR-0024-performance-and-durability-defaults.md).
- The rig failing on any reconnect outside a dead zone may be relaxed to a
  warning by the maintainer. Not done.
- The second project (kill the client, crash the daemon) is not built.
- More profiles (satellite, congested Wi-Fi), and profiles that change
  over a run, were named as "later". Only `long-rtt` was added.
- The rig builds and passes its unit tests on Windows ([#550](https://github.com/irsync-dev/irsync/issues/550),
  [#559](https://github.com/irsync-dev/irsync/pull/559)), and its end-to-end tests run there too, the fault build with
  them ([#553](https://github.com/irsync-dev/irsync/issues/553), part of the port, [#549](https://github.com/irsync-dev/irsync/issues/549)).
- `single_file_pull_resumes_after_blackout` failed in one of three FreeBSD
  runs ([#253](https://github.com/irsync-dev/irsync/issues/253)). [#266](https://github.com/irsync-dev/irsync/pull/266) names it as probably the same cause as
  [#223](https://github.com/irsync-dev/irsync/issues/223): same link, same 60 s window, same walk threads. The issue
  was closed on 2026-11-24, a few hours after #266 merged, as "very likely
  the same cause". Nobody checked that on FreeBSD, so it stays here as an
  open point.

## Impact

- **Users:** none. A release build has no fault code and never reads
  `IRSYNC_NETSIM`. A fault build's `irsync --version` ends with
  ` [netsim]`.
- **Wire protocol:** none.
- **Stored state:** none.
- **Security:** the fault layer cannot be switched on in a normal build:
  the code that reads `IRSYNC_NETSIM` is compiled only with the feature.
  `crates/irsync/tests/netsim.rs` checks that a fault build without the
  variable behaves as a normal one; no test runs a normal build with the
  variable set. `crates/irsync/tests/netsim_endpoint.rs` checks that an
  endpoint with the layer on offers no ordinary IP or relay address.
- **Platforms:** the rig's end-to-end tests run on Unix and Windows ([#553](https://github.com/irsync-dev/irsync/issues/553)).
- **Dependencies:** behind the feature only: `iroh-base`, `n0-watcher`,
  `noq-udp`, `rand` and `rand_chacha`, and iroh's
  `unstable-custom-transports`.
- **Performance:** none in a normal build. A debug fault build costs more
  CPU in the link model, so runs take longer.
- **Documentation:** `book/src/contributing/netstress.md` (the user guide:
  the command, the profiles, the fault build, the exit codes, reading the
  logs), `book/src/contributing/netstress-internals.md` (how the model
  works), `crates/irsync-netstress/README.md`, and the pointer in
  `book/src/contributing/testing.md`.

## Implementation

The work was done on 2026-11-06 and 2026-11-07, straight on the main
branch, in this order: the feature with its settings and addresses; the
link model and the profiles; handovers and the dead zone; the custom
transport; the rig's crate, log reader, run loop and exit code 3; the
sweep script and the documents. The final review then brought three
fixes on 2026-11-07: the seed mixing, the new cross-traffic model and the
datagram counts.

Later moves did not change the design: the engine, and with it the fault
layer, moved from `crates/irsync/src/net/netsim/` to
`crates/irsync-engine/src/net/netsim/` ([#469](https://github.com/irsync-dev/irsync/pull/469)), and `netsim/mod.rs`
became `netsim.rs` ([#563](https://github.com/irsync-dev/irsync/pull/563)).

Where the code is today:

- `crates/irsync-engine/src/net/netsim.rs`: the variable, the profile
  names, `fault_seed`, the address format, `netsim active`.
- `crates/irsync-engine/src/net/netsim/`: `profile.rs`, `link.rs`,
  `outage.rs`, `transport.rs`.
- `crates/irsync-netstress/src/`: `run.rs`, `netlog.rs`, `report.rs`,
  `profile.rs`, `cli.rs`, `run_file.rs`.

### How we know it works

- Unit tests of the link model and the outages on made-up times, in
  `link.rs` and `outage.rs`: rate limiting, the queue filling and
  dropping, cross traffic, outages dropping everything, the same seed
  giving the same draws.
- `crates/irsync/tests/netsim.rs`: pushes and pulls through a dead zone
  that resume the session, a slow uplink that needs over a minute, and a
  big push through repeated dead zones, all on the paused clock.
- `crates/irsync-netstress/tests/e2e.rs`: the real rig under
  `test-blackout`, and one short `dsl-video` pull.
- A test in `crates/irsync-netstress/src/profile.rs` checks that every
  profile name the rig offers is one the fault layer knows.

**Run result: `dsl-video` pull after the final-review fixes
(2026-11-07).** One run, alone on the Mac, after the seed mixing, the new
cross-traffic model and the counts: `irsync-netstress --profile dsl-video
--direction pull --seed 1`. It passed 10 of 10 in 166.5 s (syncs 2.4 to
26.5 s), exit 0, no reconnect, no `no activity` line, no send error. The
last counts lines were:

```text
daemon.log            sent=62601 queue_drops=0 loss_drops=12 outage_drops=0 send_errors=0 truncated=0
iter-0001.client.log  sent=4814 queue_drops=0 loss_drops=0 outage_drops=0 send_errors=0 truncated=0
iter-0002.client.log  sent=5558 queue_drops=0 loss_drops=3 outage_drops=0 send_errors=0 truncated=0
```

The other clients showed the same pattern (399 to 4744 sent, nothing
dropped). The daemon's line is its last 10 s report; the rig stops it
without dropping the transport, so there is no final line. Observed: no
queue drops at all on the downlink, so irsync's congestion control stayed
inside its 6 Mbit/s share and the 256 KiB of headroom, and only the 0.01%
random loss bit. An earlier stray reconnect did not recur. One run on one
seed does not show which change mattered: the seeds changed too, so this
was a different fault schedule.

**Also seen.** About 600 debug lines per sync of iroh's `failed to
initiate NAT traversal: Not enough addresses`, because the fault layer
gives each side only one address. Harmless noise.

### When to revisit

- iroh changes or removes the custom transport hook, or makes it stable.
- Measurements of real 4G or DSL links become available: retune
  `profile.rs`.
- The rig stops finding failures under a profile, or fails healthy code
  under one.
- The second project (process kills) starts: decide whether it extends
  this rig or is a third one.

## References

- [ADR-0001](ADR-0001-sessions-that-outlive-connections.md): the session
  model the rig puts under test.
- [ADR-0009](ADR-0009-discovery-relays-and-isolated-networks.md): the
  isolated mode the rig's processes run in, and relays.
- [ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md): what the rig's
  runs changed in resume, reconnect and the watchdogs.
- [ADR-0020](ADR-0020-stress-harness.md): the stress loop the rig reuses.
- [ADR-0024](ADR-0024-performance-and-durability-defaults.md): the
  congestion and ACK measurements made with the rig.
- [ADR-0038](ADR-0038-one-job-per-crate.md): the crate split that moved
  the fault layer into `irsync-engine`.
- `book/src/contributing/netstress.md` and
  `book/src/contributing/netstress-internals.md`: how to use the rig and
  how the model works.
- [#223](https://github.com/irsync-dev/irsync/issues/223) and [#266](https://github.com/irsync-dev/irsync/pull/266): the paused-clock flake and its fix.
- [#271](https://github.com/irsync-dev/irsync/issues/271), [#279](https://github.com/irsync-dev/irsync/pull/279), [#281](https://github.com/irsync-dev/irsync/issues/281), [#287](https://github.com/irsync-dev/irsync/pull/287): the `test-dead-zones`
  profile and the bugs it was added for.

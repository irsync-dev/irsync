# ADR-0009: Find peers through iroh, keep sync data off public relays, and work with no internet

- **Status:** Accepted
- **Date:** 2026-10-17
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-engine`, `irsync-client`, `irsync-daemon`, `area:network`
- **Issues:** [#24](https://github.com/irsync-dev/irsync/issues/24), [#293](https://github.com/irsync-dev/irsync/issues/293), [#337](https://github.com/irsync-dev/irsync/issues/337), [#385](https://github.com/irsync-dev/irsync/issues/385), [#416](https://github.com/irsync-dev/irsync/issues/416),
  [#433](https://github.com/irsync-dev/irsync/issues/433), [#458](https://github.com/irsync-dev/irsync/issues/458), [#479](https://github.com/irsync-dev/irsync/issues/479), [#561](https://github.com/irsync-dev/irsync/issues/561)
- **Pull requests:** [#7](https://github.com/irsync-dev/irsync/pull/7), [#303](https://github.com/irsync-dev/irsync/pull/303), [#309](https://github.com/irsync-dev/irsync/pull/309), [#436](https://github.com/irsync-dev/irsync/pull/436), [#495](https://github.com/irsync-dev/irsync/pull/495),
  [#556](https://github.com/irsync-dev/irsync/pull/556)
- **Supersedes:** none

This ADR is written after the fact. It gathers what three design documents
decided about how a client reaches a daemon: the "Discovery and
connectivity" section of the first design
(`docs/superpowers/specs/2026-10-17-irsync-design.md`), the isolated network
design (`docs/superpowers/specs/2026-10-21-isolated-network-design.md`) and
the relay design for [#433](https://github.com/irsync-dev/irsync/issues/433)
(`docs/superpowers/specs/2026-12-01-relay-connect-design.md`). Those files
no longer exist. It also draws on the commit history, the pull requests
and the code as it stands on 2026-12-10. Where later work changed a
detail, the text says what was decided first and what is true now.

## Summary

A client finds a daemon by its `EndpointId` through iroh's lookups (n0's
DNS, the mainline DHT and mDNS) and connects with the help of n0's public
relays. Since 2026-12-01 those relays only help the two sides connect: a
sync runs over a direct path, or over a relay the user runs, unless the
user asks for `relay = "transfer"`. Given a socket address
(`--address`, `address`), the client talks to that address and to no third
party, so irsync also works on one machine, on a LAN and with no internet
at all.

## Context

irsync runs over iroh ([ADR-0001](ADR-0001-sessions-that-outlive-connections.md)).
A daemon is addressed by its key, not by a host name. Three things follow
that need decisions:

- **Finding the daemon.** Something has to turn an `EndpointId` into
  addresses. iroh offers lookups through n0's DNS service (signed pkarr
  records), the mainline DHT and mDNS. Publishing an address record can
  also publish where a machine is.
- **Relays.** An iroh connection starts through a relay and moves to a
  direct path when hole punching works. When it does not work, the relay
  carries everything. n0's public relays are a shared, free service and
  are not sized for bulk transfer.
- **No internet.** Two processes on one machine or one LAN already know
  where the other is. In an environment with no internet access, any
  dependency on n0's services or on a relay is a failure, not a slow
  path.

Three situations forced the decisions, in this order.

**2026-10-17, the first design.** It had to say how a daemon is found and
what a relayed path is worth.

**2026-10-21, isolated networks.** Until then irsync always went through
iroh's lookups and a relay. Two later projects needed more and shaped the
design, but were not part of it: a stress harness that starts an
`irsync daemon` and an `irsync` client on localhost and drives them for a
long time ([ADR-0020](ADR-0020-stress-harness.md)), and a local
disk-to-disk mode in which `irsync` forks its own daemon as the receiver.
Both are programs driving irsync, not people. So the daemon had to be able
to choose its own port and report it, and everything had to be settable
from the command line without editing a config file.

**2026-12-01, sync data on n0's relays ([#433](https://github.com/irsync-dev/irsync/issues/433)).** A sync ran over the
relay whenever it had no direct path, and it started on the relay even
when a direct path existed ([#385](https://github.com/irsync-dev/irsync/issues/385)). n0 already rate-limited irsync
there: the client logged iroh's warning "The relay is rate-limiting this
endpoint" in the benchmark runs of [#385](https://github.com/irsync-dev/irsync/issues/385) and in the Linux to Windows
syncs of [#416](https://github.com/irsync-dev/irsync/issues/416). A relay does two jobs. It helps the two sides find
each other and punch a direct path; that traffic is small, and it is what
the relay is for. And it carries the sync itself when there is no direct
path, which is large.

Constraints that are not ours to change, as recorded in the isolated
network design (iroh 1.3 at the time; the workspace is on iroh 1.7 now):

- iroh connections are authenticated by the daemon's key, so a dial
  target is always an id plus addresses. There is no id-less mode.
- iroh turns its port mapper (UPnP, PCP, NAT-PMP) on by default. It looks
  for a gateway and asks for a mapping at bind time, whatever the relay
  mode. `Builder::portmapper_config(PortmapperConfig::Disabled)` turns it
  off.
- iroh accepts at most one user-defined bind socket per address family
  with default bind options. A second one in the same family is rejected
  at build time as a duplicate default route.
- iroh exchanges candidate addresses in-band over the QUIC connection and
  may probe them. There is no public knob to turn that off.
- iroh keeps the relay path open beside the direct one, and may resend a
  lost packet over the relay on its own.

### Requirements

From the first design:

- Must: a daemon can be found by its `EndpointId` alone, with no open
  port and no address the user has to know.
- Must: publishing the daemon's record does not put its home IP address
  in a public DHT.
- Must: the user can see whether a sync runs `direct` or through a
  `relay`.
- Should: the throughput target applies to direct paths only.

From the isolated network design (its goals):

- Must: a daemon can be told exactly which sockets to bind (IPv4, IPv6 or
  both), with a pinned port or one of its own choosing, and reports the
  addresses it bound in a form a parent process can parse.
- Must: a client given one or more socket addresses uses the network for
  nothing but dialling them: no relay, no n0 DNS, no DHT, no mDNS.
- Must: everything can be set in the config file and on the command line,
  on both sides.
- Must: an address may be `ip:port` (IPv4 or bracketed IPv6) or
  `host:port`.
- Must: behaviour is unchanged when none of the new settings is used.

From the relay design (its goals):

- Must: with the default settings, no sync session runs over n0's relays.
- Must: a user can still choose relayed syncs over n0, or over a relay of
  their own, where the data is always allowed.
- Must: a daemon's owner can protect n0 for every client, whatever the
  clients set.
- Must: when no direct path comes, the sync fails quickly and says what
  to do.

What must never happen (the designs' anti-goals):

- A client that was given addresses talks to a third party: a relay, n0's
  DNS, the DHT, mDNS or a gateway. If it does, the isolated mode has
  failed even if the sync works.
- A daemon configured for isolation talks to a third party.
- Bulk data reaches n0 "just for a moment": while the path is down, while
  waiting for a better one, or for the start of a session. The bar is
  "almost none", not zero bytes; see "Risks".
- The relay change is hidden. Someone with `relay = "default"` in a
  config file must find out, not quietly get a different behaviour.

### Out of scope

- Why a session survives a dropped connection, and how the client
  redials: [ADR-0001](ADR-0001-sessions-that-outlive-connections.md) and
  [ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md). This ADR only
  says when the relay rule closes a connection.
- Who may connect. A direct address never replaces the `EndpointId`; the
  client still needs the daemon's id, and the daemon still checks the
  client's key. See [ADR-0002](ADR-0002-peer-identity-and-grants.md).
- The shape of `irsync.toml` and how settings are layered:
  [ADR-0003](ADR-0003-zero-config-single-config-file.md).
- How the path shows in the progress block and the session summary:
  [ADR-0004](ADR-0004-cli-output-and-progress.md).
- `irsync pair`, its `--server-no-dht` flag and the `daemon.addr` file
  that hands a fresh daemon's address to the client:
  [ADR-0011](ADR-0011-pairing-and-first-use-over-ssh.md).
- The stress harness and the fork-a-receiver mode themselves, including
  any temporary identities they need (non-goals of the isolated network
  design). The harness is in [ADR-0020](ADR-0020-stress-harness.md).
- QUIC transport settings, congestion control and UDP buffers:
  [ADR-0024](ADR-0024-performance-and-durability-defaults.md).
- The simulated network used in tests:
  [ADR-0025](ADR-0025-network-fault-testing.md).
- The key exchange and `pq_key_exchange`, whose close code the relay rule
  copies: [ADR-0035](ADR-0035-cryptography-and-key-exchange.md).
- Isolating the daemon automatically, and restricting which interface the
  client binds (non-goals on 2026-10-21; the second changed on
  2026-11-14, see below).
- Turning relays off for connecting, throttling relayed transfers
  ourselves, and fixing why some links never go direct (non-goals of the
  relay design).

## Options considered

### Discovery and relays (2026-10-17)

Not recorded at the time. The first design names only what was chosen.

### Isolated network mode (2026-10-21)

No competing designs were recorded. The design stayed inside iroh and
only narrowed what iroh does. It noted two further steps for later, and
deliberately left both out:

- **Speak QUIC directly, without iroh**, for the localhost and
  local-network cases. The protocol above the connection would not
  change. What would go is the dependency on iroh's endpoint machinery,
  including the in-band address exchange and the port mapper, which this
  design can only switch off piece by piece.
- **Transports that are not TCP/IP at all**, such as Unix domain sockets
  for the fork-a-receiver local mode, where two processes on one host
  have no reason to go through the IP stack.

Either would replace the `address` and `listen` plumbing rather than
build on it. So the design asked that the transport choice stay behind
the `net` module boundary, and that socket addresses not leak further
into the session code than they already did.

### How to say "no sync data over n0's relays" (2026-12-01)

Three ways to express the choice were weighed. Costs to build and to
reverse were not recorded beyond what is said here.

#### Option 1: New values for the one `relay` setting (chosen)

`connect`, `transfer`, `disabled` or a URL.

- **Good:** every case is one word. No pair of settings can contradict
  each other. It keeps the single key that commit `5eb5750b` made from
  `relay` and `relay_mode` on 2026-11-25.
- **Bad:** `default` goes away, so old configs break loudly.

#### Option 2: A second setting, `--relay-data yes|no`

- **Good:** it leaves `--relay` as it was.
- **Bad:** it brings back two keys where one does. It allows meaningless
  pairs (`--relay disabled --relay-data yes`). It undoes `5eb5750b`.

#### Option 3: Write the choice into the URL (`default?data`)

- **Bad:** too clever, and easy to get wrong. Dropped.

## Decision

### 1. Find the daemon through iroh's lookups, and publish only its relay address (2026-10-17)

We will let iroh find the daemon, and publish no IP address of it.

- The daemon publishes its address record through n0's pkarr relay and
  DNS, and through the mainline DHT (`DhtAddressLookup`). It publishes
  **relay-only** addresses, so its home IP address is not in a public
  DHT. Direct addresses are exchanged during hole punching, not
  published. mDNS is on by default, for discovery on the local network.
- The client resolves with the same set: DNS/pkarr, DHT, mDNS. iroh asks
  them concurrently and the first answer wins.
- Relays default to n0's public relays. Both sides accept the URL of a
  self-hosted relay. Relays can be disabled for LAN-only setups
  (`RelayMode::Disabled`).
- **The throughput target applies to direct (hole-punched) paths.** A
  relayed path is a fallback for connectivity, at whatever rate the relay
  gives. n0's public relays are not sized for bulk transfer and may
  rate-limit. Users who routinely sit behind a symmetric NAT on both ends
  should run their own relay, and the docs say so.
- Progress output shows `direct` or `relay`, so the user knows which they
  are getting.
- The ALPN is `irsync/1`. The protocol version is negotiated inside the
  stream, independent of the ALPN, so a wire-compatible addition needs no
  new ALPN.

What is true now. All of this holds, with these changes:

- The settings were reshaped on 2026-11-25, in the configuration and
  command-line clean-up of the code review [#293](https://github.com/irsync-dev/irsync/issues/293) ([#309](https://github.com/irsync-dev/irsync/pull/309),
  [#303](https://github.com/irsync-dev/irsync/pull/303)). The daemon's `[discovery]` table became three flat keys,
  `dns`, `dht` and `mdns`, with the same names in `[daemon]`,
  `[defaults]` and each `[servers.NAME]` table. The client could not turn
  the DNS lookup off before; now it can. A sync has `--no-dht`,
  `--no-dns` and `--no-mdns` for one run.
- The relay setting changed twice. The client got `--no-relay` and
  `relay_mode` on 2026-10-29 (was R37 in `IRSYNC_DECISIONS.md`): the
  client's counterpart of the daemon's `relay_mode = "disabled"`, with
  the lookups and the port mapper left on. On 2026-11-25 commit
  `5eb5750b` replaced `relay` and `relay_mode` with one `relay` key,
  because the two keys combined differently on each side. The first one
  set wins: `--relay`, then the server's table, then `[defaults]`.
  Decision 3 below then changed its values.
- "A relayed path is a fallback" no longer holds for n0's relays by
  default; see decision 3.
- A daemon with relays off has nothing to publish in DNS or the DHT. It
  warns at start when `dht` is on.
- The code does not ask iroh for relay-only records; it relies on iroh's
  default for the n0 DNS and DHT publishers (`build` in
  `crates/irsync-engine/src/net/endpoint.rs`).

### 2. Given an address, dial it and nothing else; let the daemon pin and report its sockets (2026-10-21)

We will add a client mode that uses the network only to reach the
addresses it was given, and daemon settings that pin its sockets and turn
its port mapper off.

**Daemon.**

- `listen` is a list of socket addresses, at most one IPv4 and one IPv6
  (the iroh constraint above; more is a config error). Port `0` means the
  daemon picks. An entry is `ip:port`, `[ipv6]:port` or `host:port`. A
  host name is resolved with the system resolver; the first IPv4 and the
  first IPv6 address it yields are bound. A bind that fails is fatal.
  Unset, the default, keeps iroh's behaviour: unspecified IPv4 and IPv6,
  random ports.
- `irsync daemon --listen ADDR`, repeatable, replaces the config's list
  entirely rather than adding to it.
- On startup the daemon prints to stdout one `endpoint id:` line and then
  one `listening on:` line per bound socket, with the real address and
  port:

  ```text
  endpoint id: <id as iroh prints it>
  listening on: 127.0.0.1:43210
  listening on: [::1]:43210
  ```

  The lines are printed whether or not `listen` was set, so a parent can
  always learn the bound sockets. Logging stays on stderr. The lines are
  flushed before the daemon accepts connections, so a parent that sees
  them may dial at once.
- `listen` says nothing about relays, discovery or port mapping. A pinned
  listen socket is also what an internet-facing daemon behind a port
  forward wants, so `listen` only pins sockets, and turning the rest off
  stays explicit.
- `portmap` (default `true`, the behaviour before) turns iroh's
  UPnP/PCP/NAT-PMP port mapper off. Without it an "isolated" daemon still
  talked to the gateway at bind.
- The fully isolated daemon sets all of it: a `listen` address, relays
  disabled, `portmap = false`, and the three lookups off. The warning
  about `dht` with relays disabled stays.

**Client.**

- A repeatable `Address` option per host in the client config, and a
  matching repeatable `--address` flag. Each value is `ip:port`,
  `[ipv6]:port` or `host:port`. A host name is resolved with the system
  resolver and every resulting address is used, so `localhost:43210`
  yields both loopback addresses and iroh races them.
- Giving at least one address switches the client into isolated mode:
  - Relay: disabled.
  - Address lookup: none. n0 DNS, DHT and mDNS are all off, whatever the
    config or other flags say.
  - Port mapper: off. A mapping for the client's own port serves nothing
    when the client already knows where the daemon is.
  - Dial target: the `EndpointId` plus all given addresses, and nothing
    else.
- The `EndpointId` comes from where it always comes from: the host's
  entry, else the host part of the remote argument. So `--address` with a
  bare `EndpointId` as the host needs no config file at all.
- Addresses from the command line replace the config's list; they do not
  extend it.
- The client logs one line at info when it enters isolated mode, naming
  the addresses. Reconnects dial the same configured target. iroh may
  still learn and probe further addresses of the daemon in-band; irsync
  does not store or reuse them.

**Conflicts, as first decided.**

- `--address` with `--relay` on the command line is a usage error: both
  are explicit and they contradict.
- `Address` with `Relay`, `Dht` or `Mdns` in the resolved client config
  is not an error. `Address` wins and the others are ignored, with a
  debug log line. The reason: a global `Relay` line above several `Host`
  blocks must not break the one host that has an `Address`.
- `--no-dht` with `--address` is redundant and accepted silently.

**The anti-goal's limit (the author's call).** Packets to other addresses
of the daemon itself are not covered by "no third party". iroh exchanges
candidate addresses in-band and may probe them, there is no public knob
to turn that off, and against a loopback-only daemon the candidates are
loopback anyway.

**Left to the builder then:** the internal form of the parsed address
list and where host names are resolved, as long as a bad value is
reported with its config line; IPv6 scope ids (accept what Rust's
`SocketAddr` parser accepts); whether `EndpointOpts::bind_addr` becomes a
list or a new field, and how `portmap` is carried; the wording of log and
error messages; where the stdout lines are produced so that they are
flushed before the accept loop starts.

**What the final review of 2026-10-21 changed and deferred.** A fix on
the same day (commit `28e8c402`) decided isolation on the *configured*
addresses rather than the resolved list, and refused an address that
resolves to nothing, so an empty resolution can no longer fall back to
relays. It resolved addresses before loading the identity, so a bad
address never prompts for a passphrase. And it printed the daemon's two
kinds of line only once startup can no longer fail, so a parent never
dials a daemon that is exiting. Four minor points were deferred (recorded
in section 2.3 of `IRSYNC_DECISIONS.md`):

- `Address` in the client config with `--relay` on the command line
  ignored `--relay` with only a debug log. Fixed on 2026-11-07 (commit
  `77b54fbb`): the pair is refused.
- `host:+80` parsed as `host:80`, because Rust's `u16` parser accepts a
  leading `+`. Fixed in the same commit: it is rejected.
- The end-to-end test's daemon inherited the developer's environment
  (`IRSYNC_PASSPHRASE`, `RUST_LOG`), and its client run had no wall-clock
  bound beyond `--reconnect 0` and iroh's connect timeout. The same
  commit bounded the runs, and the test now removes both variables from
  the daemon's environment.
- Two README wording slips: the `--address` row left out the
  `[ipv6]:port` form, and an example captioned "pin sockets" pinned
  nothing. The README no longer holds either; the book does.

**Amendment, 2026-11-14: keep to the dialled path ([#7](https://github.com/irsync-dev/irsync/pull/7)).** A capture
showed that the anti-goal's reasoning was too kind. With `--address` the
client dialled only the given address, but once connected, iroh swapped
local addresses between the two sides and opened extra paths to them, LAN
and Docker bridge included. It then moved the transfer to the fastest
one, which could be a LAN path instead of the VPN the user named. The
docs had said the client "dials only the addresses it was given", and
that extra paths would stay on loopback; both were wrong and were
corrected. iroh has no way to turn the exchange off, but each side offers
only the addresses its sockets are bound to. So:

- The client, given an address, binds to the local address the system
  sends from to reach the first given address, one per IP version
  (`source_binds` in `crates/irsync-engine/src/net/addr.rs`). Before, it
  bound to every interface and offered all of them. If that local address
  goes away, the sync fails and redials instead of moving to another
  network. This reverses the non-goal "restricting which interface the
  client binds".
- The daemon needed no code change. `listen` with a specific address
  already offers only that one; an unspecified listen address offers
  every interface. The docs now say so.
- Measured on one machine, counting extra paths in noq's debug log: a
  daemon on `127.0.0.1` gave 0 extra paths (2 before the fix); a daemon
  on `0.0.0.0` gave 2, to its LAN and Docker addresses.
- Not tested: two machines on a real network, where a LAN path could win
  over a VPN path.

**Amendment, 2026-11-25: refuse `address` beside `relay` or a lookup
(commit `f3bd6e37`, [#309](https://github.com/irsync-dev/irsync/pull/309)).** The rule "`Address` wins, the others
are ignored with a debug line" was reversed for a server's own table. The
command line refused the same mix, and a setting that is silently ignored
misleads. Now the config reader refuses `relay`, `dht`, `dns` or `mdns`
set beside `address` in the same server table, at the line of `address`,
and `irsync config set` and `irsync server add` refuse it too. The
original worry still holds: the check looks only at the server's own
table, so a `relay` in `[defaults]` does not break a server that has an
`address`. On the command line the first rule still holds: `--no-dht`,
`--no-dns` and `--no-mdns` with `--address` are accepted and change
nothing, because an address turns every lookup off anyway
(`address_flag_repeats_and_conflicts_with_relay` in
`crates/irsync/tests/cli.rs` checks `--no-dht`).

What is true now, beyond the amendments:

- The client config is no longer an ssh_config-style file with `Host`
  blocks. The key is `address = [...]` in a `[servers.NAME]` table of
  `irsync.toml`, written by `irsync server add NAME ID --address ADDR`
  ([ADR-0003](ADR-0003-zero-config-single-config-file.md)). There are no
  blocks to merge any more, so the "all values kept across matching
  blocks" rule is gone.
- The daemon's keys live in `[daemon]`: `listen`, `portmap`,
  `relay = "disabled"`, `dht`, `dns`, `mdns`.
- The two kinds of line are no longer the only startup output on stdout.
  When stdout is a terminal the daemon first prints a short banner with
  its version, relay setting and lookups. A daemon with a debug port also
  prints a `debug port:` line. The lines are printed again after every
  reload that worked; a reload always binds a new endpoint
  ([ADR-0022](ADR-0022-daemon-reload-and-no-root.md)).
- A client with addresses has no relay guard (decision 3): there is no
  relay to guard against.

**Amendment, 2026-12-28: on a Mac, one more socket per local network
([#1106](https://github.com/irsync-dev/irsync/issues/1106)).** A client that finds the daemon by itself binds iroh's two
sockets, `0.0.0.0` and `[::]`. On macOS each packet sent from such a
socket costs the kernel about five times what it costs from a socket bound
to one address. A 1 Gbit/s network was then out of reach. So:

- On macOS the client also binds one socket in each local network,
  IPv4 and IPv6 (`subnet_binds` in
  `crates/irsync-engine/src/net/addr.rs`). iroh sends to an address in
  that network from its socket, and everything else as before. The address
  is the one the system itself would send from.
- The two sockets bound to all addresses stay, so the client still
  follows a change of network. Binding only fixed addresses was rejected
  for that reason.
- iroh kept choosing such a socket after its address was gone, and a client
  without a relay then never reached the daemon again. A fix in our fork of
  iroh skips a closed socket.
- Apple's call for sending many packets at once (`sendmsg_x`) was measured
  and does not help: it costs the same from a socket bound to all addresses.
- Not covered: a server outside the local networks, and a daemon on a Mac
  that sends (a pull). Both need a change in iroh: a socket for each path.
- Linux shows no such difference, and keeps the two sockets. Windows was
  not measured.

**Amendment, 2026-12-29: one socket for each local address, not one per
network ([#1303](https://github.com/irsync-dev/irsync/issues/1303)).** A Mac often has several IPv6 addresses in one network, and iroh
may pick a path from any of them. From one without a socket of its own it
sends through the slow one. In a small iroh test program, 3 of 22 copies
took twice as long. irsync itself was not seen to do so in 52 copies, but it
opened such paths in all of them, and iroh chose one once, for a moment.

- The client on a Mac binds every address it has in a local network. The
  one the system would send from comes first, because iroh dials from the
  first that fits.
- An address the Mac gets later has no such socket until the next start of
  the client. A path from it works, at the old speed.
- Our fork of iroh also stops reading from a socket whose address is gone,
  until it is bound again. Before, each try logged a warning, thousands per
  second.

**Amendment, 2026-12-30: the extra sockets are off
([#1303](https://github.com/irsync-dev/irsync/issues/1303)).** The two
amendments above do not apply for now: the client on a Mac again binds only
`0.0.0.0` and `[::]`, and sends slowly on a local network. v0.1.0-beta.12
has the extra sockets.

- With them, a copy from a laptop to a server outside its own network hung
  after a change of Wi-Fi and back, in 3 of 3 runs. The client had finished
  its handshake, but the daemon never did, and each try took a minute to
  fail. Without them, 2 of 2 runs went on within 2 seconds. One hang came
  after a dropped connection with no change of address.
- The likely cause, not proved yet: the client starts the handshake on the
  socket bound to all addresses. Once it knows its own address it goes on
  from the socket bound to that address, so from another port, and the
  daemon drops those packets. On one local network it uses the second
  socket from the start, which is why the tests there passed.
- The code that picks the addresses stays. The sockets come back only when
  a test reproduces the hang, a fix passes it, and the change of Wi-Fi
  passes on a real laptop.

**Amendment, 2026-12-30: the extra sockets are on again, with the main
socket's port ([#1303](https://github.com/irsync-dev/irsync/issues/1303)).**
The cause above is now proved, by a test that hung each time
(`a_peer_outside_the_bound_networks_completes_the_handshake` in
`crates/irsync/tests/net.rs`) and by the daemon's packet log.

- In our iroh fork, a socket bound to one address gets the port of the
  socket bound to all addresses. The kernel hands a packet to the socket
  with the matching address, and to the other one when there is none. So
  the daemon sees one address and port, whichever socket the client uses.
- The alternative was to remember for each connection which socket it
  started on. That needs a lookup for every packet, and breaks when that
  socket's address goes away.
- Sharing a port needs `SO_REUSEADDR` on both sockets. iroh first checks
  with a plain socket that no other program has the port, and sets the
  option only for an endpoint that has such extra sockets: a client on a
  Mac, not a daemon.
- On the test Mac, with the daemon restarted in the middle of a copy and
  treated as outside the Mac's network: without the fix 3 of 3 copies hung
  until they gave up, with it 3 of 3 went on. 600 MB to a machine on the
  local network took 7.2 s, and 12.0 s without the extra sockets (medians
  of 3).
- On a real laptop (2027-01-01), copies of 200 MB went through a change of
  Wi-Fi and back, a sleep, and a VPN going up and down. After the sleep the
  client reconnected directly twice, the step that hung before, and went on
  both times. In the change of Wi-Fi back, the connection survived, so that
  run had no direct reconnect.

### 3. Use n0's relays only to connect; run the sync over a direct path unless asked (2026-12-01)

We will keep the relay's first job and drop its second, unless the user
asks for it ([#433](https://github.com/irsync-dev/irsync/issues/433), [#436](https://github.com/irsync-dev/irsync/pull/436)). The design was approved on
2026-12-01.

**The settings.** `--relay` on the command line, `relay` in `[defaults]`
and in a server's entry (`irsync server add --relay`), and `daemon.relay`
take:

| Value      | Relay used         | May the sync run over it?   |
| ---------- | ------------------ | --------------------------- |
| `connect`  | n0's public relays | no: only over a direct path |
| `transfer` | n0's public relays | yes                         |
| `disabled` | none               | (no relay; as before)       |
| a URL      | your own relay     | yes, but not over n0's      |

- `connect` is the default everywhere `default` was.
- `default` is refused wherever a relay is read: the flag, `config set`
  and loading `irsync.toml`. The message names the replacements:
  `relay "default" was renamed: use "connect" (n0's relays to connect,
  syncs only over a direct path) or "transfer" (syncs may also run over
  n0's relays)`.
- `transfer` behaves as `default` did, and `direct_timeout` does nothing
  for it.
- A URL is held back from n0's relays like `connect`. A client with its
  own relay can still end up on n0's when it dials a daemon whose home
  relay is n0's, and the rule is that only n0's relays are kept free of
  syncs. So `direct_timeout` applies to a URL too.
- When stdout is a terminal, the daemon's start banner shows
  `relay: connect (n0)` or `relay: transfer (n0)`. A daemon started by
  a service or a parent process prints no banner, so no relay line.
- `--direct-timeout=N` on the client, and `direct_timeout` in
  `[defaults]`, in a server's entry and in `[daemon]`, say how long to
  wait for a direct path. Default `15s`. Precedence as for the other dial
  settings: flag, server, `[defaults]`, built-in. `[daemon]` gets the key
  too, because the daemon waits on its own side. There is no daemon flag,
  as the daemon's other timeouts have none.

**What is held back, and what is not.** With `connect` or a URL, nothing
of a sync session after its `Hello` goes over n0's relays: no file list,
no checksums, no file data. These may still use the relay, because they
are small and are the relay's job: the QUIC and TLS handshake, iroh's own
path and hole-punching traffic, a `Hello` (the daemon has to read it to
tell a sync from the rest), the pull's `Probe`, `pair`'s check that the
daemon answers, admin commands, and listing a server's exports
(`irsync host:`). Listings and admin commands stay allowed because they
are small, and a user waiting for one would rather it worked. The client
still waits for a direct path before it sends a sync's `Hello`, so with
`connect` on both sides not even that crosses n0.

**Which relay counts as n0's.** The check is on the relay URL of the
selected path, not on "is it a relay". A path through one of n0's relays
is held back; a path through any other relay is allowed. This matters
when a `connect` client dials a daemon whose home relay is self-hosted:
that relay is fine. The design compared the URL against iroh's n0 relay
map. A fix on the same day (commit `818b10ae`) widened it: any relay host
that is `n0.iroh.link` or below it also counts as n0's. The exact list
missed n0's staging relays, relays added or renamed after a build, and
other spellings of the same host (a trailing dot, upper case), and a sync
could then run over one of them unchecked.

**The client.**

1. Connect as before.
2. Watch the selected path.
3. With `connect` or a URL, do not send the `Hello` until the selected
   path is direct, or through a relay that is not n0's.
4. If that does not happen within `direct_timeout`, close the connection
   and fail the run:

   ```text
   no direct path to myserver after 15s; n0's relays are used only to connect.
     Allow transfers over them with --relay transfer (the daemon must allow them too), or run a relay of your own and set it on both sides (--relay URL).
   ```

   This is a final error, not a reason to redial, unless the daemon has
   acknowledged a session in this run. Redialling would only wait another
   15 s for the same NAT.
5. When the direct path drops mid-sync and the selected path moves to
   n0's relay, close the connection at once, as if the network had
   dropped. The existing reconnect logic takes over: it redials and goes
   through steps 3 and 4 again for each attempt. A failed wait counts as
   a failed attempt, and the usual outage limit (`ReconnectOpts::max`)
   ends the run; running the command again resumes. Closing, rather than
   pausing the streams, is what keeps bytes from reaching n0, and it
   reuses tested code.

**The daemon: each side applies its own setting, and the stricter one
wins.** There is no protocol change. The pattern is the one
`pq_key_exchange = "require"` already used (`PQ_REQUIRED_CLOSE`,
[ADR-0035](ADR-0035-cryptography-and-key-exchange.md)).

- A daemon with `connect` or a URL reads the `Hello`. For a push or a
  pull, once the client's access to the path is checked, it waits until
  the selected path is direct or through a relay other than n0's, up to
  its own `direct_timeout`, before it answers. The access check comes
  first so that a client that may not have the path hears so at once.
  Other requests (listings, `Probe`, admin, the `pair` check) are
  answered at once. The wait does not count toward the daemon's wait for
  `Hello`.
- If no such path comes, the daemon closes the connection with
  `DIRECT_REQUIRED_CLOSE`.
- A client that sees that close does not redial, unless the daemon
  acknowledged a session earlier in this run (then step 5 applies).
- Mid-sync, the daemon closes the connection as the client does in
  step 5.
- An older client, which knows nothing of this, sees an ordinary closed
  connection. That was accepted during the beta.
- Only a daemon with `transfer` does not wait, so a `connect` client is
  then held back by its own side alone. A daemon with a URL waits like
  one with `connect`, but holds back only n0's relays.

**Left to the builder then:** where in the reconnect loop the wait goes
and how it shares the path stream; the close code's number and reason;
how the "is this n0's relay" check reads iroh's path information, and the
shape of the test hook that lets a local test relay count as n0's; the
wording of messages and docs.

What is true now, where the code settled or differs:

- The rule lives in `crates/irsync-engine/src/net/relay_guard.rs`: a path
  is `Direct`, `PublicRelay` or `OtherRelay`; `guard_for` gives a guard
  for `connect` and a URL and none for `transfer` and `disabled`. The
  test hook is `PublicRelays::with`, a list of URLs with no domain rule.
- `DIRECT_REQUIRED_CLOSE` is close code `2`, the code of a rejected
  connection and the same as `PQ_REQUIRED_CLOSE`, with the reason "this
  daemon allows syncs only over a direct path, and none was found; its
  owner can set relay to transfer or to a relay of their own"
  (`crates/irsync-engine/src/net/endpoint.rs`). The design sketched a
  client message of its own (`myserver allows syncs only over a direct
  path, and none was found`). What the client prints is the daemon's
  reason after `the daemon closed the connection:`.
- On a mid-sync move to n0's relay the client closes the connection and
  then lets the session run to its end, rather than dropping it (commit
  `92e2e8e1`). Dropping it skipped the session's error path: the index
  flush, the meter and the stop of its background tasks.
- "waiting for a direct path" is logged at info only when the first path
  seen is n0's relay, and at debug otherwise (commit `04f8595c`).
- The client's `--idle-timeout`, if set below the daemon's
  `direct_timeout`, gives up before the daemon can explain. The book says
  to keep it above.

## Consequences

### What gets better

- A daemon is reachable by its key alone, and its DNS and DHT records do
  not say where the machine is.
- irsync works with no internet: on one machine, on a LAN, behind a VPN.
  A parent process can start a daemon on port `0`, read where it
  listens, and dial it. The stress harness is built on exactly this
  (`crates/irsync-stress/src/daemon.rs`).
- With an address on the client and a specific `listen` on the daemon, a
  connection keeps to the path the user dialled.
- With default settings, sync data stays off a shared, free service. A
  daemon's owner can enforce that for every client.
- One `relay` key says everything; no two settings can contradict each
  other.

### What gets worse, or harder

- Two machines that cannot hole-punch no longer sync by default. Before
  2026-12-01 they synced slowly over n0's relay; now the sync stops
  after `direct_timeout` and the user must choose `transfer` or run a
  relay. The book's limitations page says so.
- `relay = "default"` in an old config or script is refused. That was
  chosen on purpose: loud beats quiet.
- Isolating a daemon takes six settings, one by one, because `listen`
  alone isolates nothing.
- A client given an address is bound to one local address per IP
  version. A second address of the same IP version that needs another
  local address may not be reachable, and a sync fails and redials when
  that local address goes away.
- A client that refuses relays finds a daemon only through mDNS or a
  given address, because the DNS and DHT records carry only a relay
  address.
- "No packets elsewhere" cannot be observed in a unit test. The tests
  check the endpoint's configuration instead.

### Risks

- **A few packets may still cross n0's relay.** iroh keeps the relay path
  open beside the direct one, so a few packets may cross n0 between a
  path change and irsync closing the connection, and iroh may resend a
  lost packet over the relay on its own. The maintainer accepted this:
  the bar is "almost none", and patching iroh to rule it out is not part
  of this work. The main case is closed since [#1169](https://github.com/irsync-dev/irsync/issues/1169): when iroh gave
  up a dead direct path after 15 s, noq resent the data in flight on the
  relay (about 7 KB) before irsync saw the switch. A guarded session now
  closes once its direct path has heard nothing for 10 s with only n0's
  relay left, and `tests/relay_fallback.rs` checks that no stream data
  crosses.
- **The n0 check depends on n0's naming.** A public relay of n0's outside
  `n0.iroh.link` and outside iroh's default list would not be held back.
- **Relay-only records rest on iroh's default.** irsync sets no address
  filter on the n0 DNS and DHT publishers; both default to relay-only
  records (checked against iroh 1.6.0 and
  iroh-mainline-address-lookup 0.6.1). No test of ours looks at a
  published record, so a changed default upstream would publish the
  daemon's IP addresses without anything failing.
- **iroh's in-band address exchange cannot be turned off.** The
  one-path behaviour rests on what each side binds. A change in iroh
  could undo it; the end-to-end test in `isolated_e2e.rs` would fail.
- **An endpoint whose first relay probe misses may stay off its relay
  for 20 to 26 s** ([#561](https://github.com/irsync-dev/irsync/issues/561), open, seen only in tests). With a 15 s
  `direct_timeout` this could matter to a real client; not confirmed.

### Open points

- [#385](https://github.com/irsync-dev/irsync/issues/385), open: a sync starts on the relay even when a direct path
  exists, and iroh's own warnings show in raw log format. Decision 3
  keeps the sync's data off n0 during that start, but does not answer why
  the first path is the relay, or whether the client could dial a direct
  address first.
- [#458](https://github.com/irsync-dev/irsync/issues/458), open: test a sync whose direct path drops and falls back to
  n0's relay. Two ways were named: teach the simulated network a relay
  path, or block only the direct UDP path between two local endpoints.
- [#561](https://github.com/irsync-dev/irsync/issues/561), open: whether the 20 to 26 s wait after a missed relay probe
  happens in real use.
- [#337](https://github.com/irsync-dev/irsync/issues/337), open: the book should explain the DNS lookup as plain DNS,
  including what a resolver sees.
- Parked on 2026-10-21 and not taken up: QUIC without iroh for local
  cases, and transports that are not IP, such as Unix domain sockets.
  irsync still reaches a daemon only through iroh.
- Why some links never go direct was a non-goal of the relay design.
  [#416](https://github.com/irsync-dev/irsync/issues/416), the case that raised it, was closed on 2026-12-04 by
  [#495](https://github.com/irsync-dev/irsync/pull/495): its slow Windows syncs came from Windows' coarse timer, not
  from the relay ([ADR-0010](ADR-0010-windows-port-and-platform-crate.md)).

## Impact

- **Users:** `relay` takes `connect` (default), `transfer`, `disabled` or
  a URL, as `--relay`, in `[defaults]`, per server and in `[daemon]`;
  `default` is refused. `direct_timeout` and `--direct-timeout` (`15s`).
  `dns`, `dht`, `mdns` keys and `--no-dns`, `--no-dht`, `--no-mdns`.
  `address` and `--address`; `listen`, `--listen` and `portmap` on the
  daemon. `--address` with `--relay` is refused, and so is `address`
  beside `relay` or a lookup key in one server table. A sync with no
  direct path now fails after 15 s where it used to run over the relay.
- **Wire protocol:** none. The ALPN stays `irsync/1`. The relay rule adds
  a close reason, not a message; an older client sees a closed
  connection.
- **Stored state:** new keys in `irsync.toml` only. A file with
  `relay = "default"` no longer loads; the message says what to write
  instead. Nothing rewrites the file.
- **Security:** the daemon's public records carry its relay address
  only. A relay forwards packets that are encrypted end to end and
  cannot read them. An address says where to knock, not whom to trust:
  the `EndpointId` is still required and checked. In isolated mode
  neither n0 nor a gateway learns of the connection.
- **Platforms:** none specific. The `relay_guard` tests were flaky on
  Windows CI ([#479](https://github.com/irsync-dev/irsync/issues/479)), a test set-up problem, fixed in [#556](https://github.com/irsync-dev/irsync/pull/556).
- **Dependencies:** iroh with its `portmapper` feature,
  `iroh-mainline-address-lookup` and `iroh-mdns-address-lookup`. The
  relay tests use iroh's `test-utils` feature as a dev-dependency for a
  local relay; [#436](https://github.com/irsync-dev/irsync/pull/436) added three `skip` entries to `deny.toml` for
  what it pulls in (`getrandom` 0.2, `windows-sys` 0.52, `synstructure`
  0.13).
- **Performance:** the throughput target applies to direct paths. A
  relayed path runs at whatever rate the relay gives; no target was set
  for it, and the designs record no measurement.
- **Documentation:** `book/src/how-to/direct-and-relay.md` (the recipes,
  "Keep to one path"), `book/src/explanation/connections.md` and
  `book/src/explanation/networking.md` (the two jobs of a relay),
  `book/src/reference/limitations.md` ("Syncs need a direct path by
  default"), `book/src/reference/configuration.md` and
  `book/src/reference/command-line.md`, and `docs/PRODUCT.md`. The
  `CHANGELOG.md` needs an Upgrading entry at the next release: `default`
  is gone and the new default is stricter.

## Implementation

All three decisions are built. Where the code is:

- Endpoint building, for client and daemon: `build`,
  `client_endpoint_opts`, `daemon_endpoint_opts` and
  `EndpointOpts::isolated` in `crates/irsync-engine/src/net/endpoint.rs`.
- One dial's settings and their precedence, including the refusal of
  `--relay` with addresses: `crates/irsync-engine/src/config/dial.rs`.
  The `Relay` type and the `listen` checks:
  `crates/irsync-engine/src/config/settings.rs`.
- Isolated mode on the client: `connect` in
  `crates/irsync-client/src/connect.rs`, with `source_binds` in
  `crates/irsync-engine/src/net/addr.rs`.
- The relay rule: `crates/irsync-engine/src/net/relay_guard.rs`, the
  client's wait and `close_on_public` in
  `crates/irsync-engine/src/session/reconnect.rs`, and the daemon's wait
  in `crates/irsync-daemon/src/daemon.rs`.
- The daemon's start-up lines and its banner:
  `crates/irsync-daemon/src/daemon.rs`.

History: the isolated mode was built on 2026-10-21, before the project
used pull requests (commits `7b85be79`, `3c6463bc`, `70e03775`,
`ecae1f92`, `28e8c402`, `a020fc63`). The one-path fix is [#7](https://github.com/irsync-dev/irsync/pull/7). The
settings clean-up is [#309](https://github.com/irsync-dev/irsync/pull/309) and [#303](https://github.com/irsync-dev/irsync/pull/303). The relay rule is
[#436](https://github.com/irsync-dev/irsync/pull/436).

### How we know it works

- `crates/irsync/tests/isolated_e2e.rs` starts the real `irsync daemon`
  with `--listen 127.0.0.1:0`, parses the two kinds of stdout line, runs
  the real `irsync` with `--address` against it and checks the sync. This
  is the shape the stress harness uses. A second test checks iroh's
  hole-punching event and fails if the client offers any address other
  than `127.0.0.1`; it failed before [#7](https://github.com/irsync-dev/irsync/pull/7). On a machine with only
  loopback it passes either way.
- Unit tests check that a client with addresses, and a daemon built from
  the isolated config, have no relay, no lookup and no port mapper
  configured. This stands in for "no packets elsewhere".
- `crates/irsync/tests/relay_guard.rs` runs against iroh's test relay: a
  `connect` client with only n0's relay fails after the timeout; another
  relay is accepted; an unguarded client syncs over the relay; a
  `connect` daemon refuses a relayed push, refuses an unknown path before
  waiting, and answers a listing over the relay; that refusal, before any
  session was acknowledged, is final for a guarded client; a `transfer`
  daemon lets a relayed push through; on loopback a guarded client runs
  as before.
- Unit tests in `relay_guard.rs` and `session/reconnect.rs` cover the
  classification, the wait and the close. Config, command-line and reload
  tests cover the four values, the refusal of `default` and the
  precedence of `direct_timeout`.
- Four `relay_guard` tests once timed out together on `windows-latest`
  ([#479](https://github.com/irsync-dev/irsync/issues/479)). iroh picks a home relay from a network report whose relay
  probe has 3 s to answer; when it misses, the next report comes 20 to
  26 s later, past the tests' 10 s. With the test relay stalled for 4 s
  an endpoint came online after 27.8 s, against 0.25 s normally.
  [#556](https://github.com/irsync-dev/irsync/pull/556) makes the tests ask for a new report every 2 s; the endpoint
  then comes online after about 4.2 s.
- `tests/relay_fallback.rs` covers the mid-sync loss of the direct path
  end to end ([#458](https://github.com/irsync-dev/irsync/issues/458)): a netsim switchboard stands in for the direct
  path beside the test relay, and the test cuts it.

### When to revisit

- iroh gains a way to turn the in-band address exchange off, or to close
  the relay path once a direct one exists. Then "Keep to one path" and
  the "few packets" risk can be settled properly.
- n0 changes how its relays are named or offered, or asks for different
  treatment of bulk traffic.
- [#385](https://github.com/irsync-dev/irsync/issues/385) finds why a session starts on the relay.
- [#561](https://github.com/irsync-dev/irsync/issues/561) shows the relay probe wait in real use; `direct_timeout`'s
  15 s would then need another look.
- The fork-a-receiver local mode is taken up: that is the moment to weigh
  QUIC without iroh, or Unix domain sockets.

## References

- [#24](https://github.com/irsync-dev/irsync/issues/24): the project's goal; "no open ports" is why discovery and
  relays exist at all.
- [#433](https://github.com/irsync-dev/irsync/issues/433) and [#436](https://github.com/irsync-dev/irsync/pull/436): the relay rule and its build.
- [#385](https://github.com/irsync-dev/irsync/issues/385), [#416](https://github.com/irsync-dev/irsync/issues/416) and [#495](https://github.com/irsync-dev/irsync/pull/495): the observations of rate-limited
  relay traffic that led to it, and what [#416](https://github.com/irsync-dev/irsync/issues/416) turned out to be.
- [#7](https://github.com/irsync-dev/irsync/pull/7): keeping `--address` to the dialled path.
- [#293](https://github.com/irsync-dev/irsync/issues/293), [#309](https://github.com/irsync-dev/irsync/pull/309) and [#303](https://github.com/irsync-dev/irsync/pull/303): the clean-up that gave the relay
  one key and the lookups one shape.
- [#458](https://github.com/irsync-dev/irsync/issues/458), [#479](https://github.com/irsync-dev/irsync/issues/479), [#556](https://github.com/irsync-dev/irsync/pull/556), [#561](https://github.com/irsync-dev/irsync/issues/561): testing the relay rule.
- [#337](https://github.com/irsync-dev/irsync/issues/337): the DNS lookup, still to be explained in the book.
- [ADR-0001](ADR-0001-sessions-that-outlive-connections.md),
  [ADR-0003](ADR-0003-zero-config-single-config-file.md),
  [ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md),
  [ADR-0020](ADR-0020-stress-harness.md),
  [ADR-0035](ADR-0035-cryptography-and-key-exchange.md): the neighbours
  named above.
- `book/src/how-to/direct-and-relay.md` and
  `book/src/explanation/connections.md`: what a user reads.

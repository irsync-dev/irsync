# ADR-0058: Show how full the UDP buffers are, on both sides

- **Status:** Accepted
- **Date:** 2026-12-20
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-platform`, `irsync-engine`, `irsync-cli`, `irsync-proto`, `area:client`, `area:network`, `area:protocol`
- **Issues:** [#382](https://github.com/irsync-dev/irsync/issues/382)
- **Supersedes:** the rule in [ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md) that every change to the messages bumps `PROTOCOL_VERSION`

## Summary

The live block (`-P`) gets a `udp` line: how full the UDP receive buffer
is on this machine and on the server, its peak, and the packets the kernel
dropped because it was full. `-vv` adds the peaks and drops to the
session summary. The server's figures travel in an optional field of
`Heartbeat`, without a new protocol version.

## Context

- A full receive buffer made a long-distance push three times slower
  ([#375](https://github.com/irsync-dev/irsync/issues/375)). irsync warns
  when a kernel caps the buffers, but whether they fill up during a sync
  shows only outside irsync: in `ss -uamp`, or the kernel's counters.
- The sockets belong to iroh's `netwatch`, so irsync cannot ask them
  directly. The kernel reports them by address or by descriptor.
- All sessions of a daemon share its sockets. The kernel counts per
  socket, and a dropped packet never reaches irsync, so the figures cannot
  be split by session.

### Requirements

- Must: show fill, peak and drops for both machines while a sync runs.
- Must: never show another program's drops as irsync's.
- Must: releases that speak protocol 14 keep working with each other.
- Should: cost well under 1% of a core.

### Out of scope

- FreeBSD and Windows. FreeBSD is built but never tested (ADR-0043);
  Windows reports no fill. Their side of the line is left out.
- Send buffers: a full one slows the sender down but loses nothing.

## Options considered

### Where the figures come from

- **Linux: `/proc/net/udp` and `udp6`, by local address (chosen).** They
  hold each socket's queued bytes and drops. One read of both took 0.3 ms
  on a desktop. The queued bytes count the kernel's bookkeeping too, in the
  same unit as the doubled `SO_RCVBUF`, so the share is exact.
- **Linux: `SO_MEMINFO`.** Exact too, but needs the socket's descriptor.
- **macOS: `proc_pidfdinfo` on this process's own sockets (chosen).** It
  gives the bytes queued and the limit, but no drops. The only drop count
  (`net.inet.udp.stats`) is for the whole machine, so macOS shows none.

### How the server's figures reach the client

- **An optional field in `Heartbeat` (chosen).** It goes out every 500 ms
  while a side is busy, and carries the far side's progress already.
- **A message or stream of its own.** More protocol for the same figures.

### The protocol version

- **Bump it to 15, as the rule says.** The daemon refuses a client of
  another version, so every installed beta would have to be upgraded on
  both sides at once, for figures that are only shown.
- **Keep 14 (chosen).** A peer that does not know an optional field skips
  it. `SyncRequest.modify_window` (ADR-0053) was added this way too.

## Decision

We will sample the receive buffers every 100 ms on both sides, send the
server's figures in `Heartbeat.udp`, and show them in a `udp` line.

One thread per process takes the samples, for all its sessions, so a
daemon with many sessions reads once per sample, and the figures keep
coming when the async runtime is too busy to empty the socket, which is
when they matter. It runs only while a session does. Each session has its
own peak and counts drops from its own start.

The rule for the protocol version becomes: a new optional field needs no
new version when a peer that does not know it can safely ignore it. Any
other change still does.

## Consequences

### What gets better

- A sync held up by full buffers says so, and on which machine.
- A harmless addition to the protocol no longer locks out older releases.

### What gets worse, or harder

- Whoever adds a field must decide whether ignoring it is safe.
- With several syncs on one daemon, each shows their combined fill and
  drops. A client can tell from them that the daemon is busy with others.

### Risks

- A spike shorter than 100 ms can be missed in the fill. On Linux its
  drops are still counted.
- A session shorter than a heartbeat interval shows nothing for the
  server, and drops after the last heartbeat are missing.
- While a socket is closed, after a network change it could not be bound
  again for, the fill reads 0%. The figures return once it is bound.

## Impact

- **Users:** one more line in the live block; more on the `network` line
  of `-vv`.
- **Wire protocol:** `Heartbeat.udp = 6`, sent by a daemon. Still 14.
- **Security:** see the shared figures above; nothing names another client.
- **Platforms:** Linux (fill and drops), macOS (fill).
- **Performance:** about 0.3% of a core while a sync runs.
- **Documentation:** `command-line.md`, `telemetry.md`,
  `troubleshooting.md`, `protocol.md`, and the man page.

## Implementation

- `udp_socket_use` in `crates/irsync-platform/src/unix/udp.rs`.
- `UdpWatch` in `crates/irsync-engine/src/net/udp_watch.rs`.
- `Event::UdpBuffers`; `Live::udp`; `udp_line` in `render.rs`.

### How we will know it works

- A test fills a real socket and reads it back, on Linux and macOS.
- Unit tests of the peak, the drop count and the rendering, and an
  end-to-end run in which the client receives the server's figures.

### When to revisit

- When FreeBSD is tested, or when iroh gives access to its sockets.

## References

- [#375](https://github.com/irsync-dev/irsync/issues/375),
  [ADR-0024](ADR-0024-performance-and-durability-defaults.md), decision 10.

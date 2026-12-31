# ADR-0077: Warn about capped UDP buffers only when packets were dropped

- **Status:** Accepted
- **Date:** 2026-12-30
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-platform`, `irsync-engine`, `irsync-cli`, `area:client`, `area:network`, `area:platform`
- **Issues:** [#1355](https://github.com/irsync-dev/irsync/issues/1355)
- **Pull requests:** [#1373](https://github.com/irsync-dev/irsync/pull/1373)
- **Supersedes:** in [ADR-0024](ADR-0024-performance-and-durability-defaults.md), decision 10, the goal that the client warns at the start of a sync; in [ADR-0058](ADR-0058-udp-buffer-use-in-the-live-block.md), that macOS shows no drops and FreeBSD is left out

## Summary

The client no longer warns at the start of every sync that a kernel caps
the UDP buffers. It warns when that machine has also dropped packets
because its buffer was full: once per machine per run, at the first drop.
To know that on every system, macOS and FreeBSD get a drop count too, from
the machine-wide counter, taken only while irsync's own buffer is nearly
full.

## Context

- Since ADR-0024, decision 10, a client prints five lines at the start of
  each sync when its kernel or the server's grants less than the 7 MiB
  irsync asks for. Linux's default limit is 208 KiB, so most machines
  warn.
- Many people cannot raise the limit: no root on a shared host, a
  container, a NAS, a server someone else runs. They get the warning on
  every run ([#1355](https://github.com/irsync-dev/irsync/issues/1355)).
  Only `-q` hides it, with every other warning.
- The cap costs time only on a link with a long round trip. On a short
  one the buffer never fills, and the warning is a false alarm.
- Since ADR-0058, both sides sample their receive buffers every 100 ms
  (`UdpWatch` in `crates/irsync-engine/src/net/udp_watch.rs`). The daemon
  sends its figures in `Heartbeat.udp`, with an optional `dropped`. The
  client gets both as `Event::UdpBuffers`.
- What the systems report today
  (`crates/irsync-platform/src/unix/udp.rs`):

  | System | Fill | Drops |
  | --- | --- | --- |
  | Linux | yes | yes, per socket, from `/proc/net/udp` |
  | macOS | yes, `proc_pidfdinfo` | no |
  | FreeBSD | no | no |
  | Windows | no | no; it caps nothing and never warns |

- What macOS and FreeBSD could report, from their kernel sources (read on
  2026-12-30, not yet run):
  - Neither counts drops per socket where a program can read them. On
    FreeBSD, `SO_RERROR` reports an overflow as a failed read, which would
    break a socket that belongs to iroh. On macOS, the drop tracing needs
    root.
  - Both count them for the whole machine: `udps_fullsock` in the
    `net.inet.udp.stats` sysctl, readable without root. It is the eighth
    64-bit field on FreeBSD (`sys/netinet/udp_var.h`) and the seventh
    32-bit field on macOS (`bsd/netinet/udp_var.h`).
  - FreeBSD gives the fill of a socket by its descriptor: `FIONREAD` for
    the bytes queued and `SO_RCVBUF` for the limit. The process's
    descriptors are listed by the `kern.proc.filedesc` sysctl.
- The sockets belong to iroh's `netwatch`. irsync finds them by the
  address they are bound to and may read them, but must not change them.

### Requirements

- Must: no warning in a sync that dropped no packet for a full buffer.
- Must: a capped machine that drops packets is named, with the fix, once
  per machine per run.
- Must: the same rule on Linux, macOS and FreeBSD.
- Must: nothing remembered between runs, and no new flag or config key.
- Must: another program's drops alone never cause the warning.
- Should: the warning comes while the sync runs, not only at its end.

### Out of scope

- The daemon's log line at startup. It comes once per start, for the
  person who runs the daemon, and stays as it is.
- Changing kernel settings for the user. irsync never runs `sudo`.
- Send buffers: a full one slows the sender down but loses nothing.
- Windows, which caps no UDP buffer.

## Options considered

### Option 1: A setting that turns the warning off

A config key, and a line in the warning that names it.

- **Good:** predictable; small.
- **Bad:** everyone who cannot fix the limit has to find and set it. The
  false alarm on short links stays for everyone else. Once it is off, a
  sync that really suffers says nothing.
- **Cost to build:** small; `irsync-engine` (config), `irsync-cli`, the book.
- **Cost to reverse:** a config key to keep or to refuse later.

### Option 2: Show it once, then remember

The full warning the first time, per machine and limit, noted in the
state directory. Later runs say nothing, or one short line.

- **Good:** no action needed.
- **Bad:** a new state file and its rules: what it is keyed on, when it
  is forgotten, what a script sees on the first run and not on the
  second. Still a false alarm on short links, once.
- **Cost to build:** medium; `irsync-engine`, `irsync-cli`, the book.
- **Cost to reverse:** a state file to clean up.

### Option 3: Warn only when the machine dropped packets (chosen)

Nothing at the start. The client warns when a capped machine reports its
first dropped packet.

- **Good:** no state, no setting. Silent where the cap does no harm, and
  loud where it does. Each run stands for itself.
- **Bad:** the warning comes after the first loss. Someone on a long link
  who cannot fix the limit still sees it in every sync that drops; it is
  true then, and `-q` hides it. macOS and FreeBSD need a drop count first.
- **Cost to build:** medium; mostly `irsync-platform`.
- **Cost to reverse:** small: warn at the start again.

### Where macOS and FreeBSD get their drops

- **Fill alone: warn at 100% full.** Works on macOS today. A full buffer
  is not yet a lost packet, and a short burst between two samples is
  missed.
- **QUIC's count of lost packets.** The same on every system, but packets
  are lost on the way for many reasons, so it warns wrongly.
- **The machine-wide counter, while the own buffer is nearly full
  (chosen).** At each sample the counter is read as well. Its rise since
  the last sample counts as this socket's drops only when the socket was
  nearly full at that sample or the one before.

### Comparison

| Requirement | A setting | Once, remembered | Only on drops |
| --- | --- | --- | --- |
| Silent when nothing was lost | no | after the first run | yes |
| Warns when it costs time | until turned off | first run only | yes |
| No state, no setting | a setting | a state file | yes |

## Decision

We will print the UDP buffer warning only for a machine whose kernel caps
the buffers and which has dropped packets for a full buffer in this sync.

- **The rule.** The client keeps each machine's probe (its own, and the
  server's from `HelloAck.socket_buffers`) without printing anything. On
  the first `Event::UdpBuffers` for a capped machine with `dropped` above
  zero, it prints that machine's warning, once per run. Not under `-q`.
- **The text.** As today, with the count in the first line, for example:
  `the kernel on myserver limits UDP buffers to 208 KiB and has dropped
  1,240 packets; irsync asks for 7 MiB.` The exact words are the
  builder's.
- **macOS.** `udp_socket_use` also reads `udps_fullsock`. `UdpWatch`
  counts its rise as the socket's drops when the socket was nearly full
  at this sample or the last one. "Nearly full" starts at half full and
  is set by the test on a real Mac.
- **FreeBSD.** `udp_socket_use` finds the process's UDP sockets by
  address, reads their fill with `FIONREAD` and `SO_RCVBUF`, and the
  counter as on macOS.
- **With several sockets** (IPv4 and IPv6), the fullest one decides
  whether a rise counts, as it decides the fill today.
- **A machine that reports no drop count.** When a capped machine's
  first figures carry no `dropped` (an older daemon on macOS, or a
  counter that cannot be read), the client prints today's warning then.
  It cannot tell whether the cap hurts, and saying nothing would hide a
  real problem. A system that reports no figures at all (a Unix other
  than Linux, macOS and FreeBSD) never warns; irsync is not built for
  one.
- **The daemon** logs its own probe at startup and on a reload, as before.

The setting lost because it leaves the false alarm in place and puts the
work on the user. Remembering lost because it adds state for a warning
that is still wrong on a short link.

## Consequences

### What gets better

- A sync over a short link, or one that loses nothing, prints no warning,
  whatever the kernel's limit.
- The warning means something: this machine lost packets in this sync.
- The `udp` line of `-P` and the `network` lines of `-vv` show drops on
  macOS and FreeBSD too, and FreeBSD gets its fill.

### What gets worse, or harder

- Nobody learns of the cap before it costs them. The book's tuning
  section has to say so for those who plan a long-distance sync.
- The warning can appear in the middle of a sync's output.
- On macOS and FreeBSD the drop count is an estimate, and the book has to
  say so.

### Risks

- **Another program's drops are counted as irsync's**, when both happen in
  the same 100 ms and irsync's buffer is nearly full. Then irsync is at
  the edge of dropping too, so the warning is not far wrong.
- **Drops are missed** when the buffer fills and empties between two
  samples. A link that suffers does so for longer than 100 ms. The test
  on a Mac sets the threshold.
- **A session shorter than a heartbeat** shows nothing about the server
  (ADR-0058). Such a sync is too short to suffer.
- **The offset of `udps_fullsock` changes** in a later macOS or FreeBSD.
  The read reports no drops when the kernel's answer is too short to hold
  the field; the client then warns at the start, as today. A field that
  moved within a longer answer would not be noticed: the overfilled-socket
  test, which expects the counter to rise, is what catches that.
- **FreeBSD is not tested by CI** (ADR-0043). The overfilled-socket test
  joins the tests `freebsd-vm.sh` runs in the VM
  ([#1304](https://github.com/irsync-dev/irsync/issues/1304)).

## Impact

- **Users:** the warning moves from the start of a sync to its first
  dropped packet, and is gone from syncs that drop none. No new flag or
  key. Exit codes do not change.
- **Wire protocol:** none. `Heartbeat.udp.dropped` exists and is optional;
  macOS and FreeBSD daemons now fill it in.
- **Stored state:** none.
- **Security:** the counter is the machine's total, read without root. It
  is never shown or sent on its own, only the part counted as irsync's.
- **Platforms:** macOS and FreeBSD gain code in
  `crates/irsync-platform/src/unix/udp.rs`. Linux and Windows are as
  before.
- **Dependencies:** none.
- **Performance:** one more sysctl read per 100 ms on macOS and FreeBSD,
  while a session runs.
- **Documentation:** "Tune the kernel for long-distance links" in
  `book/src/how-to/troubleshooting.md`, `command-line.md` and the man
  pages, `networking.md`, `protocol.md`, `performance.md`, and
  `CHANGELOG.md`.

## Implementation

- `irsync-platform`: the counter on macOS; fill and counter on FreeBSD.
- `irsync-engine`: `UdpWatch` turns the counter into drops.
- `irsync-cli`: `warn_buffers` in `crates/irsync-cli/src/cli/progress.rs`
  waits for the first drop.
- The book and the man pages.
- Straight in, without a flag.

### How we will know it works

- Unit tests of the rule in `UdpWatch`: a rise with a full buffer counts,
  a rise with an empty one does not.
- The overfilled-socket test of `udp.rs` expects drops on macOS and
  FreeBSD as on Linux, and runs in the FreeBSD VM.
- `crates/irsync/tests/udp_buffers_e2e.rs` and `progress.rs`: capped
  without drops prints nothing; capped with drops prints the warning
  once; capped with no drop count prints it at the first figures.

### When to revisit

- When iroh gives access to its sockets, or a system counts drops per
  socket.
- When people report a slow long-distance sync that printed no warning.

## References

- [#1355](https://github.com/irsync-dev/irsync/issues/1355): the
  complaint.
- [ADR-0024](ADR-0024-performance-and-durability-defaults.md), decision
  10: the warning, and the measurements behind it.
- [ADR-0058](ADR-0058-udp-buffer-use-in-the-live-block.md): the samples
  and `Heartbeat.udp`.
- XNU, `bsd/netinet/udp_var.h` and `udp_usrreq.c`; FreeBSD,
  `sys/netinet/udp_var.h`, `udp_usrreq.c` and `sys/kern/sys_socket.c`:
  where `udps_fullsock` is counted and how the fill is read.

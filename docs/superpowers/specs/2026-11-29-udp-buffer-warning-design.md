# Warn when the kernel caps irsync's UDP buffers

Issue: #375. Date: 2026-11-29.

## Why

iroh's `netwatch` (0.20.2) asks for a 7 MiB receive and send buffer on
each UDP socket irsync uses. Linux caps a request above
`net.core.rmem_max` / `wmem_max` without an error, and Debian's default is
208 KB. On a 143 ms link that made a 2.5 GB push take 9m47s instead of
3m12s, with the receiver dropping ~22,000 packets (A/B test in #375).
Nothing told the user. They should learn it from irsync, on the machine
they type on, for both machines.

## Goals

- At the start of a sync, the client prints a clear warning when its own
  kernel, or the daemon's, gave less buffer than irsync asks for.
- The warning names the machine (this client, or the server by the name
  typed) and the exact commands that fix it there.
- The daemon logs the same at startup, for its operator.
- The book explains the limit, the fix, and how to keep it after a reboot.

## Non-goals

- Changing the kernel settings for the user. irsync never runs `sudo`.
- Fixing the daemon's receive path, which still drops ~11,000 packets at
  7 MiB. That is a separate question.
- A setting to silence the warning. `-q` already hides warnings.

## Anti-goals

- A warning on a machine whose buffers are fine. A false alarm teaches
  people to ignore it.
- A warning per session or per file. Once per machine per run.

## Approaches

- **A. Read the kernel settings** (`/proc/sys/net/core/rmem_max` and
  `wmem_max`) and compare them with 7 MiB. Simple, but Linux only, and the
  number is copied from netwatch.
- **B. Probe with a socket of our own** (picked). Open a UDP socket, ask for
  the size netwatch asks for, and read back what the kernel granted. That is
  exactly what irsync's real sockets get, the same way on Linux, macOS and
  FreeBSD, and it needs no knowledge of sysctl names to detect the cap.

The user picked B.

## Design

**Probe.** A function opens an IPv4 UDP socket with `socket2` (already in
the tree, 0.6), sets `SO_RCVBUF` and `SO_SNDBUF` to `REQUESTED` (7 MiB,
the value of netwatch's `SOCKET_BUFFER_SIZE`, with a comment that pins it
there), and reads both back. Linux reports twice what it reserved, so the
read-back is halved there. A `set` that fails (macOS and FreeBSD refuse a
size above `kern.ipc.maxsockbuf`) counts as capped, with the current size
read back. Windows: no probe, no warning. Result: granted receive and send
bytes, and the OS.

**Client.** Probes once per run, before the first session. If either size is
below `REQUESTED`, it prints, unless `-q`, one warning on stderr in the
existing `irsync: warning:` form.

**Daemon.** Probes once at startup, at the same moment its real sockets are
bound, so the probe and the sockets see the same limits. It logs a warning if
capped, and it puts the result in `HelloAck` as a new message field, for
example `SocketBuffers socket_buffers = 6` (receive, send, OS). The protocol
may change: there are no users to stay compatible with. The client warns once
per daemon per run.

**Warning text.** One short paragraph per machine, in the book's style. For
example, on Linux:

```text
irsync: warning: the kernel on aragorn limits UDP buffers to 208 KiB; irsync asks for 7 MiB.
irsync: warning: on a link with a long round trip, such as across an ocean, that loses packets and slows the sync down. To fix it on aragorn:
irsync: warning:   sudo sysctl -w net.core.rmem_max=16777216 net.core.wmem_max=16777216
irsync: warning:   then restart the daemon (irsync pair aragorn, or systemctl --user restart irsync)
irsync: warning: see "Tune the kernel for long-distance links" in the manual
```

For this client the restart line is left out. On macOS and FreeBSD the
command is `sysctl kern.ipc.maxsockbuf=...`. A fix-size of 16 MiB leaves
room for the kernel's bookkeeping above 7 MiB.

**Docs.** A how-to section, "Tune the kernel for long-distance links": what the
warning means, the commands per OS, and how to keep them after a reboot
(`/etc/sysctl.d/` on Linux, `/etc/sysctl.conf` on macOS and FreeBSD).
`reference/protocol.md` gets the new `HelloAck` field.

## Left to the builder

- Exact names, the message layout and where the probe lives (likely
  `crates/irsync/src/net/`).
- How tests force a capped result: an injectable probe result, since CI can't
  lower kernel limits. Tests cover the Linux halving, the failure path, the
  warning text, that `-q` hides it, and that a daemon's capped result reaches
  the client through `HelloAck`.
- Which book page holds the new section (my call: `how-to/troubleshooting.md`
  or a page of its own next to it), and whether it goes into the man page
  chapters in `tools/build-man.sh`.

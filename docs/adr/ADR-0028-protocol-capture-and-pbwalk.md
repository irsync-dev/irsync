# ADR-0028: Make the protocol visible: a message trace, capture files, a key log and pbwalk

- **Status:** Accepted
- **Date:** 2026-11-14
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `pbcap`, `pbwalk`, `irsync-proto`, `irsync-engine`, `irsync-cli`, `irsync-daemon`, `area:protocol`, `area:fileset`, `area:telemetry`
- **Issues:** [#224](https://github.com/irsync-dev/irsync/issues/224), [#226](https://github.com/irsync-dev/irsync/issues/226), [#231](https://github.com/irsync-dev/irsync/issues/231), [#233](https://github.com/irsync-dev/irsync/issues/233), [#235](https://github.com/irsync-dev/irsync/issues/235), [#470](https://github.com/irsync-dev/irsync/issues/470), [#565](https://github.com/irsync-dev/irsync/issues/565)
- **Pull requests:** [#6](https://github.com/irsync-dev/irsync/pull/6), [#8](https://github.com/irsync-dev/irsync/pull/8), [#220](https://github.com/irsync-dev/irsync/pull/220), [#227](https://github.com/irsync-dev/irsync/pull/227), [#230](https://github.com/irsync-dev/irsync/pull/230), [#236](https://github.com/irsync-dev/irsync/pull/236), [#243](https://github.com/irsync-dev/irsync/pull/243), [#268](https://github.com/irsync-dev/irsync/pull/268), [#294](https://github.com/irsync-dev/irsync/pull/294), [#409](https://github.com/irsync-dev/irsync/pull/409), [#431](https://github.com/irsync-dev/irsync/pull/431)
- **Supersedes:** none

This ADR is written after the fact. Its sources are three design
specifications that no longer exist:
`docs/superpowers/specs/2026-11-14-protocol-observability-design.md`,
`docs/superpowers/specs/2026-11-22-pbwalk-design.md` and
`docs/superpowers/specs/2026-11-22-pbwalk-hex-dump-design.md`, together
with the issues and pull requests that carried them out. It covers how a
contributor can watch irsync's protocol: the "Networking" page of the
book, the text trace, the capture file that Wireshark opens, the TLS key
log, and `pbwalk`, the tool that says where every byte of a capture
goes. Where the code has moved on since, the text says so, and says what
is true today.

## Summary

irsync gives contributors four ways to see its protocol. A text trace
prints every message to the log. A capture file holds every message in a
form that Wireshark, as installed, decodes with no plugin. A key log lets
Wireshark decrypt the real QUIC packets. And `pbwalk` reads a capture
and lists every protobuf field with its exact size in bytes, then adds up
the totals. All of it costs nothing when it is off, never records file
content, and rides on one small wire change: the frame length prefix
became a protobuf varint.

## Context

In November 2026 a contributor who opened irsync found a precise but
dense protocol reference, `book/src/reference/protocol.md`, and no way
to watch the protocol run. Nearly every message passed through two
functions, `write_msg` and `read_msg` in the frame module (then
`crates/irsync/src/net/frame.rs`, today
`crates/irsync-engine/src/net/frame.rs`), and nothing printed them. One
exception was `read_frame` in the session engine, which read the
daemon's reply to `Hello` as raw bytes and assumed a 4-byte prefix.

The readers in mind were mostly learning how irsync works, and sometimes
debugging it. They should be able to:

- read one page that explains the network stack from the bottom up, and
  ties each piece to the iroh facility and the standard (RFC) behind it;
- turn on a trace and see the full protobuf conversation of a session,
  with whatever session context is already at hand;
- open a session in Wireshark, as installed, with no plugin, and use its
  filters, flow graph and conversation views;
- capture the real QUIC packets and have Wireshark decrypt them.

A week later, on 2026-11-22, a second question came up
([#231](https://github.com/irsync-dev/irsync/issues/231)): where exactly does every byte of a session go? Which
messages, which fields, how much is payload and how much is protobuf's
own tags and lengths? The trace and the capture both show values. Neither
shows sizes or adds anything up. That made it hard to say what a protocol
change saves.

The same day a third need followed ([#235](https://github.com/irsync-dev/irsync/issues/235)): `pbwalk` listed every
field with its size, but not the bytes themselves. To check a field
against what is really in the capture, one had to open the file in
another tool and find the place by hand.

### Constraints that were not ours to change

- **No backward compatibility was needed.** There were no users yet; the
  protocol and the state files could change freely.
- **Wireshark's protobuf decoder** (checked against Wireshark master in
  November 2026, `epan/dissectors/packet-protobuf.c`) does not split a
  stream at length prefixes and is not registered for TCP. It only
  decodes a message that something else has already cut out. It picks the
  message type from gRPC, a UDP port mapping, an HTTP URI mapping or,
  last, the `protobuf.default_type` preference. It loads `.proto` files
  from the `protobuf.search_paths` table.
- **Wireshark's QUIC decoder** decrypts with a key log, was read as
  understanding the multipath drafts 07 to 15 (the check of the key log
  later showed that Wireshark 4.6 does not know the multipath frames
  `noq` sends; see "How we know it works"), and hands stream data on
  only for ALPNs it knows (`h3`, `doq`, `roq` and so on). `irsync/1` is not one of
  them, and there is no setting for it.
- **Wireshark refuses a packet larger than 256 KiB.** Several irsync
  messages could be larger at the time: a `ChunkListPart` of 32,768
  records (about 1.5 MiB), a `NeedChunks` of 2^18 indices (about
  768 KiB), a `DataChunk` (up to 1 MiB of data), and possibly a
  `SessionDone` with its capped lists. Today `ChunkListPart` is
  `ChunkListStart` and `ChunkListMore`, still with up to 32,768
  records each, and `NeedChunks` still carries up to 2^18 indices, so
  the same messages pass the limit. The limits are in "Constants" of
  `book/src/reference/protocol.md` and in
  [ADR-0013](ADR-0013-bounded-queues-and-peer-limits.md).
- **Wireshark decodes a nested message only when the `.proto` names its
  type.** Tested with tshark 4.6.4: a payload carried as
  `google.protobuf.Any` shows as raw bytes, and no setting changes that.
  So the capture's record must keep naming irsync's messages.
- **`prost-reflect` does not report byte offsets when it decodes.** A
  tool that counts bytes needs its own walker over the encoded bytes.
- `protox` (reads `.proto` files without `protoc`) and
  `prost-reflect` (message definitions at run time) were already
  workspace dependencies. No new dependency was expected for `pbwalk`.
- The repository's rules apply: `#![forbid(unsafe_code)]`, the workspace
  lints, `tools/ci.sh check`, and work through a pull request.

### Requirements

For the trace, the capture and the key log (2026-11-14):

- Must: a book page "Networking" that explains the stack layer by layer
  and maps iroh's facilities to concepts and RFCs.
- Must: a text trace of every message sent and received, in full, tagged
  with session context, through the existing logging.
- Must: a capture file in pcapng format that stock Wireshark decodes with
  two settings passed on its command line.
- Must: TLS key logging through `SSLKEYLOGFILE`, so Wireshark can
  decrypt a real QUIC capture. The first iteration only had to produce a
  key log that Wireshark accepts on a direct connection.
- Must: frames use a protobuf varint length prefix instead of a 4-byte
  big-endian one.
- Must: a contributor how-to covering the trace, the capture and the key
  log.
- Must not (anti-goal): any cost when the trace and the capture are off.
  No extra allocation, no extra encoding, no context gathered that is not
  already at hand.
- Must not (anti-goal): expensive context for the trace. "For free" only:
  no extra lookups, no extra `stat` calls, no path resolution just to
  print it.
- Must not (anti-goal): a Wireshark plugin or a permanent Wireshark setup
  to read a capture.

For `pbwalk` (2026-11-22, [#231](https://github.com/irsync-dev/irsync/issues/231)):

- Must: one command turns a capture file into a per-message, per-field
  byte account, with totals.
- Must: the account is exact. For every message, the listed sizes add up
  to the message's size on the wire. What the capture cut out is counted
  from the lengths the capture records, and shown as cut.
- Must: `pbwalk` holds no irsync-specific code. It reads `.proto` files
  at startup when asked, and has irsync's protos built in as the default.
- Must: the capture file format lives in one crate that both the writer
  (irsync) and the reader (`pbwalk`) link.
- Must: by default `pbwalk` silently unwraps the capture's wrapper
  record and shows the message inside. A flag turns that off.
- Must not (anti-goal): totals that look exact but are not. What cannot
  be attributed gets its own labelled row; it is never folded into
  another row or left out.
- Must not (anti-goal): a wrapper record so generic that Wireshark can no
  longer decode the message inside it.
- Must not (anti-goal): a panic or a huge allocation on a damaged or
  hostile capture file. People attach captures to issues.

For the hex columns (2026-11-22, [#235](https://github.com/irsync-dev/irsync/issues/235)):

- Must: "If I would cut just the hexdump columns and reassemble them to
  binary format again, I would get a byte-identical version of the binary
  message." This sentence, the maintainer's, defines the feature.
- Must: nothing twice, nothing missing. The hex of one block, put
  together in order, is the block's message byte for byte, as the capture
  file holds it.
- Must: the hex is always complete. `--full` and the shortening of long
  values apply to the text only.
- Must: every line of the listing has both columns; lines without bytes
  leave them empty. Otherwise cutting the hex column would pick up text.
- Must: the hex shows what the walker decoded, not bytes counted off by
  the printer. A test that reassembles the column then checks the walker
  too.
- Must not (anti-goal): hex that could disagree with the decoding next to
  it, or that is byte-identical only because the printer copied the input
  through.
- Must not (anti-goal): any change to the output without `-C`.

### Out of scope

Non-goals named at the time:

- Decoding irsync messages inside a real QUIC capture. That needs a
  Wireshark decoder that recognises the `irsync/1` ALPN; it was called a
  later project.
- An envelope message on the wire. The wire keeps its message types per
  stream. The envelope exists only inside the capture file.
- Shrinking protocol messages so they fit in a capture packet. The
  capture trims instead.
- Long-term storage, production monitoring, or tracing iroh's own
  internals.
- Recording or recovering file content.
- For `pbwalk`: real packets (QUIC, TLS and UDP overhead, retransmits,
  relays); using tshark; changing the bytes irsync writes to a capture;
  shipping `pbwalk` in releases (it is a contributor tool, built from
  the clone like `filegen`); other input formats, such as a plain file
  of length-prefixed messages, or JSON output. The code should not make
  those hard to add later.
- For the hex columns: the length prefix (it is not in the capture;
  `pbwalk` works it out); the wrapper record's own fields in the default
  view; getting back the message as it was on the wire when the capture
  cut something; offsets, colours, a way to pick one message (that went
  to [#233](https://github.com/irsync-dev/irsync/issues/233), item 6); decoding the character column as UTF-8.

Held by other ADRs:

- The messages themselves, the handshake and the transfer algorithm:
  [ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md).
- Spans, metrics and their sinks, and the logging setup the trace rides
  on: [ADR-0023](ADR-0023-telemetry-spans-metrics-sinks.md).
- The in-process fault layer (netsim) under which the trace and the
  capture also run:
  [ADR-0025](ADR-0025-network-fault-testing.md).
- Relays and discovery, which the "Networking" page explains:
  [ADR-0009](ADR-0009-discovery-relays-and-isolated-networks.md).
- Fuzz targets as a practice, including the `pbwalk` target:
  [ADR-0033](ADR-0033-fuzzing-and-static-analysis.md).
- The admin service, whose messages the capture also records:
  [ADR-0037](ADR-0037-admin-service.md).
- The split of `crates/irsync` that moved the frame and tap code into
  `irsync-engine`: [ADR-0038](ADR-0038-one-job-per-crate.md).
- The service files that `irsync pair` installs, which run the daemon
  with `-vv` since this work:
  [ADR-0011](ADR-0011-pairing-and-first-use-over-ssh.md).

## Options considered

### The trace, the capture and the key log (2026-11-14)

No competing designs were recorded for the trace, the key log or the
varint prefix: Not recorded at the time. For the capture, the design
named one fallback and weighed where the layout should come from:

- **Exported-PDU packets with fake addresses (picked).** pcapng with
  Wireshark's "exported PDU" link type. Wireshark calls the protobuf
  decoder directly, so no port mapping is needed and the UDP size limit
  does not apply.
- **Fake UDP packets with the protobuf UDP port mapping for one port
  range (fallback).** To be used only if a quick early check showed that
  Wireshark's flow graph and conversation views do not work on
  exported-PDU packets with fake addresses and ports. The check with
  tshark 4.6.4 passed (every message kind decodes, the flow graph shows
  both sides), so the fallback was never needed.
- **Real addresses for the layout (rejected).** The path changes in the
  middle of a connection (relay to direct, several paths with multipath),
  relayed traffic has no peer IP, netsim uses made-up transport
  addresses, a reconnecting client usually keeps its IP and port, and all
  streams share one UDP socket. Real addresses went into the record as
  fields instead.

### The tool that counts bytes (2026-11-22)

1. **A thin wrapper around `tshark -V`.** About 20 lines of shell.
   - **Bad:** shows values, not sizes, and no totals. It does not answer
     the question.
2. **tshark's XML output plus a Python script.** `tshark -T pdml`
   reports each field's offset and size, so about 200 lines of Python
   could add them up.
   - **Bad:** the XML is about 1 KB per field, so a real session is slow
     and huge. It needs tshark and, on Ubuntu, the `/tmp` workaround for
     tshark's AppArmor profile. CI could only test it where tshark is
     installed. And it would be irsync-only.
3. **Our own Rust tool (picked).** Reads the capture file and walks the
   protobuf bytes itself. About 600 lines plus tests, by the estimate of
   the time.
   - **Good:** needs nothing installed, streams through big captures, is
     tested in CI on every platform, and works for any protobuf capture.

The maintainer picked 3 after asking for it to be explored: the tool can
be general and read `.proto` files at startup, and big captures decide
against 2.

### How pbwalk tells the wrapper from the message (2026-11-22)

1. **A fully generic record**, with the payload as `Any`, or as bytes
   plus a type name. Rejected: it breaks the Wireshark view (see the
   constraints).
2. **Knowledge of irsync's `Record` inside `pbwalk`.** It works, but
   makes the tool irsync-only.
3. **A minimal envelope convention (picked).** `pbcap` defines the few
   wrapper fields a reader needs, at fixed field numbers. A project's own
   record keeps those numbers and adds whatever else it likes. irsync's
   `Record` already fitted, so nothing in it changed.

The maintainer confirmed 3: the file format and a minimal envelope in
`pbcap`; `Record` stays in irsync's protos.

### Where the hex comes from (2026-11-22)

1. **The walker records each field's own bytes (picked).** Each field
   keeps the slice the walker assigned to it: tag and length for a nested
   message, the whole field for anything else. The printer prints that
   slice. The round trip then tests the walker.
2. **The printer counts along the message.** No walker change: the
   printer takes the next N bytes for each row from the sizes it has.
   Less code, but the result is byte-identical even when the walker
   assigned bytes to the wrong field, so it proves nothing.
3. **A separate dump mode** beside the listing. It does not fit "prefix
   every field".

The maintainer picked 1.

## Decision

### 1. Frames get a varint length prefix (2026-11-14)

We changed each frame from a 4-byte big-endian length to a protobuf
varint length followed by the message. This is protobuf's standard
length-delimited form: what `writeDelimitedTo` writes and
`prost::Message::encode_length_delimited` produces. `MAX_FRAME` stays
16 MiB and is checked before anything is allocated. A clean end of stream
before the first byte of a frame is still `Ok(None)`; an end of stream
inside the prefix or the body is still `UnexpectedEof`.
`PROTOCOL_VERSION` went from 4 to 5, so older clients and daemons could
no longer talk to newer ones ([#6](https://github.com/irsync-dev/irsync/pull/6)). The raw `read_frame` moved into
the frame module, so the replies to `Hello` got the new framing and
show up in the trace and the capture.

Today the prefix is unchanged (`encode_prefix` and `read_body` in
`crates/irsync-engine/src/net/frame.rs`; four bytes are always enough
for `MAX_FRAME`). `PROTOCOL_VERSION` has since reached 11 for other
reasons (`crates/irsync-proto/src/lib.rs`).

### 2. A "Networking" page in the book (2026-11-14)

We added `book/src/explanation/networking.md`, placed in
`book/src/SUMMARY.md` right after `connections.md`. It builds the
stack from the bottom up. For each layer it says what iroh provides,
which standard or concept it rests on (with links to RFCs and iroh's
docs, not copies of them), and where irsync's code touches it. The layers
asked for, at least:

- addressing and finding the other side: endpoint ids as public keys,
  address lookup (DNS, the mainline DHT, mDNS), relays;
- getting through NAT and firewalls: hole punching, relay fallback;
- QUIC (RFC 9000) with TLS 1.3 (RFC 8446) inside it (RFC 9001), raw
  public keys instead of certificates (RFC 7250), ALPN (RFC 7301) and
  `irsync/1`, streams and flow control, the multipath extension;
- irsync's own layer: varint-framed protobuf, the control, listing and
  data streams, close codes.

`protocol.md` stays the exact reference; the new page points into it.
`connections.md` should not repeat what the new page covers. The page
ends with a walk through one real session, using output from the text
trace ("One push, message by message" today).

### 3. A text trace under `irsync::wire` (2026-11-14)

We print one log event per message sent or received, under the log
target `irsync::wire` at trace level. It prints the whole message field
by field, tagged with the context already at hand where the frame is
written or read: side (client or daemon), direction, stream kind
(control, listing, data) and QUIC stream id, session id once known, and
the file id where the message or stream has one. Hashes print in hex,
paths as text where they are valid UTF-8. File content never prints: a
`DataChunk`'s `data` and the `literal` bytes of its `DeltaOp`s
print as their length and a short hash (the first 8 bytes of BLAKE3).
Off, the trace costs nothing beyond the `tracing` level check.

**Amended the same day.** The first draft turned the trace on only
through `RUST_LOG=irsync::wire=trace`. A change of 2026-11-14 ("Make
-vvvvv the protocol trace level on both sides") added the flag:
`-vvvvv` on either side turns the trace on, and `RUST_LOG` naming the
target still works at any verbosity. For `-vvvvv` to mean the same on
both sides, the daemon now counts `-v` the way a sync does:

| Flags | Level |
| --- | --- |
| none, or `-v` | warnings |
| `-vv` | info |
| `-vvv` | debug |
| `-vvvv` | trace, without protocol messages |
| `-vvvvv` | trace, plus every protocol message |

The level is irsync's own. Other crates, iroh among them, log one
step lower: warnings at `-vv`, info at `-vvv`, debug at `-vvvv`
and `-vvvvv`. They never reach trace this way; `RUST_LOG` can ask
for it.

The daemon's default therefore dropped from info to warnings. In
exchange, when its stdout is a terminal, the daemon prints a short
start-up message: `irsync daemon <version> started`, its relay and its
discovery methods. It comes before the `endpoint id:` and
`listening on:` lines, which stay unchanged in every case because
parent processes and tests read them. The service files and the ssh
setup were changed to run the daemon with `-vv`, so an installed daemon
still logs at info ([#6](https://github.com/irsync-dev/irsync/pull/6)).

Today: `log_default` in `crates/irsync-cli/src/program.rs` holds the
table for both sides, the trace is written by
`crates/irsync-engine/src/net/tap/text.rs`, and the start-up message
and the two fixed lines are in `crates/irsync-daemon/src/daemon.rs`.

### 4. A capture file that stock Wireshark opens (2026-11-14)

We write every message to a pcapng file, on a switch of its own. The
trace and the capture are two recordings; disk use does not matter, this
is for debugging.

**Container.** pcapng with Wireshark's "exported PDU" link type
(`LINKTYPE_WIRESHARK_UPPER_PDU`, 252). Each packet carries tags naming
the decoder (`EXP_PDU_TAG_DISSECTOR_NAME` = `protobuf`) and fake
source and destination addresses and ports, and a real timestamp.

**Record.** Each packet holds one capture-only message,
`irsync.capture.v1.Record`, defined in its own `.proto` file and never
sent on the wire. Every packet is this one type, so Wireshark needs only
`protobuf.default_type`. The record holds:

- a `oneof` with the irsync message exactly as sent or received;
- context: side, direction, stream kind and QUIC stream id, session id,
  file id where known, the connection's number, and both endpoint ids;
- stream events (opened, finished, reset) and path changes, as their own
  `oneof` cases;
- trimming info when the message was cut: its original encoded size and
  how many repeated entries were dropped.

**Stream view.** Fake addresses lay the capture out for Wireshark; real
addresses are fields in the record. The daemon has one fixed fake IPv6
address. Each connection gets its own client address, numbered in the
order connections appear in the file. Within a connection, each QUIC
stream gets its own port, numbered from its stream id. Ports wrap past
65,535, so only a sync of tens of thousands of files sees some data
streams share ports; the control and listing streams always stay apart.
This keeps resumed sessions, several clients in one daemon file, and
stream ids that restart per connection apart in the flow graph and the
conversation views. For the real path, the design allowed two forms: on
every record, or, if iroh cannot give the current path cheaply per
message, only when it changes. The second was built: a `PathChange`
event.

**Trimming.** A `DataChunk` keeps everything but file content: its
`data` and its `DeltaOp` `literal` bytes are dropped, and their
lengths and short hashes go in the record. Any other message whose record
would exceed Wireshark's 256 KiB limit keeps its first repeated entries
up to the limit and is marked trimmed. The text trace always has the full
message.

**Opening it.** One command opens a capture with nothing configured
permanently, and a Wireshark profile is shipped for anyone who wants the
settings kept:

```sh
wireshark -o protobuf.default_type:irsync.capture.v1.Record \
  -o 'uat:protobuf_search_paths:"<protos>","TRUE"' capture.pcapng
```

**Works everywhere** the frame layer runs: direct connections, relayed
ones, and the in-process netsim tests.

Calls made during the design, each open to revision, and what was built:

- The capture is turned on by an environment variable naming the output
  file, `IRSYNC_CAPTURE`, so client, daemon and tests work the same way
  without a new command-line flag. A daemon serving several sessions
  writes them all to one file.
- One capture writer per process. When client and daemon run in one
  process (netsim and other in-process tests), both record into the same
  file, so each message appears twice, once sent and once received, told
  apart by the record's side and direction. Two processes never share a
  file: a process that finds the file in use writes to
  `<stem>.<pid>.pcapng` next to it instead, and logs where. (The design
  first wrote `<name>.<pid>.pcapng`; [#8](https://github.com/irsync-dev/irsync/pull/8) corrected it to what the
  code does.)
- The capture file is created readable by its owner only, and turning it
  on logs a warning, since it holds paths and file names.
- Names: the record is `irsync.capture.v1.Record`, the trace target
  `irsync::wire`, the how-to
  `book/src/contributing/protocol-debugging.md`.

Points left to the builder, and how they came out, checked against the
code today:

- **How context reaches the frame functions.** Through taps: a
  `ConnTap` per connection and a `StreamTap` per stream, with tapped
  variants of the frame functions (`write_msg_tapped`,
  `read_msg_tapped`). A tap that is off is a `None`: one branch, no
  allocation (`crates/irsync-engine/src/net/tap.rs`).
- **How the writer avoids slowing the session.** A background thread
  (`irsync-capture`) takes records from a channel and writes through a
  1 MiB buffer. Before the process exits, irsync waits up to 2 seconds
  for the last records to reach the disk.
- **Which clock.** The timestamp is taken on tokio's clock, so under
  netsim's paused clock a capture shows simulated time.
- **pcapng by hand or a crate.** By hand; no pcapng dependency. The code
  is `crates/pbcap/src/pcapng.rs` today.
- **Protocol and info column tags.** The protocol column is filled with
  `irsync`. No info-column tag is written.
- **A tshark test.** `crates/irsync/tests/capture.rs` runs tshark when
  it is on `PATH` and fails unless every packet decodes as a `Record`;
  without tshark it passes without that check.

Where today's code differs from the design text:

- The design left "room in the address for a session number too", so one
  session could be filtered across its reconnects. The fake client
  address holds only the connection number (`client_addr` in
  `crates/irsync-engine/src/net/tap/capture.rs`): the daemon is
  `fd69:7273::1:0:0` and a client is `fd69:7273::<n>`. The record's
  `session_id` ties a session's connections together instead.
- The design spoke of a port pair per stream. Each stream has the same
  port on both ends: its stream id plus 1, wrapping past 65,535.
- The messages a `Record` can carry have changed with the protocol. The
  design listed `Hello`, `HelloAck`, `Error`, `ExportList`,
  `PathInfo`, `Control`, `ListingStreamHeader`,
  `DataStreamHeader`, `DataChunk` and more. Today they are `Hello`,
  `HelloReply`, `Control`, `ListingStreamHeader`, `ListingFrame`,
  `DataStreamHeader`, `DataChunk`, `AdminRequest` and `AdminReply`
  (`crates/irsync-proto/proto/irsync/capture/v1/record.proto`).
  The two admin messages came with the admin service
  ([#294](https://github.com/irsync-dev/irsync/pull/294)); until then admin traffic went past the taps. A
  capture of an admin session holds the config contents it carries
  (export paths, client names and ids), and no secrets.
- The design put the protos under a top-level `proto/`. They are under
  `crates/irsync-proto/proto/` today.
- The opener was a shell script, `tools/wireshark/open-capture.sh`.
  Since [#409](https://github.com/irsync-dev/irsync/pull/409) it is a Python program run by uv,
  `tools/wireshark/open-capture.py`, with `.sh` and `.cmd` stand-ins.
- A record too big even with no repeated entries left loses its message
  altogether; `trimmed.original_len` still says how big it was (`fit`
  in `crates/irsync-engine/src/net/tap/scrub.rs`). The design did not
  spell this case out; `pbwalk` shows it as "message not captured".

### 5. Honour `SSLKEYLOGFILE` (2026-11-14)

We turn on iroh's `Endpoint::builder().keylog(bool)` when
`SSLKEYLOGFILE` is set, for the client and the daemon. rustls then
writes the TLS secrets to the file the variable names, and Wireshark can
decrypt a real capture and show QUIC-level behaviour: packets, loss,
retransmits, flow control, "Follow QUIC Stream". It does not show decoded
irsync messages. The variable is honoured in every build, as is the
convention, but irsync logs a warning naming the file when it turns key
logging on, so a variable left set for browser debugging does not go
unnoticed. (The design named iroh's pinned fork; `Cargo.toml` names a
released `iroh` today. The call is in
`crates/irsync-engine/src/net/endpoint.rs`.)

Later iterations were left open "as needed": check that the multipath
extension decrypts, and say plainly what cannot be seen. The first check
is recorded under "How we know it works".

### 6. A contributor how-to (2026-11-14)

We added `book/src/contributing/protocol-debugging.md`, covering the
text trace, the capture file with the Wireshark command, and the key log.
The design also asked for screenshots of the flow graph; see "Open
points".

### 7. `pbcap`: the capture file format in a crate of its own (2026-11-22)

We moved the file format out of irsync into a small library,
`crates/pbcap`, so the writer and the reader share one definition
([#230](https://github.com/irsync-dev/irsync/pull/230)). It holds three things:

- **The file format.** The pcapng blocks, the exported-PDU tags and
  `exported_pdu(...)`, moved with their tests. The protocol column
  text, until then fixed to `irsync`, became a parameter. New: a reader
  that yields, for each packet, its timestamp, addresses, ports, the
  other tags and the body bytes. It accepts what the writer writes
  (little-endian section, link type 252, Enhanced Packet Blocks), skips
  block types it does not know, returns an error and never panics on
  anything malformed, and reads packet by packet, not the whole file at
  once.
- **The packet size limit.** Wireshark's 256 KiB, as `pbcap::MAX_PACKET`;
  irsync derives its `MAX_RECORD` from it.
- **The envelope**, `pbcap.v1.Envelope`, in a proto file inside the
  crate (`crates/pbcap/proto/pbcap/v1/envelope.proto`), as `fileset`
  keeps its own. It names what a reader needs from a wrapper record:
  `direction` = 2, `encoded_len` = 10 (the message's size on the wire,
  no prefix) and `trimmed` = 11 (set when anything was cut), with
  `Direction`, `ContentSummary` and `Trimmed` beside it.

The numbering rule, written in the proto file and the crate docs:

| Field numbers | Meaning |
| --- | --- |
| 1 to 19 | The wrapper's own fields. 2, 10 and 11 are fixed; the rest are the project's. |
| 20 to 39 | The message. Exactly one message-typed field, the one that was sent or received. |
| 40 and up | Events. Message-typed fields for things the recorder saw that were never on the wire (irsync: `StreamEvent`, `PathChange`). |

Because protobuf skips fields it does not know, decoding any conforming
record as `Envelope` yields just those three fields. That is how
`pbwalk` reads them. irsync's `Record` and its `Direction`,
`Trimmed` and `ContentSummary` stayed where they were, unchanged. A
test fails if `Record` stops fitting the envelope
(`crates/irsync-proto/tests/envelope.rs`).

What stayed in irsync: the recorder (file locking, the writer thread),
the made-up addresses and ports, and `scrub` and `fit`. They know
irsync's messages or irsync's conventions. The bytes irsync writes to a
capture did not change, so old captures stay readable by Wireshark and by
`pbwalk`.

### 8. `pbwalk`: a per-field byte account (2026-11-22)

We built `crates/pbwalk`, a library and a binary, so tests can call the
walker directly ([#230](https://github.com/irsync-dev/irsync/pull/230), [#231](https://github.com/irsync-dev/irsync/issues/231)). Its only tie to irsync is one
default: the built-in protos are `irsync_proto::FILE_DESCRIPTOR_SET`,
and `--type` defaults to `irsync.capture.v1.Record`. Since
[#771](https://github.com/irsync-dev/irsync/issues/771) the protos are no
longer built in: `pbwalk` stops without `--proto-path`, and only the
default of `--type` is left.

**The walker.** Given the bytes of a message and its type, it visits
every field in the order it appears and reports its path, its name and
type from the `.proto`, its value, and its size split into tag bytes,
length bytes and value bytes. It recurses into nested messages. A packed
repeated field is one field with its element count. A field number the
`.proto` does not have is reported by number and wire type, with its
size. Bytes that do not parse are reported as "N bytes not decodable" at
the point they start. The walker never panics and never reads past the
message. Nesting depth is capped (`MAX_DEPTH` is 64 in
`crates/pbwalk/src/walk.rs`).

**Unwrapping, the default.** For each packet, `pbwalk`:

1. decodes the envelope: `direction`, `encoded_len`, `trimmed`;
2. finds the payload: the set field numbered 20 or up. 20 to 39 is a wire
   message, 40 and up an event;
3. walks the payload with its type from the `.proto`. The wrapper's own
   bytes are not listed or counted;
4. prints the wrapper's other fields on the message's header line as
   `name=value`, generically, with the packet's time, addresses and
   port;
5. takes a wire message's size as `encoded_len` plus the length prefix:
   the size of `encoded_len` as a varint, or nothing with
   `--prefix none`;
6. accounts for what the capture cut, which is the difference between
   `encoded_len` and the payload's size in the file. Of that, the sum of
   `trimmed.content[].len` is "cut content"; the rest is "cut, not
   itemised" (the tags and lengths of the cut fields, and entries dropped
   to fit 256 KiB, with `dropped_entries` as their count). If the
   payload is gone altogether, the whole `encoded_len` is one "message
   not captured" row. If there is a difference and `trimmed` is not
   set, it is "not in the capture, unexplained", never cut. That happens
   when a newer peer sent fields this build does not know: irsync stores
   a received message re-encoded, without them;
7. prints an event, and counts it as 0 bytes.

With `--no-unwrap`, each packet is walked as `--type` from the top,
sizes are of the bytes in the file, and none of the steps apply.

**The listing.** One block per message: a header line with the packet's
number, time, addresses, port, message type and size, a line with the
wrapper's fields, then one line per field. Byte strings print as text
when they are UTF-8 without control characters, else as hex. Long byte
strings, long repeated fields and long header values are shortened to
their start and a count, unless `--full`. Sizes are never shortened.

**The totals**, printed after the listing: by message type (count, bytes,
share); by field path, such as `Control.plan.items.path`, with the cut
rows shown as `DataChunk (cut content)` and so on; by overhead (length
prefixes, tags, length bytes, against value bytes); by direction; and by
each `--group-by` field.

**The check that keeps it honest.** For every wire message, the sizes of
everything listed, cut rows included, equal `encoded_len`. `pbwalk`
verifies this as it goes. If it fails, it says so on that message (a
`DOES NOT ADD UP` line) and exits non-zero at the end. A wrapper whose
`encoded_len` is smaller than the payload found is reported the same
way.

**The flags.** Three were discussed: `--proto-path DIR`, `--type NAME`
and `--no-unwrap`. The rest were proposed in the write-up and kept:
`--prefix varint|none`, `--where F=V`, `--group-by F,...`,
`--totals-only`, `--no-totals` and `--full`.

Calls made while writing the design up. They were not discussed at the
time and were marked as proposals to check; all eight are what the code
does today:

1. Events are told from wire messages by field number (20 to 39 against
   40 and up). `encoded_len == 0` would not do: an all-defaults message
   really is 0 bytes.
2. Totals count all records and show sent and received separately,
   rather than counting sent records only, as first proposed. Sent-only
   would lose half of a one-side capture, which is the usual kind.
3. Cut content is totalled per message type, not per field. The capture
   records how long each cut piece was, not which field it came from.
   Recording the field would mean changing what irsync writes.
4. `scrub`, `fit` and the recorder stay in irsync; only the file
   format and the size limit move.
5. The envelope's proto file lives in `crates/pbcap`, not with irsync's
   protos, since no irsync proto imports it and Wireshark does not need
   it.
6. A fuzz target is part of the work.
7. The six flags beyond the three discussed.
8. Totals per stream need `--group-by stream`; they are not a default.
   `stream` is irsync's own wrapper field, and a default would be a
   second tie to irsync.

One consequence of call 2 the tool cannot hide: a capture written by one
side holds each message once. A file that both sides wrote into (the
in-process tests) holds each message twice, and the sum is double; there,
`--where side=SIDE_CLIENT` gives one side's view. `pbwalk` cannot tell
the two cases apart without knowing irsync, so it does not try; the book
says which to use.

Left to the builder, and how it came out: the compatibility test lives in
`irsync-proto`; the end-to-end test lives in
`crates/irsync/tests/capture.rs`; `--where` compares the printed form
of a value (`SIDE_CLIENT` matches `SIDE_CLIENT(1)`); the reader caps a
packet block at 1 MiB (`MAX_PACKET_BLOCK`), checks the file's first
block, and tells a malformed capture from one that was cut off.

### 9. `-C`: each field's bytes in hex (2026-11-22)

We added `-C` / `--canonical-hex-dump` ([#236](https://github.com/irsync-dev/irsync/pull/236), [#235](https://github.com/irsync-dev/irsync/issues/235)). It puts
two columns in front of every line of the listing, laid out as
`hexdump -C` does, without its offsets:

- **The hex column** is 48 characters wide: 16 bytes as two hex digits
  each, one space between bytes and one more after the eighth.
- **The character column** follows after two spaces. It shows the same
  bytes between two `|`: a printable ASCII character (0x20 to 0x7e) as
  itself, every other byte as `.`. It is 18 characters wide.
- Two more spaces, then the line as before. The text starts in column 71.
- A field with fewer than 16 bytes is padded with spaces in both columns.
  The closing `|` comes right after the last character; the padding
  follows it.
- A field with more than 16 bytes continues on the following lines, which
  hold the two columns only.
- A nested message's line shows only its own tag and length; its children
  show the rest.
- With `--no-unwrap` the block is the whole packet, and so is its hex.
- The hex column comes first and there are no offsets, so
  `cut -c1-48 | xxd -r -p` turns a block back into bytes.

Decided by the maintainer: the option's names; 16 bytes per line, padded
and continued; the character column with `.` for every byte that is not
an ASCII character; no duplication; and the walker as the source of the
bytes.

Calls made by the design's writer, which the maintainer had not seen as
decisions; all are what the code does:

- **Events show their bytes too.** An event was never on the wire, but
  its fields are bytes in the file, and "every field line has its bytes"
  is the simpler rule. This reversed what was first said in the
  conversation, that events would be empty. Events still show no sizes.
- **`-C` with `--totals-only` is refused** by the argument parser, as
  `--totals-only` with `--no-totals` is. There is no listing to add the
  column to.
- **No line ends in spaces.** A continuation line stops after its closing
  `|`.
- **Control characters are masked too.** Bytes below 0x20, and 0x7f, are
  ASCII but would garble a terminal, so they also print as `.`, as
  `hexdump -C` does. A space stays a space.
- **The character column has `|` on both sides**, so spaces at its edges
  can be seen.
- **The unknown-type row** ("N bytes, type not in the protos") and the
  "bytes not decodable" row show all their bytes: each is one row for
  bytes `pbwalk` cannot split further.
- **A packed repeated field is one line** with its tag, length and every
  element, as it is one row in the listing.
- **The totals and the `! stopped reading` line move right too.** Under
  `-C` everything `pbwalk` prints starts after the two columns unless
  it is hex. This was found in review: with the totals at the left edge,
  a run without `--no-totals` put their text into the hex column, and
  `xxd` turned some of its letters into bytes without complaint.

### 10. Smoothing pbwalk's output (2026-11-22)

Trying `pbwalk` on two real captures (a fresh push of a 5 MB file plus
40 small files, and a re-push after a small change) showed that its
numbers add up, and seven rough edges ([#233](https://github.com/irsync-dev/irsync/issues/233), fixed in [#243](https://github.com/irsync-dev/irsync/pull/243)).
None was a wrong number.

1. The `unspecified` row of `By direction` is left out when it is
   empty, as `other` already was.
2. The direction table ends in `sum`, every other table in `total`.
   That was on purpose, since a file both sides wrote counts each message
   twice. The book now says so.
3. `--top N` keeps the N largest rows of `By message`, `By field` and
   each `--group-by` table, and folds the rest into one row, such as
   `(97 more rows)`. The total stays the same.
4. The book says why `pbwalk`'s totals are below irsync's own summary
   line. For the same push irsync printed
   `sent 5,160,523 bytes  received 24,394 bytes`, while `pbwalk`
   counted 5,028,186 B sent and 2,114 B received. Both are right: the
   summary counts the UDP bytes of the connection, `pbwalk` counts
   irsync's messages only.
5. `--totals-only` output no longer starts with an empty line.
6. `--message N` and `--message N-M` pick messages by the `#N` that
   starts their block; `--message-type NAME` picks them by type. Both
   combine with `--where`, and the totals count only what was picked.
   `--type` was taken: it names the type of each packet in the file.
7. Three review notes on `-C` left over from [#236](https://github.com/irsync-dev/irsync/pull/236): `dump_line`
   got a `debug_assert!` that it is given at most 16 bytes; the test
   helper `hex_blocks`, which existed twice, became one public function,
   `pbwalk::render::hex_blocks`; and the real-session test now compares
   each block of the default `-C` view with the exact bytes of the
   message in its packet, where before it only checked that the block was
   a contiguous part of the packet.

## Consequences

### What gets better

- A contributor can read one page to learn the stack, then watch a
  session three ways without installing a plugin.
- The trace and the capture work on any connection: direct, relayed, and
  in the in-process network tests, where a capture shows simulated time.
- The question "what does this protocol change save?" has an exact
  answer, per message and per field, with protobuf's own overhead split
  out.
- Any field in a listing can be checked against the bytes in the file,
  and the bytes can be had back with `cut` and `xxd`.
- `pbcap` and `pbwalk` work for any protobuf capture that follows the
  envelope's numbering, not only irsync's.
- The frame format is protobuf's standard length-delimited form, which
  other tools know.

### What gets worse, or harder

- The varint prefix was a breaking wire change (`PROTOCOL_VERSION` 5).
  It cost nothing then, with no users.
- A daemon started by hand logs warnings only by default, where it used
  to log at info. A service file must pass `-vv` to keep info logs.
- The trace, the capture and `pbwalk`'s output hold paths, file names,
  sizes, owner and group names, hashes and both endpoint ids. They are
  not safe to share unread.
- `Record` must keep to the envelope's numbering for good, and must
  keep naming irsync's messages one by one, so a new wire message means a
  new field in `record.proto`.
- A capture is not the wire: file content is gone, and a message over
  256 KiB loses entries. `pbwalk` has to explain every such gap, and its
  hex shows the message as captured.
- Cut content is totalled per message type, not per field.
- A file that both sides wrote doubles `pbwalk`'s sums unless the reader
  remembers `--where side=...`.

### Risks

- **A key log left on.** `SSLKEYLOGFILE` set for browser debugging makes
  every irsync run write secrets that, with a packet capture, give away
  everything sent. Reduced by the warning that names the file; the ssh
  setup also removes `SSLKEYLOGFILE` and `IRSYNC_CAPTURE` from the
  environment of what it starts (`crates/irsync-cli/src/ssh/setup.rs`).
- **A capture attached to an issue leaks names.** Reduced by the 0600
  mode, the warning at start, and the "Safety" section of the how-to.
- **A hostile capture file.** Reduced by the reader's limits, the
  walker's depth cap, and the `pbwalk` fuzz target.
- **Wireshark changes its protobuf or exported-PDU handling.** Watched by
  the tshark check in `crates/irsync/tests/capture.rs`, which runs only
  where tshark is installed.
- **`Record` drifts from the envelope.** Watched by
  `crates/irsync-proto/tests/envelope.rs`.

### Open points

- **Flow-graph screenshots.** The design asked for them in the how-to.
  [#6](https://github.com/irsync-dev/irsync/pull/6) left the box unticked ("Add flow-graph screenshots ... and
  confirm its display-filter names"), and the page has none today. It
  tells the reader to check the filter names in Wireshark.
- **Decoding irsync messages inside a real QUIC capture.** Still needs a
  Wireshark decoder that knows `irsync/1`. Not started.
- **Key log through multipath and NAT traversal.** Checked once; it works
  only in part (see "How we know it works").
- **Local-only facts in a capture.** [#565](https://github.com/irsync-dev/irsync/issues/565) (open) asks for records
  that never go over the network, such as the path behind each file id,
  as events beside `StreamEvent` and `PathChange`. `pbwalk` must keep
  counting only bytes that went over the network.
- **A page for `pbwalk` on the site.** [#470](https://github.com/irsync-dev/irsync/issues/470) (open) asks whether
  `fileset`, `filegen` and `pbwalk` get landing pages, and first
  whether `pbwalk` is meant for users at all.
- **Other input formats and JSON output** for `pbwalk`: named as
  non-goals that the code should not make hard. Not built.
- **Per-field totals of cut content.** Would need irsync to record which
  field each cut piece came from. Not planned.

## Impact

- **Users:** `-vvvvv` on either side prints every protocol message. The
  daemon counts `-v` as a sync does and its default level is warnings.
  On a terminal the daemon prints a start-up message. Two environment
  variables: `IRSYNC_CAPTURE` and `SSLKEYLOGFILE`. `pbwalk` exits
  with 0 when every message adds up, 1 when one does not or reading
  stopped early, and 2 when it cannot read the file or the protos.
- **Wire protocol:** the frame length prefix became a varint;
  `PROTOCOL_VERSION` 4 to 5. Nothing else on the wire changed:
  `Record` and `Envelope` are never sent.
- **Stored state:** none. A capture file is overwritten when it is
  reopened; only the process holding its lock truncates it.
- **Security:** captures and traces never hold file content, but do hold
  names and ids. The capture file is created with mode 0600 and a symlink
  at its path is refused. The key log holds session secrets.
- **Platforms:** the capture's file locking and private open go through
  `crates/irsync-platform/src/`. On Ubuntu, tshark's AppArmor profile
  keeps it out of the home directory; `tools/wireshark/README.md` gives
  the workaround. The Wireshark GUI is not affected.
- **Dependencies:** none new. pcapng is written and read by hand.
  `pbwalk` uses `protox` and `prost-reflect`, already in the
  workspace.
- **Performance:** off, a tap is one branch and the trace one level
  check. On, the capture writes from a background thread. No measurements
  were recorded.
- **Documentation:** `book/src/explanation/networking.md`,
  `book/src/contributing/protocol-debugging.md`, the Framing row of
  `book/src/reference/protocol.md`, and `tools/wireshark/README.md`.

## Implementation

All of it is built and merged.

- [#6](https://github.com/irsync-dev/irsync/pull/6) (2026-11-14): the varint prefix, the trace, the capture, the
  key log, the Wireshark opener and profile, and both book pages.
  [#8](https://github.com/irsync-dev/irsync/pull/8) fixed two stale lines afterwards.
- [#230](https://github.com/irsync-dev/irsync/pull/230) (2026-11-22, closes [#231](https://github.com/irsync-dev/irsync/issues/231)): `pbcap` and `pbwalk`. The
  issue was filed after the work, as a record.
- [#236](https://github.com/irsync-dev/irsync/pull/236) (2026-11-22, closes [#235](https://github.com/irsync-dev/irsync/issues/235)): `-C`.
- [#243](https://github.com/irsync-dev/irsync/pull/243) (2026-11-22, closes [#233](https://github.com/irsync-dev/irsync/issues/233)): `--top`, `--message`,
  `--message-type` and the small fixes.
- [#220](https://github.com/irsync-dev/irsync/pull/220), [#227](https://github.com/irsync-dev/irsync/pull/227) (2026-11-22, the second closes [#226](https://github.com/irsync-dev/irsync/issues/226)) and
  [#268](https://github.com/irsync-dev/irsync/pull/268) (2026-11-23, closes [#224](https://github.com/irsync-dev/irsync/issues/224)): the capture test's one
  flaky failure and the two causes found for it; see "How we know it
  works".
- [#294](https://github.com/irsync-dev/irsync/pull/294) (2026-11-25): the admin service, whose messages are traced
  and captured too.
- [#409](https://github.com/irsync-dev/irsync/pull/409) (2026-11-29): `open-capture` moved to Python under uv.
- [#431](https://github.com/irsync-dev/irsync/pull/431) (2026-12-01): `pbwalk` is one of the names of the multi-call
  binary (`crates/irsync-multicall`), which is not released either.

Where the code is today:

- frames: `crates/irsync-engine/src/net/frame.rs`;
- taps, trace, capture, trimming:
  `crates/irsync-engine/src/net/tap.rs` and `text.rs`, `capture.rs`
  and `scrub.rs` under `crates/irsync-engine/src/net/tap/`;
- the record: `crates/irsync-proto/proto/irsync/capture/v1/record.proto`;
- the file format and envelope: `crates/pbcap`;
- the tool: `crates/pbwalk` (`walk.rs`, `account.rs`, `totals.rs`,
  `render.rs`, `schema.rs`, `lib.rs`);
- the Wireshark helpers: `tools/wireshark/`.

### How we know it works

- **Framing.** Unit tests in the frame module cover the varint prefix,
  the size limit and both kinds of end of stream; the `frame` fuzz
  target reads arbitrary streams.
- **A real session, read back.** `crates/irsync/tests/capture.rs`
  pushes three files inside one process with `IRSYNC_CAPTURE` set and
  reads the capture back record by record. Both ends write into the one
  file, so every message should be there once sent and once received.
  With tshark on `PATH`, every packet must also decode as a `Record`.
  `IRSYNC_KEEP_CAPTURE` keeps the file to look at.
- **Wireshark.** Checked by hand with tshark 4.6.4: every message kind
  decodes, and the flow graph shows both sides.
- **The key log.** Checked with tshark 4.6.4 and irsync 0.1.0-beta.1,
  client and daemon on one machine, dialled by address. It works in part.
  The handshake and the client's packets on the main path all decrypted.
  Of the daemon's packets, only the first two did; the rest were mostly
  acknowledgements. Wireshark 4.6 does not know the multipath frames of
  iroh's QUIC library or iroh's NAT traversal frames, misreads the rest
  of a packet that holds one, and cannot tie packets to connection IDs
  handed out in multipath frames. Relayed traffic stays opaque: it
  travels inside the relay connection's own TLS, whose keys are not in
  the key log. The how-to lists all of this.
- **`pbcap`.** The moved writer tests; the reader round-trips what the
  writer writes and rejects truncated and malformed files without
  panicking.
- **`pbwalk`.** Walker tests for unknown fields, packed fields, nested
  messages and garbage; accounting tests for a `DataChunk` with cut
  content, a message trimmed to fit, a message dropped altogether, and an
  event; a command-line test (`crates/pbwalk/tests/cli.rs`). End to
  end, the capture of the real push goes through `pbwalk`: the honesty
  check passes, and the total equals the sum of `encoded_len` plus
  prefixes computed from the records directly.
- **`-C`.** The walker's tests check that the fields' own bytes, put
  together, are the input, for good input, input that does not parse, a
  packed field and a real session capture. The listing's tests rebuild
  each block from its hex. By hand, for three real captures, the bytes
  rebuilt with `cut | xxd` were identical to the bytes read from the
  file by a separate script, for whole packets and for the messages
  inside them.
- **Fuzzing.** `fuzz/fuzz_targets/pbwalk.rs`, seeded with a real session
  capture (`crates/pbwalk/testdata/fuzz-seeds/session.pcapng`), feeds any bytes to the
  walker and to the whole tool, unwrapped and as-is, with and without
  `-C`. It asserts that the walker gives every byte to exactly one
  field.
- **Run results recorded.** [#6](https://github.com/irsync-dev/irsync/pull/6): 1,710 tests passed in the full local
  regression. [#230](https://github.com/irsync-dev/irsync/pull/230): `tools/ci.sh check`, 2,274 tests run and
  passed. [#236](https://github.com/irsync-dev/irsync/pull/236): 2,285 tests run and passed, and
  `tools/ci.sh fuzz-build` passed.

One failure of the capture test in CI, 42 messages sent against 41
received, led to two findings. It was first put down to a late
heartbeat and later to an unread `ListingEnd`. The capture of that
run was not kept, so which of the two it hit is not known. Both were
real and both are fixed: the first ended as a change to the session
code, the second as a change to the test's rule.

- **A heartbeat after `SessionDone`** ([#220](https://github.com/irsync-dev/irsync/pull/220), 2026-11-22). The test
  failed on `main` with 42 messages sent and 41 received. The receiving
  side's heartbeat timer, every 500 ms while there is activity, was not
  stopped before `SessionDone` was sent. If a tick landed between
  `SessionDone` and the close of the stream, one more heartbeat went
  out, and the sender, which stops reading at `SessionDone`, never
  recorded it. This was harmless outside the test. Before the change the
  test failed once in 6,600 local runs under heavy load; with a temporary
  700 ms pause after `SessionDone` it failed three times out of three,
  and the changed test passed three out of three. The test now leaves out
  heartbeats a side sent after its own `SessionDone`. The session code
  did not change in that pull request. It changed half an hour later
  ([#226](https://github.com/irsync-dev/irsync/issues/226), [#227](https://github.com/irsync-dev/irsync/pull/227)): the control queue now drops every frame
  queued after `SessionDone`, so no heartbeat follows it, and the test
  lost its allowance again. Today `SessionDone` is the last message on
  the receiver's control stream (`nothing_is_queued_after_session_done`
  in `crates/irsync-engine/src/session/control.rs`).
- **An unread end of the daemon's listing** ([#224](https://github.com/irsync-dev/irsync/issues/224), [#268](https://github.com/irsync-dev/irsync/pull/268),
  2026-11-23). The same count, 42 against 41, from the same CI run of
  2026-11-22 that [#220](https://github.com/irsync-dev/irsync/pull/220) started from; its capture was not kept;
  1,280 local runs with 64 copies of the test at once did not reproduce
  it. Cause: in a push the client stops reading the daemon's listing once
  the session is done, so the daemon's `ListingEnd` can be sent and
  never read. The capture was right and the test's rule was wrong for
  that one stream. A 30 ms pause before each read in the client's listing
  reader made the old test fail on every run (41 against 40); with the
  same pause the new test passed 10 of 10 runs. The daemon's half of the
  listing stream now only has to arrive as a prefix of what was sent. The
  issue asked whether to fix the test or make the client read the listing
  to its end; the test was fixed.

### When to revisit

- Wireshark learns a way to hand QUIC stream data for an unknown ALPN to
  a decoder, or someone writes an `irsync/1` decoder: the capture file
  could then be joined by decoding inside real QUIC captures.
- Wireshark learns iroh's multipath and NAT traversal frames: check the
  key log again and update the how-to.
- A message type grows so that trimming hides what a reader needs, or the
  256 KiB limit changes.
- `pbwalk` is to be shipped to users ([#470](https://github.com/irsync-dev/irsync/issues/470)): the "contributor tool,
  built from the clone" decision would be reopened.
- A second project wants to use `pbcap`: the envelope's fixed numbers
  would then be a public contract.

## References

- [#231](https://github.com/irsync-dev/irsync/issues/231): why `pbwalk` exists, and its requirements.
- [#233](https://github.com/irsync-dev/irsync/issues/233): the seven rough edges, with the numbers of the two real
  captures.
- [#235](https://github.com/irsync-dev/irsync/issues/235): the hex columns and the rule that defines them.
- [#224](https://github.com/irsync-dev/irsync/issues/224): the flaky capture test and its cause.
- [#226](https://github.com/irsync-dev/irsync/issues/226): the heartbeat the receiver could send after `SessionDone`.
- [#565](https://github.com/irsync-dev/irsync/issues/565), [#470](https://github.com/irsync-dev/irsync/issues/470): open follow-ups.
- [#6](https://github.com/irsync-dev/irsync/pull/6), [#8](https://github.com/irsync-dev/irsync/pull/8), [#220](https://github.com/irsync-dev/irsync/pull/220), [#227](https://github.com/irsync-dev/irsync/pull/227), [#230](https://github.com/irsync-dev/irsync/pull/230), [#236](https://github.com/irsync-dev/irsync/pull/236),
  [#243](https://github.com/irsync-dev/irsync/pull/243), [#268](https://github.com/irsync-dev/irsync/pull/268), [#294](https://github.com/irsync-dev/irsync/pull/294), [#409](https://github.com/irsync-dev/irsync/pull/409), [#431](https://github.com/irsync-dev/irsync/pull/431): the work, in time order.
- `book/src/explanation/networking.md`: the stack, layer by layer, and
  one push message by message.
- `book/src/contributing/protocol-debugging.md`: how to use the trace,
  the capture, `pbwalk` and the key log, and what each holds.
- `book/src/reference/protocol.md`: the exact wire reference.
- `tools/wireshark/README.md`: the two Wireshark settings, the profile
  and the tshark workaround on Ubuntu.
- [ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md),
  [ADR-0023](ADR-0023-telemetry-spans-metrics-sinks.md),
  [ADR-0025](ADR-0025-network-fault-testing.md),
  [ADR-0033](ADR-0033-fuzzing-and-static-analysis.md),
  [ADR-0037](ADR-0037-admin-service.md),
  [ADR-0038](ADR-0038-one-job-per-crate.md): the neighbouring decisions.
- RFC 9000 (QUIC), RFC 9001 (TLS in QUIC), RFC 8446 (TLS 1.3), RFC 7250
  (raw public keys), RFC 7301 (ALPN): the standards the "Networking" page
  ties the stack to.

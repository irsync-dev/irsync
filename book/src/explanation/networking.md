# Networking

`irsync` sends its messages over iroh, a library that gives two programs an
encrypted QUIC connection to each other, wherever they are. This page goes
through the layers from the bottom up. For each one it says what iroh does,
which standard it rests on, and where irsync's code touches it.

The other pages go into detail. [Connections](connections.md) covers the
choices irsync makes on top of iroh and the settings that change them:
lookups, relays, direct addresses, timers, congestion control.
[Protocol](../reference/protocol.md) is the exact reference for irsync's own
messages. iroh's own documentation is at [iroh.computer](https://www.iroh.computer/docs)
and its API at [docs.rs/iroh](https://docs.rs/iroh).

## The stack

The layers of a connection, each with what it carries and where it is
implemented. Read it from the bottom up: the upper group is irsync's own
protocol, the lower one is iroh.

```d2
grid-columns: 1
grid-gap: 12
irsync: "irsync's protocol" {
  style.font-size: 16
  grid-columns: 1
  grid-gap: 0
  msgs: "irsync messages: Hello, SenderFrame, DataChunk, ...\ncrates/irsync-proto/proto/irsync/v1/" {width: 560}
  frames: "frames: varint length + one protobuf\nnet/frame.rs" {width: 560}
}
iroh: "iroh" {
  style.font-size: 16
  grid-columns: 1
  grid-gap: 0
  streams: "QUIC streams: control, listing, data\nsession/, data_stream.rs" {width: 560}
  conn: "QUIC connection: RFC 9000, multipath extension" {width: 560}
  tls: "TLS 1.3 in QUIC: RFC 8446, RFC 9001, RFC 7250, ALPN" {width: 560}
  paths: "paths: direct UDP (hole punched) or relay" {width: 560}
  find: "finding the peer: EndpointId to addresses" {width: 560}
  id: "identity: Ed25519 key pair\nidentity.rs" {width: 560}
}
```

irsync configures iroh in [`endpoint.rs`](../../../crates/irsync-engine/src/net/endpoint.rs);
irsync supplies the key and decides which streams to open.

## Identity: an endpoint is a key

Every iroh endpoint has an Ed25519 key pair
([RFC 8032](https://www.rfc-editor.org/rfc/rfc8032)). Its `EndpointId` is the
32-byte public key. That id is the address: a client dials an id, not a host
name or an IP address, and iroh makes sure the far end holds the matching
private key.

In irsync, the client and the daemon each have their own key
([`identity.rs`](../../../crates/irsync-engine/src/identity.rs)). [Identity and trust](identity-and-trust.md)
explains where the keys come from and how the daemon decides what a key may
reach ([`authz.rs`](../../../crates/irsync-daemon/src/authz.rs)).

## Finding the other side

An id says whom to reach, not where. iroh turns an id into addresses with
*address lookups*, pluggable services that each publish and resolve records:

- **DNS, through pkarr.** [pkarr](https://github.com/pubky/pkarr) records are
  small DNS records signed with the endpoint's own key, so nobody else can
  forge them. n0, the company behind iroh, runs the server that takes them in
  and answers for them. [The DNS lookup](#the-dns-lookup) below goes through
  it step by step.
- **The mainline DHT.** The same signed records, stored in BitTorrent's
  distributed hash table ([BEP 5](https://www.bittorrent.org/beps/bep_0005.html)),
  as signed mutable items
  ([BEP 44](https://www.bittorrent.org/beps/bep_0044.html)). No single
  company runs it.
- **mDNS**, multicast DNS on the local network
  ([RFC 6762](https://www.rfc-editor.org/rfc/rfc6762)).

irsync adds each lookup that is turned on in `build` in
[`endpoint.rs`](../../../crates/irsync-engine/src/net/endpoint.rs). Which are on by default, and what each
one publishes, is in [Connections](connections.md#finding-the-daemon). With
an address given by hand (`--address`), irsync turns every lookup off and
dials that address.

### The DNS lookup

Behind the `dns` setting is one small record per daemon, on a server n0 runs
at `dns.iroh.link`. The daemon puts it there over HTTPS. A client reads it
with an ordinary DNS query, and over HTTPS as well.

**Publishing.** The daemon makes a small DNS packet that holds its relay
address, signs it with its own key, and sends it with an HTTPS `PUT` to
`https://dns.iroh.link/pkarr/<z32-id>`. It sends it again every 5 minutes, and
whenever its relay changes. `<z32-id>` is the daemon's `EndpointId` written in
z-base-32, a way to write the same 32 bytes in 52 letters and digits. The
usual 64 hexadecimal characters do not fit in a DNS name, where each part
may have at most 63. `irsync id list -v` on the server and
`irsync server list -v` on the client print both spellings.

**Looking up.** The client asks in two ways at the same time, and uses
whatever comes back:

- **A DNS query** for the `TXT` record (a record that holds plain text) of
  `_iroh.<z32-id>.dns.iroh.link`. It goes to the DNS server this machine is
  set up to use, like the lookup of any web site. The answer is one line of
  text:

  ```text
  "relay=https://euc1-1.relay.n0.iroh.link./"
  ```

- **An HTTPS `GET`** of the address the daemon published to. This returns the
  signed packet itself, and the client checks the signature. A plain DNS
  answer carries no signature. That is safe, because the client still
  connects only to the key it asked for.

The client then reaches the daemon through that relay, as the next section
describes.

**What this means in practice:**

- It works wherever DNS works, and a DNS server that filters names can break
  it. The HTTPS request does not get around such a filter, because it has to
  look up `dns.iroh.link` first.
- When your DNS server reports an error or does not answer, iroh asks public
  ones instead: Cloudflare, Google and Quad9. After an answer of
  "no such name", iroh asks no other DNS server.
- Publishing needs HTTPS, not only DNS. A firewall can let the client look
  daemons up and still keep a daemon from publishing.

[Check the DNS lookup by hand](../how-to/troubleshooting.md#check-the-dns-lookup-by-hand)
shows how to ask for the record yourself.

**Who sees what:**

- Your DNS server, and whoever runs it, sees which daemon ids this machine
  looks up, and when. So does anyone on the way, when the query is not
  encrypted.
- n0's server sees the same ids. Through the HTTPS requests, it also sees the
  IP addresses of the client that asks and of the daemon that publishes. The
  record itself never holds an IP address.
- Anyone who knows a daemon's id can look up its relay.

On the client, `dns = false`, or `--no-dns` for one sync, stops the lookup.
On the daemon, `dns = false` stops the publishing. DNS is then still used to
find other servers by name, such as the relays, but those queries hold no id.

## Paths: relays and hole punching

Most machines sit behind a NAT, a router that shares one public address
among the machines behind it and drops unsolicited packets from outside. Two
such machines cannot simply send each other packets. iroh deals with this in
two ways.

**Relays.** A relay is a server both sides can reach. Each endpoint keeps a
connection to its home relay, over HTTPS upgraded to a WebSocket
([RFC 6455](https://www.rfc-editor.org/rfc/rfc6455)); the relay protocol is
derived from Tailscale's DERP. The relay forwards QUIC packets between the
two endpoints. It cannot read them: they are encrypted end to end.

To pick its home relay, an endpoint measures how fast each relay it knows
answers, and takes the fastest. By default it knows n0's public relays, so a
client and a daemon each contact all of those when they start. The relays see
the endpoint's IP address. A relay that carries a connection's packets also
sees the ids of both ends. With [a relay of your own](../how-to/direct-and-relay.md#use-your-own-relay)
on both sides, n0's relays are not contacted at all.

With this test, iroh may also send one unencrypted web request, for
`http://<relay>/generate_204`, to a relay it knows. It checks for a network
that shows a login page before it lets you out, as many hotels do: such a
network answers in the relay's place. The request holds no id. iroh skips it
when the relays have already answered over UDP. The test runs when an endpoint
starts, when its network changes and about every 5 minutes. irsync has no
setting for the request alone; without relays (`relay = "disabled"`, or
`--address`) there is none.

**Hole punching.** Both sides send packets to each other's public address at
about the same time, so that each NAT sees outgoing traffic and lets the
answers in ([RFC 5128](https://www.rfc-editor.org/rfc/rfc5128) describes the
technique). To learn its own public address, an endpoint asks the relay
servers, using QUIC address discovery
([draft-ietf-quic-address-discovery](https://datatracker.ietf.org/doc/draft-ietf-quic-address-discovery/)).
The two sides exchange their candidate addresses inside the connection, with
an extension based on
[draft-seemann-quic-nat-traversal](https://datatracker.ietf.org/doc/draft-seemann-quic-nat-traversal/).

A connection starts on the relay and moves to a direct path once hole
punching works. A relay has two jobs: helping the sides connect, and carrying
data when hole punching fails. irsync keeps n0's relays to the first by
default, because they are shared. A sync waits up to `direct_timeout` for a
direct path, and stops if none comes. A relay of your own, or
`--relay transfer`, allows the second job. A sync logs its path at info
level: `reached the daemon through a relay` for first contact, then
`found a direct path` once hole punching works, or `connected directly`
when there was no relay step;
[Connect directly or through a relay](../how-to/direct-and-relay.md) shows
how to check and how to change it.

**Choosing a path.** Two machines can often reach each other in several ways,
such as over the LAN and over a VPN, or over IPv4 and IPv6. iroh uses one path
at a time:

- A direct path always wins over the relay, even when the relay answers faster.
- Among direct paths, the one with the shortest round trip wins: the time a
  packet takes to the other side and back. IPv6 gets a head start of 3 ms.
- iroh moves to another direct path only when that one is at least 5 ms
  better, so that it does not jump back and forth.

It does not measure bandwidth, so a path with a short round trip wins over one
that could carry more data. It closes the direct paths it does not need and
keeps the relay open as a backup.

In irsync, the relay choice and the port mapper are set in
[`endpoint.rs`](../../../crates/irsync-engine/src/net/endpoint.rs). The in-process network tests replace all
of this with a simulated link, plugged in as an iroh custom transport
([`crates/irsync-engine/src/net/netsim/`](../../../crates/irsync-engine/src/net/netsim)).

## QUIC

QUIC ([RFC 9000](https://www.rfc-editor.org/rfc/rfc9000)) is a transport
protocol over UDP. Like TCP, it delivers bytes reliably and in order, and it
backs off when the network is congested. Unlike TCP, it carries many
independent streams in one connection, encrypts everything, and can keep a
connection alive while the network path under it changes.

iroh's QUIC implementation is noq, a fork of the Rust library quinn. irsync
sets its transport parameters in `transport_config` in
[`endpoint.rs`](../../../crates/irsync-engine/src/net/endpoint.rs): the idle timeout and keep-alive, the
flow-control windows, the stream limits, the congestion controller and how
often the peer acknowledges.

Each UDP socket asks the kernel for a 7 MiB buffer each way. Many kernels
give less, and on a link with a long round trip the receiver then drops
packets. irsync warns when that happens, on either side; see
[Tune the kernel for long-distance links](../how-to/troubleshooting.md#tune-the-kernel-for-long-distance-links).

## TLS 1.3 inside QUIC

QUIC has a handshake of its own (RFC 9000, section 7), and that handshake
carries a TLS 1.3 handshake
([RFC 8446](https://www.rfc-editor.org/rfc/rfc8446)) in its first packets.
The keys TLS agrees on then encrypt every packet after that
([RFC 9001](https://www.rfc-editor.org/rfc/rfc9001)). iroh uses the rustls
TLS library.

Two TLS extensions matter here:

- **Raw public keys** ([RFC 7250](https://www.rfc-editor.org/rfc/rfc7250)).
  Instead of a certificate signed by an authority, each side presents its
  bare Ed25519 public key and proves it holds the private key. The key is
  the `EndpointId`, so the handshake proves identity directly. Both sides
  present a key: the daemon learns the client's id from the handshake
  (`conn.remote_id()` in [`daemon.rs`](../../../crates/irsync-daemon/src/daemon.rs)), before any irsync
  message.
- **ALPN**, application-layer protocol negotiation
  ([RFC 7301](https://www.rfc-editor.org/rfc/rfc7301)). The client names the
  protocol it wants to speak, and the server accepts it only if it speaks it
  too. irsync's is `irsync/1` (`ALPN` in [`src/lib.rs`](../../../crates/irsync-proto/src/lib.rs)).
  The daemon's endpoint accepts nothing else. The version of irsync's own
  protocol travels separately, in `Hello`.

**The key exchange.** The two sides agree on the connection's keys with
`X25519MLKEM768`, a hybrid of two methods: X25519, the classical one, and
ML-KEM, which is built to hold against a quantum computer
([FIPS 203](https://csrc.nist.gov/pubs/fips/203/final)). The keys are safe
as long as either of the two holds. irsync offers the hybrid first and the
classical groups after it (`crypto_provider` in
[`endpoint.rs`](../../../crates/irsync-engine/src/net/endpoint.rs)), so a peer that does not know the
hybrid, such as an irsync built without it, still connects, with P-384.
P-384 comes before X25519 in the list because rustls, the TLS library, prefers
it on the daemon's side whatever the client's order. A client sends its half of
the exchange for the hybrid and for P-384 in its first message, so falling back
costs it no extra round trip. A client that has only an X25519 half ready is
asked again, which costs it one.
ML-KEM comes from aws-lc-rs, the crypto library rustls runs on here.

To refuse a connection that did not get the hybrid, set
`pq_key_exchange = "require"`; see
[Post-quantum key exchange](../reference/configuration.md#post-quantum-key-exchange).
It is a check after the handshake, before the first irsync message: both
sides still offer the classical groups. That way the side that refuses can say
why, where a failed handshake would not. The connections to relays and lookup
servers use the same list. n0's public ones know the hybrid too, but a relay of
your own on an older version may not, and it keeps working. Nobody on the path
can take the hybrid out of the offer unnoticed, since TLS signs the whole
handshake.

**The cipher.** The client lists the ciphers it can use, best first, and the
daemon takes the first one it knows too. A client puts AES-256-GCM first, or
ChaCha20-Poly1305 on a CPU without AES instructions, where AES is slow. A
daemon on such a CPU is set to take ChaCha20 only; see
[Ciphers](../reference/configuration.md#ciphers). The list is readable on the
path, so ChaCha20 first tells an observer that the client has a small CPU.

The group a connection got is in the logs at info level (`-vv`):
`handshake done key_exchange=X25519MLKEM768` on the client and
`connection accepted` with the same field on the daemon. The client's
`-vv` summary names it too, after `direct` or `relay`.

With `SSLKEYLOGFILE` set, rustls writes the TLS secrets to a file so that
Wireshark can decrypt a packet capture; see
[Trace and capture the protocol](../contributing/protocol-debugging.md#the-key-log).

## Streams and flow control

A QUIC stream is an ordered byte stream inside the connection. Either side
can open one, and it is either bidirectional or unidirectional (one side
writes, the other reads). Streams are independent: a lost packet holds up
only the streams whose data it carried.

Each stream has an id. Its two lowest bits say who opened it and what kind it
is (RFC 9000, section 2.1): 0, 4, 8, … are bidirectional streams opened by
the client, 2, 6, 10, … unidirectional ones opened by the client, and 3, 7,
11, … unidirectional ones opened by the server. The trace below shows these
ids.

Flow control keeps a fast sender from overrunning a slow reader. The reader
grants how many bytes it will take, per stream and for the whole connection,
and raises the limit as it reads. It also grants how many streams the other
side may have open at once. irsync's numbers are in `transport_config`: 8 MiB
per stream, 64 MiB per connection, up to 256 unidirectional and 8
bidirectional streams.

## Multipath

QUIC's multipath extension
([draft-ietf-quic-multipath](https://datatracker.ietf.org/doc/draft-ietf-quic-multipath/))
lets one connection use several network paths, each with its own packet
numbers and congestion state. iroh turns it on and treats the relay and each
direct address as paths of the same connection. Moving from the relay to a
direct path is moving traffic to another path, not opening a new connection:
streams carry on untouched, and irsync never notices.

irsync only watches which path is in use: the trace and the capture record a
`PathChange` whenever it changes (`selected_path` in
[`tap.rs`](../../../crates/irsync-engine/src/net/tap.rs)).

## irsync's layer

On top of the streams, irsync sends protobuf messages, defined in
[`crates/irsync-proto/proto/irsync/v1/`](../../../crates/irsync-proto/proto/irsync/v1). Each message is a *frame*: its length as a protobuf
varint (a number written 7 bits per byte), then the message's bytes. This is
protobuf's standard length-delimited form. `write_msg` and `read_msg` in
[`frame.rs`](../../../crates/irsync-engine/src/net/frame.rs) write and read frames; a frame over 16 MiB is
refused before anything is allocated for it.

A session uses three kinds of stream, all opened by the side that dials,
except data streams on a pull:

- the **control stream**, the client's first bidirectional stream: the
  handshake, then the plan, the chunk lists, the requests and the
  acknowledgements ([`engine.rs`](../../../crates/irsync-engine/src/session/engine.rs));
- the **listing stream**, the second bidirectional one: each half carries one
  side's listing ([`listing_stream.rs`](../../../crates/irsync-engine/src/session/listing_stream.rs));
- **data streams**, unidirectional, from the side that sends files to the side
  that receives them, one per run of chunks of one file
  ([`data_stream.rs`](../../../crates/irsync-engine/src/data_stream.rs) opens them,
  [`file_io.rs`](../../../crates/irsync-engine/src/session/receiver/file_io.rs) accepts them). On a push the client opens them; on a pull the daemon does.

When a connection ends, the side that closes it gives a QUIC application
close code: 0 done, 1 unauthorized, 2 rejected, 3 superseded, 4 idle.
[Protocol](../reference/protocol.md#connection) lists what each one means for
the client.

## One push, message by message

Here is a real push of two small files, `a.txt` (6 bytes) and `b.txt` (12
bytes), from a client to a daemon on the same machine, into an empty export
`photos`. The client ran with the protocol trace on:

```sh
RUST_LOG=info,irsync::wire=trace irsync -av --address 127.0.0.1:57528 ./src/ <daemon-id>:photos/
```

The whole exchange, before the trace goes through it step by step. Each
group names the stream its messages take; the file data is the line in
aqua:

```d2
shape: sequence_diagram
client
daemon
handshake: "control stream" {
  client -> daemon: "Hello: push into photos"
  daemon -> client: "HelloReply: the session id"
}
listing: "listing stream" {
  client -> daemon: "its listing: the directory, a.txt, b.txt"
  daemon -> client: "its listing: the directory"
}
plan: "control stream" {
  daemon -> client: "PlanItem a.txt, PlanItem b.txt"
  client -> daemon: "ChunkListStart for each"
  daemon -> client: "NeedChunks: chunk 0 of each"
}
data: "data streams 2 and 6" {
  client -> daemon: "DataChunk: a.txt and b.txt, side by side" {class: route}
}
place: "control stream" {
  daemon -> client: "MayPlace a.txt, b.txt"
  client -> daemon: "PlaceVerdict: unchanged"
  daemon -> client: "FileAck DONE, for each"
  daemon -> client: "SessionDone: 2 files, 18 bytes"
}
```


These are the client's `irsync::wire` lines, trimmed to fit: the timestamp,
the log span and the fields that are the same on every line (`side`, `conn`,
`session`) are cut, `STREAM_KIND_` and `DIRECTION_` are dropped from the
values, the session id is shortened, and some file metadata is replaced by
`…`. [Trace and capture the protocol](../contributing/protocol-debugging.md#the-text-trace)
shows a full line.

**The connection.** iroh reports the path it chose, here a direct UDP path to
the address given, and the client opens the control stream, QUIC stream 0.

```text
PathChange { remote: "ip:127.0.0.1:57528" } dir="UNSPECIFIED" stream="UNSPECIFIED" quic_stream=0 file=-
StreamEvent { kind: OPENED } dir="UNSPECIFIED" stream="CONTROL" quic_stream=0 file=-
```

**The handshake.** `Hello` names the protocol version and asks for a
`push`: the remote path, the chunking parameters and the rsync flags. The
daemon has already checked the client's key during the TLS handshake. It
answers with a `HelloReply` holding a `HelloAck` and a new session id.

```text
Hello { protocol_version: 8, build: BuildInfo { … }, push: SyncRequest { path: "photos", contents_only: true, chunk_min: 65536, chunk_avg: 262144, chunk_max: 1048576, preserve: Preserve { links: true, perms: true, times: true, … }, recursive: true } } dir="SENT" stream="CONTROL" quic_stream=0 file=-
HelloReply { ack: HelloAck { session_id: 0x88f83bf9…, build: BuildInfo { … } } } dir="RECEIVED" stream="CONTROL" quic_stream=0 file=-
```

**The listings.** The client opens the listing stream, QUIC stream 4 (the
next client bidirectional stream), and names the session on it. Then both
sides list at once, each on its own half: the client its source directory and
two files, the daemon its export, which holds only the directory itself. Each
half ends with a `ListingEnd` and the end of the half.

```text
StreamEvent { kind: OPENED } dir="UNSPECIFIED" stream="LISTING" quic_stream=4 file=-
ListingStreamHeader { session_id: 0x88f83bf9… } dir="SENT" stream="LISTING" quic_stream=4 file=-
ListingFrame { entry: FileEntry { kind: DIRECTORY, size: 80, … } } dir="SENT" stream="LISTING" quic_stream=4 file=-
ListingFrame { entry: FileEntry { path: "a.txt", size: 6, … } } dir="SENT" stream="LISTING" quic_stream=4 file=-
ListingFrame { entry: FileEntry { path: "b.txt", size: 12, … } } dir="SENT" stream="LISTING" quic_stream=4 file=-
ListingFrame { end: ListingEnd { count: 3 } } dir="SENT" stream="LISTING" quic_stream=4 file=-
StreamEvent { kind: FINISHED } dir="SENT" stream="LISTING" quic_stream=4 file=-
ListingFrame { entry: FileEntry { kind: DIRECTORY, size: 40, … } } dir="RECEIVED" stream="LISTING" quic_stream=4 file=-
ListingFrame { end: ListingEnd { count: 1 } } dir="RECEIVED" stream="LISTING" quic_stream=4 file=-
StreamEvent { kind: FINISHED } dir="RECEIVED" stream="LISTING" quic_stream=4 file=-
```

Heartbeats, which say "this side is busy", go back and forth on the control
stream throughout; they are left out here.

**The plan.** The daemon, the receiver on a push, compares the listings and
asks for both files. It gives each a file id, which later messages use
instead of the path. No `action` is printed: fields at their default value
are left out, and the default is `WHOLE`, send the whole file.

```text
ReceiverFrame { plan: PlanItem { file_id: 1, path: "a.txt" } } dir="RECEIVED" stream="CONTROL" quic_stream=0 file=1
ReceiverFrame { plan: PlanItem { file_id: 2, path: "b.txt" } } dir="RECEIVED" stream="CONTROL" quic_stream=0 file=2
```

**Chunk lists and requests.** The client hashes each file and sends its chunk
list: here one chunk per file, whose hash equals the whole file's. The daemon
has none of the chunks and asks for chunk 0 of each.

```text
SenderFrame { chunk_list_start: ChunkListStart { file_id: 1, whole_hash: Hash { bytes: 8e4c7c1b99dbfd50e7a95185fead5ee1448fa904a2fdd778eaf5f2dbfd629a99 }, total: 1, stat: SourceStat { size: 6, … }, chunks: [ChunkRecord { len: 6, hash: Hash { bytes: 8e4c7c1b… } }], … } } dir="SENT" stream="CONTROL" quic_stream=0 file=1
SenderFrame { chunk_list_start: ChunkListStart { file_id: 2, whole_hash: Hash { bytes: 07c6fb3c62e3e04169dbe5acf2dba4a25213680c5f60e0fc557d94a2085db649 }, total: 1, stat: SourceStat { size: 12, … }, chunks: [ChunkRecord { len: 12, hash: Hash { bytes: 07c6fb3c… } }], … } } dir="SENT" stream="CONTROL" quic_stream=0 file=2
ReceiverFrame { need: NeedChunks { file_id: 2, chunk_idx: [0] } } dir="RECEIVED" stream="CONTROL" quic_stream=0 file=2
ReceiverFrame { need: NeedChunks { file_id: 1, chunk_idx: [0] } } dir="RECEIVED" stream="CONTROL" quic_stream=0 file=1
```

**The data.** The client opens one unidirectional stream per file, QUIC
streams 2 and 6, and sends each chunk on it after a `DataStreamHeader`. The
two streams run side by side. The trace never prints file content: a chunk
shows as its length and the start of its BLAKE3 hash, which matches the chunk
list above.

```text
StreamEvent { kind: OPENED } dir="UNSPECIFIED" stream="DATA" quic_stream=2 file=-
DataStreamHeader { session_id: 0x88f83bf9…, file_id: 2, length: 12 } dir="SENT" stream="DATA" quic_stream=2 file=2
StreamEvent { kind: OPENED } dir="UNSPECIFIED" stream="DATA" quic_stream=6 file=-
DataChunk { data: <12 bytes, blake3 07c6fb3c62e3e041> } dir="SENT" stream="DATA" quic_stream=2 file=2
DataStreamHeader { session_id: 0x88f83bf9…, file_id: 1, length: 6 } dir="SENT" stream="DATA" quic_stream=6 file=1
StreamEvent { kind: FINISHED } dir="SENT" stream="DATA" quic_stream=2 file=2
DataChunk { data: <6 bytes, blake3 8e4c7c1b99dbfd50> } dir="SENT" stream="DATA" quic_stream=6 file=1
StreamEvent { kind: FINISHED } dir="SENT" stream="DATA" quic_stream=6 file=1
```

**Placing the files.** The daemon has verified each file against its chunk
list and asks whether it may place it. The client checks that the source has
not changed since it was hashed and says yes (`changed: false`, the default,
so not printed). The daemon then places the file and acknowledges it, and
gives back the room the chunk list took.

```text
ReceiverFrame { may_place: MayPlace { file_id: 1, gen: 1 } } dir="RECEIVED" stream="CONTROL" quic_stream=0 file=1
ReceiverFrame { may_place: MayPlace { file_id: 2, gen: 1 } } dir="RECEIVED" stream="CONTROL" quic_stream=0 file=2
SenderFrame { place_verdict: PlaceVerdict { file_id: 1, gen: 1 } } dir="SENT" stream="CONTROL" quic_stream=0 file=1
SenderFrame { place_verdict: PlaceVerdict { file_id: 2, gen: 1 } } dir="SENT" stream="CONTROL" quic_stream=0 file=2
ReceiverFrame { ack: FileAck { file_id: 1, status: DONE } } dir="RECEIVED" stream="CONTROL" quic_stream=0 file=1
ReceiverFrame { list_room: ListRoom { records: 1 } } dir="RECEIVED" stream="CONTROL" quic_stream=0 file=-
ReceiverFrame { ack: FileAck { file_id: 2, status: DONE } } dir="RECEIVED" stream="CONTROL" quic_stream=0 file=2
ReceiverFrame { list_room: ListRoom { records: 1 } } dir="RECEIVED" stream="CONTROL" quic_stream=0 file=-
```

**The end.** The daemon sends the session's totals, and both halves of the
control stream finish. The connection then closes with code 0, `done`.

```text
ReceiverFrame { done: SessionDone { files_placed: 2, bytes_received: 18, created: 2, placed_size: 18 } } dir="RECEIVED" stream="CONTROL" quic_stream=0 file=-
StreamEvent { kind: FINISHED } dir="RECEIVED" stream="CONTROL" quic_stream=0 file=-
StreamEvent { kind: FINISHED } dir="SENT" stream="CONTROL" quic_stream=0 file=-
```

The daemon's trace of the same push shows the same messages with `sent` and
`received` swapped. What each message means in full is in
[Protocol](../reference/protocol.md#control-messages); why the receiver
plans and the sender only answers is in
[The transfer algorithm](transfer-algorithm.md).

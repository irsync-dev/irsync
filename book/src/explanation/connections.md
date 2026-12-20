# Connections

`irsync` connects a client and a daemon with iroh, over QUIC. A daemon is
addressed by its `EndpointId`, the public half of its key, not by a host name
or an IP address. This page explains how a client gets from that id to a
working connection, and what keeps the connection going. The steps to change
each part are in
[Connect directly or through a relay](../how-to/direct-and-relay.md).
[Networking](networking.md) explains the layers underneath (lookups, hole
punching, QUIC, TLS and streams) and the standards behind them.

## Finding the daemon

A daemon publishes where it can be reached, in up to three places, each turned
on or off by a key of the same name in [`[daemon]`](../reference/configuration.md#daemon):

- `dns`: n0's DNS service, through signed pkarr records. The daemon publishes
  over HTTPS, and a client looks it up with an ordinary DNS query and over
  HTTPS; see [The DNS lookup](networking.md#the-dns-lookup).
- `dht`: the mainline DHT, with the same kind of record.
- `mdns`: the local network.

A client looks the `EndpointId` up in the same places. Each can be turned off
per server or in `[defaults]`, with the same three keys, and `--no-dht`,
`--no-dns` and `--no-mdns` turn one off for one sync.

The DNS and DHT records carry only the daemon's relay address, never its IP
addresses: that is iroh's default, so that publishing an id does not publish
where the machine is. mDNS announces the daemon's local addresses, and only on
the local network.

Whatever a lookup returns, the connection is to the key and nothing else: the
TLS handshake inside QUIC proves both keys (see
[Networking](networking.md#tls-13-inside-quic)). A lookup that returns a wrong
address leads to a failed connection, not to a wrong peer.

## Relays

A relay is a server both sides can reach. It forwards QUIC packets that are
encrypted end to end between the client and the daemon; it cannot read or
change them. n0 runs public relays, which are the default.

```d2
vars: { d2-config: { layout-engine: elk } }
direction: right
mobile: "mobile network, behind CGNAT" {
  style.font-size: 16
  client
}
lan: "LAN, behind router NAT" {
  style.font-size: 16
  daemon
}
relay
mobile.client -- relay: 1. through the relay
relay -- lan.daemon
mobile.client -- lan.daemon: 2. direct, after hole punching {class: route}
```

A relay has two jobs. The first is to help the two sides connect: a
connection starts through a relay and moves to a direct path when hole
punching succeeds. The second is to carry the data when no direct path
exists. n0's relays are shared by many users, so irsync keeps them to the
first job by default (`relay = "connect"`). A sync runs only over a direct
path, or over a relay you run. `relay = "transfer"` gives n0's relays the
second job too.

Every packet that takes a relay detour is slower than a direct one. When one
end sits behind a symmetric NAT, as many mobile and carrier-grade NATs are,
and the other behind a symmetric or port-restricted NAT, hole punching fails
and the connection stays on the relay. A sync that finds no direct path in
`direct_timeout` (15 seconds) stops and says so. For these networks a
self-hosted relay near the daemon is the better choice than the shared public
ones. See [Connect directly or through a relay](../how-to/direct-and-relay.md).

Relays can be refused, on either side. A client with relays off still looks
the daemon up, but since the DNS and DHT records carry only a relay address,
it finds a daemon through mDNS on the local network or through an address it
is given. A daemon with relays off has nothing to publish in DNS or the
DHT; it warns at start when `dht` is on.

## Direct addresses

Given an address, through `--address` or a host's `address` key, the client
dials it and nothing else: no relay, no DNS, no DHT, no mDNS and no port
mapper. This is how two `irsync` processes talk on one machine, on a LAN, or
without internet access. The `EndpointId` is still required and still checked,
so an address only says where to knock, not whom to trust. Over the
connection, both sides still tell each other their local addresses, and iroh
may open more paths to them. A client given an address binds to the one
local address it dials from, so it offers no other; a daemon whose `listen`
names a specific address offers only that one. Together they keep the
connection on the dialled path (see
[Keep to one path](../how-to/direct-and-relay.md#keep-to-one-path)).

On the daemon's side, `listen` pins the sockets it binds, at most one IPv4 and
one IPv6, and `portmap` asks the router for a port mapping with UPnP, PCP or
NAT-PMP. Pinning the sockets does not stop the publishing or the relay; an
isolated daemon turns those off one by one.

## Keeping a connection alive

Two timers watch a connection, at different scales:

- **QUIC's own idle timeout, 60 seconds.** Both sides send a keep-alive every
  5 seconds, so this fires only when the path is gone: a laptop that sleeps,
  a network that drops.
- **The daemon's `idle_timeout`, 30 minutes by default.** The daemon drops an
  authenticated connection on which nothing has happened for that long.
  Something happening means any control message or file data on the wire, and
  also local progress on either side: chunks written or copied, hashing,
  finalizing a file (the `fsync` and the whole-file check of a large `.part`),
  and each deletion. Hashing counts as progress every 64 MiB read, so a large
  file being hashed keeps the connection alive. A side with local progress
  sends a heartbeat every half second, so that the other side sees it.

When a connection drops, the client redials for up to `reconnect` (one day by
default) and resumes the session. A file that was being finalized when the
connection dropped does not fail: the resumed session waits up to 60 seconds
for the earlier connection's finalize to release the `.part` file before it
reports the file busy.

`idle_timeout = "0"` disables the daemon's limit; see
[Configuration](../reference/configuration.md#daemon).

## Congestion control

The side that sends picks QUIC's congestion controller: the client for a push,
the daemon for a pull. The setting is `congestion`, in `[defaults]`, in a host's
table or in `[daemon]`, and takes `bbr`, the default, or `cubic`.

- **BBR** keeps the queue at the bottleneck short and copes with random loss,
  as on mobile links.
- **Cubic** keeps the link busier when the return path delays the
  acknowledgements. That is typically an upload on a home line whose download
  is busy with other traffic: the queued download holds up the upload's
  acknowledgements, and BBR then keeps too little data in flight to bridge the
  delay. Cubic fills the line's queue instead, which adds latency for
  everything else on the line while it sends.

The two were compared on simulated links in two situations. On a home line
with a 1 Mbit/s upload, while video streaming kept the download busy, Cubic
was about 1.6 to 2 times as fast as BBR. On a mobile link in a moving
vehicle, whose speed keeps changing and which loses packets in bursts, BBR
was faster: the same syncs took 27 to 87% longer with Cubic. While Cubic
sent, its full queue added about half a second of delay for everything else
on the line.

Neither wins everywhere. A slow sync on a bad mobile link hurts more than a
slow one on a good line, so BBR stays the default. Set `congestion =
"cubic"` on the side that sends if you sync a lot over a steady wired line
whose download is often busy, and the extra delay for others on the line
while it sends is acceptable.

The numbers come from irsync's network test rig, in early November 2026;
the transfer has changed since, so read them as the size of the difference,
not as exact speeds. [Network stress with netstress](../contributing/netstress.md)
describes the rig and how to repeat the runs.

## Acknowledgements

The side that receives tells the sender which packets have arrived. Each of
these acknowledgements costs both sides some CPU. On a push, the client asks
the daemon for one per ten packets, and for one after 1 ms at the latest. On a
pull, the daemon asks the client for one per packet.

The setting is `ack_every`, in `[defaults]` or in a server's table, and it
applies to pushes. Below about 115 Mbit/s fewer than ten packets arrive in
1 ms, so there the 1 ms decides and a higher number changes nothing. Above
that the number decides. On a 1 Gbit/s link, 10 used clearly less CPU than 1
for large files, and 32 or 64 were no better, so there is seldom a reason to
change it.

# Connect directly or through a relay

By default a client finds the daemon by its `EndpointId` and connects through
one of n0's public relays. The relay only helps the two sides meet. The sync
itself runs over a direct path, once hole punching succeeds. This page shows
how to see which path a sync took, and how to change that: allow transfers
over n0's relays, use your own relay, refuse relays, turn the lookups off, or
dial a known address. Why it works
this way is in [Connections](../explanation/connections.md).

## See which path a sync took

Run the sync with `-vv`:

```sh
irsync -avv ~/Photos/ myserver:photos/
```

The first line of the summary at the end of each session names the path,
`direct` or `relay`:

```text
session 1/1  push  ~/Photos/ -> myserver:photos/  wall 3:12  direct
```

The live progress block (`--progress`) shows the same word while the sync runs.

## What the default does

The default is `relay = "connect"`. n0's relays are used to connect, and a
sync runs only over a direct path. When a sync has no direct path after 15
seconds, it stops and says so:

```text
no direct path to myserver after 15s; n0's relays are used only to connect.
  Allow transfers over them with --relay transfer (the daemon must allow them too), or run a relay of your own and set it on both sides (--relay URL).
```

Listing a server's exports and `irsync pair`'s check are not syncs. They may
use any relay.

The daemon holds the same rule. After it reads a push or pull request, it
waits up to its own `direct_timeout` for a path it allows. If none comes, it
closes the connection, and the client prints:

```text
the daemon closed the connection: this daemon allows syncs only over a direct path, and none was found; its owner can set relay to transfer or to a relay of their own
```

The stricter side wins. If the direct path goes quiet for 10 seconds during
a sync, with only n0's relays left, or the path moves onto one of them, the
sync closes the connection and dials again, as after a network drop. It
closes before iroh would send the sync's data over n0's relay. Run the same
command again to resume.

## Wait longer for a direct path

`direct_timeout` is how long a sync waits for a direct path. The default is
`15s`.

- For one sync: `irsync -a --direct-timeout 30s ~/Photos/ myserver:photos/`
- For one server: `irsync config set servers.myserver.direct_timeout 30s`
- For every server: `irsync config set defaults.direct_timeout 30s`
- On the daemon: `irsync config set daemon.direct_timeout 30s`

The flag wins over the server's key, which wins over `[defaults]`, which wins
over the built-in 15 seconds. The client waits for the daemon's first
answer at least its own `direct_timeout` plus 5 seconds, even when its
`--idle-timeout` is shorter, so the daemon has time to explain a refusal.
The client cannot know the daemon's value: when you raise the daemon's
`direct_timeout`, raise the clients' to match, or keep their `idle_timeout`
above it.

## Allow transfers over n0's relays

When the machines cannot get a direct path, and a relay of your own is not
an option, let syncs run over n0's relays. They are shared and slow.

- For one sync, on the client:

  ```sh
  irsync -a --relay transfer ~/Photos/ myserver:photos/
  ```

- For one server, or for every server:

  ```sh
  irsync server add myserver <id> --relay transfer
  irsync config set defaults.relay transfer
  ```

- On the daemon, which then also serves syncs that arrive over n0's relays:

  ```sh
  irsync config set daemon.relay transfer
  ```

Started in a terminal, the daemon prints `relay: transfer (n0)` in its
banner. With the default it prints `relay: connect (n0)`. A daemon
started by a service prints no banner.

The old value `default` is gone. A config or flag that still says it is
refused, and the message names `connect` and `transfer`.

## Refuse relays

`relay = "disabled"` uses no relay at all. A sync that cannot get a direct
path then fails instead of running through a relay.

- For one sync, on the client:

  ```sh
  irsync -a --relay disabled ~/Photos/ myserver:photos/
  ```

- For every sync to one server, or to every server:

  ```sh
  irsync server add myserver <id> --relay disabled
  irsync config set defaults.relay disabled
  ```

- On the daemon, which then neither uses a relay nor is reachable through one:

  ```sh
  irsync config set daemon.relay disabled
  ```

The lookups stay on. A daemon's DNS and DHT records carry only its relay
address, though, so a client that refuses relays finds the daemon through mDNS
on the local network, or through an address you give it
([below](#dial-a-known-address)). A daemon with relays off and `dht` on logs a
warning at start, since its DHT records would be empty.

## Use your own relay

Clients and daemons behind a symmetric NAT on both ends cannot hole-punch and
stay on the relay. A relay of your own, near the daemon, serves them better
than the shared public relays. iroh ships one as `iroh-relay`. Syncs may run
over your relay. Only n0's relays are held back: a sync that would land on
one of them is still stopped.

1. Run `iroh-relay` on a host both sides can reach.
   [Run your own relay](run-your-own-relay.md) shows how, step by step.

2. Point the daemon at it, then [reload](change-exports.md#reload-the-daemon-settings):

   ```sh
   irsync config set daemon.relay https://relay.example.net
   ```

3. Point the client at it, for one server or for all:

   ```sh
   irsync server add myserver <id> --relay https://relay.example.net
   irsync config set defaults.relay https://relay.example.net
   ```

   For one sync, `--relay URL` does the same.

The client looks for the daemon on its own relay, and through the lookups as
well. When both sides name the same relay, it needs no lookup: you can turn
them all off. Keep n0's DNS service or the DHT on if some of your daemons use
another relay. Without them, the client finds those daemons only by
[their address](#dial-a-known-address).
[Which outside servers irsync contacts](../explanation/outside-servers.md#without-n0)
shows how to do without n0.

## Turn the lookups off

- On the client, `--no-dht`, `--no-dns` and `--no-mdns` skip a lookup for
  one sync. A server's
  `dht`, `dns` and `mdns` keys, or `[defaults]`'s, turn a lookup off for
  good:

  ```sh
  irsync server add myserver <id> --dht no --mdns no
  irsync config set defaults.dns false
  ```

- On the daemon, the same three keys in `[daemon]` say where it publishes
  its addresses:

  ```sh
  irsync config set daemon.dht false
  irsync config set daemon.mdns false
  ```

- For a server paired over ssh, `irsync pair --server-no-dht` sets the
  daemon's `dht = false` for you (see
  [Your first sync](../tutorial/first-sync.md#the-quick-way-over-ssh)).

## Dial a known address

Two `irsync` processes on one machine, on one LAN, or anywhere without
internet access need no relay and no lookup. `listen` alone only pins the
sockets; it does not isolate the daemon. Turn everything off explicitly.

1. On the daemon, in `irsync.toml`:

   ```toml
   [daemon]
   listen = ["127.0.0.1:0"]   # at most one IPv4 and one IPv6 entry; port 0 = daemon picks
   relay = "disabled"
   portmap = false            # no UPnP/PCP/NAT-PMP gateway probing
   dht = false
   dns = false
   mdns = false
   ```

   `--listen ADDR` on the command line replaces the `listen` list.

2. Start the daemon and read its address from stdout:

   ```text
   endpoint id: <id>
   listening on: 127.0.0.1:43210
   ```

3. On the client, dial that address, for one sync or for good:

   ```sh
   irsync -a --address localhost:43210 ./src <id>:data/
   irsync server add local <id> --address 127.0.0.1:43210
   ```

   The second command writes this table:

   ```toml
   [servers.local]
   endpoint_id = "<id>"
   address = ["127.0.0.1:43210"]
   ```

`--address` takes `ip:port`, `[ipv6]:port` or `host:port`, may be repeated,
and resolves host names with the system resolver. With an address the client
turns its relay, DNS, DHT, mDNS and port mapper off. The daemon's
`EndpointId` is still required and still checked. `--address` together with
`--relay` is refused.

### Keep to one path

An address picks where the connection starts. Once connected, the two sides
still tell each other their local addresses, and iroh may open more paths
between them and move the transfer to the one with the shortest round trip: a
LAN path instead of the VPN you dialled, say
([how iroh chooses](../explanation/networking.md#paths-relays-and-hole-punching)).
Neither irsync nor iroh can turn that exchange off, but each side offers only
the addresses its sockets are bound to:

- **The client**, given an address, binds to the local address the system
  sends from to reach it, one for IPv4 and one for IPv6, taken from the
  first given address of each. It offers the daemon nothing else. If that
  local address goes away, say when a VPN drops, the sync fails and redials
  instead of moving to another network. Addresses of one IP version share
  that local address, so a second address that needs another one may not be
  reachable.
- **The daemon** offers every address it listens on. `listen` with a
  specific address, as in step 1, offers only that one. Without `listen`,
  or with `0.0.0.0` or `[::]`, it offers each of its interfaces, and the
  client opens paths to them as well.

With both, the connection keeps to the path you dialled.

## See also

- [Configuration](../reference/configuration.md#servers): the `relay`,
  `address`, `dht`, `dns` and `mdns` keys.
- [Command line](../reference/command-line.md#irsync-flags): `--relay`,
  `--no-dht`, `--no-dns`, `--no-mdns`, `--address`.

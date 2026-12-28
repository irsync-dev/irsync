# Which outside servers irsync contacts

irsync sends your files only to the machine you sync with, encrypted. But to
find each other and connect, the two sides ask other computers for help. This page lists
them all, says what each one can see, and shows how to do without them.

irsync sends no usage data to anyone, and never looks for updates on its own.

## With the default settings

n0 is the company behind [iroh](https://iroh.computer), the library irsync
connects with.

| Who | What for | What they see |
| --- | --- | --- |
| n0's DNS service, `dns.iroh.link` | The daemon leaves a note there that says which relay it uses. The client looks it up. | The IP address of both machines, the daemon's id, and when it is looked up. |
| n0's public relays, under `relay.n0.iroh.link` | They help the two sides connect. A sync does not run over them unless you allow it. | The IP address of both machines, and the ids of two sides that connect through them. Never your files or their names. |
| The mainline DHT, a public network of BitTorrent users' computers | A second place for the same note. | The computers asked see your IP address and which daemon it is about. Those that keep the note see the daemon's id. |
| Your DNS server | It finds the servers above by name. | The names, which include the daemon's id. |
| Your router | The daemon and the client ask it to let the other side in (UPnP, PCP or NAT-PMP). | Nothing that leaves your network. |

A few details:

- **The DHT means many strangers.** Within seconds, a daemon or a client
  exchanges packets with hundreds of computers that anyone may run. A strict
  network may block that.
- **The note holds no IP address,** only the daemon's relay. Anyone who knows
  the daemon's id can read it.
- **When your DNS server fails,** iroh asks those of Cloudflare, Google and
  Quad9.
- **On your local network,** the daemon announces itself with mDNS. That does
  not leave the network.

[Networking](networking.md) explains how each of these works.

Some commands fetch files, only when you run them: the install script from
irsync.org and GitHub, and `irsync update` and `irsync pair` from GitHub.
Package managers and container images use their own servers. If you set
[`otlp_endpoint`](../reference/configuration.md#telemetry), irsync sends its
telemetry to the server you name there.

## Without the DHT

Turn it off on both sides. The two then find each other through n0's DNS
service.

```sh
irsync config set daemon.dht false      # on the server
irsync config set defaults.dht false    # on the client
```

## Without n0

This needs [a relay of your own](../how-to/direct-and-relay.md#use-your-own-relay),
on a machine both sides can reach. Name it on both sides and turn n0's DNS
service off:

```sh
# on the server
irsync config set daemon.relay https://relay.example.net
irsync config set daemon.dns false

# on the client
irsync config set defaults.relay https://relay.example.net
irsync config set defaults.dns false
```

The client looks for the daemon on its own relay first, so it needs no lookup
when both sides name the same relay. You can turn the DHT off as well, as in
[Without the DHT](#without-the-dht), and then irsync asks nobody else.

The DHT is still useful for a daemon on another relay. With both lookups off,
the client looks on its own relay only. When the daemon is not there, the client
says so, and names the settings to change.

## Without anyone

If the client can reach the server at an address, irsync needs nobody else. That
is so on your local network, over a VPN, or when you open a port for the
daemon.

```sh
irsync -a --address server.example.net:4433 ~/Photos/ myserver:photos/
```

With `--address`, the client uses no relay and no lookup. If you give a name
and not an IP address, it still asks your DNS server for that one name. The
server has to be told as well; [Dial a known address](../how-to/direct-and-relay.md#dial-a-known-address)
has its settings.

## Changing the settings

- The daemon needs a [reload](../how-to/change-exports.md#reload-the-daemon-settings)
  after a change.
- A setting saved for one server wins over `[defaults]`: see
  [Configuration](../reference/configuration.md#servers).

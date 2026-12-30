# Run your own relay

Some networks never allow a direct path between two machines. By default a
sync then stops, because n0's public relays are shared and only help to
connect. A relay of your own can carry the sync instead. It sees which machines
talk to each other, but it cannot read what they send.

This guide sets one up on a small rented Linux server, with `iroh-relay`, the
relay that belongs to iroh. You need:

- a server with a public IP address that runs systemd, and `sudo` on it
- a domain name you can add a record to
- irsync on your client and your server already, as in
  [Your first sync](../tutorial/first-sync.md)

Everything a sync sends goes into the relay and out again, so check how much
traffic your provider includes.

The examples use `relay.example.net`. Put your own name in its place.

## 1. Give the relay a name

Add a DNS record for `relay.example.net` that points to the server's IP
address: an `A` record for IPv4 and, if the server has IPv6, an `AAAA` record.

Then open these ports, in the server's firewall and in your provider's:

| Port | What for |
| --- | --- |
| TCP 443 | The relay itself, and getting its certificate. |
| UDP 7842 | Tells each side its public address, so that a direct path can work. |
| TCP 80 | Lets irsync notice a wifi network that wants a login first. |

## 2. Install it

On the relay server:

```sh
v=v1.7.0
curl -sSfL "https://github.com/n0-computer/iroh/releases/download/$v/iroh-relay-$v-$(uname -m)-unknown-linux-musl.tar.gz" |
  sudo tar -xz --no-same-owner -C /usr/local/bin ./iroh-relay
iroh-relay --version
sudo useradd --system --shell /usr/sbin/nologin iroh-relay
```

The last line makes an account for the relay to run as. Newer versions are on
[iroh's releases page](https://github.com/n0-computer/iroh/releases).

## 3. Say who may use it

Without a list, anyone who finds your relay can use it. The list needs the id
of every client and of every daemon. `irsync id list` prints them: take the
`client` line on your client, and the `daemon` line on your server.

Write this to `/etc/iroh-relay.toml`, with your ids, your name and your email
address:

```toml
# Only these may use the relay: the ids of your clients and daemons.
access.allowlist = [
  "<client id>",
  "<daemon id>",
]

# Tells each side its public address, which it needs for a direct path.
enable_quic_addr_discovery = true

# Off: the numbers would be open to anyone, on port 9090.
enable_metrics = false

[tls]
cert_mode = "LetsEncrypt"
hostname = "relay.example.net"
contact = "you@example.net"
cert_dir = "/var/lib/iroh-relay"
```

The relay gets its certificate from [Let's Encrypt](https://letsencrypt.org)
and renews it by itself. Let's Encrypt gets the name and the email address.

## 4. Start it as a service

Write this to `/etc/systemd/system/iroh-relay.service`:

```ini
[Unit]
Description=iroh relay
Wants=network-online.target
After=network-online.target

[Service]
ExecStart=/usr/local/bin/iroh-relay --config-path /etc/iroh-relay.toml
Environment=RUST_LOG=info
User=iroh-relay
StateDirectory=iroh-relay
AmbientCapabilities=CAP_NET_BIND_SERVICE
KillSignal=SIGINT
Restart=on-failure
RestartSec=5

[Install]
WantedBy=multi-user.target
```

Start it, now and after every reboot:

```sh
sudo systemctl daemon-reload
sudo systemctl enable --now iroh-relay
```

After about a minute, this answers with `"status":"ok"`, from any machine:

```sh
curl https://relay.example.net/healthz
```

If it does not, read the log with `journalctl -u iroh-relay`. A certificate
error most often means that the name does not point to this server yet, or that
port 443 is closed.

## 5. Point both sides at it

On the server with the daemon, then
[reload the daemon](change-exports.md#reload-the-daemon-settings):

```sh
irsync config set daemon.relay https://relay.example.net
```

On the client:

```sh
irsync config set servers.myserver.relay https://relay.example.net
```

Leave `dns` or `dht` on, on both sides. The client uses them to look up which
relay the daemon is on.

## 6. Check it

Run a sync with `-vv`:

```sh
irsync -avv ~/Photos/ myserver:photos/
```

The summary at the end says `relay` or `direct`:

- **`relay`:** the sync went through your relay. It cannot have been one of
  n0's, because irsync does not sync over those unless you allow it.
- **`direct`:** the relay helped the two sides connect, and they then found a
  direct path. That is faster, so irsync always prefers it.

**If it only says `timed out`,** after a minute, an id is probably missing from
the list. The relay turns such a machine away, and irsync cannot tell you why.

## Later

- **A new client or daemon:** add its id to `/etc/iroh-relay.toml`, then
  `sudo systemctl restart iroh-relay`. A sync that is
  running over the relay carries on after the restart.
- **A new version:** run the download from step 2 again with the new version
  number, then restart the service.

## See also

- [Connect directly or through a relay](direct-and-relay.md): the other
  choices for `relay`.
- [Which outside servers irsync contacts](../explanation/outside-servers.md#without-n0):
  what your own relay changes, and how to do without n0.

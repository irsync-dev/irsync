# Troubleshoot a first sync

The errors people meet on a first sync, what they mean and what to do.

## A host added by hand never answers

The sync waits, then stops with one of two messages. When no address was
ever published for the ID, which is the usual case for a wrong one:

```text
irsync: ~/Photos: gave up after 5 attempts: the daemon never answered: connecting to 4a29f16a4f80a3fd171ef5573c106dbda470ec24f5a97933752746b567ab9aff: no address found for it. Is this the daemon's EndpointId? On the server, `irsync id list` prints it on its daemon line (the client line is another key). Also check that the daemon is running there.
```

When an address is known but nothing answers there, for example a daemon
that has stopped:

```text
irsync: ~/Photos: gave up after 5 attempts: the daemon never answered: connecting to 4a29f16a4f80a3fd171ef5573c106dbda470ec24f5a97933752746b567ab9aff: timed out; if you added this server's ID by hand, it must be the daemon's EndpointId: on the server, irsync id list prints it on its daemon line (the client line is another key). Also check that the daemon is running there
```

The listing, `irsync myserver:`, ends with the same advice.

**Cause.** Most often the client was given the server's *client* ID instead
of its daemon's. A server has two keys, and `irsync id list` prints both: the
`client` line is the one it uses as a client; clients must connect to the
one on the `daemon` line. Nothing answers to
the wrong one, so the client can only wait. The other cause is a daemon that
is not running.

**Fix.** On the server, print the daemon's ID, the one on the `daemon` line:

```sh
irsync id list
```

On the client, save it under the server's name, replacing the old one:

```sh
irsync server add myserver <daemon-id>
```

Then check that `irsync daemon` is running on the server.

If the ID is right and the daemon runs, see whether the lookup works:
[Check the DNS lookup by hand](#check-the-dns-lookup-by-hand).

## Check the DNS lookup by hand

A client finds a daemon with, among others, an ordinary DNS query
([The DNS lookup](../explanation/networking.md#the-dns-lookup) explains it).
You can send the same query yourself. The name in it holds the daemon's ID in
another spelling, z-base-32. On the client, `-v` prints it after the usual one:

```sh
irsync server list -v
```

```text
myserver: 021e1123d368a06fc1fbbdfbba4fcaf76851f6adf893dec51d634f477acaae42 yexbne6upnog9ox5zz75wu6k67wfd7ip9nj77te7cp8wq6ski3by
```

Put that second spelling in the name, and ask with `dig`, a common DNS tool:

```sh
dig +short TXT _iroh.<z32-id>.dns.iroh.link
```

When the lookup works, it prints the daemon's relay:

```text
"relay=https://euc1-1.relay.n0.iroh.link./"
```

The record can outlive the daemon, so this does not prove that the daemon
still runs.

When it prints nothing, ask a public DNS server:

```sh
dig +short TXT _iroh.<z32-id>.dns.iroh.link @1.1.1.1
```

- **The public server has the record:** your own DNS server blocks or breaks
  the lookup. Allow `iroh.link` and every name below it there; n0's relays
  have names below it too.
- **The public server has nothing either:** the daemon has not published. The
  ID is wrong, the daemon does not run, or its `dns` is `false` or its `relay`
  is `disabled`. Or a firewall on its side blocks HTTPS to `dns.iroh.link`.
  To test that, run this on the server. `irsync id list -v` prints the
  `<z32-id>` there, on the `daemon` line:

  ```sh
  curl -sS -o /dev/null -w '%{http_code}\n' https://dns.iroh.link/pkarr/<z32-id>
  ```

  `200` means there is a record, `404` that there is none. An error instead of
  a number like these means the server cannot reach `dns.iroh.link`.

## A Mac says "error sending mDNS: No route to host"

```text
irsync: warning: error sending mDNS: No route to host (os error 65) (macOS may be blocking local network access for this program; not repeated while it lasts)
```

**Cause.** irsync looks for servers on the local network with mDNS. On macOS 15
and later, a program needs permission to use the local network, and macOS
decides by the app that started it. A `tmux` server that has no permission
passes the block on to every irsync you run inside it. For the daemon under
launchd, see [mDNS does not work for a launchd
agent](run-the-daemon.md#mdns-does-not-work-for-a-launchd-agent).

The sync still works when irsync finds the server another way: through DNS or
the DHT.

**Fix.** Run irsync in a Terminal window outside `tmux`, or over ssh. To use
it inside `tmux`, quit the `tmux` server and start it again from there. This
ends every session in it. If you do not need mDNS, turn it off:

```sh
irsync config set defaults.mdns false
```

## "going on without mDNS"

```text
WARN irsync_engine::net::endpoint: going on without mDNS, so clients cannot find this daemon through mDNS: Service 'mdns' error: Cannot bind to IPv4 or IPv6. Another program probably holds UDP port 5353 for itself. To turn mDNS off and hide this warning: `irsync config set daemon.mdns false`
```

**Cause.** irsync finds computers on the local network with mDNS, which uses
UDP port 5353. Programs can share that port, but one on this machine keeps it
to itself, as happens on TrueNAS.

irsync still works: the two sides find each other through DNS or the DHT, which
need the internet. If both are turned off, irsync stops with an error
instead, since nothing else would find the other side.

**Fix.** If you do not need mDNS, turn it off with the command in the warning
(`defaults.mdns` on a client), and restart the daemon. If you do need it, find
the program that holds the port with `sudo ss -ulnp | grep 5353` on Linux, and
stop it or set it to share the port.

## A server paired with irsync pair did not answer

The sync's error ends like this, after what it tried:

```text
irsync: ...; myserver did not answer. On myserver, check that the daemon is running: systemctl --user status irsync (Linux) or launchctl list org.irsync.daemon (macOS). Its log: journalctl --user -u irsync for a systemd service, ~/Library/Logs/irsync/daemon.log on macOS, else ~/.local/state/irsync/daemon.log. To start it again from here: irsync pair myserver
```

**Cause.** The daemon is not running or cannot be reached. A sync never uses
ssh, so it cannot start the daemon for you. `pair` sets up only Linux and
macOS servers, so this is about one of those.

**Fix.** Do what the message says. On the server, check the service. Its log is
in `journalctl --user -u irsync` when a systemd service runs the daemon. On
macOS it is `~/Library/Logs/irsync/daemon.log`, for the launchd agent and a
daemon in the background alike; elsewhere a background daemon writes
`~/.local/state/irsync/daemon.log`.
A background daemon does not survive a reboot. To start the daemon again from
the client, run:

```sh
irsync pair myserver
```

On a Mac, the agent starts after a reboot only once someone logs in there.

## A sync names a server irsync does not know

```text
irsync: myserver is not a saved server or an EndpointId (saved servers are in ~/.config/irsync/irsync.toml). To set it up over ssh: irsync pair myserver. To add it by hand: irsync server add myserver <daemon-id>
```

**Cause.** A sync, push, pull or listing never uses ssh, so it does not set a
server up. `myserver` is not in your saved servers, or it was mistyped.

**Fix.** Check the spelling. If the name is right and `ssh myserver` works, run
`irsync pair myserver`. Otherwise add the server by hand, as in
[Your first sync](../tutorial/first-sync.md#set-the-server-up-by-hand). A name
saved as a client only gets a similar message: this machine has never dialled
its daemon, so run `irsync pair` for it.

## pair could not reach the daemon over iroh

```text
irsync pair: myserver is set up and saved, but this machine could not reach its daemon over iroh within 30 s. The daemon there is running (home relay https://euc1-1.relay.n0.iroh.link./; direct addresses 192.168.1.5:41641), but the lookups have not found it yet; a daemon that has just started can take a minute to be found. Run `irsync pair myserver` again to check once more; it keeps what was set up.
```

**Cause.** The server is set up and its daemon runs, but this machine cannot
find it the way a sync looks for it. Right after the daemon started, the
lookups may not know it yet, above all when only the DHT looks it up
(`--no-dns`, or `dns = false` on this machine). Or something between the two machines
blocks iroh: a firewall that drops UDP, or no route to a relay. When the
message says the daemon reported no relay and no direct address, the
daemon itself is not on the network: read the log it names.

**Fix.** Wait a minute and run `irsync pair myserver` again. It sets nothing
up twice and only checks once more. If it still fails, see
[Connect directly or through a relay](direct-and-relay.md). To check one path,
pass it to the check: `irsync pair --address 192.168.1.5:41641 myserver`
dials that address only.

## pair stops: the server runs another OS or CPU

```text
irsync: pairing with myserver over ssh
irsync: pairing with myserver over ssh failed: myserver runs linux aarch64, this irsync is macos aarch64 and a development build (0.1.0-beta.1 (1a2b3c4d5-dirty 2026-11-05)). Only release builds install on another OS or CPU. Install irsync on both machines and set the server up by hand: https://irsync.org/book/tutorial/first-sync#set-the-server-up-by-hand
```

**Cause.** When the server's OS or CPU differs from the client's, `irsync pair`
installs the release binary of the client's own version. That needs a
client that is itself a release: a build from a git checkout with changes,
or from a commit no release was made from, has no matching release binary.
`cargo install irsync` gives a release build: it is built from the
commit of its release. The same stop, worded "there is no release binary for that
platform", comes for a server no release is built for, such as an Intel Mac.

**Fix.** Use a released irsync on the client
([Install](../introduction.md#install)), or install irsync on the server
yourself, in `~/.local/bin`, and run `pair` again: it uses an irsync it
finds there when the two can talk.

Other messages from this step:

- `need curl or wget on this machine to download the release binary`, or
  `tar failed (it must be able to read .xz)`: the client downloads and
  unpacks the release itself. Install the missing tool on the client.
- `could not download …`: the client could not reach GitHub. Check the
  network and run again.
- `GitHub answered with an error for …`: either GitHub is having trouble
  (run again later), or there is no release with the client's version
  number, which means the client is a development build. Then use a
  released irsync.
- `release v… is not this build`: the client is a development build that
  carries a release's version number, or was built from another commit
  than that release. Use a released irsync.
- `the release binary for … does not run on myserver`: the server could not
  run the binary, for example because its home directory is mounted
  `noexec`. Install irsync on the server yourself and set it up by hand.
- `the download of … is damaged (SHA-256 does not match)`: run again.
- `the release … has no signature for sha256.sum, or GitHub answered with
  an error`: run again later, in case GitHub had a problem. If the message
  stays, or it is `the release … failed the signature check`, the release
  on GitHub is not signed the way this irsync expects, so it refuses to use
  it. Report it on
  [GitHub Issues](https://github.com/irsync-dev/irsync/issues), and set the
  server up by hand meanwhile. If you built irsync yourself, this is
  expected: only release builds install on another OS or CPU.

Nothing on the server is changed in any of these cases.

## pair says there are no release files for this build

```text
irsync: downloading irsync v0.1.0-beta.1 for macos aarch64
irsync: no release files for this build (could not download release v0.1.0-beta.1: …); installing this machine's own files
```

This is a notice, not an error. The server has the same OS and CPU as the
client, so when the download fails, or the release is another build,
`pair` sends the client's own files instead. `pair` goes on. `fileset` and
the manual pages come along only if they sit beside the client's `irsync`;
the summary says when they did not.

## pair stops on the server

These stop `pair` after the files reached the server:

- `could not unpack irsync on myserver (it needs tar and a writable home
  directory). Nothing was changed there.`: the server has no `tar`, or
  `pair` cannot write its work directory in your home there. Install `tar`,
  or check that you own your home directory and can write to it, then run
  again.
- `the installer failed on myserver; see its message above`: the installer
  script ran on the server and stopped. Its own message, printed just
  before, says why, for example a `~/.local/bin` you cannot write to. Fix
  that and run again.

## pair stops: --no-ssh-install

```text
irsync: pairing with myserver over ssh failed: --no-ssh-install: myserver has no irsync at ~/.local/bin/irsync. Install it there, or run without --no-ssh-install (or set ssh_install = true in the config). Nothing was changed.
```

**Cause.** With `--no-ssh-install`, or `ssh_install = false` in the config file,
`pair` never installs or upgrades irsync on the server. It found none at
`~/.local/bin/irsync` there, or, with `myserver runs irsync …, which this
irsync … cannot pair with, and it is not upgraded`, one too old to talk to
this client.

**Fix.** Install irsync on the server, in `~/.local/bin`, in a version this
client can talk to; the same version is always safe. Or let `pair` install
it: run without `--no-ssh-install`, and remove `ssh_install = false` from
the config file if it is there.

## pair stops and names --yes

```text
irsync: pairing with myserver over ssh failed: myserver runs irsync 0.1.0-beta.9 (5e1f0c2a7 2026-10-01), which this irsync (0.1.0 (1a2b3c4d5 2026-11-05)) cannot pair with without upgrading it. There is no terminal to ask on; `irsync pair --yes` agrees. Nothing was changed.
```

**Cause.** `pair` needed to ask before it went on: whether to upgrade the
server, to upgrade this machine, or to set the daemon up on the server. It
had no terminal to ask on, as in a script, so it changed nothing.

**Fix.** Run it in a terminal and answer, or add `--yes` to agree. See
[A server that already has irsync](pair.md#a-server-that-already-has-irsync).

## pair stops: the server runs a newer irsync

```text
irsync: pairing with myserver over ssh failed: myserver runs irsync 0.2.0 (7c3d9e1b2 2027-02-01), newer than this irsync (0.1.0 (1a2b3c4d5 2026-11-05)), and the two cannot pair; upgrade this machine to that version, then pair again. Nothing was changed.
```

**Cause.** The server's irsync speaks only newer protocol versions than this
one, and you said no to upgrading this machine (or there was no terminal
to ask on).

**Fix.** Upgrade irsync on this machine to the server's version, then run
`pair` again. `irsync pair --yes myserver` does it for you: it runs that
release's installer here, after checking its signature, and stops. Then run
`irsync pair myserver` once more, with the new irsync. If `pair` then says
the new irsync is not the first on your `PATH`, fix the `PATH` first.

## The daemon rejected this client's key

```text
irsync: the daemon rejected this client's key: no access to myserver:photos/. On the daemon's machine, irsync grant list a3e4753e5ea74e64e745e9c4d10b0fd751dbe03049d742eb0ea545c89703dfba shows what this key may reach; irsync grant add EXPORT a3e4753e5ea74e64e745e9c4d10b0fd751dbe03049d742eb0ea545c89703dfba grants an export, irsync export add NAME:PATH exports a directory (irsync id show prints this id)
```

**Cause.** The daemon answered, but no grant lets this client reach that
path: the client was never granted an export, the path lies outside every
export it may use, or a grant was removed.

**Fix.** On the server, grant the export to the client's ID, which the message
names:

```sh
irsync grant add photos <client-id>
```

`irsync pair` does not fix this for a client the server still knows. The
refusal is on purpose, and pairing again never adds back an `all_paths` you
took from it. Only a client the server does not know, such as one with a new
key, gets full access from `irsync pair`. See
[Identity and trust](../explanation/identity-and-trust.md).

## No direct path

A sync stops with:

```text
no direct path to myserver after 15s; n0's relays are used only to connect.
  Allow transfers over them with --relay transfer (the daemon must allow them too), or run a relay of your own and set it on both sides (--relay URL).
```

Or with:

```text
the daemon closed the connection: this daemon allows syncs only over a direct path, and none was found; its owner can set relay to transfer or to a relay of their own
```

**Cause.** The two machines could not reach each other directly within
`direct_timeout`, and irsync does not run syncs over n0's public relays by
default. The second message means the daemon holds the same rule and its own
wait ran out. Hole punching often fails when both sides sit behind strict
NATs.

**Fix.** Run [your own relay](direct-and-relay.md#use-your-own-relay), or
accept n0's with `--relay transfer` (the daemon needs `relay = "transfer"` too).
When the direct path only needs more time, raise `--direct-timeout`, and the
daemon's `direct_timeout` to match. See
[What the default does](direct-and-relay.md#what-the-default-does).

## The transfer is slow and says `relay`

The live block (`--progress`), and the summary line at the end of each session (`-vv`), name the
path the connection took: `direct` or `relay`. See
[Connect directly or through a relay](direct-and-relay.md#see-which-path-a-sync-took).

**Cause.** The two machines could not reach each other directly (hole
punching failed, often when both sit behind strict NATs), so the data goes
through a relay server. Relays are a fallback and much slower than a direct
path.

**Fix.** [Connections](../explanation/connections.md#relays) explains when
hole punching fails. With the default settings a sync does not run over n0's
relays, so this shows with `--relay transfer` or a relay of your own. When the
connection has to stay on a relay, run
[your own relay](direct-and-relay.md#use-your-own-relay) close to both
machines.

## Tune the kernel for long-distance links

During a sync, a warning like this appears, about the client, the server or
both:

```text
irsync: warning: the kernel on myserver limits UDP buffers to 208 KiB and has dropped 1,240 packets; irsync asks for 7 MiB.
irsync: warning: On a link with a long round trip, such as across an ocean, that loses packets and slows the sync down. To fix it on myserver:
irsync: warning:   sudo sysctl -w net.core.rmem_max=16777216 net.core.wmem_max=16777216
irsync: warning:   then restart the daemon there: systemctl --user restart irsync
irsync: warning: see "Tune the kernel for long-distance links" in the manual
```

It comes once per machine in a run, when that machine has thrown packets
away because its buffer was full. A sync that loses none prints nothing,
whatever the limit: on a link with a short round trip a small buffer is
enough. So a quiet sync on your local network says nothing about the same
machine across an ocean; if you plan such a sync, raise the limit first.
`-q` hides the warning. When a machine reports its buffer but no count of
drops, as a daemon of an older irsync on macOS does, the warning comes
without a count as soon as the sync runs.

On Linux the count is exact. macOS and FreeBSD count such drops only for
the whole machine, so irsync takes those that happen while its own buffer is
at least half full; another program's drops in the same tenth of a second
are counted with them. irsync looks ten times a second, so there it misses
drops of a short burst, most of them when the burst is over sooner than that,
and the count can be too low. A machine that cannot keep up for longer has
all of them counted.

The daemon logs the warning at every start, without a count, about its own
machine: `limits UDP buffers to 208 KiB; irsync asks for 7 MiB.` Windows does not
limit UDP buffers this way, so a Windows machine never warns about itself; a
Windows client can still show the warning about a Linux, macOS or FreeBSD
server. On macOS and
FreeBSD the first line says `gives UDP buffers only` instead of `limits UDP
buffers to`: there the kernel refuses the larger size outright, and the size
shown is the socket's default, which can be well below the limit.

**Cause.** irsync sends over UDP. Each of its sockets asks the kernel for a
7 MiB buffer, but the kernel gives no more than its limit, and Linux's
default limit is 208 KiB. The buffer has to hold everything sent but not yet
acknowledged. That is about the transfer rate times the round trip: 20 MB/s
over a 143 ms round trip is about 3 MB. So the round trip matters more than
the speed. With a small buffer, the receiver drops packets, and the sync
slows down to make up for them. On one link from California to Europe, a
2.5 GB push took 9 minutes 47 seconds with the default limit and 3 minutes
12 seconds with the limit raised.

To see whether the buffer fills up during a sync, add `-P` and watch the
`udp` line, or read the `network` lines `-vv` prints at the end. Drops on
one machine mean its buffer is too small, or that the machine is too busy to
empty it.

**Fix.** Raise the limit on the machine the warning names. On Linux:

```sh
sudo sysctl -w net.core.rmem_max=16777216 net.core.wmem_max=16777216
```

On macOS and FreeBSD:

```sh
sudo sysctl -w kern.ipc.maxsockbuf=16777216
```

A socket keeps the size it got when it was made. A sync makes new ones each
time, but a daemon makes its own when it starts, so restart the daemon after
raising its limit. On Linux, under the user service `irsync pair` set up:

```sh
systemctl --user restart irsync
```

On Unix, SIGHUP does it too: the daemon reloads and binds new sockets.

```sh
kill -HUP $(pgrep -f 'irsync daemon')
```

`irsync pair` is no fix here: it leaves a running daemon of the same version
alone.

`sysctl -w` lasts until the next reboot. To keep the setting, write it to a
file. On Linux, put these two lines in `/etc/sysctl.d/90-irsync.conf` and
run `sudo sysctl --system`:

```text
net.core.rmem_max = 16777216
net.core.wmem_max = 16777216
```

On macOS and FreeBSD, add `kern.ipc.maxsockbuf=16777216` to
`/etc/sysctl.conf`.

## An old Linux system starts slowly and prints RNDGETENTCNT

On Linux older than 3.17, such as Synology's DSM 6 or CentOS 7, irsync can
take a few seconds to start and print this line several times:

```text
RNDGETENTCNT on /dev/urandom indicates that the entropy pool does not have enough entropy. Rather than continue with poor entropy, this process will block until entropy is available.
```

**Cause.** irsync needs good random numbers for its encryption. These
kernels lack the newer way to ask for them, so irsync waits until the
kernel says it has gathered enough, and prints the line each time it looks.

**What to do.** Nothing: it goes on by itself, and this is not an error. It
can happen each time irsync starts.

If irsync stops with `getentropy failed.` instead, it is v0.1.0-beta.12 or
older, which cannot run on these kernels. Install a newer version.

## Errors only on Windows

Each of these fails one file, folder or link, and the rest of the sync goes
on, apart from the first, which stops the sync. See
[Known limitations](../reference/limitations.md#windows) for the details.

- **`... is not on a local NTFS, ReFS, exFAT or FAT32 volume`.** The folder
  is on a network share or a file system irsync does not support. Use a
  folder on a local drive.
- **`this volume cannot hold symlinks (exFAT and FAT32 have none)`.** Sync to
  an NTFS or ReFS drive to keep the links.
- **A symlink fails with Windows' own error.** Making a symlink needs
  Developer Mode, an elevated process, or the privilege to create symbolic
  links. Turn Developer Mode on, or leave links out.
- **`differs only by case from NAME`.** NTFS folders ignore case, so
  `readme` and `README` cannot both be there. For a file renamed by case
  only, sync once with `--delete-before`, or rename it by hand.
- **`is another name of NAME`.** The name is the 8.3 short name of a
  file or folder already there, such as `LONGFI~1.TXT` for
  `longfilename.txt`. Rename it on the sending side.
- **`in use by another program`.** Another program holds the file open.
  Close it and run the same command again.
- **`holds a character Windows does not allow`.** The name has one of
  `< > : " | ? * \` or a control character. Rename it on the sending side.

## Ask for help

When nothing here fits, ask in the `#help` channel:
[Chat on Discord](https://irsync.org/chat). Give the command you ran and what
it printed. If it turns out to be a bug, report it as below.

## Report a problem

Run `irsync show --debug` and paste its output into an issue. It reports the
build, the binary, the config, the identities, the daemon, the user service,
the index files and the system. It hides names, paths, ids, host and user, so
you can paste it as it is. It changes none of your files, keys or settings.
On a large index it can take a few seconds, because it counts every row.

For tools, `irsync show --debug=json` prints the same report as JSON. See
[Reporting a problem](../reference/management.md#reporting-a-problem).

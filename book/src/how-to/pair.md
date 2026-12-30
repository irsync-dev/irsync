# Pair with a server over ssh

When `ssh myserver` logs you in to the server, `irsync pair myserver` sets
the server up: it installs irsync there when there is none, has it set up
the daemon, grants this client access and saves `myserver` as a server.
An irsync that is already there is used as it is, when this client can
talk to it.
[Your first sync](../tutorial/first-sync.md#the-quick-way-over-ssh) walks
through it. This page covers the options.

`pair` is the only command that uses ssh. A sync, push, pull or listing
never does: it dials the daemon over iroh. A sync to a name irsync does not
know stops and tells you to run `irsync pair`.

`pair` does not run on Windows yet: it stops with exit code 2 and
`irsync: ssh onboarding is not available on Windows yet`. It cannot set up
a Windows server either. With Windows on either side,
[set the server up by hand](../tutorial/first-sync.md#set-the-server-up-by-hand).

## A server that already has irsync

`pair` first asks the irsync at `~/.local/bin/irsync` on the server what
it speaks: which versions of irsync's protocol, and which versions of the
steps `pair` runs there. When both share a version with this client, the
two can talk, and `pair` uses that irsync as it is, even an older one. It
never upgrades a server that works with this client. To upgrade one anyway,
run `irsync update myserver` (see
[irsync update](../reference/command-line.md#irsync-update)).

When they share nothing, `pair` offers to upgrade the side that is older:

- **The server is older**, or too old to say what it speaks: `pair` asks
  whether to upgrade it to this client's version, then installs it as on a
  new server (see [What gets installed](#what-gets-installed-and-from-where)).
- **The server is newer:** `pair` asks whether to upgrade this machine to
  the server's version. It downloads that release's installer, checks its
  signature, runs it here and stops. Run `irsync pair myserver` again with
  the new irsync. Nothing on the server changes.
- **Neither is older than the other:** `pair` stops, and names what each
  side speaks. Install the same version on both.

A server with irsync but no daemon set up gets one question too: whether
to run `irsync setup --daemon=yes` there. It makes the daemon's key and
starts the daemon, and installs nothing.

`pair` asks on the terminal:

```text
irsync: myserver runs irsync 0.1.0-beta.9 (5e1f0c2a7 2026-10-01), which this irsync (0.1.0 (1a2b3c4d5 2026-11-05)) cannot pair with. Upgrade it to 0.1.0 (1a2b3c4d5 2026-11-05)? [y/n]
```

Pass `--yes` (`-y`) to agree to every question, for example in a script.
With no terminal and no `--yes`, `pair` changes nothing it would have
asked about: it stops, says what it would have done, and names `--yes`.

## The connection check

Last, `pair` dials the new daemon over iroh, the way a sync will: by the
lookups, with no help from the ssh session. It asks the daemon for the
exports this client may use, so the check also shows that the grant works:

```text
irsync: checking that myserver answers over iroh
irsync: myserver answers over iroh
irsync: paired with myserver; syncs go over iroh, not ssh
```

A daemon that has just started is usually found within seconds. When it is
looked up in the DHT only, it can take a few seconds more. `pair` keeps
trying for up to 30 seconds. If the daemon cannot be found by then, `pair`
fails. The server stays set up and saved: run the same `irsync pair` again
to check once more. See
[Troubleshooting](troubleshooting.md#pair-could-not-reach-the-daemon-over-iroh).

The check takes the connection flags of a sync, such as `--relay`,
`--no-dht` and `--address`, and the server's and `[defaults]` settings.
The flags are used for the check only, not saved.

## The names pair saves

On the client, the server name depends on the host you gave `irsync pair`:

| You typed | Saved server name |
|-----------|-------------|
| `myserver` | `myserver` |
| `mike@myserver` | `mike@myserver`, and also `myserver` when no server has that name yet |
| `192.168.1.5` or `mike@192.168.1.5` | the server's own host name, for example `myserver` |
| `[fe80::1]` (an IPv6 address goes in brackets) | the server's own host name |

Every server keeps what you typed as its `ssh` value, so pairing again
logs in the same way.

- With `mike@myserver`, both names reach the same daemon. If `myserver` is
  a server already, it is left as it is: the first one wins.
- For an address, irsync asks the server for its host name and uses the part
  before the first `.`. If that name already belongs to another daemon, the
  name is `myserver-2`, then `myserver-3`.
- A server that gives no usable name (none, or `localhost`) keeps an IPv4
  address as its name. An IPv6 address cannot be a server name, so `pair`
  stops before it changes anything; give the server a host name or
  [add the server by hand](../tutorial/first-sync.md#set-the-server-up-by-hand).

Typing the address again finds the saved server by its `ssh` value, and
`irsync pair` says so:

```text
irsync: 192.168.1.5 is saved as myserver
```

A server that is already saved with a name to reach it by, such as
`ssh = "mike@myserver"`, keeps that name when you type its address: an
address can go stale. The address is saved beside it, in `ssh_aliases`, so
typing it again finds the same server. The same goes for a second spelling of
an address, such as `u@192.168.1.5` after `192.168.1.5`.

It checks the daemon saved under that name, wherever it is now. If the
address has since gone to another machine, that is not the machine you get.
First take the address off the old entry (`irsync server remove myserver`, or
change its `ssh` or `ssh_aliases` value in the config file), then run
`irsync pair` with the address again: the new machine is set up and saved
under its own name. Do not pair again before that: it would point the old
name at the new machine.

On the server, `pair` saves the client under the client's short host name
as a client, and gives it the `all_paths` and `admin` rights:

```toml
[clients.myclient]
client_id = "a3e4753e5ea74e64e745e9c4d10b0fd751dbe03049d742eb0ea545c89703dfba"
all_paths = "rw"
admin = "rw"
```

The `admin` right lets this client change the server later with
[`irsync remote`](remote-admin.md). To give a client less, see
[Set up a client that may only sync](#set-up-a-client-that-may-only-sync).

The name is a label. The daemon decides access by the `EndpointId` the name
stands for, never by what a client calls itself. A client the server already
has a name for keeps that name.

The two machines can sync in both directions under the same names. The server
may have a `[servers.myclient]` entry for the same machine: a server and a
client may share a name, and neither touches the other. When the server later
runs `irsync ... myclient:PATH` before it has paired with `myclient`, the
sync stops: `myclient` is saved as a client only, and this machine has never
dialled its daemon. Run `irsync pair myclient` on the server. It sets the
daemon up over ssh and saves the daemon's `endpoint_id` as
`[servers.myclient]`.

`pair` stops, and leaves the server's configuration and daemon as they
were, when the client's host name cannot be used there. The server checks
the name with the irsync that `pair` has just installed or updated
there; that install stays, and the message says so. The cases:

- The name already belongs to another client. This also happens when the
  same machine comes back with a new key, for example after a reinstall.
  The message names the entry and the command to run on the server if that
  client is gone: `irsync client remove myclient -f`. Else rename the client
  machine.
- Grants on the server still name `myclient`, and no `[clients.myclient]`
  says who that is. Those are left from a removed client, or they name a
  server. They are not handed to a new client of the same name. Take the name
  out of the lists the message names.
- The client has no usable host name of its own (none, or `localhost`).
  Give the machine a host name.

## Pair again

Run `pair` again on purpose, for example to start a daemon that has
stopped:

```sh
irsync pair myserver
```

For a saved server it checks the server again. A daemon that is set up as
a service but has stopped is started again, with `irsync setup
--daemon=yes` there, without a question. A daemon that ran in the
background, with no service, and has stopped counts as not set up, so
`pair` asks before it sets it up again. `pair` never adds back an
`all_paths` you took from a client the server still knows. A client the
server does not know gets full access, as on a first pairing: one with a new
key, or one you removed with `irsync client remove`. Whoever can log in to the
server's account over ssh has that power anyway. To keep a removed client out,
take away its ssh access too. With `--export`, `--all-exports`
or `--admin`, it sets the client's access to exactly what you ask for
instead.

Pairing again does not update irsync on a server that this client can
talk to. To update it, run the installer on the server, as in
[Install](../introduction.md#install): its `irsync setup` restarts the
daemon on the new version.

A sync never does this for you. When the daemon does not answer within
15 seconds, the sync stops and says `myserver did not answer`. It names what
to check on the server and the command to start the daemon again:
`irsync pair myserver`. The sync dials only once, unless you pass
`--dial-retries N` or set `dial_retries` in the server's table or in
`[defaults]`: then it tries N more times first. A daemon that answers but refuses the client is
"fixed" by no one: that refusal is on purpose, and the sync stops with the
"rejected this client's key" message.

## Keep the daemon out of the public DHT

The daemon publishes its addresses in the mainline DHT, so syncs find it
even when its IP address changes. To keep it out of that public
table, pass `--server-no-dht`:

```sh
irsync pair --server-no-dht myserver
```

`pair` then writes `dht = false` under `[daemon]` on the server.
The daemon can still be found through DNS and the relay.

## Use another ssh command

Use `--rsh` or `IRSYNC_RSH` for another ssh command:

```sh
irsync pair --rsh "ssh -p 2222" myserver
```

ssh is used only by `pair`, never for the data.

## Set up a client that may only sync

By default `pair` gives the client full power over the server: it can
reach any path your account there can (`all_paths = "rw"`, see
[Rights on a client](../reference/configuration.md#rights-on-a-client)), and
change the server's settings (`admin = "rw"`). That suits your own laptop.
For a machine that should only sync, such as a family member's laptop that
backs up one folder, or a backup machine that only pulls, name what it may
use:

```sh
irsync pair --export photos=rw --export docs=ro myserver
```

The client then gets read-write access to the export `photos`, read-only
access to `docs`, and nothing else: no `all_paths` and no `admin`.
Repeat `--export` for each export. Each one must exist on the server
already; `pair` stops before it changes anything there if one does not,
and names the exports the server has. Add one on the server with
`irsync export add photos:~/Photos`.

To give the client every export at once, use `--all-exports rw` or
`--all-exports ro` (the `all_exports` right). Automatic exports, the ones
the daemon makes for a client with `all_paths`, are not among them.

With any of these, the client gets `admin` only when you pass
`--admin=true` (or just `--admin`). `--admin=true` alone sets up a
client that manages the server with [`irsync remote`](remote-admin.md)
and reaches no path. Keep in mind that `admin = "rw"` is as strong as
`all_paths`: such a client can add an export for any directory and grant
itself access to it. See the
[threat model](../explanation/threat-model.md).

`pair` prints what it granted:

```text
irsync:   granted this client (myclient, 3f1c2a9b0d) only photos=rw docs=ro
```

The setup sets the client's rights to exactly what you asked for, also when
you pair a client again that had more. Then it says what it lowered:

```text
irsync:   lowered this client's all_paths on myserver from rw to none
irsync:   lowered this client's admin on myserver from rw to none
```

Grants on exports you did not name are left as they are. These options work
also when `daemon.allow_all_paths` is off on the server.

Another way is to turn `all_paths` off for every client. Set this on the
server before you pair:

```sh
irsync config set daemon.allow_all_paths false
```

The daemon then ignores `all_paths`, and you grant exports by hand as in
[Your first sync](../tutorial/first-sync.md#3-grant-the-client-access).

## What gets installed, and from where

When the server has no irsync, or you agreed to upgrade it, `pair`
installs `irsync` and `fileset` in `~/.local/bin` and the three manual
pages under `~/.local/share/man`. It sends no HTML: a server reached over
ssh has no browser to show it in. As on any install, the installer adds a
line to your login shell's startup file on the server, which puts `irsync`
on your `PATH` there and turns on tab completion (see
[Install](../introduction.md#install)); `pair` shows what it did. `pair`
has no flag to stop this: to keep the server's startup files as they are,
install and upgrade irsync there by hand with `--no-modify-path`.

The installer then runs `irsync setup --client=no --daemon=yes --yes` on
the server: it makes the daemon's key, starts the daemon and makes it a
user service (see [Keep the daemon running](#keep-the-daemon-running)).
It makes no client key there. What `setup` says comes through on your
terminal. The key lines it prints for scripts do not: `pair` names the
server's ID itself, on its `saved server` line.

A released irsync first lets the server download its release itself. The
client downloads the release's installer, `irsync-installer.sh`, checks
that an irsync release key signed it for exactly this version, and runs it
on the server. The installer downloads the release files for the server's
platform there and checks them against the SHA-256 sums written inside it:

```text
irsync:   installed irsync 0.1.0 (1a2b3c4d5 2026-11-05) in ~/.local/bin (the server downloaded the release)
```

That needs `curl` or `wget` and internet access on the server. When the
server cannot download the release, `pair` says why and sends the files
from the client instead. The client downloads the release files of its own
version, for every server platform, and checks their SHA-256:

```text
irsync: downloading irsync v0.1.0-beta.1 for linux aarch64
irsync: set up myserver over ssh:
irsync:   installed irsync 0.1.0-beta.1 (ae5ebe5d1 2026-11-05) in ~/.local/bin, with fileset and the manual pages (release files for linux aarch64)
```

If the download fails and the server has the same OS and CPU, irsync says so
and installs this machine's own files instead. Then `fileset` and the manual
pages come along only if this machine has them where its own `irsync` finds
them:

```text
irsync:   installed irsync 0.1.0-beta.1 (ae5ebe5d1 2026-11-05) in ~/.local/bin (no fileset, no manual pages: this machine has none beside its irsync)
```

That download happens on the client, which needs `curl` or `wget`, and a
`tar` that reads `.xz`. The client also checks that an irsync release key
signed the release's list of SHA-256 sums for exactly this version. The
server then needs no internet access, but it needs `tar` to unpack the
files it is sent, and a home directory you can write to. The server runs
the binary it is sent with `--version` before it replaces anything, and
keeps what it had unless the binary reports the client's exact build.

`pair` can install release files on Linux on x86_64 and arm64 and on macOS
on Apple Silicon. For any other server, and for a client built from source whose
server has another OS or CPU, `pair` stops and changes nothing. Then
install irsync on the server yourself, in `~/.local/bin`, and run `pair`
again: it uses that irsync when the two can talk. See
[Troubleshooting](troubleshooting.md#pair-stops-the-server-runs-another-os-or-cpu)
for the messages.

To never install or upgrade irsync on the server, use `--no-ssh-install`
(or `ssh_install = false` in the config file). `pair` then uses the
irsync at `~/.local/bin/irsync` there when the two can talk, and stops if
it is missing or too old. It may still set the daemon up there, start it,
or upgrade this machine, as above.

## Keep the daemon running

When `pair` installs irsync or sets the daemon up, `irsync setup` on the
server makes the daemon a user service, so it starts again after a
reboot. Pass `--no-service` to skip that. A daemon that is already set up
is left as it is; to change how it runs, run `irsync setup` on the server.
See [Run the daemon](run-the-daemon.md#run-the-daemon-as-a-user-service).

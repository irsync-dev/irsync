# Your first sync

In this tutorial you push a photo library from a client to a server, resume
an interrupted push, and pull the library back. First the quick way, over
ssh; then with a code from the server's web admin panel, for when someone
else runs the server; then the same setup by hand, for when ssh is not
available or you want to share only named directories.

The quick way needs Linux or macOS on both machines: `irsync pair` does not
run on Windows yet. If either machine runs Windows, go straight to
[Set the server up by hand](#set-the-server-up-by-hand), which works between
any two.

You need `irsync` on the client (see [Install](../introduction.md#install)).
The quick way installs it on the server for you; for the setup by hand,
install it on the server too.

The client runs `irsync`. The server runs `irsync daemon`, the *daemon*,
which serves its directories. The two machines find each other by the
daemon's identity, an `EndpointId`, not by an address: you need no port
forwarding, dynamic DNS or SSH tunnel.

You write no configuration file by hand. irsync makes a machine's key only
when asked: `irsync id add` makes the client's, `irsync id add daemon` the
daemon's, and `irsync pair` makes the ones it needs.

## The quick way: over ssh

If `ssh myserver` already logs you in to the server, one command on the
client sets it up, and then you can push. The push uses rsync's flags. `-a`
(archive) copies the directory with everything in it, subdirectories
included, and keeps each file's modification time, permissions, owner and
group, and symlinks as symlinks. `-v` (verbose) lists each file as it is
sent.
[rsync-compatible flags](../reference/command-line.md#rsync-compatible-flags)
lists the others.

```sh
irsync pair myserver
irsync -av ~/Photos/ myserver:/srv/photos/
```

`irsync pair` is the only command that uses ssh. It takes `myserver` as an
ssh destination and sets the server up. A sync never uses ssh. The account you
log in to must not be root: irsync refuses to set up a daemon as root.
`pair` says what it did:

```text
irsync: pairing with myserver over ssh
irsync: downloading https://github.com/irsync-dev/irsync/releases/download/v0.1.0/irsync-x86_64-unknown-linux-musl.tar.xz
irsync: made the daemon identity /home/mike/.config/irsync/daemon_ed25519
irsync: started the daemon
irsync: the daemon runs as a systemd user service (irsync.service), also after a reboot; its log: journalctl --user -u irsync
daemon 4a29f16a4f80a3fd171ef5573c106dbda470ec24f5a97933752746b567ab9aff
irsync: installed irsync 0.1.0
irsync: set up myserver over ssh:
irsync:   installed irsync 0.1.0 (1a2b3c4d5 2026-11-05) in ~/.local/bin (the server downloaded the release)
irsync:   granted this client (myclient, a3e4753e5e) access to any path
irsync:   saved server myserver -> 4a29f16a4f
irsync: checking that myserver answers over iroh
irsync: myserver answers over iroh
irsync: paired with myserver; syncs go over iroh, not ssh
```

The lines before `set up myserver over ssh:` come from the server: the
installer, and `irsync setup`, which it runs there.

In steps, it:

- installs irsync on the server when it has none, the same way
  `install.sh` does: `irsync`, `fileset` and the manual pages go to
  `~/.local/bin` and `~/.local/share/man`. A released irsync has the
  server download its own release and check it. When the server cannot,
  the client downloads the release files, for any server platform, checks
  them and sends them; on the same OS and CPU it can send its own files
  instead. A build from source has no release to download, so it works
  only when the server has the same OS and CPU. Not every platform has a
  release (an Intel Mac has none). Otherwise irsync stops and says so;
  install irsync on the server yourself and run `pair` again. An irsync
  that is already on the server is used as it is when the two can talk;
  [Pair with a server over ssh](../how-to/pair.md#a-server-that-already-has-irsync)
  says what happens when they cannot. As on any install, the installer
  adds a line to the startup file of your login shell there, which puts
  `irsync` on your `PATH` and turns on tab completion when you log in
  (see [Install](../introduction.md#install)), and you see it say so while
  `pair` runs;
- runs `irsync setup --daemon=yes` there, through the installer: it makes
  the daemon's key, starts the daemon and makes it a user service, a
  systemd service on Linux, a launchd agent on macOS. It keeps running and
  starts again after a reboot. On a Mac that happens once someone logs in
  there. Pass `--no-service` to start it in the background only, until
  the next reboot;
- lets this client reach any path your account on the server can, read-write
  (`all_paths = "rw"`, see [Rights on a client](../reference/configuration.md#rights-on-a-client)). The
  server saves the client under its host name, here `myclient`, as a
  `[clients.myclient]` entry, so its grants show that name instead of a long id. The first push to
  `/srv/photos` makes it an export, granted to this client only;
- saves `myserver` as a server on the client, with the daemon's
  `EndpointId` and `ssh = "myserver"`. For `mike@myserver` or an IP
  address, see
  [which names pair saves](../how-to/pair.md#the-names-pair-saves).

If the server has no systemd or launchd user session, or the service file
there is not one irsync wrote, `irsync setup` starts the daemon in the
background and prints the steps to make it a service yourself (see
[Run the daemon](../how-to/run-the-daemon.md#run-the-daemon-as-a-user-service)).

The push runs over iroh. The trailing `/` on `~/Photos/` copies the
directory's contents, as in rsync. Add `-P` to see a live block at the
bottom of the screen that shows the transfer as it runs.

Syncs use the saved server and never touch ssh. If the daemon has stopped, a sync
waits 15 seconds for an answer, then stops and says
`myserver did not answer`. It names what to check on the server. To start the
daemon again, run `irsync pair myserver`. A sync to a name irsync does not
know stops too, and tells you to run `irsync pair`.

[Pair with a server over ssh](../how-to/pair.md) covers the options: what
happens when the server already has irsync, pairing again, `--yes` for
scripts, keeping the daemon out of the public DHT with
`--server-no-dht`, another ssh command with `--rsh`, and setting up a client that may only
sync named exports with `--export`.

### Run it again

Run the same push a second time. Nothing has changed, so nothing is sent:

```sh
irsync -av ~/Photos/ myserver:/srv/photos/
```

### Interrupt a transfer and resume it

Add a few large files to `~/Photos`, start the push, and press Ctrl-C while
it runs. Then run the same command again:

```sh
irsync -av ~/Photos/ myserver:/srv/photos/
```

`irsync` finds the stopped session and says `resuming session <id> from
<time>`. Files that were partly sent continue where they stopped.
The same happens after a dropped network connection, except that `irsync`
redials on its own, for up to 24 hours by default.

### Pull the library back

Pull it into a new directory on the client:

```sh
irsync -av myserver:/srv/photos/ ~/Photos-copy/
```

A pull is the same command with the remote side first. To see what is
there without writing anything, give the remote side alone. It lists the
top level, as rsync does; add `-r` to list the whole tree:

```sh
irsync myserver:/srv/photos/
```

That is the whole quick way. The next section connects without ssh, with a
code. The last one sets a server up by hand, and shows what the quick way
does for you.

## With a code from the web admin panel

A server that runs the [web admin panel](../how-to/web-admin-panel.md), an
app in the browser for managing the server, can connect a client with a
one-time code instead of ssh. Use this way when someone else runs the server,
or you can't log in to it with ssh. Like the setup by hand, it is an
alternative to the quick way, not a next step.

Whoever runs the panel shares the photo library and makes a code for you:

1. On **Folders**, they share the server's `/srv/photos` under the name
   `photos`.
2. On **Connect a device**, they choose **Make a code**, give the new device
   read and write access to `photos`, and choose **Make the code**.
3. They send you the code, a line that starts with `irsync-`.

On the client, make a client key, then pair with the code and name the
server `myserver`:

```sh
irsync setup --client=yes --daemon=no
irsync pair --code irsync-aeaqcabpd2jy7bdtz4sk4p6vfgjd... myserver
```

```text
irsync: pairing with 1a38e2fcee by invite code
irsync: paired with myserver, which knows this machine as myclient
irsync:   myserver:photos (rw)
```

The code works once. The server now knows the client, and the client may use
`photos` and nothing else. Push to it by its name:

```sh
irsync -av ~/Photos/ myserver:photos/
```

Everything in [Run it again](#run-it-again) and the sections after it works
the same way here, with `myserver:photos/` in place of
`myserver:/srv/photos/`.
[Pair a new device with a code](../how-to/pair-with-a-code.md) says more
about codes.

## Set the server up by hand

Here you export two directories under names, grant the client access to
them, and start the daemon yourself. Nothing goes through ssh. irsync must
be installed on both machines, and either one may run Windows. Where a step
differs there, a PowerShell block follows the one for Linux and macOS.

This part is an alternative to the quick way, not a next step. Follow it on a
server that was not set up over ssh: on one that was, a daemon is already
running, so step 4 would start a second one, and step 5 would replace the
`myserver` server that the quick way saved.

### 1. Find the client's EndpointId

On the client, make its identity:

```sh
irsync id add
```

It prints the client's `EndpointId`, 64 hexadecimal characters, after the
word `client`:

```text
client a3e4753e5ea74e64e745e9c4d10b0fd751dbe03049d742eb0ea545c89703dfba
```

If the client already has an identity, `irsync id add` says so and changes
nothing; `irsync id list` prints it. irsync never uses your ssh key on its
own; `irsync id set client ~/.ssh/id_ed25519` copies it in if you want it.

Copy the id. You paste it on the server in step 3.

### 2. Export two directories on the server

On the server, make the daemon's identity, create the directories and
export them under a name:

```sh
irsync id add daemon
sudo mkdir -p /srv/photos /backup
sudo chown "$USER" /srv/photos /backup
irsync export add photos:/srv/photos
irsync export add backup:/backup
```

On a Windows server, an export's path starts with a drive letter:

```powershell
irsync id add daemon
mkdir C:\srv\photos, C:\backup
irsync export add photos:C:\srv\photos
irsync export add backup:C:\backup
```

`irsync export add` writes `~/.config/irsync/irsync.toml`, on Windows
`%APPDATA%\irsync\irsync.toml`, and prints the daemon's `EndpointId` on
stdout. Copy it. You paste it on the client in
step 5.

This is the ID clients connect to. `irsync id list` prints it again later,
on its `daemon` line. The `client` line is the server's *client* identity,
which is a different key: nothing answers to it, so a client given
that one waits, then gives up with a message that points at the
`daemon` line of `irsync id list`
(see [Troubleshoot a first sync](../how-to/troubleshooting.md#a-host-added-by-hand-never-answers)).

### 3. Grant the client access

Still on the server, give the client's `EndpointId` a readable name, as a client, and grant
it both exports. Replace `<client-id>` with the line you copied in step 1:

```sh
irsync client add myclient <client-id>
irsync grant add photos myclient
irsync grant add backup myclient
```

Each `grant add` gives read-write access. The daemon refuses every key that no
grant names, before it reads any request.

### 4. Start the daemon

Start the daemon in the foreground, in a terminal you leave open:

```sh
irsync daemon
```

It prints a banner, its `EndpointId` and the sockets it listens on, then logs
warnings to stderr:

```text
irsync daemon 0.1.0-beta.1 (a1b2c3d4e 2026-11-05) started
  relay: connect (n0)
  discovery: dns, dht, mdns
endpoint id: 4a29f16a4f80a3fd171ef5573c106dbda470ec24f5a97933752746b567ab9aff
listening on: 192.168.1.10:41235
```

The daemon publishes its addresses so that a client holding its `EndpointId`
can find it. Leave it running for the rest of the tutorial. To keep it running
after you close the terminal and after a reboot, stop it with Ctrl-C and run
`irsync setup --daemon=yes` instead; see
[Run the daemon as a user service](../how-to/run-the-daemon.md#run-the-daemon-as-a-user-service).
On Windows irsync cannot make the daemon a service yet: keep its console
window open, and start it again after a reboot (see
[Known limitations](../reference/limitations.md#windows)).

### 5. Name the server on the client

On the client, give the server's `EndpointId` the name `myserver`. Replace
`<server-id>` with the line you copied in step 2:

```sh
irsync server add myserver <server-id>
```

The client now pins this `EndpointId` for `myserver`. If anything else
answers, the connection fails; there is no trust-on-first-use prompt.

### 6. See what the server shares

Ask the daemon what this client may reach:

```sh
irsync myserver:
```

The daemon answers with one line per export, its name, its real path and your
access:

```text
backup /backup rw
photos /srv/photos rw
```

A Windows server shows its own paths, such as `C:\srv\photos`.

### 7. Push the library

Copy the contents of `~/Photos` into the `photos` export:

```sh
irsync -av ~/Photos/ myserver:photos/
```

On a Windows client, in PowerShell:

```powershell
irsync -av ~\Photos\ myserver:photos/
```

The trailing `\` copies the folder's contents, as `/` does.

Resuming and pulling work as in the quick way, with `myserver:photos/` in
place of `myserver:/srv/photos/`.

Between Unix and Windows, `-a` keeps less. Owners and groups are never
carried. From Windows to Unix, every file gets the mode `0644` and every
directory `0755`, so a script there loses its execute bit. From Unix to
Windows, FIFOs and devices are skipped. See
[Between Unix and Windows](../reference/limitations.md#between-unix-and-windows).

### 8. Push by real path

You can also name a path on the server directly. The path must lie inside an
export that the client has a grant for, here `backup`:

```sh
irsync -av ~/Documents/ myserver:/backup/myclient/Documents/
```

```powershell
irsync -av ~\Documents\ myserver:/backup/myclient/Documents/
```

On a Windows server the real path has its drive:
`myserver:C:/backup/myclient/Documents/`.

A path outside every export the client may use is refused as "no access",
whether it exists or not.

## What you did

- `irsync pair` set the server up over ssh and saved a server; every sync
  after that went over iroh. With a code from the web admin panel,
  `irsync pair --code` did the same without ssh, for the folders the code
  named.
- By hand, you copied two `EndpointId`s, one in each direction: the client's
  to the server, the daemon's to the client. That exchange is the whole of the
  trust setup.
- You pushed, resumed, listed and pulled with rsync's flags and its
  trailing-slash rule.

The name is optional: the raw `EndpointId` works in its place, as in
`irsync -av ~/Photos/ <server-id>:photos/`, and `irsync grant add photos
<client-id>` works without `client add`.

## Next steps

- [Troubleshoot a first sync](../how-to/troubleshooting.md): what the usual
  first-run errors mean.
- [Pair with a server over ssh](../how-to/pair.md): the options of the
  quick way.
- [Manage a server with the web admin panel](../how-to/web-admin-panel.md):
  share folders and connect devices from a browser.
- [Command line](../reference/command-line.md): every flag.
- [Remote addresses](../reference/remote-addresses.md): how the daemon
  resolves `myserver:photos`, `myserver:Pictures` and `myserver:/backup`.
- [Management commands](../reference/management.md): `server`, `client`,
  `export`, `grant`, `id` and `config`.
- [Seed the index](../how-to/seed-the-index.md): when the server already
  holds a copy that `irsync` did not make.
- [Run the daemon](../how-to/run-the-daemon.md): under systemd or launchd,
  as its own account.

To check that the copy arrived intact, see [Verify an irsync transfer](../fileset/verify-irsync.md).

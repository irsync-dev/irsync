# Run the daemon

`irsync daemon` runs in the foreground and never puts itself in the
background. Let a service manager start it, restart it and collect its logs:
systemd on Linux, launchd on macOS. This chapter covers both:

- [Run the daemon as a user service](#run-the-daemon-as-a-user-service):
  `irsync setup --daemon=yes` sets it up for your own account. Most people
  want this.
- [Run it as its own account](#run-it-as-its-own-account), as a system
  service [under systemd](#under-systemd) or [under launchd](#under-launchd).
- [Configure the service](#configure-the-service),
  [read its logs](#read-its-logs) and find out
  [why it does not run](#when-it-does-not-run), the same way for all of them.

On Windows `irsync setup --daemon=yes` makes it a Windows service; see
[On Windows](#on-windows). To run it with Docker or
Podman, or as an app on a NAS, see
[Run the daemon in a container](run-in-a-container.md).
Its flags are in [Command line](../reference/command-line.md#irsync-daemon).

## What it prints

Once startup can no longer fail, the daemon prints these lines on stdout, and
prints them again after every [reload](change-exports.md#reload-the-daemon-settings):

```text
endpoint id: <EndpointId>
listening on: <socket>
debug port: <socket>
```

When stdout is a terminal, a short banner comes first (version, relay and
discovery); it is not printed to a pipe or a file.

There is one `listening on:` line per bound socket. The `debug port:` line
appears only when `debug_addr` is set (see [Telemetry](telemetry.md)). A
process that starts the daemon can read these lines and dial at once.

## Run the daemon as a user service

On the server, run:

```sh
irsync setup --daemon=yes
```

It makes the daemon's key when there is none and makes the daemon a user
service, so it keeps running and starts again after a reboot. The install
script runs `irsync setup` too, and asks; `--daemon=yes` after
`sh -s --` answers it ahead (see [Install](../introduction.md#install)). `irsync pair`
runs it, through the installer, on a server it sets up. It writes one of these files, each
marked `Written by irsync pair`:

- On Linux, `~/.config/systemd/user/irsync.service`. It also turns on
  `loginctl enable-linger`, so the service runs when you are not logged in.
- On macOS, `~/Library/LaunchAgents/org.irsync.daemon.plist`, a launchd
  agent. After a reboot it starts only once someone logs in on the Mac.

The file runs `irsync daemon -vv --config` with the full paths of the
binary and of the server's config file, so the service finds the same
config as `setup` did. On macOS it adds `--log-file`; see
[Read its logs](#read-its-logs).

`irsync update` and the install script restart the daemon on the new build.
After an upgrade by other means, run `irsync setup` again: it keeps the
daemon and restarts it. `irsync setup --daemon=no` stops the daemon and removes
the file; the keys stay.

irsync never changes a service file it did not write. If such a file starts
`daemon` with the same `irsync` binary (as the one in the steps below does),
`setup` uses it as it is. If it starts anything else, `setup` leaves it
alone, starts the daemon in the background instead and prints the steps
below. It does the same on a machine with no systemd or launchd user
session. `--no-service`, which you pass for a daemon you run your own way,
also starts it in the background. A background daemon runs under your account
until the server reboots. Nothing starts it again: run `irsync setup` there,
or `irsync pair myserver` from the client, which asks before it sets it up
again, when it has stopped.

### Write the user service yourself

On Linux, put this in `~/.config/systemd/user/irsync.service`:

```ini
[Unit]
Description=irsync daemon
[Service]
ExecStart=%h/.local/bin/irsync daemon -vv
Restart=on-failure
[Install]
WantedBy=default.target
```

Then stop the daemon irsync started and let the service take over:

```sh
pid="$(sed -n 's/^pid=//p' ~/.local/state/irsync/daemon.lock)"
kill "$pid"
while kill -0 "$pid" 2>/dev/null; do sleep 0.2; done
systemctl --user enable --now irsync
loginctl enable-linger $USER
```

`loginctl enable-linger` lets your user services run when you are not logged
in.

On macOS, put this in `~/Library/LaunchAgents/org.irsync.daemon.plist`, with
your home directory for `$HOME`, since launchd does not expand it:

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>org.irsync.daemon</string>
  <key>ProgramArguments</key><array><string>$HOME/.local/bin/irsync</string><string>daemon</string><string>-vv</string><string>--log-file</string><string>$HOME/Library/Logs/irsync/daemon.log</string></array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>StandardOutPath</key><string>$HOME/Library/Logs/irsync/daemon.err</string>
  <key>StandardErrorPath</key><string>$HOME/Library/Logs/irsync/daemon.err</string>
</dict></plist>
```

Then stop the daemon irsync started and let the service take over:

```sh
pid="$(sed -n 's/^pid=//p' ~/.local/state/irsync/daemon.lock)"
kill "$pid"
while kill -0 "$pid" 2>/dev/null; do sleep 0.2; done
mkdir -p ~/Library/Logs/irsync
launchctl load -w ~/Library/LaunchAgents/org.irsync.daemon.plist
```

launchd does not make the folder of `StandardErrorPath`, hence the `mkdir`.
If the state directory is not the default one, `pair` prints the path of
`daemon.lock` to use instead. The kill is needed because the lock lets only
one daemon run at a time: the service cannot start while the first daemon
holds it, so the loop waits until that daemon has exited. These lines are sh
syntax; from fish or tcsh, run them under `sh`.

## Run it as its own account

A daemon that the service manager runs as its own account, here `irsync`,
keeps everything in one directory: `/etc/irsync/` on Linux,
`/usr/local/etc/irsync/` on macOS. There is no `/etc` lookup, so the daemon
gets `--config` explicitly.

1. Create the account's directory, owned by the account:

   ```sh
   install -d -o irsync -g irsync -m 0755 /etc/irsync
   ```

   The management commands replace a file by writing a new one next to it and
   renaming it, so the directory must be writable by `irsync`.

2. Write `/etc/irsync/irsync.toml` with the state directory and the daemon's
   key. Without these two keys both would default to paths under the
   account's home directory:

   ```toml
   state_dir = "/var/lib/irsync"

   [daemon]
   identity = "/etc/irsync/daemon_ed25519"
   ```

3. Manage the exports as the daemon's account, with the same `--config` the
   daemon gets. For the nouns the flag may stand anywhere after the noun:

   ```sh
   sudo -u irsync irsync id add daemon --config /etc/irsync/irsync.toml
   sudo -u irsync irsync export add photos:/srv/photos --config /etc/irsync/irsync.toml
   sudo -u irsync irsync client add myclient <id> --config /etc/irsync/irsync.toml
   sudo -u irsync irsync grant add photos myclient --config /etc/irsync/irsync.toml
   sudo -u irsync irsync config set daemon.listen 0.0.0.0:4433 --config /etc/irsync/irsync.toml
   sudo -u irsync irsync id list --config /etc/irsync/irsync.toml
   sudo -u irsync irsync show --config /etc/irsync/irsync.toml
   ```

   `id add daemon` makes the daemon's key and prints its `EndpointId`. The
   daemon does not start without it.

Without `--config`, a management command edits your own
`~/.config/irsync/irsync.toml`: `irsync id add daemon` would make a stray
`~/.config/irsync/daemon_ed25519` and `irsync export add` would write your
file. Running the commands as `irsync` also keeps the files owned by
the account that reads them; a daemon key made by root has mode 0600 and
the daemon cannot read it. Root can run the same commands with the same flags
if it fixes the ownership afterwards.

`irsync show` hides names, folders and ids by default. Add `--redacted=no` to
see the real values. See [Management commands](../reference/management.md#show).

`irsync show` also reads the client key that `[defaults] identity` names in
the same file, and shows `none` when it is missing. Neither `show` nor
`irsync id list` makes a key.

### Do not run it as root

A daemon that receives a push applies the metadata the client sends:
permissions, owner, group, device nodes. As root, that lets any client with
write access to an export create setuid files owned by root, files owned by
other users, and device nodes in it. Run the daemon as an unprivileged account
that owns the export trees. Ownership is then applied only where that account
may change it, to its own groups, as rsync does without privilege.

The daemon enforces this: started as root, it prints why and exits. It has
not had a security audit, so running it as root must be your own choice. To
make that choice, start it with `--run-as-root-i-know-what-i-am-doing`, or
set `allow_root = true` under `[daemon]` in its config file. It then prints
a warning at every start, which `-q` does not hide.

`irsync pair` (see [Your first sync](../tutorial/first-sync.md#the-quick-way-over-ssh)) never
starts a daemon as root. When the ssh account is root it stops before it
installs or changes anything, whatever the server's config says. `irsync
setup` refuses the daemon role as root too, before it makes a key. Use
another account, or set the daemon up by hand as described above.

## Under systemd

1. Write `/etc/systemd/system/irsync.service`:

   ```ini
   [Unit]
   Description=irsync daemon
   After=network-online.target
   Wants=network-online.target

   [Service]
   Type=simple
   ExecStart=/usr/local/bin/irsync daemon -vv --config /etc/irsync/irsync.toml
   ExecReload=/bin/kill -HUP $MAINPID
   Restart=on-failure
   RestartSec=5
   User=irsync

   [Install]
   WantedBy=multi-user.target
   ```

   The `User=` account needs
   read access to the export paths, write access to the read-write ones, read
   access to the key and to `irsync.toml`, and write access to `state_dir`.

2. Start it, and start it at boot:

   ```sh
   systemctl enable --now irsync
   ```

3. Check that it runs, and follow its log:

   ```sh
   systemctl status irsync
   journalctl -u irsync -f
   ```

A system service is managed without `--user`, as root. Everywhere else in
this chapter, drop `--user` from `systemctl` and `journalctl` for it.

## Under launchd

1. Write `~/Library/LaunchAgents/org.irsync.daemon.plist`:

   ```xml
   <?xml version="1.0" encoding="UTF-8"?>
   <!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
   <plist version="1.0">
   <dict>
     <key>Label</key>
     <string>org.irsync.daemon</string>
     <key>ProgramArguments</key>
     <array>
       <string>/usr/local/bin/irsync</string>
       <string>daemon</string>
       <string>-vv</string>
       <string>--config</string>
       <string>/usr/local/etc/irsync/irsync.toml</string>
       <string>--log-file</string>
       <string>/usr/local/var/log/irsync/daemon.log</string>
     </array>
     <key>RunAtLoad</key>
     <true/>
     <key>KeepAlive</key>
     <true/>
     <key>StandardOutPath</key>
     <string>/usr/local/var/log/irsync/daemon.err</string>
     <key>StandardErrorPath</key>
     <string>/usr/local/var/log/irsync/daemon.err</string>
   </dict>
   </plist>
   ```

   With `--log-file` the daemon writes its log itself and keeps it small.
   launchd's output file catches what the daemon prints outside that log:
   the lines of [What it prints](#what-it-prints), and an error before the
   log is open.

   For a daemon that runs as its own account, put the file in
   `/Library/LaunchDaemons` instead, add a `UserName` key naming the account,
   and manage the exports as in [Run it as its own
   account](#run-it-as-its-own-account), with the `/usr/local/etc/irsync/`
   paths.

2. Make the log folder, owned by the account the daemon runs as, and load the
   file:

   ```sh
   mkdir -p /usr/local/var/log/irsync
   launchctl load ~/Library/LaunchAgents/org.irsync.daemon.plist
   ```

3. Check that it runs, and follow its log:

   ```sh
   launchctl print gui/$(id -u)/org.irsync.daemon
   tail -f /usr/local/var/log/irsync/daemon.log
   ```

   For a file in `/Library/LaunchDaemons`, the name is
   `system/org.irsync.daemon`, and `launchctl print` needs `sudo`.

### mDNS does not work for a launchd agent

On macOS 15 and later, a program needs your permission to use the local
network. macOS does not ask for it when the daemon runs as a launchd agent,
the one `irsync setup` makes included. It blocks the daemon's mDNS
announcements instead, and the log says so once:

```text
WARN swarm_discovery::socket: error sending mDNS: No route to host (os error 65) (macOS may be blocking local network access for this program; not repeated while it lasts)
```

Clients on the same network then do not find the daemon through mDNS. They
still find it through the relay, DNS or the DHT. Where those are off or there
is no internet, give the client the daemon's address, as in [Connect directly
or through a relay](direct-and-relay.md).

With `-vvv` and up, the log has a line for every announcement that fails.
To stop the line for good, turn the announcements off with
`irsync config set daemon.mdns false`, and
[restart or reload](#configure-the-service) the daemon.

A daemon you start yourself in a terminal or over ssh is not affected.
[#886](https://github.com/irsync-dev/irsync/issues/886) tracks a fix.

## Configure the service

The daemon reads one config file, the one its `--config` names. Under
`irsync setup` that is the server's own, usually
`~/.config/irsync/irsync.toml`; `irsync show` prints its path on its
first line. For a daemon that runs as its own account it is
`/etc/irsync/irsync.toml` or `/usr/local/etc/irsync/irsync.toml`.

Change it with the management commands, as the account the daemon runs as and
with the same `--config` (see [Change exports and settings](change-exports.md)).
An export, a client or a grant counts from the next connection. A changed
`[daemon]` key waits for a reload, which the daemon does on SIGHUP:

| How it runs | Reload |
| --- | --- |
| systemd user service | `systemctl --user kill -s HUP irsync` |
| systemd system service, as above | `systemctl reload irsync` |
| launchd agent | `launchctl kill SIGHUP gui/$(id -u)/org.irsync.daemon` |
| launchd daemon | `sudo launchctl kill SIGHUP system/org.irsync.daemon` |

The unit `irsync setup` writes has no `ExecReload`, so `systemctl --user
reload irsync` refuses; the `kill` line sends the same signal. A few keys,
such as `state_dir`, `debug_addr` and `log_size`, wait for a restart:
`systemctl --user restart irsync`, or
`launchctl kickstart -k gui/$(id -u)/org.irsync.daemon`. The others are in
[What waits for a restart](change-exports.md#what-waits-for-a-restart).

What the daemon is started with, such as `-vv`, is in the service file. Do
not edit a file that `irsync setup` wrote: the next `irsync setup` writes it
again. Under systemd, add to it instead, with a file of your own that
survives that:

```sh
systemctl --user edit irsync
```

```ini
[Service]
Environment=RUST_LOG=irsync=debug
```

Then restart it: `systemctl --user restart irsync`. Under launchd there is
no such file; to see more for a while, run the daemon in the foreground
instead, as in [When it does not run](#when-it-does-not-run).

## Read its logs

Where the log is depends on how the daemon runs:

| How it runs | Its log | To follow it |
| --- | --- | --- |
| systemd user service | the journal | `journalctl --user -u irsync -f` |
| systemd system service | the journal | `journalctl -u irsync -f` |
| launchd agent, macOS | `~/Library/Logs/irsync/daemon.log` | `tail -f ~/Library/Logs/irsync/daemon.log` |
| In the background, macOS | `~/Library/Logs/irsync/daemon.log` | the same |
| In the background, elsewhere | `~/.local/state/irsync/daemon.log` | `tail -f ~/.local/state/irsync/daemon.log` |
| Started by you | stderr, or the file `--log-file` names | |

The Console app shows the files under `~/Library/Logs` too. With a state
directory of your own, the last row but one is `daemon.log` in it.

Under systemd the journal keeps the log small. Where the daemon writes its own
file, it does that itself: at 10 MiB the log moves to `daemon.log.1` and a
new one begins, so at most about 20 MiB stay. To keep more or less, set it in
the config and restart the daemon:
`irsync config set daemon.log_size 50MiB`, or `--log-size` on the command
line.

What the daemon prints outside its log goes to `daemon.err` beside
`daemon.log`: the lines of [What it prints](#what-it-prints) at each start and
reload, and an error it stops with before its log is open. When the daemon will
not stay up, read the end of it first. A daemon in the background begins it
afresh at each start. For the launchd agent, launchd adds to it, a few lines per
start and reload. Under systemd it is all in the journal.

Some journal commands that help:

```sh
journalctl --user -u irsync -b            # since this boot
journalctl --user -u irsync --since -1h   # the last hour
journalctl --user -u irsync -p warning    # warnings and errors only
```

### How much it logs

The service files run the daemon with `-vv`, which logs at info level,
what a service wants in its journal. Without it the daemon logs warnings
and errors only. `-vvv` gives debug, `-vvvv` trace, and `-vvvvv` trace plus
every protocol message, as on the client. `-q` lowers it to errors only.
`RUST_LOG` overrides all of them, in the `tracing` filter syntax, for example
`RUST_LOG=irsync=debug`.

Each line of a session carries the session's span and its fields, as in
`session{session_id=… side="daemon" …}:transfer: …`, which tells concurrent
sessions apart.

## When it does not run

Start with what the service manager says:

```sh
systemctl --user status irsync                    # Linux
launchctl print gui/$(id -u)/org.irsync.daemon    # macOS
```

`systemctl status` shows whether it runs, since when, and the last lines of
its log. `launchctl print` shows its `state`, its `pid` when it runs, and
`last exit code`; when it says it could not find the service, the agent is
not loaded. Then read the log, and `daemon.err` on macOS, as in
[Read its logs](#read-its-logs). Its last lines say why the daemon stopped.

What it says most often:

- `another irsync daemon (pid …, …) is already running for …`: a second
  daemon was started with the same state directory, often a background
  daemon from before the service was set up. Stop that pid, as in
  [Write the user service yourself](#write-the-user-service-yourself), and the
  service starts on its next try.
- `refusing to run as root`: see [Do not run it as root](#do-not-run-it-as-root).
- No daemon key: the daemon does not start without one. Run
  `irsync id add daemon`, with the service's `--config` if it has one.
- An error that names the config file: it does not parse. Fix what the
  error names, or run `irsync show` with the same `--config` to see the
  error again after each change.

Other things that look like a daemon that does not run:

- **It stops when you log out (Linux).** Linger is off, so systemd stops your
  user services with your last session. `loginctl show-user $USER -p Linger`
  must say `Linger=yes`; `loginctl enable-linger` turns it on.
- **It does not start after a reboot (macOS).** A launchd agent starts only once
  someone logs in on the Mac.
- **`systemctl --user` says it cannot connect to the bus.** You came in with
  `su` or `sudo -u`, which give no user session. Log in as that user over
  ssh instead, or use the system service of [Under systemd](#under-systemd).
- **It runs, but clients on the same network do not find it (macOS).** macOS
  blocks mDNS for a launchd agent: see [mDNS does not work for a launchd
  agent](#mdns-does-not-work-for-a-launchd-agent).
- **It runs, but clients cannot reach it.** That is a network question:
  see [Troubleshoot a first sync](troubleshooting.md) and
  [Connect directly or through a relay](direct-and-relay.md).

To see more, run the daemon in the foreground for a while, with more
detail. Stop the service first, since the lock lets only one daemon run:

```sh
systemctl --user stop irsync                             # Linux
launchctl bootout gui/$(id -u)/org.irsync.daemon         # macOS
irsync daemon -vvv --config ~/.config/irsync/irsync.toml
```

Use the binary and the `--config` from the service file. Stop it with Ctrl-C,
then start the service again: `systemctl --user start irsync`, or
`launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/org.irsync.daemon.plist`
on macOS.

When you ask for help, paste the output of `irsync show --debug`. It covers
the build, the config, the keys, the daemon's lock and the user service, and it
hides names, paths and ids (see
[Reporting a problem](../reference/management.md#reporting-a-problem)).

## On Windows

`irsync setup --daemon=yes` sets the daemon up as a Windows service of
its own, `irsync-USER`, where `USER` is your user name. It starts when
Windows starts, before anyone signs in, and starts again 5, 30 and 60
seconds after it fails.

```powershell
irsync setup --daemon=yes
```

Setting up a service needs an administrator. Run without admin rights,
setup asks Windows, which shows its usual prompt. Over ssh Windows cannot
show it: run setup there as an administrator.

Setup:

- copies `irsync.exe` to `%ProgramFiles%\irsync`, a folder only
  administrators can change. Every irsync service on the machine runs
  that copy. After an upgrade, setup copies the new one and restarts every
  irsync service that ran the old one.
- runs the service as an account of its own, `NT SERVICE\irsync-USER`. It
  has no password, and it opens only what setup lets it: your config folder
  `%APPDATA%\irsync`, your state folder `%LOCALAPPDATA%\irsync` and each
  export's folder. It never gets your client's key in
  `%USERPROFILE%\.irsync`. When you add an export later, run
  `irsync setup --daemon=yes` again: it lets the service read the new
  folder too. This needs no administrator.
- adds a firewall rule with the service's name that lets the service
  receive connections (UDP) on every network, public ones too. Relays only
  help two machines find each other; the data goes directly between them.
- logs to `daemon.log` in your state folder. When the service does not
  start at all, Windows notes why in the System event log.

With `--service-account=user` the service runs as your own account
instead, and reads every file you can. Setup asks for your password
without showing it, checks it with Windows and gives it to Windows, which
keeps it; irsync does not. When you change your password, run setup with
the flag again. This works for this computer's own accounts and for
Microsoft accounts, not for an account of a company domain.
`--service-account=virtual` goes back to the service's own account; setup
otherwise keeps the account the service has.

You can stop and start your own service, or restart it after a change to
the `[daemon]` settings, from any PowerShell window, with no
administrator: setup lets the user who ran it do that.

```powershell
Restart-Service irsync-USER
```

`Stop-Service irsync-USER` and `Start-Service irsync-USER` work the same
way. Another user's service still needs an administrator.

`irsync setup --daemon=no` stops the service and removes it, with its
firewall rule and what it was allowed to open. The copy in
`%ProgramFiles%\irsync` stays, since another user's service may run it.

`irsync show` reports the service: whether irsync set it up, whether it
runs and how it last stopped.

### Without a service

`irsync setup --daemon=yes --no-service` starts the daemon in the
background instead, with no window, and it runs until you sign out. Started
over ssh, it runs until the machine restarts: the end of the ssh session
does not stop it. Closing the window you ran setup in does not stop it either. `irsync setup --daemon=no`
stops it, and setup restarts it when an upgrade brings a new build or setup
changes its `[daemon]` settings. Its log is `daemon.log` in your state
folder. Or start it yourself in a PowerShell window that you leave open:

```powershell
irsync daemon
```

It prints the same lines as on Unix (see [What it prints](#what-it-prints))
and logs to that window. To keep the log in a file, name one:

```powershell
irsync daemon --log-file ~\irsync-daemon.log
```

At 10 MiB (`--log-size`) the file moves to `irsync-daemon.log.1` and a new
one begins.

It reads `%APPDATA%\irsync\irsync.toml`, and its key is
`%APPDATA%\irsync\daemon_ed25519` (see
[Files and state](../reference/files-and-state.md#on-windows)). There is no
check for administrator rights: an elevated daemon starts like any other.
Run it as your own user, not elevated.

Ctrl-C, Ctrl-Break or closing the window stops it. There is no reload:
restart it to apply changed `[daemon]` settings. Exports, grants and
clients apply from the next connection, as on Unix. See
[Known limitations](../reference/limitations.md#windows).

## Durability

A push writes each file to a temporary name and renames it into place. By
default, as in rsync, nothing is flushed to disk explicitly: a power loss or
kernel crash in the seconds after a push can leave a file at its name with
the right size and time but not its content, which the next quick check does
not notice. A client asks for a flush per file with `--fsync`; an export
with `fsync = true` (`irsync export set NAME fsync=true`) flushes
every push into it whatever the client asked. On a slow disk this costs
time: about 30% of a push of 31,000 small files to btrfs on two spinning
disks. Like `read_only`, the setting is read on every connection.

## Stop it

SIGTERM or SIGINT (Ctrl-C) stops the daemon cleanly: it closes its endpoint
and flushes its telemetry. SIGTERM is what `systemctl stop` and launchd send
to stop a job. A session cut off this way resumes like any dropped
connection. SIGHUP does not stop the daemon; it
[reloads the settings](change-exports.md#reload-the-daemon-settings).

On Windows, the service manager stops the service cleanly
(`Stop-Service irsync-USER`), and so do Ctrl-C, Ctrl-Break or closing the
console window of a daemon you started yourself. There is no SIGHUP and no
reload: restart the daemon to apply changed `[daemon]` settings.

## See also

- [Change exports and settings](change-exports.md)
- [Files and state](../reference/files-and-state.md): what the daemon reads
  and writes.
- [Configuration](../reference/configuration.md#daemon): the `[daemon]` keys.

# Files and state

What `irsync` reads and writes outside the trees it syncs, and what it leaves
inside them.

## Config directory

All under `~/.config/irsync/`, or `$XDG_CONFIG_HOME/irsync/` when that is
set, all optional. There is no lookup under `/etc`; a daemon run system-wide
is given `--config` (see
[Run the daemon](../how-to/run-the-daemon.md#run-it-as-its-own-account)).
On Windows the config directory is `%APPDATA%\irsync`; see
[On Windows](#on-windows).

| File | Holds |
| --- | --- |
| `irsync.toml` | The whole configuration: `state_dir`, `[defaults]`, `[daemon]`, `[telemetry]`, the `[servers.*]` and `[clients.*]` tables, and the `[exports.*]` tables. `--config PATH` names another file, and its lock sits beside it. The keys below stay in the config directory all the same, unless `[defaults] identity` and `[daemon] identity` in that file name other paths. See [Configuration](configuration.md). |
| `irsync.toml.lock` | Present only while a management command edits the file. See [Management commands](management.md#editing-rules). |
| `id_ed25519`, `id_ed25519.pub` | The client's key, made by `irsync id add` (or by `irsync pair` when there is none). See [Configuration](configuration.md#identity-and-state). |
| `daemon_ed25519`, `daemon_ed25519.pub` | The daemon's key, `[daemon] identity`, made by `irsync id add daemon` (or by `irsync pair` on the server). The daemon does not start without it. |
| `panel_ed25519`, `panel_ed25519.pub` | The web admin panel's key, `[panel] identity`, made by `irsync setup --panel=yes`. The daemon knows it as client `panel`, with `admin = "rw"`. |
| `panel_password` | The web admin panel's password, as an argon2 hash, beside its key; mode 0600. Set on the first visit to the panel; `irsync setup --reset-panel-password` removes it. |
| `panel_cert.pem`, `panel_cert_key.pem` | The panel's certificate and its private key, `[panel] cert` and `cert_key`; mode 0600. `irsync setup --panel=yes` makes a self-signed pair. |

New private keys are written with mode 0600, in OpenSSH format. irsync
refuses a key that other users can read or write; see
[File permissions](configuration.md#file-permissions). On Windows there are
no modes and nothing is checked; see [Known limitations](limitations.md#windows).
The `.pub` file beside each holds the public key line. `irsync id list` prints the
`EndpointId` of each key, on a `client` or `daemon` line; see
[the `id` commands](management.md#id).

A new `irsync.toml` is written with mode 0600, since it names exports, peers
and grants. An existing one keeps the mode it has when a management command
saves it. irsync refuses a config file that other users can read or write,
or that belongs to another user, unless the file sets
`unsafe_config_allowed = true`; see
[File permissions](configuration.md#file-permissions).

## State directory

`state_dir` defaults to `~/.local/state/irsync`, or `$XDG_STATE_HOME/irsync` when
that is set.

irsync reads `XDG_CONFIG_HOME` and `XDG_STATE_HOME` only when they hold an
absolute path, as the XDG rules say, and only on Linux, macOS and the other
Unix systems. On Windows the state directory is `%LOCALAPPDATA%\irsync`. The
client and the daemon use the same layout.

Sometimes the system names no folder for these files. On Unix that means
`HOME` is unset, the user has no home in the password database, and the XDG
variable is unset too. On Windows it means the app data or profile folder
can't be found. A variable such as `HOME` or `APPDATA` that holds a relative
path counts as unset. irsync then never falls back to the current directory:

- With no config folder, irsync runs on its defaults. Commands that would
  change the config refuse and ask for `--config PATH`.
- With no state folder, anything that keeps state refuses: a sync, the
  daemon, `irsync index` and `irsync gc`. Set `state_dir` in a config file.
- With no folder for a key, the commands that need it refuse. Name it with
  `--identity`, or with `identity` under `[defaults]` or `[daemon]`.
- A `~` in a configured path is refused. Write the whole path instead.

| Path | Holds |
| --- | --- |
| `index/<hash>.v2.sqlite` | One SQLite database per root: a local directory the client synced or indexed, or an export. `<hash>` is 32 hex digits of the BLAKE3 hash of the root's canonical path; the database records the path too. `v2` is the version of the database's layout: a build with another layout keeps a file of its own. |
| `index/<hash>.v2.sqlite-wal`, `-shm` | SQLite's write-ahead log and shared memory, beside each database. |
| `index/<hash>.sqlite` | The database of an older irsync, if one ran here. It is left as it was; `irsync gc` removes it once no process has it open. |
| `daemon.lock` | Held by the running daemon, so a second daemon with the same state directory refuses to start. It holds the daemon's `pid`, the path of its program (`exe`) and its `version`, one `key=value` line each. `irsync pair` reads it to tell whether a daemon runs and which build it is. |
| `panel.setup` | While the web admin panel waits for its first visit: the panel's address, the one-time code and the certificate's fingerprint, one `key=value` line each, mode 0600, so `irsync setup` can print them. Gone once a password is set, or the web admin panel stops. |
| `panel.addr` | Where the running web admin panel listens: its `pid`, its `addr` and its certificate's SHA-256 `fingerprint`, one `key=value` line each. [`irsync health`](command-line.md#irsync-health) reads it. The web admin panel removes it when it stops cleanly. |
| `panel.log` | On macOS, what the web admin panel's launchd agent prints. On Linux the journal keeps it. |
| `daemon.addr` | Where the running daemon can be reached right now: its `pid`, its home `relay` and each direct `addr`, one `key=value` line each, rewritten whenever they change. The daemon removes it when it stops cleanly; a daemon that is killed leaves it behind, with the `pid` of a process that has gone. `irsync pair` passes them to the client, so the first sync to a daemon it just started does not wait for the daemon to appear in the DHT or DNS. |
| `daemon.log`, `daemon.log.1` | The log of a daemon that `irsync setup` or `irsync pair` started in the background, at info level (`-vv`); on macOS it is in `~/Library/Logs/irsync/` instead, for the launchd agent too. The daemon keeps it small itself: at 10 MiB the log moves to `daemon.log.1` and a new one begins, so at most about 20 MiB stay. [`log_size`](configuration.md#daemon) under `[daemon]` changes the 10 MiB. A daemon that runs as a systemd service logs to the service manager (`journalctl --user -u irsync`). A daemon you start yourself logs to stderr, or to the file its `--log-file` names. |
| `daemon.err` | Beside `daemon.log`: what such a daemon prints outside its log. That is the `endpoint id:` and `listening on:` lines at each start and reload, and an error it stops with before its log is open. A daemon in the background begins it afresh each time it starts. For the launchd agent, launchd opens it and adds to it, a few lines per start and reload. |

Each database holds:

- the file hashes of the root, which let a session skip unchanged files and
  reuse chunks of renamed and copied ones;
- the progress of partial files, so that an interrupted transfer resumes where
  it stopped;
- dormant sessions, so that the next run of the same sync resumes its plan;
- the time of the last garbage collection.

Exports with the same path share one database.

The databases hold the name and hashes of every file in the root. The `index`
directory is therefore kept at mode 0700, and irsync creates a missing state
directory with mode 0700 too. `daemon.log` is created with mode 0600, and so
is the `daemon.err` of a daemon in the background; launchd creates the agent's
`daemon.err` with mode 0644.

The whole directory is safe to delete. The next sync rebuilds what it needs,
at the cost of hashing files again and of losing the sessions that could have
resumed. To remove only what nobody is coming back for, see
[Clean up state](../how-to/clean-up.md).

## On Windows

| File | Location |
| --- | --- |
| `irsync.toml` | `%APPDATA%\irsync\irsync.toml` |
| The daemon's key | `%APPDATA%\irsync\daemon_ed25519` |
| The client's key | `%USERPROFILE%\.irsync\id_ed25519` |
| The state directory | `%LOCALAPPDATA%\irsync` |
| The daemon's service runs | `%ProgramFiles%\irsync\irsync.exe` |

The daemon's Windows service, `irsync-USER`, reads your config and state
above (see [On Windows](../how-to/run-the-daemon.md#on-windows)). Setup
lets its account, `NT SERVICE\irsync-USER`, open those two folders, the
daemon key's folder and each export's folder, and `irsync setup
--daemon=no` takes that back. It writes `daemon.log` in the state
directory, and `daemon.err` beside it for what comes before that log is
open.

irsync on Windows never looks in `.ssh` and never writes there. Its keys
usually have no passphrase, and they do not belong beside your ssh keys. The
client's key is looked for at `%USERPROFILE%\.irsync\id_ed25519`, and
`irsync id add` makes it there; `[defaults] identity` and `--identity`
still name another file. In a configured path, `~` stands for
`%USERPROFILE%`. When an environment variable is unset or empty, irsync
takes the folder Windows names for it.

The modes on this page are Unix ones. On Windows a file irsync makes, a
`.part` file included, gets the access its folder passes on.

## On a server paired over ssh

`irsync pair` (see [Your first sync](../tutorial/first-sync.md#the-quick-way-over-ssh))
first reads what the `irsync` in `~/.local/bin` on the server speaks, with
the hidden command `irsync ssh-info`. When the server has none, or you
agree to upgrade it, `pair` installs the same files as `install.sh`:
`irsync` and `fileset` in `~/.local/bin`, and `irsync.1`, `fileset.1` and
`irsync.toml.5` under `~/.local/share/man`. All five come along when the
server downloads its release or `pair` sends release files; when it sends
the client's own files, `fileset` and the manual pages come only if they
sit beside the client's `irsync`. It does not touch an `irsync` installed
elsewhere. The installer runs `irsync setup --client=no --daemon=yes`,
which makes the daemon's key and its user service as on any machine:
`~/.config/systemd/user/irsync.service` on Linux or
`~/Library/LaunchAgents/org.irsync.daemon.plist` on macOS, each marked
"Written by irsync pair". Over ssh `pair` then runs `irsync ssh-setup`,
a hidden command that only grants the client and reports the daemon: it
makes no key and starts nothing. The server's config, keys, state and
`daemon.log` are the usual ones above. `pair` cannot set up a Windows
server yet.

## In the synced trees

A receiver writes into temporary files beside their destinations and renames
them into place:

| Name | What it is |
| --- | --- |
| `.irsync.<name>.part` | A file being received. An interrupted transfer leaves it behind for the next run to resume. With `--partial-dir DIR` these files live under `DIR` instead. It has mode 0600 until it is placed, so other users cannot read a file while it arrives. |
| `.irsync.<name>.tmp` | A symlink, hard link or special file being made, renamed into place at once. |

When the full name would exceed 255 bytes, `<name>` is cut and `~` plus 16
hex digits of a BLAKE3 hash of the whole name is put before the suffix, so two
long names with the same beginning still get different temporary files.

Names that start with `.irsync.` and end in `.part` or `.tmp` are never
listed, never accepted from a peer and never created as destinations. That
holds in any mix of upper and lower case, such as `.IRSYNC.x.TMP`, and on
every system: Windows and most Mac volumes take such a name for the
temporary file itself.

With a `--delete` flag, a directory that the source removed and that
holds nothing but such files is removed together with them, unless
another process is still writing one of the `.part` files. So do not
give your own files such names.

With `--paranoid`, the sending side keeps reflink clones in a folder named
`.irsync-clones-<uid>` (the uid in decimal) in a writable directory on each
file's filesystem. A directory named exactly `.irsync-clones-` followed by
digits is never listed and so never synced or deleted; a name such as
`.irsync-clones-backup` is an ordinary directory.

Garbage collection removes `.part` files and their progress records once
they have gone untouched for longer than `dormant_session_timeout` (7 days by
default; the client always uses 7 days), unless a stored session still lists
the file. It removes only regular files with that exact form of name, and
never follows a symlink. Progress records do not remember a `--partial-dir`:
a stale record whose `.part` file is not beside its destination is dropped,
and the file itself, if it exists, is collected on a later pass by its age.
When and how often collection runs is in
[Clean up state](../how-to/clean-up.md#what-runs-on-its-own).

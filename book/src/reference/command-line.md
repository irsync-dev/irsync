# Command line

```text
irsync sync [OPTIONS] SRC... DEST
irsync list [OPTIONS] HOST[:PATH]
irsync COMMAND ...

irsync [OPTIONS] SRC... DEST        # the same as irsync sync
irsync [OPTIONS] HOST:[PATH]        # the same as irsync list
```

`irsync` copies directory trees from one machine to another, in one
direction, in the mould of rsync. It runs on both ends: the client runs
`irsync`, and the server runs `irsync daemon`, the *daemon*, which serves its
directories. A push copies from the client to the server, a pull the other
way. If you can log in to the server with ssh, `irsync pair` sets the server
up for you (see [irsync pair](#irsync-pair)).

The terms used on this page:

- **iroh** is the network library `irsync` connects through. With it, two
  machines find each other and get through NATs and firewalls without port
  forwarding, dynamic DNS or ssh tunnels.
- An **`EndpointId`** is the public half of a machine's key, printed as 64
  hexadecimal digits. The client and the daemon each have one. A client
  reaches a daemon by its `EndpointId`, not by an address. A server entry in the
  config file gives a daemon's `EndpointId` a name, such as `myserver`.
- A **relay** is a server both sides can reach. A connection starts through a
  relay and moves to a direct path when it can. The relay passes on encrypted
  packets that it cannot read. n0 runs public relays, which are the default.
  They are used only to connect: a sync runs over a direct path, unless you
  allow n0's relays or run a relay of your own.
- An **export** is a directory the daemon shares under a name.
- A **grant** lets a client use an export, read-write or read-only. The daemon
  refuses every key that has no grant and none of the rights below.
- The **`all_paths` right** lets a client reach any path the daemon's account
  can, read-write or read-only. The daemon then makes an export for each new
  path the client uses. `all_exports` reaches every export you made by hand,
  and `admin` lets the client manage the server from afar. All three are set
  with `irsync client set`.

The last two lines of the synopsis above are the rsync-style shorthand: the
flags irsync shares with rsync are spelled the same, so a common rsync
command often works with `irsync` in its place. Not every rsync flag is
there: `-z`, `--partial` and `-e` are among those missing, and both ends
must run irsync. See [Known limitations](limitations.md). The named forms
`irsync sync` and `irsync list` do the same and cannot be mistaken for a
command that a later irsync adds, which makes them the safer choice in
scripts.

`irsync --help` (or `-h`) lists irsync's flags, each with what it does;
`irsync COMMAND --help` lists a subcommand's. `irsync man` shows this
page; see [irsync man](#irsync-man).

## Examples

Set up a server you can log in to with `ssh myserver`, then push the contents
of `~/Photos`:

```sh
irsync pair myserver
irsync -av ~/Photos/ myserver:/srv/photos/
```

`pair` is the only step that uses ssh. Later runs of the push go over iroh and
send only what changed.

Pull the copy back into a new directory:

```sh
irsync -av myserver:/srv/photos/ ~/Photos-copy/
```

List the exports this client may reach, then what one of them holds (add
`-r` for the whole tree):

```sh
irsync myserver:
irsync myserver:/srv/photos/
```

`irsync list myserver` and `irsync list myserver:/srv/photos/` do the same.

Push again and delete on the server what is gone from the source. Run it
with `-n` first to see what would change:

```sh
irsync -avn --delete ~/Photos/ myserver:/srv/photos/
irsync -av --delete ~/Photos/ myserver:/srv/photos/
```

## Operands

Each operand is a local path or `HOST:PATH`. `HOST` is a server name from the
[configuration](configuration.md#servers) or an `EndpointId`; `PATH` is resolved
on the daemon's machine, as described in
[Remote addresses](remote-addresses.md). A `HOST` that is neither is an error that
names `irsync pair`; see [irsync pair](#irsync-pair).

- A `:` before the first `/` makes an operand remote, as in rsync. To name a
  local file whose name has a colon, write `./name:with:colons`. On
  Windows a drive path (`C:\Photos`, `c:/Photos`, `C:`) is local, and a
  host whose name is one letter needs a path that does not start with a
  separator (`h:photos`); see
  [Remote addresses](remote-addresses.md). A daemon on Windows reads `PATH`
  by Windows rules; see
  [On a Windows server](remote-addresses.md#on-a-windows-server).
- Exactly one side is remote. A push (local to remote) may have several
  sources; each one runs as its own session, one after the other. A pull has
  one source.
- rsync's trailing-slash rule holds on both sides: `Photos/` copies the
  directory's contents, `Photos` copies the directory itself.
- A source may be one file, pushed or pulled. It is placed as rsync would
  place it: into `T` if that is a directory, as `T` if it does not exist, over
  `T` if that is a file. See
  [Copying one file](remote-addresses.md#copying-one-file).
- A single remote operand lists instead of copying, as `irsync list` does;
  there the colon may be left out (`irsync list HOST`). `irsync HOST:` prints the
  exports this client may reach, one `NAME PATH ACCESS` line each, where
  `ACCESS` is `rw` or `ro` with the export's `read_only` applied. When the
  server shares no exports with this client, it prints nothing there and says
  so on stderr instead.
  `irsync HOST:PATH` prints what `PATH` holds, one path per line, a
  directory with a trailing `/` and a symlink as `link -> target` (just
  that file, if `PATH` is a file), and writes nothing. As with rsync, it lists the top level only; `-r`
  (`--recursive`) lists the whole tree. A listing does not redial: if the
  connection fails, it exits instead of waiting out the reconnect window.
  `irsync HOST:` retries a server that has not answered yet as a pull does
  (`--dial-retries`). It
  takes the flags that say how to reach the server (`--relay`,
  `--pq-key-exchange`, `--no-dht`, `--no-dns`, `--no-mdns`, `--address`,
  `--dial-retries`, `--idle-timeout`), the filters and `-r`. A
  sync's other flags, such as `-a` or `--delete`, are refused.

The daemon honours the client's flags in both directions, filters included.

### irsync pair

```text
irsync pair [OPTIONS] HOST
irsync pair --code CODE [NAME]
```

With `--code`, `pair` uses an invite instead of ssh: see
[Pair with a code](#pair-with-a-code) below.

`pair` sets a server up over ssh. Only `pair` and
[`irsync update HOST`](#irsync-update) use ssh: a sync, push, pull or
listing never does. `HOST` is an ssh destination, such as
`myserver` or `me@myserver`, or a saved server name. `pair` then:

- asks the irsync on the server, if there is one, what it speaks, and uses
  it as it is when this client can talk to it;
- installs `irsync`, `fileset` and the manual pages on the server (the same
  files as `install.sh`, in `~/.local/bin`) when the server has none;
- has the installer run `irsync setup --client=no --daemon=yes` there,
  which makes the daemon's key and starts the daemon as a user service: a
  systemd service on Linux, a launchd agent on macOS;
- gives this client `all_paths = "rw"`, access to any path, and `admin = "rw"`, the right to manage the server remotely;
- saves `HOST` as a server with `ssh = "HOST"`.

When the two share no protocol version, `pair` offers to upgrade the older
side: the server to this client's version, or this machine to the
server's, after which it stops so you run it again. A server with irsync but
no daemon set up is offered `irsync setup --daemon=yes`. `pair` asks on
the terminal; `--yes` agrees to everything, and with neither it stops and
changes nothing. The book's page on pairing over ssh has the details.

It prints what it did and ends with `paired with myserver; syncs go over
iroh, not ssh`. The account you log in to must not be root.

On Windows `pair` is not available yet: it stops at once with exit code 2
and `irsync: ssh onboarding is not available on Windows yet`. It cannot set
up a Windows server from another machine either.

A release build lets the server download its release, with the release's
installer, whose signature this machine checks first. When the server
cannot, this machine downloads the release files, for every server
platform, and sends them; if that fails too and the server has the same OS
and CPU, it sends its own files.

On Linux the service is `~/.config/systemd/user/irsync.service`, and `pair`
turns on linger so that it runs when you are logged out. On macOS it is
`~/Library/LaunchAgents/org.irsync.daemon.plist`, which starts after a reboot
only once someone logs in on the Mac. A service file that irsync did not write
is left alone. With no service manager, a foreign service file or
`--no-service`, the daemon runs in the background until the server reboots and
`irsync setup` there prints the steps to make a service yourself. See
[Run the daemon](../how-to/run-the-daemon.md#run-the-daemon-as-a-user-service).

For a saved server, `pair` checks it again: it starts the daemon if it has
stopped and updates the server's `endpoint_id` if it changed. It does not
upgrade a server this client can talk to. It never adds back `all_paths` taken from a client the
server still knows, but a client the server does not know gets full access, as
on a first pairing. With `--export`,
`--all-exports` or `--admin` it sets the client's rights to what they ask
for. A sync
to a server `pair` saved dials once and waits at most 15 seconds for the
daemon to answer. It retries only when `dial_retries` is set, by
`--dial-retries N`, in the server's table or in `[defaults]`: then it tries N
more times first. When the daemon does not
answer, the sync stops and names `irsync pair` as the way to start it again.
See [Your first sync](../tutorial/first-sync.md#the-quick-way-over-ssh).

Last, `pair` checks that the daemon can be reached over iroh. It dials the
daemon the way a sync will, by the lookups (or by `--address`), and asks for
the exports this client may use. It tries for up to 30 seconds. When the
daemon cannot be found in that time, `pair` fails with what the server said
about where its daemon can be reached; the server stays set up and saved, and
running the same `irsync pair` again checks once more. A daemon that answers
but refuses the client fails `pair` at once.

| Flag | Meaning |
| --- | --- |
| `--code CODE` | Pair with an invite's code, without ssh. See [Pair with a code](#pair-with-a-code). |
| `--rsh CMD` | The remote shell, split on spaces like rsync's `-e`, for example `--rsh "ssh -p 2222"`. Default: `IRSYNC_RSH`, else `ssh`. |
| `--yes`, `-y` | Agree to every question: upgrading the server or this machine, and setting up the daemon on the server. Without a terminal and without `--yes`, `pair` stops instead. |
| `--no-ssh-install` | Never install or upgrade irsync on the server: use the one already at `~/.local/bin/irsync` there, and stop if it is missing or too old to talk to. Default: `ssh_install` in the config file, else install. |
| `--server-no-dht` | Turn the server's DHT publishing off (`[daemon] dht = false`); a running daemon re-reads its settings. Without it the server's setting is left alone, and new servers publish. |
| `--no-service` | When `pair` sets the daemon up, do not make it a user service: start it in the background, until the server reboots. For a daemon you run your own way. A daemon set up already is left as it is. |
| `--export NAME=rw`, `--export NAME=ro` | Give the client only this export, read-write or read-only; repeat for more. The export must exist on the server. With this, `--all-exports` or `--admin`, the client gets no `all_paths`, and `admin` only with `--admin`. The book's page on pairing over ssh shows examples. |
| `--all-exports rw`, `--all-exports ro` | Give the client every export on the server (`all_exports`), and no `all_paths`. |
| `--admin[=BOOL]` | With `--export` or `--all-exports`: give the client `admin = "rw"` too (default: false). `--admin=true` alone: admin and no paths. `admin = "rw"` is as strong as `all_paths`. |
| `--relay`, `--no-dht`, `--no-dns`, `--no-mdns`, `--address ADDR`, `--pq-key-exchange`, `--dial-retries N`, `--idle-timeout DUR` | How the check at the end reaches the daemon, as for a sync. They are not saved. `--no-dht` is about this machine's lookups; `--server-no-dht` about the server's publishing. |

## rsync-compatible flags

These have rsync's spelling and meaning. Flags with rsync's spelling and a
different meaning have a section of their own:
[rsync spelling, different meaning](#rsync-spelling-different-meaning).

| Flag | Meaning |
| --- | --- |
| `-a`, `--archive` | Archive mode, the same as `-rlptgoD`. |
| `-r`, `--recursive` | Recurse into directories (implied by `-a`). Without recursion only the top-level entries are transferred, and directories are skipped. |
| `--no-recursive` | Turn off the recursion that `-a` implies. Also spelled `--no-r`. |
| `-d`, `--dirs` | Without recursion, transfer directories without their contents. |
| `-l`, `--links` | Copy symlinks as symlinks. Without it they are skipped. |
| `-p`, `--perms` | Preserve permissions. A Windows receiver ignores them, and a Windows sender sends `0644` for a file and `0755` for a directory; see [Between Unix and Windows](limitations.md#between-unix-and-windows). |
| `-t`, `--times` | Preserve modification times. |
| `-g`, `--group` | Preserve the group, where the receiving user may set it. Never between Unix and Windows. |
| `-o`, `--owner` | Preserve the owner, only when the receiving side runs as root. Never between Unix and Windows. |
| `-D` | The same as `--devices --specials`. |
| `--devices` | Preserve character and block device nodes. A Windows receiver skips them, with one warning. |
| `--specials` | Preserve FIFOs. Sockets are never copied. A Windows receiver skips FIFOs, with one warning. |
| `-H`, `--hard-links` | Files linked together in the source are linked together in the destination. |
| `-v`, `--verbose` | List each file transferred, each directory created or changed (as `dir/`, the root as `./`) and each symlink made, as `link -> target`, and end with rsync's `sent … received …` and `total size is …` lines. `-vv` adds a summary of time, CPU, memory and bytes at the end of each session, and info logs; `-vvv` debug logs, `-vvvv` trace logs, `-vvvvv` also every protocol message (see [Trace and capture the protocol](../contributing/protocol-debugging.md#the-text-trace)). |
| `-q`, `--quiet` | Print errors only. Also turns the live progress block off. |
| `-n`, `--dry-run` | Change nothing on either side. With `-v` or `-i`, list what would be done. With `-c` too, it reads both sides and lists only the files whose content differs. |
| `-c`, `--checksum` | Compare by content, not by size and time: every file on both sides is read, no cached hash is trusted, and the index is refreshed from what was read. |
| `-u`, `--update` | Skip files that are newer on the destination. |
| `-@`, `--modify-window NUM` | Take two modification times as the same when their whole seconds differ by no more than `NUM`, as rsync does. Use it for a destination that keeps coarse times irsync does not notice by itself, such as a network share, or `2` for a FAT32 or exFAT stick that moves between Windows and another system. With `-u`, a destination file counts as newer only when it is newer by more than `NUM` seconds. `0`, the default, compares times as finely as both sides keep them; a negative `NUM`, such as rsync's `-1`, is taken as `0`. |
| `--delete-before` | Delete before the transfer, once both sides are listed. |
| `--delete-during` | Delete each directory's extraneous entries as the run leaves that directory, so space is freed as the run goes. |
| `--delete-after` | Delete after the transfer; what `--delete` does. Only one of `--delete-before`, `--delete-during` and `--delete-after` may be given. |
| `--max-delete N` | Stop deleting after `N` removals. The run exits with code 25. |
| `--exclude PATTERN` | Exclude paths that match an rsync pattern: `*`, `**`, `?`, `[...]`; a leading `/` anchors the pattern to the root, a trailing `/` matches directories only. |
| `--include PATTERN` | Include paths that match, even if a later `--exclude` would hide them. |
| `--exclude-from FILE` | Read exclude patterns from `FILE`, one per line. Blank lines and lines that start with `#` or `;` are skipped. |
| `--include-from FILE` | Read include patterns from `FILE`, as `--exclude-from` does. A pattern may be at most 4,096 bytes long; one run takes at most 16,384 rules, with at most 1 MiB of patterns together. |
| `--bwlimit RATE` | Limit the rate at which file data is sent, on a push and on a pull. On a pull the daemon does the limiting. A bare number is KiB/s. `K`, `M`, `G`, `T`, `P` (also `KiB` to `PiB`) are powers of 1024, `KB` to `PB` powers of 1000, `b` is bytes; decimals are allowed (`1.5M`). `0` means no limit. |
| `-z`, `--compress` | Compress file data on the wire, on a push and on a pull. The side that sends the data compresses it with zstd, each piece of up to 64 KiB on its own, and sends a piece as it is when compressing does not make it smaller, as with photos, video and archives. Off by default, as in rsync. On a slow link it saves time: typical text and program files shrink to about a third. On a fast LAN it can cost more CPU than it saves: one core compresses about 750 MB/s. |
| `--numeric-ids` | Apply owner and group ids as sent. By default the sender's user and group names are mapped to the receiver's ids where they exist, as rsync does. |
| `--partial-dir DIR` | Keep the partial files of interrupted transfers under `DIR`, relative to the destination root, instead of beside their files. On a pull `DIR` may be absolute; on a push the daemon keeps them, and only a relative `DIR` inside the destination is allowed. |
| `--inplace` | Write a changed file into the destination itself instead of into a temporary file renamed over it. No second copy is needed on disk, but readers see a torn file during the transfer and a crash leaves a mixture. |
| `--append` | Extend a destination file that is shorter than the source with the source's tail, trusting what is already there. A destination that is not shorter is skipped. If the destination changes after irsync planned to extend it, the file fails (exit 23) and is left as it was: run again, or without `--append`, to repair it. |
| `--append-verify` | Like `--append`, but the existing prefix is verified too. |
| `--fsync` | Flush each received file to disk before renaming it into place, on whichever side receives (the daemon, on a push). Off by default, as in rsync: a power loss or kernel crash in the seconds after a run can then leave a file at its name with the right size and time but not its content, which the next run's quick check does not notice (`-c` does). An export's `fsync = true` turns it on for every push into it. |
| `--paranoid` | Guard against source files that change during the sync, including writers that leave the times alone (memory-mapped databases; tested on ZFS 2.4 clones only). The sending side (on a pull, the daemon) sends each file from a reflink clone where the filesystem can make one (btrfs, xfs, ZFS 2.2 and newer with block cloning, bcachefs, APFS), and otherwise hashes the file a second time before the receiver places it. At the end it checks every listed file again and sends those that changed. Files that vanished give exit 24. Cost: one clone and one delete per sent file where cloning works; an extra full read per sent file elsewhere; one `stat` per listed file at the end. Clones live in `.irsync-clones-<uid>` in a writable directory on the file's filesystem. See [Files that change during a sync](../explanation/correctness.md#files-that-change-during-a-sync). |
| `--ignore-errors` | Run the deletion pass even when a listing was cut short by I/O errors. |
| `--stats` | Print a block of transfer statistics at the end. |
| `-i`, `--itemize-changes` | Print rsync's per-file change summary, the itemize codes. |
| `-V`, `--version` | Print the version and the commit it was built from. |

Filter rules apply in command-line order, and the first rule that matches
wins.

### rsync spelling, different meaning

| Flag | irsync | rsync |
| --- | --- | --- |
| `--delete` | Delete destination files that are gone from the source, after the transfer, the same as `--delete-after`. Nothing is deleted without one of the `--delete` flags. | The same as `--delete-during`. |
| `--delete-excluded` | Also delete destination files that the filters exclude. Implies `--delete`, so the deletions run after the transfer. | Implies `--delete`, so the deletions run during the transfer. |
| `-S`, `--sparse` | Leave chunks that are all zeros as holes. Without it, only files that are sparse in the source are written sparse. | Finds runs of zeros at write granularity, not only whole chunks. |
| `--progress` | Draws the live progress block (see [Output](#output)) when stdout is a terminal. | Prints the progress of each file. |
| `-P` | The same as `--progress`. irsync always keeps partial files. | The same as `--partial --progress`. |
| `--info SPEC` | Only `progress1` and `progress2` are read, as `--progress`; the rest is ignored. | Selects informational output, such as the progress of the whole transfer with `--info=progress2`. |
| `-h`, `--help` | Print the flags and exit, also when other flags or operands are given. | `-h` is `--human-readable`, except on its own, where it prints the help. |

### Deletions

Nothing is deleted that might merely have been unreadable. When a listing on
either side is incomplete, because a directory could not be read or an entry
could not be examined, deletions stop from that point on: `--delete-before`
and `--delete-after` then delete nothing, and `--delete-during` stops at the
directory where the gap was found. `--ignore-errors` deletes anyway. Combine
`--delete` with `-n` first to see what it would remove.

FAT32 and exFAT cannot hold extended attributes, extra data that macOS
attaches to files. macOS keeps those of `NAME` in a file `._NAME` next to it.
When the receiving side is a Mac and the destination is on such a volume,
deletions leave `._NAME` alone as long as `NAME` is there, and remove it once
`NAME` is gone. `--delete-system-files` deletes it in both cases, unless the
source has a `._NAME` too. macOS can make it again, so a later run may have
some to delete again.

### Output

As in rsync, a sync prints nothing on stdout by default. Errors and warnings
go to stderr, each failed file as it fails. `-v` lists each file transferred
and ends with the `sent … received …` and `total size is …` lines; `-q`
prints errors only. As in rsync, `sent` and `received` count what irsync
wrote to and read from its streams: the protocol's messages and the file
data in them. QUIC's headers, encryption, acknowledgements and lost
packets sent again are left out, so `speedup` compares with rsync's. The
`network` line of `-vv` shows the UDP bytes, which include them.

With `--progress` (or `-P`) on a terminal, the client draws a live block at the bottom of the screen: the
listing walk on both sides, a transfer bar with rsync's percent semantics, one
row per file that is being hashed or has a data stream open and is not yet
sent in full, and the deletion pass. The rows are as many as half the
terminal's height allows, and at least 3. The files that are moving come first, fastest
first, so that progress is what you see: then files being hashed, then idle
ones, then stalled ones. A file much larger than the others (four times the
typical file in flight, at most two of them) keeps its place at the top
while it is not stalled, so you can follow it. A last line `… and N more`
counts the files without a row, as in `… and 117 more (23 stalled)` when
some of them are stalled. The transfer bar's `N in flight` counts these files,
including those beyond the rows drawn. It is not the session's window of up to
4,096 files in flight described in
[Files in flight and streams](../explanation/transfer-algorithm.md#files-in-flight-and-streams):
a file in that window that is neither being hashed nor has a stream open has
no row and is not counted. On a pull the client cannot see the server's
streams, so a file gets its row when its first data arrives; until then it
is waiting its turn, not stalled.

The transfer line shows two rates over the last 5 seconds, as in
`41.20MB/s sent  380.00MB/s synced  goodput 9.2×`. `sent` is the file data
that crossed the network. `synced` adds the data the receiver took from
files it already had (matched data), so it is the rate at which the
destination catches up. Goodput is synced data divided by sent data for the
session: `100%` means nothing was matched, and above 2 it is shown as a
ratio, so `9.2×` means each byte sent put about nine in place. Once the
transfer is done, the line shows the same three numbers as averages over the
whole run. A session that ended with an error says `failed` there instead of
`done`, and its deletion pass, if it never started, reads `not run`. No rate is shown in a session's first second, and both read
`0B/s` while the client reconnects. Matched data counts as soon as a file's
chunks are requested, before any of its data moves, so `synced` jumps for a
few seconds when a large, mostly unchanged file starts. On a narrow terminal
the transfer count goes first, then goodput, then the synced rate. While the
block is drawn, failed files show in its
`errors` section instead of scrolling, and the full list goes to stderr once the
block is cleared at the end.

The `udp` line shows how full the UDP receive buffer is on each machine:

```text
udp       here 2% of 7M (peak 31%)  server 96% of 7M (peak 100%)
```

This is where packets wait until irsync reads them. `7M` is the size the
kernel gave, and `peak` the fullest it was in this session. Once the kernel
has thrown packets away because the buffer was full, their number follows, as
in `1,204 dropped`; those have to be sent again. While the server is idle or out
of reach, and once the transfer is done, only the peak is shown. A buffer that stays near 100%, or a growing number of drops, means
that machine cannot keep up: see "Tune the kernel for long-distance links"
in the manual's troubleshooting page. Linux shows all of it, exactly. macOS and FreeBSD count the drops only for the whole
machine, so the number shown there is of those that happened while irsync's own buffer
was at least half full. A machine that runs Windows, or an irsync
too old to report its buffer, is left out. When a machine whose kernel gave less than
7 MiB drops its first packet, a warning names it and says how to raise the limit. The figures are taken ten times a
second, so a very short peak can be missed. All syncs of one daemon share its
buffer: when several run at once, each shows their fill and drops together.

A push of several sources draws the block once per source, one after the
other. Each one starts with a line that names it, such as
`session 2/3  ~/Photos -> myserver:backup`: the source's place in the run
and the two operands as typed. When a source is finished, that line and
its `done` lines stay on the terminal. A run with one source has no such
line.

`-q` turns the block off. When stdout is not a
terminal, or `TERM` is `dumb`, the block is not drawn and the output is plain
lines.

## irsync flags

These have no rsync counterpart.

| Flag | Meaning |
| --- | --- |
| `--parallel N` | Data streams a push sends on at once, across all files. Default: `parallel` from the server entry, else from `[defaults]`, else 256. A pull uses the daemon's 256. See [Files in flight and streams](../explanation/transfer-algorithm.md#files-in-flight-and-streams). |
| `--reconnect DUR` | How long to keep redialling after a dropped connection, as `N[s\|m\|h\|d]`. `0` gives up at once, like rsync. Default: `reconnect` from the server entry, else from `[defaults]`, else 24h. This window applies only once the server has answered; before that, `--dial-retries` applies. |
| `--idle-timeout DUR` | Drop a connection that moves no data and no control message for this long; the session then reconnects. `DUR` is written as for `--reconnect`; a bare number is seconds. `0` never drops one. Default: `idle_timeout` from `[defaults]`, else `0`. rsync's `--timeout SECS`, which ends the run instead, is not accepted. |
| `--dial-retries N` | How often to retry a server that has not answered yet, before the run gives up. The waits grow: about 1, 2, 4, 8 seconds and so on, capped at a minute. `0` gives up on the first failure. Default: `dial_retries` from the server entry, else from `[defaults]`, else 4. For a server `irsync pair` saved (one with `ssh`), the default is 0 instead of 4; each try there waits at most 15 seconds. With a relay of your own and the DHT and DNS lookups off, each try waits at most 10 seconds. |
| `--relay connect\|transfer\|disabled\|URL` | The relay for this sync: `connect` uses n0's public relays to connect and syncs only over a direct path; `transfer` lets the sync also run over n0's relays; `disabled` for direct connections only (the address lookups stay on); or the URL of a relay of your own, where the client also looks for the daemon, so with the same relay on both sides no lookup is needed. Default: `relay` from the server entry, else from `[defaults]`, else `connect`. Cannot be combined with `--address`. |
| `--direct-timeout DUR` | How long to wait for a direct path before the sync stops, written as for `--reconnect`. Default: `direct_timeout` from the server entry, else from `[defaults]`, else 15s. The client waits for the daemon's first answer at least this plus 5 seconds, even with a shorter `--idle-timeout`. |
| `--pq-key-exchange prefer\|require` | `require`: refuse a daemon that does not offer the post-quantum key exchange, such as an irsync built without it; nothing is sent to it. `prefer`: use that key exchange when the daemon offers it. Default: `pq_key_exchange` from the server entry, else from `[defaults]`, else `prefer`. See [Post-quantum key exchange](configuration.md#post-quantum-key-exchange). |
| `--no-dht` | Do not look the daemon up in the mainline DHT for this run. |
| `--no-dns` | Do not look the daemon up through n0's DNS service for this run. |
| `--no-mdns` | Do not look the daemon up with mDNS on the local network for this run. |
| `--address ADDR` | Dial the daemon at `ip:port`, `[ipv6]:port` or `host:port` directly; repeatable. Turns the relay, DNS, DHT, mDNS and the port mapper off, and binds the client to the local address it dials from (see [Keep to one path](../how-to/direct-and-relay.md#keep-to-one-path)). The daemon's `EndpointId` is still required and still checked. |
| `--config PATH` | The config file. Default: `~/.config/irsync/irsync.toml`; on Windows `%APPDATA%\irsync\irsync.toml`. |
| `--identity FILE` | The private key to connect with. Every command that uses the client's key takes it; see [Flags every command takes](#flags-every-command-takes). Default: `[defaults] identity` in the config file, else `~/.config/irsync/id_ed25519`; on Windows `%USERPROFILE%\.irsync\id_ed25519`. `.ssh` is never used. No key is made on the way: when the file is missing, the command stops and says to run `irsync id add`. |
| `--passphrase-file PATH` | Read the passphrase of an encrypted key from the first line of this file. Without it, `IRSYNC_PASSPHRASE` is used, else a prompt when stdin is a terminal. |
| `--delete-system-files` | Only matters on FAT32 and exFAT volumes on macOS: also delete the `._NAME` files macOS keeps there, though `NAME` is still there. See [Deletions](#deletions). Implies `--delete`, so the deletions run after the transfer unless another flag says when. |
| `--no-resume` | Start a fresh plan instead of resuming a dormant session. Partial files are still picked up. |
| `--no-rename-detection` | Do not fill files from other files on the receiving side that hold the same content or parts of it, so a moved or copied file is transferred again. A changed file still reuses its own old version. |
| `--debug-addr ADDR` | Serve metrics and span timings over HTTP at `IP:PORT`; a bare port means `127.0.0.1`. The port stays open after the sync until SIGINT or SIGHUP; on Windows until Ctrl-C or Ctrl-Break. |
| `--debug-port-no-wait` | With `--debug-addr`, close the port when the sync ends instead of waiting. |

The connection settings resolve in this order: the flag, then the server's
table, then `[defaults]`, then the built-in default. See
[Configuration](configuration.md#defaults).

An on/off setting has a `--no-` flag here, which turns it off for this run
only: `--no-dht`, `--no-dns`, `--no-mdns`. `irsync server add` stores
such a setting instead, so its flags take a value, `--dht yes` or `--dht no`;
the value can be changed back later the same way.

## Subcommands

| Command | What it does |
| --- | --- |
| `irsync sync` | Copy files; the same as the rsync-style form. See [Operands](#operands). |
| `irsync list` | List a host's exports, or the files under `HOST:PATH`. `irsync ls` is the same command. See [Operands](#operands). |
| `irsync pair` | Set a server up over ssh and save it as a server. See [irsync pair](#irsync-pair). |
| `irsync setup` | Set this machine up as a client, a daemon or both. See [irsync setup](#irsync-setup). |
| `irsync update` | Update irsync on this machine, or on a server over ssh. See [irsync update](#irsync-update). |
| `irsync remote` | Manage a server's exports, clients and grants from this client. See [irsync remote](#irsync-remote). |
| `irsync daemon` | Run the daemon. Its flags are under [irsync daemon](#irsync-daemon). |
| `irsync panel` | Run the web admin panel of this machine's daemon. See [irsync panel](#irsync-panel). |
| `irsync serve` | Run the daemon and the web admin panel together, as in a container. See [irsync serve](#irsync-serve). |
| `irsync index` | Hash the files under local roots, or of the daemon's exports, into their index. See [Seed the index](../how-to/seed-the-index.md). |
| `irsync gc` | Remove abandoned partial files, dormant sessions, stale index entries and the index files of older irsync builds. See [Clean up state](../how-to/clean-up.md). |
| `irsync man` | Show this page, or the page of the config file or of `fileset`. See [irsync man](#irsync-man). |
| `irsync completions` | Print a tab completion script for bash, zsh, fish or PowerShell. See [irsync completions](#irsync-completions). |
| `irsync server`, `client`, `export`, `grant`, `id`, `config`, `show` | Manage servers, clients, exports, grants, identities and settings. See [Management commands](management.md). They take `-v`, `-q`, `--config`, `--passphrase-file` and `--identity` too. `show` also takes `--redacted`: it hides private details unless you give `--redacted=no`. `irsync client set NAME all_paths=rw` lets a client reach any path, read-write; it is what `irsync pair` sets. `ls` is short for `list` and `rm` for `remove`. |

A command that needs more words prints a short help with examples, and
exits 2, when it is typed alone: the six nouns above, `irsync remote`,
`irsync remote SERVER`, `irsync index` and `irsync pair`. So does
`irsync` with flags alone, such as `irsync -v`, and a first word that is
no command and no path, such as `irsync lsit`, which is reported as
`unrecognized command 'lsit'`. `irsync` with nothing after it prints the
same short help, but exits 0, as `irsync --help` does. A path
alone, such as `irsync ./photos`, is still a sync that lacks its
destination. `daemon`, `panel`, `serve`, `gc` and `show` need no more words and run.

#### Pair with a code

`irsync pair --code CODE [NAME]` pairs this machine with a server whose
admin made an invite (`irsync remote SERVER invite add`). It dials the
daemon the code names, as a sync does, hands over the code's secret and the
machine's host name, and saves the server as `NAME`: by default, the
name the daemon gives, with `-2` and so on when that is taken. A `NAME`
saved already for another daemon stops `pair` before it dials. It needs a
client key: `irsync setup --client=yes` makes one. A code works once. A
used, expired, cancelled or wrong code all fail alike: `the server refused
this invite code`. It takes the connection flags of a sync, but none of
the ssh flags. It runs on Windows too. The book has a how-to, "Pair a new
device with a code".

### irsync remote

```text
irsync remote SERVER COMMAND
```

Runs a management command on a server's daemon. `SERVER` is a saved server
or the daemon's `EndpointId`. This client needs `admin = "rw"` on the server
to change things, and `admin = "ro"` or `"rw"` to read. `remote` dials the
server like a sync does. It never sets one up: use `irsync pair` for that.

`COMMAND` is one of `export list|add|set|rename|remove`,
`grant list|add|remove`, `client list|add|remove|rename|set`, `show`,
`config get KEY`, `config list`, `index [EXPORT]`,
`invite add|list|cancel` and `folders [PATH]`. Each takes the arguments it takes on the server; see
[Management commands](management.md#remote-use). Each call sends one change,
which the server applies all or not at all. Quote a path that starts with
`~`: `irsync remote myserver export add 'photos:~/Photos'`.

`irsync remote SERVER index EXPORT` hashes an export's files on the server,
in the background, and waits until it is done. It prints what
`irsync index --export` prints there, but not the files it could not read:
the server's log names them. It exits 0, 23 when files could not be read or
a directory could not be listed, 1 when the run failed, and 130 on Ctrl-C,
which stops the wait but not the run. With no `EXPORT`, it prints a line for
each export the server has indexed since its daemon started.

`irsync remote SERVER` with no command opens a prompt that takes these
commands, and `begin`, `commit`, `discard` and `pending` to send several
changes together. Piped input runs as a script: it exits 1 when a line fails
or a group is left open, and 130 on Ctrl-C. `irsync remote` alone still prints
the help.

The book has a how-to, "Manage a server from your client".

### Flags every command takes

`-v`, `-q`, `--config PATH`, `--passphrase-file PATH` and `--identity FILE`
are accepted before or after any command: `irsync -v gc` and `irsync id list -vv` both work. A
command name right after these flags is the command.

To copy a local file or directory that is named like a command, such as
`ls`, `gc` or `server`, start with `irsync sync`. Every name after it is a
path: `irsync sync -av ls myserver:` pushes `ls`. This holds for commands
that a later irsync adds, too. Without `sync`, `irsync ls myserver:` lists
what is on the server. `sync` must come before the options:
`irsync -av sync ls myserver:` is an error. Writing the path as `./ls` also
works: `irsync -av ./ls myserver:`.

- `-v` asks for the command's own extra output. Where a command has none,
  `-v` shows nothing more. `-vv` gives info logs, `-vvv` debug, `-vvvv`
  trace, and `-vvvvv` trace plus every protocol message. These are irsync's
  own levels. The libraries it uses, such as iroh, always show their
  warnings, unless `-q`; their info logs start at `-vvv` and their debug
  logs at `-vvvv`.
- Up to `-v`, a warning or error prints like irsync's own messages,
  `irsync: warning: …` or `irsync: error: …`, whether irsync or a library
  logged it. From `-vv`, and whenever `RUST_LOG` is set, each log line
  shows its time, level and the module that logged it.
- `-q` logs errors only and prints no summary. It wins over `-v`. A
  management command or `pair` then also leaves out the lines that say what it
  did, such as `removed server myserver from …`. What the command is run for,
  such as a list or an id, still prints, and so do errors.
- `RUST_LOG` overrides the log level.
- `--config PATH` names the config file for every command:
  `irsync --config f server list`.
- `--passphrase-file PATH` gives the passphrase of an encrypted key to the
  commands that load one. The passphrase is the first line of the file; its
  line ending (LF or CR+LF) is not part of it, and nothing else is trimmed.
  Commands that load no key ignore the flag. `irsync id add` uses it to
  write the new key encrypted. A command that needs a key that is missing
  names `irsync id add --passphrase-file PATH` when the flag is given. The file must be for its owner only (`chmod 600`); see
  [File permissions](configuration.md#file-permissions).
- `--identity FILE` names the client's key for every command that uses it:
  a sync, a listing, `pair`, `remote`, `id` and `show`.
  `irsync id add` writes the new client key there. The daemon has a
  key of its own and ignores the flag.
- `irsync show --redacted[=yes|no]` hides names, paths, ids, host and user
  by default; `no` shows them. See [Management commands](management.md#show).
- `irsync show` reads only the public half of each key, so it never needs a
  passphrase. A key that is missing shows as `none`; `show` makes none.

Any other sync option given before a command is an error, for example
`-a is a sync option and cannot be used with 'gc'`. That holds for `sync`
and `list` too: write `irsync sync -av …`, not `irsync -av sync …`.

### irsync setup

```text
irsync setup [--client=yes|no] [--daemon=yes|no]
             [--panel=yes|no] [--reset-panel-password]
             [--yes] [--no-service] [--config PATH]
             [--identity FILE] [--passphrase-file PATH] [-q]
```

Sets this machine up as a client, a daemon or both, and keeps it set up.

- **As a client** it makes the client's key, when there is none.
- **As a daemon** it makes the daemon's key, when there is none, and starts
  the daemon as a user service: a systemd service on Linux, a launchd agent
  on macOS. `irsync pair` runs it on a server it sets up (see
  [Run the daemon as a user service](../how-to/run-the-daemon.md#run-the-daemon-as-a-user-service)).
  With no service manager, or with `--no-service`, it starts the daemon in
  the background, until the machine reboots (on Windows, when setup ran in
  a window, until you sign out). On a CPU without AES
  instructions it also sets [`ciphers = "chacha20"`](configuration.md#ciphers)
  in the config file, unless `ciphers` is there already.
- **As the web admin panel's host** (`--panel=yes`, never asked) it
  makes the panel's key, `panel_ed25519` beside the config, when there is
  none, and lets that key manage this daemon: a client `panel` with
  `admin = "rw"` and no exports. It needs the daemon role too. A client
  named `panel` with another key is left alone, and setup stops.
  It also makes a self-signed certificate for the panel, when there is
  none, and starts [`irsync panel`](#irsync-panel) as a user
  service beside the daemon's. Until a password is set, it ends with the
  lines that say where to finish the setup. With no service manager, or
  with `--no-service`, you start `irsync panel` yourself.

It asks what the flags leave open: "Use this machine as a client?" (Enter
means yes) and "Run a daemon on this machine?" (no default; answer y or n).
`--yes` asks nothing and takes a client without a daemon. With no terminal to
ask on, as in a script, it does the same and says so.

Run it again, after an upgrade say: a machine that has a role already keeps
what it has and is asked nothing. A daemon that runs another build is
restarted on this one. A flag still adds a role or takes one away:
`--daemon=no` stops the daemon and removes the service file irsync wrote.
`--client=no` and `--daemon=no` never remove a key. `--panel=no`
stops the web admin panel and removes its service, the `panel` client, the
web admin panel's key and password, and the certificate irsync made for it;
while the web admin panel stays, `--daemon=no` is refused. On Windows
the daemon becomes a Windows service, which needs an administrator: without
admin rights, setup asks Windows, which shows its usual prompt (see
[On Windows](../how-to/run-the-daemon.md#on-windows)). The web admin panel
cannot be set up there yet.

It says on stderr what it did, ending with how the daemon runs and where its
log is. On stdout it prints one line per role, as `irsync id list` does:
`client`, `daemon` or `panel`, a space, then the `EndpointId`. A new client key is
encrypted with `--passphrase-file` when that is given; the daemon's key never
is, nor is the panel's, since a service starts them with no one to type
a passphrase.

| Flag | Meaning |
| --- | --- |
| `--client=yes\|no` | Set this machine up as a client, or not. Asked when not given. |
| `--daemon=yes\|no` | Run a daemon here, or stop the one irsync set up. Asked when not given. |
| `--panel=yes\|no` | Let a web admin panel manage this machine's daemon: its key and its `panel` client entry, or remove both. Never asked; a machine that has it keeps it. Needs the daemon. |
| `--reset-panel-password` | Forget the web admin panel's password. A running web admin panel is restarted and prints a new one-time code; the panel then asks for a new password. |
| `--yes` | Ask nothing: a client and no daemon, for what the flags leave open. |
| `--no-service` | Start the daemon in the background, not as a user service, and do not start the web admin panel. |
| `--service-account=virtual\|user` | Windows: who the daemon's service runs as. `virtual`, the default, is an account of its own that needs no password; `user` is your own account, and setup asks for your password. Without it, a service keeps the account it has. |

### irsync update

```text
irsync update [--beta | --alpha] [--yes] [--force] [-q]
irsync update [--beta | --alpha] [--yes] [--force] [-q]
              [--rsh CMD] HOST
```

Updates irsync: on this machine, or with `HOST` on that server, over ssh.
`HOST` is a saved server name or an ssh destination, as for
[irsync pair](#irsync-pair). `irsync update HOST` is not available on
Windows yet.

It installs the newest release on a channel, the same three the install
script has. Without a flag, that is the channel of the irsync you run:

- a stable irsync looks at stable releases only;
- a beta looks at betas and stable releases, so it moves to the stable
  release once that is the newest, and stays on stable from then on;
- an alpha looks at every release.

`--beta` and `--alpha` choose the channel instead. For a server, too, the
irsync you run decides, not the one on the server. When no release on the
channel is newer than the irsync you run, this machine is up to date, and a
server gets the same version as this machine.

Before it changes anything it says which version is there and asks.
`--yes` skips the question. With no terminal to ask on and no `--yes`, it
stops and changes nothing. A machine that has the version already is up to
date and left alone.

The update runs the release's own installer, once its signature is checked
on this machine. The installer runs `irsync setup`, which keeps the roles
the machine has and restarts its daemon on the new build. A server downloads
the release itself; when it cannot, this machine downloads the files and
sends them.

- An irsync that came from Homebrew, apt, dnf, winget or `cargo install` is
  not touched: `update` stops and names the file. Update it the way you
  installed it.
- A server that has a newer version is not downgraded.
- A server without irsync in `~/.local/bin` is not set up: use
  `irsync pair`.

After an update a server can be newer than this machine. `update` says so:
update this machine too, or the two may not be able to talk.

| Flag | Meaning |
| --- | --- |
| `--beta` | Take the newest beta or stable release. |
| `--alpha` | Take the newest release of any kind. |
| `--yes`, `-y` | Do not ask. |
| `--force`, `-f` | Install even when that version is there already, or a newer one (a downgrade). On this machine, also when the install script did not put this irsync there: the release then goes beside it, where the install script puts it. Still asks, unless `--yes` is given. |
| `--rsh CMD` | The remote shell, as for `irsync pair`. Only with `HOST`. |

### irsync daemon

```text
irsync daemon [--config PATH] [--passphrase-file PATH]
              [--listen ADDR]... [-v] [-q]
              [--log-file FILE] [--log-size SIZE]
              [--run-as-root-i-know-what-i-am-doing]
```

Serves the exports in the config file to the peers they are granted to, until
it is interrupted. At start it prints `endpoint id: <EndpointId>` and one
`listening on: <socket>` line per bound socket on stdout. Logs go to stderr at
warning level, counted like the sync's `-v`: `-vv` gives info, `-vvv` debug,
`-vvvv` trace, `-vvvvv` trace plus every protocol message, `-q` errors only,
and `RUST_LOG` overrides all of them. These are irsync's own levels; the
libraries it uses, such as iroh, always show their warnings, unless `-q`;
their info logs start at `-vvv` and their debug logs at `-vvvv`. When stdout
is a terminal, the daemon first prints a banner with its version, relay and discovery settings.

On Windows, Ctrl-C, Ctrl-Break or closing its console window stops the
daemon. It has no SIGHUP there and does not reload: restart it to apply a
change to the `[daemon]` settings.

| Flag | Meaning |
| --- | --- |
| `--config PATH` | The config file. |
| `--passphrase-file PATH` | Read the passphrase of an encrypted daemon key from the first line of this file. |
| `--listen ADDR` | Bind this socket (`ip:port`, `[ipv6]:port` or `host:port`; port 0 lets the system pick) instead of the config's `listen` list. Repeatable, at most one IPv4 and one IPv6. |
| `--log-file FILE` | Write the log to `FILE` instead of stderr, and keep it small: at 10 MiB (`--log-size`) `FILE` moves to `FILE.1`, replacing the one there, and a new `FILE` begins. `irsync setup` runs the daemon with it wherever systemd does not keep the log. |
| `--log-size SIZE` | The size at which `--log-file` moves to `FILE.1`, such as `50MiB`; at least `64KiB`. Overrides [`log_size`](configuration.md#daemon) under `[daemon]`, whose default is `10MiB`. |
| `--run-as-root-i-know-what-i-am-doing` | Start even as root. Without it, or [`allow_root = true`](configuration.md#daemon) under `[daemon]`, the daemon refuses to run as root: it has not had a security audit, and as root any client with write access can create setuid files and device nodes. On Windows it is not checked: an elevated daemon starts like any other. |
| `-v`, `--verbose` | Nothing extra; `-vv` and up log more. See [Flags every command takes](#flags-every-command-takes). |
| `-q`, `--quiet` | Log errors only. |

### irsync panel

```text
irsync panel [--config PATH] [--listen ADDR] [-q]
```

Serves the web admin panel, an app in the browser for managing the daemon
on this machine, until it is interrupted. `irsync setup --panel=yes`
sets it up and runs it as a user service; this is the command that service runs. It reaches the daemon
over the admin service with its own key, as the client `panel`, at
the loopback address in the daemon's `daemon.addr`.

It serves HTTPS with the certificate in `[panel] cert`, on
`[panel] listen` (port 8733 on every address by default). Plain HTTP
(`tls = false`) only works on a loopback address, for a proxy of your own
in front. It refuses to start without the web admin panel's key or certificate,
and says to run `irsync setup --panel=yes`.

When no password is set yet, it prints where to finish the setup:

```text
Finish setup at https://mynas:8733/
  one-time code: 4F7K-92QD
  certificate:   SHA-256 3A:9C:...:E1
```

The browser warns about the certificate, since irsync made it itself;
the fingerprint lets you check that it is this machine's panel. The panel
asks for the code, then for a password of at least 12 characters. The code
works until a password is set. Each start without a password makes a new
code. The password is kept as an argon2 hash in `panel_password`,
beside the web admin panel's key, never in `irsync.toml`.
`irsync setup --reset-panel-password` forgets it.

A login lasts while the browser uses it, up to 12 hours idle, and ends when
the web admin panel restarts. After a wrong code or password, an address waits 1
second before its next try counts, then 2, 4 and so on, up to an hour.
Logged in, the panel has four sections:

- **Folders**: share a folder (typed, or picked from the server's
  folders), set it read-only or to index when the daemon starts, rename
  it, choose which devices may use it, and stop sharing it. The files stay
  where they are.
- **Devices**: the clients the daemon knows, with their ids, the folders
  each may use, and their rights: `admin`, every folder, and any path
  when `daemon.allow_all_paths` is on. Rename or remove a device; removing
  it also takes away its access to folders. The web admin panel's own entry is
  marked, and the panel can neither remove it nor take its `admin = "rw"`.
- **Connect a device**: make a one-time code that gives a new device the
  folders picked, for 1 hour, 1 day or 7 days. The panel shows the code
  once, with the command to run on the new device
  (`irsync pair --code CODE`), and lists the open codes to cancel.
- **Indexing**: start indexing a folder, and see how the latest run of
  each went. A run goes on when the panel is closed.

Each change is one change on the daemon, as with `irsync remote`; when the
daemon refuses one, the panel says why.

| Flag | Meaning |
| --- | --- |
| `--config PATH` | The config file. |
| `--listen ADDR` | Serve on this address (`ip:port`, or a port on every address; port 0 lets the system pick) instead of `[panel] listen`. |

### irsync serve

```text
irsync serve [--setup] [--panel-listen ADDR] [--config PATH]
             [-v|-vv|-q]
```

Runs the daemon and the web admin panel together, until it is stopped: for a
container, where no service manager runs them. The container image runs
`irsync serve --setup -vv` when you give it no command.

It starts `irsync daemon` and `irsync panel` as two child processes,
with the same `-v`, `-q` and `--config`. Their output becomes its own,
each line marked with which one wrote it:

```text
irsync serve: started the daemon (pid 12)
irsync serve: started the panel (pid 13)
panel: Finish setup at https://mynas:8733/
panel:   one-time code: 4F7K-92QD
daemon: endpoint id: 3f2a...
```

When either one stops, it starts it again after a second. Each time it
stops again soon after, the wait doubles, up to a minute; after it has run
for a minute, the wait is back to a second. SIGTERM or Ctrl-C stops both:
each gets SIGTERM and 10 seconds to finish, then is killed. `irsync serve`
then exits 0. SIGHUP goes on to the daemon, which re-reads its settings,
as `docker kill -s HUP` expects.

It refuses to start when the daemon or the web admin panel has no key, or when
a daemon already runs with this config. It refuses to run as root, and on
Windows.

| Flag | Meaning |
| --- | --- |
| `--setup` | First set up the daemon and the web admin panel where they are not yet, as `irsync setup --daemon=yes --panel=yes` does: their keys, the `panel` client and the web admin panel's certificate. It starts neither as a service: `irsync serve` runs them. On the next start it finds them set up and does nothing. It makes no client key. |
| `--panel-listen ADDR` | Serve the web admin panel on this address (`ip:port`, or a port on every address) instead of `[panel] listen`. |
| `-v`, `-vv`, `-q` | Passed on to both. `-q` also hides its own lines, except when one of them stopped. |

### irsync health

```text
irsync health [--config PATH] [-q]
```

Checks that the daemon and the web admin panel of this machine are well, for a
container's health check. It exits 0 when they are, else 1, and prints one line
for each:

```text
the daemon: ok
the panel: ok
```

- The daemon is well when it runs and takes connections. The check does not
  connect to it, so it does not notice a daemon that hangs.
- The web admin panel is well when it answers a request within 5 seconds, at the
  address it wrote to [`panel.addr`](files-and-state.md). It is checked only
  where it is set up.

| Flag | Meaning |
| --- | --- |
| `--config PATH` | The config file. |
| `-q`, `--quiet` | Print only what is wrong. |

### irsync index

```text
irsync index [-n] [-v] [-q] [--config PATH]
             [--export NAME]... [ROOT]...
```

| Flag | Meaning |
| --- | --- |
| `-n`, `--dry-run` | Walk and count what would be hashed; read nothing. |
| `-v`, `--verbose` | Nothing extra; `-vv` and up log more. |
| `-q`, `--quiet` | Log errors only and print no summary. |
| `--config PATH` | The config file, for `state_dir` and the exports. |
| `--export NAME` | Hash the files of the daemon's export `NAME` too; `all` for every export. Repeatable. Run it as the daemon's account, with its `--config`, so the rows land where the daemon reads them. |

Give at least one `ROOT` or `--export`.

### irsync gc

```text
irsync gc [-n] [-v] [-q] [--config PATH]
```

| Flag | Meaning |
| --- | --- |
| `-n`, `--dry-run` | List what would be removed without removing anything. |
| `-v`, `--verbose` | Nothing extra; `-vv` and up log more. |
| `-q`, `--quiet` | Log errors only and print no summary. |
| `--config PATH` | The config file, for `state_dir`. |

### irsync man

```text
irsync man [--html] [irsync | irsync.toml | fileset]
```

Shows a page of the manual: irsync's own by default, `irsync.toml` for the
config file, `fileset` for fileset's. `irsync --man`, `irsync help --man`
and `irsync help --full` do the same.

| Flag | Meaning |
| --- | --- |
| `--html` | Open the page in the default browser, from the book that comes with irsync. |

<div class="unix">

On Linux, macOS and FreeBSD it runs `man`, which shows the page the
installer put in place. `--html` opens the page in the offline book
instead, from `~/.local/share/doc/irsync/book` or
`/usr/share/doc/irsync/book`.

</div>

<div class="windows">

Windows has no `man`. There `irsync man` opens the page in the offline
book, which the installer puts in the `doc\book` folder beside
`irsync.exe`, in the default browser. Over SSH, when the output is not a
terminal, or when the book is missing, it prints the page as text instead,
through `more` on a terminal. `irsync man > irsync.txt` saves it.

</div>

### irsync completions

```text
irsync completions bash | zsh | fish | powershell
```

Prints a tab completion script for that shell. It completes:

- commands, flags (after a `-`), the values of flags that take a fixed
  list, and file names where a path goes;
- the servers you have saved: `irsync -av ~/Photos/ my<Tab>` gives
  `myserver:`;
- the names of the clients and exports in this machine's config file, in
  commands such as `irsync export remove` and `irsync grant add`;
- the keys of the config file, in `irsync config get`, `set` and `remove`.

On each Tab the script runs the `irsync` on your `PATH`, which reads the
config file and never uses the network. So nothing on a server is
completed: no path after `myserver:`, and no name after
`irsync remote myserver`. The bash 3.2 of macOS may offer local files where
none fit. `fileset completions` prints a script for `fileset`.

The install script writes these scripts into
`~/.local/share/irsync/shell` and loads them from your shell's startup
file. On Windows, `install.ps1` writes the PowerShell one into the
`shell` folder beside `irsync.exe` and loads it from your PowerShell
profile. To load one by hand, in bash (in `~/.bashrc`):

```sh
source <(irsync completions bash)
```

In zsh, into a folder on `fpath`, before `compinit` runs:

```sh
irsync completions zsh > ~/.zfunc/_irsync
```

In fish:

```sh
irsync completions fish > ~/.config/fish/completions/irsync.fish
```

In PowerShell, in your profile:

```powershell
irsync completions powershell | Out-String | Invoke-Expression
```

## Environment

| Variable | Effect |
| --- | --- |
| `IRSYNC_PASSPHRASE` | The passphrase of an encrypted key, when no `--passphrase-file` is given. |
| `IRSYNC_RSH` | The remote shell for `irsync pair` and `irsync update HOST`, when no `--rsh` is given. |
| `RUST_LOG` | The log filter, in place of the one `-v` and `-q` choose. |
| `OTEL_EXPORTER_OTLP_ENDPOINT` | Export traces and metrics over OpenTelemetry to this endpoint. Overrides `[telemetry]` in the config file. |
| `TERM` | `dumb` turns the live progress block off. |
| `NO_COLOR` | When set, to any value, log lines and the live progress block are drawn without colour. Log lines have colour only on a terminal anyway. |

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | Success. |
| 1 | Nothing got through: a configuration, identity or connection error, or every source failed. |
| 2 | The command line is wrong: an unknown flag, a bad value, a missing operand, or operands `irsync` rejects (both sides local, both remote, several sources on a pull, an empty host). |
| 23 | Partial transfer: some files could not be transferred, or some sources of a push failed while others synced. |
| 24 | Some source files vanished. Only `--paranoid`, in its final re-check, gives this. |
| 25 | Deletions stopped at `--max-delete`. |

Of these, 23, 24 and 25 have rsync's meaning; 1 and 2 do not (rsync uses 1 for a
syntax or usage error and 2 for a protocol incompatibility).

When several apply, 1 wins over 25, 25 over 23, and 23 over 24. A file listing, `irsync HOST:PATH`, is a dry-run pull and
uses the same codes; the export listing, `irsync HOST:`, exits 0 or 1.

The other commands exit 0 on success and 1 on an error, with these
additions: `irsync index` exits 23 when a file could
not be read or a directory could not be listed, `irsync gc` exits 23 when
something could not be read or removed (it goes on with the rest), and `irsync config get` exits
1 for a key that is not set and has no default.

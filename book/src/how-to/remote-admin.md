# Manage a server from your client

`irsync remote` changes a server's exports, clients and grants from your
own machine, without ssh. It uses the same connection a sync does. To make
the same changes in a browser, use the
[web admin panel](web-admin-panel.md).

## Give a client the right

On the server, give the client `admin`:

```sh
irsync client set myclient admin=rw
```

A client paired with `irsync pair` already has it: `pair` sets
`admin = "rw"` together with `all_paths = "rw"`.

There are two levels:

- `admin = "rw"` reads, and changes exports, clients and grants.
- `admin = "ro"` reads only. It lets the client run `list`, `show`,
  `config get` and `config list`, and nothing that changes the server.
  `config get` and `config list` show every setting in the server's config
  file, such as its `state_dir`, the ids and addresses of the servers it has
  saved, and its `[defaults]` settings. None of them is a secret.

`admin = "rw"` is the whole account, like `all_paths = "rw"`: a client that
can add an export and grant itself access to it can reach any path. Give it
only to machines you trust that far. See the
[threat model](../explanation/threat-model.md).

The server must run the same irsync version as the client. An older server
answers `myserver runs an older irsync: update it there`.

## Run a command

Name the server first, then the command. `myserver` is a saved server (see
[Pair with a server over ssh](pair.md)) or the daemon's `EndpointId`.

```sh
irsync remote myserver export add 'photos:~/Photos'
irsync remote myserver grant add photos myclient
irsync remote myserver show
```

Quote a home path, as in `'photos:~/Photos'`. Without the quotes your own
shell turns `~` into your home directory here, and the server would get the
wrong path. `irsync remote` notices a path that starts with your own home
and stops before it connects, with the command to use instead.

On a Windows server, the path starts with a drive or with `~`, as in
`'music:D:\Music'` (the quotes keep the `\` in a Unix shell). A path
without a drive (`\Music`) is refused, since it would depend on the
server's current drive, and so is a network share or a device.

The commands that work remotely:

| Command | Needs |
| --- | --- |
| `export list`, `export add`, `export set`, `export rename`, `export remove` | `ro` to list, `rw` to change |
| `grant list`, `grant add`, `grant remove` | `ro` to list, `rw` to change |
| `client list`, `client add`, `client remove`, `client rename`, `client set` | `ro` to list, `rw` to change |
| `show` | `ro` |
| `config get KEY`, `config list` | `ro` |
| `index` | `ro` to list, `rw` to start |
| `folders [PATH]` | `rw`; see [Management commands](../reference/management.md#remote-use) |
| `invite add`, `invite list`, `invite cancel` | `ro` to list, `rw` to make or cancel; see [Pair a new device with a code](pair-with-a-code.md) |

They take the same arguments as on the server; see
[Management commands](../reference/management.md). Not remote: `config set`,
`config remove`, `id` and `server`. Do those on the server.

The server answers each command. The lines it prints may name the server's
own config path.

## Several changes at once

`irsync remote myserver`, with no command, opens a prompt. Type the same
commands as above, without `irsync remote myserver` in front:

```text
$ irsync remote myserver
myserver> export add 'photos:~/Photos'
myserver> grant add photos myclient
myserver> exit
```

At the prompt a change applies at once, as it does from the command line.
Reads, `index` and `help` work too. `exit` or `quit` leaves, and so does
Ctrl-D. Flags such as `-q` and `-v`, given before `remote`, apply to the whole
prompt.

To apply several changes together, all or none, open a group:

| Type | What it does |
| --- | --- |
| `begin` | Opens a group. The prompt becomes `myserver (begin, 0)> `. |
| a change | Checks it and keeps it on your machine. It prints `queued (1)`. |
| `pending` | Lists the queued changes, numbered from 1. |
| `commit` | Sends the group to the server as one change. |
| `discard` | Drops the group and says how many changes it held. |

Nothing is sent before `commit`. A dropped connection or a long pause
cannot lose a group. `commit` dials the server and sends all the changes
together. If the server refuses one, it applies none of them. The message
names the change, as `change 2 (grant add photos nobody): ...`, and the group
stays open: fix it with `discard` and start again, or retry the `commit`.

```text
myserver> begin
myserver (begin, 0)> export add 'photos:~/Photos'
queued (1)
myserver (begin, 1)> grant add photos myclient
queued (2)
myserver (begin, 2)> commit
```

Some details:

- A group holds at most 100 changes, or 1 MiB. The prompt refuses a change
  that would go over.
- Reads show the saved config, not the queued changes. In a group, a read
  adds a line saying how many changes are queued and not on the server yet.
- `index` runs at once, even in a group. It is never part of one.
- `begin` with a group open, and `commit` or `discard` with none, are errors.
- If `commit` gets no answer, the prompt says it is not known whether the
  server applied the group, and keeps it open. Run `export list` or `show` to
  look. Sending it again does no harm: an add or a set that already
  applied leaves things as they were, and a remove or rename that already
  applied is refused, so the server applies none of the group.
- Ctrl-C cancels the command that is running and returns to the prompt.
  The group stays as it was. Ctrl-C while you type drops the line.
- `queued (N)` and `dropped N changes` go to standard error, so `-q` hides
  them.
- With a group open, `exit` or Ctrl-D warns `N changes not committed; type exit
  again to drop them`. A second one leaves.

### Run a script

Pipe the commands in, one per line:

```sh
irsync remote myserver < changes.txt
```

The prompt text is not printed. The exit code is 0 when every line worked and
1 when any line failed. Two more rules keep a script from sending half a
group:

- If a line fails inside a group, `commit` refuses with `a line in this group
  failed; discard it and start again`. Put a `discard` after it in the script
  or fix the line.
- If the input ends with a group open, even an empty one, nothing is sent and
  the exit code is 1, with `input ended with N changes not committed`.

Ctrl-C ends a piped run with exit code 130, and says how many changes were
queued and not committed. If it stopped a `commit`, or a change sent on its
own, after it went out, it says instead that it is not known whether the
server applied it: run `show` to look.

## What a change does

Each call is one change, unless you group them at the prompt (see
[Several changes at once](#several-changes-at-once)). The server applies it
all or not at all, while it holds the config lock. If it fails, the config
file is as it was, and the error says why. When another command is editing
the file, the server waits up to 2 seconds and then answers `busy`. Run the
command again.

A client cannot remove its own `admin` right, or lower it to `ro`, from afar.
Do that on the server. This keeps you from locking yourself out by mistake.

Reads answer from the saved config file. The last change wins: there is no
check that someone else did not change the same thing a moment ago.

## Index an export

A new export with files in it helps a sync only once those files are
hashed into its index (see [Seed the index](seed-the-index.md)). Ask the
server to do it:

```sh
irsync remote myserver export add 'photos:~/Photos'
irsync remote myserver index photos
```

The server hashes the files in the background. `irsync remote` waits, asks
every second how far it got, and prints the summary at the end, the line
`irsync index` prints on the server, such as
`… 1204 file(s), 1204 hashed (5120000 bytes)`. Ctrl-C stops
the waiting, not the hashing. Each folder is hashed by one run at a time: if
one is going already, the command waits for it.

To see what the server is hashing, or how its last runs ended:

```sh
irsync remote myserver index
```

The answer counts the files that could not be read but does not name them,
even to a client with `admin = "rw"`. The server's log names them, one
`warn` line each. The list is kept in memory: it starts empty each time the
daemon starts.

## What the server logs

The server logs each change at `info`, with the client's name, and each
indexing run a client starts, as `admin: mylaptop started indexing export photos`. A refused
attempt, such as a client with no `admin` right or a change that fails, is
logged at `warn`, with the name. Reads are not logged.

A client without `admin` gets only `not allowed`. It learns nothing about the
server. A key the server does not know at all gets even less: the connection
is closed before anything is read.

The text trace (`-vvvvv`) and the capture file show the admin messages, on
both sides, like any other. A capture of an admin session holds the config
contents it carries: export paths, client names and ids. It holds no secrets.
See [Trace and capture the protocol](../contributing/protocol-debugging.md).

## See also

- [Management commands](../reference/management.md)
- [Rights on a client](../reference/configuration.md#rights-on-a-client)
- [Change exports and settings](change-exports.md)
- [Manage a server with the web admin panel](web-admin-panel.md)

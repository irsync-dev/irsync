# Management commands

These commands read and edit the config file, `~/.config/irsync/irsync.toml`,
on Windows `%APPDATA%\irsync\irsync.toml` (see [Configuration](configuration.md)). There are four nouns, `server`,
`client`, `export` and `grant`, each with `add`, `remove` and `list` (`server`,
`client` and `export` also `rename`, `client` and `export` also `set`); `id` for the identities; `config` for any key by its dotted
path; and `show` for an overview.

A noun on its own does nothing: `irsync server`, `irsync client`,
`irsync export`, `irsync grant`, `irsync id` and `irsync config` print a
short help with examples and exit 2. So do `irsync remote SERVER` and
`irsync remote SERVER export` (or `grant`, `client`, `config`). Type the
verb to run it: `irsync server list`.

`ls` is short for `list` and `rm` for `remove`, in every command that has
them, `irsync remote SERVER` included: `irsync server ls`,
`irsync export rm photos`. `irsync config unset` is another name for
`irsync config remove`.

Every command here accepts `-v` and `-q`, before or after it; see the
[command-line reference](command-line.md#flags-every-command-takes).

Every management command takes `--config PATH` to use another file. For a
noun the flag may stand before the noun, or before or after the verb:
`irsync --config C export add ...`, `irsync export --config C add ...` and
`irsync export add ... --config C` are the same.

## Editing rules

- The commands keep the file's comments and the order of its servers, clients and
  exports. They write the tables in a fixed order and each value in one
  spelling: a duration `"90"` becomes `"90s"`. Blank lines and inline tables
  are not kept. URLs and paths stay as you wrote them. The first edit of a
  file rewrites it this way. A missing file is the same as an empty one; the
  first edit creates it.
- A file that does not load must be fixed by hand. The error names the line.
- While a command edits the file, `irsync.toml.lock` sits beside it, and a
  second editing command is refused. Delete the lock only if no `irsync` is
  running.
- The edited file is checked before it is written. An edit that would leave a
  file `irsync` cannot load is refused, and the file stays as it was.
- An export name may not be empty, contain `/`, or be one of the
  [reserved words](#reserved-words). A server or client name may not be
  empty, contain `:` or `/`, be `all` or `*`, or be an `EndpointId`.

## Remote use

Most of these commands also work on a server from afar, with
`irsync remote SERVER` in front: `irsync remote myserver export list`. See
[irsync remote](command-line.md#irsync-remote) and
the how-to "Manage a server from your client". It needs
`admin` on the server.

| Remote | Not remote |
| --- | --- |
| `export list`, `add`, `set`, `rename`, `remove` | `config set`, `config remove` |
| `grant list`, `add`, `remove` | `id` |
| `client list`, `add`, `remove`, `rename`, `set` | `server` |
| `show`, `config get`, `config list` | |
| `index EXPORT`, `index` | |
| `invite add`, `list`, `cancel` (remote only) | |
| `folders [PATH]` (remote only) | |

A remote `export add` takes an absolute path or one that starts with `~`,
quoted so that your shell leaves it alone. It has no `--fsync`. A client cannot remove or lower its
own `admin` right this way.

A running daemon picks up `client`, `export` and `grant` changes on its next
connection; nothing needs a restart.

`irsync remote SERVER index EXPORT` stands in for `irsync index --export` on
the server: it hashes the export's files there, in the background, and
waits. Its last line is the one `irsync index` prints:
`/srv/photos: 1204 file(s), 1204 hashed (5120000 bytes)`. Files it could not
read are counted, not named: the server's log names them. Exit codes: 0, 23
(files not read, or a directory not listed), 1 (the run failed) and 130
(Ctrl-C: the wait stops, the run goes on). Run while another run of the same
folder goes on, it waits for that one.

`irsync remote SERVER invite add EXPORT=rw|ro... [--expires DURATION]`
makes an invite and prints its code on stdout, once: `irsync pair --code`
on a new device uses it. It needs `admin = "rw"`. Each export must exist.
`--expires` takes `1m` to `7d`; the default is `1h`. The server keeps at
most 100 open invites. `invite list` (`ls`, `admin = "ro"` is enough)
prints one line each, such as
`1: photos rw, music ro, by mylaptop, until 2026-12-20T11:15:00Z`;
`invite cancel N` (`rm`) cancels one. There is no local `invite`
command: on the server itself, use `irsync remote` from a client, or grant
by hand.

`irsync remote SERVER folders PATH` prints the folders directly inside
`PATH` on the server, one per line, for picking the path of an
`export add`. `PATH` is absolute, or starts with `~`, the daemon
account's home; quote it. With no `PATH` it prints the roots it may look
under, `[daemon] browse_roots` (default: the home). It shows only folders
that an export may use: no files, nothing outside the roots (links
followed), not irsync's own config, key and state folders, and no folder
that holds one of them. Any path it will not look into, or that does not
exist, gets the same answer: `no folder PATH to look into`. It needs
`admin = "rw"`.

`irsync remote SERVER index` prints one line per folder the daemon has
indexed since it started, the latest run of each:

```text
pics: /srv/pics: done, 3 file(s), 3 hashed (30 bytes) (by laptop)
tv: /tv: running, 9 file(s), 4 hashed (8 bytes) (index_at_start)
```

The state is `running`, `done`, `incomplete` (a directory could not be
listed) or `failed: WHY`; `, N failed` counts the files not read.

## server

| Command | Effect |
| --- | --- |
| `irsync server add NAME ID [--relay connect\|transfer\|disabled\|URL] [--address ADDR]... [--parallel N] [--reconnect DUR] [--dial-retries N] [--dht yes\|no] [--dns yes\|no] [--mdns yes\|no] [--pq-key-exchange prefer\|require]` | Add a server: a name for the `EndpointId` of a daemon you connect to. For an existing name, change the id and the keys given. Keys not given stay as they are. Prints `NAME: ID`, or `NAME: OLD -> NEW` when the id changed. |
| `irsync server remove NAME` | Remove a server. Grants never name servers, so none can stop it. |
| `irsync server rename OLD NEW` | Rename a server. It keeps its place, keys and comments. Refused, with nothing changed, when `OLD` is no server, `NEW` is not a valid name or `NEW` is a server already. Only the config file changes: scripts and commands that use `OLD` keep using it. |
| `irsync server list [-v]` | One `NAME: ID` line per server, then one indented `key = value` line per other key. With `-v`, the id is followed by a space and the same id in z-base-32, the spelling that the name of the daemon's DNS record uses. |

The flags of `server add` set the keys of the server's table; see
[Configuration](configuration.md#servers) for what each does. `--address`
replaces the stored list and may be repeated. `--dht`, `--dns` and `--mdns` take
`yes` or `no` (also `true` or `false`): they store the setting, where a sync's
`--no-dht`, `--no-dns` and `--no-mdns` turn a lookup off for one run. `--pq-key-exchange require` refuses this
server when it does not offer post-quantum key exchange.

## client

| Command | Effect |
| --- | --- |
| `irsync client add NAME ID` | Add a client: a name for the `EndpointId` a machine has as a client (the `client` line of `irsync id list` on that machine). For an existing name, change the id; grants that name it then apply to the new id, and a note on stderr says so. Prints `NAME: ID`, or `NAME: OLD -> NEW` when the id changed. |
| `irsync client remove NAME [-f]` | Remove a client. Refused while a grant names it, and the error lists where: without the client those grants would match nobody. A grant written as the `EndpointId` counts as naming the client, unless another client has the same id. `-f`/`--force` removes those grants, then the client. |
| `irsync client rename OLD NEW` | Rename a client, and every grant that names it: in every export. Its `all_exports`, `all_paths` and `admin` stay with it. A grant written as the `EndpointId` counts as naming the client. The client keeps its place and comments. Refused, with nothing changed, when `OLD` is no client, `NEW` is not a valid name or `NEW` is a client already. Only the config file changes. |
| `irsync client set NAME KEY=VALUE...` | Set the server-wide rights of a client. `KEY` is `all_exports`, `all_paths` or `admin`, and `VALUE` is `rw`, `ro` or `none` (`none` removes the right). Give several pairs to change them together: if one is wrong, nothing changes. `irsync client set myclient all_paths=rw` lets `myclient` reach any path this account can. Prints the client's rights afterwards. See [Rights on a client](configuration.md#rights-on-a-client). |
| `irsync client list` | One `NAME: ID` line per client, followed by `all_exports=VALUE` `all_paths=VALUE` and `admin=VALUE` for each right it has. |

A server and a client may have the same name; the two commands do not touch each other's
entries.

## export

| Command | Effect |
| --- | --- |
| `irsync export add NAME:PATH [--read-only] [--index-at-start] [--fsync]` | Export a directory under `NAME`. For an existing name, change its path and turn the flags given on; its other settings and its grants stay. Prints the daemon's `EndpointId` on stdout. Without a daemon key it makes none, adds the export all the same, and says on stderr to run `irsync id add daemon`. |
| `irsync export add PATH [--read-only] [--index-at-start] [--fsync]` | The same, named after the directory's last component. |
| `irsync export set NAME KEY=VALUE...` | Set an export's settings. `KEY` is `read_only`, `index_at_start` or `fsync`, and `VALUE` is `true` or `false`. Give several pairs to change them together: if one is wrong, nothing changes. Prints the export's settings afterwards. |
| `irsync export rename OLD NEW` | Rename an export. Its path, settings and grants stay, and so does its place in the file. Refused, with nothing changed, when `OLD` is no export, `NEW` is not a valid export name or `NEW` is an export already. Clients then name it `NEW` in `HOST:PATH`. |
| `irsync export remove NAME` | Stop exporting a directory. Its grants go with it. |
| `irsync export list` | One block per export: `NAME: PATH`, then `read_only`, `index_at_start` and `fsync` when set, then its grant lines. |

`export add` joins a relative `PATH` onto the working directory, expands a
leading `~` (`irsync export add photos:~/Photos` exports the folder
`Photos` in the home directory), and requires an existing directory. The text before the first `:` is a name only
when it has no `/`. `--read-only` sets `read_only`, which refuses pushes from
everyone; `--index-at-start` sets `index_at_start`, which hashes the export's
files into its index whenever the daemon starts; `--fsync` sets `fsync`, which
flushes every file pushed into the export to disk. A flag left out leaves the
setting alone; to turn one off, use `irsync export set NAME KEY=false`. To
hash the files once, now, run `irsync index --export NAME`. See
[Seed the index](../how-to/seed-the-index.md).

An export never holds irsync's own files: the folder of the config file,
the folders of the keys and the state directory. `export add` refuses a
folder that holds one of them, and one inside the state directory, and
names the folder in the way. Links are followed first, so a link to one
of them is refused too. That rules out the home directory and `/`:
export the folders inside them instead. The same goes for a path changed
with `irsync config set` or sent by a remote admin. An export written into
the file by hand that breaks the rule is not served; the daemon logs
which one and serves the rest.

In a container (`IRSYNC_CONTAINER=1`, as the image sets it), an export
must also lie on a folder mounted from outside the container: a volume or
a host folder. `export add` refuses any other folder, since its files
would be lost when the container is replaced. Mount the folder first,
such as `-v /srv/photos:/data/photos`, then export `/data/photos`.

## grant

| Command | Effect |
| --- | --- |
| `irsync grant add EXPORT WHO [--ro]` | Grant `WHO` read-write access to `EXPORT`, or read-only access with `--ro`. An earlier grant of the same peer there is replaced. For every export or any path, use `irsync client set`; `grant add all` is refused, with a hint. |
| `irsync grant remove EXPORT WHO` | Remove `WHO`'s grant on `EXPORT`. `irsync grant remove all WHO` removes `WHO` from every export's own list. It leaves their `all_exports`, `all_paths` and `admin` alone, and says so when `WHO` still has one; those go with `irsync client set`. `irsync grant remove EXPORT all` empties an export's grants. |
| `irsync grant list` | Every grant: an `all_exports:` block, an `all_paths:` block, an `admin:` block (the clients that hold each right), then one block per export. |
| `irsync grant list EXPORT` | One export's grants. `all_exports`, `all_paths` and `admin` list the clients that hold that right. |
| `irsync grant list WHO` | What one peer may reach: `all_paths: rw` or `all_paths: ro` and `admin: rw` or `admin: ro` first when it has those rights, then one `NAME: rw` or `NAME: ro` line per export, marked `(all_exports)` when the access comes from `all_exports` and `(read_only export)` when a read-write grant is capped by `read_only`. |

A client paired over ssh is listed by its host name, which `irsync pair` saved
in `[clients]`.

`WHO` is a client name, an `EndpointId`, a pasted `ssh-ed25519 AAAA...` public key
line, or the path of a `.pub` file holding one. A key's comment is kept as a
TOML comment at the end of the entry's line. Removing the grant removes that
comment; comment lines above it stay. A peer that `[clients]` has a name for is stored
by that name, however it was named. A server name is not a `WHO`. There is no open access: `all` and `*` are
refused as `WHO` in `grant add`.

### Reserved words

The words `all`, `all_exports`, `all_paths` and `admin` are reserved: no
export has one of them as its name.

## id

| Command | Effect |
| --- | --- |
A machine has up to three identities, each a key file: `client`, the key it
connects to servers with, `daemon`, the key its daemon serves with, and
`web-admin`, the key the web admin panel manages that daemon with (see
`irsync setup --web-admin`). `NAME` is one of these words.

| Command | Effect |
| --- | --- |
| `irsync id list [-v] [--identity FILE] [--passphrase-file PATH]` | Print one line per identity this machine has, the client's first: `client`, `daemon` or `web-admin`, a space, then its `EndpointId`. With `-v`, a space and the same id in z-base-32 follow, as in `server list -v`. Makes no key: with none, it prints nothing and says on stderr how to make one. |
| `irsync id add [-f] [NAME] [--passphrase-file PATH]` | Make identity `NAME` (default `client`): a new Ed25519 key at its configured path (for the client's, `--identity FILE` when given), with the public key beside it as `.pub`. Prints its line as `id list` does. Refuses when the identity exists, unless given `-f`/`--force`. With `--passphrase-file`, the private key is written encrypted with the passphrase on the first line of that file (its line ending, LF or CR+LF, is not part of it). A file that is missing or empty is an error and nothing is written. `IRSYNC_PASSPHRASE` does not encrypt a new key. |
| `irsync id set NAME KEYFILE` | Copy the private key `KEYFILE` into place as identity `NAME`, replacing the one there, and write its `.pub`: to move an identity from another machine or a backup. The file is copied as it is, so an encrypted key stays encrypted; it is read first, with its passphrase if it has one, and a file that is no Ed25519 key changes nothing. Prints its line as `id list` does. |
| `irsync id remove -f NAME` | Delete identity `NAME`: its key and `.pub` file. Without `-f`/`--force` it only says what it would delete. |

Two older commands still work, for scripts, but are no longer in the
help. `irsync id show` prints an identity under a `client:` or `daemon:`
label, with its public key line and `EndpointId`. `irsync id generate` makes a key as `id add` does,
or at a path of your choice, and prints its public key line and
`EndpointId`. Run either with `--help` for its options.

irsync makes a key only when you ask: `irsync id add` for the client's,
`irsync id add daemon` for the daemon's. A sync, a listing, `remote`,
`id show` and the daemon stop when their key is missing, write nothing, and
say which of the two to run (with `--passphrase-file PATH` when you gave
one). `irsync pair` is the exception: it sets a pairing up, so it makes the
client's key when there is none, and the daemon's key on the server.

Where the client's key is: see
[Configuration](configuration.md#identity-and-state). `--identity FILE`
names it for one command. To use a key you already have, such as
`~/.ssh/id_ed25519`, copy it in with `irsync id set client KEYFILE`.
Replacing or removing a key is permanent: every grant made for the old key
stops working.

## config

| Command | Effect |
| --- | --- |
| `irsync config get KEY` | Print a key: a bare scalar, one array element per line, or a table's keys as `key = value` lines, all as the file holds them (a path's `~` is not expanded). An unset key prints its default; a key with no value and no default prints nothing and exits 1. |
| `irsync config set KEY VALUE...` | Set a key in its type: `true` or `false`, an integer, a duration such as `30m`, a path, a URL, an `EndpointId`. An array key takes one `VALUE` per element, and none for an empty array. Tables are created as needed. |
| `irsync config remove KEY` | Remove a key, or a whole table (`irsync config remove servers.myserver`). A table left empty goes with it. Removing a client this way is refused while a grant names it, as with `client remove`. |
| `irsync config list` | Every key the file sets, as `dotted.key = value`, in the order the file is written in: the tables in a fixed order, and each table's keys in a fixed order. |

These keys have no default: the tables themselves, `defaults.relay` and
`daemon.relay` (`connect`), `daemon.debug_addr` (off),
`telemetry.otlp_endpoint`, every key of a server (each falls back to
`[defaults]`'s), every key of a client, and an export's `path`, `rw` and
`ro`. An export's flags, such as `read_only`, default to `false` for an
export that exists.

`KEY` is a dotted path such as `daemon.listen` or `servers.myserver.relay`. A client has the keys `clients.NAME.client_id`, `all_exports`, `all_paths` and `admin`. `config_version` can be read but not set.
Quote a segment that holds a dot: `exports."www.example.com".path`. An unknown
key is an error.

`config` writes what you say; the nouns know what you mean. `export add` joins
a relative path onto the working directory and checks that the directory
exists, and `grant add` reads a pasted key line or a `.pub` file. In contrast,
`irsync config set exports.photos.path ./x` is refused, because the file wants
an absolute path, and `irsync config set exports.photos.rw ~/myclient.pub`
writes that string as a grant entry that matches nobody.

## show

```text
irsync show [--redacted[=yes|no]] [--identity FILE]
            [--passphrase-file PATH]
```

Prints the config file's path, the client's `EndpointId` and public key line,
the daemon's `EndpointId`, the servers as `server list` prints them under
`servers:`, the clients (with their rights) as `client list` prints them under
`clients:`, and the exports as `export list` prints them under `exports:`. `show` generates
the client's key if it does not exist yet, but never the daemon's: without
one it prints `daemon identity: none`.

`show` hides private details by default, so its output is safe to paste. A
server, client or export name becomes `server-1`, `client-1` or `export-1`.
A folder becomes `<root-1>`, and your home folder becomes `~`. An id is cut to
its first 8 characters and `…`, and a public key line becomes `<hidden>`. The
host name, the user name and the user id become `<host>`, `<user>` and
`<uid>`. An address, a URL or an ssh target becomes `<set>`. The output ends with the line `Private details are hidden
(names, paths, ids, host and user); --redacted=no shows them.`

`--redacted=no` shows the real values and leaves the line out. A script that
reads the output of `show` needs it. `--redacted` alone means `--redacted=yes`.

`show` does not ask for the passphrase of an encrypted client key: it reads
only the public half. It still refuses a key file that other users can read.

### Reporting a problem

`irsync show --debug` prints a full report of the install. It is not in
`--help`. Paste its output into an issue. It holds these groups:

- the irsync build, and the binary (its path and SHA-256);
- `PATH`, the config file and every key in it;
- the client's and the daemon's identity, and the state directory;
- the daemon lock and the user service (systemd or launchd);
- the index files, the environment and the system.

It changes none of your files, keys or settings, and asks no question.
Reading an index may leave SQLite's `-shm` and `-wal` files beside it. It
counts every row of every index, so on a large index it can take a few
seconds. It hides private details like plain `show` does, and `--redacted=no`
shows them. Look at the report before you paste it if you have set
`--redacted=no`.

`irsync show --debug=json` prints the same report as JSON, for tools. It
starts with `"format": 1`, which changes when the layout does, and `"redacted"`,
which says whether details are hidden. The closing line goes to stderr, so
stdout stays JSON.

# ADR-0003: Work without a config file, and keep all settings in one irsync.toml

- **Status:** Accepted
- **Date:** 2026-10-17
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-engine`, `irsync-cli`, `irsync-proto`, `area:client`, `area:daemon`
- **Issues:** [#31](https://github.com/irsync-dev/irsync/issues/31), [#33](https://github.com/irsync-dev/irsync/issues/33), [#37](https://github.com/irsync-dev/irsync/issues/37), [#38](https://github.com/irsync-dev/irsync/issues/38), [#202](https://github.com/irsync-dev/irsync/issues/202), [#203](https://github.com/irsync-dev/irsync/issues/203), [#245](https://github.com/irsync-dev/irsync/issues/245), [#275](https://github.com/irsync-dev/irsync/issues/275), [#284](https://github.com/irsync-dev/irsync/issues/284), [#293](https://github.com/irsync-dev/irsync/issues/293), [#300](https://github.com/irsync-dev/irsync/issues/300), [#394](https://github.com/irsync-dev/irsync/issues/394), [#489](https://github.com/irsync-dev/irsync/issues/489)
- **Pull requests:** [#49](https://github.com/irsync-dev/irsync/pull/49), [#52](https://github.com/irsync-dev/irsync/pull/52), [#61](https://github.com/irsync-dev/irsync/pull/61), [#68](https://github.com/irsync-dev/irsync/pull/68), [#87](https://github.com/irsync-dev/irsync/pull/87), [#165](https://github.com/irsync-dev/irsync/pull/165), [#201](https://github.com/irsync-dev/irsync/pull/201), [#215](https://github.com/irsync-dev/irsync/pull/215), [#258](https://github.com/irsync-dev/irsync/pull/258), [#272](https://github.com/irsync-dev/irsync/pull/272), [#278](https://github.com/irsync-dev/irsync/pull/278), [#290](https://github.com/irsync-dev/irsync/pull/290), [#296](https://github.com/irsync-dev/irsync/pull/296), [#309](https://github.com/irsync-dev/irsync/pull/309), [#454](https://github.com/irsync-dev/irsync/pull/454), [#508](https://github.com/irsync-dev/irsync/pull/508)
- **Supersedes:** none

This record was written after the fact, on 2026-12-10. It is built from the
"Addressing and configuration" section of the first design
(`docs/superpowers/specs/2026-10-17-irsync-design.md`) and from three later
design specs: `2026-10-23-zero-config-cli-design.md`,
`2026-10-28-single-config-design.md` and
`2026-11-22-config-message-and-server-client-split-design.md`. Those files no
longer exist; they are named here as history. The record covers where
irsync's configuration lives and how it is shaped, from the first design to
the file as it is today.

## Summary

irsync works on both machines without a config file: every key has a default,
keys are generated when missing, and commands write what has to be written.
All settings, servers, clients, exports and grants live in one file,
`irsync.toml`, which irsync edits itself (`irsync config` and the management
commands) and which the daemon reads again for every connection. In memory
the config is one protobuf message that also carries the file's comments; a
reader fills it, a writer builds the file from it, and nothing else knows the
file's layout.

## Context

The first design (2026-10-17) copied its two models. The client had a file in
ssh_config syntax. The daemon had a TOML file like rsyncd's, with *modules*.
A separate `authorized_keys` file said who may connect (that part is in
[ADR-0002](ADR-0002-peer-identity-and-grants.md)).

Six days later that did not work end to end. The spec of 2026-10-23 lists
what a new user ran into:

- `irsync keygen` wrote a key the client never looked for.
- `irsync daemon` without a config died on a missing `authorized_keys`, with
  an error that named no file.
- A module could only be declared, and a key only authorised, by editing two
  files in two syntaxes.
- The first design promised a daemon that starts from the command line
  alone. That never landed.

Three more pressures followed, each with its own date:

- 2026-10-28: the three files of the 2026-10-23 design cost three path flags
  on every command, a `$F` recipe in the daemon guide, a three-file `show`,
  and a standing "which file" question. The maintainer wanted every piece of
  configuration editable by irsync itself, in the spirit of `git config`. One
  dotted key namespace only makes sense over one file.
- 2026-11-22: one `[hosts.ALIAS]` table did two jobs
  ([#202](https://github.com/irsync-dev/irsync/issues/202)). It named a server to dial (`endpoint_id` and the dial keys)
  and a client that grants are for (`client_id`, added in [#68](https://github.com/irsync-dev/irsync/pull/68) and
  [#87](https://github.com/irsync-dev/irsync/pull/87)). A grant that named an alias used `client_id` and fell back to
  `endpoint_id`, so a daemon's id could end up granted as if it were a
  client.
- Also 2026-11-22: the file was read into typed structs by one piece of
  code and edited as TOML text by another ([#245](https://github.com/irsync-dev/irsync/issues/245)). A change of layout
  had to be made in both, and the split of `[hosts]` would not be the last
  one: [#203](https://github.com/irsync-dev/irsync/issues/203) was to add an admin right.

Throughout, irsync had no users. Each spec says so, and each change was free
to break the files, flags and wire protocol that came before it.

### Requirements

From the goals and anti-goals of the specs:

- Must: a first sync works with no config file on either machine. A missing
  file is the same as an empty one.
- Must: every command that needs a key generates it when it is missing, says
  so once, and prints the public identity. A key is generated only when the
  file is missing. An unreadable or encrypted key is an error that names the
  path, never a reason to make a new one.
- Must: exports, grants and names for peers are managed by commands, and the
  daemon honours a change on the next connection, without a restart. The
  daemon never serves a stale view after a grant changes.
- Must: a loopback setup, client and daemon in one account on one machine,
  works by default.
- Must: every error about a file names the file.
- Must: irsync writes nothing into the file that the user did not ask for.
  Defaults stay implicit.
- Must: a broken file fails closed for the daemon. No fallback to an
  earlier copy.
- Must (from 2026-10-28): every key can be read and written by irsync, and
  every write is checked by the same parser that loads the file.
- Must (from 2026-11-22): no config key and no command mixes a dialled
  identity with a granted one.
- Must (from 2026-11-22): no comment is lost by an edit.
- Must (from 2026-11-22): a later layout change touches the message, the
  reader and the writer, and nothing else outside `config/`. There is no
  second place that knows the file layout.

### Out of scope

- Who may connect, the grant rules, names instead of raw ids in grants, the
  rights `all_exports`, `all_paths` and `admin` on a client entry, and where
  the client's key is looked up:
  [ADR-0002](ADR-0002-peer-identity-and-grants.md).
- The command grammar (`server`, `client`, `export`, `grant`, `id` as nouns
  with verbs) and the `HOST:PATH` operand syntax:
  [ADR-0021](ADR-0021-command-grammar-and-operands.md).
- What the daemon does on SIGHUP with a changed `[daemon]` table:
  [ADR-0022](ADR-0022-daemon-reload-and-no-root.md).
- The meaning of the relay and lookup keys (`relay`, `dht`, `dns`, `mdns`):
  [ADR-0009](ADR-0009-discovery-relays-and-isolated-networks.md).
- How `irsync pair` writes server and client entries over ssh:
  [ADR-0011](ADR-0011-pairing-and-first-use-over-ssh.md).
- Changing the config of a remote server:
  [ADR-0037](ADR-0037-admin-service.md).
- Non-goals named in the specs and still true: scopes like git's `--system`,
  `--global` and `--local` (one file, one scope); glob patterns and negation
  in names (the old `Host nas-*`, `Host !x`); anonymous or open exports;
  deriving an identity from an ssh-agent key, or agent-held or hardware
  keys; trust-on-first-use pairing and pairing codes; a "list every key
  with its default" command; keeping a hand-made file layout through a
  save.
- "Windows" was a non-goal on 2026-10-23. The port came later:
  [ADR-0010](ADR-0010-windows-port-and-platform-crate.md).

## Options considered

Only the 2026-11-22 design recorded a full set of options. For the first
design (ssh_config and `irsyncd.toml`), for the three-file layout and for
the merge into one file, alternatives were not recorded at the time, beyond
the single points noted under each decision below.

### How to keep old layouts readable and comments alive (2026-11-22)

Three ways were on the table.

#### Option 1: Text-level steps

Each old version is one function that rewrites the parsed TOML document to
the next layout. The TOML library carries the comments.

- **Good:** exact comment placement. Old versions never need touching again.
- **Bad:** the TOML document stays the real config, and the message is only
  a view of it.
- **Cost to build:** not recorded.
- **Cost to reverse:** not recorded.

#### Option 2: Frozen readers, comments copied by origin

Readers fill the message and note where each entry came from. The writer
copies comments from the old file.

- **Good:** not recorded.
- **Bad:** comment placement is a guess at the edges.
- **Cost to build:** not recorded.
- **Cost to reverse:** not recorded.

#### Option 3: Comments live in the message (picked)

Readers fill values and comments. One writer builds the file. Old readers
are plain snapshots.

- **Good:** the message is the only place the config lives.
- **Bad:** hand-made layout is not kept.
- **Cost to build:** the management commands are rewritten to edit the
  message instead of TOML text.
- **Cost to reverse:** not recorded.

The maintainer picked option 3: "the message is the only place the config
lives".

## Decision

The decisions follow in time order. Each says what holds today.

### 1. The first design: ssh_config for the client, modules for the daemon (2026-10-17)

The first design decided:

- **Daemon modules.** As in rsyncd, the daemon exports named modules, each
  rooted at a path, with optional per-module settings (read-only, uid/gid
  mapping, max connections). Clients address
  `<destination>:<module>/<path>`. Nothing outside a module root is
  reachable. A symlink inside a module that points outside it is
  transferred as a symlink and never followed.
- **Client config** at `~/.config/irsync/config` (`$IRSYNC_CONFIG` or `-F`
  to override), in ssh_config syntax and semantics: `Host` blocks that match
  with `*`, `?` and `!`; for each option the first matching value wins. Keys
  were `EndpointId`, `IdentityFile`, `Relay`, `Parallel` (32) and
  `Reconnect` (24h). A raw `EndpointId` could stand in for a name.
- **Daemon config** at `/etc/irsync/irsyncd.toml` or
  `~/.config/irsync/irsyncd.toml` (or `--config`), in TOML: `identity`,
  `authorized_keys`, `state_dir`, a `[discovery]` table (`dht`, `dns`,
  `mdns`) and `[modules.NAME]` tables with `path` and `read_only`.
- The daemon prints its `EndpointId` on start and on `irsync daemon
  --show-id`.

All of this was replaced on 2026-10-23, except three things that still
hold: a named, rooted share is the unit of access; nothing outside it is
reachable; a raw `EndpointId` works where a name does.

### 2. Zero-config defaults (2026-10-23)

We decided that irsync works end to end with no config file. The fix had
three parts.

**Identities appear on their own.** There are two keys, a client identity
(`~/.config/irsync/id_ed25519`) and a daemon identity
(`~/.config/irsync/daemon_ed25519`). Each is generated the first time a
command needs it, at whichever path is in effect: the default, the
configured one or `--identity`. The daemon already did this for its
configured path, and the stress harness and several tests relied on it; the
client gained the same rule. The key is an unencrypted OpenSSH Ed25519 key
with mode 0600 and a `.pub` beside it, and one line on stderr names the
file. No key is ever generated over an existing one. Because the two
identities differ, a daemon and a client in one account have distinct
`EndpointId`s and can talk to each other. Per-host `identity_file` was
dropped: one client identity per account.

**Three optional files.** Settings moved to
`~/.config/irsync/irsync.toml`, with a `[client]` table (the old `Host *`
block) and a `[daemon]` table. Names for remote identities moved to
`hosts.toml`, with the alias as the table name and exact match only. What
the daemon shares, and with whom, moved to `exports.toml`. A missing file
was the same as an empty one. The ssh_config-style client file, `-F`,
`$IRSYNC_CONFIG`, the `/etc/irsync` lookup, `irsyncd.toml` and the
`authorized_keys` file went away. Every command took `--config PATH` and
`--hosts PATH`; the daemon and the management commands also took
`--exports PATH`. A sync resolved each setting from the command-line flag,
then the alias's table, then `[client]`, then the built-in default.
Unknown keys anywhere were an error naming the file, the table and the key.

**Commands that edit the files.** Top-level `add`, `remove`, `allow`,
`revoke` and `host` wrote the hosts and exports files, and `show` and `id`
printed what the files and the keys held, so the user never had to open
them. They wrote atomically (a temporary file in the
same directory, then a rename), because a daemon may be reading at the same
moment. `add` and `allow` wrote only the keys they set. The in-place editor
was the `toml_edit` crate, which keeps comments and formatting; it was the
one new dependency.

The simple case was then two strings copied by hand, one in each direction,
and nothing typed into a file.

Other calls of that day:

- **The daemon starts with no export.** It logs a warning that names the
  file and keeps running, since a command can add an export without a
  restart. A file that does not parse is fatal at startup, naming the file
  and the line.
- `--foreground` was removed. It never did anything.
- `~/.ssh/id_ed25519` was no longer a default. This was reversed on
  2026-10-29 (was R33 in `IRSYNC_DECISIONS.md`): it is consulted again,
  after the irsync key and before one is generated. See
  [ADR-0002](ADR-0002-peer-identity-and-grants.md).
- Picking up changes to the daemon's own settings without a restart was a
  non-goal. Only exports and grants were live. This was amended on
  2026-10-29: SIGHUP applies them, see
  [ADR-0022](ADR-0022-daemon-reload-and-no-root.md).
- The stress harness kept using explicit paths for its config files and
  keys.

The spec recorded who made which call. The maintainer's: one default config
file for client and daemon settings; a separate exports file; both
optional; custom paths on every command; separate client and daemon
identities, both generated without asking; management commands at the top
level (`irsync add`), not under `daemon`; the rename to exports; the
per-connection read; no identity from ssh-agent signatures; `host add` and
`host remove`; aliases in a separate `hosts.toml`; the name `irsync.toml`.
The designer's, "open to change": TOML with `[client]` and `[daemon]`
tables; exact alias names only; the name `exports.toml`; dropping `-F`,
`$IRSYNC_CONFIG` and the `/etc/irsync` lookup; `~/.ssh/id_ed25519` no
longer a default; failing closed on a broken file; generating a missing
identity at any path in effect; lazy indexes; the `Authorizer` as a
snapshot source.

**True now.** Zero-config, the two generated identities, the missing-file
rule, the unknown-key errors, the atomic save and the warning for a daemon
with no export all hold. Two of the three files are gone (decision 4). The
top-level `add`, `remove`, `allow` and `revoke` were replaced on
2026-10-28 by nouns with verbs
([ADR-0021](ADR-0021-command-grammar-and-operands.md)). `[client]` is now
`[defaults]`, and the client's key is `[defaults] identity` (decision 8).
`irsync show` still exists. There is still no `/etc` lookup
(`book/src/how-to/run-the-daemon.md` says so).

### 3. Exports, not modules (2026-10-23)

We decided that the thing a daemon shares is an *export*, as in NFS. The
word *module* went away everywhere: CLI help, config keys, the file, log
lines, docs, error messages, Rust identifiers and the wire protocol
(`Hello.module` became `Hello.export`, `NO_SUCH_MODULE` became
`NO_SUCH_EXPORT`). The address kept its form, `<host>:<export>/<path>`.

Why the word was changed was not recorded beyond "as in NFS".

Amended 2026-10-28: the address became `HOST:PATH`, resolved on the daemon
(an export name, a home-relative path or an absolute one), and
`Hello.export` and `NO_SUCH_EXPORT` went away again. That story is in
[ADR-0021](ADR-0021-command-grammar-and-operands.md).

**True now.** Exports are `[exports.NAME]` tables in `irsync.toml`. An
export's `path` is absolute; `export add` makes it so when it writes. The
key `warm_index` of that design is now `index_at_start`.

### 4. The daemon reads the file on every connection (2026-10-23)

We decided that on every accepted connection, after the QUIC handshake has
proved the peer's `EndpointId` and before any stream is touched, the daemon
reads and parses the hosts and exports files afresh from disk.

- If a file cannot be read or parsed, the daemon logs the error at `warn`,
  closes the connection with the "unauthorized" close code, and keeps
  serving. It does not crash and does not fall back to an earlier copy. A
  missing file is empty, not an error. The reason given: a half-written or
  broken file must fail closed, and the commands write atomically, so this
  is rare.
- A grant entry that resolves to nobody is logged at `warn` and matches
  nobody.
- The `Authorizer` trait changed shape. One call returns a snapshot that
  holds the export definitions and the grants, so authorisation and export
  lookup never see two versions of the file. The file-backed
  implementation reads on each call. The in-memory one
  (`MemoryAuthorizer`, for tests) holds a fixed snapshot.
- Performance was judged, not measured: the files are small and a
  connection is rare (one per session, plus reconnects), so a read and
  parse per connection is "well under a millisecond and needs no caching".

Indexes had been opened for every module at startup. With live exports:

- Index handles are cached by export **path** and opened on first use. Two
  exports with the same path share one index.
- The hourly GC task and the one-time index warm-up start when an export's
  index is first opened.
- An export removed from the file keeps its open index and GC task until
  the daemon restarts; it merely cannot be connected to. The spec calls
  this harmless and says it keeps the design simple.
- The warm-up key is read when the export is first opened; a later change
  takes effect at restart.

**True now.** `FileAuthorizer` in `crates/irsync-daemon/src/authz.rs` calls
`Config::load` on every `snapshot`, and "errors fail closed" is the trait's
contract. It reads the whole of `irsync.toml` (decision 5). The typed view
is parsed without the comment pass, because of this per-connection read
(`crates/irsync-engine/src/config/file.rs`). The index itself is in
[ADR-0005](ADR-0005-session-index-and-gc.md).

### 5. One file, irsync.toml (2026-10-28)

We decided that one file holds everything: the settings, the host aliases,
the exports and the grants, in the tables they already used. irsync edits
exactly one file, `irsync.toml` by default or whatever `--config` names.
`--hosts` and `--exports` went away from every command.

The three-file split had been chosen "for tidiness and as the hot-reload
boundary". It lost to the costs named in Context.

Details of that day:

- **Split files were still read.** When `hosts.toml` or `exports.toml` sat
  beside the config file, it held its tables and `irsync.toml` must not: a
  table in both was an error naming both files. Each table had exactly one
  home, so there was never a question of precedence. An editing command
  whose table lived in a split file refused and changed nothing. People
  who kept the files apart edited them by hand; "that is the deal".
- **No automatic migration.** No users yet; the README said to
  concatenate, and `show` said which files were read.
- **No renames.** No setting changed its name, type, default or meaning.
- **One strict loader.** `Config::load` validates every table it finds, for
  every command. A pure client with a broken `[exports]` table cannot sync
  until it is fixed, and a daemon with a broken `[client]` table refuses
  peers. This widens the blast radius of a typo in the client's table to
  the daemon's accept path. It was accepted on purpose: a config file
  either parses or it does not, and the error names the file, table and
  line. The alternative, per-table laziness, lost because it "would let a
  machine run for weeks with a table it never reads silently wrong".
- The daemon still re-reads the whole file on every connection and fails
  closed on any error in it.

**Amended 2026-11-16** ([#49](https://github.com/irsync-dev/irsync/pull/49), decided in [#37](https://github.com/irsync-dev/irsync/issues/37)): `hosts.toml` and
`exports.toml` are no longer read at all. `irsync.toml` is the only config
file. A split file beside it only caused a warning on stderr. The upgrade
note of that pull request: ignored exports mean nothing is served, and
ignored hosts mean grants by name match nobody, so "access is lost, never
gained". The warning itself was removed on 2026-11-25 ([#296](https://github.com/irsync-dev/irsync/pull/296)).

**True now.** One file, one loader, strict for every command. The path is
`~/.config/irsync/irsync.toml`, or `$XDG_CONFIG_HOME/irsync/irsync.toml`
(honoured since [#309](https://github.com/irsync-dev/irsync/pull/309)), or `%APPDATA%\irsync\irsync.toml` on Windows.
`--config` is a global flag, accepted before or after any command
([#31](https://github.com/irsync-dev/irsync/issues/31), [#61](https://github.com/irsync-dev/irsync/pull/61)).

### 6. irsync config get, set, unset and list (2026-10-28)

We decided to add a `config` noun that reads and writes any key, so that no
configuration needs a hand edit. `KEY` is a dotted TOML path, such as
`daemon.listen` or `exports.photos.read_only`.

- **`get`** prints a scalar bare, an array one element per line (as `git
  config --get-all` does), and a table as `KEY = VALUE` lines. An unset
  settings key that has a default prints the default. A key with no value
  and no default prints nothing and exits 1, like git. An unknown key is an
  error. One point was revised at the branch review the same day: the first
  text had the unset `[client]` keys exit 1; they print their effective
  defaults instead.
- **`set`** reads the value in the key's type. For an array key every
  `VALUE` is one element, and no value writes an empty array. A single TOML
  literal for an array was the form not chosen. A table key cannot be set.
  Tables are created on demand. The write is checked by loading the edited
  document with the full parser before anything touches the disk; a bad
  value leaves the file unchanged.
- **`unset`** removes a key, or a whole table. Removing what is not there
  is an error. Since 2026-12-15 it is called `remove`, with `unset` as an
  alias ([ADR-0021](ADR-0021-command-grammar-and-operands.md), decision 8).
- **`list`** prints every key the file sets, as `KEY = VALUE` in TOML
  spelling.
- **`config` writes what you say; the nouns know what you mean.** `config
  set` is the low-level tool, as `git config` is. It checks the key's type
  and what the file parser checks, and nothing more. The nouns keep their
  conveniences: `export add` joins a relative path onto the working
  directory, expands `~` and requires the directory to exist; `grant add`
  accepts a pasted key line or a `.pub` file. So `config set
  exports.photos.path ./x` is refused, and `config set exports.photos.rw
  ~/laptop.pub` writes a grant entry that matches nobody, as a hand edit
  would. (The designer's call; the reviewer asked.)
- **Names with dots.** `KEY` is parsed with TOML's key grammar, so a
  segment with a dot is quoted: `exports."www.example.com".path`. `list`
  quotes such segments the same way, so its lines round-trip into `get` and
  `set`.

**True now.** All four verbs exist, in
`crates/irsync-daemon/src/manage/config.rs`, and work on the config message
(decision 7). The known keys, their kinds and their defaults are one table,
`KEYS` in `crates/irsync-engine/src/config/keys.rs`, which also drives the
reader's unknown-key check. `config list` now prints in the writer's fixed
order, not the file's ([#258](https://github.com/irsync-dev/irsync/pull/258)). `config_version` can be read but not
set. `book/src/reference/management.md` is the reference.

### 7. The config is one message, with a reader and a writer (2026-11-22)

We decided ([#245](https://github.com/irsync-dev/irsync/issues/245), [#258](https://github.com/irsync-dev/irsync/pull/258), merged 2026-11-23) that the config is
defined as a protobuf message, and that the message is the only place the
config lives. A reader fills it from the file. Everything else works from
it. A writer builds the file from it. This was stage 1 of two; the layout
did not change in it.

The maintainer's decisions, as the spec recorded them:

- The message is protobuf for consistency with how the rest of irsync
  defines its data. It is an in-memory form. It is not for sending over
  the wire, and it was not shaped for [#203](https://github.com/irsync-dev/irsync/issues/203).
- When the layout changes, the message definition changes, and the reader
  of the old layout is snapshotted as `legacy_vX` and fills the new
  message.
- Comments in the file must survive, across edits and across versions. So
  the message carries the comments too.
- A file that does not load cannot be repaired by a command. Before,
  `config unset` needed only valid TOML. The message cannot hold a wrong
  value, so such a file is fixed by hand; the error gives the line.

Rules of the message (`crates/irsync-proto/proto/irsync/config/config.proto`,
package `irsync.config`):

- It is never encoded, so its field numbers may change freely. There is no
  version in the package name: there is one definition, the current one.
- Every key that may be absent is `optional`, so "not set" and "set to the
  default" stay different. The writer writes only what is set. Defaults
  are applied in the typed view, not in the message.
- Values, not spellings: a duration is a `google.protobuf.Duration`, an id
  is 32 bytes, an enum is an enum. The writer spells them one way. Paths
  are the exception: they are kept as written, so `~` stays `~`.
- String arrays (`rw`, `ro`, `listen`, `address`, `ssh_aliases`) are
  `repeated Entry`, so a comment beside one entry stays with it. Each has a
  flag that says the key is in the file, so `rw = []` differs from no `rw`.
- Named tables are `repeated` with a `name`, not maps: the order in the
  file is kept, and a new entry goes last.
- Blank lines are kept only inside `header`, `footer` and a `tail`. The
  writer decides all others.
- Comments sit inside the entry they belong to (`above`, `trailing`, a
  table's `tail`, the file's `header` and `footer`), not in one side table
  keyed by path. A renamed or removed entry then takes its comments with
  it, with no bookkeeping. (The designer's call, different from what he
  had first told the maintainer.)

The reader kept every check and every error message of the old parser,
with the same line numbers. Comments come from a second pass over the same
text with `toml_edit`. The typed view (`Config::from_message`) expands `~`,
applies defaults and returns a `Result`: it is the check a save makes
before it writes, in place of the old "would this document load".

The writer uses a fixed order of tables and keys, one blank line between
tables, and an array on one line unless an entry has a comment. Empty
tables are not written. Keeping a hand-made layout was a non-goal: comments
and the order of entries survive, the rest is the writer's form.

What a user noticed, from [#258](https://github.com/irsync-dev/irsync/pull/258):

- The first command that edits the file rewrites it in the standard form.
  Blank lines, inline tables and dotted keys are not kept.
- Durations are respelled (`"90"` becomes `"90s"`). Paths and URLs stay as
  written.
- Removing a grant removes the comment at the end of its line. Comment
  lines above it stay.
- `config set` refuses an unknown word for an enum key itself.

One limit is named in `crates/irsync-engine/src/config/writer.rs`: when the
writer moves a table to the end of the file and that table's trailing
comment block has a blank line inside it, the part after the blank line
reads back as the file's footer. No comment is lost and the text is stable.

**True now.** This is the design in the code: `reader.rs`, `comments.rs`,
`writer.rs` and `file.rs` under `crates/irsync-engine/src/config/`, and
`ConfigLock` in `crates/irsync-engine/src/manage.rs`. Every save goes
through `ConfigLock::save`, which sets `config_version`, writes clients by
their names ([#38](https://github.com/irsync-dev/irsync/issues/38), see
[ADR-0002](ADR-0002-peer-identity-and-grants.md)), checks the typed view
and renames the lock file over the config.

One place outside `config/` still knows the keys: `slot()` in
`crates/irsync-daemon/src/manage/config.rs` maps each dotted key of `irsync
config` to its field of the message. It works on the message and never sees
TOML, so the rule that only the reader and the writer know the file's
layout holds. But a new or renamed key touches it too, so the goal "nothing
else outside `config/`" is met for the layout and not for the key list. A
test fails when a key is missing there.

### 8. [hosts] becomes [servers] and [clients] (2026-11-22)

We decided ([#202](https://github.com/irsync-dev/irsync/issues/202), [#272](https://github.com/irsync-dev/irsync/pull/272), merged 2026-11-24) to split the table in
two: `[servers.NAME]`, the machines this one connects to, and
`[clients.NAME]`, the machines this one's daemon lets in. This was stage 2,
and the first use of the snapshot step, so it also proved stage 1.

- A server has `endpoint_id` and the dial keys. Nothing in it is ever used
  for a grant.
- A client has `client_id`. Nothing in it is ever dialled. Grant lists name
  clients only.
- A server and a client may have the same name: one machine that is both.
  The rules for a valid name are the same for both.
- The writer writes `config_version = 2` as the first key.
- `irsync server` and `irsync client` replaced `irsync host`. No grant
  names a server, so `server remove` has no `--force` and `server rename`
  touches no grant. `client remove` is refused while grants name the
  client; `--force` removes them too.
- `irsync NAME:PATH` looks `NAME` up in servers only. A name that is only
  a client is treated as an unknown name: an ssh destination to set up,
  after which it is saved as a server beside the client. (The designer's
  call.)
- The ssh setup keeps two refusals: the name is already a client with
  another id; and grants still mention the name while no client entry says
  who it is, so a new client cannot inherit leftover grants. (The
  designer's call to keep the second.)

The upgrade path, as designed and shipped in [#272](https://github.com/irsync-dev/irsync/pull/272):

- An old file was to work unchanged, before and after its rewrite, and
  grant the same access both times. The maintainer decided on a silent
  conversion at the first edit, with no warning period and no refusal to
  start.
- `legacy_v1.rs` was the stage 1 reader, copied with its serde structs. It
  filled the new message. A `[hosts.N]` with an `endpoint_id` became a
  server; with a `client_id`, a client. One with only an `endpoint_id`
  that a grant named also became a client with that id, with a comment
  line saying why a daemon's id is let in: the maintainer's "keep the
  access". Dial keys on a client-only entry were dropped and named on
  stderr.
- The reader was chosen by `config_version` and by which tables the file
  had (five cases, among them an error for a file with both layouts and one
  for a higher version).
- A save that would change the file's version was refused while an older
  daemon ran that could not read it (the maintainer's decision). The
  daemon's lock records its version. Without the check, that daemon would
  have turned every client away after a harmless `grant add`. The constant
  `READS_CONFIG_V2` named the first release that reads the new form,
  `0.1.0-beta.7`.
- A hidden `irsync host` command failed and named the two new ones.

A known gap of [#272](https://github.com/irsync-dev/irsync/pull/272) was fixed the same day: tests that set no
`state_dir` looked at the daemon lock in the real default state folder
when they saved ([#275](https://github.com/irsync-dev/irsync/issues/275), [#278](https://github.com/irsync-dev/irsync/pull/278)).

**Reversed 2026-11-25** ([#296](https://github.com/irsync-dev/irsync/pull/296), round 1 of [#293](https://github.com/irsync-dev/irsync/issues/293)): the whole
upgrade path was removed, because irsync has no users yet and every later
change would otherwise have had to keep it working. Gone are
`legacy_v1.rs`, the conversion notes, the check for an older daemon before
a save, the hints for old tables and keys, and the hidden `irsync host`
command.

**True now.** `[servers.NAME]` and `[clients.NAME]` are the layout.
`CONFIG_VERSION` is 2 (`crates/irsync-engine/src/config/reader.rs`). A file
without the key is read as version 2. A higher number is an error that
says a newer irsync wrote the file; any other value is a plain error. No
old layout is read. The mechanism of a frozen `legacy_vX` reader is
designed and was proved once, but no such reader exists in the tree today.

### 9. Later changes to the file's shape (2026-11-24 to 2026-12-02)

These came after the four sources. They are listed so that the file
described above matches the file of today.

- 2026-11-24, [#284](https://github.com/irsync-dev/irsync/issues/284), [#290](https://github.com/irsync-dev/irsync/pull/290): the `[all]` table (grants for every
  export) and the `[immediate]` table moved onto the client entry as
  `all_exports` and `all_paths`. The 2026-10-28 design had said "`[all]`
  keeps its name". The rights themselves are in
  [ADR-0002](ADR-0002-peer-identity-and-grants.md).
- 2026-11-25, [#309](https://github.com/irsync-dev/irsync/pull/309), round 4 of [#293](https://github.com/irsync-dev/irsync/issues/293), renamed with no migration:
  - `[client]` is now `[defaults]`, so it is no longer one letter from
    `[clients.NAME]`.
  - The client's key moved from the top-level `identity` to `[defaults]
    identity`, matching `[daemon] identity`. `state_dir` stays at the top.
  - `[daemon.discovery]` is gone. `dht`, `dns` and `mdns` are flat keys in
    `[daemon]`, `[defaults]` and each server.
  - One `relay` key replaced `relay` plus `relay_mode`.
  - No longer silent: a server with `address` plus `relay`, `dht`, `dns`
    or `mdns` is refused, where those keys had been dropped with a debug
    log line; `parallel = 0` is refused, where it had become 1; unknown
    keys are caught in every table, at the key's line.
  - `Dial::resolve` (`crates/irsync-engine/src/config/dial.rs`) works out
    every client setting in one pass. The order is still the flag, then
    the server's table, then `[defaults]`, then the built-in default.
- 2026-12-02, [#394](https://github.com/irsync-dev/irsync/issues/394), [#454](https://github.com/irsync-dev/irsync/pull/454): with no home or app data folder,
  irsync had fallen back to `./irsync.toml` in the current directory. Now
  it runs on its defaults, and the commands that write the config refuse
  and ask for `--config PATH`.
- Some defaults moved since the specs: `parallel` was 32 and is 256;
  `reconnect` was written `24h` and is `1d`. The values are owned by
  [ADR-0024](ADR-0024-performance-and-durability-defaults.md) and
  [ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md).

## Consequences

### What gets better

- A first sync needs no file on either machine. `irsync pair`, or two
  commands by hand, write what is needed.
- There is one file to find, to back up and to name in an error.
- No setting needs a hand edit, and a hand edit is still allowed.
- A grant or an export changed by a command counts on the next connection.
- Comments survive every edit irsync makes.
- A change of layout touches the message, the reader, the writer and the
  key table. Tests hold these together.
- No key and no command mixes the id that is dialled with the id that is
  granted.

### What gets worse, or harder

- A typo in any table blocks everything that loads the file. A broken
  `[defaults]` table makes the daemon refuse every connection until it is
  fixed; a broken `[exports]` table stops a pure client from syncing.
- A file that does not load cannot be repaired by a command. It is fixed by
  hand, at the line the error gives.
- The first save rewrites the file in the writer's form. A hand-made order
  of tables, blank lines, inline tables, dotted keys and the spelling of
  durations are lost.
- The daemon parses the whole file for every connection. That it is cheap
  was a judgement in the 2026-10-23 design, not a measurement.
- An export removed from the file keeps its open index and its GC task
  until the daemon restarts (as designed on 2026-10-23).
- A new key has to be added in five places: the message, the reader's
  serde shape, the writer, the key table and `config set`'s field for it
  (`crates/irsync-engine/src/config/keys.rs` lists them).

### Risks

- **A save that changes who has access.** The 2026-11-22 design named this
  as an anti-goal. A save only respells grants (ids become client names)
  and checks the typed view before it writes; a message that would not
  load is refused and the file is left as it was.
- **Two writers at once.** A daemon adding an automatic export and a
  management command could lose each other's change. Every edit takes the
  config lock (`irsync.toml.lock`); the daemon waits up to two seconds for
  it. On Windows a lock that was still being deleted made this fail at
  times ([#489](https://github.com/irsync-dev/irsync/issues/489), fixed in [#508](https://github.com/irsync-dev/irsync/pull/508)).
- **The next layout change has no upgrade path in the tree.** The frozen
  reader was removed with the old layout. Once irsync has users, a layout
  change has to bring its own `legacy_vX` reader and, if a running older
  daemon could be locked out, the check before a save.
- **A file open to other users.** Whoever can write the config can grant
  themselves access. Since [#201](https://github.com/irsync-dev/irsync/pull/201) irsync refuses a config file that
  other users can read or write, or that belongs to another user who is
  not root, unless `unsafe_config_allowed = true`; a new file is written
  with mode 0600 and a save keeps the file's mode
  ([#165](https://github.com/irsync-dev/irsync/pull/165)).

### Open points

- The cost of the per-connection read and parse was never measured.
- The writer's footer limit described under decision 7 stands.
- On Windows the permission checks on the config file are not made yet
  (`book/src/reference/limitations.md`).
- A removed export still keeps its index handle and GC task until a
  restart, as designed on 2026-10-23. In
  `crates/irsync-daemon/src/daemon.rs` the index cache is only added to,
  and the GC loop stops only when the daemon stops. Nobody has asked for
  this to change.

## Impact

- **Users:** no config file is needed. `--config PATH` on every command;
  no `--hosts`, `--exports`, `-F` or `$IRSYNC_CONFIG`. `irsync config
  get|set|unset|list`. `irsync server` and `irsync client` in place of
  `irsync host`. A file with an unknown key, an old table or a wrong
  `config_version` is refused with the file and line.
- **Wire protocol:** none today. The config message is never sent. The
  2026-10-23 rename of `Hello.module` to `Hello.export` was undone by the
  `HOST:PATH` change of 2026-10-28
  ([ADR-0021](ADR-0021-command-grammar-and-operands.md)).
- **Stored state:** `irsync.toml` is the only config file, at layout
  version 2. Files of the earlier layouts (`irsyncd.toml`, `hosts.toml`,
  `exports.toml`, `[hosts]`, `[all]`, `[immediate]`, `[client]`) are not
  read and not converted.
- **Security:** a broken or unreadable file fails closed for the daemon. A
  key that no entry names is rejected before any protocol message is read.
  The file is refused when it is open to other users.
- **Platforms:** the default path differs per system
  (`crates/irsync-engine/src/config/paths.rs`); on Windows it is under
  `%APPDATA%\irsync`. Windows has no SIGHUP and no permission checks yet.
- **Dependencies:** `toml` for values, `toml_edit` for comments and the
  writer. Both are used for the config file only inside the config
  module, `crates/irsync-engine/src/config.rs` and `config/`.
- **Performance:** one read and parse of the file per accepted connection,
  without the comment pass. Not measured.
- **Documentation:** `book/src/reference/configuration.md` (every key),
  `book/src/reference/management.md` (`config` and the editing rules),
  `book/src/reference/files-and-state.md`, and the `irsync.toml` man page
  built from the book ([ADR-0032](ADR-0032-man-pages.md)).

## Implementation

Everything here is built. The work before 2026-11-12 predates the
project's pull requests and is in the commit history only: the three files
and the first commands on 2026-10-23, the merged parser and `irsync
config` on 2026-10-28. From then on:

- [#49](https://github.com/irsync-dev/irsync/pull/49) and [#52](https://github.com/irsync-dev/irsync/pull/52): `irsync.toml` as the only file; names in grants.
- [#61](https://github.com/irsync-dev/irsync/pull/61): `--config` as a global flag.
- [#258](https://github.com/irsync-dev/irsync/pull/258): the message, the reader and the writer (stage 1).
- [#272](https://github.com/irsync-dev/irsync/pull/272) and [#278](https://github.com/irsync-dev/irsync/pull/278): servers and clients (stage 2).
- [#290](https://github.com/irsync-dev/irsync/pull/290): `[all]` and `[immediate]` onto the client.
- [#296](https://github.com/irsync-dev/irsync/pull/296): the upgrade path removed.
- [#309](https://github.com/irsync-dev/irsync/pull/309): `[defaults]`, flat lookup keys, one `relay` key, the key
  table.
- [#454](https://github.com/irsync-dev/irsync/pull/454): no fallback to the current directory.

Where the code is, after the crate split
([ADR-0038](ADR-0038-one-job-per-crate.md)):

- the message: `crates/irsync-proto/proto/irsync/config/config.proto`;
- reader, writer, comments, key table, typed view:
  `crates/irsync-engine/src/config/`;
- the lock and the save: `crates/irsync-engine/src/manage.rs`;
- `irsync config` and the edits of clients, exports and grants:
  `crates/irsync-daemon/src/manage/`;
- the edits of servers, the respelling of grants on a save, and `show`:
  `crates/irsync-engine/src/manage/`;
- the per-connection read: `crates/irsync-daemon/src/authz.rs`.

### How we know it works

- `crates/irsync/tests/config_files.rs` pins the reader's error texts and
  line numbers. When the reader was rewritten for the message, it passed
  with one changed line, a renamed helper ([#258](https://github.com/irsync-dev/irsync/pull/258)).
- `crates/irsync/tests/config_message.rs` reads, writes and reads the
  corpus in `crates/irsync/tests/fixtures/config_corpus/`: the message is
  the same, the text is stable, no comment line is lost, and the typed
  config is equal before and after a rewrite.
- A test walks the message definition and fails when a key is missing from
  the corpus or from the `config set` key list; `full.toml` must set
  exactly the keys of the key table.
- `crates/irsync/tests/manage_config.rs`, `manage_servers.rs`,
  `manage_clients.rs`, `manage_exports.rs`, `manage_grants.rs` and
  `manage_doc.rs` cover the commands, bad values that must leave the file
  untouched among them.
- `crates/irsync/tests/daemon_auth.rs` and `authz_snapshot.rs` cover the
  fresh read per connection and the fail-closed rule.
- The upgrade tests of stage 2 (a corpus of version 1 files with the
  expected version 2 text and equal grants, and the refusal under an older
  daemon) passed in [#272](https://github.com/irsync-dev/irsync/pull/272) and were removed with the upgrade path in
  [#296](https://github.com/irsync-dev/irsync/pull/296).
- A trap-home run on 2026-11-22 ([#215](https://github.com/irsync-dev/irsync/pull/215)) found every test that touched
  the user's own config: 17 tests failed against a broken config in the
  home folder before the fix; after it 2180 of 2180 passed and nothing was
  written into the trap folder.

### When to revisit

- irsync gets users, or its first stable release: from then on a layout
  change needs a frozen reader and the older-daemon check again.
- A daemon with many short connections, or a very large file, shows the
  per-connection parse in a profile.
- A wish for system-wide or per-directory settings: scopes were ruled out
  with "one file, one scope".
- Remote config editing in the admin service (left out of [#203](https://github.com/irsync-dev/irsync/issues/203),
  now tracked in [#300](https://github.com/irsync-dev/irsync/issues/300); [ADR-0037](ADR-0037-admin-service.md))
  starts to send config over the wire: the message was not shaped for
  that.

## References

- [#202](https://github.com/irsync-dev/irsync/issues/202): the split of `[hosts]`, with the reasons.
- [#245](https://github.com/irsync-dev/irsync/issues/245): the config as one message.
- [#38](https://github.com/irsync-dev/irsync/issues/38) and [#37](https://github.com/irsync-dev/irsync/issues/37): names in grants; the end of the split files.
- [#284](https://github.com/irsync-dev/irsync/issues/284): `[all]` and `[immediate]` onto the client.
- [#293](https://github.com/irsync-dev/irsync/issues/293): the review that removed the upgrade path and renamed keys.
- [#394](https://github.com/irsync-dev/irsync/issues/394): no fallback to the current directory.
- [ADR-0001](ADR-0001-sessions-that-outlive-connections.md): the founding
  design this area started in.
- [ADR-0002](ADR-0002-peer-identity-and-grants.md): keys, grants and rights.
- [ADR-0021](ADR-0021-command-grammar-and-operands.md): the commands that
  edit the file, and `HOST:PATH`.
- [ADR-0022](ADR-0022-daemon-reload-and-no-root.md): reloading `[daemon]`.
- `book/src/reference/configuration.md`: every key and its default.
- `book/src/reference/management.md`: `irsync config` and the editing
  rules.

# ADR-0002: Identify peers by Ed25519 key and authorize them by grants that name clients

- **Status:** Accepted
- **Date:** 2026-10-17
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-engine`, `irsync-daemon`, `irsync-cli`, `area:security`, `area:daemon`, `area:client`
- **Issues:** [#33](https://github.com/irsync-dev/irsync/issues/33), [#37](https://github.com/irsync-dev/irsync/issues/37), [#38](https://github.com/irsync-dev/irsync/issues/38), [#126](https://github.com/irsync-dev/irsync/issues/126), [#202](https://github.com/irsync-dev/irsync/issues/202), [#203](https://github.com/irsync-dev/irsync/issues/203), [#284](https://github.com/irsync-dev/irsync/issues/284), [#286](https://github.com/irsync-dev/irsync/issues/286), [#354](https://github.com/irsync-dev/irsync/issues/354), [#407](https://github.com/irsync-dev/irsync/issues/407), [#485](https://github.com/irsync-dev/irsync/issues/485)
- **Pull requests:** [#49](https://github.com/irsync-dev/irsync/pull/49), [#52](https://github.com/irsync-dev/irsync/pull/52), [#56](https://github.com/irsync-dev/irsync/pull/56), [#61](https://github.com/irsync-dev/irsync/pull/61), [#68](https://github.com/irsync-dev/irsync/pull/68), [#78](https://github.com/irsync-dev/irsync/pull/78), [#85](https://github.com/irsync-dev/irsync/pull/85), [#87](https://github.com/irsync-dev/irsync/pull/87), [#197](https://github.com/irsync-dev/irsync/pull/197), [#199](https://github.com/irsync-dev/irsync/pull/199), [#201](https://github.com/irsync-dev/irsync/pull/201), [#225](https://github.com/irsync-dev/irsync/pull/225), [#272](https://github.com/irsync-dev/irsync/pull/272), [#282](https://github.com/irsync-dev/irsync/pull/282), [#290](https://github.com/irsync-dev/irsync/pull/290), [#294](https://github.com/irsync-dev/irsync/pull/294), [#296](https://github.com/irsync-dev/irsync/pull/296), [#383](https://github.com/irsync-dev/irsync/pull/383)
- **Supersedes:** none

This ADR is written after the fact. It gathers what the first design
(`docs/superpowers/specs/2026-10-17-irsync-design.md`), the rulings in
`docs/IRSYNC_DECISIONS.md` and three later designs under
`docs/superpowers/specs/` (aliases in grants, host aliases in immediate
mode, rights on the client entry) said about who may connect and what
they may do. Those files no longer exist. The decisions are told in time
order, and where the code has moved on, the text says what is true now.

## Summary

Every client and every daemon is an Ed25519 key kept in an OpenSSH key
file; the public half is its iroh `EndpointId`. iroh proves the key at
the handshake, so irsync has no login protocol of its own. The daemon
closes on a key that nothing in its configuration names, before it reads
a byte, and the client dials one pinned id and never trusts on first use.
Access is written in the daemon's `irsync.toml`: per-export `rw` and
`ro` lists that name clients by their `[clients]` name, and three
server-wide rights (`all_exports`, `all_paths`, `admin`) on the
client entry itself.

## Context

irsync runs over iroh
([ADR-0001](ADR-0001-sessions-that-outlive-connections.md)). Every iroh
connection is mutually authenticated: after the handshake each side
knows the other's `EndpointId`, an Ed25519 public key, cryptographically.
What was left to decide was where the keys come from, how a daemon says
which key may do what, and how a client knows it reached the right
daemon.

The forces:

- Users already have ssh keys and ssh habits (`authorized_keys`,
  `known_hosts`, `ssh-keygen`). Anything close to those needs no new
  learning.
- irsync needs the private seed of the key, not signatures. iroh's
  `SecretKey::from_bytes(&[u8; 32])` takes a raw Ed25519 seed, and the
  `ssh-key` crate reads exactly that from an OpenSSH Ed25519 private key.
  Keys held by ssh-agent or by hardware never give up the seed.
- An `EndpointId` is 64 hex digits. A config full of them cannot be read
  by eye.
- A daemon is reachable by anyone who knows its id, through relays and
  hole punching. A stranger must learn nothing from it.
- From 2026-11-10 on, a first sync over ssh ("immediate mode") set the
  server up and granted the client access to any path. That wrote grants
  without a person typing them, so the names it wrote had to be good
  ones.

### Requirements

- Must: no passwords, no user accounts, no certificate authority.
- Must: a key the daemon does not know is refused before any irsync
  message is read, and learns nothing about exports or settings.
- Must: the client connects only to the id it was given. A wrong daemon
  is a failed connection, not a question.
- Must: a key is never changed or replaced silently.
- Must: a save of the config never changes who has access at that
  moment.
- Must: a name a client gives for itself is a label. Access is always
  checked on the id.
- Should: the config reads in names, not ids.
- Should: every server-wide right sits in one place, in one form, so
  another right can be added the same way.

### Out of scope

- Which file the configuration lives in and how it is edited, the move
  from an `authorized_keys` file to `exports.toml` to one `irsync.toml`,
  and the split of `[hosts]` into `[servers]` and `[clients]`:
  [ADR-0003](ADR-0003-zero-config-single-config-file.md). This ADR names
  those steps only where they changed what a grant looks like.
- How ssh sets a server up, and `irsync pair`:
  [ADR-0011](ADR-0011-pairing-and-first-use-over-ssh.md).
- The admin service that the `admin` right opens:
  [ADR-0037](ADR-0037-admin-service.md).
- The `ssh-key` and TLS crates, and the post-quantum key exchange:
  [ADR-0035](ADR-0035-cryptography-and-key-exchange.md).
- Discovery, relays and `relay` settings, including the client's
  `--no-relay` (was R37 in `IRSYNC_DECISIONS.md`, 2026-10-29):
  [ADR-0009](ADR-0009-discovery-relays-and-isolated-networks.md).
- The daemon's reload on `SIGHUP` (was R34, 2026-10-29) and its refusal
  to run as root: [ADR-0022](ADR-0022-daemon-reload-and-no-root.md).
- Who may resume a session:
  [ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md).
- Keeping a granted client inside its export:
  [ADR-0014](ADR-0014-receiver-write-containment.md).
- The command grammar of `client`, `grant` and `id`:
  [ADR-0021](ADR-0021-command-grammar-and-operands.md).

## Options considered

Options were recorded for some decisions only. They are listed under the
decision they belong to.

### The first design (2026-10-17)

Alternatives to "the iroh key is the identity" were not recorded at the
time. Three narrower choices were:

- **The daemon's key: the system ssh host key.** Using
  `/etc/ssh/ssh_host_ed25519_key` is possible when the daemon runs as
  root or can read it. It was kept as "one option, not the default"; the
  default was a key generated on first start. (The daemon now refuses to
  run as root; see ADR-0022.)
- **Agent-held and hardware keys.** Ruled out: irsync needs the seed. A
  user with only hardware ssh keys makes a file key for irsync.
- **Trust on first use for the daemon's id.** Left out of version one.
  The user copies the id once, as with an ssh host key fingerprint.

### Where the client's key comes from (2026-10-23, reversed 2026-10-29)

- **Read `~/.ssh/id_ed25519` by default** (first design).
- **Never read `~/.ssh`; generate an irsync key on demand** (zero-config
  design, 2026-10-23).
- **Look the key up the way ssh does, ending with a generated key**
  (R33, chosen 2026-10-29). The recorded cost if wrong: a user with an
  encrypted ssh key and no irsync key is asked for a passphrase on first
  use instead of getting a silent new key. `irsync id generate` opts
  out.

### How ids become names in grants (2026-11-16)

1. **Rewrite inside the save (chosen).** The one function that saves the
   config rewrites it first. Every save site gets it, and a new one
   cannot forget it.
2. **A function each caller runs before saving.** The same rewrite,
   called by hand at each of the 11 save sites. A site that forgets it
   breaks the rule with no test noticing.
3. **Fix each place that writes a peer.** The grant parser, ssh setup and
   the automatic-export writer would each pick the name. Ids already in
   the file would still need the pass from 1 or 2, so it is extra code
   for nothing.

### Names in immediate mode (2026-11-17)

- **The server's host name: from the probe (chosen)**, or from the
  setup's report. The probe runs before anything is installed or
  changed, so a name that cannot be saved stops setup early. The report
  arrives after the server has been changed.
- **The client's host name: a flag on the hidden `ssh-setup` command
  (chosen)**, or sent over the irsync connection. The flag lets the
  server check the name before it writes the grant. The connection would
  mean a protocol change, and the grant would already exist as a bare
  id.
- **Typing an address again: find the saved host by its ssh destination
  (chosen)**, save the address as a second alias, or do nothing. The
  lookup keeps one entry per machine and works for IPv6. A second alias
  keeps a stale name and still fails for IPv6. Doing nothing runs ssh
  setup on every sync.
- **One key or two per machine.** With one shared key for client and
  daemon, the daemon cannot be reached through the relay while a sync
  runs on its machine. This was tested against a local relay of the
  pinned iroh. Two keys stayed.

### How server-wide rights are set (2026-11-24)

The shape in the file was settled in
[#203](https://github.com/irsync-dev/irsync/issues/203) and
[#284](https://github.com/irsync-dev/irsync/issues/284). For the command:

- **`irsync client set NAME KEY=VALUE...` (chosen).** One command for
  all server-wide rights; values `rw`, `ro`, `none`; several pairs
  applied together; `admin=` fits without a new command.
- **Keep `grant add all|immediate`, pointed at the new keys.** Two ways
  to say one thing, and no place for `admin`.
- **A separate `client unset`.** One more command to remember, for no
  gain over `=none`.

## Decision

### 1. The iroh key is the identity (2026-10-17)

We use iroh's mutual authentication and add no authentication protocol.
An identity is an Ed25519 key in an OpenSSH private key file; its 32-byte
seed becomes the iroh `SecretKey`, and the `EndpointId` equals the ssh
public key.

- Only Ed25519 keys work. Agent-held and hardware keys cannot be used.
- Passphrase-protected keys are supported for the OpenSSH default cipher
  (bcrypt-pbkdf with aes256-ctr). The passphrase comes from
  `--passphrase-file`, `IRSYNC_PASSPHRASE` or a prompt on a terminal.
- `irsync id generate` refuses to overwrite an existing key without
  `--force`, and sets the private key's mode to 0600 explicitly.

The first design gave the client the user's ssh key
(`~/.ssh/id_ed25519`, or an `IdentityFile` per destination) and the
daemon a key named in its config, generated on first start when missing
and stored in the daemon's state directory.

Changed since:

- 2026-10-23 (zero-config design, see ADR-0003): keys are generated on
  demand; client and daemon have separate keys, so both can run in one
  account; both default to the config directory
  (`~/.config/irsync/`), not the state directory; the per-destination
  key was dropped (one client identity); `~/.ssh` was no longer read.
- 2026-10-29, R33: the last point was reversed. See decision 4.
- 2026-11-16: `irsync id generate --passphrase-file PATH` writes an encrypted
  key, and a command given `--passphrase-file` refuses to generate an
  unencrypted key where none exists. `IRSYNC_PASSPHRASE` does not encrypt a
  new key. [#61](https://github.com/irsync-dev/irsync/pull/61) made
  `--passphrase-file` work on every command.
- 2026-11-22, [#201](https://github.com/irsync-dev/irsync/pull/201): a key, a
  passphrase file or the config file that other users can read or write is
  refused, as sshd does, unless `unsafe_config_allowed = true`. Not yet on
  Windows.

True now: the client's default key is `~/.config/irsync/id_ed25519`, the
daemon's is `~/.config/irsync/daemon_ed25519` (`[daemon] identity`).
The code is `crates/irsync-engine/src/identity.rs`.

### 2. The daemon refuses a key it has no entry for, before reading (2026-10-17)

The daemon checks the peer's verified key against its grants as soon as
the handshake is done. A key that is unknown, or known with an empty set
of grants, gets the connection closed with code 1 (`unauthorized`)
before a single byte of any stream is read. The empty-grant case was a
fix made the same day (commit `8d7a318a`).

The first grants were lines in an `authorized_keys`-style file beside the
daemon's config: a standard OpenSSH public key line whose options field
carried the grants.

```
modules="photos:rw,docs:ro" ssh-ed25519 AAAAC3... mike@laptop
modules="*:ro" ssh-ed25519 AAAAC3... backup-reader
```

The reason was habit: the `ssh-key` crate parses the format, and users
can edit it with the tools they know. In that file, the first line for a
key won (OpenSSH semantics), and a line that was not Ed25519 was skipped
with a warning. "Modules" were renamed "exports" on 2026-10-23, so the
option became `exports="photos:rw,docs:ro"`.

Changed since:

- 2026-10-23: the key list file was dropped. Grants moved into the
  config, as `rw` and `ro` lists per export that hold an alias or an
  `EndpointId`; the daemon reads them afresh for every connection. The
  same day the grant check moved in front of the export lookup, so a
  name without a grant never reveals whether it exists (commit
  `7ae7ef62`).
- 2026-10-28: grants for every export got an `[all]` table (ADR-0003).
  2026-11-10: immediate mode added an `[immediate]` list. Decision 8
  replaced both.
- 2026-11-21 and 22, [#197](https://github.com/irsync-dev/irsync/pull/197) and
  [#199](https://github.com/irsync-dev/irsync/pull/199), part of the
  threat-model review [#126](https://github.com/irsync-dev/irsync/issues/126):
  answers no longer depend on what a client may not see. An export's name is
  read as a name only for a client with a grant for it.

True now (`handle` in `crates/irsync-daemon/src/daemon.rs`,
`crates/irsync-daemon/src/authz.rs`): the daemon takes a fresh snapshot
of the config per connection. A key with no grant and no right is closed
with code 1. A config that cannot be read also closes with code 1; the
daemon does not fall back to an older copy. The client treats code 1 as
final and does not redial (`FINAL_CLOSE_CODES` in
`crates/irsync-engine/src/session/reconnect.rs`). The rule that the
first line wins is gone with the key file: where two sources give one id
a level, `rw` beats `ro`. There is no open access: `all` and `*`
are refused as a grantee.

### 3. The client pins the daemon; no trust on first use (2026-10-17)

The client's config names the daemon's `EndpointId` per destination,
like `known_hosts`. A mismatch is a hard error. There is no prompt to
trust a new key; the user copies the id once.

True now: the id is `endpoint_id` of `[servers.NAME]`, or typed as the
host itself. `irsync pair` carries both ids over ssh (ADR-0011).

### 4. The client's key is looked up like an ssh key (R33, 2026-10-29)

Was R33 in `IRSYNC_DECISIONS.md`. It reversed the zero-config design's
choice never to read `~/.ssh`. The order: `--identity`; else `identity`
in the config; else the irsync key when it exists; else
`~/.ssh/id_ed25519` when it exists, loaded as it is and never written;
else a key generated at the irsync path. A named path is the whole
answer: when nothing is there, the key is generated there. The daemon
keeps its own key.

True now: replaced by ADR-0046 ([#753](https://github.com/irsync-dev/irsync/issues/753)). The client's key is
`--identity`, else `identity` in the config, else the irsync key; `~/.ssh`
is never read and no key is generated on the way (`load_existing`).
On Windows the default key is `%USERPROFILE%\.irsync\id_ed25519`.

### 5. Clients do not publish their address; daemons do (date not recorded)

A client endpoint is built with `publish: false`, a daemon's with
`publish: true`. No reason was recorded. The code has had the flag
since the first endpoint builder (commit `d73ed342`, 2026-10-17). True now:
`client_endpoint_opts` and `daemon_endpoint_opts` in
`crates/irsync-engine/src/net/endpoint.rs`; the flag gates DHT and DNS
publishing and mDNS advertising. The rest is in ADR-0009.

### 6. A save writes peers by name, not by id (2026-11-16)

From [#38](https://github.com/irsync-dev/irsync/issues/38), with two points
from [#37](https://github.com/irsync-dev/irsync/issues/37); built in
[#49](https://github.com/irsync-dev/irsync/pull/49), review fixes in
[#52](https://github.com/irsync-dev/irsync/pull/52). A grant used to be
written the way it was given, and ssh setup and the automatic exports only
ever wrote ids.

- Every time irsync saves the config, each `EndpointId` in a grant list that
  the config has a name for is written as that name. This covers ids already
  in the file. Michael's ruling in
  [#38](https://github.com/irsync-dev/irsync/issues/38): "Every update should
  leave the config in a canonical, clean state."
- A grant written by name follows the name. If the entry later points at
  another id, the grant moves with it. This is wanted: it lets the
  daemon's admin move a client to a new id, which they could do by hand
  in a text file anyway.
- With two names for one id, the first in lexicographic order is
  written.
- An entry that is already a name is left alone, even when another name
  of the same id sorts earlier. So are an id with no name and text that
  matches nobody.
- Then duplicates go, per table: the same text twice in one list keeps
  the first; the same text in `rw` and `ro` keeps `rw`, which is how
  the daemon reads it anyway. Two different names of one id both stay.
- Entries keep their place, layout and comments. The rewrite is
  idempotent.
- The rewrite uses the names of the document being saved, so a name
  added in the same edit already counts.
- Removing a host is refused while grants name it; `--force` / `-f` removes
  those grants, then the host (ruled in
  [#37](https://github.com/irsync-dev/irsync/issues/37)).
- `hosts.toml` and `exports.toml` are no longer read (ruled in
  [#37](https://github.com/irsync-dev/irsync/issues/37)); see ADR-0003. A
  machine that still used one lost access until its tables were moved, and
  never gained any.

Non-goals then: rewriting a config that irsync only reads (nothing
changes until the next save), and moving a split file's content over.
Anti-goals: a save that changes who has access, and a save site that
skips the rewrite.

[#56](https://github.com/irsync-dev/irsync/pull/56) (closes
[#37](https://github.com/irsync-dev/irsync/issues/37)) added the rename: the
entry and every grant that names it change in one locked edit.

True now: the rewrite is `canonicalize` in
`crates/irsync-engine/src/manage/canonical.rs`, run by the save in
`crates/irsync-engine/src/manage.rs`. Since
[#272](https://github.com/irsync-dev/irsync/pull/272) the names come from
`[clients]` and the commands are `irsync client remove NAME [-f]` and `irsync
client rename OLD NEW` (`crates/irsync-daemon/src/manage/clients.rs`). The
lists it visits are each export's `rw` and `ro`; `[all]` and `[immediate]` are
gone (decision 8). The warning about a split file found on disk went with the
other backward-compatibility code in
[#296](https://github.com/irsync-dev/irsync/pull/296).

### 7. Immediate mode saves names a person would type (2026-11-17)

From [#33](https://github.com/irsync-dev/irsync/issues/33); built in
[#68](https://github.com/irsync-dev/irsync/pull/68), follow-ups
[#78](https://github.com/irsync-dev/irsync/pull/78),
[#85](https://github.com/irsync-dev/irsync/pull/85),
[#87](https://github.com/irsync-dev/irsync/pull/87). Before, a first sync
saved whatever was typed before the `:` as the alias, and the server saw the
client as a bare id.

On the client:

- `user@host` saves `user@host`, and plain `host` when that name is
  free. The first one wins; an existing `host` is left alone.
- An IP address is saved under the server's own short host name, with
  the address as the ssh destination. If that name belongs to another
  id, the name is `name-2`, `name-3`, as automatic exports do. If the
  server gives no usable name, an IPv4 address is its own name, and IPv6
  fails with a clear message before the server is changed.
- A host that is neither a name nor an id is looked up by the saved ssh
  destination, with the line `irsync: 192.168.1.5 is saved as myserver`.
  If several entries match with different ids, irsync refuses and names
  them.

On the server:

- The client sends its own short host name with ssh setup. The server
  saves it as a name for the client's id and grants the name, not the
  id.
- Before any change: a name that is not valid is refused; a name that
  belongs to another client is refused. A client the server already has
  a name for keeps that name.
- With immediate mode off, nothing is granted, named or refused.
- A recheck follows the same rules and never adds back a removed grant.
  Changed on 2026-12-19
  ([#866](https://github.com/irsync-dev/irsync/issues/866)): this holds for
  a client the server still knows, by an entry in `[clients]` or a grant on
  its id. A key the server does not know is granted as on a first pairing.
  The server cannot tell a new key from one removed with `irsync client
  remove`, so a removed client that pairs again is granted too. That gives
  away nothing: pairing needs an ssh login to the server's account, which
  can change the config anyway.

Non-goals: no migration of bare-id grants (they keep working, and the
next save rewrites them); no protocol change (the name travels over ssh
only); no renaming when a client's host name changes later. Anti-goals:
the client's name must never decide access; it must never be written
unquoted or unchecked; the server must not be changed for a name that is
then refused.

Calls made by the design's author, not by Michael: short host names only
(cut at the first `.`); the `-2` suffix; the IPv4 fallback and the
IPv6 failure; refusing two saved hosts that share an ssh destination but
not an id; failing on the client when it cannot find its own host name;
the name sent as hex digits (`--client-name-hex`), because the command
is read by whatever login shell the server account has; `localhost`,
all-digit names and names with control characters count as no usable
name; the server's name comes from `uname -n`; IPv6 hosts are typed in
brackets (`[fe80::1]:PATH`).

**Change after review, decided by Michael on 2026-11-17: one host entry,
two ids.** The first build saved the client on the server as a host entry
with the client's id as its `endpoint_id`. That is also the name typed
to dial that machine's daemon, which has another id, so two machines
could not sync in both directions. A host entry then stood for a machine
with up to two ids: `endpoint_id` (the daemon, the id dialled) and
`client_id` (the machine as a client, the id grants are for). The two
keys stayed separate on purpose; see the relay test under Options.

**Small changes after the pull request review:**

- The server applies the client's own host-name rule to the name it is
  given, so a hand-run setup cannot save a name a client would never
  send.
- An address typed for a daemon already saved with a name as its ssh
  destination does not replace that value. An address still replaces an
  address.
- An entry has an `ssh_aliases` list: other destinations typed for it. The
  lookup by ssh destination reads it too
  ([#78](https://github.com/irsync-dev/irsync/pull/78)).
- A check over ssh that finds a new daemon id updates every alias that had the
  old id and the same ssh destination
  ([#78](https://github.com/irsync-dev/irsync/pull/78)).
- "The server must not be changed for a name that is then refused" holds
  for its configuration and daemon only. The name is checked by the
  irsync the setup has just installed, so that install stays, and the
  error says so ([#85](https://github.com/irsync-dev/irsync/pull/85)).
- A flag sets `client_id` by hand, and two client-only hosts that share an ssh
  destination are refused like two daemons that do
  ([#87](https://github.com/irsync-dev/irsync/pull/87)).

True now: [#272](https://github.com/irsync-dev/irsync/pull/272)
([#202](https://github.com/irsync-dev/irsync/issues/202)) split the two-id
host entry into two tables. `[servers.NAME]` holds `endpoint_id`, `ssh` and
`ssh_aliases`; `[clients.NAME]` holds `client_id`. A server and a client may
share a name. `irsync client add NAME ID` replaced the `--client-id` flag. A
sync no longer sets a server up: ssh setup moved into `irsync pair`
([#282](https://github.com/irsync-dev/irsync/pull/282), ADR-0011), and a sync
to a name that is not paired says how to pair. The naming rules above are
those of `irsync pair` today (`crates/irsync-cli/src/ssh/onboard.rs`,
`crates/irsync-cli/src/ssh/setup.rs`, `short_host_name` in
`crates/irsync-engine/src/config/names.rs`, `saved_by_ssh` in
`crates/irsync-client/src/connect.rs`).

### 8. Server-wide rights live on the client entry (2026-11-24)

From [#284](https://github.com/irsync-dev/irsync/issues/284), built in
[#290](https://github.com/irsync-dev/irsync/pull/290), to prepare the admin
service ([#203](https://github.com/irsync-dev/irsync/issues/203)). Server-wide
rights were lists (`[all]`, `[immediate]`). Moving them onto the client puts
every such right in one place and lets `admin` be added in the same form.

```toml
[daemon]
allow_all_paths = true    # was immediate = true

[clients.mylaptop]
client_id = "3f1a…"
all_exports = "rw"        # was [all]; "rw" | "ro"; left out: none
all_paths = "ro"          # was [immediate]; "rw" | "ro"; left out: none
```

- `[all]`, `[immediate]` and `[daemon] immediate` are no longer read.
  There was no upgrade step for the current layout, because there were
  no users yet.
- Only named clients hold these rights, never a bare id.
- `all_paths = "ro"` is new: read any path, write none. Its automatic
  exports list the client under `ro`.
- Access through an automatic export is always the client's current
  `all_paths` level, whatever the export lists. Lowering and raising
  both apply at once.
- Unchanged: an export's own entry wins over `all_exports`;
  `all_exports` never reaches an automatic export; automatic exports
  count only while their client has `all_paths` and `allow_all_paths`
  is on; an unknown key is refused before any message is read.
- `grant add` and `grant remove` lose `all` and `immediate` as
  targets; `grant add all ...` answers with a hint to `client set`.
  `grant remove all WHO` keeps meaning "every export's own list".
- The listings show each client's rights. The ssh setup sets
  `all_paths = "rw"` on its client.
- Reader, writer and `client set` are shaped so a third key of the same
  form is a small addition.

At the time, a file of the then-current layout that still had the old tables
was refused with a hint, and the upgrade from the older `[hosts]` layout moved
them onto the clients (an id with no client became a client named `client-`
plus its first 10 hex digits).
[#296](https://github.com/irsync-dev/irsync/pull/296) removed that upgrade
path the next day. A file with `[all]` or `[immediate]` is now refused like
any unknown table.

True now: [#294](https://github.com/irsync-dev/irsync/pull/294) added `admin`
as the third right (ADR-0037). The one list of rights is `RIGHTS` in
`crates/irsync-engine/src/config/clients.rs`. `irsync pair` sets `all_paths =
"rw"` and `admin = "rw"` by default, or a narrower set with `--export`,
`--all-exports` and `--admin`
([#383](https://github.com/irsync-dev/irsync/pull/383),
[#286](https://github.com/irsync-dev/irsync/issues/286); ADR-0011).

## Consequences

### What gets better

- No passwords, accounts or certificates. One key file per role.
- A stranger gets a closed connection and nothing else.
- Nothing on the network can redirect a client: a wrong address leads to
  a failed connection, never to the wrong daemon.
- The config reads in names. `grant list` says which machine a line is
  for.
- A client can change its key without its grants being rewritten: the
  admin points the client's name at the new id.
- Lowering or removing a right applies from the next connection.

### What gets worse, or harder

- Hardware and agent keys cannot be used.
- Ids must be copied once in each direction, by `irsync pair` or by
  hand.
- A grant by name is only as safe as the `[clients]` entry. Whoever can
  write the config can grant themselves access; hence the file
  permission check of [#201](https://github.com/irsync-dev/irsync/pull/201).
- A client with a new key but the same host name is refused at pairing
  until its old entry is removed on the server. The error names the
  entry.
- A replaced key is a new identity: every grant for the old id stops
  matching, and every client that pinned the old daemon id fails.
- A save rewrites lines the user did not touch.

### Risks

- A user with an encrypted ssh key and no irsync key is asked for a
  passphrase on first use (the cost named in R33).
- `all_paths = "ro"` still reads everything the daemon's account can,
  `~/.ssh` and irsync's own config included. The threat model in
  `book/src/explanation/threat-model.md` says so.
- A name is free text from another machine at pairing. It is checked
  against one rule on both sides and written as a quoted TOML string; it
  never decides access.

### Open points

- Host and client names match exactly, case-sensitive. This was a
  deferred minor in `IRSYNC_DECISIONS.md`, left as it is.
- Two exports that share one path share one index file through two
  handles; "works under WAL; intent undecided". The same deferred minor;
  the index is in [ADR-0005](ADR-0005-session-index-and-gc.md).
- [#485](https://github.com/irsync-dev/irsync/issues/485): should `irsync id`
  and `irsync show` create a missing client key? Today they do; the daemon's
  key is never created there.
- [#354](https://github.com/irsync-dev/irsync/issues/354): public exports that
  any client can pull from. Today there is no open access, on purpose; this
  waits for more daemon hardening.
- [#407](https://github.com/irsync-dev/irsync/issues/407): find out who makes
  the failed connections a daemon logs.
- Parked since 2026-11-17: no migration of grants by bare id, and no
  renaming when a client's host name changes.

## Impact

- **Users:** `irsync id`, `irsync client` (`add`, `remove`,
  `rename`, `set`, `list`), `irsync grant`; `--identity`,
  `--passphrase-file`, `IRSYNC_PASSPHRASE`; the keys `identity`,
  `[clients.NAME]` with `client_id`, `all_exports`, `all_paths`,
  `admin`, and `[daemon] allow_all_paths`. A refused key sees a closed
  connection.
- **Wire protocol:** none of its own; the check runs before the first
  message. Close code 1 with reason `unauthorized` is the refusal.
- **Stored state:** OpenSSH key files with a `.pub` beside them, and the
  grant lists and client entries in `irsync.toml`. Older layouts are
  not read.
- **Security:** this is the access model. See
  `book/src/explanation/identity-and-trust.md` and
  `book/src/explanation/threat-model.md`.
- **Platforms:** on Windows the default client key is elsewhere,
  `.ssh` is not looked in, and the file permission checks are not made
  yet.
- **Dependencies:** `ssh-key` (ADR-0035).
- **Performance:** the daemon reads its config once per connection.
- **Documentation:** `book/src/explanation/identity-and-trust.md`,
  `book/src/reference/configuration.md`,
  `book/src/reference/management.md`, `book/src/how-to/pair.md`,
  `book/src/reference/limitations.md`.

## Implementation

All of it is built. Where it lives:

- Keys: `crates/irsync-engine/src/identity.rs`.
- The check at the door: `handle` in
  `crates/irsync-daemon/src/daemon.rs`; grants and rights resolved to
  ids in `crates/irsync-daemon/src/authz.rs`.
- Clients and their rights:
  `crates/irsync-engine/src/config/clients.rs`.
- The rewrite on save: `crates/irsync-engine/src/manage/canonical.rs`.
- Grant and client commands: `crates/irsync-daemon/src/manage/grants.rs`
  and `crates/irsync-daemon/src/manage/clients.rs`.
- Names at pairing: `crates/irsync-cli/src/ssh/onboard.rs` and
  `crates/irsync-cli/src/ssh/setup.rs`.

No migration: the project had no users when the layouts changed, and
[#296](https://github.com/irsync-dev/irsync/pull/296) removed the old readers.

### How we know it works

- `crates/irsync/tests/identity.rs` and the unit tests in
  `crates/irsync-engine/src/identity.rs`: loading, generating, never
  overwriting, passphrases, the lookup order.
  [#225](https://github.com/irsync-dev/irsync/pull/225) keeps three of them
  from tripping the code scanner.
- `crates/irsync/tests/daemon_auth.rs` and
  `crates/irsync/tests/authz_snapshot.rs`: an unknown key and an empty
  grant set are refused; how grants and rights combine.
- `crates/irsync/tests/manage_grants.rs`,
  `crates/irsync/tests/manage_clients.rs` and
  `crates/irsync/tests/manage_config.rs`: the rewrite on save, removal
  refused and forced, rename, `client set`.
- `crates/irsync/tests/onboard_e2e.rs`,
  `crates/irsync/tests/ssh_provision.rs` and
  `crates/irsync/tests/ssh_client.rs`: each naming rule, a client name
  with shell characters, a taken name.
- Run results recorded in the pull requests, all `tools/ci.sh check` run
  locally: 1900 tests at [#68](https://github.com/irsync-dev/irsync/pull/68),
  1931 at [#78](https://github.com/irsync-dev/irsync/pull/78), 1991 at
  [#85](https://github.com/irsync-dev/irsync/pull/85), 1994 at
  [#87](https://github.com/irsync-dev/irsync/pull/87), and 2553 passed, 0
  failed at [#290](https://github.com/irsync-dev/irsync/pull/290).

### When to revisit

- iroh or `ssh-key` gain a way to use a key without its seed: hardware
  and agent keys become possible.
- [#354](https://github.com/irsync-dev/irsync/issues/354) is taken up: "no
  open access" changes.
- [#485](https://github.com/irsync-dev/irsync/issues/485) is decided.
- A real user reports names that differ only by case.

## References

- [ADR-0001](ADR-0001-sessions-that-outlive-connections.md): why iroh,
  and "each side trusts only the keys it was given".
- [ADR-0003](ADR-0003-zero-config-single-config-file.md): the config
  file this ADR's grants and clients are written in.
- [ADR-0011](ADR-0011-pairing-and-first-use-over-ssh.md): pairing, which
  writes most client entries.
- [ADR-0037](ADR-0037-admin-service.md): the `admin` right.
- [#38](https://github.com/irsync-dev/irsync/issues/38),
  [#37](https://github.com/irsync-dev/irsync/issues/37): the rulings on names
  in grants. [#33](https://github.com/irsync-dev/irsync/issues/33): names in
  immediate mode. [#284](https://github.com/irsync-dev/irsync/issues/284),
  [#203](https://github.com/irsync-dev/irsync/issues/203): rights on the
  client. [#202](https://github.com/irsync-dev/irsync/issues/202): servers and
  clients as two tables.
- [#126](https://github.com/irsync-dev/irsync/issues/126): the threat model
  and the review of remote paths.
- `book/src/explanation/identity-and-trust.md`: the model as a user
  reads it.

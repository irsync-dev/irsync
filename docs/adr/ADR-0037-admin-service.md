# ADR-0037: Manage a server remotely through an admin service on the same protocol

- **Status:** Accepted
- **Date:** 2026-11-24
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-daemon`, `irsync-proto`, `irsync-cli`, `area:daemon`, `area:protocol`
- **Issues:** [#203](https://github.com/irsync-dev/irsync/issues/203), [#284](https://github.com/irsync-dev/irsync/issues/284), [#286](https://github.com/irsync-dev/irsync/issues/286), [#299](https://github.com/irsync-dev/irsync/issues/299), [#300](https://github.com/irsync-dev/irsync/issues/300), [#358](https://github.com/irsync-dev/irsync/issues/358), [#362](https://github.com/irsync-dev/irsync/issues/362), [#461](https://github.com/irsync-dev/irsync/issues/461), [#583](https://github.com/irsync-dev/irsync/issues/583)
- **Pull requests:** [#290](https://github.com/irsync-dev/irsync/pull/290), [#294](https://github.com/irsync-dev/irsync/pull/294), [#309](https://github.com/irsync-dev/irsync/pull/309), [#342](https://github.com/irsync-dev/irsync/pull/342), [#351](https://github.com/irsync-dev/irsync/pull/351), [#383](https://github.com/irsync-dev/irsync/pull/383), [#427](https://github.com/irsync-dev/irsync/pull/427)
- **Supersedes:** none

This ADR is written after the fact. Its sources are two design
specifications, which no longer exist:
`docs/superpowers/specs/2026-11-24-admin-service-design.md` (the admin
service) and
`docs/superpowers/specs/2026-11-26-remote-export-index-design.md` (remote
`export set`, `export rename` and indexing runs), together with the issues
and pull requests named above. It covers the admin service: the `admin`
right, the admin session and its transactions, the `irsync remote` command,
and the indexing runs a client can start and watch. Where the code has
moved on since the designs, the text says what is true today.

## Summary

A server offers a second service on `irsync/1`, beside file sync: admin. A
named client with `admin = "rw"` changes the server's exports, clients and
grants over the same connection a sync uses; `admin = "ro"` reads them.
Changes travel in a session with transactions: the server collects them
and applies them all or nothing at `COMMIT`, under the config lock, with
the same code the local commands use. Starting an indexing run is a
request of its own, outside any transaction, and its progress is polled.
The main reason: no shell on the server is needed, and a future web
interface can manage a server as one more client.

## Context

Before this decision, managing an irsync server needed a shell on it.
`irsync export add`, `irsync grant add` and `irsync client add` all ran on
the server and edited its `irsync.toml`. The ssh setup worked by running
`irsync` commands over ssh. [#203](https://github.com/irsync-dev/irsync/issues/203) asked for a
second service over `irsync/1`, so that anything that speaks the protocol
can manage a server. It named a future web interface as the second reason:
such an interface listens for HTTPS and acts as one more client of the
daemon, with no special path into the server
([#358](https://github.com/irsync-dev/irsync/issues/358)).

[#203](https://github.com/irsync-dev/irsync/issues/203) listed what had to be decided: how
strong the right is and whether it is one right or several; who gets it
first; which commands go remote; whether the ssh setup moves onto the
service; whether changes are logged; and how an older daemon answers.

Two facts about the daemon shaped the answer:

- The daemon closes a connection whose key has no grants before it reads
  the `Hello`. A client whose only right is `admin` must pass that gate.
- The daemon serves one control stream per connection.

The rights a client holds had just moved onto its `[clients.NAME]` entry as
`all_exports` and `all_paths`
([#284](https://github.com/irsync-dev/irsync/issues/284),
[#290](https://github.com/irsync-dev/irsync/pull/290); see
[ADR-0002](ADR-0002-peer-identity-and-grants.md)). The admin design waited
for that, and was checked against the merged code on 2026-11-25 before any
plan was written.

The day after the admin service merged, work on the web interface showed
a gap ([#300](https://github.com/irsync-dev/irsync/issues/300), part 2). Clients were
complete remotely (add, remove, rename, set). Exports were not: a remote
client could not flip an export's flags, could not rename one, and could
not have a new export's files hashed so that syncs into it reuse what is
already there. The second design, of 2026-11-26, closed that gap.

irsync had no users at the time, so the protocol and the config could
change freely. Neither design kept backward compatibility.

### Requirements

Goals of the admin service (2026-11-24):

- Must: a client whose entry carries `admin = "rw"` can change the server's
  exports, clients and grants remotely; `admin = "ro"` can read them.
- Must: several changes can be applied as one unit, all of them or none.
  The CLI does not use this yet; the web interface and a later interactive
  shell will.
- Must: every remote change is logged on the server with the client's name.
- Must: checks run on the server, where the files are.

Anti-goals of the admin service:

- A refusal must never tell a client without `admin` anything about the
  server: not which exports exist, not why it was refused.
- A failed transaction must never leave the config half changed.
- `admin = "ro"` must not be a way to read anything beyond what the read
  commands show.

Goals of the second design (2026-11-26):

- Must: a client with `admin = "rw"` can run `export set` and `export
  rename` remotely, as changes in a transaction, like the other changes.
- Must: a client with `admin = "rw"` can start hashing an export's files
  into its index (what `irsync index --export NAME` does locally), for
  example right after adding the export. The daemon does the work in the
  background.
- Must: a client with `admin = "ro"` or `"rw"` can ask which indexing runs
  are going on, with their progress, and how the last run of each export
  ended. The web interface polls this to show progress.
- Must: `irsync remote` gets the same commands, so the CLI and the web
  interface cover the same ground.

Anti-goals of the second design:

- `admin = "ro"` must not become a way to read file names inside an
  export. The status carries counts only, never the paths of files that
  failed; those go to the daemon's log.
- An indexing request must never run inside a transaction or hold the
  config lock: hashing can take hours.
- Two runs must never hash the same folder at once.

### Out of scope

Non-goals of the admin service:

- Remote `config set` and `config unset` (the `[daemon]` settings). Left
  out "for now" in the first design. The second design kept them out:
  nothing the web interface needs for clients and exports depends on them.
  They come back when something does, with their own decision on which
  `[daemon]` keys are safe to change remotely
  ([#300](https://github.com/irsync-dev/irsync/issues/300), part 2).
- Remote `export update`. Left out of the first design. The command no
  longer exists: it became `irsync index --export NAME`, and the second
  design made that remote as an indexing run.
- Remote `id generate` (never), and remote `id list`, `id show`,
  `server *`, `sync`, `list`, `gc`, `index` and `daemon`. These are local
  by nature. (`index` here is the local command; the remote indexing run
  came later, as said above.)
- Pushed news: live status and change feeds. That would be a separate
  stream kind, never the admin stream itself. Not built;
  [#362](https://github.com/irsync-dev/irsync/issues/362) holds it.
- An interactive shell, or several changes in one CLI call. The server
  supports transactions; the CLI sends one change per transaction. The
  shell came later: see [ADR-0060](ADR-0060-admin-shell-on-esh.md). Decided
  in [#203](https://github.com/irsync-dev/irsync/issues/203): wait for the shell rather
  than add a multi-command CLI syntax
  ([#300](https://github.com/irsync-dev/irsync/issues/300), part 1).
- Moving the ssh setup onto the admin service. The ssh setup stays as it
  is.
- Backward compatibility.

Non-goals of the indexing runs:

- Pushing progress to the client. The client polls (decided by the
  maintainer).
- Stopping a run that has started. A run ends when it is done or when the
  daemon stops.
- Seeing runs of `irsync index` started on the server by hand. Those run in
  another process. Only the daemon's own runs show.
- Keeping run history across a daemon restart. The status lives in memory.
- A percentage. The indexer walks the folder and hashes as it goes; it does
  not know the total in advance. Progress is counts.

Held by other ADRs:

- The rights on a client entry (`all_exports`, `all_paths`), grants, and
  the refusal before any byte is read:
  [ADR-0002](ADR-0002-peer-identity-and-grants.md).
- The config file, its lock and the config carried as a message:
  [ADR-0003](ADR-0003-zero-config-single-config-file.md).
- The index that an indexing run fills:
  [ADR-0005](ADR-0005-session-index-and-gc.md).
- The `Hello` handshake and its options:
  [ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md).
- `irsync pair`, which gives a client its first rights over ssh:
  [ADR-0011](ADR-0011-pairing-and-first-use-over-ssh.md).
- The noun-verb grammar the remote commands mirror:
  [ADR-0021](ADR-0021-command-grammar-and-operands.md).
- The text trace and capture files, which show admin messages too:
  [ADR-0028](ADR-0028-protocol-capture-and-pbwalk.md).
- The split of `crates/irsync` into crates, which moved the files named
  here: [ADR-0038](ADR-0038-one-job-per-crate.md).

## Options considered

### How requests travel (2026-11-24)

#### Option A: One request per stream

A `Hello` of kind `ADMIN` plus one request, one reply, and the stream ends.

- **Good:** simple and stateless.
- **Bad:** cannot apply several changes as one unit.
- **Cost to build:** not recorded at the time.
- **Cost to reverse:** not recorded at the time.

#### Option B: An admin session (picked)

One stream carries many requests and replies, with transactions.

- **Good:** several changes are applied together, which the web interface
  will want.
- **Bad:** costs some server state per stream.
- **Cost to build:** not recorded at the time.
- **Cost to reverse:** not recorded at the time.

#### Option C: Fetch the config, edit it on the client, upload it

The upload is a compare-and-swap.

- **Good:** every command works remotely for free.
- **Bad:** checks run on the client, which is the wrong place. The audit
  log needs a diff. Concurrent admins get retries. A read-only admin
  receives the whole file.
- **Cost to build:** not recorded at the time.
- **Cost to reverse:** not recorded at the time.

The maintainer picked B, for transactions.

### A version check on commit (2026-11-24)

Considered and turned down: a config version in read replies, and an
optional one on `COMMIT` ("only if unchanged since I read it"). No reason
beyond the choice of "the last commit wins" was recorded.

### How an indexing run starts (2026-11-26)

#### Option A: A request of its own (picked)

"Index this export", sent outside transactions like a read. It needs
`admin = "rw"` and is answered at once: started, or already running. To
add and index an export, the client commits `export add` and then sends
this request. The same request re-indexes later.

#### Option B: A flag on `export add`

Indexing starts when the commit succeeds.

- **Good:** one step for the client.
- **Bad:** it starts hashing from inside a transaction, and re-indexing
  later still needs A. So it is A plus more.

#### Option C: No new request

Adding an export with `index_at_start` would also index it at once.

- **Good:** nothing new on the wire.
- **Bad:** it changes what the flag means, and gives no way to re-index.

The maintainer picked A. Costs to build and to reverse were not recorded
for any of the three.

### One right or finer ones

[#203](https://github.com/irsync-dev/irsync/issues/203) asked whether to have one right or
finer ones (read-only status, manage grants, manage exports). The design
settled on one key with two levels, `rw` and `ro`. On 2026-11-24 the right
was first written `manage = "admin" | "status"`, and became
`admin = "rw" | "ro"` the same day (status updates on
[#203](https://github.com/irsync-dev/irsync/issues/203)). Finer rights were not
weighed further in the design; no reasons were recorded.

## Decision

We will add an admin service to `irsync/1`: a client with the `admin`
right opens an admin session on a connection's control stream, and the
daemon applies its changes in transactions with the code the local
commands use. The parts follow in the order they were decided.

### The right (2026-11-24)

`admin` sits on the client entry, beside `all_exports` and `all_paths`:

```toml
[clients.mylaptop]
client_id = "3f1a…"
all_exports = "rw"
all_paths = "rw"
admin = "rw"
```

- `admin = "rw"`: read, and change exports, clients and grants.
- `admin = "ro"`: read status and config only.
- Left out: no admin access.
- Only named clients (`[clients.NAME]`) can hold it.

`admin = "rw"` is as strong as `all_paths = "rw"`. Either can get the
other: an admin can grant itself `all_paths`, and `all_paths` can write
`irsync.toml`. Both are "the whole account" in the threat model. From
that followed:

- The ssh setup sets `admin = "rw"` together with `all_paths = "rw"`, with
  no flag. A sync-only setup was left to
  [#286](https://github.com/irsync-dev/irsync/issues/286).
- On the server, `irsync client set NAME admin=rw` gives the right by
  hand.
- `book/src/explanation/threat-model.md` says that `admin = "rw"` is the
  whole account, like `all_paths = "rw"`.

What is true now: [#383](https://github.com/irsync-dev/irsync/pull/383) closed
[#286](https://github.com/irsync-dev/irsync/issues/286) on 2026-11-29. `irsync pair` still
sets both rights by default. With `--export`, `--all-exports` or `--admin`
it sets exactly what was asked, and `admin` only with `--admin`
(`book/src/how-to/pair.md`;
[ADR-0011](ADR-0011-pairing-and-first-use-over-ssh.md)).

In the code, `admin` is the third entry of `RIGHTS` in
`crates/irsync-engine/src/config/clients.rs`, so the reader, the writer,
`client set`, `client list` and `grant list` pick it up. `Grants` in
`crates/irsync-daemon/src/authz.rs` carries `admin`, and `is_empty` counts
it, so a client whose only right is `admin` passes the gate before the
`Hello`.

### The session and its transactions (2026-11-24)

1. The client opens a stream on a connection and sends a `Hello` that asks
   for admin. The daemon looks up the client's `admin` right. A client
   without one gets the plain refusal, and the stream closes. That is a
   client that holds some other right, such as a grant. A key with no
   right at all never gets this far: the daemon closes its connection
   before it reads the `Hello`
   ([ADR-0002](ADR-0002-peer-identity-and-grants.md)), so it sees no
   message at all.
2. The stream is now inside a transaction: an implicit begin.
3. The client sends changes. The server checks only that each is well
   formed, and stores it. It does not answer each change.
4. The client sends `COMMIT`. The server:
   - takes the config lock, waiting for it up to `LOCK_WAIT` (2 seconds,
     in `crates/irsync-daemon/src/authz.rs`), the way the daemon's automatic
     exports do; the local commands fail at once instead. If the lock is
     still held, it answers NACK "busy";
   - loads the config;
   - checks that the client still has `admin = "rw"` in that config;
   - applies the changes in order to the config in memory, with the same
     `manage` functions the local commands use;
   - checks the end result: the committing client must still exist and
     still hold `admin = "rw"`. A client cannot remove or downgrade itself
     remotely;
   - if everything worked, writes the file once and answers ACK; otherwise
     writes nothing and answers NACK.

   As built, the daemon also checks the right once before it takes the
   lock, against the saved config, so a client without `admin = "rw"` is
   refused without waiting for the lock.
5. ACK or NACK ends the transaction. The next one begins at once, on the
   same stream.
6. Reads (list, show, `config get`, `config list`) are answered at once,
   from the saved config, outside the transaction. They do not see pending
   changes. They need `admin = "ro"` or `"rw"`.

Edges:

- Closing the stream without `COMMIT` drops the pending changes.
- A `COMMIT` with no changes answers ACK and writes nothing.
- A transaction holds at most a fixed number of changes; one more is
  refused and the transaction is dropped.
- An idle session times out and closes.
- The lock is held only during a commit. Two admins collecting changes at
  the same time do not block each other; the later commit sees the earlier
  one's result.

No version check: a commit carries no "only if unchanged since I read it"
condition. The last commit wins, as long as every change in it applies
cleanly to the config as it is at commit time; otherwise it is a NACK.

NACK: to a client with `admin = "rw"`, a NACK names the change that failed
(its place in the transaction) and the reason, such as "change 2: /srv/x is
not a directory". To anyone else, a refusal is the plain one that reveals
nothing.

Calls the design's author made while writing it, and marked as its own:

- NACK "busy" when the lock is still held after the wait.
- The server knows the committing client by its `EndpointId`, and looks up
  its entry in the config it loaded for the commit.
- Every read checks the admin right again against the saved config.
- ACK carries a result for each change, so the CLI can print what the local
  command prints (for example how many grant lines a client removal took).
- For `grant add` and `client add`, the CLI reads a key file or key line on
  the client. The file never travels, and the server never reads a file for
  a remote grant.
- `irsync remote` only dials a daemon that is already running, and never
  starts an ssh setup as a side effect.
- One admin session per connection, because the daemon serves one control
  stream per connection. A web interface that wants two at once opens two
  connections. The daemon's accept path stays as it is.
- Write the plan only after [#284](https://github.com/irsync-dev/irsync/issues/284) is
  merged, so the clients and grants messages follow what it actually built.

Replies carry data, not finished text: exports with their paths and
grants, clients with their rights. The CLI prints them as the matching
local command does; a web interface shows them its own way.

### What the builder settled ([#294](https://github.com/irsync-dev/irsync/pull/294), merged 2026-11-25)

The design left these to the builder. The code settled them:

| Left open | Settled as | Where |
| --- | --- | --- |
| Transaction size limit | 100 changes (`ADMIN_MAX_CHANGES`) or 1 MiB of changes (`ADMIN_MAX_PENDING`); going over drops the whole transaction, and its `COMMIT` gets NACK 0 | `crates/irsync-daemon/src/daemon/admin.rs` |
| Request size | 64 KiB per request (`ADMIN_MAX_REQUEST`); a longer one ends the session | same file |
| Idle timeout | 10 minutes (`ADMIN_IDLE`) | same file |
| An `admin = "ro"` client's change: refused at once or at commit | At commit: NACK 0 "not allowed", nothing changes, the session stays open. The right is checked twice: before the lock is taken, so such a client never hears "busy", and again on the config loaded under the lock | `crates/irsync-daemon/src/daemon/admin.rs` (`commit_blocking`), `crates/irsync-daemon/src/manage/admin.rs` (`apply`) |
| Blocking lock and file work | Run off the async runtime with `spawn_blocking` | `crates/irsync-daemon/src/daemon/admin.rs` |
| Message names and layout | `AdminRequest` (`Change`, `Commit`, `Read`), `AdminReply` (`Ack`, `Nack`, `View`, `ConfigText`, a refusal) | `crates/irsync-proto/proto/irsync/v1/admin.proto` |

Other details of the code as built:

- A NACK numbers changes from 1. Change 0 means the whole transaction:
  busy, not allowed, too many changes, or self-protection ("this would take
  away your own admin right").
- Self-protection covers every order of changes: every entry that gave the
  committer `admin = "rw"` must still exist, with its id and the right,
  once all changes are applied.
- The view reply is structured (`View`, `ExportView`, `ClientView`). The
  `config get` and `config list` replies are lines of text (`ConfigText`),
  and `Ack` carries one result line per change. So "replies carry data" holds
  for the view, not for the config reads.
- The reply timeout in `irsync remote` is 60 seconds (`REPLY_WAIT`).

### The remote commands and the CLI (2026-11-24)

`irsync remote SERVERNAME COMMAND ...`

| Group | Remote, `admin = "ro"` | Remote, `admin = "rw"` |
| --- | --- | --- |
| exports | `export list`, `show` | `export add`, `export remove` |
| grants | `grant list` | `grant add`, `grant remove` |
| clients | `client list` | `client add`, `client remove`, `client rename`, `client set` |
| config | `config get`, `config list` | none |

- `SERVERNAME` is a `[servers]` name or an `EndpointId`.
- `COMMAND` takes the same arguments as the local one. Each change in the
  protocol is its own message type, mirroring those arguments.
- A change command opens a session, sends one change and `COMMIT`, and
  prints the result like the local command does. A read sends one read.
- `export add` takes an absolute path or one starting with `~` (the
  server's home), checked on the server.
- A path that looks like an already expanded local home (the shell turned
  `~/Photos` into `/home/me/Photos`) is refused before dialling, with a
  hint to quote it: `irsync remote myserver export add 'photos:~/Photos'`.
  The design wrote the hint with the name and the path as two arguments
  (`export add photos '~/Photos'`); the code prints the `NAME:PATH` form
  that `export add` takes today
  (`crates/irsync-cli/src/program/remote.rs`).
- `irsync remote --help` lists the commands that work remotely.

### Protocol and versions

- The first design added a `Hello.Direction` value `ADMIN` and took
  `PROTOCOL_VERSION` to 7. Main was already at 6 from an unreleased change;
  the last release spoke 5.
- A rework of the handshake right after
  ([#309](https://github.com/irsync-dev/irsync/pull/309)) gave `Hello` one request and one
  reply and took the version to 8. Since then the admin `Hello` carries the
  request `OpenAdmin`, and the daemon answers `AdminReady` before the
  session starts (`crates/irsync-proto/proto/irsync/v1/common.proto`). See
  [ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md).
- The second design took the version from 8 to 9
  ([#342](https://github.com/irsync-dev/irsync/pull/342)).
- Today `PROTOCOL_VERSION` is 11 (`crates/irsync-proto/src/lib.rs`); the
  later steps belong to other ADRs.

An older daemon: the first draft expected it to refuse the unknown
direction. The check against the merged code showed that the daemon checks
the protocol version first, so it answers `VERSION_MISMATCH` ("daemon
speaks 5"). The CLI turns that into a plain message. The design worded it
"myserver runs an older irsync without remote admin: update it there".
Since [#309](https://github.com/irsync-dev/irsync/pull/309), which made a version 7
daemon's refusal unreadable, it reads
`myserver runs an older irsync: update it there`
(`crates/irsync-client/src/admin.rs`).

### Audit log (2026-11-24)

- Each applied change: one `info` line with the client's name and what
  changed, for example `admin: mylaptop added export photos at ~/Photos`.
- A NACK or a refused session: one `warn` line with the client's name (or
  its `EndpointId`) and no detail.
- Reads are not logged.

### `export set` and `export rename` as changes (2026-11-26)

Two more change messages, `ExportSet` and `ExportRename`, mirror the local
commands:

- `export set NAME KEY=VALUE...`: `read_only`, `index_at_start` and
  `fsync`, each `true` or `false`.
- `export rename OLD NEW`.

They go through the same engine as the other changes: applied in order,
all or nothing, and the ACK carries the line the local command prints.
Each gets an audit summary (`set export photos read_only=true`,
`renamed export photos to pictures`). An export's index belongs to its
path, not its name, so a rename keeps the index.

### Starting an indexing run (2026-11-26)

A request of its own, `StartIndex`, sent outside the transaction like a
read.

- It needs `admin = "rw"` in the saved config, checked at the request.
- It names one export, by name, as it stands in the saved config. Changes
  not yet committed are not seen: add the export, commit, then ask to index
  it.
- The daemon hashes the export's folder in the background, with the same
  code as `index_at_start`, and answers at once.
- The answer is one of: started, with the run's status; already running,
  with the status of the run in progress; or an error (no such export, or
  the index cannot be opened), after which the session stays open.
- A second run is never started for the same folder. Two exports with the
  same path share one index and so one run.
- A client with only `admin = "ro"` gets "not allowed" as an error answer,
  and the session stays open. This was the design author's call: the client
  has the admin right, so it learns nothing it may not know. The log gets
  the warning line, as for a NACK.
- The audit log gets one `info` line: `admin: mylaptop started indexing
  export photos`. When a run ends, one `info` line with its counts, as
  `index_at_start` writes, and one `warn` line per file that failed, with
  its path: the log is the server owner's.
- A run goes on when the session or the connection ends. It also goes on
  if the export is removed or renamed meanwhile: it hashes a folder, and
  the index stays with the folder.

### Asking what is being indexed (2026-11-26)

A read, `ReadIndexing`. It needs `admin = "ro"` or `"rw"`, and is answered
from memory, not from the config file. For each export path the daemon has
indexed or is indexing since it started, it lists the latest run:

- the export's name when the run started, and the path;
- who started it: a client, by the name the audit log writes, or
  `index_at_start`;
- when it started and, once over, when it ended (Unix seconds);
- the counts so far: files examined, files hashed, bytes hashed, files
  that failed;
- once over: whether the walk was incomplete, and the error text if the
  run failed as a whole (for example the folder is gone).

Only the latest run per path is kept; a new run replaces the finished one.
So the list has at most one line per indexed path, and a short run that
finishes between two polls still shows how it ended. Runs that
`index_at_start` starts go through the same table, so a web interface sees
them too. The paths of failed files stay out of the answer, for `ro` and
`rw` alike (decided by the maintainer: counts only, for every client).

### The CLI for indexing (2026-11-26)

- `irsync remote SERVER index NAME` starts the run, then polls the indexing
  read about once a second until the run ends. It prints the summary line
  that local `irsync index --export NAME` prints. It exits 23 when files
  failed or the walk was incomplete, as locally. Unlike the local command
  it does not list the files that failed: it says how many, and that their
  paths are in the server's log. On "already running" it waits for that run
  instead. Ctrl-C leaves the run going on the server and says so. Waiting
  by default was the design author's call: it matches the local command.
- `irsync remote SERVER index` with no name prints the indexing read, one
  line per path.

As built ([#342](https://github.com/irsync-dev/irsync/pull/342)): exit 1 when the run
failed as a whole, and 130 on Ctrl-C.

### What the builder settled for indexing ([#342](https://github.com/irsync-dev/irsync/pull/342), [#351](https://github.com/irsync-dev/irsync/pull/351))

- The run table lives on the daemon's shared state
  (`crates/irsync-daemon/src/daemon/indexing.rs`), with counters the
  indexer updates as it goes.
- A requested run on a fresh `index_at_start` export is claimed before the
  export's own start tasks, so the `index_at_start` run finds it going and
  does not start a second one.
- There is no cap on how many runs hash at once across exports. Each run
  uses `HASH_WORKERS`. The design left a cap open; none was added.
- A run that stops before its end (its task panicked, or the daemon is
  stopping) ends with the error "the run stopped before its end", so a
  path never stays "running".

## Consequences

### What gets better

- A server is managed without a shell on it, over the connection a sync
  uses. No port is opened for it.
- A web interface has a way in as an ordinary client
  ([#358](https://github.com/irsync-dev/irsync/issues/358)).
- Remote and local commands share one engine, so they check the same
  things and print the same lines.
- A change that fails leaves the config file as it was.
- Every remote change is in the server's log, with the client's name.

### What gets worse, or harder

- There is one more right that is "the whole account". A client paired
  with defaults holds it.
- The daemon keeps state per admin stream: the pending changes, bounded by
  the limits above.
- The last commit wins. Two admins who change the same thing do not learn
  of each other.
- A client learns of changes and of progress only by asking.
  `irsync remote SERVER index NAME` polls once a second.
- The indexing status is lost when the daemon restarts, and runs started
  by hand with `irsync index` on the server never show.
- An admin session's trace or capture holds the config it carries: export
  paths, client names and ids.

### Risks

- A stolen key with `admin = "rw"` can add an export for any path and
  grant it to itself. It is as strong as `all_paths = "rw"`. Reduced by:
  only named clients can hold the right; `irsync pair` can set up a client
  without it ([#383](https://github.com/irsync-dev/irsync/pull/383)); the threat model says
  so plainly.
- An admin locks itself out. Reduced by the self-protection check at
  commit: a client cannot remove, rename away or lower its own
  `admin = "rw"` remotely.
- A client holds the daemon with a huge or endless transaction. Reduced by
  the limits on changes, bytes, request size and idle time.
- Several indexing runs at once load the server, since nothing caps them.
  Watched, not reduced; see "Open points".

### Bugs found after the merge, and their fixes

The final review of [#203](https://github.com/irsync-dev/irsync/issues/203) listed three small
gaps in [#294](https://github.com/irsync-dev/irsync/pull/294). Two became
[#299](https://github.com/irsync-dev/irsync/issues/299), fixed by
[#427](https://github.com/irsync-dev/irsync/pull/427) on 2026-11-30:

- A change over 64 KiB got the wrong message. The daemon refused it but
  kept the stream open without reading it. A client whose change was
  larger than the stream's window stayed stuck writing, never read the
  refusal, and reported "rejected". The daemon now stops the receive stream
  before it refuses, so the client's write fails at once and it reads
  "request too large".
- The 60 second limit covered only reading the reply, so a server that
  never reads could hang `irsync remote` while it sent. Opening the stream,
  sending and reading now share one limit, and so does each status check
  that `remote index NAME` makes while it waits.

The third gap, as recorded in [#294](https://github.com/irsync-dev/irsync/pull/294): in a
client trace, the reply direction had no closing event: the client read
its replies without reading to the end of the stream
(`crates/irsync-client/src/admin.rs`), so only the sent direction got a
`FINISHED` event. Closed on 2026-12-11: after the last answer the client
reads on to the server's end of the stream, for at most 500 ms
(`END_WAIT`), and the trace records it. The server ends its side as soon
as it has the client's end, one round trip, so this costs nothing in
practice; a server that never ends it delays the client by 500 ms and
changes nothing else ([#583](https://github.com/irsync-dev/irsync/issues/583)).

[#342](https://github.com/irsync-dev/irsync/pull/342) left three points, and
[#351](https://github.com/irsync-dev/irsync/pull/351) settled them on 2026-11-28:

- Runs were matched by their start time in whole seconds. `IndexRun` gained
  `run`, a number counted from 1 since the daemon started, and the CLI
  follows its run by that number.
- A run that ended and was replaced by a newer one between two polls was
  printed with its last seen counts, so the exit could be 0 where 23 was
  due. Now the command says that how it ended is not known, points to
  `irsync remote SERVER index`, and exits 1.
- Two exports that reached one folder through a symlink could be hashed by
  two runs at once. Runs are now keyed by the folder with symlinks
  resolved, so they share one run and one entry in the status. The path
  shown is the one the export names.

### Open points

- The interactive shell, and several changes in one CLI call:
  [#300](https://github.com/irsync-dev/irsync/issues/300), part 1. It should start with a
  design: what `irsync remote SERVER` with no command shows, how commands
  map to changes in the session, and when it sends `COMMIT`.
- Remote `config set` and `config unset`: out until something needs them.
  They need a decision on which `[daemon]` keys are safe to change remotely
  (identity, listen addresses, `allow_all_paths` and so on), and whether
  the daemon must reload.
- A stream that pushes news: [#362](https://github.com/irsync-dev/irsync/issues/362). It could
  replace the polling of `ReadIndexing`.
- The web interface itself: [#358](https://github.com/irsync-dev/irsync/issues/358).
- A cap on concurrent indexing runs: left open in the second design, not
  built.
- Stopping a run, run history across restarts, and a percentage: non-goals
  so far.
- [#461](https://github.com/irsync-dev/irsync/issues/461): an unused import warning for
  `REPLY_WAIT` in `crates/irsync/tests/admin_session.rs` when the tests
  build without the `netsim` feature. Open.

## Impact

- **Users:** a new right, `admin = "rw"` or `"ro"`, on `[clients.NAME]`.
  A new command, `irsync remote SERVER COMMAND`, with the export, grant,
  client, `show`, `config get`, `config list` and `index` commands.
  `irsync pair` gives `admin = "rw"` by default. Exit codes of
  `remote index NAME`: 23, 1 and 130 as described above.
- **Wire protocol:** new messages in
  `crates/irsync-proto/proto/irsync/v1/admin.proto`, and the admin request
  and reply in `common.proto`. Version 7 for the service, 9 for the second
  design. An older daemon and a newer client do not talk; the client says
  so in plain words.
- **Stored state:** a new key, `admin`, in `irsync.toml`. Remote changes
  write the same file as the local commands, under the same lock. The
  indexing status is not stored.
- **Security:** `admin = "rw"` is the whole account. A client without
  `admin` gets only "not allowed". The indexing status never names a file
  inside an export. See `book/src/explanation/threat-model.md`.
- **Platforms:** none recorded. The remote home-path check handles Windows
  home paths too (`crates/irsync-cli/src/program/remote.rs`).
- **Dependencies:** none.
- **Performance:** a commit holds the config lock only while it applies,
  and waits at most 2 seconds for it. An indexing run uses `HASH_WORKERS`
  and holds no lock on the config. No measurements were recorded.
- **Documentation:** `book/src/how-to/remote-admin.md`,
  `book/src/how-to/seed-the-index.md`,
  `book/src/reference/management.md`,
  `book/src/reference/command-line.md`,
  `book/src/reference/protocol.md`,
  `book/src/reference/configuration.md`,
  `book/src/explanation/threat-model.md` and `book/src/how-to/pair.md`.

## Implementation

The order of work was fixed in the design: first
[#284](https://github.com/irsync-dev/irsync/issues/284) (rights on the client entry and
`client set`, [#290](https://github.com/irsync-dev/irsync/pull/290)), then the admin
service ([#294](https://github.com/irsync-dev/irsync/pull/294), 2026-11-25), then remote
`export set`, `export rename` and indexing
([#342](https://github.com/irsync-dev/irsync/pull/342), 2026-11-27) with its follow-ups
([#351](https://github.com/irsync-dev/irsync/pull/351), 2026-11-28), and the two edge cases
of `irsync remote` ([#427](https://github.com/irsync-dev/irsync/pull/427), 2026-11-30).
Everything went straight in, with no flag.

Where the code lives today:

- The wire messages: `crates/irsync-proto/proto/irsync/v1/admin.proto`.
- The engine, pure on a config message:
  `crates/irsync-daemon/src/manage/admin.rs`.
- The daemon's side of the session:
  `crates/irsync-daemon/src/daemon/admin.rs`.
- The indexing runs: `crates/irsync-daemon/src/daemon/indexing.rs`.
- The client's side of the conversation:
  `crates/irsync-client/src/admin.rs`. [#427](https://github.com/irsync-dev/irsync/pull/427)
  moved it out of the binary into the library so tests can call it.
- The command line and its printing:
  `crates/irsync-cli/src/program/remote.rs`.

### How we know it works

- `crates/irsync/tests/manage_admin.rs` tests the engine: a transaction
  whose later change fails applies nothing, and a client cannot remove,
  rename or lower itself.
- `crates/irsync/tests/admin_session.rs` tests the session against a real
  in-process daemon: a NACK leaves the file unchanged; a client without
  `admin` is refused; `admin = "ro"` reads but cannot commit; a client
  that loses `admin` mid-session; the limits; two admins committing at
  once; a held lock makes a commit busy; an idle session is closed;
  starting and polling a run; "already running"; two exports of one folder
  sharing a run; an `index_at_start` run in the status; and that the status
  carries no file paths.
- The two fixes of [#427](https://github.com/irsync-dev/irsync/pull/427) each have a test
  there that fails with its fix undone. The timeout test runs on tokio's
  paused clock through the in-process fault layer
  ([ADR-0025](ADR-0025-network-fault-testing.md)).
- `crates/irsync/tests/remote_e2e.rs` runs `irsync remote` end to end.

### When to revisit

- When the web interface ([#358](https://github.com/irsync-dev/irsync/issues/358)) or the
  interactive shell needs something the service lacks: remote
  `config set`, a news stream, or several sessions on one connection.
- When two admins overwriting each other becomes a real problem: the
  version check on commit was turned down, not ruled out.
- When indexing runs started together load a server too much: add the cap.
- If finer rights than `rw` and `ro` are wanted.

## References

- [#203](https://github.com/irsync-dev/irsync/issues/203): the admin service, and the list of
  things to decide.
- [#284](https://github.com/irsync-dev/irsync/issues/284) and
  [#290](https://github.com/irsync-dev/irsync/pull/290): rights on the client entry, which
  the `admin` right builds on.
- [#294](https://github.com/irsync-dev/irsync/pull/294): the admin service and
  `irsync remote`.
- [#286](https://github.com/irsync-dev/irsync/issues/286) and
  [#383](https://github.com/irsync-dev/irsync/pull/383): a client that may only sync.
- [#309](https://github.com/irsync-dev/irsync/pull/309): the handshake rework that changed
  how an admin session opens.
- [#300](https://github.com/irsync-dev/irsync/issues/300): later work; part 2 led to
  [#342](https://github.com/irsync-dev/irsync/pull/342) and
  [#351](https://github.com/irsync-dev/irsync/pull/351).
- [#299](https://github.com/irsync-dev/irsync/issues/299) and
  [#427](https://github.com/irsync-dev/irsync/pull/427): the oversized change and the send
  timeout.
- [#362](https://github.com/irsync-dev/irsync/issues/362): the news stream.
  [#358](https://github.com/irsync-dev/irsync/issues/358): the web interface.
- [ADR-0002](ADR-0002-peer-identity-and-grants.md),
  [ADR-0003](ADR-0003-zero-config-single-config-file.md),
  [ADR-0005](ADR-0005-session-index-and-gc.md),
  [ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md),
  [ADR-0011](ADR-0011-pairing-and-first-use-over-ssh.md),
  [ADR-0028](ADR-0028-protocol-capture-and-pbwalk.md) and
  [ADR-0038](ADR-0038-one-job-per-crate.md): the neighbouring decisions.
- `book/src/how-to/remote-admin.md`: how to use it.

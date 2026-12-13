# ADR-0042: `irsync show --debug`, everything irsync knows about its install

- **Status:** Proposed
- **Date:** 2026-12-12
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-cli`, `irsync-engine`, `irsync-daemon`, `irsync-platform`, `area:client`, `area:daemon`
- **Issues:** [#667](https://github.com/irsync-dev/irsync/issues/667)
- **Pull requests:** none yet
- **Supersedes:** none

## Summary

`irsync show` is rebuilt on one gathering layer that looks each fact up
the first time something asks for it. Three outputs read from it:

- `irsync show`: what it prints today.
- `irsync show --debug`: the full report as text: the binary, the
  config, the identities, the daemon and its user service, the index
  databases and the machine.
- `irsync show --debug=json`: the full report as JSON, for tools.

All three hide everything private by default, so any of them can be
pasted into a GitHub issue as it is. Each ends by saying so, and that
`--redacted=no` shows it all.

`--debug` is left out of `--help`; `--redacted` is not.

## Context

When something goes wrong for a user, the first questions are always the
same: which version, which binary, which config, is the daemon running,
under which service, from which binary, what is in the index. Today the
answers are spread over `irsync --version`, `irsync show`, `irsync config
list`, `systemctl --user status irsync`, the state directory and the
user's memory. Asking for each one costs a round trip on the issue.

What exists today:

- `irsync show` (`run_show` in `irsync-cli/src/program.rs`) prints the
  config path, both identities, servers, clients and exports, through
  `manage::show::report` in `irsync-engine`. It prints names, paths and
  full EndpointIds as they are. It generates the client key when there is
  none, and loads the secret key to print the public key line, so it may
  ask for a passphrase.
- The state directory (`config::paths::state_dir`, or `state_dir` in the
  config) holds `daemon.lock` (pid, exe, version of a running daemon; read
  with `irsync_daemon::daemon_lock::probe`), `daemon.log` for a daemon
  that launchd or `pair --no-service` started (the path is chosen in
  `ssh/setup.rs`), and `index/`, one SQLite file per local root,
  `<hash>.v2.sqlite`, with a `meta` table (`root_path`, `last_gc_at`, …)
  and the tables `entries`, `chunks`, `partials`, `sessions`,
  `session_entries`. Files of other schema versions may lie beside them.
  There is no separate runtime directory.
- The user service that `irsync pair` sets up is systemd (Linux) or
  launchd (macOS) only; the helpers are in `irsync-cli/src/ssh/service.rs`
  (`detect`, `is_active`, `unit_path`, `classify`, `MARKER`). `classify`
  stops at the marker and does not say which binary a unit starts. The
  systemd unit logs to the journal. Windows and FreeBSD have no service.
- Identity files are OpenSSH private keys. Their public half is stored
  unencrypted, so the EndpointId and public key line can be read without
  the passphrase.
- Every config table refuses unknown keys (`deny_unknown_fields` in
  `config/reader.rs`): a file with one does not parse.

## Decision

### The flags

On `show` only:

- `--debug[=FORMAT]`: `--debug` and `--debug=human` print the full text
  report; `--debug=json` prints the JSON report. The `=` is required, so
  `show --debug json` is a usage error.
- `--redacted[=yes|no]`: hide what is private, in any of the three
  outputs. On by default; `--redacted` alone is `--redacted=yes`. The
  value goes through `parse_yes_no`, as the other yes/no flags do, so
  `true` and `false` work too. The `=` is required.

`--debug` is hidden from `--help`. `--redacted` is shown there, since it
changes what plain `show` prints.

### The closing line

Every hidden output ends by saying it is hidden and how to turn that
off:

```text
Private details are hidden (names, paths, ids, host and user); --redacted=no shows them.
```

For `show` and `show --debug` it is the last line on stdout. For
`show --debug=json` it goes to stderr, so stdout stays valid JSON; the
JSON's own `"redacted"` field says the same. With `--redacted=no` there
is no such line. `-q` leaves out the stderr line but not the stdout one,
which is part of the output. No short forms: `-D` stays the rsync flag
it is at the top level.

### One gathering layer, filled lazily

A `Facts` value in `irsync-cli` holds the inputs (the global file flags,
the resolved config path) and one lazily filled slot per fact group: the
build, the binary, `PATH`, the config file, the parsed config, the raw
config, the client identity, the daemon identity, the state directory,
the daemon lock, the service, the index, the environment and the system.
Each slot is filled the first time a printer asks for it (`OnceCell`),
and a slot may ask for others (the index needs the state directory, which
needs the config). Each group is a small ordered tree of values
(`Node`), which keeps its fields in the order they were added, in the
text and in the JSON.

Nothing is gathered that the chosen output does not print. Plain `show`
asks for the config, the identities, servers, clients and exports, and
never runs `systemctl` or opens an index.

Gathering only reads, and never stops:

- It never generates a key and never prompts for a passphrase: public
  ids and key lines come from the public half of the key file. Plain
  `show` keeps its current behaviour by generating a missing client key
  itself, before it asks the facts for anything; `--debug` does not, and
  reports the key as missing.
- Index files are opened read-only (`SQLITE_OPEN_READ_ONLY`, as
  `Index::root_of_file` does), with a short busy timeout. SQLite may
  still create a missing `-shm` or `-wal` file beside a WAL database;
  that is accepted. `immutable=1` is not used: it could read a page a
  running daemon is halfway through writing.
- The daemon lock is probed as `daemon_lock::probe` does: it takes the
  lock for an instant and lets go, which changes no file. A variant that
  tells "not held" from "could not check" is added beside `probe`; the
  old one keeps its callers.
- The service manager is only queried (`systemctl --user is-active`;
  `launchctl print`), with a deadline of about 2 seconds: `service::run`
  gets an optional deadline, and `pair` keeps calling it without one.
- A fact that cannot be found (a file that cannot be read, a locked
  database, no `systemctl`) is an `error` in its group, and the output
  goes on. The exit code is 0 unless the output itself cannot be written.
  Plain `show` keeps its current errors: a config that does not parse is
  still a failure there.

### Gather, hide, print

Three steps, the same for every output:

1. **Gather:** the printer asks `Facts` for the groups it prints.
2. **Hide** (with `--redacted`): a `Redactor` rewrites what is printed.
   For `--debug`, it rewrites the report tree, the groups with their
   fields and values, before either printer sees it. For plain `show`,
   it rewrites the finished text.
3. **Print**:
   - **`show`:** the same text as today, through `manage::show::report`
     as now. With `--redacted=no` its output is exactly today's. Hidden
     (the default now), that text goes through the `Redactor`'s
     free-text rule, and ends with the closing line.
   - **`show --debug`:** every group as text, in the order below. The
     layout follows `show`: `label: value` lines, a heading per group.
   - **`show --debug=json`:** every group serialized into one JSON
     object, with a top-level `"format": 1` and `"redacted": true|false`.
     `format` is raised when a field changes meaning or goes away (adding
     fields does not raise it). Group and field names are the same words
     as the text headings.

### What `--redacted` hides

While gathering, `Facts` records what is private: the home directory,
host name, user name and uid, every export root and index root, every
server, client and export name, and every EndpointId. The `Redactor`
holds one stand-in for each, numbered in the order met (config order for
names), so a value has the same stand-in in every group and in every
output. It applies the rules below by field: a path field gets the path
rules, a name field the name rule, and so on. Free text (error messages,
lines from lower layers) gets every recorded value replaced where it
appears: ids as substrings, paths only as whole paths, names only as
whole words. So a server called `a` does not eat every letter a, and a
root `/srv/data` does not cut into `/srv/database`. The net for a field that
missed its rule is that free-text rule: the `Redactor` applies it to
every string in the report that no other rule took, and plain `show`
gets it over its whole output. The printed output gets no further pass,
so labels and JSON keys stay as they are. The rules:

- **Home:** `~`.
- **Host, user, uid:** `<host>`, `<user>`, `<uid>`, also inside paths
  outside the home (`/data/alice/...`, a `PATH` entry, launchd's
  `gui/<uid>`).
- **Names:** server, client and export names become `server-1`,
  `client-1`, `export-1`, numbered in config order, the same number
  everywhere.
- **Roots:** export roots and index roots (the user's data) become
  `<root-1>`, … They keep their depth and whether they exist as fields of
  their own.
- **irsync's own paths outside the home:** the config file, the state
  directory, the key files, the daemon's binary in the lock and the XDG
  folders. Outside the home, `~` does not hide them, so the folder each
  one is in becomes a root too. Not a system folder (`/usr`, `/opt`,
  `/etc`, `/var/lib`, `/bin`, `/sbin`, `/lib`, `/Library`, `/System`,
  `C:\Program Files`, `C:\Windows`), and never `/` or a bare drive. A
  relative path (`--config ./irsync.toml`) is made absolute first. The
  binary this process runs from is not made a root of its own: where
  irsync is installed is useful to know. It is still hidden when its
  folder is a root for another reason, as when the daemon's binary in
  the lock is in the same folder outside the home.
- **EndpointIds:** the first 8 characters, then `…`. Public key lines
  become `<hidden>`, in plain `show` too.
- **Index file names:** an index file is named by a hash of its root's
  full path, so anyone who guesses the path could confirm it. They become
  `index-1`, … with their version suffix.
- **Config values:** the config dump is built from the raw TOML
  (`toml::Table`), so it exists even for a file that does not parse.
  Booleans, numbers and the values of known keys whose values are a fixed
  set of words (such as `admin = "rw"`) are kept; any other string is
  `<set>` (unless a rule above already replaced it). A key irsync does
  not know keeps its name, its value is `<set>`. In a key, only the name
  of a server, client or export is replaced; irsync's own key names
  stay. A config error keeps its kind and its line and column only, since
  TOML errors quote the line they stop at: `unknown key at line 3`. The
  kind is a field of its own, `error_kind`: `TOML syntax`, `unknown key`,
  `open to other users` or `other`.
- **Environment:** the variables irsync reads keep their names. The
  values of the `IRSYNC_*` and `OTEL_*` ones are `<set>`; the others
  follow the rules above. Such a value is hidden elsewhere in the report
  too, unless it is a short plain word (letters, digits, `_`, `-` and `.`,
  under 12 characters, such as `IRSYNC_RSH=ssh`), which would hide every
  `ssh` and `irsync` in it. `IRSYNC_PASSPHRASE` is only ever
  `<set>` or `<unset>`, redacted or not.
- **Keys:** never a private key, redacted or not.

A field with no rule of its own still goes through the free-text rule:
a forgotten rule costs detail, not privacy, for every value that was
recorded.

### The groups

1. **irsync:** version as `--version` long prints it (version, commit,
   dirty, commit date), OS and architecture it was built for, the
   OpenTelemetry feature on or off, the SQLite library version.
2. **Binary:** the path this process runs from (`current_exe`, resolved),
   its size, modification time and SHA-256; the name it was started as.
3. **PATH:** every `irsync` (with `PATHEXT` on Windows) found on `PATH`,
   in order, each marked when it is this binary (same file after
   resolving links); the first is the one a shell would run.
4. **Config:** the config directory; the config file (path, exists,
   size, modification time, whether it parses, the error if not); the
   whole file as a dump of every key, in `config list` order.
5. **Client identity:** the key file in use and where that choice came
   from (`--identity`, `[defaults] identity`, the default, the ssh key),
   exists, encrypted or not, readable by others, the EndpointId and the
   public key line.
6. **Daemon identity:** the same for `[daemon] identity`.
7. **State:** the state directory, where it came from (config or
   default), exists.
8. **Daemon:** `daemon.lock`: held, not held, or could not check; when
   held, pid, exe and version from the lock, and whether that exe is this
   binary and that version is this version.
9. **Service:** the service manager of this system (systemd, launchd,
   none) and whether a user session can reach it; the service file's
   path, whether it exists, and two separate answers: whether irsync
   wrote it (`MARKER`), and the binary it starts and whether that is this
   binary (a new `pub fn` in `service.rs` over the private
   `exec_start_words` and `program_arguments`); active or not. The log:
   the journal under systemd; `daemon.log` in the state directory under
   launchd and for a daemon started in the background (exists, size,
   modification time). That path moves from `ssh/setup.rs` into one
   shared function.
10. **Index:** the index directory and, for each file in it: its name,
    size, schema version (from the name; `v1` for the unversioned name),
    whether this build uses it, its root and whether it still exists,
    `last_gc_at` and the other `meta` values, and the exact row count of
    each table; a timeout or a lock is that file's `error`. Files of
    other versions get name and size only.
11. **Environment:** the variables irsync reads (`IRSYNC_*`, `RUST_LOG`,
    `XDG_CONFIG_HOME`, `XDG_STATE_HOME`, `HOME`, `APPDATA`,
    `LOCALAPPDATA`, `USERPROFILE`, the OpenTelemetry ones), each set or
    not and its value; `IRSYNC_PASSPHRASE` only as set or not.
12. **System:** OS name and version, kernel version (`uname` release and
    version on Unix, the build number on Windows), architecture.

## Where the code goes

- `Facts`, the groups, the `Redactor` and the three printers: a new
  module in `irsync-cli` (`program/show.rs` and children). Plain `show`
  moves there from `run_show`.
- `manage::show::report`, `export_blocks` and `grant_lines` stay in
  `irsync-engine`: `export list` and `grant list` use them too.
- In `ssh/service.rs`: the `pub fn` for the binary a service file
  starts, and the optional deadline on `run`. No copy of either.
- In `irsync-daemon/src/daemon_lock.rs`: the three-way probe.
- Kernel and OS version: a function in `irsync-platform`, as every
  system call must be (`tests/platform_rule.rs`).
- In `irsync-engine/src/index.rs`, next to `root_of_file`: reading an
  index file read-only, its `meta` and its row counts; and the SQLite
  version, so `irsync-cli` does not depend on `rusqlite`.
- In `irsync-engine/src/identity.rs`: reading a key file's public half
  and its encrypted flag without a passphrase.
- `irsync-cli` adds `serde`, `serde_json` and `toml` from the workspace.
  No new dependency in the workspace.

## Tests

- Laziness: plain `show` against a setup where `systemctl` is a fake
  that fails the test when run, and an index file that cannot be opened:
  it succeeds and prints what it prints today.
- Plain `show --redacted=no` prints exactly what `show` printed before:
  the existing tests in `crates/irsync/tests/cli.rs` and elsewhere that
  read `show`'s output pass with `--redacted=no` added, and nothing else
  changed.
- The `Redactor`, as pure functions with table tests: each rule, stable
  stand-ins across groups, whole-word names (a server called `a`).
- End to end, in `crates/irsync/tests`: all six forms, `show`, `show
  --debug` and `show --debug=json`, each with `--redacted=yes` and
  `--redacted=no`, and each without the flag (hidden), against a temp
  config with servers, clients, exports, an encrypted key, an index, an
  unreadable index file, a held daemon lock, an unknown config key, and
  a path outside the home that holds the user name. Checks: every group
  is there in both `--debug` forms; the JSON parses and has `"format": 1`
  and the right `redacted`; no hidden output holds a name, root, index
  hash, full EndpointId, home path, host name or user name from the
  setup, anywhere; the unhidden outputs hold them; every hidden output
  ends with the closing line (stderr for JSON, and stdout is valid JSON)
  and no unhidden one does; nothing was written to the config or state directories apart from
  SQLite's `-shm` and `-wal` (and the client key plain `show` generates
  when there is none); `--debug` prompted for nothing (stdin closed);
  `IRSYNC_PASSPHRASE`'s value appears in none.
- Usage errors: `show --debug json`, `show --redacted=maybe`.
- The service group on Linux against the fake `systemctl` in
  `tests/fixtures/fake-service-bin`.

## Documentation

The book's troubleshooting or bug-report page names `irsync show --debug`
as what to paste into an issue (and `--debug=json` for tools), and says
what is hidden and that `--redacted=no` shows it. The book pages that show `irsync show`'s
output (`reference/command-line.md`, `reference/management.md`,
`how-to/run-the-daemon.md`, `explanation/identity-and-trust.md`) show
the hidden form or say `--redacted=no`, and the command-line reference
lists `--redacted`. Where these chapters feed the man pages
(`tools/build-man.py`), the checked-in Windows text pages are rebuilt.

`show` now hides by default, which a user notices: the release notes
say so under "Upgrading", with `--redacted=no` for the old output. The book
documents the groups, not every JSON field, and points at the `format`
number; a raised `format` goes under "Upgrading" in the release notes.

## Consequences

- Bug reports carry the same facts every time, without a round trip.
- Plain `show` no longer needs the passphrase of an encrypted client key
  that exists: it reads the public half.
- Every output is safe to paste as it is. The price: a user who runs
  plain `show` to read their own setup sees `server-1` and `<root-1>`
  until they add `--redacted=no`. The closing line tells them how.
- A script that reads `show`'s output gets the hidden form; it needs
  `--redacted=no`.
- `--debug=json` is something other tools may come to rely on; the
  `format` number is the promise.
- `--debug` runs `systemctl` or `launchctl` and counts the rows of every
  index, so it can take a moment; each command has a deadline and each
  index a busy timeout. Plain `show` does neither.
- Reading an index may leave a `-shm` or `-wal` file that was not there
  before. SQLite makes and cleans these itself.

## Approaches considered

- **One lazy gathering layer, hiding between gathering and printing,
  three printers (chosen).** Each fact is found once, only when printed;
  the outputs cannot disagree about what is true; and every output,
  text or JSON, is hidden by the same `Redactor`.
- **Hiding as a pass over the finished JSON.** Covers every string with
  one walk, but only the JSON: the text outputs could not be hidden.
  Dropped once `--redacted` applied to all three.
- **Text first, JSON beside it.** Two copies of every group; they drift.
- **A separate hidden command `irsync debuginfo`**, with `--format`,
  `-D` and `--no-redact`. Replaced by flags on `show` at the
  maintainer's call: `show` is already where irsync tells the user about
  itself.
- **A script outside the binary.** Users may have neither uv nor
  Python, and a script could not read the index or the service as
  irsync does.

## Left to the builder

- The exact text layout of `show --debug`, within the style of `show`.
- The list of config keys whose values a redacted dump keeps.
- The deadline and busy timeout values.

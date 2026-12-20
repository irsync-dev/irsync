# ADR-0022: Reload the daemon in place on SIGHUP, and refuse to run it as root

- **Status:** Accepted
- **Date:** 2026-10-29
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-daemon`, `area:daemon`, `area:security`
- **Issues:** [#34](https://github.com/irsync-dev/irsync/issues/34), [#356](https://github.com/irsync-dev/irsync/issues/356), [#433](https://github.com/irsync-dev/irsync/issues/433), [#950](https://github.com/irsync-dev/irsync/issues/950)
- **Pull requests:** none for the reload itself, which predates the project's pull requests (commit `0a174082`). Later: [#5](https://github.com/irsync-dev/irsync/pull/5), [#41](https://github.com/irsync-dev/irsync/pull/41), [#217](https://github.com/irsync-dev/irsync/pull/217), [#248](https://github.com/irsync-dev/irsync/pull/248), [#270](https://github.com/irsync-dev/irsync/pull/270), [#273](https://github.com/irsync-dev/irsync/pull/273), [#282](https://github.com/irsync-dev/irsync/pull/282), [#309](https://github.com/irsync-dev/irsync/pull/309), [#376](https://github.com/irsync-dev/irsync/pull/376), [#436](https://github.com/irsync-dev/irsync/pull/436), [#474](https://github.com/irsync-dev/irsync/pull/474), [#477](https://github.com/irsync-dev/irsync/pull/477), [#955](https://github.com/irsync-dev/irsync/pull/955)
- **Supersedes:** none

This ADR is written after the fact. It records two decisions about how the
daemon process behaves. Its sources are two design specifications,
`docs/superpowers/specs/2026-10-29-daemon-reload-design.md` and
`docs/superpowers/specs/2026-11-16-refuse-root-daemon-design.md`, and the
ruling R34 of section 1.2 in `docs/IRSYNC_DECISIONS.md`. None of these
files exists any more. Where the code has moved on since, the text keeps
the history and says what is true today.

## Summary

On `SIGHUP` the daemon reads `irsync.toml` again and applies the
`[daemon]` table. It binds a new endpoint, lets the old one finish the
sessions it holds, and keeps running unchanged when the reload cannot be
applied. Since 2026-11-16 `irsync daemon` also refuses to start as root
unless the server's owner opts in on the server, and the setup over ssh
never starts a daemon as root. The daemon has not had a security audit,
so root must be a choice, never an accident.

## Context

### Reload (2026-10-29)

The daemon reads `irsync.toml` afresh on every connection. Exports,
grants and host aliases therefore change without a restart
([ADR-0003](ADR-0003-zero-config-single-config-file.md)). The `[daemon]`
table was different: the daemon read it once, at start. A new `listen`
port, another relay, a discovery toggle or a new `idle_timeout` meant
stopping the daemon, and that ends every session in progress.

The zero-config design of 2026-10-23 had listed this as a non-goal:
"Picking up changes to the daemon's own settings (`listen`, relay,
discovery, `idle_timeout`) without a restart. Only exports and grants
are live." The README named it as a limitation, and `TODO.md` carried
it as an open item of medium cost: "a reload path for listen, relay and
discovery". The reload design of 2026-10-29 reversed the non-goal, and
the same commit removed both lines.

### Root (2026-11-16)

[#34](https://github.com/irsync-dev/irsync/issues/34) came from user feedback:
the daemon should refuse to run as root
unless a flag says otherwise.

A daemon that receives a push applies what the client sends: owner,
group, permission bits, device nodes
([ADR-0007](ADR-0007-metadata-and-special-files.md)). As root, any client
with write access to an export can create setuid files owned by root, and
device nodes. With an immediate grant, which the setup over ssh gave by
default at the time, that client could also read and write every file on
the machine ([ADR-0002](ADR-0002-peer-identity-and-grants.md)).

Daemon mode has not had a security audit. Until it has, running it as
root must be a deliberate choice by the person who owns the server. It
must never happen only because they logged in as root.

Before this decision nothing stopped it. The only trace was one line in
the summary of the ssh setup: "warning: the daemon runs as root and this
client can reach every path on HOST".

### Requirements

For the reload, the goals of the design:

- Must: `kill -HUP`, and so `systemctl reload`, makes the daemon
  re-read `irsync.toml` and apply the `[daemon]` table. The design
  listed `listen`, `relay`, `relay_mode`, `portmap`,
  `discovery`, `identity`, `idle_timeout` and
  `dormant_session_timeout`.
- Must: sessions in progress are not interrupted. They finish on the
  connection they started on.
- Must: a reload that cannot be applied leaves the daemon running as it
  was, with a warning that names the problem. The cases named: the file
  does not parse, a port cannot be bound, the identity cannot be read.
- Must: after a reload the daemon says where it can be reached, the way
  it does at start.

For root, the goals and the anti-goals of the design:

- Must: `irsync daemon` refuses to start as root unless the server's
  owner has opted in.
- Must: the ssh setup never starts a daemon as root.
- Must: the refusal says why, and what to do instead.
- Must not: a client can never switch root on for a server. The opt-in
  lives on the server only: its command line or its config file.
- Must not: the ssh setup installs or changes anything on a server before
  it refuses.

### Out of scope

Non-goals of the reload design:

- Applying `state_dir` without a restart. Open indexes live under it. A
  changed `state_dir` is logged at reload and applied at the next
  start.
- Watching the file for changes. See "Options considered".
- Changing the idle timeout of a running session. The new value applies
  to sessions accepted after the reload.

Non-goals of the root design:

- Dropping privileges to another account after start.
- Linux capabilities. A daemon that is not root but was given
  `CAP_CHOWN` or similar is not detected.
- Anything other than the daemon. A sync run as root on the client side,
  and `gc`, `index` and the management commands, stay as they are.
- Keeping daemons that run as root today working. The next start of such
  a daemon fails until its owner opts in. "There are no users to protect
  yet."

Held by other ADRs:

- The config file, and the read of exports, grants and clients on every
  connection: [ADR-0003](ADR-0003-zero-config-single-config-file.md).
- What the relay and discovery settings mean, and the guard that keeps
  syncs off n0's relays:
  [ADR-0009](ADR-0009-discovery-relays-and-isolated-networks.md).
- Idle timeouts and dormant sessions:
  [ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md).
- Which owners and special files a receiver applies, as root or not:
  [ADR-0007](ADR-0007-metadata-and-special-files.md).
- The setup over ssh, now `irsync pair`:
  [ADR-0011](ADR-0011-pairing-and-first-use-over-ssh.md).
- Windows, which has neither the reload nor the root check:
  [ADR-0010](ADR-0010-windows-port-and-platform-crate.md).
- Grants and what an immediate grant reaches:
  [ADR-0002](ADR-0002-peer-identity-and-grants.md).

## Options considered

### Reload

The reload design recorded no list of approaches. Three positions can be
read from the sources. Costs to build and to reverse were not recorded at
the time.

#### Option R1: An explicit reload on `SIGHUP`

The daemon re-reads the file when it is told to. Chosen.

- **Good:** it is what every long-running service offers, and
  `systemctl reload` maps onto it.
- **Bad:** not recorded at the time.

#### Option R2: Watch the config file

- **Bad:** the design declined it as a non-goal: "A reload is an explicit
  request, as with every other daemon; the per-connection read of exports
  and grants stays."
- **Good:** not recorded at the time.

#### Option R3: Do nothing, restart to apply

This was the state until 2026-10-29, and a named non-goal of the
zero-config design of 2026-10-23.

- **Bad:** a restart ends every session in progress.

How to apply the new settings, with a second endpoint or otherwise, had
no recorded alternatives.

### Where the root check sits

The root design named three approaches.

#### Option A1: Check in the `irsync daemon` command

Chosen. It is the only way a user starts a daemon, and the ssh setup
starts the daemon through the same command. Code that uses the daemon as
a library, as the in-process tests do, is not affected.

#### Option A2: Check inside the daemon library

Rejected. It guards against callers that do not exist. And every
in-process test that starts a daemon would fail when the suite runs as
root, for example in a container.

#### Option A3: Let the ssh setup go on as root when the server's config has the opt-in key

Rejected. irsync would have to be installed on the server before the
config could be read. And the simple rule "never as root over ssh" is
easier to trust.

### The open questions of the issue

[#34](https://github.com/irsync-dev/irsync/issues/34) asked three questions.
The maintainer answered each in the
issue.

- Should a first sync to `root@myserver` fail, or should the setup pass
  the flag and keep its warning? Answer: refuse the install when the
  other side has user id 0.
- Should there be a config key as well, for a daemon started by systemd?
  Answer: yes, and off by default, because daemon mode has not had a
  security audit.
- Should the systemd and launchd snippets that the setup prints carry the
  flag? Answer in the issue: mention the flag, but do not add it
  automatically. The design then narrowed this: the snippets stay
  unchanged, because they are never printed for root.

## Decision

### 1. `SIGHUP` reloads the `[daemon]` settings (2026-10-29)

This was ruling R34 in section 1.2 of `docs/IRSYNC_DECISIONS.md`. (That
file used the number R34 for two other rulings as well; this is the one
dated 2026-10-29.)

We reload by building a new endpoint and then retiring the old one.

- On `SIGHUP` the daemon loads the config. A `--listen` given on the
  command line stays in force over the file's `listen`.
- It loads the identity the file names, or generates it, resolves the
  listen sockets and binds a new iroh endpoint with the new relay,
  discovery and port-mapping settings, exactly as at start. Start and
  reload share one function that builds the endpoint from the settings.
- The new endpoint takes over accepting.
- The old endpoint is retired. A task refuses whatever still arrives on
  it, so a dialer with a stale address gets a clean refusal instead of a
  hang. The task closes the endpoint once the connections it accepted
  have all ended, or at shutdown. Each endpoint counts the connection
  handlers it spawned, so "all ended" is exact.
- The identity is whatever the file names. A reload that changes the
  daemon's endpoint id is applied, and logged at `warn`, since clients
  then need the new id.
- `idle_timeout` and `dormant_session_timeout` live in shared state.
  The connection handlers and the collection tasks read them when they
  need them, so the new values apply from the reload on, and nothing is
  rebuilt.
- Start and reload share one announcement: the lines `endpoint id:` and
  `listening on:` on stdout, printed again after every reload that
  worked.
- A reload that fails changes nothing. The daemon logs a warning and
  keeps the endpoint and the settings it had.
- The binary hands the daemon a `Reloader`: the config paths, the
  passphrase source, the command line's `listen`, a `Notify` that the
  `SIGHUP` handler signals, and the announcement callback. Tests hand
  in their own.

The design was implemented the same day, as one commit series on `main`
with no separate plan (commit `0a174082`).

### 2. Log first, announce last (2026-11-12)

[#5](https://github.com/irsync-dev/irsync/pull/5) fixed the order of two
steps. `rebind()` printed
`listening on:` before it logged `settings reloaded`. A watcher that
took the stdout line as "reload done" could read the log too early. The
rule since then: everything a reload logs comes before the announcement,
so the `listening on:` line means the reload is finished.

### 3. The daemon refuses to run as root (2026-11-16)

[#41](https://github.com/irsync-dev/irsync/pull/41), which closed
[#34](https://github.com/irsync-dev/irsync/issues/34).

`irsync daemon` exits with an error when it runs as root, unless one of
two things is set on the server:

- the flag `--run-as-root-i-know-what-i-am-doing` on `irsync daemon`;
- the key `allow_root = true` under `[daemon]`, default `false`.

The details the design fixed:

- "Root" means the effective user id is 0. A start through `sudo` or a
  setuid binary counts.
- The check comes before anything is written or opened: before the
  identity is loaded or created, before any socket is opened, before the
  lock file is taken. Only two things come before the refusal: the async
  runtime is built, and the config file is read to look for
  `allow_root`.
- The exit code is 1, as for other start failures.
- When root is allowed, the daemon warns at every start.

The refusal:

```
irsync daemon: refusing to run as root: the daemon has not had a security audit,
  and as root any client with write access can create setuid files and device nodes.
  Run it as an unprivileged account. To run as root anyway, pass
  --run-as-root-i-know-what-i-am-doing or set `allow_root = true` under [daemon].
```

The design left three things to the builder.
[#41](https://github.com/irsync-dev/irsync/pull/41) settled them:

- How tests make the daemon believe it is root: the environment variable
  `IRSYNC_TEST_EUID_ROOT`, which only a build with the `test-hooks`
  feature reads. It can only add a refusal, never remove one.
- Where the check sits: near the top of `run_daemon`, right after the
  async runtime is built and before the first side effect.
- The wording of the warning: `irsync daemon: warning: running as root:
  any client with write access can create setuid files and device
  nodes`. It is printed, not logged, so `-q` and `RUST_LOG` cannot
  hide it.

[#41](https://github.com/irsync-dev/irsync/pull/41) added two details the
design did not have:

- A config file that does not load is reported as that error, not as
  "refusing to run as root". The owner may have set the key in it.
- `irsync ssh-setup`, the command the setup runs on the server, refuses
  as root too, in case the client's probe did not see it.

### 4. The ssh setup never starts a daemon as root (2026-11-16)

A setup over ssh into a root account is refused, always. The opt-in on
the server does not change that.

The ssh probe already reported the user id (`id -u`) before anything
was installed. When it is 0, irsync stops there. At the time this covered
a first sync, `--ssh`, `--no-remote-dht`, and the automatic recheck
of a saved host whose `ssh` destination is a root account.

The wording in the design:

```
irsync: root@myserver is a root account, and irsync does not set up a daemon as root.
  Use another account on myserver, or set the daemon up by hand:
  https://irsync.org/book/how-to/run-the-daemon.html
```

Two smaller calls went with it:

- The summary line "warning: the daemon runs as root and this client can
  reach every path on HOST" could no longer be reached. It, its test and
  the field it read were removed.
- The systemd and launchd snippets printed after the setup stay
  unchanged. They are never printed for root, so they do not mention the
  flag.

### 4. On a fixed port, close the old endpoint first (2026-12-20)

[#950](https://github.com/irsync-dev/irsync/issues/950). Decision 1 binds
the new endpoint while the old one is still open. With a fixed port in
`listen` that always failed with "Address already in use", so such a
daemon applied no setting at all. The rule now, when the new config needs
a port that one of the daemon's own endpoints holds:

- When nothing about the endpoint changed, it stays, and only the settings
  in shared state are applied. No connection is touched.
  `EndpointOpts::same_endpoint` compares every option. A changed kernel
  limit on UDP buffers counts as a change too, since a socket takes its
  size when it is made.
- Otherwise the daemon closes the old endpoint, then binds the new one.
  Running syncs lose their connection, reconnect and resume
  ([ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md)).
- Addresses in `listen` that the daemon does not hold are tried before
  anything is closed, so a mistake there costs no sync.
- If the new endpoint still cannot be bound, the old one is bound again
  with the options it had, and no setting changes. If that fails too, the
  daemon exits with an error, so that a service manager starts it again.
- An endpoint still in retirement from an earlier reload is closed early
  when its port is needed again.

We did not let the two endpoints share the port (`SO_REUSEPORT`): the
kernel, not the daemon, would then choose which of them gets a packet, and
running connections would lose theirs. Handing the open socket over has the
same problem, as two endpoints would read from it.

A daemon on port 0 reloads as before: the two endpoints have different
ports, and no session is interrupted.

### What changed later, and what is true now

- **The settings a reload applies.** The config keys were renamed after
  the design ([ADR-0003](ADR-0003-zero-config-single-config-file.md),
  [ADR-0009](ADR-0009-discovery-relays-and-isolated-networks.md)): there
  is no `relay_mode` and no `discovery` key today. The book lists
  what a reload applies now: `listen`, `relay`, `dht`, `dns`,
  `mdns`, `congestion`, `pq_key_exchange`, `portmap`,
  `identity`, `idle_timeout`, `dormant_session_timeout` and
  `max_dormant_sessions_per_key`. The last came with
  [#217](https://github.com/irsync-dev/irsync/pull/217), and
  `pq_key_exchange = "require"` with
  [#248](https://github.com/irsync-dev/irsync/pull/248)
  ([ADR-0035](ADR-0035-cryptography-and-key-exchange.md)). The values
  that need no endpoint (the timeouts, the session limit, the
  post-quantum requirement and the relay guard) are set in the daemon's
  shared state by `Shared::apply`, after the new endpoint is bound. The
  relay guard came with
  [#436](https://github.com/irsync-dev/irsync/pull/436), which closed
  [#433](https://github.com/irsync-dev/irsync/issues/433).
- **More settings wait for a restart** (2026-11-25, commit `85c2f34b`,
  which reached `main` with
  [#309](https://github.com/irsync-dev/irsync/pull/309)).
  A reload had warned only for a changed `state_dir`. A changed
  `debug_addr` or `[telemetry]` was ignored without a word, though
  both wait for the next start. Now the reload names each of the three at
  `warn`, for example `debug_addr changed to 127.0.0.1:9464; it takes
  effect at the next start`.
- **The announcement grew.** It also prints `debug port:` when the
  debug port is open, and starts the writer of the `daemon.addr` file
  that the ssh setup reads.
- **The ssh setup sends the signal itself** (2026-11-10, commit
  `794c3f4b`, before the project used pull requests). When
  `irsync ssh-setup` turns the DHT off on a server whose daemon is
  already running, from the same binary at the same version, it sends
  that daemon `SIGHUP` and reports
  `told the daemon to reload its settings`.
- **ssh left the sync command** (2026-11-24,
  [#282](https://github.com/irsync-dev/irsync/pull/282),
  [ADR-0011](ADR-0011-pairing-and-first-use-over-ssh.md)). Only
  `irsync pair` uses ssh now, so the root refusal over ssh is a refusal
  of `irsync pair`. `--ssh` and the automatic recheck during a sync
  are gone. The message today reads: `the ssh account on HOST is root,
  and irsync does not set up a daemon as root.` followed by `Use
  another account, or set the daemon up by hand:` and the book's
  address.
- **Windows has neither** (2026-11-28,
  [#376](https://github.com/irsync-dev/irsync/pull/376); ruling R53 of the
  Windows port, [ADR-0010](ADR-0010-windows-port-and-platform-crate.md)).
  Windows has no `SIGHUP`, so the daemon there does not reload: restart
  it to apply `[daemon]`. And `is_root` is always false there, so a
  daemon run elevated starts like any other.
- **The code moved.** The reload was written in
  `daemon.rs` and `main.rs` of the one `irsync` crate of the time. The
  signal handling went behind the platform module with
  [#270](https://github.com/irsync-dev/irsync/pull/270), and
  [#273](https://github.com/irsync-dev/irsync/pull/273) added the Windows
  side of it and `is_root`. The crate split
  ([ADR-0038](ADR-0038-one-job-per-crate.md)) put the daemon in
  `crates/irsync-daemon` with
  [#474](https://github.com/irsync-dev/irsync/pull/474), and the command in
  `crates/irsync-cli` with
  [#477](https://github.com/irsync-dev/irsync/pull/477). See
  "Implementation".

## Consequences

### What gets better

- A changed port, relay, discovery setting or timeout no longer costs the
  sessions in progress. (On a fixed port that stays the same, a changed
  timeout does not; a changed network setting makes them reconnect, see
  decision 4.)
- A typo in `irsync.toml` cannot take a running daemon down through a
  reload: the daemon keeps what it had.
- Whoever watches the daemon's stdout learns the new address the same way
  as at start.
- A daemon cannot end up as root by accident: not by logging in as root,
  not through `sudo`, not through the setup over ssh.
- No client can turn root on. The opt-in is read from the server's
  command line and config file only.

### What gets worse, or harder

- After a reload two endpoints can be open for a while. The old one stays
  until its last connection ends.
- A client that holds the old address is refused there after the reload,
  and must find the new one.
- A reload that changes `identity` changes the daemon's endpoint id.
  Every client then needs the new id. The daemon warns; it does not
  refuse.
- Some settings still wait for a restart: `state_dir`, `debug_addr`
  and `[telemetry]`. The book adds `index_at_start` on an export the
  daemon has already opened, and notes that the index of a removed export
  stays open until the next start.
- A daemon that ran as root before 2026-11-16 fails at its next start
  until its owner opts in. This was accepted: there were no users yet.
- The ssh setup cannot be used with a root account at all, even on a
  server whose owner has opted in. Such a daemon is set up by hand.

### Risks

Known limits, as [#41](https://github.com/irsync-dev/irsync/pull/41) listed
them:

- If the probe misses root (an unusual `id`), the irsync binary is
  copied to the server before `ssh-setup` refuses. No grant, identity
  or daemon results.
- With `sudo irsync daemon`, the config file that is read for
  `allow_root` depends on which home directory `sudo` keeps.
- A daemon that runs as root today keeps running until its next start.
- The test suite fails when run as real root, because the tests that
  start a daemon are refused. This is the cost of Option A1 for the tests
  that start the binary; the in-process tests are not affected.

Other risks:

- The check looks at the effective user id only. A daemon with
  `CAP_CHOWN` or similar is as dangerous in part and is not detected.
- The root check runs at start only. A reload does not repeat it.

### Open points

- The security audit of daemon mode has not happened. The refusal and
  its wording rest on that.
- Windows has no reload and no check for an elevated daemon. See
  [ADR-0010](ADR-0010-windows-port-and-platform-crate.md).
- Dropping privileges after start, and detecting Linux capabilities, were
  non-goals and stay undone.
- [#356](https://github.com/irsync-dev/irsync/issues/356) asks for a book page
  on running, configuring and debugging
  the daemon under systemd and launchd. It is open.

## Impact

- **Users:** `kill -HUP` and `systemctl reload irsync` apply
  `[daemon]`. New flag `--run-as-root-i-know-what-i-am-doing` and new
  key `allow_root`. A daemon started as root now exits with code 1.
  `irsync pair` into a root account stops before it installs anything.
- **Wire protocol:** none.
- **Stored state:** none. `allow_root` is a new optional key in
  `irsync.toml`.
- **Security:** root is opt-in, on the server only. A reload can change
  the daemon's identity, and says so at `warn`.
- **Platforms:** Unix only, both parts. On Windows
  `on_each_reload_signal` never fires and `is_root` is false.
- **Dependencies:** none.
- **Performance:** none recorded.
- **Documentation:** `book/src/how-to/change-exports.md` ("Reload the
  daemon settings", "What waits for a restart"),
  `book/src/how-to/run-the-daemon.md` ("Do not run it as root", the
  systemd unit with `ExecReload`, the launchd note),
  `book/src/reference/configuration.md` (the `[daemon]` table and
  `allow_root`), `book/src/reference/command-line.md` (the flag),
  `book/src/tutorial/first-sync.md` (the ssh account must not be root)
  and `book/src/reference/limitations.md` (Windows).

## Implementation

Where the code is today:

- The reload: `Daemon::run`, `rebind`, `retire`, `Reloader`,
  `StartOnly` and `Shared::apply` in
  `crates/irsync-daemon/src/daemon.rs`. `run_from_settings` there
  builds the announcement.
- The signal: `on_each_reload_signal` in
  `crates/irsync-platform/src/unix/process.rs` and
  `crates/irsync-platform/src/windows/process.rs`; `send_reload` in
  `crates/irsync-platform/src/unix/daemonize.rs`. `run_daemon` in
  `crates/irsync-cli/src/program.rs` wires the signal to the daemon.
- The root check: `running_as_root`, `ROOT_REFUSAL` and the top of
  `run_daemon` in `crates/irsync-cli/src/program.rs`; the same file
  holds the refusal of `irsync ssh-setup`.
- The refusal over ssh: the probe's `root` field in
  `crates/irsync-cli/src/ssh/client.rs`, and the check after the probe
  in `crates/irsync-cli/src/ssh/onboard.rs`.

### How we know it works

- `crates/irsync/tests/daemon_reload.rs`, in process: a daemon with a
  config file on disk is reloaded; a client reaches it at the new
  address; a connection accepted before the reload still completes an
  exchange afterwards; once that connection ends the old address refuses;
  a reload with a broken config keeps the current endpoint serving. A
  second test checks that a reload applies the relay guard. Five more
  hold decision 4: the endpoint stays when it can, the port is taken over
  when it cannot, also from an endpoint in retirement, a bad new address
  costs nothing, and a failed takeover goes back to the old endpoint.
- The same file, with the binary (Unix only): `kill -HUP` makes
  `irsync daemon` print a new `listening on:` line, and a sync against
  the new address works.
- That binary test, `sighup_makes_the_daemon_listen_anew_and_serve_there`,
  was flaky until [#5](https://github.com/irsync-dev/irsync/pull/5). Measured
  with 8 parallel stress loops
  (`cargo nextest run --stress-count 40`, 320 runs): before the fix 64
  failed, all at the check for `settings reloaded`; after it all 320
  passed.
- A unit test in `crates/irsync-daemon/src/daemon.rs` checks that a
  reload names each setting that waits for a restart.
- `crates/irsync/tests/daemon_root.rs`: as root without the opt-in the
  daemon exits 1 with the message and creates nothing; with the flag, or
  with the key, it starts and warns; `-q` does not hide the warning; a
  broken config is reported as such; not as root nothing changes.
- `crates/irsync/tests/onboard_e2e.rs`: a root account is refused
  before anything is installed; `ssh-setup` itself refuses root and
  grants nothing; `irsync pair` through a root account is refused.
- `crates/irsync/tests/windows.rs`, `the_daemon_does_not_reload`,
  holds Windows to its side.
- [#41](https://github.com/irsync-dev/irsync/pull/41) reported
  `tools/ci.sh check` passing on Linux with 1,726
  tests, and not run on macOS.

### When to revisit

- When daemon mode has had a security audit: the reason given in the
  refusal falls away, and the default may be looked at again.
- When a Windows service is built: reload and elevation there
  ([ADR-0010](ADR-0010-windows-port-and-platform-crate.md)).
- If someone needs a daemon that starts as root and then drops to
  another account.
- If retired endpoints pile up, or the refusal on a stale address
  confuses clients.

## References

- [#34](https://github.com/irsync-dev/irsync/issues/34): the feedback, the
  open questions and the maintainer's
  answers.
- [#41](https://github.com/irsync-dev/irsync/pull/41): the root refusal, with
  its known limits.
- [#5](https://github.com/irsync-dev/irsync/pull/5): the order of log and
  announcement, with the stress numbers.
- Commit `0a174082` (2026-10-29): the reload. Commit `794c3f4b`
  (2026-11-10): the ssh setup sends `SIGHUP`. Commit `85c2f34b`
  (2026-11-25): the warnings for `debug_addr` and `[telemetry]`.
- [#270](https://github.com/irsync-dev/irsync/pull/270),
  [#273](https://github.com/irsync-dev/irsync/pull/273),
  [#376](https://github.com/irsync-dev/irsync/pull/376),
  [#474](https://github.com/irsync-dev/irsync/pull/474),
  [#477](https://github.com/irsync-dev/irsync/pull/477): where the code moved,
  and Windows.
  [#309](https://github.com/irsync-dev/irsync/pull/309): the warnings for
  `debug_addr` and `[telemetry]`.
  [#436](https://github.com/irsync-dev/irsync/pull/436) and
  [#433](https://github.com/irsync-dev/irsync/issues/433): the relay guard a
  reload applies.
  [#282](https://github.com/irsync-dev/irsync/pull/282): ssh moved into
  `irsync pair`. [#217](https://github.com/irsync-dev/irsync/pull/217),
  [#248](https://github.com/irsync-dev/irsync/pull/248):
  settings a reload applies today.
- [#356](https://github.com/irsync-dev/irsync/issues/356): the open book page
  on the daemon under systemd and launchd.
- [ADR-0002](ADR-0002-peer-identity-and-grants.md),
  [ADR-0003](ADR-0003-zero-config-single-config-file.md),
  [ADR-0007](ADR-0007-metadata-and-special-files.md),
  [ADR-0009](ADR-0009-discovery-relays-and-isolated-networks.md),
  [ADR-0010](ADR-0010-windows-port-and-platform-crate.md),
  [ADR-0011](ADR-0011-pairing-and-first-use-over-ssh.md),
  [ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md),
  [ADR-0035](ADR-0035-cryptography-and-key-exchange.md),
  [ADR-0038](ADR-0038-one-job-per-crate.md): the neighbours named above.
- The book: `book/src/how-to/change-exports.md` and
  `book/src/how-to/run-the-daemon.md`.

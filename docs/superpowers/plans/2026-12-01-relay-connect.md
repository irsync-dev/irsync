# Keep sync data off n0's relays: implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** By default a sync runs only over a direct path or a relay that is not n0's; `--relay transfer` allows n0's relays, and the daemon can insist on the same.

**Architecture:** `Relay` gets `Connect` (default) and `Transfer` in place of `Default`. A new module `net/relay_guard.rs` turns iroh's path list into a stream of path classes (direct, n0's relay, other relay) and offers two waits on it: "until allowed, within a timeout" and "until on n0's relay". The client waits before it sends a sync's `Hello` and closes the connection when the path moves to n0's relay mid-sync, letting the existing reconnect loop redial. The daemon does the same after it reads a push or pull `Hello`, closing with code 2 and a fixed reason.

**Tech Stack:** Rust, iroh 1.5 (pinned git rev in `Cargo.toml`), tokio, futures-util, clap.

**Spec:** `docs/superpowers/specs/2026-12-01-relay-connect-design.md` (issue #433).

## Global Constraints

- Relay values, exactly: `connect`, `transfer`, `disabled`, or a URL. `connect` is the default everywhere `default` was.
- `default` is refused with: `relay "default" was renamed: use "connect" (n0's relays to connect, syncs only over a direct path) or "transfer" (syncs may also run over n0's relays)`.
- A URL is guarded like `connect`: only n0's relays are held back, any other relay is allowed.
- `direct_timeout` default `15s`; keys `defaults.direct_timeout`, `servers.*.direct_timeout`, `daemon.direct_timeout`; flag `--direct-timeout` (client only). Precedence: flag, server, `[defaults]`, built-in.
- Client failure message, exactly (`{host}` as typed, `{t}` in the duration format `config get` prints):
  `no direct path to {host} after {t}; n0's relays are used only to connect.\n  Allow transfers over them with --relay transfer, or use your own relay (--relay URL).`
- Daemon start line: `relay: connect (n0)` / `relay: transfer (n0)`.
- Ungated (may use any relay): handshake, iroh's own traffic, `ListExports`, `Probe`, `Admin`, `pair`'s check (everything through `ask_with_retries`). Gated: `Push` and `Pull` sessions only.
- "Almost none" is the bar: a few packets between a path change and the close are accepted. No iroh patch.
- No protocol change. Every `unsafe` needs `// SAFETY:` (none expected). Commits: short summary, blank line, why. No attribution lines.

## Review Focus

1. **A `transfer` client against a `connect` daemon with no direct path:** the client fails with the daemon's reason once, and does not redial forever. Test in Task 5.
2. **A resumed session whose redial meets the daemon's refusal:** after progress in this run, the refusal is retried like an outage, not final. Test in Task 5.
3. **netsim connections (custom transport paths):** they count as direct, so every netsim test still passes with the new default. Test in Task 3; whole suite in Task 7.
4. **A `config set defaults.relay default` or an old `irsync.toml`:** refused with the rename message, and `config get` prints `connect`. Test in Task 1.
5. **A daemon reload changing `relay` or `direct_timeout`:** the next connection uses the new values, like `pq_key_exchange`. Test in Task 5.

---

### Task 1: `connect` and `transfer` replace `default`

**Files:**
- Modify: `crates/irsync/src/config/settings.rs:75-110` (`Relay`, its `Display` and `FromStr`, `DaemonSettings::default`)
- Modify: `crates/irsync/src/config/dial.rs` (`Dial::default`)
- Modify: `crates/irsync/src/net/endpoint.rs:323-328` (builder match)
- Modify: `crates/irsync/src/daemon.rs:1371-1376` (`startup_banner`), `:1279` (unchanged logic, check it still compiles)
- Modify: `crates/irsync/src/cli/mod.rs:832-836, 1292-1297` (help text)
- Modify: every other `Relay::Default` use (`rg -n "Relay::Default"`)
- Test: `crates/irsync/tests/cli.rs:732-748`, `crates/irsync/tests/commands_e2e.rs:1099`, `crates/irsync/tests/manage_config.rs:270,301`, the banner test in `daemon.rs:1437`

**Interfaces:**
- Produces: `pub enum Relay { Connect /* #[default] */, Transfer, Disabled, Url(Url) }`; `impl Relay { pub fn guarded(&self) -> bool }`: true for `Connect` and `Url`, false for `Transfer` and `Disabled`. `pub const RELAY_DEFAULT_RENAMED: &str` holding the refusal text from Global Constraints.

- [ ] **Step 1: Write the failing tests.** In `tests/cli.rs` rename `relay_takes_default_disabled_or_a_url` to `relay_takes_connect_transfer_disabled_or_a_url`: `--relay connect` → `Some(Relay::Connect)`, `--relay transfer` → `Some(Relay::Transfer)`, `disabled` and `https://r` as before; `--relay default` is an error whose text contains `was renamed: use "connect"`. In `settings.rs` unit tests: `"default".parse::<Relay>()` is `Err(RELAY_DEFAULT_RENAMED)`; `Relay::Connect.guarded()`, `Relay::Url(..).guarded()` true, `Transfer`/`Disabled` false; `Relay::default() == Relay::Connect`. In `commands_e2e.rs:1099` expect `"connect\n"`; add a case where `config set defaults.relay default` fails with the rename text. In `manage_config.rs` expect `"connect"` for both defaults. In the banner test, `Settings::default()` gives `relay: connect (n0)`, and `Transfer` gives `relay: transfer (n0)`. Add a config-file test (beside the existing ones in `tests/config_files.rs`) that `[defaults] relay = "default"` fails to load with the rename text.
- [ ] **Step 2: Run them and see them fail.** `cargo test -q -p irsync --all-features --test cli --test commands_e2e --test manage_config --test config_files` and `cargo test -q -p irsync --all-features --lib config::settings daemon::`. Expected: compile errors on `Relay::Connect`.
- [ ] **Step 3: Implement.** Rename the variant, add `Transfer`, `guarded`, the constant and the `FromStr` arm for `"default"`; other unknown words keep the existing message with `expected connect, transfer, disabled or a URL`. In `endpoint.rs` `Connect | Transfer` both build `Endpoint::builder(presets::N0)`. Banner: `Connect` → `connect (n0)`, `Transfer` → `transfer (n0)`. Help: name the four values, one clause each, as in the spec's table.
- [ ] **Step 4: Run the tests again.** Same commands. Expected: pass. Then `cargo test -q --workspace --all-features --no-fail-fast`: no failures. Grep the tests for `"default"` next to `relay` and fix what is left.
- [ ] **Step 5: Commit.** `Rename relay "default" to "connect" and add "transfer"`, body: why `default` is refused rather than kept.

### Task 2: `direct_timeout` and `--direct-timeout`

**Files:**
- Modify: `config/settings.rs` (`Defaults.direct_timeout: Option<Duration>`, `DaemonSettings.direct_timeout: Duration`, its default, and both readers at ~392/~415)
- Modify: `config/servers.rs` (`ServerEntry.direct_timeout: Option<Duration>`, read it as `reconnect` is read)
- Modify: `config/reader.rs`, `config/writer.rs` (the field in `[defaults]`, `[daemon]` and a server's table, as `idle_timeout`/`reconnect` are)
- Modify: `config/keys.rs` (`defaults.direct_timeout` and `daemon.direct_timeout` with defaults; `servers.*.direct_timeout` as `Duration`)
- Modify: `config/dial.rs` (`DialFlags.direct_timeout`, `Dial.direct_timeout`)
- Modify: `cli/mod.rs` (the `--direct-timeout` arg beside `--idle-timeout`, and the two places that fill `DialFlags`, ~1434 and ~1487)
- Test: `tests/cli.rs`, `tests/dial.rs`, `tests/manage_config.rs`, `tests/config_files.rs`

**Interfaces:**
- Consumes: nothing from Task 1 beyond its `Relay`.
- Produces: `pub const DEFAULT_DIRECT_TIMEOUT: Duration = Duration::from_secs(15);` in `config/dial.rs`; `Dial.direct_timeout: Duration`; `DaemonSettings.direct_timeout: Duration`.

- [ ] **Step 1: Write the failing tests.** `tests/cli.rs`: `--direct-timeout 30s` gives `DialFlags.direct_timeout == Some(30s)`; absent gives `None`; `--direct-timeout soon` is an error. `tests/dial.rs`: `direct_timeout_takes_flag_then_server_then_defaults`: flag 5s beats server 10s beats defaults 20s; none set gives `DEFAULT_DIRECT_TIMEOUT`. `tests/manage_config.rs`: `default_of(&p("defaults.direct_timeout"))` and `default_of(&p("daemon.direct_timeout"))` are `Some(vec!["15s".into()])`; `servers.*.direct_timeout` is a known key. `tests/config_files.rs`: a file with all three keys round-trips through read and write.
- [ ] **Step 2: Run them and see them fail.** `cargo test -q -p irsync --all-features --test cli --test dial --test manage_config --test config_files`. Expected: compile errors on `direct_timeout`.
- [ ] **Step 3: Implement** the fields and the precedence with the existing `first`/`of` helpers. The flag uses the same value parser as `--idle-timeout`. Help: `How long a sync waits for a direct path before it gives up, when the relay is n0's (connect) or your own; default: direct_timeout from the server entry, else [defaults], else 15s.`
- [ ] **Step 4: Run the tests again.** Same command. Expected: pass.
- [ ] **Step 5: Commit.** `Add direct_timeout and --direct-timeout`.

### Task 3: Classify paths and wait on them (`net/relay_guard.rs`)

**Files:**
- Create: `crates/irsync/src/net/relay_guard.rs`
- Modify: `crates/irsync/src/net/mod.rs` (`pub mod relay_guard;`)

**Interfaces:**
- Consumes: `Relay::guarded` (Task 1).
- Produces:
  - `#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum PathClass { Direct, PublicRelay, OtherRelay }`
  - `#[derive(Debug, Clone, PartialEq, Eq)] pub struct PublicRelays(Vec<iroh::RelayUrl>)` with `pub fn n0() -> PublicRelays` (the URLs of `iroh::defaults::prod::default_relay_map()`) and `pub fn with(urls: impl IntoIterator<Item = iroh::RelayUrl>) -> PublicRelays` (for tests)
  - `pub fn classify(addr: &iroh::TransportAddr, public: &PublicRelays) -> PathClass`: `Ip` and `Custom` (netsim) are `Direct`; `Relay(url)` is `PublicRelay` when `url` is in the list, else `OtherRelay`.
  - `#[derive(Debug, Clone, PartialEq, Eq)] pub struct RelayGuard { pub public: PublicRelays, pub direct_timeout: Duration }`
  - `pub fn guard_for(relay: &Relay, direct_timeout: Duration) -> Option<RelayGuard>`: `Some` with `PublicRelays::n0()` when `relay.guarded()`.
  - `pub fn selected_classes<'a>(conn: &'a Connection, public: &'a PublicRelays) -> impl Stream<Item = PathClass> + 'a`: the class of the selected path of each `conn.paths_stream()` item that has one; repeats dropped.
  - `#[derive(Debug, thiserror::Error)] #[error("no direct path after {0:?}")] pub struct NoDirectPath(pub Duration);` (use `thiserror` only if the crate already does; else a hand `Display`)
  - `pub async fn wait_allowed(classes: impl Stream<Item = PathClass>, timeout: Duration) -> Result<(), NoDirectPath>`: `Ok` as soon as an item is `Direct` or `OtherRelay`; `Err` after `timeout`, or when the stream ends first.
  - `pub async fn until_public(classes: impl Stream<Item = PathClass>)`: resolves when an item is `PublicRelay`; pending forever when the stream ends.

- [ ] **Step 1: Write the failing unit tests** in the module, on `#[tokio::test(start_paused = true)]` with a `futures_util` channel as the stream: `classify_sorts_ip_custom_n0_and_other` (an `Ip` → `Direct`; a URL from `PublicRelays::n0()` → `PublicRelay`; `https://relay.example.net` → `OtherRelay`); `wait_allowed_returns_on_direct` (`PublicRelay` then `Direct` at 3s → `Ok`); `wait_allowed_accepts_another_relay`; `wait_allowed_times_out_on_n0` (only `PublicRelay` → `Err(NoDirectPath(15s))` at exactly 15s of paused time); `wait_allowed_fails_when_the_stream_ends`; `until_public_fires_on_n0_only` (`Direct`, `OtherRelay` keep it pending; `PublicRelay` resolves it); `guard_for_maps_each_relay` (`Connect` and a URL → `Some` with the given timeout; `Transfer` and `Disabled` → `None`); `n0_list_is_not_empty`.
- [ ] **Step 2: Run them and see them fail.** `cargo test -q -p irsync --all-features --lib net::relay_guard`. Expected: does not compile.
- [ ] **Step 3: Implement.** For `selected_classes`, reuse the selection logic of `watch_paths` in `session/reconnect.rs` (`p.is_selected()`, then `p.remote_addr()`), and have `watch_paths` use `classify` too if that keeps it shorter.
- [ ] **Step 4: Run the tests again.** Same command. Expected: pass.
- [ ] **Step 5: Commit.** `Classify connection paths as direct, n0's relay or another relay`.

### Task 4: The client waits, and closes on n0's relay

**Files:**
- Modify: `crates/irsync/src/session/reconnect.rs` (`ReconnectOpts`, `attempts` at ~636-700)
- Modify: `crates/irsync/src/client/connect.rs:82-90` (`reconnect_opts`)
- Modify: `crates/irsync/Cargo.toml` (dev-dependency: `iroh = { workspace = true, features = ["test-utils"] }`)
- Create: `crates/irsync/tests/relay_guard.rs`

**Interfaces:**
- Consumes: `RelayGuard`, `guard_for`, `selected_classes`, `wait_allowed`, `until_public`, `NoDirectPath` (Task 3); `Dial.direct_timeout` (Task 2).
- Produces: `ReconnectOpts.relay_guard: Option<RelayGuard>` (default `None`, so every existing test keeps today's behaviour); `pub fn no_direct_path_message(host: &str, waited: Duration) -> String` in `reconnect.rs` (the exact text from Global Constraints).

- [ ] **Step 1: Write the failing tests** in `tests/relay_guard.rs`. Set up as iroh's own relay tests do (`iroh::test_utils::run_relay_server()`, and the same TLS trust setup iroh's tests in `endpoint/connection.rs` use for that relay). Daemon: `Daemon::with_home` on an endpoint with `RelayMode::Custom` of the test relay, settings `relay = Url(test relay)`. Client: an endpoint with the same relay and `clear_ip_transports()`, so its only path is the relay. Tests:
  - `connect_client_fails_when_only_n0_relay`: `relay_guard = Some(RelayGuard { public: PublicRelays::with([test relay url]), direct_timeout: 2s })`. The run fails within 10s with an error whose text is `no_direct_path_message("daemon", 2s)`; the daemon's `hello_counter()` stays 0 (no `Hello` crossed the relay).
  - `connect_client_accepts_another_relay`: as above, with `PublicRelays::with([])`. The push finishes and the files match.
  - `unguarded_client_syncs_over_the_relay`: `relay_guard = None`. The push finishes.
  - `guarded_client_on_loopback_runs_as_today`: the ordinary `Harness` (direct loopback paths) with a guard whose public list holds the test relay. The push finishes.
- [ ] **Step 2: Run them and see them fail.** `cargo test -q -p irsync --all-features --test relay_guard`. Expected: does not compile (`relay_guard` field missing).
- [ ] **Step 3: Implement** in `attempts`, between `check_pq_key_exchange` and `run_client_inner`:
  - If `opts.relay_guard` is set: `wait_allowed(selected_classes(&conn, &g.public), g.direct_timeout)`. Log `waiting for a direct path` at info first.
  - On `Err` with no attempt in this run having passed the gate yet: return the error `no_direct_path_message(host, timeout)` at once, as final (host: the part of `remote` before `:`). On `Err` after an earlier attempt passed: treat it as `Next::Retry`, so the outage limit applies.
  - On `Ok`: run the session raced against `until_public(...)` on a second `selected_classes` stream. If `until_public` wins, close the connection (code 0, reason `b"path moved to a public relay"`) and treat it as `Next::Retry`.
  - `connect.rs`: `relay_guard: guard_for(&self.dial.relay, self.dial.direct_timeout)`, except when `self.dial.address` is non-empty (no relay at all then): `None`.
- [ ] **Step 4: Run the tests again.** Same command, then `cargo test -q --workspace --all-features --no-fail-fast`. Expected: all pass.
- [ ] **Step 5: Commit.** `Hold a sync off n0's relays on the client`.

### Task 5: The daemon waits too; the stricter side wins

**Files:**
- Modify: `crates/irsync/src/daemon.rs` (`Shared`: a reloadable guard beside `require_pq` at :81, set at :241 and in `apply` at :116; `handle` after the `Push | Pull` arm at ~674; the session run)
- Modify: `crates/irsync/src/net/endpoint.rs` (new constant beside `PQ_REQUIRED_CLOSE`)
- Modify: `crates/irsync/src/session/reconnect.rs` (`classify` / the `ClosedByDaemon` arm)
- Test: `crates/irsync/tests/relay_guard.rs`, `crates/irsync/tests/daemon_reload.rs`

**Interfaces:**
- Consumes: Task 3's API; `DaemonSettings.direct_timeout` (Task 2); `ReconnectOpts.relay_guard` (Task 4).
- Produces: `pub const DIRECT_REQUIRED_CLOSE: (u32, &[u8]) = (2, b"this daemon allows syncs only over a direct path, and none was found; use a relay of your own (--relay URL)");`. Under `test-hooks`: `Daemon::set_public_relays(&self, PublicRelays)`, so a test can make its local relay count as n0's.

- [ ] **Step 1: Write the failing tests** in `tests/relay_guard.rs` (the Task 4 setup, client with `relay_guard = None`, i.e. `transfer`):
  - `connect_daemon_refuses_a_relayed_push`: daemon `relay = Url(test relay)`, `direct_timeout = 2s`, `set_public_relays([test relay])`. The push fails once, with text containing `allows syncs only over a direct path`; no session was hosted; the client did not redial (count `Reconnecting` states: 0).
  - `connect_daemon_answers_a_listing_over_the_relay`: same daemon; a `ListExports` through `ask_with_retries` succeeds.
  - `transfer_daemon_lets_a_relayed_push_through`: daemon `relay = Transfer` with the hook set. The push finishes.
  - `refusal_after_progress_is_retried`: unit test of the client's decision function: a `ClosedByDaemon` with `DIRECT_REQUIRED_CLOSE`'s reason, after an attempt that passed the gate, is `Next::Retry`; before any, it is final.
  - In `daemon_reload.rs`: `reload_applies_relay_guard`: a reload changing `relay` from `Transfer` to `Connect` and `direct_timeout` to 1s is seen by the next connection (assert through the test above's refusal, or a test-hooks getter, whichever the file already does for `pq_key_exchange`).
- [ ] **Step 2: Run them and see them fail.** `cargo test -q -p irsync --all-features --test relay_guard --test daemon_reload`. Expected: does not compile.
- [ ] **Step 3: Implement.** `Shared` keeps `Mutex<Option<RelayGuard>>` from `guard_for(&d.relay, d.direct_timeout)` (with the test hook's public list when set), refreshed in `apply`. In `handle`, after the `match` lets `Push | Pull` through and before the session starts: if guarded, `wait_allowed`; on `Err` log at info (`rejecting a relayed sync: no direct path`) and close with `DIRECT_REQUIRED_CLOSE`. Run the session raced against `until_public` and close with code 0 when it fires, as on the client. The wait sits outside `HELLO_TIMEOUT`. Client side: in the `ClosedByDaemon` arm, when the reason equals `DIRECT_REQUIRED_CLOSE.1` and an attempt in this run passed the gate, continue as `Next::Retry`.
- [ ] **Step 4: Run the tests again.** Same command, then the workspace run. Expected: all pass.
- [ ] **Step 5: Commit.** `Let a daemon hold syncs off n0's relays too`, body: the stricter side wins, with no protocol change.

### Task 6: Docs

**Files:**
- Modify: `docs/PRODUCT.md:41`, `book/src/how-to/direct-and-relay.md`, `book/src/explanation/connections.md` (Relays section), `book/src/explanation/networking.md:92-97`, `book/src/reference/limitations.md:11-17`, `book/src/reference/configuration.md` (`relay`, `direct_timeout` in `[defaults]`, `[daemon]`, servers), `book/src/reference/command-line.md` (`--relay`, `--direct-timeout`), `book/src/tutorial/first-sync.md:225` (`relay: connect (n0)`), `book/src/how-to/troubleshooting.md` (an entry for the new failure message).

- [ ] **Step 1: Rewrite** each page as the spec's "Docs" list says, in the book's style (short sentences, plain words). `direct-and-relay.md`: replace "Refuse relays" with a section on what the default does, `transfer`, a URL, `--direct-timeout`, and the failure message as the user sees it; keep "disabled" as its own short section. `PRODUCT.md`: "A relay helps the two sides connect; by default the sync itself runs only over a direct path, or over a relay you run." Check every `rg -n "relay" book/src docs/PRODUCT.md` hit for claims that are no longer true.
- [ ] **Step 2: Check the man pages and the book build.** `python3 -m unittest discover -s tools/tests` and `mdbook build book`. Expected: pass, no broken links.
- [ ] **Step 3: Commit.** `Describe connect, transfer and --direct-timeout in the book`.

### Task 7: Full checks and the pull request

- [ ] **Step 1:** `tools/ci.sh check`. Expected: passes (includes the netstress and netsim tests).
- [ ] **Step 2:** `tools/ci.sh typecheck`. Expected: clean on every platform.
- [ ] **Step 3:** If `Cargo.lock` changed (the `test-utils` dev feature can pull in crates): `tools/sync-fuzz-lock.sh` and commit both lock files.
- [ ] **Step 4:** Push, open a PR against `main` with `Closes #433`; say that the CHANGELOG Upgrading entry (`default` is gone, the new default is stricter) is for the next release. Update the issue's status with `/maw:update`.

## Not covered by a test

The mid-sync move from a direct path to n0's relay. The test relay setup cannot drop a direct path that iroh has already chosen, and netsim has no relay. `until_public` is unit-tested (Task 3) and the close-and-retry path is the same one the client already uses for lost connections. Say so in the PR.

# UDP buffer warning Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Warn on the client, once per machine per run, when the client's or the daemon's kernel gives irsync's UDP sockets less buffer than the 7 MiB irsync asks for, with the commands that fix it.

**Architecture:** A probe in `crates/irsync/src/net/udp_buffers.rs` opens a UDP socket, asks for 7 MiB and reads back what the kernel granted. The client probes once per run; the daemon probes once at startup, logs, and sends its result in `HelloAck`. The client's engine emits both results on the event bus; the reporter prints them once each as `irsync: warning:` lines, unless `-q`.

**Tech Stack:** Rust, `socket2` 0.6 (already in `Cargo.lock` through netwatch), prost messages in `proto/irsync/v1/common.proto`.

**Spec:** `docs/superpowers/specs/2026-11-29-udp-buffer-warning-design.md` (issue #375)

## Global Constraints

- Requested size: `7 << 20` bytes, the value of `SOCKET_BUFFER_SIZE` in `netwatch` 0.20.2 (`src/udp.rs:34`); a comment names that source.
- Suggested fix size: 16 MiB, written `16777216` in commands.
- Linux fix: `sudo sysctl -w net.core.rmem_max=16777216 net.core.wmem_max=16777216`. macOS and FreeBSD fix: `sudo sysctl -w kern.ipc.maxsockbuf=16777216`.
- No probe and no warning on Windows.
- irsync never runs `sudo` or changes kernel settings.
- `-q` hides the warning; no other setting silences it.
- Once per machine per run: never per session, per reconnect or per file.
- Any wire change bumps `PROTOCOL_VERSION` (`crates/irsync-proto/src/lib.rs`) in the same change: 10 → 11. No compatibility path.
- Docs follow the book's style (short sentences, plain words); home paths as `~`.

## Review Focus

1. **CI runners and dev machines have the 208 KB default.** Every test that compares a client's stderr exactly would now see the warning. Expected: existing tests unchanged. Pinned in Task 1 (an uncapped override that the test helpers set by default) and verified by the full run in Task 5.
2. **A reconnect repeats `HelloAck`.** Expected: the server warning still prints once. Pinned in Task 5 (`server_warning_prints_once_across_reconnects`).
3. **Several sources in one push** (several sessions to one daemon). Expected: one server warning. Pinned in Task 5 (the reporter dedupes by machine, test `reporter_prints_each_machine_once`).
4. **The live progress block (`-P`).** Expected: the warning lands above the block, not on it. Pinned in Task 5: the reporter prints it through the same path it uses for other lines above the block.
5. **A probe that cannot open a socket** (sandbox, no IPv4). Expected: no warning and no failure; a debug log line. Pinned in Task 1 (`probe_returns_none_when_socket_fails` via the internal `probe_with` seam).

---

### Task 1: The probe

**Files:**
- Create: `crates/irsync/src/net/udp_buffers.rs`
- Modify: `crates/irsync/src/net/mod.rs` (add `pub mod udp_buffers;`), `crates/irsync/Cargo.toml` and root `Cargo.toml` (`socket2 = "0.6"` in `[workspace.dependencies]`, `socket2 = { workspace = true }` in irsync, `cfg(not(windows))` target section is fine), then `tools/sync-fuzz-lock.sh` if `Cargo.lock` changes.
- Modify: `crates/irsync/tests/common/mod.rs` and `crates/irsync/tests/common/bin.rs`: set `IRSYNC_TEST_UDP_BUFFERS=uncapped` on every daemon and client they start, unless the test sets it.

**Interfaces:**
- Produces:
  - `pub const REQUESTED: u64 = 7 << 20;`
  - `#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum ProbeOs { Linux, MacOs, FreeBsd, OtherUnix }`
  - `#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub struct BufferProbe { pub recv: u64, pub send: u64, pub os: ProbeOs }`
  - `impl BufferProbe { pub fn capped(&self) -> bool }`: true when `recv < REQUESTED || send < REQUESTED`.
  - `pub fn probe() -> Option<BufferProbe>`: `None` on Windows or when the socket can't be opened.
  - Under `cfg(feature = "test-hooks")`, `probe()` first reads `IRSYNC_TEST_UDP_BUFFERS`: `uncapped` gives `REQUESTED` for both; `RECV,SEND` (bytes) gives those, with `ProbeOs::Linux`.

- [ ] **Step 1: Write the failing tests** (in the module's `#[cfg(test)]`):
  - `linux_readback_is_halved`: `granted(14680064, ProbeOs::Linux) == 7340032`; `granted(425984, ProbeOs::Linux) == 212992`.
  - `bsd_readback_is_as_is`: `granted(7340032, ProbeOs::MacOs) == 7340032`.
  - `capped_below_requested`: `BufferProbe{recv: 212992, send: REQUESTED, ..}.capped()`, and not capped at `REQUESTED` both.
  - `probe_returns_none_when_socket_fails`: `probe_with(|| Err(io::Error::other("x"))) == None`.
  - `#[cfg(unix)] real_probe_reads_something`: with the env var unset, `probe()` is `Some` with `recv > 0 && send > 0`.
- [ ] **Step 2:** `cargo test -q -p irsync --lib udp_buffers`. Expected: FAIL (module missing).
- [ ] **Step 3: Implement.** `fn granted(readback: u64, os: ProbeOs) -> u64` halves on Linux only. `fn probe_with(open: impl FnOnce() -> io::Result<socket2::Socket>) -> Option<BufferProbe>` sets `SO_RCVBUF` and `SO_SNDBUF` to `REQUESTED`, ignores a failed set (macOS and FreeBSD refuse sizes above `kern.ipc.maxsockbuf`), reads both back and passes them through `granted`. `probe()` calls it with an IPv4 `DGRAM` socket; logs at debug what it found. `ProbeOs` from `cfg(target_os)`.
- [ ] **Step 4:** Same command. Expected: PASS.
- [ ] **Step 5:** Commit: `Probe what UDP buffer size the kernel grants`.

### Task 2: The warning text

**Files:**
- Modify: `crates/irsync/src/net/udp_buffers.rs`

**Interfaces:**
- Consumes: `BufferProbe`, `ProbeOs`, `REQUESTED` (Task 1).
- Produces: `pub enum Machine<'a> { ThisClient, Server(&'a str), ThisDaemon }` and `pub fn warning_lines(p: &BufferProbe, m: Machine<'_>) -> Vec<String>`: empty when `!p.capped()`; lines without the `irsync: warning: ` prefix (the printer adds it).

- [ ] **Step 1: Write the failing tests.** Sizes print as KiB below 1 MiB and MiB from there, rounded down; the size shown is the smaller of `recv` and `send`.
  - `server_on_linux`: `warning_lines(&BufferProbe{recv:212992, send:212992, os:Linux}, Machine::Server("aragorn"))` equals exactly:
    ```text
    the kernel on aragorn limits UDP buffers to 208 KiB; irsync asks for 7 MiB.
    on a link with a long round trip, such as across an ocean, that loses packets and slows the sync down. To fix it on aragorn:
      sudo sysctl -w net.core.rmem_max=16777216 net.core.wmem_max=16777216
      then restart the daemon (irsync pair aragorn, or systemctl --user restart irsync)
    see "Tune the kernel for long-distance links" in the manual
    ```
  - `this_client_on_linux`: the same with "on this machine" for "on aragorn" in both places, and no restart line.
  - `this_daemon_on_linux`: "on this machine", and the restart line reads `  then restart this daemon`.
  - `server_on_macos`: the command line is `  sudo sysctl -w kern.ipc.maxsockbuf=16777216`, restart line as for Linux. FreeBSD the same.
  - `no_lines_when_not_capped`.
- [ ] **Step 2:** `cargo test -q -p irsync --lib udp_buffers`. Expected: FAIL.
- [ ] **Step 3:** Implement `warning_lines` with the text above, copied exactly.
- [ ] **Step 4:** Same command. Expected: PASS.
- [ ] **Step 5:** Commit: `Word the warning for a capped UDP buffer`.

### Task 3: The wire field

**Files:**
- Modify: `proto/irsync/v1/common.proto` (`HelloAck`, new message), `crates/irsync-proto/src/lib.rs` (`PROTOCOL_VERSION = 11`), `crates/irsync-proto/tests/golden_bytes.rs` and any golden file that carries the version, `crates/irsync/src/net/udp_buffers.rs` (conversions), `book/src/reference/protocol.md` (constants table and the handshake paragraph that lists `HelloAck`'s fields).

**Interfaces:**
- Produces:
  ```proto
  // What the daemon's kernel granted its UDP sockets, read at startup.
  message SocketBuffers {
    uint64 recv = 1; // bytes
    uint64 send = 2; // bytes
    Os os = 3;
    enum Os { OS_UNSPECIFIED = 0; OS_LINUX = 1; OS_MACOS = 2; OS_FREEBSD = 3; OS_OTHER_UNIX = 4; }
  }
  ```
  `HelloAck` gains `SocketBuffers socket_buffers = 6; // absent: the daemon did not probe (Windows)`.
  In `udp_buffers.rs`: `impl BufferProbe { pub fn to_wire(&self) -> v1::SocketBuffers; pub fn from_wire(w: &v1::SocketBuffers) -> Option<BufferProbe> }` (`None` for `OS_UNSPECIFIED`).

- [ ] **Step 1: Write the failing tests:** `wire_round_trip` (each `ProbeOs`), `unspecified_os_reads_as_none`; in `golden_bytes.rs` update `protocol_version_is_pinned` and `hello_golden_bytes_carry_protocol_version_10` (rename to `_11`) to 11.
- [ ] **Step 2:** `cargo test -q -p irsync-proto -p irsync --lib`. Expected: FAIL.
- [ ] **Step 3:** Add the message and field, bump the version, write the conversions, update `protocol.md`.
- [ ] **Step 4:** `cargo test -q -p irsync-proto && cargo test -q -p irsync --lib udp_buffers`. Expected: PASS. Fix any other place that builds a `HelloAck` literal (`crates/irsync/src/net/frame.rs:245,257,311`) with `socket_buffers: None`.
- [ ] **Step 5:** Commit: `Carry the daemon's UDP buffer sizes in HelloAck`.

### Task 4: The daemon probes, logs and answers

**Files:**
- Modify: `crates/irsync/src/daemon.rs` (`endpoint_from_settings`, line ~1217: probe right before `build_endpoint`), `crates/irsync/src/session/registry.rs` (`DaemonSessions` gains `pub socket_buffers: Option<BufferProbe>`), `crates/irsync/src/session/engine.rs:1344` (fill `socket_buffers` from it).
- Test: `crates/irsync/tests/udp_buffers_e2e.rs` (new).

**Interfaces:**
- Consumes: `probe()`, `warning_lines(_, Machine::ThisDaemon)`, `to_wire`.
- Produces: every `HelloAck` the daemon sends carries its startup probe.

- [ ] **Step 1: Write the failing test** `daemon_ack_carries_its_probe`: start a daemon in-process with `IRSYNC_TEST_UDP_BUFFERS=212992,212992`, push one file, and assert through the test-hooks `hellos`/capture path, or a client-side hook, that the ack's `socket_buffers` is `recv 212992, send 212992, OS_LINUX`. Use the existing pattern in `tests/capture.rs` if a direct hook is missing.
- [ ] **Step 2:** `cargo test -q -p irsync --all-features --test udp_buffers_e2e`. Expected: FAIL.
- [ ] **Step 3:** Probe once in `endpoint_from_settings`, log each line of `warning_lines(.., ThisDaemon)` with `tracing::warn!`, keep the result in `DaemonSessions`, and send it in every `HelloAck`. A reload doesn't probe again (the sockets keep their size until a restart).
- [ ] **Step 4:** Same command. Expected: PASS.
- [ ] **Step 5:** Commit: `The daemon reports a capped UDP buffer`.

### Task 5: The client warns

**Files:**
- Modify: `crates/irsync/src/session/events.rs` (new event), `crates/irsync/src/session/engine.rs:753` (after the ack, emit the peer's probe), `crates/irsync/src/client/mod.rs` (`sync`, before the first session: probe and emit), the reporter (where `Reporter::with_screen` lives, see `crates/irsync/src/main.rs:257`), `crates/irsync/src/main.rs` (`with_server_name(host)` from the remote operand).
- Test: `crates/irsync/tests/udp_buffers_e2e.rs`, plus reporter unit tests next to the reporter.

**Interfaces:**
- Consumes: `BufferProbe`, `Machine`, `warning_lines`, `from_wire`.
- Produces: `Event::SocketBuffers { server: bool, probe: BufferProbe }`; `Reporter::with_server_name(self, name: String) -> Self`. The reporter prints `warning_lines` for `Machine::ThisClient` or `Machine::Server(name)`, each line as `irsync: warning: {line}`, through the path that keeps lines above the live block, at most once for each value of `server`, and nothing when quiet.

- [ ] **Step 1: Write the failing tests:**
  - `reporter_prints_each_machine_once` (unit): two `server: true` events and one `server: false` event, capped, give the server lines once and the client lines once, in arrival order.
  - `reporter_quiet_prints_nothing` (unit).
  - `client_warns_for_both_machines` (e2e, binary client and daemon with `IRSYNC_TEST_UDP_BUFFERS=212992,212992`): stderr contains `irsync: warning: the kernel on this machine limits UDP buffers to 208 KiB` and `irsync: warning: the kernel on <server name> limits`, each once; exit status 0.
  - `client_quiet_hides_warning` (e2e, `-q`): no `irsync: warning:` line.
  - `no_warning_when_uncapped` (e2e, the helpers' default): no `UDP buffers` text in stderr.
  - `server_warning_prints_once_across_reconnects` (netsim, `tests/netsim.rs` pattern with `with_netsim` and a dropped connection): the server lines appear once.
- [ ] **Step 2:** `cargo test -q -p irsync --all-features --test udp_buffers_e2e` and the reporter's unit tests. Expected: FAIL.
- [ ] **Step 3:** Implement: emit the client's own probe once in `client::sync` after `connect`; emit the peer's probe in the engine after each ack that has one; print and dedupe in the reporter.
- [ ] **Step 4:** Same commands, then `cargo test -q --workspace --all-features --no-fail-fast`. Expected: PASS, with no existing test changed for the warning (Review Focus 1).
- [ ] **Step 5:** Commit: `Warn on the client when either kernel caps the UDP buffers`.

### Task 6: The book

**Files:**
- Modify: `book/src/how-to/troubleshooting.md` (new section "Tune the kernel for long-distance links"; the warning's last line names it), `book/src/explanation/networking.md` (one paragraph under "QUIC" linking to it).
- Check: whether `troubleshooting.md` is a man page chapter in `tools/build-man.sh`; if so, run `python3 -m unittest discover -s tools/tests` and `tools/build-man.sh` into a scratch directory.

- [ ] **Step 1:** Write the section: what the warning means (irsync asks for 7 MiB, a stock kernel gives 208 KiB, and on a long link that costs speed; the measured 9m47s against 3m12s from #375 as the example), why the round trip matters more than the speed (the buffer must hold everything sent but not yet acknowledged, about rate × round trip: 20 MB/s over 143 ms is about 3 MB), the command per OS from Global Constraints, that the daemon must restart to pick it up, and how to keep it after a reboot: Linux `/etc/sysctl.d/90-irsync.conf` with the two `net.core` lines and `sudo sysctl --system`; macOS and FreeBSD `/etc/sysctl.conf` with `kern.ipc.maxsockbuf=16777216`.
- [ ] **Step 2:** `site/build.sh` or `mdbook build book` builds without broken links.
- [ ] **Step 3:** Commit: `Book: tune the kernel for long-distance links`.

### Task 7: Full checks

- [ ] **Step 1:** `tools/ci.sh check`. Expected: exit 0.
- [ ] **Step 2:** `tools/ci.sh typecheck`. Expected: exit 0 (Windows builds the module without the probe).
- [ ] **Step 3:** Real link: build `--release --target x86_64-unknown-linux-musl`, copy to gimli and aragorn, set both machines' `net.core.rmem_max`/`wmem_max` to 212992, restart aragorn's daemon, push, and see both warnings; set 16777216, restart, push, and see none.

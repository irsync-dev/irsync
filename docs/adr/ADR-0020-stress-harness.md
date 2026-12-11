# ADR-0020: Prove correctness with a loop of filegen, irsync and fileset, judged by manifests

- **Status:** Accepted
- **Date:** 2026-10-21
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-stress`, `filegen`, `fileset`, `area:tests`
- **Issues:** [#204](https://github.com/irsync-dev/irsync/issues/204), [#269](https://github.com/irsync-dev/irsync/issues/269), [#389](https://github.com/irsync-dev/irsync/issues/389), [#475](https://github.com/irsync-dev/irsync/issues/475), [#549](https://github.com/irsync-dev/irsync/issues/549), [#550](https://github.com/irsync-dev/irsync/issues/550), [#551](https://github.com/irsync-dev/irsync/issues/551), [#552](https://github.com/irsync-dev/irsync/issues/552), [#553](https://github.com/irsync-dev/irsync/issues/553)
- **Pull requests:** none for the harness itself or for the mode that writes during the sync: both went straight to `main`, before the project used pull requests. Later changes to what this ADR says: [#4](https://github.com/irsync-dev/irsync/pull/4), [#212](https://github.com/irsync-dev/irsync/pull/212), [#215](https://github.com/irsync-dev/irsync/pull/215), [#274](https://github.com/irsync-dev/irsync/pull/274), [#409](https://github.com/irsync-dev/irsync/pull/409), [#464](https://github.com/irsync-dev/irsync/pull/464), [#476](https://github.com/irsync-dev/irsync/pull/476), [#559](https://github.com/irsync-dev/irsync/pull/559), [#580](https://github.com/irsync-dev/irsync/pull/580), [#605](https://github.com/irsync-dev/irsync/pull/605), [#629](https://github.com/irsync-dev/irsync/pull/629)
- **Supersedes:** none

This ADR is written after the fact. It records how the stress harness
`irsync-stress` came to be and what it has shown. Its sources are two
design specifications
(`docs/superpowers/specs/2026-10-21-stress-harness-design.md` and
`docs/superpowers/specs/2026-11-12-concurrent-write-stress-design.md`)
and the harness's decision record (`docs/IRSYNC_HARNESS_DECISIONS.md`).
None of these files exists any more. The ADR covers the loop, its child
processes, how an iteration is judged, the acceptance run, the breadth
sweeps and the campaign matrix, and the mode that writes to the source
while a sync runs. Where the code has moved on since, the text says so
and says what is true today.

## Summary

irsync's correctness is tested by a loop of three separate programs.
filegen changes a tree from a seed, fileset records it in a manifest,
irsync carries tree and manifest to the other side, and fileset checks
what arrived. `irsync-stress` runs that loop on loopback, stops at the
first difference and deletes nothing. The checker shares no code with
irsync, so a bug in irsync cannot hide itself. Since 2026-11-12 a second
mode, `--concurrent`, has filegen write to the source during the sync and
judges every destination entry against the states the source really held.

## Context

By 2026-10-21 irsync, fileset
([ADR-0016](ADR-0016-fileset-manifest-and-verbs.md)) and filegen
([ADR-0018](ADR-0018-filegen-seeded-workload-model.md)) existed and were
tested on their own. They had been built as three legs of one loop, but
nothing ran the loop. The isolated network mode
([ADR-0009](ADR-0009-discovery-relays-and-isolated-networks.md)) had been
built for this: a daemon binds loopback and prints its port, and a client
dials that port with `--address`.

The harness was meant to be two things at once: the long stress test a
developer starts before going home, and, with tiny settings, the
integration test CI runs on every push.

Facts the design had to live with, as written down on 2026-10-21:

- The daemon prints `endpoint id: <id>` and then one `listening on:
  <addr>` line per socket on stdout, before it accepts connections. That
  is the only way to learn the port of a daemon started on port 0.
- filegen refuses an output directory inside the tree it changes. A
  `--seed` run refuses to start if its log or state file exists. Its
  state file is `<out_dir>/filegen-<seed>.state.yaml`, and a resumed run
  appends to the same log
  ([ADR-0019](ADR-0019-filegen-config-log-and-resume.md)).
- fileset keeps its manifest at `<root>/.fileset.sqlite` and skips its
  own manifest when it checks. Closing the SQLite store leaves no side
  files, so the manifest is one file whose bytes stay the same between
  runs.
- Owner and group changes need root on the receiving side, so a test
  cannot rely on them.
- Both irsync programs log with `tracing` to stderr, and `RUST_LOG` sets
  the level.

### Requirements

Goals of the first design:

- Must: one command runs the whole loop from a seed, in either direction,
  for N iterations, and exits non-zero at the first failed check.
- Must: a failed run leaves in one place the seed and settings it started
  from, the manifest of what the destination should hold, fileset's
  report of the differences, and detailed client and daemon logs of the
  failed iteration.
- Must: the same seed and settings give the same sequence of source
  trees.
- Must: a small run works under `cargo test` in CI on Linux and macOS.

Anti-goals of the first design, each a hard rule:

- A run must not clean up after itself. Deleting the root after a failure
  would destroy what the run exists to produce. The root is kept after a
  success too: the tree can be many gigabytes, and deleting it is the
  user's decision.
- The harness must not touch the network beyond loopback.
- The harness must not share code with irsync's own verification.

Goals added on 2026-11-12 for the mode that writes during the sync:

- Must: filegen writes to the source tree while irsync syncs it, in
  `irsync-stress` and in `irsync-netstress`.
- Must: after each sync, every destination entry is checked, content and
  metadata, against the states the source really held.
- Must: a run is repeatable from its seed, including every random choice
  the mode makes.
- Must: no false alarm. A check that rejects a state the source really
  held wastes an hour-long run and teaches people to ignore failures.
- Must: no check that cannot fail. A round must not pass while it tested
  almost nothing, and the checker must not be so generous that a torn
  file passes.
- Must: filegen is not slowed so much that the races stop happening.
- Must: every existing test, mode, sweep and matrix row keeps its
  behaviour exactly. The new campaigns come in addition.

### Out of scope

Non-goals of the first design:

- Tests that a key is refused or that a read-only export refuses a push.
  The harness checks only that its own identity is accepted. Grants are
  in [ADR-0002](ADR-0002-peer-identity-and-grants.md).
- Fault injection: killing the client or daemon mid-transfer, dropping
  the connection, filling the disk. The network half is
  [ADR-0025](ADR-0025-network-fault-testing.md).
- Resuming a stopped stress run. It starts again with a fresh root.
- Two machines. Both sides live on one host.
- Measuring speed, beyond the wall time printed per iteration.

Non-goals of the mode that writes during the sync:

- Running it in CI as a campaign. The campaigns are run by hand.
- Writers that change files through memory-mapped pages. filegen writes
  with ordinary `write` calls.
- A consistent snapshot of the whole tree. Each path is judged alone.

Left to other ADRs:

- What irsync itself does when a source file changes under it:
  [ADR-0015](ADR-0015-source-changes-during-sync.md).
- The fixes for the bugs the harness found: temporary names that fit
  `NAME_MAX` in [ADR-0014](ADR-0014-receiver-write-containment.md); FIFO
  modification times and metadata on hard-linked files in
  [ADR-0007](ADR-0007-metadata-and-special-files.md); the heartbeat for
  the idle watchdog in
  [ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md).
- filegen and fileset themselves: ADR-0016 to ADR-0019, and on Windows
  [ADR-0036](ADR-0036-test-tools-on-windows-and-cross-platform.md).
- `irsync-netstress` and the fault layer: ADR-0025.

## Options considered

The sources name few full alternatives. Each is given here with the
decision it belongs to. For the other decisions: not recorded at the
time.

### Drive the tools: as programs, or linked as libraries

- **Programs (chosen).** The command lines are the contract that the
  tools' own documentation describes, and running the real binaries is
  the point. The harness also keeps its distance from irsync's code.
- **Libraries.** Named and turned down for those reasons. The endpoint id
  is passed around as an opaque string, so even that needs no irsync
  code.

### fileset's manifest store: SQLite or fjall

- **SQLite (chosen).** One file, byte-stable once closed, so the harness
  can compare the two manifests by hashing the files.
- **fjall.** Turned down: it touches lock and journal files on open,
  which would defeat the hash comparison.

### The known `NAME_MAX` bug: fix it first, or let the harness report it

- **Report it (chosen on 2026-10-21).** The bug was not fixed inside the
  harness project. The harness reports it as a failed iteration like any
  other; a run that wants to get past it passes `--filegen-set
  names.max_len=200`; the fix is a follow-up with its own test.
- **Fix it first.** Not chosen then. The acceptance run changed the
  picture the same day (see "The acceptance run").

### A client inactivity timeout by default: yes or no

- **No (chosen).** A hung client is a finding about irsync, and should be
  seen as one, with the logs showing where it stopped.
- **Yes.** Would turn a hang into an exit code. The cost of not doing it:
  an overnight run can hang silently until someone looks.

### Tool versions: run `--version`, or read `CARGO_PKG_VERSION`

- **Run them (chosen).** Simpler, and it proves that each binary can be
  executed before the run touches anything.

### Paranoid sweep: the same seeds again, or new seeds

- **New seeds (chosen on 2026-10-22).** The same seed gives the same tree
  in both tiers. Running seeds 1 to 25 again under `--paranoid` would
  only have added four fields over trees already covered. Seeds 26 to 50
  doubled the trees seen. A seed that fails in one tier can still be run
  in the other, since runs are deterministic.

### Judging a file that changed mid-sync: the faithful rule, or a simpler one

- **Faithful (the user's choice on 2026-11-12).** A state in the middle
  of a filegen step is a state the source held, so it passes.
- **A simpler rule.** No specific one was written down. The design says
  only that the faithful principle wins over any simpler rule, because a
  false alarm is an anti-goal.

### Where the source's history comes from: replay, or recording

- **Replay (chosen by the builder).** Keep a cheap copy of the source at
  the start of each round and replay the round's filegen log onto it with
  filegen's own code. Nothing is recorded while filegen runs, so it stays
  fast.
- **Recording.** Per-step content hashes, plus whatever the in-between
  check needs. The design allowed it if replay turned out awkward. It was
  not needed.

### Learning which files irsync gave up on: a report, or the log text

- **A machine-readable report (the user's choice).** irsync writes the
  files it retried and gave up on, each with the reason.
- **Parsing log text.** Ruled out: the design says the harness never
  parses log text for this.

## Decision

We will prove irsync correct with one loop of three programs that share
no verification code, run by a harness that stops at the first difference
and keeps everything. The parts follow in time order.

### 1. The loop (2026-10-21)

`irsync-stress [OPTIONS] --direction <push|pull> <ROOT> [-- <CLIENT
ARGS>...]` runs, in this order:

1. Check the arguments, find the tools, create the layout under `ROOT`,
   write `run.toml`.
2. Start the daemon on `127.0.0.1:0` with relay, port mapping, DHT, DNS
   and mDNS off. Read its endpoint id and address from stdout.
3. Sentinel round: sync one small file and compare its bytes.
4. First fill: `filegen run --seed S --steps N` on `SRC/data`.
5. `fileset init -q SRC/data`.
6. Per iteration: sync; compare the two manifests; `fileset check -q
   DST/data`; print one line; unless it was the last iteration, resume
   filegen for N more steps and run `fileset update -q SRC/data`.
7. Stop the daemon, print the footer, exit.

Push means the daemon serves the destination and the client sends. Pull
means the daemon serves the source and the client receives. The daemon
serves one export, `data`, read-write for the client's key.

The client always runs with `-a -H --delete --reconnect 0`. `-H` because
filegen makes hard links. `--delete` because filegen removes files and
directories, and without it each removal would show up as an `ADD` in
the check. `--reconnect 0` so that a dead daemon makes the client fail at
once instead of redialling for a day. Arguments after `--` are added to
every sync; they cannot remove the harness's own.

Each side gets its own config directory under `ROOT`, and the client
runs with `HOME` and `XDG_STATE_HOME` pointed below it and
`IRSYNC_PASSPHRASE` unset, so no state of the developer's own account
leaks in or out.

`ROOT` is created if missing and must be empty if it exists. Below it
the run keeps `run.toml`, `SRC/config` and `SRC/data`, `DST/config` and
`DST/data`, `filegen/` (filegen's log and state, outside both trees) and
`logs/`. `run.toml` holds the seed, the settings, each tool's path and
`--version` line, and the daemon's endpoint id and address once known;
reading it must be enough to repeat the run. The defaults are 10
iterations and 100 steps per filegen run, and a seed drawn at random and
printed in the header.

The harness copies the daemon's stderr to `logs/daemon.log` and writes
`=== ping ===` and `=== iteration <i> ===` into the same file before each
sync, so the daemon's side of one iteration can be found. The order
between a marker and lines the daemon wrote just before is best effort.

`--log-level` (default `debug`) becomes `RUST_LOG` for both irsync
programs; the harness passes no `-v`.

`fileset check` runs at its default tier: type, content, symlink target,
device numbers, mode, modification time and size. Owner, group, link
count and xattrs are not compared: owner and group need root, and `-H`
already carries the links. The harness does not expose the tier. A
developer who wants `--paranoid` runs fileset by hand on the kept root.

Exit codes: 0 when every iteration passed, 1 when at least one failed its
check, 2 when the harness or a tool could not run.

The design review added `--max-file-size` and `--filegen-set` (builder
item 7 in `IRSYNC_HARNESS_DECISIONS.md`). filegen refuses a per-file
limit above the total, so a small `--max-total-size` cannot be used
without `--max-file-size`. `--filegen-set KEY=VALUE` hands any filegen
setting through, and was the way to apply the `NAME_MAX` workaround. The
cost: two more flags to keep.

What has changed since, checked against the code:

- The crate was `crates/stress`. It is `crates/irsync-stress` since
  [#464](https://github.com/irsync-dev/irsync/pull/464) (2026-12-02).
- The design spoke of modules, `keygen`, an `authorized_keys` file, an
  `irsyncd.toml` and a client `-F` flag. Today the harness writes one
  `irsync.toml` per side: the daemon's holds `[daemon]` and
  `[exports.data]` with `rw = [<client id>]`; the client's is empty and
  passed as `--config`. The client key comes from `irsync id generate
  --out`. See [ADR-0003](ADR-0003-zero-config-single-config-file.md).
- `irsync id generate` runs with the client's own home too
  ([#215](https://github.com/irsync-dev/irsync/pull/215)); before that a real run read the developer's config.
- The design also had the client run with `IRSYNC_CONFIG` unset. irsync
  no longer reads that variable (ADR-0003), so the harness does not
  touch it. It removes `XDG_CONFIG_HOME` instead, and passes the
  client's file as `--config`
  (`crates/irsync-stress/src/sys/unix.rs`, `client.rs`).
- filegen's default `max_total_size` was 25G in October. It is 4G today
  (`crates/filegen/src/config.rs`).
- The client's inactivity flag was `--timeout`. It is `--idle-timeout`
  since 2026-11-25.

### 2. The child processes (2026-10-21)

These calls were made while building; the design had left them open.
The numbers are the builder items of `IRSYNC_HARNESS_DECISIONS.md`.

**Timeouts and bounds (item 1).** The daemon has 15 s to print its
startup lines. Stopping it sends SIGINT, the signal it handles, waits up
to 10 s, then sends SIGKILL. Joining a log-copier thread and draining the
daemon's stdout after it exited are each bounded at 1 s. Error messages
quote the end of the daemon log, read from its last 64 KiB. Why: every
wait must end, so a stuck child cannot hang the harness or CI, and the
64 KiB bound keeps memory flat on a long run. Cost if wrong: a slow
machine sees a false "daemon did not start" (raise the 15 s), or a daemon
that needs more than 10 s to shut down is killed.

**The daemon's pid is in `run.toml` (item 3)**, as `[daemon] pid`, next
to its endpoint id and address. Why: the SIGINT end-to-end test needs it
to check that the daemon is gone, and it helps anyone looking at a
leftover process. Cost if wrong: none; a stale pid only informs.

**Signal handling (item 4).** A handler for SIGINT and SIGTERM sends
SIGINT to the current foreground child (the client, filegen or fileset
run the harness waits for), then to the daemon, and calls `_exit(130)`.
Each pid sits in its own atomic slot. Both signals are blocked on the
spawning thread from before each spawn until the pid is stored, so a
signal that arrives in between is delivered afterwards, with the pid set.
Rust's standard library does not reset a child's signal mask, so every
child unblocks both signals with `pre_exec`; without that the daemon
would inherit the block and never see its SIGINT. Why: a handler may do
only async-signal-safe work (atomic loads, `kill`, `_exit`), and the
harness runs at most one foreground child at a time, so two fixed slots
cover every child. A `kill` of the harness from outside the terminal then
stops its children too, not only Ctrl-C. Cost if wrong: a child that
ignores SIGINT can outlive the harness, which does not wait for it; and
in the instant between a child being reaped and its slot being cleared, a
signal could reach a process that reused the pid (very unlikely, and only
SIGINT).

Today there is a third slot, for the filegen that runs in the background
in `--concurrent`; the handler sends it SIGTERM, which filegen takes as
"finish the step, save, exit". The child also resets both signals to
their default action, so a harness started as a background job still
stops its children.

**Stopping on Windows** ([#551](https://github.com/irsync-dev/irsync/issues/551),
[#580](https://github.com/irsync-dev/irsync/pull/580), 2026-12-10). Windows has no signals, so each child starts as
the leader of a process group of its own (`CREATE_NEW_PROCESS_GROUP`),
and the harness asks it to stop with Ctrl-Break sent to that group
(`GenerateConsoleCtrlEvent`), which reaches no other process. Ctrl-C is
off in such a group, so a Ctrl-C pressed in the console reaches only the
harness. Its console handler sends Ctrl-Break to each child in the slots,
waits up to 60 s for them, and exits 130; a second event exits at once.
Every child is also in a job object that kills its processes when it
closes, which the system does when the harness ends, however it ends.
That is why the handler waits where the Unix one does not. Meanwhile a
thread that sees a child exit stops there (`signals::hold_if_stopping`),
so the harness neither reports the stop as a failure nor returns and ends
the job early. The `block` guard is a lock the handler takes before it
reads the slots. filegen takes Ctrl-Break as "finish the step, save,
exit" and exits 130, which is also its code when a second event ended it
at once (a Ctrl-Break pressed in the console reaches it as well as the
harness's own), so 130 counts as a clean stop. Ctrl-Break needs a console
the harness and the child share; without one (a detached run), each child
gets a console of its own and is killed instead. Why: Ctrl-Break to a
group is the only polite stop one Windows console program can send
another, and the job is the only way to be sure nothing outlives the
harness. Cost if wrong: a child that needs more than 60 s to stop is
killed by the job when the harness exits, its state unsaved.

**Link kinds on Windows** ([#552](https://github.com/irsync-dev/irsync/issues/552),
[#605](https://github.com/irsync-dev/irsync/pull/605), 2026-12-10).
On Windows a symlink is a file link or a directory link, which neither
the protocol nor `fileset` records. After each quiet sync (`iteration`,
and the quiet sync of a concurrent round) the harness checks each link in
the copy: a directory link exactly when its target is a directory, read
as irsync's planner reads it (`links.rs`). irsync promises that only
across syncs: a link is made with its target's kind, looked at again at
the end of the session if it was made as a file link, and fixed on any
later run. So a link whose target changed kind during the sync is let
off; what the target was is surveyed before the sync. A wrong link fails
the iteration and is listed in `logs/iter-NNNN.links.txt`. The rest of
the Windows tree needs nothing new: filegen and the harness read mode 0
and no owner there, so the judge's mode and owner rules compare nothing;
times are in steps of 100 ns on both sides; filegen makes no junction and
no name Windows cannot hold, so there is nothing of either for the copy
to leave out. Why: a link of the wrong kind does not open, and nothing
else would catch it. Cost if wrong: a link whose target changed kind in
every sync is never held to its kind.

**End-to-end tests on Windows** ([#553](https://github.com/irsync-dev/irsync/issues/553),
[#629](https://github.com/irsync-dev/irsync/pull/629), 2026-12-11). Both
harnesses' `tests/e2e.rs` run on Windows as on Unix. They start the
harness with `process::spawn` (a group and a job of its own) and stop it
with `process::stop` or `sys::interrupt`, so the same code sends SIGINT
or Ctrl-Break; a fake tool is a shell script on Unix and a `.cmd` file
on Windows; the fake that kills the daemon runs `taskkill /f /t` on the
pid in `run.toml`. A CI runner starts the tests with no console, where
Ctrl-Break has nothing to go through and every such test skipped, so each
one first gives itself a console where it has none
(`sys::ensure_console`, `AllocConsole`); the unit tests of
[#551](https://github.com/irsync-dev/irsync/issues/551) do the same and no longer skip. The pull test no longer
requires the ping file in the copy when filegen deleted or renamed it:
which steps a seed takes differs between systems. The campaign scripts
name their programs with `.exe` on Windows (`runs.tool`). Why: the
point of the port is that CI runs these on Windows. Cost if wrong: a test
that opens a console on a desktop shows a window for its run.

**Spawn retries on `ETXTBSY` (item 5).** Every child goes through
`process::spawn`, which retries 10 ms apart, up to 100 attempts. Why:
parallel unit tests write fake scripts and execute them, and on Linux a
fork in another thread can briefly hold the script's write descriptor, so
exec fails with `ETXTBSY`; this hit about one run in eight. Cost if
wrong: a truly stuck `ETXTBSY` delays a failure by up to one second.

**Tool lookup (item 9).** Each tool is looked for next to the harness
binary first, then on `PATH`; `--irsync`, `--filegen` and `--fileset`
override. Why: `cargo build --workspace` puts all binaries in one
directory, so the freshly built tools are used and not whatever is
installed. Cost if wrong: an older installed tool is used when the
sibling is missing; `run.toml` records each path and `--version` line so
this is visible. `cargo test -p irsync-stress` alone does not build the
other binaries; run `cargo build --workspace` first. After the first
review (2026-10-21) the tools are found and run before the root is
touched, so a missing tool leaves no directories behind, and every tool
path is made absolute.

### 3. How an iteration is judged (2026-10-21)

**The sentinel (item 2).** The first sync carries
`.irsync-stress-ping`, with the content `seed=<seed>
started=<timestamp>`. Why: it proves the daemon, the keys and the export
work before any filegen output is involved, so a setup fault is not taken
for a transfer fault; the content makes the file unique per run. A
failure here is exit 2. The file stays in the tree, and filegen may
change or delete it. Cost if wrong: a name clash with a generated file is
possible in principle; the leading dot makes it unlikely.

**Three checks per iteration.** The client's exit code; the BLAKE3 hash
of `SRC/data/.fileset.sqlite` against that of
`DST/data/.fileset.sqlite`, computed by the harness itself and written to
`logs/iter-NNNN.manifest.blake3`; and `fileset check` on the
destination. Any one failing fails the iteration.

**Exit classification (item 8).** Client exit 23 (partial transfer) is a
failed iteration, harness exit 1: it means irsync could not carry what
filegen made, a finding about irsync. Any other non-zero client exit is a
harness error, exit 2: the invocation itself is wrong. After exit 23 the
manifest comparison and the check still run, because the check report is
the main diagnostic. `fileset check` exit 1 is a failed iteration; any
other non-zero exit is a harness error.

**Log content (item 10).** The client's stdout goes to the iteration log
with its stderr; the design had it discarded unless asked for. filegen's
stdout is discarded and its stderr is appended to
`logs/filegen.stderr.log`, one file for every filegen run of the harness.
A filegen failure names that file and filegen's own log. Why: nothing the
client prints should be lost, and a filegen error must survive an
unattended run. Cost: filegen's progress no longer shows on the terminal,
and the irsync logs carry ANSI colour codes, so they need `less -R` or a
filter.

**No inactivity timeout (item 11).** The harness passes none to the
client, for the reason given under "Options considered". The way out:
pass `-- --idle-timeout N` (`--timeout N` at the time). With
`--reconnect 0` the client then fails, and the harness exits 2 and names
the client and daemon logs.

### 4. The acceptance run (2026-10-21)

The design's definition of done: the harness runs to the end with
`--keep-going`, every failure it reports is explained, and the files it
leaves are the ones the design promises. The design expected failures,
because of the `NAME_MAX` bug found while checking the design by hand:
filegen's `long` name class draws names of 200 to 255 bytes, and the
receiver staged each file as `.irsync.<name>.part`, so a name over about
242 bytes failed with `File name too long` and exit 23.

The run used a release build of commit 8cb3102 for all four tools. The
harness changed afterwards only in signal handling, tool lookup order,
absolute tool paths, filegen stderr capture and error wording (703c180,
today `2f851d53`); the loop did not change. Four runs of
`--iterations 300 --keep-going` at
the default size (25G cap, 100 steps) ran at the same time on one 32-core
Linux machine, with roots on a disk-backed filesystem. The two
`names.max_len=200` runs were added during the run; the design had none.
The reason: the `NAME_MAX` bug compounds from its first occurrence and
would otherwise hide everything else.

The commit ids 8cb3102, 703c180, d6092e9 and f9621a2 in this ADR are
from the history before it was rewritten. They name no commit in the
repository today. They are kept as the record wrote them; the dates
and the lists of what each build held say which state was tested.

| run | extra arguments | footer | elapsed | final SRC tree |
| --- | --- | --- | --- | --- |
| push | `--direction push --seed 1` | passed=9 failed=291 | 1772.8 s | 14 GB, 2106 files, 48 FIFOs |
| pull | `--direction pull --seed 2` | passed=29 failed=271 | 1575.5 s | 9.5 GB, 1546 files, 25 FIFOs |
| push-maxlen200 | `--direction push --seed 11 --filegen-set names.max_len=200` | passed=66 failed=234 | 1719.7 s | 13 GB, 2060 files, 60 FIFOs |
| pull-maxlen200 | `--direction pull --seed 12 --filegen-set names.max_len=200` | passed=13 failed=287 | 1766.4 s | 19 GB, 2887 files, 69 FIFOs |

All four runs exited 1. There was no harness error, no client exit other
than 0 or 23, and no manifest hash mismatch in any iteration. A sync took
3.2 to 3.6 s on average, 13.1 s at most. An unattended 300-iteration run
at the default size took about 30 minutes. The trees measured 9.5 to
19 GB per side; with the 25G cap a run needed up to 2 x 25 GB = 50 GB of
disk (worked out from the cap, not measured).

A script over the check reports, client logs and filegen logs put every
one of the 1083 failed iterations down to exactly two irsync bugs:

1. **`NAME_MAX`** (default-size runs only). Client exit 23 with `File
   name too long (os error 36)`; the check reports `DEL` for every file
   whose name is over about 242 bytes (2435 such lines over the push run,
   1735 over the pull run). Such a file never transfers, so nearly every
   later iteration fails: 32 push and 34 pull iterations failed with only
   this bug. On a pull, iterations go clean again when filegen removes
   the long-named files; the pull run has 29 passes scattered through it.

   A second-order effect was seen twice (push iteration 264, pull
   iteration 94): a regular file that filegen had just hard-linked to a
   name over 242 bytes was skipped with `hard link: hard link target
   failed`. The likely cause, not observed directly: irsync sent the long
   name as the link group's first name, and creating it failed. The short
   name kept its old content for one iteration (`CHG`, with blake3, size
   and mtime differing), and the next sync repaired it.

2. **FIFO mtime** (all four runs). A FIFO whose only change was its
   modification time was never updated. This caused all 234 failures of
   push-maxlen200 and all 287 of pull-maxlen200, and came together with
   `NAME_MAX` in 258 push and 236 pull iterations of the default-size
   runs.

All three parts of the definition of done held. The files checked in the
run directories: `run.toml` with its `[daemon]` section, both manifests,
`logs/iter-NNNN.check.txt`, `logs/iter-NNNN.client.log`, and
`logs/daemon.log` with its markers.

Both bugs were fixed the same day (commit 8b4a0159); the fixes are
recorded in ADR-0014 and ADR-0007. With that, the decision not to fix
`NAME_MAX` in this project was overtaken, and the CI test, which had
passed `--filegen-set names.max_len=200` to stay clear of the bug
(builder item 6), dropped that setting on 2026-10-21. It runs filegen's
default names today.

### 5. Breadth sweeps (2026-10-22)

After the acceptance run the harness was used for breadth before depth:
many seeds, short runs. `breadth.sh` runs 20 iterations of 200 steps
under a 4G cap (256M per file), with a 300 s client inactivity timeout,
both directions for every seed, eight runs at a time, and deletes the
root of every passing run.

The first campaign ran on a release build of d6092e9, which held
everything since the acceptance run: the overlapped delta receive,
sub-chunk deltas, cloning the old file into the `.part`, index warm-up,
`-c` re-reading every file, and the heartbeat fix (was R35 in
`IRSYNC_DECISIONS.md`; ADR-0012). Two sweeps ran at once on the 32-core
machine, 16 runs live, roots on the disk-backed home filesystem.

| sweep | seeds | runs | iterations | failed | harness errors | post-check |
| --- | --- | --- | --- | --- | --- | --- |
| normal | 1 to 25 | 50 | 1000 | 0 | 0 | none |
| paranoid | 26 to 50 | 50 | 1000 | 0 | 0 | `paranoid-check.sh`, 50 of 50 clean |

Every iteration logged client exit 0, equal manifest hashes and a clean
default-tier check. In the paranoid sweep the final destination of every
run was compared with the source manifest on every field fileset records
(`--paranoid`: uid, gid, nlink and xattr on top of the default tier).
It showed no added, deleted or changed entry and no warning. Push and
pull of the same seed ended with identical trees of 121 to 510 entries.
A run took 112 to 402 s (median about 300 s), the longest single sync
45 s, both under the load of 16 runs at once.

What the sweep did not exercise, and so says nothing about: filegen
weights other than the defaults (hard links stay at about 1 percent;
`set_xattr`, `chown` and `mknod` are off), interrupted syncs, a
destination that drifts, and `-c`, which the newest commit had changed.
Only the two `summary.txt` files were kept.

### 6. The campaign matrix (2026-11-06)

`matrix.sh` (added 2026-11-06) runs one breadth sweep per row, each
aiming filegen or the client at one part of irsync, and checks every
passing run with `clean-check.sh`: a paranoid check, and no
`.irsync.*.part` left in either tree.

On 2026-11-06 the matrix ran on binaries of f9621a2. One row, `hardlink`,
found a bug: metadata applied to a destination file with several links
reached names the source had unlinked. That bug and its fix are in
ADR-0007. The other fourteen rows passed, 504 runs: rename detection on
and off, sparse files with `-S`, modes, timestamps, symlinks,
`--delete-before`, 5000-step listings, long names, `--parallel 1` and
`512`, `-c`, single-step iterations, and 8 GB files with `-c --timeout
10`.

Not run, on purpose: `--max-delete` (client exit 25 is still a harness
error), xattrs (irsync has no `-X`), paths beyond macOS's 1024-byte
`PATH_MAX`, and the `du` comparison for sparse files, which means
nothing on the FileVault volume the matrix ran on.

The `paranoid` row was added later. It runs `--paranoid` on a tree
nothing writes to during the sync, so it tests that those code paths sync
a quiet tree correctly, not that they catch changes. That gap is what
the next decision closes.

### 7. Writing to the source during the sync (2026-11-12)

irsync had just learned to detect source files that change during a sync
(ADR-0015). That design asked for a long-run check, and none existed: the
loop changed the source and synced it one after the other, never at the
same time. The goal, in the user's words: **no destination file is ever a
state the source never held.**

**What "a state the source held" means.** For each path, the states of a
round are: its state at the start of the round; its state after each
complete filegen step; and the in-between states of a step while it ran.
filegen writes in place, in pieces of up to 1 MiB, without fsync, so a
reader can see a truncated file, a prefix of new content, or a mix of old
and new pieces. The rule is per operation: a destination passes if that
operation really passes through that state, given how filegen writes it.

- `rewrite` empties the file and then writes: any prefix of the new
  content passes, the empty one too.
- `append` and `create`: the old content followed by any prefix of the
  new bytes.
- `overwrite_range`: the old file with any front part of the range
  already written.
- `truncate` and `punch_hole`: the old or the new state, plus whatever
  middle states the system calls can show.

In doubt, the builder accepts what the operation really does. Bytes from
two different steps never mix: no single moment of the source looked like
that, and it is the torn copy the change detection exists to prevent.

If irsync gave up on a path (exit 23) or reported it vanished (exit 24),
the destination may also still hold exactly what it held at the start of
the round. That state was checked the round before. Anything else fails
the round, including a destination file where the source never held one.

**Metadata** is checked too, for whatever the run asks irsync to keep:
type, size, permissions, modification time, symlink target, and owner
when run as root. Modification times come from the clock, not the seed,
so a replay cannot rebuild them; filegen records the stat of every path a
step touched (the `post=` and `post_to=` fields of its log). For a step
in flight, permissions must be the old or the new value, and the
modification time must lie between the values before and after.

**Content and metadata must belong together.** If a destination's size
and modification time equal a recorded source state, its content must be
that state's content. A file whose times say "current" while its bytes
are old is the dangerous case: the next normal sync skips it for ever.

Directories are judged on existence and permissions only; their
modification times change with every entry. Hard-link groups are left to
the quiet sync.

**One round.**

1. Pick filegen's pace from the run's seed and log it: `fast` (never
   pauses), `steady:N` (N steps a second) or `bursts:ON:OFF`
   (milliseconds of writing, then of quiet). As built, each kind has
   probability 1/3; a steady rate is drawn log-uniform from 5 to 500
   steps a second, and burst and pause lengths from 50 to 2000 ms.
   `--pace` fixes the pace for a whole run.
2. Copy the source tree: a reflink copy where the filesystem can, a
   plain copy where not.
3. Start filegen in the background, then start the sync.
4. When irsync exits, stop filegen between two steps with SIGTERM.
5. Replay the round's filegen log onto the copy and judge every
   destination path against that history.
6. Quiet sync: run irsync once more with nothing writing. It must exit 0
   and leave an exact match, by the checks of the ordinary loop. This
   catches a file whose content and times disagree, which the quick check
   would skip, and shows that the change checks leave nothing wrong for
   good.
7. Bring the fileset manifest up to date.

Direction and `--paranoid` are fixed for a run, so a full campaign is
four runs per tool. On a pull, filegen writes to the server's tree while
the daemon sends it.

**What a seed reproduces.** How many steps filegen gets through before
irsync exits depends on timing, not on the seed. So the seed reproduces
the random choices, and each round's pace and step count go to
`logs/rounds.tsv`. The rerun command printed on a failure passes that
file as `--replay-rounds`, with a fresh root, so every round starts from
the same source tree. The race itself cannot be replayed, so a rerun may
not fail again; the kept trees and logs are the evidence.

**Exit codes of the sync during the writes.** 0 and 24 are fine. 23 is
fine only when every file irsync gave up on is one filegen touched during
that sync (the user's decision): under a bad network irsync can also give
up for other reasons, and those must stay failures. To make that
checkable, irsync writes a small report of the files it retried and gave
up on, each with its reason, when the variable `IRSYNC_FILE_REPORT` names
a file. It is for the harness only and is not in the command-line
reference. The design had the sending side write it (the daemon on a
pull). As built, the sending side writes only the `retried` lines; the
client always writes the `gave_up` and `vanished` lines, from the
outcome of its sync. So on a pull the report is split over both files,
and the harness reads both every round. The harness gives the daemon
one report file for the whole run
(`logs/daemon.report.jsonl`) and each client sync its own. Any other
exit, a crash or a hang fails the round. The modes that existed before
keep treating 23 as a failed iteration and 24 as a harness error.

**Proving it bites.** Each round logs how many files filegen changed
during the sync, how many irsync placed, retried and gave up on, and how
many were judged; the footer totals them. If no file that changed during
a sync was ever placed in the whole run, the run ends with exit 4:
"concurrent writes did not bite". The design asked for "its own exit
code, like netstress's exit 3"; 3 stays with `irsync-netstress`, so the
code is 4. A self-test goes with it: a `test-hooks` build of irsync has
a switch, `IRSYNC_TEST_NO_CHANGE_CHECKS=1`, that turns off all the
change checks, and with it a short run must fail with a torn file. That
depends on timing, so it is a manual step, written up in
`book/src/contributing/bug-hunting.md`. The judge's own rules have
deterministic tests: it rejects a hand-made torn file, and accepts real
filegen states frozen in the middle of a step.

**On failure** the run stops, or goes on with `--keep-going`, and keeps
both trees, the start-of-round copy, filegen's log and state, irsync's
logs, the seed and the round's pace. It prints the failing path, the rule
it broke and the rerun command.

**Campaigns** (the user's decisions). Four rows in `matrix.sh`, run by
hand, about an hour each: `concurrent`, `concurrent-paranoid`,
`net-concurrent` and `net-concurrent-paranoid`. Each covers push and
pull as separate runs. The hour is a wall-clock budget: `breadth.sh` and
`sweep.sh` take `DURATION`, after which no new run starts and the runs
going finish. The `net-*` rows call `sweep.sh` on the fault build and
refuse to start without it. The existing `paranoid` row stays. The
campaigns run on the development machine's ZFS, which has reflinks, so
the `--paranoid` rows cover the clone path; a run's header says whether
clones work, and where they do not the second-hash path is tested
instead.

Changed during the build, the same day: a sync that exits with an odd
code, or is killed by a signal, fails the round and not the harness
(commit 70e25ceb). The run then exits 1, keeps the round and prints the
rerun; `--keep-going` goes on. A daemon that dies fails its round and
ends the run. Also as built: in `--concurrent` the sentinel file is
removed after the sentinel round, because filegen would take it over and
the judge ignores that name.

## Consequences

### What gets better

- The three tools are exercised together on every push, and at length
  whenever someone starts a campaign.
- A failure keeps everything needed to understand and repeat it.
- The verdict does not depend on irsync's own hashing.
- The harness has found six irsync bugs, all fixed, each with a
  regression test: `NAME_MAX` staging names; FIFO mtime; one side's long
  local work invisible to the other side's idle watchdog (the `bigfile`
  row); metadata reaching unlinked names of a hard-linked file (the
  `hardlink` row); a mode or owner taken from the listing instead of the
  file that was hashed; and, with `-H`, a link made to a name replaced or
  renamed away after the listing (both from `--concurrent`). The table in
  `book/src/contributing/stress.md` names the tests.

### What gets worse, or harder

- A run needs up to twice the size cap on disk, and nobody but the user
  deletes roots.
- The harness does not hang-proof itself: with no inactivity timeout a
  hung client hangs the run.
- The default check tier does not see link counts, owners or xattrs. A
  hard-link group that arrives as separate copies with the right bytes
  passes the loop; only the paranoid check after a run sees it.
- The end-to-end test needs the other binaries built.
- `--concurrent` ties the harness to filegen's internals: the replay
  links filegen as a library and the judge knows how each operation
  writes. A change to how filegen writes needs a change to the judge.
- The `--concurrent` tests in CI run at a gentle `steady:20`, because at
  full pace the judge finds real races and the tests would be flaky. So
  CI checks the harness, not irsync, in that mode.

### Risks

- A compounding known bug drowns new ones. Seen in the acceptance run.
  Reduced by fixing such a bug first, or by keeping filegen from making
  its trigger with `--filegen-set`.
- A judge that is too strict gives false alarms; one that is too generous
  passes torn files. Reduced by the per-operation rules, the tests on
  frozen mid-step states, the self-test and exit 4.
- A timing race cannot be replayed. The kept round is the evidence.
- On a filesystem with coarse timestamps, two writes in one clock tick
  can leave size and modification time unchanged. irsync cannot see the
  second write, and the judge reports `content and times disagree`. This
  is a known limit, described in `book/src/explanation/correctness.md`.
- A CI flake of this kind happened once: `concurrent_push_and_pull_run`
  failed when irsync gave up on paths filegen had not touched
  ([#475](https://github.com/irsync-dev/irsync/issues/475)). The cause was in irsync: on a pull the client never
  learned which path the daemon could not list, so it blamed the root.
  [#476](https://github.com/irsync-dev/irsync/pull/476) fixed it.

### Open points

- A destination manifest that is missing after an exit 23 is reported as
  a harness error (exit 2, in `crates/irsync-stress/src/verify.rs`) when
  it should be a failed iteration. Noted as a follow-up in builder
  item 8; still so today.
- Client exit 25 (`--max-delete`) is a harness error, so `--max-delete`
  cannot be stress-tested.
- Still not exercised by any row: xattrs, paths beyond macOS's
  `PATH_MAX`, a killed client, a drifting destination, a full disk.
  `book/src/contributing/bug-hunting.md` lists these under "Harness
  extensions".
- The harness runs on Windows, end-to-end tests and campaign scripts
  included: the port is [#549](https://github.com/irsync-dev/irsync/issues/549), done in [#550](https://github.com/irsync-dev/irsync/issues/550), [#551](https://github.com/irsync-dev/irsync/issues/551),
  [#552](https://github.com/irsync-dev/irsync/issues/552) and [#553](https://github.com/irsync-dev/irsync/issues/553).

## Impact

- **Users:** none. `irsync-stress` is a contributor's tool and is not
  released. `IRSYNC_FILE_REPORT` is read by irsync but is for the harness
  only.
- **Wire protocol:** none.
- **Stored state:** none in irsync. A run's own state is its root.
- **Security:** none. The daemon binds loopback with relay and discovery
  off; config files are written for their owner only.
- **Platforms:** Linux and macOS. What differs by system sits in
  `crates/irsync-stress/src/sys.rs` and `sys/`. Windows builds only.
- **Dependencies:** the harness depends on the `filegen` crate as a
  library for the replay, and on `blake3` for its own manifest hash.
- **Performance:** none for irsync. A default 300-iteration run took
  about 30 minutes in October 2026; the matrix rows before `concurrent`
  take about three hours on a 16-core Mac, and each concurrent row is
  capped at one hour.
- **Documentation:** `book/src/contributing/stress.md` (command, layout,
  exit codes, campaign tools) and `book/src/contributing/bug-hunting.md`
  (strategy, the matrix, `--concurrent`). The crate's
  `crates/irsync-stress/README.md` points to both.

## Implementation

- The loop: `crates/irsync-stress/src/run.rs`, with `daemon.rs`,
  `client.rs`, `filegen.rs`, `fileset.rs`, `verify.rs`, `process.rs`,
  `signals.rs`, `tools.rs`, `layout.rs`, `run_file.rs` and `report.rs`.
- The mode that writes during the sync: `concurrent.rs`, `snapshot.rs`,
  `replay.rs` and `judge.rs` in the same directory. `irsync-netstress`
  shares the flags (`RunArgs` in `cli.rs`) and the round.
- Campaign tools: `crates/irsync-stress/tools/`. They were shell scripts
  and are Python under uv since [#409](https://github.com/irsync-dev/irsync/pull/409) ([#389](https://github.com/irsync-dev/irsync/issues/389)); the `.sh` names
  still run them.
- Upkeep since: test binaries found wherever cargo puts them ([#4](https://github.com/irsync-dev/irsync/pull/4));
  a race in the test of the daemon's environment ([#204](https://github.com/irsync-dev/irsync/issues/204),
  [#212](https://github.com/irsync-dev/irsync/pull/212)); the early-exit daemon test measured against its timeout
  ([#269](https://github.com/irsync-dev/irsync/issues/269), [#274](https://github.com/irsync-dev/irsync/pull/274)).

### How we know it works

- Unit tests in each module: argument parsing, the layout, startup
  parsing against fake daemons, the hash comparison, iteration lines and
  exit codes, the judge's rules, the replay.
- `crates/irsync-stress/tests/e2e.rs` runs the real binaries: two
  iterations of 20 steps under `--max-total-size 8M --max-file-size 1M`
  with seed 7, once per direction; a failing check with and without
  `--keep-going`; a missing tool; SIGINT stopping the daemon; and three
  `--concurrent` rounds per direction with a replay of `rounds.tsv`.
- The acceptance run, the sweeps and the matrix results above.
- The self-test of `--concurrent`, run by hand.

### When to revisit

- When a default run fails most iterations for one known cause: fix or
  neutralise that cause before trusting any campaign.
- When filegen changes how an operation writes: the judge must follow.
- When `--max-delete`, xattrs (`-X`) or kill-and-resume need coverage:
  the exit classification and the loop must grow.

## References

- `book/src/contributing/stress.md`: how to run the harness and read a
  failure.
- `book/src/contributing/bug-hunting.md`: what the loop can and cannot
  see, the campaign matrix, `--concurrent`, and the planned extensions.
- [ADR-0015](ADR-0015-source-changes-during-sync.md): the change
  detection that `--concurrent` tests.
- [ADR-0025](ADR-0025-network-fault-testing.md): the same loop over a
  simulated bad network.
- [ADR-0007](ADR-0007-metadata-and-special-files.md),
  [ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md),
  [ADR-0014](ADR-0014-receiver-write-containment.md): the fixes for bugs
  found here.
- [ADR-0016](ADR-0016-fileset-manifest-and-verbs.md) to
  [ADR-0019](ADR-0019-filegen-config-log-and-resume.md): fileset and
  filegen.
- [#475](https://github.com/irsync-dev/irsync/issues/475) and [#476](https://github.com/irsync-dev/irsync/pull/476): the one flake of the concurrent test, and
  its cause in irsync.
- [#549](https://github.com/irsync-dev/irsync/issues/549): the Windows port of the harnesses.

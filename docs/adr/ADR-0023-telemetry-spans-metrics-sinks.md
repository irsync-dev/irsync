# ADR-0023: Instrument once with spans and metrics, and send them to three sinks

- **Status:** Accepted
- **Date:** 2026-10-29
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-telemetry`, `irsync-telemetry-sinks`, `irsync-engine`, `irsync-cli`, `area:telemetry`, `area:perf`
- **Issues:** [#207](https://github.com/irsync-dev/irsync/issues/207), [#208](https://github.com/irsync-dev/irsync/issues/208), [#222](https://github.com/irsync-dev/irsync/issues/222), [#238](https://github.com/irsync-dev/irsync/issues/238), [#313](https://github.com/irsync-dev/irsync/issues/313), [#381](https://github.com/irsync-dev/irsync/issues/381), [#386](https://github.com/irsync-dev/irsync/issues/386), [#443](https://github.com/irsync-dev/irsync/issues/443), [#463](https://github.com/irsync-dev/irsync/issues/463), [#467](https://github.com/irsync-dev/irsync/issues/467), [#560](https://github.com/irsync-dev/irsync/issues/560)
- **Pull requests:** none for the decision itself, which predates the project's pull requests. Later changes to what it says: [#48](https://github.com/irsync-dev/irsync/pull/48), [#167](https://github.com/irsync-dev/irsync/pull/167), [#242](https://github.com/irsync-dev/irsync/pull/242), [#263](https://github.com/irsync-dev/irsync/pull/263), [#437](https://github.com/irsync-dev/irsync/pull/437), [#439](https://github.com/irsync-dev/irsync/pull/439), [#465](https://github.com/irsync-dev/irsync/pull/465), [#469](https://github.com/irsync-dev/irsync/pull/469), [#474](https://github.com/irsync-dev/irsync/pull/474), [#544](https://github.com/irsync-dev/irsync/pull/544), [#562](https://github.com/irsync-dev/irsync/pull/562), [#571](https://github.com/irsync-dev/irsync/pull/571)
- **Supersedes:** none

This ADR is written after the fact. Its sources are the telemetry design
of 2026-10-29 (`docs/superpowers/specs/2026-10-29-telemetry-design.md`)
and the progress ledger of the work that built it
(`docs/superpowers/ledgers/2026-10-29-telemetry.md`, with a status check
of 2026-11-05 and 2026-11-06). Neither file exists any more. The ADR
covers the whole telemetry area: the one set of spans and metrics, how
time is attributed, the sinks, trace propagation between client and
daemon, and the rule that telemetry costs next to nothing when it is off.
The ledger numbered its rulings 1 to 21; the text keeps those numbers
("ruling 7") so that old citations can be traced. Where the code has
changed since, the text says so, and says what is true today.

## Summary

irsync is instrumented once: `tracing` spans for the shape of a session,
and counters, gauges and histograms of the `metrics` crate for its
numbers. That one set of signals feeds any mix of three sinks: a session
summary on the client, a debug HTTP port with Prometheus metrics, span
timings and flame-graph input, and OpenTelemetry export in which the
client's and the daemon's halves of a sync form one trace. Every sink is
off until asked for, and with all of them off the cost is a few untaken
branches.

## Context

On 2026-10-29, when a sync was slow, there was no way to see where the
time went (walking, hashing, waiting on the peer, writing, deleting) or
what it cost in CPU, memory, disk I/O and bytes on the wire. The code
logged through `tracing` but had no spans. The only numbers were rsync's
`--stats` block, the `sent .. received ..` trailer, and a few ad-hoc
counters (`HashStats`, `ListStats`, the QUIC connection's `stats()`).

Three kinds of reader wanted the same facts:

1. Someone at a terminal, who wants a breakdown after the sync with
   nothing else installed.
2. Someone debugging a running client or daemon on the same machine,
   with `curl`, a browser or a local Prometheus.
3. An operator with an OpenTelemetry collector, who wants both sides of
   one session in one trace.

The forces: one sync runs many things at once, so "where did the time go"
has no single honest answer; the hot paths (chunk reads and writes, frame
encoding, the hashing loops) must not slow down; and a sync must never
fail because a collector is down or a port is taken.

### Requirements

Goals of the design:

- Must: answer "where did this slow sync spend its time" from either the
  client's summary or one OpenTelemetry trace that holds both sides.
- Must: show resource costs per session: CPU (user and system), peak
  resident memory, disk bytes read and written, fsync time, wire bytes,
  QUIC round-trip time and congestion, open file descriptors.
- Must: client and daemon share one trace. The client's trace context
  travels in `Hello`; the daemon's session span is its child. A session
  that reconnects stays in the same trace.
- Must: close to zero cost when every sink is off: no subscriber layers
  beyond the existing log formatter, no metrics recorder installed.
- Must: the debug port and OpenTelemetry can run at the same time from
  the same signals.

Anti-goals, which any answer must avoid:

- Instrumentation that measurably slows a sync with the sinks off, or by
  more than a few percent with all of them on. Hot paths get counters and
  histograms only, never spans.
- A debug port that is reachable from the network by default.
- A telemetry failure (collector down, port in use) that fails a sync.
  It warns once and the sync carries on.

### Out of scope

Non-goals of the design:

- Showing the daemon's numbers in the client's summary. The daemon is
  visible through OpenTelemetry and its own debug port.
- Replacing `--stats` or the rsync trailer. They stay byte for byte as
  they were; [ADR-0004](ADR-0004-cli-output-and-progress.md) holds the
  output rules.
- Spans per chunk or per frame.
- Exporting logs over OTLP. Logs stay on stderr. Events logged inside a
  span may reach a trace as span events, as `tracing-opentelemetry` does
  by default.
- Alerting rules, dashboards, or a bundled collector config. A sample
  Docker Compose setup for local testing was allowed, and exists.
- Backward compatibility of the protocol or the config. There were no
  users yet.

Held by other ADRs:

- The protocol trace, capture files and the key log, which show messages
  rather than time:
  [ADR-0028](ADR-0028-protocol-capture-and-pbwalk.md).
- The live progress block and what `-v` and `-vv` print otherwise:
  [ADR-0004](ADR-0004-cli-output-and-progress.md).
- The performance defaults that these measurements led to:
  [ADR-0024](ADR-0024-performance-and-durability-defaults.md).
- What `SIGHUP` re-reads in the daemon:
  [ADR-0022](ADR-0022-daemon-reload-and-no-root.md).
- The split into the crates `irsync-telemetry` and
  `irsync-telemetry-sinks`: [ADR-0038](ADR-0038-one-job-per-crate.md).
- The `Hello` message as a whole:
  [ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md).

## Options considered

The design did not weigh whole alternative designs against each other;
for the overall shape (one instrumentation, three sinks), alternatives
were not recorded at the time. What was recorded are the choices inside
it. Each is listed here with the option that lost and why.

### How to attribute time when phases overlap

- **Wall time per phase, as if phases followed each other.** Lost: the
  planner merge-joins while both listings still stream, requests files in
  mid-walk, and `--delete-during` deletes as it goes. Phase times would
  overlap and could not be added up.
- **Busy time per activity, plus time waiting on the peer** (chosen, by
  the user). Traces keep the real, overlapping intervals; metrics and the
  summary count the time this side actually spent on each activity.
- **A separate bucket for network waits** (ruling 7). Not taken: `send`
  and `recv` include network and flow-control waits on the data streams,
  and `peer_wait` means "no local work at all". Noted cost if wrong: a
  user wants a separate network-wait bucket later.

### The unit of the busy-time counter

- **`irsync_busy_seconds_total`**, as designed. Lost when built: the
  `metrics` crate has only `u64` counters, and whole seconds would lose
  the fraction.
- **`irsync_busy_microseconds_total`** (chosen).

### QUIC numbers: gauges or not

- **Process-wide gauges for RTT, congestion window and loss.** Lost: a
  daemon serves several connections at once, and a process gauge would
  show whichever connection was sampled last.
- **A histogram for RTT, a counter for lost packets, the rest on the
  span** (chosen).

### Where disk bytes are counted

- **`/proc/self/io`.** Lost: it counts everything the process reads and
  writes, and it does not exist on macOS.
- **irsync's own read and write call sites** (chosen), so the figure
  means "file data irsync moved" and works on every platform.

### Labels

- **Path or session-id labels on metrics.** Lost: too many series. The
  session id goes on spans only.
- **A `role` label on the `process_*` metrics** (ruling 12). Lost: the
  values are process-wide, and a role label would count them twice.

### What `irsync_sessions_total` counts

- **Sessions.** Not built.
- **Connection attempts** (ruling 14, chosen as built): a client that
  reconnects counts `failed` and then `ok`. Noted cost if wrong:
  dashboards misread the failure rate; the fix would be to count per
  session.

### The debug port's HTTP server

- **hyper**, or **a small hand-written HTTP/1.1 responder on tokio**.
  The design left it to the builder. The hand-written responder was
  built (`crates/irsync-telemetry-sinks/src/http.rs`). The plan of the same
  day already named it ("hand-rolled HTTP/1.1 debug server"); the
  design had asked for a small server with few dependencies. No other
  reason was recorded, in the plan or in the commit (`18f63013`).

### Span timing and flame graphs

- **The crates `tracing-timing` and `tracing-flame`**, or **small layers
  in the tree** if their versions did not fit. The design left it to the
  builder. In-tree layers were built
  (`crates/irsync-telemetry/src/timing.rs`,
  `crates/irsync-telemetry-sinks/src/flame.rs`); neither crate is a
  dependency today. The plan already listed both as in-tree layers.
  The reason was not recorded, there or in the commits.

### The bridge from `metrics` to OpenTelemetry

- **An existing maintained bridge crate**, if one fit the current
  `opentelemetry` version, or **a small recorder in the tree**. Left to
  the builder. The in-tree recorder was built
  (`crates/irsync-telemetry-sinks/src/otel_bridge.rs`). The plan already
  listed it as an in-tree recorder. The reason was not recorded, there
  or in the commit (`421b24f4`).

### Where the local endpoint id goes

- **A resource attribute** of the OpenTelemetry exporter, as designed.
  Lost (ruling 18): the identity is loaded after telemetry starts.
- **A field `endpoint_id` on both sides' `session` spans** (chosen).

### A session resumed by a later process

- **Carry the trace across client processes**, which would need the
  trace context in the stored session record. Lost: it would change the
  index and state format.
- **A new trace, tied to the old one by `session_id`** (chosen).

### Whether the client's sampling decision binds the daemon

- **Follow the parent's sampled flag** (the SDK's default). Lost on the
  daemon (ruling 21): a client could then switch off the daemon's own
  traces.
- **The daemon samples every session unless `OTEL_TRACES_SAMPLER` is set
  on its side** (chosen). Noted cost if wrong: the daemon exports traces
  that the client meant to drop.

### Log lines once spans exist

- **Print events only**, without the span context. Lost (ruling 20): the
  context tells concurrent daemon sessions apart. Switching back is a
  one-line change.
- **Keep the span prefix, but keep it short** (chosen): `endpoint_id` is
  recorded only while spans are exported.

## Decision

We will instrument irsync once, with `tracing` spans and `metrics`
counters, gauges and histograms, and let that one set feed the session
summary, the debug HTTP port and OpenTelemetry export, each off until
asked for. The parts follow in the order they were decided. All of them
date from 2026-10-29 unless a later date is given.

### 1. One instrumentation, three sinks

The three sinks are consumers of the same signals, not three sets of
measurements. A number in the summary, on `/metrics` and in a collector
comes from the same counter.

- **Session summary.** After each session the client prints a compact
  block: wall time, busy time per activity, time waiting on the peer,
  transfer and hashing totals, disk, network and process figures. It
  must fit 80 columns and is plain text off a terminal.
- **Debug HTTP port.** `--debug-addr` on the client, `debug_addr` under
  `[daemon]` in `irsync.toml`. It serves `GET /metrics` (Prometheus
  text, through `metrics-exporter-prometheus`), `GET /debug/timing` (per
  span name: count, p50, p90, p99 and max) and `GET /debug/flame`
  (folded stacks for `inferno-flamegraph`). Flame collection runs only
  while the port is on. A bare port means `127.0.0.1:<port>`.
- **OpenTelemetry.** Traces through `tracing-opentelemetry` and
  `opentelemetry-otlp` with a batch span processor; metrics through the
  bridge recorder. On when `OTEL_EXPORTER_OTLP_ENDPOINT` (or its traces
  or metrics variant) is set, or `otlp_endpoint` is under `[telemetry]`.
  The standard `OTEL_*` variables are honoured, and the environment wins
  over the config file. `service.name` is `irsync` for the client and
  `irsync-daemon` for the daemon. Shutdown flushes within about 2
  seconds, so a short sync is not held up by a dead collector.

The client with `--debug-addr` keeps the port open after the sync (a
decision of the user): it prints `irsync: debug port open at ADDR;
Ctrl-C to exit`, waits for SIGINT or SIGHUP (on Windows today: Ctrl-C or
Ctrl-Break), and then exits with the sync's exit code.
`--debug-port-no-wait` exits when the sync ends instead; without
`--debug-addr` it is a usage error (exit code 2 from clap, ruling 1; the
plan had wrongly said 1).

The daemon does not need to pick up `debug_addr` on SIGHUP; a restart
is fine. Today a reload reports the change and says that it takes effect
at the next start (`crates/irsync-daemon/src/daemon.rs`; see
[ADR-0022](ADR-0022-daemon-reload-and-no-root.md)).

What changed later:

- The first design printed the summary at `-v`. On 2026-11-13 output
  became quiet by default, `-v` became rsync's `-v`, and the summary and
  info logging moved to `-vv` (commit `98a1f00a`). Today the summary
  needs `-vv`.
- The design sketched the summary as built from "an in-process recorder"
  installed with `-v`. As built, the summary reads the session's meter
  directly and needs no `metrics` recorder at all
  (`recorder_kind` in `crates/irsync-telemetry-sinks/src/init.rs`).
- `/debug/timing` gained a `busy_total` column next to the percentiles.

### 2. Time attribution: busy time per activity, and peer wait

Decided by the user. Phases overlap, so:

- **Traces** show the real intervals. The `list`, `plan`, `transfer`
  and `delete` spans overlap, and that is expected.
- **Metrics and the summary** show busy time per activity: the time this
  side spent walking, planning, hashing, reading, sending, receiving,
  writing, placing (rename, metadata, fsync) and deleting, plus the time
  it waited on the peer with nothing local to do. Busy time is summed
  over tasks, so with parallel workers it can exceed the wall clock. The
  summary shows the wall clock next to it and does not claim the parts
  add up.
- An activity that runs on the other side shows here as waiting. On a
  push the daemon plans, so the client sees that time as `peer_wait`,
  not as `plan`.

The metric is `irsync_busy_microseconds_total{activity}`, with
`activity` one of `walk`, `plan`, `hash`, `read`, `send`, `recv`,
`write`, `place`, `delete` and `peer_wait`.

Rulings made while building it:

- Ruling 7: `send` and `recv` include network and flow-control waits on
  the data streams; `peer_wait` is "no local work at all".
- Ruling 6: the meter takes a mutex when the number of running guards
  goes from 0 to 1 or back, with telemetry on only. With telemetry off
  the hot path is one branch. Noted cost if wrong: an overhead that
  shows in the benchmark, answered by a lock-free idle clock. The
  benchmark's wall time did not show one. With all sinks on, CPU time
  was 6.8% above sinks off; the mutex was not profiled on its own, and
  the meter still uses it today.
- Ruling 10: the sender's `transfer` span ends when the role ends, so
  with `--delete-after` it includes the wait for the peer's delete pass.
  Accepted; the sender's transfer phase is overstated in that case.

Amendments:

- 2026-10-29, after the merge (commit `057f2799`): summed busy time
  misled. A pull showed `place 4:29` in a run of 21 seconds. The meter
  now also keeps each activity's wall time, with at least one task doing
  it, exported as `irsync_active_microseconds_total{activity}`. The
  summary shows that time, followed by `×N` when on average 1.5 or more
  tasks ran the activity at once.
- Same commit: a pull's `plan` time turned out to be the planner
  blocked on the index lock. A new activity `index_wait` times waits on
  the index; the summary shows it on the `waiting` line (first as
  "index lock", today as `index`). And the receiver's check of each
  arriving chunk is timed as `hash` and counted in
  `irsync_bytes_hashed_total`.
- 2026-10-29 (commit `9590f020`): matched bytes are counted when each
  file is placed, on both sides. Before, the receiver counted them when
  it planned local copies, so a copy whose source had vanished was
  fetched and counted as literal too; and the sender guessed from chunk
  requests. The receiver now reports the figure in `FileAck.matched`,
  and the sender counts that.
- 2026-11-05: the `--bwlimit` sleep no longer counts as peer wait;
  encoding a delta counts as `hash`, not `send`; creating directories,
  symlinks and special files and updating metadata alone count as
  `place`, not `plan`.

What each activity covers today is in
`book/src/reference/metrics.md`, "Busy time and peer wait".

### 3. Spans

Span names are stable and form the shape of a trace:

- `session`: one per source. The root on the client; on the daemon, a
  child of the remote context from `Hello`.
  - `connect` (client only, one per attempt), `handshake`, `list`,
    `plan`, `transfer`, `delete` (each deletion pass) and `reconnect`
    (the wait between attempts).
  - Under `transfer`, one `file` span per transferred file, with the
    children `hash`, `send` or `recv`, and `place`. Since 2026-11-11
    (`c2d595b2`, `--paranoid`) the sender has a fourth child,
    `verdict`: its check, before the receiver places the file, that
    the source has not changed. These are at
    `debug` level, so they are off unless asked for with
    `IRSYNC_TRACE_FILES=1`: a tree of tens of thousands of files would
    swamp a trace.

Existing log events inside a span pick up its context for free.

Rulings:

- Ruling 9: `file.kind` is `new` or `delta`. The designed third value
  `copy` was dropped: the wire cannot tell the sender, and the
  receiver's local copies are per chunk, not per file.
- Ruling 18: `endpoint_id` is a field on both sides' `session` spans,
  not a resource attribute.
- Ruling 20 (final review): once spans existed, every log line carried a
  session prefix of about 300 characters. The prefix stays, because it
  tells concurrent daemon sessions apart, but `endpoint_id` is recorded
  only when OTLP export is on.
- 2026-11-06: only the client records `source_index`; the daemon's
  `session` span leaves it empty.
- 2026-11-05: failed sessions also record `rtt_max_ms` (the ledger
  wrote `rtt`), `cwnd`, `lost_packets` and `reconnects` at their
  end.
- Open by design: the `connect` span stays open until the first path
  report, so it includes the handshake.

The full tree with its fields is in `book/src/reference/metrics.md`,
"Spans".

### 4. Metrics

Every `irsync_*` metric carries `role` (`sender` or `receiver`) and
`side` (`client` or `daemon`); the daemon's per-session metrics also
carry `export` (ruling 5). There are no path or session-id labels.

The designed set: counters for sessions, listed entries, files, literal
and matched bytes, hashed bytes and files, disk bytes read and written,
wire bytes, reconnects and deletions; histograms for phase duration
(wall time of each span, overlapping, for dashboards and not for the
summary), file transfer time, file hash time, hash wait, fsync time and
file size; gauges for active sessions, open streams and hash queue
depth; and `process_*` figures sampled from the operating system.

Rulings and changes:

- QUIC numbers are not gauges. RTT goes into the histogram
  `irsync_quic_rtt_seconds`, sampled about once a second per live
  connection; lost packets into the counter
  `irsync_quic_lost_packets_total`; the congestion window and other
  per-connection values go on the `session` span as fields set at its
  end.
- Ruling 11: `phase()` must not read the clock or record anything when
  telemetry is off; the `connect` and `reconnect` phases carry the
  client's role; `irsync_fsync_seconds` and the sampler's QUIC metrics
  get the `side` and `role` labels.
- Ruling 12: `process_*` metrics carry only `side`.
- Ruling 13: the publisher publishes only the process's own side. A
  process is either a client or a daemon.
- Ruling 14: `irsync_sessions_total` counts connection attempts.
- Ruling 15: `irsync_reconnects_total` is emitted in the reconnect
  loop, because the role cannot see reconnects.
- Ruling 17: `process_resident_memory_bytes` was renamed
  `process_max_resident_memory_bytes`, because the value is the peak.
- Ruling 4 moved the `metrics = "0.24"` workspace dependency to an
  earlier task; without a recorder its macros do nothing. Today the
  workspace pins `metrics = "0.25"`, since the dependency upgrade of
  2026-12-09 ([#562](https://github.com/irsync-dev/irsync/pull/562)).
- The Prometheus recorder drains its histograms every 5 seconds.
- 2026-11-06: the merged `rtt_avg` is weighted by the number of samples
  instead of being a mean of two means. `ProcessUsage` documents that
  its figures are process-wide, so those of concurrent daemon sessions
  must not be summed.
- 2026-11-05: `irsync_files_total{result="failed"}` counts entries with
  an error, each once, and no longer errors about the session as a whole.
- The designed `irsync_file_hash_seconds` histogram is not in the code
  today. It was never built: in the git history the name appears only
  in the design itself. Why was not recorded.
- 2026-11-16: the open-file count came from reading `/proc` or
  `/dev/fd`, which FreeBSD does not offer by default. It moved to the
  `sysinfo` crate (commit `6a6e08d6`). [#208](https://github.com/irsync-dev/irsync/issues/208) proposed going back to
  a direct count and was closed as not planned. FreeBSD's count was a few
  too high until an upstream fix; [#313](https://github.com/irsync-dev/irsync/issues/313), [#571](https://github.com/irsync-dev/irsync/pull/571) made it exact.
- 2026-12-01, [#439](https://github.com/irsync-dev/irsync/pull/439) (part of [#381](https://github.com/irsync-dev/irsync/issues/381)): three more counters,
  `process_minor_page_faults_total`, `irsync_piece_buffers_total{source}`
  and `irsync_piece_buffers_freed_total`, to show whether the pool of
  buffers for incoming data ([#437](https://github.com/irsync-dev/irsync/pull/437)) saves the page faults it is there
  to save.

The list of record is `book/src/reference/metrics.md`.

### 5. Trace propagation

- `Hello` carries two strings, the W3C `traceparent` and the optional
  `tracestate` (`crates/irsync-proto/proto/irsync/v1/common.proto`).
  They are empty when the client has no OTLP exporter; the daemon then
  starts its own root span.
- The client sets them from its `session` span. On a reconnect it
  reuses the same `session` span, so all attempts share the trace.
- A session resumed by a later client process starts a new trace. Its
  `session` span carries the `session_id`, which is how the runs are
  tied together. No index or state format changes.
- The daemon honours the context only when its own OTLP export is on.
  There is no other trust question: it is a correlation id.
- Ruling 21: the daemon's tracer uses an always-on sampler unless
  `OTEL_TRACES_SAMPLER` is set on its side.
- Final fix wave: a malformed `traceparent` starts a new trace.
  `well_formed` in `crates/irsync-engine/src/telemetry/trace_context.rs`
  accepts only the version-00 shape. Open by design: it also refuses a
  higher-version header with extra fields, which is harmless.
- 2026-12-02 ([#469](https://github.com/irsync-dev/irsync/pull/469)): the trace context was split from the OTLP
  exporter. The engine sends and joins the context in the hello; the
  exporter sits above it, in the sinks crate.

### 6. OTLP behind a cargo feature

OTLP export sits behind the cargo feature `otel`, on by default. A
build without it parses `[telemetry]` and `OTEL_*`, warns once (today:
`irsync: built without OpenTelemetry support; ignoring [telemetry]`),
and runs. The debug port and the summary are always built. CI checks a
build with `--no-default-features` (`tools/ci.py`).

Both OTLP transports are always built with the feature: HTTP with
protobuf, the default of `otlp_protocol`, and gRPC. [#207](https://github.com/irsync-dev/irsync/issues/207) asked
whether to drop gRPC or put it behind a feature of its own. It measured
0.51 MB of binary and four crates (`tonic`, `tonic-prost`,
`tonic-types`, `hyper-timeout`), with no change in build time, and
was closed on 2026-11-24 as not planned: both stay.

Ruling 16 covered a gap during the build only: for one task, an
OTLP-only config turned telemetry on without a recorder, until the
bridge existed.

### 7. Zero cost when off

- With no sink, no metrics recorder is installed, so the `metrics`
  macros reduce to an atomic load and a branch. No OpenTelemetry, timing
  or flame layers are added, so spans above the log filter's level hit
  the callsite-interest cache.
- The summary's figures are cheap atomics, collected only when asked.
- The samplers (QUIC and process statistics) run only while some sink
  is on.
- With several metric sinks on, `metrics-util`'s fanout recorder feeds
  them; with one, it is installed directly.
- A benchmark must show wall time with all sinks off within noise of the
  code before telemetry. It did; see "How we know it works".

## Consequences

### What gets better

- A slow sync can be explained: by the `-vv` summary on the client, or
  by one trace across both machines.
- One counter, one meaning. The summary, Prometheus and a collector
  cannot disagree, because they read the same values.
- The numbers led straight to findings. The first summaries showed that
  a pull's "plan" time was a wait for the index lock, and that summed
  busy time hid how many tasks ran at once; both were fixed the same
  day.
- A local debug session needs nothing but `curl`.

### What gets worse, or harder

- Busy times do not add up to wall time, and readers must learn why.
  The summary now shows active time with `×N` to soften that.
- `irsync_sessions_total` counts attempts, so a reconnecting session
  shows as `failed` and then `ok`.
- Log lines of the daemon, and of the client under `-vv`, start with
  the span stack and its fields.
- The `otel` feature brings a large dependency set (`opentelemetry`,
  `opentelemetry_sdk`, `opentelemetry-otlp`, `tracing-opentelemetry`,
  `tonic`).
- The in-tree HTTP responder, timing layer, flame layer and bridge
  recorder are ours to keep up.
- With all sinks on, CPU use rises by a few percent (see the table
  below).

### Risks

- **The debug port is plain, unauthenticated HTTP.** It binds loopback
  for a bare port, but an operator can give any address. The book says
  to keep it on loopback or behind a firewall.
- **The debug port could starve a sync of file descriptors.** The final
  review found this; the port now backs off after a failed accept,
  limits each connection to 10 seconds and serves at most 16 at once.
- **A dead collector could delay exit.** Shutdown has one 2-second
  budget for everything. The test that guards it is flaky under load
  ([#560](https://github.com/irsync-dev/irsync/issues/560)).
- **Process-wide figures on a daemon.** CPU, memory and descriptor
  counts describe the process; with concurrent sessions they must not
  be summed per session.

### Open points

- [#443](https://github.com/irsync-dev/irsync/issues/443), open: review the metrics as a set: names against common
  conventions, meaning, and what each costs to collect.
- [#560](https://github.com/irsync-dev/irsync/issues/560), open: `dead_collector_does_not_delay_much` is too slow
  when the whole suite runs.
- [#386](https://github.com/irsync-dev/irsync/issues/386), open: the daemon logs failed handshakes from unknown peers
  as warnings.
- From the ledger, still open at the check of 2026-11-06: `serve_daemon`
  takes eight arguments behind `allow(clippy::too_many_arguments)`. It
  still has that allow, and takes nine today
  (`crates/irsync-engine/src/session/engine.rs`).
- From the ledger, left as it is: the process sample test retries,
  because other tests in the same binary open and close descriptors.
- Open by design: the `connect` span includes the handshake;
  `well_formed` accepts only version-00 `traceparent` headers.
- Accepted, not measured further (ruling 19): with all sinks on, CPU was
  6.8% above sinks off, more than the 5% hoped for. The stated criteria
  were wall-time ones, and those were met. Noted cost if wrong: a
  profiling pass over the summary, the sampler and the exporters.

## Impact

- **Users:** new flags `--debug-addr ADDR` and `--debug-port-no-wait`;
  the summary at `-vv` (at `-v` until 2026-11-13); the environment
  variables `OTEL_*` and `IRSYNC_TRACE_FILES=1`. `--stats` and the
  trailer are unchanged. A client with `--debug-addr` waits for Ctrl-C
  after the sync.
- **Wire protocol:** `Hello` gained `traceparent` and `tracestate`.
  `FileAck` gained `matched` on 2026-10-29. No compatibility was kept;
  there were no users.
- **Stored state:** new keys `daemon.debug_addr`,
  `telemetry.otlp_endpoint` and `telemetry.otlp_protocol` (`grpc` or
  `http`) in `irsync.toml`. The index and session files are unchanged.
- **Security:** the debug port is unauthenticated and off by default.
  The trace context from a client is a correlation id; the daemon uses
  it only while it exports, and a malformed one starts a new trace.
- **Platforms:** CPU time, peak memory and minor page faults are always
  0 on Windows. The open-file count comes from `sysinfo` and is exact
  on FreeBSD since [#571](https://github.com/irsync-dev/irsync/pull/571). The `--no-default-features` check does not
  run on Windows.
- **Dependencies:** `metrics`, `metrics-util`,
  `metrics-exporter-prometheus`, `sysinfo`, and behind `otel`:
  `opentelemetry`, `opentelemetry_sdk`, `opentelemetry-otlp`,
  `tracing-opentelemetry`, `tonic`. The OTLP client needs a process-wide
  rustls crypto provider, which is installed only with OTLP.
- **Performance:** sinks off, +0.4% wall time against the code before
  telemetry, which is within noise. Numbers below.
- **Documentation:** `book/src/how-to/telemetry.md`,
  `book/src/reference/metrics.md`, the `[telemetry]` section of
  `book/src/reference/configuration.md`,
  `book/src/reference/command-line.md`, and the local collector setup in
  `docs/telemetry/` (`compose.yaml`, `collector.yaml`,
  `prometheus.yml`).

## Implementation

The work ran on 2026-10-29 as ten tasks on a branch `telemetry`, each
reviewed before the next began, with a final review over the whole. The
ledger named the branch's commits by ids that are not in today's history
(the branch was merged in a commit the ledger calls `65d54df`); the same
steps, matched by subject and date, are these commits of 2026-10-29 on
`main`:

| Step | Commit |
| --- | --- |
| Per-session meter: busy time per activity, peer wait, counters | `1736af87`, fix `0428dacf` |
| Metering of walk, plan, hash, read, send, recv, write, place, delete | `ac259660` |
| Sampler for process CPU, memory, descriptors and QUIC RTT and loss | `b09148ac` |
| The session summary at `-v` | `ebd94da1` |
| Session, phase and per-file spans on both sides | `7c6cfc2f` |
| One layered subscriber, optional recorder, `[telemetry]` and `debug_addr` | `696673ec` |
| Debug HTTP port | `18f63013` |
| OTLP export behind `otel` | `421b24f4` |
| Docs, overhead numbers, local collector | `176167da`, `bdb0536a` |
| Final fix wave | `0c36d1fe`, `c8bca40f`, `20fba616`, `d1b35c6b`, `c467f586` |

Where the code lives today, after the crate split of 2026-12-02
([#463](https://github.com/irsync-dev/irsync/issues/463), [#465](https://github.com/irsync-dev/irsync/pull/465), [#469](https://github.com/irsync-dev/irsync/pull/469), [#474](https://github.com/irsync-dev/irsync/pull/474);
[ADR-0038](ADR-0038-one-job-per-crate.md)):

- `crates/irsync-telemetry/`: the recording half. Meters, the timing
  layer, process samples and the publisher that hands the meters to the
  `metrics` recorder.
- `crates/irsync-telemetry-sinks/`: the sinks. Subscriber and recorder
  setup (`init.rs`), the debug port (`http.rs`), the flame layer, the
  OTLP exporter and bridge, and the one-line log format ([#167](https://github.com/irsync-dev/irsync/pull/167)).
- `crates/irsync-engine/src/telemetry/`: the QUIC sampler and the trace
  context in the hello.
- `crates/irsync-cli/src/cli/progress/summary.rs`: the summary.

### Bugs found in review, and their fixes

During the build (2026-10-29):

- The process-wide meters counted `peer_wait` twice, and a disabled
  meter reported a non-zero wall time and peer wait. Fixed in the first
  task's fix round (`0428dacf`).
- Ruling 2 and ruling 3: span tests install their capture layer with
  `set_global_default` in a test binary of their own, because spans
  made on `spawn_blocking` threads are invisible to `set_default`. The
  propagation tests live in `crates/irsync/tests/telemetry_trace.rs`
  for the same reason.
- Ruling 8: the plan's example summary had inconsistent rates (17.77M/s
  and 412.00M/s). The layout test uses the rates that the stated rules
  give, 18.19M/s and 422.30M/s.
- The docs task dropped a word from the daemon page by accident;
  restored (`bdb0536a`).

Final review (2026-10-29), four important findings, all fixed in the
final fix wave:

- The debug port's accept loop spun on a persistent accept error such as
  running out of descriptors.
- Responses had no write deadline and connections no cap, so a client
  that did not read could hold a task and a descriptor for ever, and
  descriptor exhaustion could fail syncs.
- "Ctrl-C to exit" was printed before the signal handlers were
  installed.
- Log lines carried the long session prefix (ruling 20).

The same wave made the daemon's bind warning name the address, made the
port-in-use test fail after 30 seconds instead of hanging, treated an
empty `OTEL_METRIC_EXPORT_INTERVAL` as unset (10 seconds), made a
dropped sampler handle stop its task, and added ruling 21.

Status check of 2026-11-05 and 2026-11-06, over every deferred minor:

- Eight outputs that reported wrong values were fixed in one commit
  (`9dbeec58`; the ledger calls it `6678359`): timing percentiles above
  the maximum; the HTTP catch-all reason phrase; `files_total{failed}`
  counting non-file errors; matched bytes over-counted on a resend
  within a session; the `--bwlimit` sleep as peer wait; delta encoding
  as `send`, and symlink, special-file, metadata-only and mkdir work as
  `plan`; flame self time when children run on other threads; failed
  sessions lacking their end-of-session fields.
- Accuracy (`9be862c0`): the weighted `rtt_avg`; the documented
  process-wide figures; client-only `source_index`; one shutdown
  deadline for the whole and the OTLP flush, so the flush's warning is
  never cut off.
- Test gaps closed (`f366a72c`): hand-worked rates in the layout test, a
  summary for a failed session, the `delete` span, the bridge's mixed
  increments and absolute values, the resource's service name, real
  sampler readings, the config keys through the binary, the meters'
  parent link, and reconnect counts of a session that gives up. Found on
  the way: `config set` named the file and the reason twice when it
  refused a file; fixed.
- Code quality (`49352e03`): a failed subscriber install warns
  ("logging and tracing off") instead of passing silently; the session
  span is passed explicitly, not taken from the current span;
  `debug_addr` is parsed once; the control reader's loop is an
  `async fn`; the trace-context `extract` is private; the endpoint id
  string is built once, and again after a reload; the meter's tables are
  pinned to their enum values by a const assertion.

Later test fixes: [#48](https://github.com/irsync-dev/irsync/pull/48) (the process sample test spins until CPU time
grows), [#238](https://github.com/irsync-dev/irsync/issues/238), [#242](https://github.com/irsync-dev/irsync/pull/242) (a meter timing test failed on FreeBSD),
[#467](https://github.com/irsync-dev/irsync/issues/467), [#544](https://github.com/irsync-dev/irsync/pull/544) (a meter guard now uses its clock's own time
reading, so busy minus active is exactly the overlap), and [#222](https://github.com/irsync-dev/irsync/issues/222),
[#263](https://github.com/irsync-dev/irsync/pull/263) (the test of the metered index lock, which times `index_wait`,
now waits until the waiter has started).

### How we know it works

The overhead benchmark, as recorded with the work and kept in
`book/src/reference/metrics.md`, "Overhead": a push of a generated tree
(22,000 files, 1.7 GiB, on tmpfs) to a local daemon on the same machine,
release builds, 23 interleaved runs per configuration over three
batches; the last two columns are medians of the last 10 runs.

| Configuration | Wall median, 23 runs | vs baseline | CPU median, client + daemon, 10 runs | vs baseline |
| --- | --- | --- | --- | --- |
| baseline (no telemetry code) | 11.59 s | | 44.4 s | |
| sinks off | 11.64 s | +0.4% | 43.5 s | -2.1% |
| all sinks on | 11.26 s | -2.8% | 46.5 s | +4.6% |

Against sinks off, all sinks on was 3.3% lower in wall time and 6.8%
higher in CPU. The machine was shared and noisy; single runs of one
binary varied by up to 2x. Ruling 19 judged the criteria met: they were
wall-time criteria.

The tests are in `crates/irsync/tests/`: `telemetry_off.rs` (nothing
is recorded when off), `telemetry_usage.rs`, `telemetry_spans.rs` (the
span shape), `telemetry_debug.rs` (the port during and after a sync),
`telemetry_otel.rs` (export, the bridge, a dead collector) and
`telemetry_trace.rs` (the daemon's session span is a child of the
client's, with an in-memory exporter). The crates' own unit tests cover
the meter, the timing and flame layers and the HTTP responder.

For a check by hand, `docs/telemetry/compose.yaml` starts a collector,
Jaeger and Prometheus.

### When to revisit

- [#443](https://github.com/irsync-dev/irsync/issues/443) finds a metric whose name misleads or whose cost is not
  worth it.
- Dashboards misread `irsync_sessions_total`: count per session
  instead (ruling 14).
- Someone needs network wait apart from `send` and `recv` (ruling 7).
- The meter's mutex shows in a profile (ruling 6).
- A client needs to switch off the daemon's traces (ruling 21).
- Daemon logs are too wordy: print events only (ruling 20).
- A trace should span client processes: that needs the context in the
  stored session, a state format change.

## References

- `book/src/how-to/telemetry.md`: how to turn each sink on and read it.
- `book/src/reference/metrics.md`: every metric, label and span, what
  each activity covers, and the overhead numbers.
- `book/src/contributing/performance.md`: how the telemetry is used
  when tuning.
- `book/src/contributing/testing.md`: the `otel` feature and the check
  of a build without it.
- [ADR-0004](ADR-0004-cli-output-and-progress.md): output levels, where
  the summary moved to `-vv`.
- [ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md): `Hello`.
- [ADR-0022](ADR-0022-daemon-reload-and-no-root.md): what a reload
  re-reads.
- [ADR-0024](ADR-0024-performance-and-durability-defaults.md): defaults
  set from these measurements.
- [ADR-0028](ADR-0028-protocol-capture-and-pbwalk.md): the protocol
  trace and captures.
- [ADR-0038](ADR-0038-one-job-per-crate.md): the crate split.
- [#443](https://github.com/irsync-dev/irsync/issues/443), [#560](https://github.com/irsync-dev/irsync/issues/560), [#386](https://github.com/irsync-dev/irsync/issues/386): the open issues of the area.
- [#381](https://github.com/irsync-dev/irsync/issues/381), [#439](https://github.com/irsync-dev/irsync/pull/439): page-fault and buffer-pool counters.
- [#208](https://github.com/irsync-dev/irsync/issues/208), [#313](https://github.com/irsync-dev/irsync/issues/313), [#571](https://github.com/irsync-dev/irsync/pull/571): the open-file count.
- [#238](https://github.com/irsync-dev/irsync/issues/238), [#242](https://github.com/irsync-dev/irsync/pull/242), [#467](https://github.com/irsync-dev/irsync/issues/467), [#544](https://github.com/irsync-dev/irsync/pull/544), [#48](https://github.com/irsync-dev/irsync/pull/48): meter and sampler
  test fixes.
- [#207](https://github.com/irsync-dev/irsync/issues/207): whether to keep both OTLP transports; both stay.
- [#222](https://github.com/irsync-dev/irsync/issues/222), [#263](https://github.com/irsync-dev/irsync/pull/263): the metered index lock test.
- [#562](https://github.com/irsync-dev/irsync/pull/562): the dependency upgrade that moved `metrics` to 0.25.
- [#463](https://github.com/irsync-dev/irsync/issues/463), [#465](https://github.com/irsync-dev/irsync/pull/465), [#469](https://github.com/irsync-dev/irsync/pull/469), [#474](https://github.com/irsync-dev/irsync/pull/474): the move into
  `irsync-telemetry` and `irsync-telemetry-sinks`.
- [#167](https://github.com/irsync-dev/irsync/pull/167): log events on one line.

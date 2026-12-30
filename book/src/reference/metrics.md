# Metrics

The metrics and spans that `irsync` emits, for the client and the daemon. How
to collect them is in [Watch a transfer with telemetry](../how-to/telemetry.md).

## Labels

Every `irsync_*` metric but the few named below carries `side` (`client` or
`daemon`) and `role` (`sender` or `receiver`). The daemon's per-session
metrics also carry `export`. There are no path or session-id labels, to keep
the number of series small; the session id is on the `session` span.

The busy-time and active-time counters, the literal, matched and hashed
byte counters, `irsync_hashed_files_total` and the disk counters are process-wide meters,
published once a second and at exit. They add up across the exports a daemon
serves and carry no `export` label.

The `process_*` metrics carry only `side`, and `mode` for CPU: they describe
the process, not a session. So do the `irsync_piece_buffers_*` counters, which
count the buffers incoming data is read into, for every session together, and
`irsync_build_info`, which names the build.

The Prometheus names below are also the OTLP names. OTLP units follow the Unit
column.

## Counters

| Name | Unit | Extra labels | Meaning |
| --- | --- | --- | --- |
| `irsync_busy_microseconds_total` | microseconds | `activity` | Time spent per activity, summed over tasks: `walk`, `plan`, `hash`, `read`, `send`, `recv`, `write`, `place`, `delete`, `index_wait`, and `peer_wait`. See [Busy time and peer wait](#busy-time-and-peer-wait). |
| `irsync_active_microseconds_total` | microseconds | `activity` | Wall time with at least one task doing each activity, without `peer_wait`, added when a session ends. |
| `irsync_sessions_total` | count | `outcome` | Sessions ended: `ok`, `partial`, `failed`, `max_delete`. Counts connection attempts: a client session that reconnects counts `failed` and then `ok`. |
| `irsync_files_total` | count | `result` | Regular files: `transferred`, or `skipped` because they were up to date. A session that fails still counts both. A file one connection transferred is not `skipped` when the session resumes, and is `transferred` once. See [Sessions over several connections](#sessions-over-several-connections). |
| `irsync_entries_listed_total` | count | `kind` | Source entries listed: `regular`, `directory`, `symlink`, `special`. Each entry once per session, also when a session that resumes lists again. See [Sessions over several connections](#sessions-over-several-connections). |
| `irsync_literal_bytes_total` | bytes | | File data sent or received as literal chunk bytes. |
| `irsync_matched_bytes_total` | bytes | | File data the receiver did not take from the sender (local copies, earlier progress, files already identical), counted when each file is placed; the sender counts what the receiver's acknowledgement reports. |
| `irsync_hashed_bytes_total` | bytes | | Bytes the hashers read. |
| `irsync_hashed_files_total` | count | | Files the hashers read. |
| `irsync_disk_read_bytes_total` | bytes | | File data `irsync` read from disk. |
| `irsync_disk_write_bytes_total` | bytes | | File data `irsync` wrote to disk. |
| `irsync_wire_bytes_total` | bytes | `direction` | Bytes on the QUIC connection: `tx` or `rx`. Added once a second while a session runs, so a session that fails has counted them too. |
| `irsync_created_entries_total` | count | | Entries created new at the destination: files, directories, symlinks and special files. A new file is also `transferred` in `irsync_files_total`. A session that fails counts what it created. See [Sessions over several connections](#sessions-over-several-connections). |
| `irsync_failed_entries_total` | count | | Entries of any kind with at least one error, each once. Errors about the session as a whole, such as an incomplete listing or a refused deletion pass, are not counted. A session that fails counts none. |
| `irsync_deleted_entries_total` | count | | Entries the receiver deleted, also in a session that fails later. The sending side counts what the receiver's heartbeats report, at most half a second behind. |
| `irsync_piece_buffers_total` | count | `source` | Data frames read, by where their 64 KiB buffer came from: `pool` (an idle buffer used again) or `new`. See [The buffer pool](#the-buffer-pool). |
| `irsync_piece_buffers_freed_total` | count | | Buffers freed after use because the pool already held as many idle ones as it keeps. |
| `process_cpu_seconds_total` | seconds | `mode` (`user`, `sys`) | CPU time of the process. Always 0 on Windows. |
| `process_minor_page_faults_total` | count | | Page faults served without reading from disk, mostly memory the process touches for the first time. Always 0 on Windows. |
| `irsync_reconnects_total` | count | `reason` | Client reconnects: `dial` (no connection yet) or `lost`. |
| `irsync_quic_lost_packets_total` | count | | QUIC packets lost, sampled once a second. |

## Histograms

On the debug port each histogram has `_bucket`, `_sum` and `_count`
series. The times use bounds from 1 ms to 5 min, and the sizes from 1 KiB to
1 GiB in powers of four. OTLP uses the same bounds.

| Name | Unit | Extra labels | Meaning |
| --- | --- | --- | --- |
| `irsync_phase_duration_seconds` | seconds | `phase` | Wall time of each session phase: `connect`, `handshake`, `list`, `plan`, `transfer`, `delete`, `reconnect`. Phases overlap. |
| `irsync_file_transfer_duration_seconds` | seconds | | From a file's first request to its completion. |
| `irsync_hash_wait_duration_seconds` | seconds | | Time a role waited on a hash result. |
| `irsync_fsync_duration_seconds` | seconds | | Time to fsync a received file (only with `--fsync`, or a push into an export with `fsync = true`). |
| `irsync_file_size_bytes` | bytes | | Size of each transferred file. |
| `irsync_quic_rtt_seconds` | seconds | | QUIC path RTT, sampled once a second per connection. |

## Gauges

| Name | Unit | Extra labels | Meaning |
| --- | --- | --- | --- |
| `irsync_build_info` | count | `version`, `commit` | Always 1. The labels name the `irsync` build that publishes the metrics: its version, and the short git commit it was built from (`unknown` when the build did not know it). |
| `irsync_sessions_active` | count | | Sessions the daemon is serving. |
| `irsync_streams_open` | count | | Open data streams. |
| `irsync_hash_queue_depth` | count | | Hash jobs waiting for a worker. |
| `process_max_resident_memory_bytes` | bytes | | Peak resident set size. Always 0 on Windows. |
| `process_open_fds` | count | | Open file descriptors. |

## Sessions over several connections

A session whose connection is lost carries on over a new one, and can take
several. The entries listed, the files skipped, the entries created and the
files transferred count the session, not its connections: each entry once,
however many connections listed, skipped, made or sent it.

They are counted when a connection ends, finished or failed. Each side
stores with the session what its metrics have counted so far, and the next
connection adds only what goes beyond that. So a session that fails and is
never resumed still counts what it did, and one that resumes and lists the
whole tree again does not count it twice. The sending side counts what the
receiver's heartbeats report, at most half a second behind. A file placed
just as the connection was lost, whose word never reached the sender, is
counted by the next connection.

## The buffer pool

Each piece of file data arrives in a frame of about 64 KiB. Once a piece is
written, its buffer goes to a pool of up to 32 idle ones (about 2 MiB), and
the next frame is read into it. Without the pool, each frame gets fresh memory
from the kernel, which costs a page fault for every 4 KiB of it.

- `source="new"` growing during a transfer means no idle buffer was there
  when a frame arrived: more pieces were waiting to be written than the pool
  had given back.
- `irsync_piece_buffers_freed_total` growing means the pool was full when a
  buffer came back.
- Only when both grow during the same transfer would a larger pool help: the
  pieces in flight swing by more than the pool holds. If only `new` grows,
  the pool is never full, and a larger one would change nothing.

## Busy time and peer wait

`irsync_busy_microseconds_total{activity}` counts microseconds, not seconds,
because the `metrics` crate has only integer counters and seconds would lose
the fraction. Each activity counts the time tasks spent doing it, summed over
every task.

- `send` and `recv` include network and flow-control waits on the data
  streams: a stream blocked on the peer's window, or paused by `--bwlimit`, is
  still busy sending.
- `peer_wait` is wall time with no activity in progress at all: this side has
  no local work and waits for the peer.
- An activity that runs on the other side shows up here as `peer_wait`. For
  example, on a push the daemon plans, so the client's planning time is
  `peer_wait`, not `plan`.
- `index_wait` is time spent waiting on the index: for its lock while another
  task holds it, or for the entries this side queued to be written. The index
  is one SQLite database per root. Placed and hashed files, and entries of
  copy sources found gone, are queued for a writer thread that writes them in
  batches: whatever queues up within 10 ms of the first entry, since every
  commit empties the read connections' page caches. Nobody waits for that,
  except once at the end of a session and before a lookup that needs freshly
  hashed files. The rarer writes, such as saving progress, take turns behind
  one lock, and lookups run on read connections of their own. The waiting
  task's own activity, `write` or `place`, counts the same time too.
- `hash` on a receiver is the check of each arriving chunk against its hash,
  and the hashing of existing files. On a sender it includes encoding a chunk
  against the receiver's bases, that is matching its blocks.
- `place` covers every entry made or updated at the destination: placing
  received files, creating directories, symlinks and special files, and
  updating an entry's metadata alone. Deciding what to do with an entry is
  `plan`.

Busy times can add up to more than the wall time: files are hashed, sent and
written in parallel, so ten workers busy for one second each count ten
seconds. They say where the work is, not how long the run took. `peer_wait` is
the only one that cannot overlap the others.

`irsync_active_microseconds_total{activity}` is the other half: the wall time
during which at least one task was doing the activity, so it never exceeds the
wall time. Busy divided by active is how many tasks did it at once, on
average. The `-vv` summary shows the active time, followed by `×N` when that
average is 1.5 or more: `place 18.2s ×14.8` is 18.2 s of the run during which
about fifteen files were being placed at a time. `index_wait` appears there as
`index` on the `waiting` line.

## Transfer rates and goodput

Figures comparable to the progress block's `sent` and `synced` rates and its
goodput can be drawn from the two byte counters. They are not identical: the
block counts matched data as soon as a file's chunks are requested, while
`irsync_matched_bytes_total` counts it when the file is placed, and also
counts files found already identical. In PromQL, for the client:

```text
# sent: bytes on the wire per second
sum(rate(irsync_literal_bytes_total{side="client"}[1m]))

# synced: bytes put in place per second, sent or matched
sum(rate(irsync_literal_bytes_total{side="client"}[1m]))
  + sum(rate(irsync_matched_bytes_total{side="client"}[1m]))

# goodput: synced bytes per byte on the wire (1 means nothing matched)
(sum(increase(irsync_literal_bytes_total{side="client"}[1h]))
  + sum(increase(irsync_matched_bytes_total{side="client"}[1h])))
  / sum(increase(irsync_literal_bytes_total{side="client"}[1h]))
```

Pick one `side`: the client and the daemon count the same bytes, so adding
both counts them twice. For a daemon, use `side="daemon"`; its counters add
up across all the sessions it serves. Matched bytes are counted when each file
is placed, so over a short range the synced rate jumps at the end of large
files; a range of a minute or more smooths that out.

## Spans

Span names are stable. The per-file spans, `file` and its children, reach the
span sinks only with `IRSYNC_TRACE_FILES=1`.

```text
session            session_id, direction, side, role, endpoint_id, peer,
 |                 resumed, source_index (client); at the end rtt_max_ms, cwnd,
 |                 lost_packets, reconnects
 +- connect        attempt, path          (client only, one per attempt)
 +- handshake
 +- list
 +- plan
 +- transfer
 |   +- file       path, size, kind (new or delta)   [IRSYNC_TRACE_FILES=1]
 |       +- hash   (sender)
 |       +- send   (sender)
 |       +- verdict (sender: has the source changed since it was hashed)
 |       +- recv   (receiver)
 |       +- place  (receiver: rename, metadata, fsync with --fsync)
 +- delete         mode                   (each deletion pass)
 +- reconnect      attempt, reason        (wait between attempts)
```

`path` on `connect` is `direct` or `relay`. `session` is a root span per
source. On the client it starts a new trace. On the daemon it is a child of
the client's `session` span when the daemon exports over OTLP: the client's
W3C trace context travels in its first message, so one sync is one trace
across both machines. The local `EndpointId` is the `endpoint_id` field on
`session` spans, not a resource attribute, and it is recorded only while spans
are exported over OTLP. Events logged inside a span pick up its context.

Log lines show that context too. The daemon's lines, and the client's under
`-vv`, start with the span stack and its fields, as in
`session{session_id=… side="daemon" …}:transfer: …`.

## Overhead

The cost of the telemetry was measured as a push of a generated tree to a
local daemon on the same machine: `irsync -a --no-resume`, an empty
destination, a warm source index, release builds. The baseline is a build
without the telemetry code.

The tree is `filegen run --seed 1 --steps 600000 --max-total-size 2G
--max-file-size 192K`: 22,000 files, 1.7 GiB, on tmpfs, so that disk speed
does not enter. The machine was shared and noisy, and single runs of the same
binary varied by up to 2x. The runs were therefore interleaved in random
order, and the table pools 23 runs per configuration over three batches. The
last two columns are from the last batch, 10 runs, as medians, and add the
client's and the daemon's CPU time, which is far steadier than wall time.

| Configuration | Wall median, 23 runs | vs baseline | Wall median, 10 runs | CPU median, client + daemon | vs baseline |
| --- | --- | --- | --- | --- | --- |
| baseline | 11.59 s | | 11.97 s | 44.4 s | |
| sinks off | 11.64 s | +0.4% | 10.50 s | 43.5 s | -2.1% |
| all sinks on | 11.26 s | -2.8% | 11.45 s | 46.5 s | +4.6% |

"All sinks on" is the session summary (`-vv`), the debug port on the client and the daemon, and OTLP
over HTTP on both sides. The OTLP endpoint was a local HTTP server that
answers every request with 200, so serialising and sending are measured and a
collector's own work is not. Against sinks off, the median wall time with
everything on is 3.3% lower (pooled) and the CPU time 6.8% higher (10 runs).
The extra CPU is the once-a-second sampler, the 22,000 per-file lines and the
exporters, running on otherwise idle cores.

### The metrics alone

Most of that extra CPU is not the metrics. A second measurement, of
2026-12-25, turned on only the debug port, on the client and the daemon, so
that every metric is recorded and published and nothing else is added: no
`-vv`, no OTLP. It is the same push of the same tree, with one binary and
three configurations: the debug port off, on, and on while a client fetched
`/metrics` from both sides every 5 seconds.

On the shared machine the CPU time of identical runs differed by 10% and
more, which is more than the effect. The table therefore counts CPU
instructions (`perf stat -e instructions`, client plus daemon), which differ
by about 3% between identical runs. It gives medians of 10 rounds, each round
running the three configurations in random order.

| Configuration | Instructions, median | vs off |
| --- | --- | --- |
| debug port off | 117.3 billion | |
| debug port on | 117.7 billion | +0.4% |
| debug port on, scraped | 117.9 billion | +0.6% |

Recording and publishing every metric costs less than 1% of the CPU, at the
edge of what this setup can measure: with the port on, a round took more
instructions than with it off in 7 rounds of 10. A run lasted 7 to 9 seconds,
so a scraped run answered one or two requests on each side, of about 19 KB
each.

No single metric was measured apart
([#443](https://github.com/irsync-dev/irsync/issues/443)): all 32 together
cost less than the runs differ by.

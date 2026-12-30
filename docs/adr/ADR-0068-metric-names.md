# ADR-0068: Name the metrics by Prometheus's rules, and serve real histograms on the debug port

- **Status:** Accepted
- **Date:** 2026-12-24
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-telemetry`, `irsync-telemetry-sinks`, `irsync-engine`, `area:telemetry`, `area:book`
- **Issues:** [#443](https://github.com/irsync-dev/irsync/issues/443)
- **Pull requests:** [#1152](https://github.com/irsync-dev/irsync/pull/1152)
- **Supersedes:** none. It changes names that
  [ADR-0023](ADR-0023-telemetry-spans-metrics-sinks.md),
  [ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md) and
  [ADR-0024](ADR-0024-performance-and-durability-defaults.md) mention; the
  table under Decision maps the old names to the new ones.

## Summary

Eight metrics and one label get new names, so that every name ends in its
unit, says what it counts, and times are named alike. The debug port now
serves its histograms with buckets, as OTLP already did; before, they came
out as summaries, which cannot be added up across sessions or machines. The
two activity-time counters stay in microseconds, so that they stay counters.

## Context

irsync exports 26 `irsync_*` metrics and 6 `process_*` metrics through the
debug port (Prometheus text) and OTLP. They were added with the telemetry
work ([ADR-0023](ADR-0023-telemetry-spans-metrics-sinks.md)) and were never
reviewed as a set. [#443](https://github.com/irsync-dev/irsync/issues/443)
asks for that review. irsync has no users yet, so a rename costs nothing
today and will cost dashboards and alerts later.

The review compared each name with Prometheus's naming guide (base units,
the unit as the last word before `_total`, a name that says what is
counted) and with OpenTelemetry's conventions. It found:

- **Unit not last.** `irsync_bytes_literal_total`,
  `irsync_bytes_matched_total` and `irsync_bytes_hashed_total` put the unit
  in the middle, while `irsync_disk_read_bytes_total` and
  `irsync_wire_bytes_total` put it last.
- **No noun.** `irsync_deleted_total` does not say what was deleted.
- **Times named two ways.** `irsync_phase_duration_seconds` next to
  `irsync_file_transfer_seconds`, `irsync_hash_wait_seconds` and
  `irsync_fsync_seconds`.
- **A label that misleads.** `irsync_wire_bytes_total{dir}`: in a tool that
  copies files, `dir` reads as "directory".
- **Microseconds.** `irsync_busy_microseconds_total` and
  `irsync_active_microseconds_total` do not use the base unit. The `metrics`
  crate has only whole-number counters, and seconds would lose the fraction.
- **Summaries, not histograms.** The Prometheus recorder was built without
  buckets (`crates/irsync-telemetry-sinks/src/init.rs`). The exporter then
  writes each histogram as a summary: quantiles over a rolling window.
  Quantiles of two sessions or two machines cannot be combined, and the
  reference called them histograms. The OTLP bridge
  (`crates/irsync-telemetry-sinks/src/otel_bridge.rs`) set real bounds.

### Requirements

- Must: every counter name ends in its unit and `_total`.
- Must: a counter stays a counter on both sinks, so that a backend can take
  its rate.
- Must: a histogram can be added up across sessions and machines, on both
  sinks, with the same bounds.
- Should: the names of similar metrics follow one pattern.

### Out of scope

- What collecting each metric costs. That is the other half of
  [#443](https://github.com/irsync-dev/irsync/issues/443).
- Session counts that a failed session never adds, `process_cpu_seconds_total`
  being a gauge, what `irsync_files_total` counts, and a build-info metric.
  The review found them; each is a change of behaviour, not of a name.
- OpenTelemetry's dotted names (`irsync.file.transfer.duration`). The
  Prometheus names stay the OTLP names, as ADR-0023 decided.

## Options considered

### Option 1: Rename to Prometheus's rules, keep microseconds, set buckets

The renames in the table under Decision. The two activity-time counters
keep their unit. The Prometheus recorder gets the bridge's bucket bounds.

- **Good:** every requirement holds. One odd unit remains, and the book
  explains it.
- **Bad:** two names that a Prometheus user would not guess.
- **Cost to build:** small: string constants in `irsync-telemetry` and
  `irsync-engine`, a few lines in `irsync-telemetry-sinks`, the book.
- **Cost to reverse:** another rename, free until there are users.

### Option 2: The same, but activity time in seconds, as gauges

`irsync_busy_seconds_total` and `irsync_active_seconds_total`, published as
gauges holding a fraction, as `process_cpu_seconds_total` is today.

- **Good:** conventional names and units.
- **Bad:** the type is wrong. Over OTLP a gauge is not a sum, and backends
  that work from deltas cannot take its rate.
- **Cost to build:** as Option 1.
- **Cost to reverse:** as Option 1.

### Option 3: Do nothing

- **Good:** no work.
- **Bad:** the names are harder to change with every user, and the debug
  port keeps serving summaries under the name of histograms.

### Comparison

| Requirement | Option 1 | Option 2 | Option 3 |
| --- | --- | --- | --- |
| Unit last | yes | yes | no |
| Counters stay counters | yes | no, two become gauges | yes |
| Histograms add up | yes | yes | only over OTLP |
| One pattern | yes, but for microseconds | yes | no |

## Decision

We will rename the metrics as below, keep the two activity-time counters in
microseconds, and give the Prometheus recorder the same buckets as the OTLP
bridge (Option 1). A right type matters more than a base unit: a rate over
microseconds is still a rate, and a gauge that should be a counter is wrong
for every backend that asks.

| Before | After |
| --- | --- |
| `irsync_bytes_literal_total` | `irsync_literal_bytes_total` |
| `irsync_bytes_matched_total` | `irsync_matched_bytes_total` |
| `irsync_bytes_hashed_total` | `irsync_hashed_bytes_total` |
| `irsync_files_hashed_total` | `irsync_hashed_files_total` |
| `irsync_deleted_total` | `irsync_deleted_entries_total` |
| `irsync_file_transfer_seconds` | `irsync_file_transfer_duration_seconds` |
| `irsync_hash_wait_seconds` | `irsync_hash_wait_duration_seconds` |
| `irsync_fsync_seconds` | `irsync_fsync_duration_seconds` |
| `irsync_wire_bytes_total{dir}` | `irsync_wire_bytes_total{direction}`, values still `tx` and `rx` |

`irsync_quic_rtt_seconds` keeps its name: a round-trip time is a time
already. The other 23 names stay as they are:

| Kind | Names kept |
| --- | --- |
| Counters | `irsync_busy_microseconds_total`, `irsync_active_microseconds_total`, `irsync_sessions_total`, `irsync_files_total`, `irsync_entries_listed_total`, `irsync_disk_read_bytes_total`, `irsync_disk_write_bytes_total`, `irsync_wire_bytes_total`, `irsync_piece_buffers_total`, `irsync_piece_buffers_freed_total`, `irsync_reconnects_total`, `irsync_quic_lost_packets_total`, `process_minor_page_faults_total` |
| Histograms | `irsync_phase_duration_seconds`, `irsync_file_size_bytes`, `irsync_quic_rtt_seconds` |
| Gauges | `irsync_sessions_active`, `irsync_streams_open`, `irsync_hash_queue_depth`, `process_cpu_seconds_total`, `process_max_resident_memory_bytes`, `process_open_fds` |

The bucket bounds live in one place,
`crates/irsync-telemetry-sinks/src/buckets.rs`: 1 ms to 5 min for metrics
whose name ends in `_seconds`, and 1 KiB to 1 GiB in powers of four for
those that end in `_bytes`.

## Consequences

### What gets better

- A name tells its unit and what it counts without the reference.
- `histogram_quantile` works on the debug port's metrics, across sessions
  and machines, and gives the same buckets as a collector fed over OTLP.

### What gets worse, or harder

- Each histogram series on the debug port becomes up to 17 bucket series.
- A percentile is now an estimate within a bucket, no longer the exporter's
  own figure for the last window.
- The older ADRs name metrics that no longer exist under those names.

### Risks

- A new histogram in another unit would come out as a summary again, without
  a warning. A test in `init.rs` pins the two units there are; the comment on
  `prometheus_recorder` says so.

## Impact

- **Users:** the metric names and the label above; `/metrics` serves
  histograms instead of summaries. No flag or config key changes.
- **Wire protocol:** None.
- **Stored state:** None.
- **Security:** None.
- **Platforms:** None.
- **Dependencies:** None.
- **Performance:** a bucketed histogram is a few counters per series; not
  measured apart.
- **Documentation:** `book/src/reference/metrics.md`.

## Implementation

- The renames, the shared bounds and the book page, in one pull request.
- No migration: there are no users and nothing is stored.

### How we will know it works

- `the_debug_port_serves_histograms_with_buckets` in
  `crates/irsync-telemetry-sinks/src/init.rs` fails when `/metrics` holds a
  summary.
- The publishing tests in `crates/irsync-telemetry/src/publish.rs` name the
  counters.

### When to revisit

- When the `metrics` crate gets counters that hold a fraction: the two
  microsecond counters can then move to seconds.
- When irsync has users: a rename then needs a release note and a period
  with both names.

## References

- [#443](https://github.com/irsync-dev/irsync/issues/443): the review this
  decision comes from.
- [ADR-0023](ADR-0023-telemetry-spans-metrics-sinks.md): the telemetry
  design, and why the Prometheus names are also the OTLP names.
- [Metric and label naming](https://prometheus.io/docs/practices/naming/):
  Prometheus's rules.
- [Histograms and summaries](https://prometheus.io/docs/practices/histograms/):
  why summaries cannot be aggregated.

//! Which `metrics` gauges the sinks pass on as counters.

/// Whether the gauge `name` is a counter that holds a fraction, such as
/// `process_cpu_seconds_total`. The `metrics` crate's counters hold only
/// whole numbers, so such a value is published as a gauge set to its running
/// total. Its name ends in `_total`, as every counter's does (ADR-0068), and
/// no real gauge's does.
pub(crate) fn fraction_counter(name: &str) -> bool {
    name.ends_with("_total")
}

//! The histogram bucket bounds every metric sink uses, so a time or a size
//! lands in the same bucket on the debug port and over OTLP.

/// Bounds for durations in seconds: 1 ms to 5 min.
pub(crate) const SECONDS: [f64; 16] = [
    0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0, 300.0,
];

/// Bounds for sizes in bytes: 1 KiB to 1 GiB in powers of four.
pub(crate) fn bytes() -> Vec<f64> {
    (5..=15).map(|i| 4f64.powi(i)).collect()
}

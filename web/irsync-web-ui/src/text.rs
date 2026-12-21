//! Numbers and times as the pages show them.

/// `n` with a thin group separator every three digits: 12,345.
pub fn count(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A size in bytes, in the largest unit that keeps it at 1 or more, with
/// one decimal below 10: 512 bytes, 1.5 KB, 23 MB. Units of 1000, as
/// `irsync` prints them.
pub fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if n < 1000 {
        return format!("{n} bytes");
    }
    let mut v = n as f64 / 1000.0;
    let mut unit = 0;
    while v >= 1000.0 && unit + 1 < UNITS.len() {
        v /= 1000.0;
        unit += 1;
    }
    if v < 10.0 {
        format!("{v:.1} {}", UNITS[unit])
    } else {
        format!("{v:.0} {}", UNITS[unit])
    }
}

/// How long `secs` is, roughly: "40 seconds", "5 minutes", "3 hours",
/// "2 days".
pub fn span(secs: u64) -> String {
    let (n, unit) = match secs {
        0..=89 => (secs, "second"),
        90..=3569 => ((secs + 30) / 60, "minute"),
        3570..=129_599 => ((secs + 1800) / 3600, "hour"),
        _ => ((secs + 43_200) / 86_400, "day"),
    };
    if n == 1 {
        format!("1 {unit}")
    } else {
        format!("{n} {unit}s")
    }
}

/// `then` from `now`: "5 minutes ago", "just now", or "in 3 hours".
pub fn when(then: u64, now: u64) -> String {
    if then.abs_diff(now) < 5 {
        "just now".to_string()
    } else if then <= now {
        format!("{} ago", span(now - then))
    } else {
        format!("in {}", span(then - now))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_are_grouped_by_thousands() {
        assert_eq!(count(0), "0");
        assert_eq!(count(999), "999");
        assert_eq!(count(1000), "1,000");
        assert_eq!(count(1_234_567), "1,234,567");
    }

    #[test]
    fn sizes_take_the_largest_unit() {
        assert_eq!(bytes(512), "512 bytes");
        assert_eq!(bytes(1500), "1.5 KB");
        assert_eq!(bytes(23_000_000), "23 MB");
        assert_eq!(bytes(4_200_000_000_000), "4.2 TB");
    }

    #[test]
    fn times_read_as_words() {
        assert_eq!(when(100, 140), "40 seconds ago");
        assert_eq!(when(1000, 1060), "60 seconds ago");
        assert_eq!(when(0, 300), "5 minutes ago");
        assert_eq!(when(3600 * 3, 0), "in 3 hours");
        assert_eq!(when(86_400 * 7, 0), "in 7 days");
        assert_eq!(when(100, 102), "just now");
        assert_eq!(span(3540), "59 minutes");
        assert_eq!(span(3600), "1 hour");
        assert_eq!(span(86_400), "24 hours");
        assert_eq!(span(200_000), "2 days");
    }
}

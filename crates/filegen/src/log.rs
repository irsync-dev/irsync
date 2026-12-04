//! Operation log: one parseable text line per step, plus run header/footer
//! and per-kind statistics.

use crate::caps::Caps;
use crate::escape::{log_escape, log_unescape};
use crate::kind::OpKind;
use crate::platform::{self, FileKind, Platform, Stat};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

const TS_FMT: &str = "%Y-%m-%dT%H:%M:%S%.6fZ";

/// What one executed step did, as recorded in the log.
pub struct OpRecord {
    pub kind: OpKind,
    pub path: Vec<u8>,
    pub to: Option<Vec<u8>>,
    pub bytes: u64,
    pub details: Vec<(&'static str, String)>,
}

/// The state of one path right after a step: kind, size, permission bits
/// and mtime.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PostStat {
    /// `f` file, `d` dir, `l` symlink, `p` fifo, `c` char dev, `b` block
    /// dev, `s` socket, `?` anything else.
    pub kind: char,
    pub size: u64,
    /// Permission bits (`mode & 0o7777`).
    pub mode: u32,
    pub mtime_ns: i128,
}

impl PostStat {
    pub fn of(m: &Stat) -> PostStat {
        let kind = match m.kind {
            FileKind::File => 'f',
            FileKind::Dir => 'd',
            FileKind::Symlink => 'l',
            FileKind::Fifo => 'p',
            FileKind::CharDev => 'c',
            FileKind::BlockDev => 'b',
            FileKind::Socket => 's',
            FileKind::Other => '?',
        };
        PostStat {
            kind,
            size: m.size,
            mode: m.mode & 0o7777,
            mtime_ns: m.mtime_ns,
        }
    }

    /// `lstat` of `p`; `None` if it is absent (or cannot be read).
    pub fn lstat(p: &Path) -> Option<PostStat> {
        platform::lstat(p).ok().map(|m| PostStat::of(&m))
    }

    fn fmt(p: &Option<PostStat>) -> String {
        match p {
            None => "-".to_string(),
            Some(p) => format!("{}:{}:{:o}:{}", p.kind, p.size, p.mode, p.mtime_ns),
        }
    }

    fn parse(s: &str) -> Option<Option<PostStat>> {
        if s == "-" {
            return Some(None);
        }
        let mut it = s.splitn(4, ':');
        let kind = it.next()?;
        let mut cs = kind.chars();
        let kind = cs.next()?;
        if cs.next().is_some() {
            return None;
        }
        Some(Some(PostStat {
            kind,
            size: it.next()?.parse().ok()?,
            mode: u32::from_str_radix(it.next()?, 8).ok()?,
            mtime_ns: it.next()?.parse().ok()?,
        }))
    }
}

/// Stats of the touched paths after a step; `None` for a path that was
/// absent. `to` is `Some` only when the record has a `to`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Post {
    pub path: Option<PostStat>,
    pub to: Option<Option<PostStat>>,
}

/// How long a step took, as the operation measured it.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    /// Time in the filesystem syscalls; zero in a dry run.
    pub dur: Duration,
    /// Time generating content bytes, for operations that write drawn
    /// content; `None` for the rest.
    pub gen: Option<Duration>,
}

/// Run parameters written as the `# run` line.
pub struct Header {
    pub seed: u64,
    pub start_step: u64,
    pub steps: u64,
    pub log_path: PathBuf,
    pub state_path: PathBuf,
    pub config_file: Option<PathBuf>,
    pub dry_run: bool,
    pub started: jiff::Timestamp,
    pub platform: Platform,
    pub caps: Caps,
    /// The tree's file system; `None` on Unix, where filegen does not look.
    pub fs: Option<String>,
}

/// Run outcome written as the `# end` line.
pub struct Footer {
    pub steps_done: u64,
    pub outcome: String,
    pub elapsed: Duration,
    /// Steps of this invocation that found nothing to do; logged when > 0.
    pub skipped: u64,
}

/// Per-kind counters and raw durations.
#[derive(Default)]
pub struct KindStats {
    pub count: u64,
    pub bytes: u64,
    durs_us: Vec<u32>,
    /// Summed content-generation time; `Some` once any step of the kind
    /// reported one.
    gen_us: Option<u64>,
}

/// Statistics over all recorded steps, keyed by kind.
#[derive(Default)]
pub struct Stats(BTreeMap<OpKind, KindStats>);

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct KindSummary {
    pub kind: OpKind,
    pub count: u64,
    pub bytes: u64,
    pub p50_us: u32,
    pub p99_us: u32,
    pub max_us: u32,
    /// Total time spent generating content bytes, for kinds that write
    /// drawn content; absent for the rest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gen_total_us: Option<u64>,
}

impl Stats {
    pub fn record(&mut self, kind: OpKind, bytes: u64, dur: Duration, gen: Option<Duration>) {
        let k = self.0.entry(kind).or_default();
        k.count += 1;
        k.bytes += bytes;
        k.durs_us
            .push(u32::try_from(dur.as_micros()).unwrap_or(u32::MAX));
        if let Some(g) = gen {
            *k.gen_us.get_or_insert(0) += u64::try_from(g.as_micros()).unwrap_or(u64::MAX);
        }
    }

    /// One summary per kind seen, in `OpKind::ALL` order.
    pub fn summary(&self) -> Vec<KindSummary> {
        OpKind::ALL
            .iter()
            .filter_map(|kind| {
                let k = self.0.get(kind).filter(|k| k.count > 0)?;
                let mut d = k.durs_us.clone();
                d.sort_unstable();
                let n = d.len();
                Some(KindSummary {
                    kind: *kind,
                    count: k.count,
                    bytes: k.bytes,
                    p50_us: d[(n - 1) / 2],
                    p99_us: d[((n - 1) * 99).div_ceil(100)],
                    max_us: d[n - 1],
                    gen_total_us: k.gen_us,
                })
            })
            .collect()
    }
}

/// Appending line writer for the operation log.
pub struct LogWriter {
    out: BufWriter<std::fs::File>,
    echo: bool,
}

fn fmt_ts(ts: jiff::Timestamp) -> String {
    ts.strftime(TS_FMT).to_string()
}

fn quoted(bytes: &[u8]) -> String {
    format!("\"{}\"", log_escape(bytes))
}

fn path_bytes(p: &Path) -> Vec<u8> {
    platform::path_to_bytes(p)
}

/// Bare when only `[A-Za-z0-9_.:+-/=]`, else quoted and escaped.
fn detail_value(v: &str) -> String {
    let bare = !v.is_empty()
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.:+-/=".contains(c));
    if bare {
        v.to_string()
    } else {
        quoted(v.as_bytes())
    }
}

impl LogWriter {
    pub fn open_append(path: &Path, echo: bool) -> io::Result<LogWriter> {
        let f = OpenOptions::new().create(true).append(true).open(path)?;
        Ok(LogWriter {
            out: BufWriter::new(f),
            echo,
        })
    }

    fn line(&mut self, s: &str) -> io::Result<()> {
        if self.echo {
            eprintln!("{s}");
        }
        self.out.write_all(s.as_bytes())?;
        self.out.write_all(b"\n")
    }

    pub fn header(&mut self, h: &Header) -> io::Result<()> {
        let config = match &h.config_file {
            Some(c) => quoted(&path_bytes(c)),
            None => "\"-\"".to_string(),
        };
        let s = format!(
            "# run seed={} start_step={} steps={} log={} state={} config={} dry_run={} started={} platform={} caps={} fs={}",
            h.seed,
            h.start_step,
            h.steps,
            quoted(&path_bytes(&h.log_path)),
            quoted(&path_bytes(&h.state_path)),
            config,
            u8::from(h.dry_run),
            fmt_ts(h.started),
            h.platform.as_str(),
            h.caps.log_value(),
            h.fs.as_deref().unwrap_or("-"),
        );
        self.line(&s)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn step(
        &mut self,
        step: u64,
        ts: jiff::Timestamp,
        rec: &OpRecord,
        timing: Timing,
        dry: bool,
        pressure: f64,
        post: Option<&Post>,
    ) -> io::Result<()> {
        let mut s = format!(
            "step={step} ts={} op={} path={}",
            fmt_ts(ts),
            rec.kind.name(),
            quoted(&rec.path)
        );
        if let Some(to) = &rec.to {
            s.push_str(&format!(" to={}", quoted(to)));
        }
        if dry {
            s.push_str(" dry=1");
        }
        if rec.bytes > 0 {
            s.push_str(&format!(" bytes={}", rec.bytes));
        }
        for (k, v) in &rec.details {
            s.push_str(&format!(" {k}={}", detail_value(v)));
        }
        if let Some(p) = post {
            s.push_str(&format!(" post={}", PostStat::fmt(&p.path)));
            if let Some(t) = &p.to {
                s.push_str(&format!(" post_to={}", PostStat::fmt(t)));
            }
        }
        if pressure > 0.0 {
            s.push_str(&format!(" pressure={pressure:.2}"));
        }
        s.push_str(&format!(" dur_us={}", timing.dur.as_micros()));
        if let Some(g) = timing.gen {
            s.push_str(&format!(" gen_us={}", g.as_micros()));
        }
        self.line(&s)
    }

    pub fn failure(
        &mut self,
        step: u64,
        kind: OpKind,
        path: &[u8],
        to: Option<&[u8]>,
        err: &io::Error,
    ) -> io::Result<()> {
        let mut s = format!(
            "step={step} ts={} op={} path={}",
            fmt_ts(jiff::Timestamp::now()),
            kind.name(),
            quoted(path),
        );
        if let Some(to) = to {
            s.push_str(&format!(" to={}", quoted(to)));
        }
        s.push_str(&format!(" error={}", quoted(err.to_string().as_bytes())));
        self.line(&s)
    }

    pub fn footer(&mut self, f: &Footer, summary: &[KindSummary]) -> io::Result<()> {
        let mut s = format!(
            "# end steps_done={} outcome={} elapsed_ms={}",
            f.steps_done,
            detail_value(&f.outcome),
            f.elapsed.as_millis()
        );
        if f.skipped > 0 {
            s.push_str(&format!(" skipped={}", f.skipped));
        }
        self.line(&s)?;
        for k in summary {
            let mut s = format!(
                "# stat op={} count={} bytes={} p50_us={} p99_us={} max_us={}",
                k.kind.name(),
                k.count,
                k.bytes,
                k.p50_us,
                k.p99_us,
                k.max_us
            );
            if let Some(g) = k.gen_total_us {
                s.push_str(&format!(" gen_total_us={g}"));
            }
            self.line(&s)?;
        }
        self.flush()
    }

    pub fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

/// A successful step line read back from the log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepLine {
    pub step: u64,
    pub op: OpKind,
    pub path: Vec<u8>,
    pub to: Option<Vec<u8>>,
    pub bytes: u64,
    pub details: BTreeMap<String, String>,
    /// Outer `None`: not logged (dry run). `Some(None)`: absent after the
    /// step.
    pub post: Option<Option<PostStat>>,
    pub post_to: Option<Option<PostStat>>,
}

/// Splits a line into `key=value` fields; a value is a quoted, escaped
/// string (returned unescaped) or a bare word.
fn fields(line: &str) -> Option<Vec<(&str, Vec<u8>)>> {
    let b = line.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b' ' {
            i += 1;
            continue;
        }
        let eq = i + line[i..].find('=')?;
        let key = &line[i..eq];
        if key.contains(' ') {
            return None;
        }
        i = eq + 1;
        if b.get(i) == Some(&b'"') {
            let start = i + 1;
            let mut j = start;
            loop {
                match b.get(j)? {
                    b'\\' => j += 2,
                    b'"' => break,
                    _ => j += 1,
                }
            }
            out.push((key, log_unescape(line.get(start..j)?).ok()?));
            i = j + 1;
        } else {
            let end = line[i..].find(' ').map_or(b.len(), |n| i + n);
            out.push((key, line.as_bytes()[i..end].to_vec()));
            i = end;
        }
    }
    Some(out)
}

/// Parses a step line written by [`LogWriter::step`]. `None` for `#` lines,
/// failure lines and anything malformed.
pub fn parse_step_line(line: &str) -> Option<StepLine> {
    if line.starts_with('#') {
        return None;
    }
    let mut step = None;
    let mut op = None;
    let mut path = None;
    let mut to = None;
    let mut bytes = 0;
    let mut details = BTreeMap::new();
    let mut post = None;
    let mut post_to = None;
    for (k, v) in fields(line)? {
        let text = || String::from_utf8_lossy(&v).into_owned();
        match k {
            "error" => return None,
            "step" => step = text().parse().ok(),
            "op" => {
                let name = text();
                op = OpKind::ALL.iter().copied().find(|o| o.name() == name);
            }
            "path" => path = Some(v.clone()),
            "to" => to = Some(v.clone()),
            "bytes" => bytes = text().parse().ok()?,
            "post" => post = Some(PostStat::parse(&text())?),
            "post_to" => post_to = Some(PostStat::parse(&text())?),
            "ts" | "dry" | "pressure" | "dur_us" | "gen_us" => {}
            _ => {
                details.insert(k.to_string(), text());
            }
        }
    }
    Some(StepLine {
        step: step?,
        op: op?,
        path: path?,
        to,
        bytes,
        details,
        post,
        post_to,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kind::OpKind;
    use std::fs;
    use std::path::PathBuf;
    use std::time::Duration;

    fn tmp_path(name: &str) -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join(name);
        (d, p)
    }

    fn ts() -> jiff::Timestamp {
        "2026-10-20T12:00:00.123456Z".parse().unwrap()
    }

    #[test]
    fn step_line_format() {
        let (_d, p) = tmp_path("x.log");
        let mut w = LogWriter::open_append(&p, false).unwrap();
        let rec = OpRecord {
            kind: OpKind::Rename,
            path: b"a b".to_vec(),
            to: Some(b"c\"d".to_vec()),
            bytes: 0,
            details: vec![("size", "12".into())],
        };
        w.step(
            7,
            ts(),
            &rec,
            Timing {
                dur: Duration::from_micros(812),
                gen: None,
            },
            false,
            0.0,
            None,
        )
        .unwrap();
        w.flush().unwrap();
        assert_eq!(
            fs::read_to_string(&p).unwrap(),
            "step=7 ts=2026-10-20T12:00:00.123456Z op=rename path=\"a b\" to=\"c\\\"d\" size=12 dur_us=812\n"
        );
    }

    #[test]
    fn dry_and_pressure_and_bytes_appear() {
        let (_d, p) = tmp_path("x.log");
        let mut w = LogWriter::open_append(&p, false).unwrap();
        let rec = OpRecord {
            kind: OpKind::Append,
            path: b"f".to_vec(),
            to: None,
            bytes: 5,
            details: vec![("note", "has space".into())],
        };
        w.step(
            1,
            ts(),
            &rec,
            Timing {
                dur: Duration::ZERO,
                gen: None,
            },
            true,
            0.25,
            None,
        )
        .unwrap();
        w.flush().unwrap();
        assert_eq!(
            fs::read_to_string(&p).unwrap(),
            "step=1 ts=2026-10-20T12:00:00.123456Z op=append path=\"f\" dry=1 bytes=5 note=\"has space\" pressure=0.25 dur_us=0\n"
        );
    }

    #[test]
    fn failure_line() {
        let (_d, p) = tmp_path("x.log");
        let mut w = LogWriter::open_append(&p, false).unwrap();
        let err = io::Error::other("boom \"x\"");
        w.failure(3, OpKind::Mkdir, b"d", None, &err).unwrap();
        w.failure(4, OpKind::Rename, b"a", Some(b"b c"), &err)
            .unwrap();
        w.flush().unwrap();
        let s = fs::read_to_string(&p).unwrap();
        let lines: Vec<&str> = s.lines().collect();
        assert!(lines[0].starts_with("step=3 ts="));
        assert!(lines[0].ends_with(" op=mkdir path=\"d\" error=\"boom \\\"x\\\"\""));
        assert!(lines[1].ends_with(" op=rename path=\"a\" to=\"b c\" error=\"boom \\\"x\\\"\""));
        let t = s.split(' ').nth(1).unwrap().strip_prefix("ts=").unwrap();
        assert_eq!(t.len(), "2026-10-20T12:00:00.123456Z".len());
        assert!(t.parse::<jiff::Timestamp>().is_ok());
    }

    #[test]
    fn append_across_opens_and_header_footer() {
        let (_d, p) = tmp_path("x.log");
        let h = Header {
            seed: 42,
            start_step: 0,
            steps: 10,
            log_path: p.clone(),
            state_path: PathBuf::from("s.yaml"),
            config_file: None,
            dry_run: false,
            started: ts(),
            platform: Platform::Unix,
            caps: Caps::ALL,
            fs: None,
        };
        {
            let mut w = LogWriter::open_append(&p, false).unwrap();
            w.header(&h).unwrap();
            w.flush().unwrap();
        }
        let mut w = LogWriter::open_append(&p, false).unwrap();
        let rec = OpRecord {
            kind: OpKind::Mkdir,
            path: b"d".to_vec(),
            to: None,
            bytes: 0,
            details: vec![],
        };
        w.step(
            0,
            ts(),
            &rec,
            Timing {
                dur: Duration::from_micros(9),
                gen: None,
            },
            false,
            0.0,
            None,
        )
        .unwrap();
        let mut st = Stats::default();
        st.record(OpKind::Mkdir, 0, Duration::from_micros(9), None);
        w.footer(
            &Footer {
                steps_done: 1,
                outcome: "ok".into(),
                elapsed: Duration::from_millis(5),
                skipped: 0,
            },
            &st.summary(),
        )
        .unwrap();
        let text = fs::read_to_string(&p).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 4);
        assert!(lines[0].starts_with("# run seed=42 start_step=0 steps=10 log=\""));
        assert!(lines[0].ends_with(
            "state=\"s.yaml\" config=\"-\" dry_run=0 started=2026-10-20T12:00:00.123456Z platform=unix caps=symlinks,hardlinks,sparse fs=-"
        ));
        assert!(lines[1].starts_with("step=0 "));
        assert_eq!(lines[2], "# end steps_done=1 outcome=ok elapsed_ms=5");
        assert_eq!(
            lines[3],
            "# stat op=mkdir count=1 bytes=0 p50_us=9 p99_us=9 max_us=9"
        );
    }

    #[test]
    fn gen_us_follows_dur_us_when_reported() {
        let (_d, p) = tmp_path("x.log");
        let mut w = LogWriter::open_append(&p, false).unwrap();
        let rec = OpRecord {
            kind: OpKind::CreateFile,
            path: b"f".to_vec(),
            to: None,
            bytes: 5,
            details: Vec::new(),
        };
        let gen = Some(Duration::from_micros(5));
        w.step(
            1,
            ts(),
            &rec,
            Timing {
                dur: Duration::from_micros(812),
                gen,
            },
            false,
            0.0,
            None,
        )
        .unwrap();
        w.flush().unwrap();
        assert!(fs::read_to_string(&p)
            .unwrap()
            .ends_with(" bytes=5 dur_us=812 gen_us=5\n"));
    }

    #[test]
    fn stats_total_generation_time_per_kind() {
        let mut s = Stats::default();
        let us = Duration::from_micros;
        s.record(OpKind::CreateFile, 1, us(9), Some(us(2)));
        s.record(OpKind::CreateFile, 1, us(9), Some(us(3)));
        s.record(OpKind::Mkdir, 0, us(1), None);
        let sum = s.summary();
        assert_eq!(sum[0].kind, OpKind::CreateFile);
        assert_eq!(sum[0].gen_total_us, Some(5));
        assert_eq!(sum[1].gen_total_us, None);
        let (_d, p) = tmp_path("x.log");
        let mut w = LogWriter::open_append(&p, false).unwrap();
        let f = Footer {
            steps_done: 3,
            outcome: "ok".into(),
            elapsed: Duration::from_millis(1),
            skipped: 0,
        };
        w.footer(&f, &sum).unwrap();
        let text = fs::read_to_string(&p).unwrap();
        assert!(text.contains(
            "# stat op=create_file count=2 bytes=2 p50_us=9 p99_us=9 max_us=9 gen_total_us=5\n"
        ));
        assert!(text.contains("# stat op=mkdir count=1 bytes=0 p50_us=1 p99_us=1 max_us=1\n"));
    }

    #[test]
    fn stats_percentiles() {
        let mut s = Stats::default();
        for d in [5u64, 1, 3, 2, 4] {
            s.record(OpKind::Mkdir, 1, Duration::from_micros(d), None);
        }
        let k = &s.summary()[0];
        assert_eq!(
            (k.count, k.bytes, k.p50_us, k.p99_us, k.max_us),
            (5, 5, 3, 5, 5)
        );
    }

    #[test]
    fn summary_in_all_order_and_only_seen() {
        let mut s = Stats::default();
        s.record(OpKind::Rename, 0, Duration::from_micros(1), None);
        s.record(OpKind::CreateFile, 0, Duration::from_micros(1), None);
        let kinds: Vec<_> = s.summary().iter().map(|k| k.kind).collect();
        assert_eq!(kinds, vec![OpKind::CreateFile, OpKind::Rename]);
    }

    #[test]
    fn step_line_round_trips_awkward_names() {
        let (_d, p) = tmp_path("x.log");
        let mut w = LogWriter::open_append(&p, false).unwrap();
        let rec = OpRecord {
            kind: OpKind::Rename,
            path: b"a\tb\xff\n".to_vec(),
            to: Some(b"c d".to_vec()),
            bytes: 9,
            details: vec![("size", "12".into()), ("note", "has \"space\"".into())],
        };
        let post = Post {
            path: None,
            to: Some(Some(PostStat {
                kind: 'f',
                size: 3,
                mode: 0o644,
                mtime_ns: -5,
            })),
        };
        let timing = Timing {
            dur: Duration::from_micros(1),
            gen: None,
        };
        w.step(4, ts(), &rec, timing, false, 0.5, Some(&post))
            .unwrap();
        w.flush().unwrap();
        let text = fs::read_to_string(&p).unwrap();
        let l = parse_step_line(text.trim_end_matches('\n')).unwrap();
        assert_eq!(l.step, 4);
        assert_eq!(l.op, OpKind::Rename);
        assert_eq!(l.path, b"a\tb\xff\n");
        assert_eq!(l.to.as_deref(), Some(&b"c d"[..]));
        assert_eq!(l.bytes, 9);
        assert_eq!(l.details["size"], "12");
        assert_eq!(l.details["note"], "has \"space\"");
        assert_eq!(l.details.len(), 2);
        assert_eq!(l.post, Some(None));
        assert_eq!(l.post_to, post.to);
        assert!(parse_step_line("# run seed=1").is_none());
        assert!(parse_step_line("step=1 ts=x op=mkdir path=\"a\" error=\"boom\"").is_none());
    }
}

//! The `-vv` session summary: where one session's time and bytes went.
//!
//! ```text
//! session 1/2  push  ./photos -> nas:/backup  wall 3:12  direct, 1 reconnect
//!   busy      walk 21.0s  hash 9.3s ×4.0  read 1:02  send 1:48  delete 1.3s
//!   waiting   peer 44.0s  index 0.7s ×3.0
//!   transfer  1,882 files  3.41G literal  12.00G matched  17.77M/s
//!   hashing   2,107 files  15.30G  412.00M/s
//!   disk      read 15.40G  write 0  fsync 0.0s
//!   network   sent 3.52G  recv 41.00M  rtt 12ms (max 40ms)  lost 0.02%
//!             udp here peak 31%  udp server peak 100%, 1,204 dropped
//!   process   cpu 1:12 user, 0:31 sys  peak rss 312.00M  peak fds 214
//! ```

use std::time::Duration;

use super::state::UdpSide;
use super::{commas, human};
use irsync_engine::session::reconnect::ConnState;
use irsync_engine::session::SessionSummary;
use irsync_engine::telemetry::meter::{Activity, Counter, Usage};
use irsync_engine::telemetry::timing::{ms, short_dur};

/// Like [`short_dur`] but `m:ss` below a minute too (CPU time).
fn cpu_dur(d: Duration) -> String {
    if d.as_secs() < 60 {
        format!("0:{:02}", d.as_secs())
    } else {
        short_dur(d)
    }
}

/// `label` and the wall time `a` was in progress, then `×N`, the average
/// number of tasks doing it at once, when that is 1.5 or more.
fn timed(label: &str, u: &Usage, a: Activity) -> String {
    let (busy, active) = (u.busy(a), u.active(a));
    if active.is_zero() {
        return format!("{label} {}", short_dur(busy));
    }
    let tasks = busy.as_secs_f64() / active.as_secs_f64();
    if tasks >= 1.5 {
        format!("{label} {} ×{tasks:.1}", short_dur(active))
    } else {
        format!("{label} {}", short_dur(active))
    }
}

/// `label` in a 10-column field, then `items` joined by two spaces,
/// wrapped to `width` with continuation lines under the first item. An item
/// longer than a line is cut with `…`.
fn rows(label: &str, items: &[String], width: usize, out: &mut Vec<String>) {
    let indent = if label.is_empty() { 2 } else { 12 };
    let first = if label.is_empty() {
        String::new()
    } else {
        format!("  {label:<10}")
    };
    let room = width.saturating_sub(indent).max(1);
    let mut base = first.chars().count();
    let mut line = first;
    let mut used = 0;
    for item in items {
        let item: String = if item.chars().count() > room {
            item.chars().take(room - 1).chain(Some('…')).collect()
        } else {
            item.clone()
        };
        let n = item.chars().count();
        // `-> to` sits one space after its `from`.
        let sep = if item.starts_with("-> ") { " " } else { "  " };
        let gap = sep.chars().count();
        if used > 0 && base + used + gap + n > width {
            out.push(std::mem::replace(&mut line, " ".repeat(indent)));
            base = indent;
            used = 0;
        }
        if used > 0 {
            line.push_str(sep);
            used += gap;
        }
        line.push_str(&item);
        used += n;
    }
    out.push(line);
}

/// One side's UDP receive buffer over the session: `udp server peak 100%,
/// 1,204 dropped`.
fn udp_item(name: &str, side: &UdpSide) -> String {
    let mut text = format!("udp {name} peak {}%", side.used.peak);
    if let Some(n) = side.used.dropped {
        text.push_str(&format!(", {} dropped", commas(n)));
    }
    text
}

/// The summary block, every line at most `width` characters. `udp`: the
/// UDP receive buffers of this machine and the server, where known.
pub fn render(s: &SessionSummary, udp: [Option<UdpSide>; 2], width: usize) -> Vec<String> {
    let u = &s.usage;
    let mut out = Vec::new();

    let mut conn = match s.conn {
        Some(ConnState::Direct) => "direct".to_string(),
        Some(ConnState::Relay) => "relay".to_string(),
        _ => String::new(),
    };
    if let Some(kx) = &s.key_exchange {
        conn = if conn.is_empty() {
            kx.clone()
        } else {
            format!("{conn}, {kx}")
        };
    }
    if s.reconnects > 0 {
        let n = s.reconnects;
        let plural = if n == 1 { "" } else { "s" };
        let r = format!("{n} reconnect{plural}");
        conn = if conn.is_empty() {
            r
        } else {
            format!("{conn}, {r}")
        };
    }
    let mut head = vec![
        format!("session {}/{}", s.index + 1, s.of),
        s.verb.to_string(),
        s.from.clone(),
        format!("-> {}", s.to),
        format!("wall {}", short_dur(u.wall)),
    ];
    if !conn.is_empty() {
        head.push(conn);
    }
    rows("", &head, width, &mut out);
    let busy: Vec<String> = Activity::ALL
        .iter()
        .filter(|a| **a != Activity::IndexWait && !u.busy(**a).is_zero())
        .map(|a| timed(a.label(), u, *a))
        .collect();
    if !busy.is_empty() {
        rows("busy", &busy, width, &mut out);
    }
    let mut waiting = Vec::new();
    if !u.peer_wait.is_zero() {
        waiting.push(format!("peer {}", short_dur(u.peer_wait)));
    }
    if !u.busy(Activity::IndexWait).is_zero() {
        waiting.push(timed("index", u, Activity::IndexWait));
    }
    if !waiting.is_empty() {
        rows("waiting", &waiting, width, &mut out);
    }

    let (literal, matched) = (
        u.count(Counter::BytesLiteral),
        u.count(Counter::BytesMatched),
    );
    if s.files_transferred > 0 || literal > 0 || matched > 0 {
        let rate = literal as f64 / u.wall.as_secs_f64().max(0.001);
        rows(
            "transfer",
            &[
                format!("{} files", commas(s.files_transferred)),
                format!("{} literal", human(literal)),
                format!("{} matched", human(matched)),
                format!("{}/s", human(rate as u64)),
            ],
            width,
            &mut out,
        );
    }

    let hashed = u.count(Counter::BytesHashed);
    if s.files_hashed > 0 || hashed > 0 {
        // A receiver checks chunks as they arrive, not whole files.
        let mut items = vec![human(hashed)];
        if s.files_hashed > 0 {
            items.insert(0, format!("{} files", commas(s.files_hashed)));
        }
        let busy = u.busy(Activity::Hash).as_secs_f64();
        if busy > 0.0 {
            items.push(format!("{}/s", human((hashed as f64 / busy) as u64)));
        }
        rows("hashing", &items, width, &mut out);
    }

    let (read, write, fsync) = (
        u.count(Counter::DiskRead),
        u.count(Counter::DiskWrite),
        u.count(Counter::FsyncNanos),
    );
    if read > 0 || write > 0 || fsync > 0 {
        rows(
            "disk",
            &[
                format!("read {}", human(read)),
                format!("write {}", human(write)),
                format!("fsync {}", short_dur(Duration::from_nanos(fsync))),
            ],
            width,
            &mut out,
        );
    }

    let n = &u.net;
    if !n.rtt_avg.is_zero() {
        let lost = if n.sent_packets > 0 {
            n.lost_packets as f64 * 100.0 / n.sent_packets as f64
        } else {
            0.0
        };
        let mut items = vec![
            format!("sent {}", human(s.wire_sent)),
            format!("recv {}", human(s.wire_received)),
            format!("rtt {} (max {})", ms(n.rtt_avg), ms(n.rtt_max)),
            format!("lost {lost:.2}%"),
        ];
        for (name, side) in ["here", "server"].into_iter().zip(&udp) {
            items.extend(side.as_ref().map(|u| udp_item(name, u)));
        }
        rows("network", &items, width, &mut out);
    }

    let p = &u.process;
    if !p.cpu_user.is_zero() || !p.cpu_sys.is_zero() || p.peak_rss > 0 || p.peak_fds > 0 {
        rows(
            "process",
            &[
                format!(
                    "cpu {} user, {} sys",
                    cpu_dur(p.cpu_user),
                    cpu_dur(p.cpu_sys)
                ),
                format!("peak rss {}", human(p.peak_rss)),
                format!("peak fds {}", commas(p.peak_fds)),
            ],
            width,
            &mut out,
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const NO_UDP: [Option<UdpSide>; 2] = [None; 2];

    fn secs(s: f64) -> Duration {
        Duration::from_secs_f64(s)
    }

    fn fixture() -> SessionSummary {
        let mut u = Usage {
            wall: secs(192.0),
            peer_wait: secs(44.0),
            ..Usage::default()
        };
        for (a, t) in [
            (Activity::Walk, 21.0),
            (Activity::Hash, 37.1),
            (Activity::Read, 62.0),
            (Activity::Send, 108.0),
            (Activity::Delete, 1.3),
        ] {
            u.busy[a as usize] = secs(t);
            u.active[a as usize] = secs(t);
        }
        // Four hashers at once; three tasks waiting on the index.
        u.active[Activity::Hash as usize] = secs(37.1 / 4.0);
        u.busy[Activity::IndexWait as usize] = secs(2.1);
        u.active[Activity::IndexWait as usize] = secs(0.7);
        let gib = 1u64 << 30;
        let mib = 1u64 << 20;
        for (c, v) in [
            (Counter::BytesLiteral, 3 * gib + gib * 41 / 100),
            (Counter::BytesMatched, 12 * gib),
            (Counter::BytesHashed, 15 * gib + gib * 30 / 100),
            (Counter::DiskRead, 15 * gib + gib * 40 / 100),
        ] {
            u.counters[c as usize] = v;
        }
        u.net.rtt_avg = Duration::from_millis(12);
        u.net.rtt_max = Duration::from_millis(40);
        u.net.sent_packets = 10_000;
        u.net.lost_packets = 2;
        u.process.cpu_user = secs(72.0);
        u.process.cpu_sys = secs(31.0);
        u.process.peak_rss = 312 * mib;
        u.process.peak_fds = 214;
        SessionSummary {
            index: 0,
            of: 2,
            verb: "push",
            from: "./photos".into(),
            to: "nas:/backup".into(),
            reconnects: 1,
            conn: Some(ConnState::Direct),
            key_exchange: None,
            usage: u,
            files_transferred: 1882,
            files_hashed: 2107,
            bytes_sent: 3 * gib + gib * 52 / 100,
            bytes_received: 41 * mib,
            wire_sent: 3 * gib + gib * 52 / 100,
            wire_received: 41 * mib,
            failed: false,
        }
    }

    #[test]
    fn renders_the_documented_layout() {
        let mut s = fixture();
        // The documented rates: literal over wall, hashed over hash busy.
        s.usage.wall = secs(192.0);
        let got = render(&s, NO_UDP, 80);
        // Worked out by hand, not with the code's formula: 3.41 GiB over
        // 192 s, and 15.30 GiB hashed over 37.1 s of hash busy time.
        let want = vec![
            "session 1/2  push  ./photos -> nas:/backup  wall 3:12  direct, 1 reconnect"
                .to_string(),
            "  busy      walk 21.0s  hash 9.3s ×4.0  read 1:02  send 1:48  delete 1.3s".to_string(),
            "  waiting   peer 44.0s  index 0.7s ×3.0".to_string(),
            "  transfer  1,882 files  3.41G literal  12.00G matched  18.19M/s".to_string(),
            "  hashing   2,107 files  15.30G  422.30M/s".to_string(),
            "  disk      read 15.40G  write 0  fsync 0.0s".to_string(),
            "  network   sent 3.52G  recv 41.00M  rtt 12ms (max 40ms)  lost 0.02%".to_string(),
            "  process   cpu 1:12 user, 0:31 sys  peak rss 312.00M  peak fds 214".to_string(),
        ];
        assert_eq!(got, want);
    }

    #[test]
    fn the_key_exchange_follows_the_path() {
        let mut s = fixture();
        s.reconnects = 0;
        s.key_exchange = Some("X25519MLKEM768".into());
        assert_eq!(
            render(&s, NO_UDP, 80)[0],
            "session 1/2  push  ./photos -> nas:/backup  wall 3:12  direct, X25519MLKEM768"
        );
        s.conn = None;
        assert!(render(&s, NO_UDP, 80)[0].ends_with("wall 3:12  X25519MLKEM768"));
    }

    #[test]
    fn concurrency_shows_from_one_and_a_half_tasks() {
        let mut u = Usage::default();
        u.busy[Activity::Place as usize] = secs(269.0);
        u.active[Activity::Place as usize] = secs(18.2);
        u.busy[Activity::Write as usize] = secs(1.4);
        u.active[Activity::Write as usize] = secs(1.0);
        assert_eq!(timed("place", &u, Activity::Place), "place 18.2s ×14.8");
        assert_eq!(timed("write", &u, Activity::Write), "write 1.0s");
        // No wall time recorded (a meter that never ran its clocks): busy alone.
        u.active[Activity::Write as usize] = Duration::ZERO;
        assert_eq!(timed("write", &u, Activity::Write), "write 1.4s");
    }

    #[test]
    fn receiver_hashing_has_no_file_count() {
        let mut s = fixture();
        s.files_hashed = 0;
        let got = render(&s, NO_UDP, 80);
        let hrate = human((s.usage.count(Counter::BytesHashed) as f64 / 37.1) as u64);
        assert!(
            got.contains(&format!("  hashing   15.30G  {hrate}/s")),
            "{got:#?}"
        );
    }

    #[test]
    fn the_network_line_tells_the_udp_peaks_and_drops() {
        use crate::cli::progress::state::Live;
        use irsync_engine::net::udp_watch::UdpUse;
        use irsync_engine::options::DeleteMode;
        use irsync_engine::session::{Event, Party};
        let now = std::time::Instant::now();
        let mut live = Live::new(Party::Local, DeleteMode::Off, now);
        for (party, peak, dropped) in [(Party::Local, 31, None), (Party::Peer, 100, Some(1204))] {
            let used = UdpUse {
                size: 7 << 20,
                percent: 0,
                peak,
                dropped,
            };
            live.apply(&Event::UdpBuffers { party, used }, now);
        }
        let got = render(&fixture(), [live.udp_local, live.udp_peer], 80);
        let at = got.iter().position(|l| l.starts_with("  network")).unwrap();
        assert_eq!(
            got[at..at + 2],
            [
                "  network   sent 3.52G  recv 41.00M  rtt 12ms (max 40ms)  lost 0.02%",
                "            udp here peak 31%  udp server peak 100%, 1,204 dropped",
            ]
        );
    }

    #[test]
    fn lines_fit_width() {
        let mut s = fixture();
        s.from = "/very/long/source/directory/name/that/goes/on".into();
        s.to = "a-host-with-a-long-name:/an/equally/long/destination/path".into();
        s.reconnects = 12;
        let u = &mut s.usage;
        u.wall = Duration::from_secs(90_000);
        for a in Activity::ALL {
            u.busy[a as usize] = Duration::from_secs(80_000);
            u.active[a as usize] = Duration::from_secs(20_000);
        }
        u.peer_wait = Duration::from_secs(80_000);
        for c in Counter::ALL {
            u.counters[c as usize] = u64::MAX / 3;
        }
        u.process.cpu_user = Duration::from_secs(900_000);
        u.process.cpu_sys = Duration::from_secs(900_000);
        u.process.peak_rss = u64::MAX;
        u.process.peak_fds = u64::MAX;
        s.files_transferred = u64::MAX;
        s.files_hashed = u64::MAX;
        s.bytes_sent = u64::MAX;
        s.bytes_received = u64::MAX;
        s.wire_sent = u64::MAX;
        s.wire_received = u64::MAX;
        for width in [60, 80] {
            for l in render(&s, NO_UDP, width) {
                assert!(l.chars().count() <= width, "{width}: {l:?}");
            }
        }
        // Wrapping keeps every activity.
        assert!(render(&s, NO_UDP, 60)
            .join("\n")
            .contains("delete 5:33:20 ×4.0"));
    }
}

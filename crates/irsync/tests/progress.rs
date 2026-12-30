//! The reporter renders synthetic session events to a buffer; `plan::itemize`
//! produces rsync's 11-character codes.

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use irsync_cli::cli::progress::{escape_path, human, Reporter};
use irsync_engine::fs::paths::RelPath;
use irsync_engine::options::Preserve;
use irsync_engine::plan::{itemize, Decision, PathView};
use irsync_engine::platform::Platform;
use irsync_engine::scan::ListStats;
use irsync_engine::session::family::Families;
use irsync_engine::session::reconnect::ConnState;
use irsync_engine::session::{Event, Outcome, Party};
use irsync_proto::v1::{file_entry::Kind, FileEntry};

#[derive(Clone, Default)]
struct Buf(Arc<Mutex<Vec<u8>>>);

impl Write for Buf {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Buf {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

fn arch() -> Preserve {
    Preserve {
        perms: true,
        times: true,
        owner: true,
        group: true,
        ..Preserve::default()
    }
}

/// Session `index` of `of`: source `src0`, `src1`… to `nas:/backup`.
fn session_start(index: usize, of: usize) -> Event {
    Event::SessionStart {
        index,
        of,
        from: format!("src{index}"),
        to: "nas:/backup".into(),
    }
}

fn rp(s: &str) -> RelPath {
    RelPath::new(s.as_bytes()).unwrap()
}

fn reporter(buf: &Buf, tty: bool, v: u8, stats: bool, itemize: bool) -> Reporter {
    Reporter::new(Box::new(buf.clone()), tty, v, stats, itemize, false)
}

async fn feed(r: Reporter, events: Vec<Event>) -> Reporter {
    let (tx, rx) = tokio::sync::broadcast::channel(64);
    for e in events {
        tx.send(e).unwrap();
    }
    drop(tx);
    r.run(rx, None).await
}

fn entry(kind: Kind, size: u64, mtime: i64, mode: u32) -> FileEntry {
    FileEntry {
        path: b"x".to_vec(),
        kind: kind as i32,
        size,
        mtime_sec: mtime,
        mode,
        ..Default::default()
    }
}

fn view(kind: Kind, size: u64, mtime: i64) -> PathView {
    PathView {
        entry: entry(kind, size, mtime, 0o644),
        digest: None,
    }
}

/// `-n -v` lists a symlink it would make as rsync does, `link -> target`
/// (#706); `-i` shows its itemize line instead, and without `-v` nothing.
#[tokio::test]
async fn dry_run_verbose_lists_links() {
    let events = || {
        vec![
            Event::WouldTransfer(rp("top.txt")),
            Event::Itemized(rp("d/link"), "cL+++++++++".into()),
            Event::WouldLink(rp("d/link"), b"../top.txt".to_vec()),
        ]
    };
    for (v, itemize, want) in [
        (1, false, "top.txt\nd/link -> ../top.txt\n"),
        (1, true, "cL+++++++++ d/link\n"),
        (0, false, ""),
    ] {
        let buf = Buf::default();
        feed(reporter(&buf, false, v, false, itemize), events()).await;
        assert_eq!(buf.text(), want, "-v {v}, -i {itemize}");
    }
}

/// `-v` lists a symlink it made as rsync does, `link -> target` (#715);
/// `-i` shows its itemize line instead, and without `-v` nothing.
#[tokio::test]
async fn verbose_lists_links() {
    let events = || {
        vec![
            Event::FileDone(rp("top.txt"), 3),
            Event::Itemized(rp("d/link"), "cL+++++++++".into()),
            Event::Linked(rp("d/link"), b"../top.txt".to_vec()),
        ]
    };
    for (v, itemize, want) in [
        (1, false, "top.txt\nd/link -> ../top.txt\n"),
        (1, true, "cL+++++++++ d/link\n"),
        (0, false, ""),
    ] {
        let buf = Buf::default();
        feed(reporter(&buf, false, v, false, itemize), events()).await;
        assert_eq!(buf.text(), want, "-v {v}, -i {itemize}");
    }
}

/// `-v` lists a directory the receiver creates or whose attributes it
/// changes, as rsync does, with a slash; the root is `./` (#440). `-i`
/// shows its itemize line instead, a directory with a slash too (#1306),
/// and without `-v` nothing.
#[tokio::test]
async fn verbose_lists_directories() {
    let events = || {
        vec![
            Event::Itemized(RelPath::root(), ".d..t......".into()),
            Event::Itemized(rp("a"), "cd+++++++++".into()),
            Event::FileDone(rp("a/one"), 3),
        ]
    };
    for (v, itemize, want) in [
        (1, false, "./\na/\na/one\n"),
        (1, true, ".d..t...... ./\ncd+++++++++ a/\n"),
        (0, false, ""),
    ] {
        let buf = Buf::default();
        feed(reporter(&buf, false, v, false, itemize), events()).await;
        assert_eq!(buf.text(), want, "-v {v}, -i {itemize}");
    }
}

#[tokio::test]
async fn verbose_lists_each_file() {
    let buf = Buf::default();
    let r = reporter(&buf, false, 1, false, false);
    feed(
        r,
        vec![
            Event::FileStart(rp("a/one"), 10),
            Event::Bytes(10),
            Event::FileDone(rp("a/one"), 10),
            Event::FileDone(rp("two"), 0),
            Event::Deleted(rp("gone")),
        ],
    )
    .await;
    assert_eq!(buf.text(), "a/one\ntwo\ndeleting gone\n");
}

#[tokio::test]
async fn quiet_default_prints_no_file_lines_and_no_progress_off_tty() {
    let buf = Buf::default();
    let r = reporter(&buf, false, 0, false, false);
    feed(r, vec![Event::Bytes(5), Event::FileDone(rp("a"), 5)]).await;
    assert_eq!(buf.text(), "");
}

#[tokio::test]
async fn non_utf8_paths_are_escaped_not_fatal() {
    let buf = Buf::default();
    let r = reporter(&buf, false, 1, false, false);
    let p = RelPath::new(b"d/\xff\xfe\nx").unwrap();
    feed(r, vec![Event::FileDone(p, 1)]).await;
    assert_eq!(buf.text(), "d/\\377\\376\\012x\n");
    assert_eq!(escape_path(b"a\\b"), "a\\134b");
    assert_eq!(escape_path("héllo".as_bytes()), "héllo");
}

#[tokio::test]
async fn itemize_new_file_code_is_gt_f_plus() {
    let buf = Buf::default();
    let r = reporter(&buf, false, 0, false, true);
    let code = itemize(
        &Decision::Whole,
        Some(&view(Kind::Regular, 3, 1)),
        None,
        '>',
        &arch(),
        Families::both(Platform::CURRENT),
    );
    assert_eq!(code, ">f+++++++++");
    feed(
        r,
        vec![
            Event::Itemized(rp("new.txt"), code),
            Event::FileDone(rp("new.txt"), 3),
        ],
    )
    .await;
    assert_eq!(buf.text(), ">f+++++++++ new.txt\n");
}

#[tokio::test]
async fn itemize_mtime_size_change_code() {
    let src = view(Kind::Regular, 20, 200);
    let dst = view(Kind::Regular, 10, 100);
    let code = itemize(
        &Decision::Delta,
        Some(&src),
        Some(&dst),
        '>',
        &arch(),
        Families::both(Platform::CURRENT),
    );
    assert_eq!(code, ">f.st......");
    let buf = Buf::default();
    let r = reporter(&buf, false, 0, false, true);
    feed(r, vec![Event::Itemized(rp("f"), code)]).await;
    assert_eq!(buf.text(), ">f.st...... f\n");
}

#[test]
fn itemize_codes_for_other_kinds() {
    let d = view(Kind::Directory, 0, 1);
    assert_eq!(
        itemize(
            &Decision::Mkdir,
            Some(&d),
            None,
            '>',
            &arch(),
            Families::both(Platform::CURRENT)
        ),
        "cd+++++++++"
    );
    let l = view(Kind::Symlink, 0, 1);
    assert_eq!(
        itemize(
            &Decision::Symlink,
            Some(&l),
            None,
            '>',
            &arch(),
            Families::both(Platform::CURRENT)
        ),
        "cL+++++++++"
    );
    let h = view(Kind::Hardlink, 0, 1);
    let hl = Decision::Hardlink { target: rp("t") };
    assert_eq!(
        itemize(
            &hl,
            Some(&h),
            None,
            '>',
            &arch(),
            Families::both(Platform::CURRENT)
        ),
        "hf+++++++++"
    );
    assert_eq!(
        itemize(
            &Decision::Delete,
            None,
            None,
            '>',
            &arch(),
            Families::both(Platform::CURRENT)
        ),
        "*deleting  "
    );
    // Push: `<`; checksum-only difference: `c`.
    let a = view(Kind::Regular, 5, 1);
    let b = view(Kind::Regular, 5, 1);
    assert_eq!(
        itemize(
            &Decision::Delta,
            Some(&a),
            Some(&b),
            '<',
            &arch(),
            Families::both(Platform::CURRENT)
        ),
        "<fc........"
    );
}

/// Permissions: `p`. Unix only: a receiver on Windows sets no modes, so a
/// mode is never a difference there.
#[test]
#[cfg(unix)]
fn itemize_code_for_a_mode_change() {
    let a = view(Kind::Regular, 5, 1);
    let mut b = view(Kind::Regular, 5, 1);
    b.entry.mode = 0o600;
    assert_eq!(
        itemize(
            &Decision::MetaOnly,
            Some(&a),
            Some(&b),
            '>',
            &arch(),
            Families::both(Platform::CURRENT)
        ),
        ".f...p....."
    );
}

#[tokio::test]
async fn stats_block_has_rsync_headings() {
    let buf = Buf::default();
    let mut r = reporter(&buf, false, 0, true, false);
    let out = Outcome {
        files_transferred: 2,
        bytes_transferred: 1500,
        transferred_size: 4000,
        created: 3,
        bytes_sent: 1234567,
        bytes_received: 89,
        listed: ListStats {
            reg: 5,
            dir: 2,
            link: 1,
            special: 0,
            total_size: 10_000,
            foreign_links: 0,
        },
        ..Outcome::default()
    };
    r.finish(&out, Duration::from_secs(2));
    let t = buf.text();
    for h in [
        "Number of files: 8 (reg: 5, dir: 2, link: 1, special: 0)",
        "Number of created files: 3",
        "Number of deleted files: 0",
        "Number of regular files transferred: 2",
        "Total file size: 10,000 bytes",
        "Total transferred file size: 4,000 bytes",
        "Literal data: 1,500 bytes",
        "Matched data: 2,500 bytes",
        "File list size: 0",
        "Total bytes sent: 1,234,567",
        "Total bytes received: 89",
        "sent 1,234,567 bytes  received 89 bytes",
        "total size is 10,000  speedup is ",
    ] {
        assert!(t.contains(h), "missing {h:?} in:\n{t}");
    }
}

#[tokio::test]
async fn lagging_reporter_survives() {
    let (tx, rx) = tokio::sync::broadcast::channel(2);
    for i in 0..50u64 {
        let _ = tx.send(Event::Bytes(i));
    }
    drop(tx);
    let buf = Buf::default();
    reporter(&buf, false, 1, false, false).run(rx, None).await;
}

#[test]
fn itemize_letters_only_for_preserved_attributes() {
    let mut src = view(Kind::Regular, 5, 200);
    let mut dst = view(Kind::Regular, 5, 100);
    src.entry.uid = 1;
    dst.entry.uid = 2;
    // uid differs but -o is off: no `o`; mtime differs and -t is on: `t`.
    let p = Preserve {
        times: true,
        ..Preserve::default()
    };
    assert_eq!(
        itemize(
            &Decision::MetaOnly,
            Some(&src),
            Some(&dst),
            '>',
            &p,
            Families::both(Platform::CURRENT)
        ),
        ".f..t......"
    );
    let none = Preserve::default();
    assert_eq!(
        itemize(
            &Decision::MetaOnly,
            Some(&src),
            Some(&dst),
            '>',
            &none,
            Families::both(Platform::CURRENT)
        ),
        ".f........."
    );
    let o = Preserve {
        owner: true,
        ..Preserve::default()
    };
    assert_eq!(
        itemize(
            &Decision::MetaOnly,
            Some(&src),
            Some(&dst),
            '>',
            &o,
            Families::both(Platform::CURRENT)
        ),
        ".f....o...."
    );
}

#[test]
fn deleting_code_is_eleven_chars_and_lines_match() {
    assert_eq!(irsync_engine::plan::DELETING.len(), 11);
    let buf = Buf::default();
    let mut r = reporter(&buf, false, 0, false, true);
    r.handle(Event::Itemized(
        rp("x"),
        irsync_engine::plan::DELETING.into(),
    ));
    r.handle(Event::WouldDelete(rp("y")));
    assert_eq!(buf.text(), "*deleting   x\n*deleting   y\n");
}

#[test]
fn root_item_prints_dot_slash() {
    let buf = Buf::default();
    let mut r = reporter(&buf, false, 0, false, true);
    r.handle(Event::Itemized(RelPath::root(), ".d..t......".into()));
    assert_eq!(buf.text(), ".d..t...... ./\n");
}

#[tokio::test]
async fn reporter_task_terminates_when_bus_dropped() {
    let bus = irsync_engine::session::EventBus::default();
    let buf = Buf::default();
    let task = tokio::spawn(reporter(&buf, true, 1, false, false).run(bus.subscribe(), None));
    let clone = bus.clone();
    clone.emit(Event::Bytes(1));
    drop(clone);
    drop(bus);
    tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("reporter did not stop")
        .unwrap();
}

#[test]
fn frame_shows_connection_state_and_percent() {
    let buf = Buf::default();
    let mut r = reporter(&buf, true, 0, false, false);
    r.handle(Event::Conn(ConnState::Direct));
    r.handle(Event::Total {
        party: Party::Local,
        files: 10,
        bytes: 1000,
    });
    r.handle(Event::FileDone(rp("a"), 500));
    let f = r.frame(std::time::Instant::now());
    assert!(
        f[2].contains(" 50%") && f[2].contains("[direct]") && f[2].contains("500/1000"),
        "{f:?}"
    );
    r.handle(Event::Conn(ConnState::Reconnecting { attempt: 1 }));
    let f = r.frame(std::time::Instant::now());
    assert!(f[2].contains("[reconnecting #1]"), "{f:?}");
    assert_eq!(human(456 * 1024 + 800), "456.78K");
    assert_eq!(human(12), "12");
}

#[tokio::test]
async fn tty_reporter_draws_a_block_and_clears_it_before_the_trailer() {
    let buf = Buf::default();
    let mut r = feed(
        reporter(&buf, true, 1, false, false),
        vec![
            Event::FileStart(rp("a"), 10),
            Event::FileBytes(rp("a"), 10),
            Event::FileDone(rp("a"), 10),
        ],
    )
    .await;
    r.finish(&Outcome::default(), Duration::from_secs(1));
    let t = buf.text();
    assert!(t.contains("transfer"), "block drawn: {t:?}");
    assert!(t.contains("\x1b["), "cursor movement used: {t:?}");
    let trailer = t.rfind("sent ").expect("trailer");
    assert!(
        !t[trailer..].contains("transfer"),
        "block gone before the trailer: {t:?}"
    );
    assert!(t.contains("a\n"), "-v line printed above: {t:?}");
}

#[tokio::test]
async fn plain_reporter_output_is_unchanged_with_new_events() {
    let buf = Buf::default();
    feed(
        reporter(&buf, false, 1, false, false),
        vec![
            Event::FileHashing(rp("a"), 10),
            Event::FileHashed(rp("a")),
            Event::FileStart(rp("a"), 10),
            Event::FileMatched(rp("a"), 5),
            Event::FileBytes(rp("a"), 5),
            Event::FileSent(rp("a")),
            Event::Skipped(rp("s"), 1),
            Event::PeerSkipped(3),
            Event::Scanned {
                party: Party::Peer,
                entries: 1,
                bytes: 1,
                at: None,
            },
            Event::Delete {
                party: Party::Local,
                done: 0,
                total: Some(1),
            },
            session_start(0, 1),
            Event::Failed(rp("b"), "boom".into()),
            Event::FileDone(rp("a"), 10),
        ],
    )
    .await;
    assert_eq!(buf.text(), "a\n");
}

#[test]
fn log_lines_are_written_through_suspend_not_into_the_block() {
    use irsync_cli::cli::progress::screen::{LogWriter, Screen, WriterTerm};
    use tracing_subscriber::fmt::MakeWriter;
    let buf = Buf::default();
    let mut screen = Screen::tty(
        Box::new(WriterTerm::new(Box::new(buf.clone()), || (24, 80))),
        || irsync_cli::cli::progress::render::Geometry::fixed(80, 24),
    );
    screen.set_block(&["─".repeat(80), "transfer  x".into()]);
    let w = LogWriter::new();
    w.attach(screen.multi());
    {
        let mut line = w.make_writer();
        line.write_all(b"irsync: warn: something\n").unwrap();
    }
    // The block is still the last thing drawn, and the writer did not panic
    // with the block up. (The log line itself went to the real stderr.)
    screen.set_block(&["─".repeat(80), "transfer  y".into()]);
    assert!(buf.text().contains("transfer  y"));
}

#[tokio::test]
async fn a_second_session_leaves_the_first_ones_done_lines_in_the_scrollback() {
    let buf = Buf::default();
    let mut r = feed(
        reporter(&buf, true, 0, false, false),
        vec![
            session_start(0, 2),
            Event::Total {
                party: Party::Local,
                files: 1,
                bytes: 5,
            },
            Event::FileStart(rp("a"), 5),
            Event::FileBytes(rp("a"), 5),
            Event::FileDone(rp("a"), 5),
            session_start(1, 2),
            Event::FileStart(rp("b"), 7),
        ],
    )
    .await;
    let f = r.frame(std::time::Instant::now());
    assert_eq!(r.live().xfr, 0, "second session starts fresh");
    assert!(f.iter().any(|l| l.contains("b")), "{f:?}");
    let t = buf.text();
    let first_done = t
        .find("transfer  done")
        .expect("first session's done line printed");
    assert!(t[first_done..].contains("1 files"), "{t:?}");
    // Its heading says which source the lines are for.
    let heading = t
        .find("session 1/2  src0 -> nas:/backup")
        .expect("first session's heading printed");
    assert!(heading < first_done, "{t:?}");
    assert!(
        f[1].starts_with("session 2/2  src1 -> nas:/backup"),
        "{f:?}"
    );
    r.finish(&Outcome::default(), Duration::from_secs(1));
}

#[tokio::test]
async fn the_last_of_several_sessions_leaves_its_done_lines_too() {
    let buf = Buf::default();
    let mut r = feed(
        reporter(&buf, true, 0, false, false),
        vec![
            session_start(0, 2),
            Event::FileDone(rp("a"), 5),
            session_start(1, 2),
            Event::Total {
                party: Party::Local,
                files: 2,
                bytes: 14,
            },
            Event::Total {
                party: Party::Peer,
                files: 0,
                bytes: 0,
            },
            Event::FileDone(rp("b"), 7),
            Event::FileDone(rp("c"), 7),
        ],
    )
    .await;
    r.clear();
    r.finish(&Outcome::default(), Duration::from_secs(1));
    let t = buf.text();
    // A printed line ends where its text ends; a block line is padded and
    // followed by the sequences that erase it. The elapsed time at the end
    // of the transfer line is left out: it depends on how long the test ran.
    let printed = |phase: &str, text: &str| {
        t.lines().any(|l| {
            let l = l.trim_end_matches('\r');
            l.find(phase).is_some_and(|at| {
                let l = &l[at..];
                l.contains(text) && !l.contains('\x1b') && l == l.trim_end()
            })
        })
    };
    assert!(
        printed("transfer  done", "2 files  avg 0B/s sent  0B/s synced  0:0"),
        "{t:?}"
    );
    assert!(printed("list      done", "2 entries  14"), "{t:?}");
    assert!(printed("session 2/2", "src1 -> nas:/backup"), "{t:?}");
}

#[test]
fn every_line_of_the_block_reaches_the_terminal_even_if_it_never_changes() {
    use irsync_cli::cli::progress::screen::{Screen, WriterTerm};
    let buf = Buf::default();
    let mut screen = Screen::tty(
        Box::new(WriterTerm::new(Box::new(buf.clone()), || (24, 80))),
        || irsync_cli::cli::progress::render::Geometry::fixed(80, 24),
    );
    // The rule and the `list` line stay the same from frame to frame; only
    // the transfer line moves. All three must be on the terminal.
    let block = |t: &str| vec!["─".repeat(80), "list      done".to_string(), t.to_string()];
    screen.set_block(&block("transfer  1%"));
    screen.set_block(&block("transfer  2%"));
    let t = buf.text();
    let last = t.rfind("transfer  ").expect("transfer line drawn");
    let frame_start = t[..last].rfind('\r').unwrap_or(0);
    let frame = &t[frame_start..];
    assert!(frame.contains(&"─".repeat(80)), "rule drawn: {t:?}");
    assert!(frame.contains("list      done"), "list line drawn: {t:?}");
    screen.clear();
}

/// Whether `t` holds a cursor-up sequence (`\x1b[{n}A`).
fn has_cursor_up(t: &str) -> bool {
    let mut rest = t;
    while let Some(i) = rest.find("\x1b[") {
        rest = &rest[i + 2..];
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 && rest[digits..].starts_with('A') {
            return true;
        }
    }
    false
}

#[tokio::test]
async fn a_line_written_after_clear_survives_finish() {
    let buf = Buf::default();
    let mut r = feed(
        reporter(&buf, true, 0, true, false),
        vec![
            Event::Total {
                party: Party::Local,
                files: 2,
                bytes: 20,
            },
            Event::FileStart(rp("a"), 10),
            Event::FileBytes(rp("a"), 5),
        ],
    )
    .await;
    assert!(buf.text().contains("transfer"), "block drawn");
    r.clear();
    r.clear();
    // What main prints on stderr (the same terminal) between `clear` and
    // `finish`: a per-file error.
    let foreign = "irsync: x: Permission denied (os error 13)\n";
    buf.clone().write_all(foreign.as_bytes()).unwrap();
    r.finish(&Outcome::default(), Duration::from_secs(1));
    let t = buf.text();
    let at = t.rfind(foreign).expect("foreign line intact");
    assert!(
        !has_cursor_up(&t[at..]),
        "nothing after the foreign line moves the cursor up: {:?}",
        &t[at..]
    );
    assert!(t[at..].contains("Number of files"), "--stats printed after");
}

#[test]
fn frame_ends_with_the_error_count_and_the_last_three_errors() {
    let buf = Buf::default();
    let mut r = reporter(&buf, true, 0, false, false);
    r.handle(Event::FileStart(rp("a"), 10));
    let before = r.frame(std::time::Instant::now());
    assert!(
        !before.iter().any(|l| l.starts_with("errors")),
        "no errors line without a failure: {before:?}"
    );
    for i in 1..=4 {
        r.handle(Event::Failed(rp(&format!("bad{i}")), format!("boom {i}")));
    }
    let f = r.frame(std::time::Instant::now());
    let at = f
        .iter()
        .position(|l| l.starts_with("errors    4"))
        .unwrap_or_else(|| panic!("errors line with the count: {f:?}"));
    assert_eq!(f[at + 1].trim(), "bad2: boom 2", "{f:?}");
    assert_eq!(f[at + 2].trim(), "bad3: boom 3", "{f:?}");
    assert_eq!(f[at + 3].trim(), "bad4: boom 4", "{f:?}");
    assert_eq!(f.len(), at + 4, "the errors close the block: {f:?}");
    assert!(!f.iter().any(|l| l.contains("bad1")), "{f:?}");
}

#[test]
fn a_long_error_is_cut_to_the_width_instead_of_wrapping() {
    let buf = Buf::default();
    let mut r = reporter(&buf, true, 0, false, false);
    let path = "share/emacs/30.1/etc/schema/".repeat(4) + "xhtml-csismap.rnc";
    r.handle(Event::Failed(
        rp(&path),
        "receiver: opening partial file: Too many open files (os error 24)".into(),
    ));
    let f = r.frame(std::time::Instant::now());
    let line = f
        .iter()
        .find(|l| l.contains("xhtml-csismap.rnc") || l.contains("…"))
        .unwrap();
    assert!(console::measure_text_width(line) <= 80, "{line:?}");
    assert!(
        line.ends_with("Too many open files (os error 24)"),
        "the message survives: {line:?}"
    );
}

fn summary(index: usize, of: usize) -> Event {
    session_end(index, of, false)
}

fn session_end(index: usize, of: usize, failed: bool) -> Event {
    use irsync_engine::session::SessionSummary;
    Event::SessionEnd(Arc::new(SessionSummary {
        failed,
        index,
        of,
        verb: "push",
        from: format!("src{index}"),
        to: "nas:/backup".into(),
        reconnects: 0,
        conn: Some(ConnState::Direct),
        key_exchange: None,
        usage: Default::default(),
        files_transferred: 0,
        files_hashed: 0,
        bytes_sent: 0,
        bytes_received: 0,
        wire_sent: 0,
        wire_received: 0,
    }))
}

#[tokio::test]
async fn no_summary_without_verbose() {
    let buf = Buf::default();
    let r = reporter(&buf, false, 0, true, false);
    let events = (0..2)
        .flat_map(|i| [session_start(i, 2), summary(i, 2)])
        .collect();
    let mut r = feed(r, events).await;
    let out = Outcome {
        bytes_sent: 10,
        bytes_received: 5,
        ..Outcome::default()
    };
    r.finish(&out, Duration::from_secs(1));
    let t = buf.text();
    assert!(!t.contains("session 1/"), "{t}");
    assert!(t.starts_with("Number of files: 0 (reg: 0"), "{t}");
    assert!(t.contains("sent 10 bytes  received 5 bytes"), "{t}");
}

#[tokio::test]
async fn a_summary_per_session_prints_above_the_trailer_under_vv() {
    let buf = Buf::default();
    let events = (0..3)
        .flat_map(|i| [session_start(i, 3), summary(i, 3)])
        .collect();
    let mut r = feed(reporter(&buf, false, 2, false, false), events).await;
    r.finish(&Outcome::default(), Duration::from_secs(1));
    let t = buf.text();
    let at = |n: &str| t.find(n).unwrap_or_else(|| panic!("no {n:?} in:\n{t}"));
    assert!(at("session 1/3") < at("session 2/3"));
    assert!(at("session 2/3") < at("session 3/3"));
    assert!(at("session 3/3") < at("sent 0 bytes"));
}

#[tokio::test]
async fn v_alone_prints_no_session_summary() {
    let buf = Buf::default();
    let events = vec![session_start(0, 1), summary(0, 1)];
    let mut r = feed(reporter(&buf, false, 1, false, false), events).await;
    r.finish(&Outcome::default(), Duration::from_secs(1));
    let t = buf.text();
    assert!(!t.contains("session 1/"), "{t}");
    assert!(t.contains("sent 0 bytes"), "{t}");
}

#[tokio::test]
async fn without_a_block_a_failed_file_goes_to_stderr_as_it_happens() {
    let (out, err) = (Buf::default(), Buf::default());
    let r = reporter(&out, false, 0, false, false).with_errors(Box::new(err.clone()));
    let mut r = feed(r, vec![Event::Failed(rp("a/b.txt"), "boom".into())]).await;
    assert_eq!(err.text(), "irsync: a/b.txt: boom\n");
    assert_eq!(out.text(), "");
    // Printed once: main does not list it again at the end.
    assert!(r.take_shown(&rp("a/b.txt"), "boom"));
    assert!(!r.take_shown(&rp("a/b.txt"), "boom"));
    assert!(!r.take_shown(&rp("other"), "boom"));
}

#[tokio::test]
async fn with_a_block_a_failed_file_is_not_printed_as_it_happens() {
    let (out, err) = (Buf::default(), Buf::default());
    let r = reporter(&out, true, 0, false, false).with_errors(Box::new(err.clone()));
    let mut r = feed(r, vec![Event::Failed(rp("a/b.txt"), "boom".into())]).await;
    assert_eq!(err.text(), "");
    assert!(!r.take_shown(&rp("a/b.txt"), "boom"));
}

#[tokio::test]
async fn quiet_prints_errors_and_nothing_else() {
    let (out, err) = (Buf::default(), Buf::default());
    let r = reporter(&out, false, 1, true, true)
        .with_quiet(true)
        .with_errors(Box::new(err.clone()));
    let events = vec![
        Event::FileDone(rp("f"), 1),
        Event::Itemized(rp("f"), ">f+++++++++".into()),
        Event::WouldDelete(rp("g")),
        Event::Failed(rp("h"), "boom".into()),
    ];
    let mut r = feed(r, events).await;
    r.finish(&Outcome::default(), Duration::from_secs(1));
    assert_eq!(out.text(), "");
    assert_eq!(err.text(), "irsync: h: boom\n");
}

#[tokio::test]
async fn would_delete_lines_need_v_or_i() {
    for (v, itemize, want) in [
        (0, false, ""),
        (1, false, "would delete g\n"),
        (0, true, "*deleting   g\n"),
    ] {
        let buf = Buf::default();
        feed(
            reporter(&buf, false, v, false, itemize),
            vec![Event::WouldDelete(rp("g"))],
        )
        .await;
        assert_eq!(buf.text(), want, "v={v} i={itemize}");
    }
}

/// A session that ended with an error leaves `transfer  failed`, not the
/// `done` of one that ran to its end; the first of several sessions and
/// the last one alike.
#[tokio::test]
async fn a_failed_session_leaves_failed_not_done() {
    for failed_at in [0, 1] {
        let buf = Buf::default();
        let mut r = feed(
            reporter(&buf, true, 0, false, false),
            vec![
                session_start(0, 2),
                Event::FileStart(rp("a"), 5),
                Event::FileBytes(rp("a"), 5),
                Event::FileDone(rp("a"), 5),
                session_end(0, 2, failed_at == 0),
                session_start(1, 2),
                Event::FileStart(rp("b"), 7),
                Event::FileBytes(rp("b"), 7),
                Event::FileDone(rp("b"), 7),
                session_end(1, 2, failed_at == 1),
            ],
        )
        .await;
        r.clear();
        r.finish(&Outcome::default(), Duration::from_secs(1));
        let t = buf.text();
        let done = t.find("transfer  done").expect("a done line");
        let failed = t
            .find("transfer  failed  5")
            .or(t.find("transfer  failed  7"));
        let failed = failed.unwrap_or_else(|| panic!("no failed line: {t:?}"));
        assert_eq!(t.matches("transfer  failed").count(), 1, "{t:?}");
        assert_eq!(failed < done, failed_at == 0, "{t:?}");
    }
}

/// The delete pass of a failed session did not run: its line is not
/// forced to `done`.
#[tokio::test]
async fn a_failed_session_does_not_show_its_delete_pass_as_done() {
    use irsync_engine::options::DeleteMode;
    let buf = Buf::default();
    let r = reporter(&buf, true, 0, false, false).with_delete_mode(DeleteMode::After);
    let mut r = feed(
        r,
        vec![
            session_start(0, 2),
            Event::FileDone(rp("a"), 5),
            session_end(0, 2, true),
            session_start(1, 2),
            Event::FileDone(rp("b"), 7),
            session_end(1, 2, false),
        ],
    )
    .await;
    r.clear();
    r.finish(&Outcome::default(), Duration::from_secs(1));
    let t = buf.text();
    assert_eq!(t.matches("delete    not run").count(), 1, "{t:?}");
    assert_eq!(t.matches("delete    done").count(), 1, "{t:?}");
}

/// Text from the other side (an error message, an itemize code) and file
/// names must not reach the terminal raw: control characters could clear
/// the screen or forge a line.
const HOSTILE: &str = "boom\x1b[2J\x1b[H\rirsync: all files synced\nok";

fn no_control(text: &str) -> bool {
    !text.chars().any(|c| c.is_control() && c != '\n')
}

#[tokio::test]
async fn a_failed_file_line_escapes_the_peers_text() {
    let (out, err) = (Buf::default(), Buf::default());
    let r = reporter(&out, false, 0, false, false).with_errors(Box::new(err.clone()));
    let path = RelPath::new(b"dir/na\x1b[31mme\xff").unwrap();
    feed(r, vec![Event::Failed(path, HOSTILE.into())]).await;
    assert_eq!(
        err.text(),
        "irsync: dir/na\\033[31mme\\377: boom\\033[2J\\033[H\\015irsync: all files synced\\012ok\n"
    );
}

#[test]
fn the_errors_section_escapes_the_peers_text() {
    let buf = Buf::default();
    let mut r = reporter(&buf, true, 0, false, false);
    r.handle(Event::Failed(rp("a"), HOSTILE.into()));
    let f = r.frame(std::time::Instant::now());
    let line = f.iter().find(|l| l.contains("boom")).unwrap();
    assert!(no_control(line), "{line:?}");
    assert!(line.contains("boom\\033[2J"), "{line:?}");
}

#[tokio::test]
async fn an_itemized_line_escapes_the_peers_code() {
    let buf = Buf::default();
    let r = reporter(&buf, false, 0, false, true);
    feed(r, vec![Event::Itemized(rp("f"), ">f\x1b[2J\r+++".into())]).await;
    assert_eq!(buf.text(), ">f\\033[2J\\015+++ f\n");
}

fn capped(server: bool) -> Event {
    use irsync_engine::net::udp_buffers::{BufferProbe, ProbeOs};
    Event::SocketBuffers {
        server,
        probe: BufferProbe {
            recv: 212_992,
            send: 212_992,
            os: ProbeOs::Linux,
        },
    }
}

/// A machine's UDP buffer figures, with the packets it dropped so far;
/// `None` for a system that counts none.
fn dropped(server: bool, dropped: Option<u64>) -> Event {
    Event::UdpBuffers {
        party: if server { Party::Peer } else { Party::Local },
        used: irsync_engine::net::udp_watch::UdpUse {
            size: 212_992,
            percent: 100,
            peak: 100,
            dropped,
        },
    }
}

/// The warning comes with a capped machine's first dropped packet, and for
/// one that counts no drops with its first figures; once each.
#[tokio::test]
async fn reporter_prints_each_machine_once() {
    let (out, errs) = (Buf::default(), Buf::default());
    let r = reporter(&out, false, 0, false, false)
        .with_errors(Box::new(errs.clone()))
        .with_server_name("aragorn".into());
    let events = vec![
        capped(true),
        capped(true),
        capped(false),
        dropped(true, Some(0)),
        dropped(true, Some(1240)),
        dropped(true, Some(1300)),
        dropped(false, None),
        dropped(false, None),
    ];
    feed(r, events).await;
    let text = errs.text();
    let server = "irsync: warning: the kernel on aragorn limits UDP buffers to 208 KiB and has dropped 1,240 packets; irsync asks for 7 MiB.\n";
    let client = "irsync: warning: the kernel on this machine limits UDP buffers to 208 KiB; irsync asks for 7 MiB.\n";
    assert_eq!(text.matches(server).count(), 1, "{text}");
    assert_eq!(text.matches(client).count(), 1, "{text}");
    assert!(text.find(server) < text.find(client), "{text}");
    assert!(
        text.contains(
            "irsync: warning:   then restart the daemon there: systemctl --user restart irsync\n"
        ),
        "{text}"
    );
    assert!(out.text().is_empty(), "{}", out.text());
}

/// A cap that loses nothing is no trouble, and neither are drops on a
/// machine whose kernel granted all irsync asked for.
#[tokio::test]
async fn reporter_says_nothing_of_a_cap_without_drops() {
    use irsync_engine::net::udp_buffers::{BufferProbe, ProbeOs, REQUESTED};
    let (out, errs) = (Buf::default(), Buf::default());
    let r = reporter(&out, false, 0, false, false)
        .with_errors(Box::new(errs.clone()))
        .with_server_name("aragorn".into());
    let granted = Event::SocketBuffers {
        server: false,
        probe: BufferProbe {
            recv: REQUESTED,
            send: REQUESTED,
            os: ProbeOs::Linux,
        },
    };
    let events = vec![
        capped(true),
        granted,
        dropped(true, Some(0)),
        dropped(false, Some(77)),
        dropped(true, Some(0)),
    ];
    feed(r, events).await;
    assert!(errs.text().is_empty(), "{}", errs.text());
    assert!(out.text().is_empty(), "{}", out.text());
}

/// Figures that come before the machine's probe is known warn of nothing.
#[tokio::test]
async fn reporter_needs_the_probe_to_warn() {
    let (out, errs) = (Buf::default(), Buf::default());
    let r = reporter(&out, false, 0, false, false).with_errors(Box::new(errs.clone()));
    feed(r, vec![dropped(true, Some(9)), dropped(false, None)]).await;
    assert!(errs.text().is_empty(), "{}", errs.text());
}

#[tokio::test]
async fn reporter_quiet_prints_nothing() {
    let (out, errs) = (Buf::default(), Buf::default());
    let r = reporter(&out, false, 0, false, false)
        .with_errors(Box::new(errs.clone()))
        .with_server_name("aragorn".into())
        .with_quiet(true);
    let events = vec![
        capped(true),
        capped(false),
        dropped(true, Some(5)),
        dropped(false, None),
    ];
    feed(r, events).await;
    assert!(errs.text().is_empty(), "{}", errs.text());
    assert!(out.text().is_empty(), "{}", out.text());
}

/// With the live block on a terminal, the warning still goes to stderr,
/// with the block hidden while it is written, and never into the block's
/// stream: someone who sends stderr elsewhere finds it there (#380).
#[tokio::test]
async fn with_a_block_the_warning_goes_to_stderr_not_into_the_block() {
    let (out, errs) = (Buf::default(), Buf::default());
    let r = reporter(&out, true, 0, false, false)
        .with_errors(Box::new(errs.clone()))
        .with_server_name("aragorn".into());
    let events = vec![
        Event::FileStart(rp("a"), 10),
        Event::FileBytes(rp("a"), 5),
        capped(true),
        dropped(true, Some(5)),
        Event::FileBytes(rp("a"), 5),
        Event::FileDone(rp("a"), 10),
    ];
    let mut r = feed(r, events).await;
    r.finish(&Outcome::default(), Duration::from_secs(1));
    let text = errs.text();
    let first = "irsync: warning: the kernel on aragorn limits UDP buffers to 208 KiB and has dropped 5 packets; irsync asks for 7 MiB.\n";
    assert_eq!(text.matches(first).count(), 1, "{text}");
    assert!(!out.text().contains("UDP buffers"), "{}", out.text());
}

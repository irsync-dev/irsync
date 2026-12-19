//! Options a pushing client sends to the receiving daemon (`-u`, `-c`,
//! `--modify-window`,
//! `-n -v`, the preserve flags `-l -p -t -D -H`, a relative `--partial-dir`)
//! and the one a push refuses (an absolute `--partial-dir`).

mod common;

use irsync_cli::cli::FromArgs;
use std::fs;
use std::time::{Duration, SystemTime};

use common::{within30, Flow, Harness};
use irsync_cli::cli::Args;
use irsync_engine::options::SyncOptions;

fn opts(extra: &[&str]) -> SyncOptions {
    opts_with("-a", extra)
}

/// `irsync <base> <extra> src/ host:m/`.
fn opts_with(base: &str, extra: &[&str]) -> SyncOptions {
    let mut v = vec!["irsync", base];
    v.extend_from_slice(extra);
    v.extend_from_slice(&["src/", "host:m/"]);
    SyncOptions::from_args(&Args::try_parse_from(v).unwrap())
}

fn set_mtime(p: &std::path::Path, secs: u64) {
    let t = SystemTime::UNIX_EPOCH + Duration::from_secs(secs);
    fs::File::options()
        .write(true)
        .open(p)
        .unwrap()
        .set_modified(t)
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn push_update_keeps_newer_dest() {
    within30(async {
        let h = Harness::new().await;
        let (src, dst) = (h.local.path().join("f"), h.export.path().join("f"));
        fs::write(&src, b"older source").unwrap();
        set_mtime(&src, 1_600_000_000);
        fs::write(&dst, b"newer destination").unwrap();
        set_mtime(&dst, 1_600_000_100);

        let out = h.run(&opts(&["-u"]), Flow::Push).await.unwrap();
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(fs::read(&dst).unwrap(), b"newer destination");

        // Without -u the daemon replaces it: the flag is what kept it.
        let out = h.run(&opts(&[]), Flow::Push).await.unwrap();
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(fs::read(&dst).unwrap(), b"older source");
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn push_checksum_detects_same_mtime_change() {
    within30(async {
        let h = Harness::new().await;
        let (src, dst) = (h.local.path().join("f"), h.export.path().join("f"));
        fs::write(&src, b"aaaa").unwrap();
        set_mtime(&src, 1_600_000_000);
        h.run(&opts(&[]), Flow::Push).await.unwrap();
        assert_eq!(fs::read(&dst).unwrap(), b"aaaa");

        // Same size and mtime, different content.
        fs::write(&src, b"bbbb").unwrap();
        set_mtime(&src, 1_600_000_000);
        h.run(&opts(&[]), Flow::Push).await.unwrap();
        assert_eq!(fs::read(&dst).unwrap(), b"aaaa", "quick check skips it");

        let out = h.run(&opts(&["-c"]), Flow::Push).await.unwrap();
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(fs::read(&dst).unwrap(), b"bbbb");
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn dry_run_verbose_push_lists_files() {
    within30(async {
        let h = Harness::new().await;
        fs::write(h.local.path().join("new.txt"), b"x").unwrap();
        let local = h.local_side();
        let mut rx = local.bus.subscribe();
        let out = h
            .run_side(&opts(&["-n", "-v"]), Flow::Push, local)
            .await
            .unwrap();
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let mut listed = Vec::new();
        while let Ok(e) = rx.try_recv() {
            if let irsync_engine::session::Event::WouldTransfer(p) = e {
                listed.push(String::from_utf8_lossy(p.as_bytes()).into_owned());
            }
        }
        // What the reporter prints under `-n -v` (WouldTransfer lines).
        assert_eq!(listed, vec!["new.txt".to_string()]);
        assert!(!h.export.path().join("new.txt").exists());
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn push_with_a_partial_dir_outside_the_destination_is_refused() {
    within30(async {
        for bad in ["/tmp/elsewhere", "../up", "a/../../b"] {
            let h = Harness::new().await;
            fs::write(h.local.path().join("f"), b"x").unwrap();
            let conn = h
                .client
                .connect(h.daemon.addr.clone(), irsync_proto::ALPN)
                .await
                .unwrap();
            let err = irsync_engine::session::engine::run_client(
                conn.clone(),
                Harness::hello(Flow::Push),
                h.local_side(),
                &opts(&["--partial-dir", bad]),
            )
            .await
            .unwrap_err();
            conn.close(0u32.into(), b"done");
            assert!(
                format!("{err:#}").contains("--partial-dir"),
                "{bad}: {err:#}"
            );
            assert!(!h.export.path().join("f").exists(), "{bad}");
        }
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn push_with_a_relative_partial_dir_keeps_parts_under_the_destination_root() {
    within30(async {
        let o = opts(&["--partial-dir", ".p"]);
        // Into a sub-path of the export: the directory goes under that root,
        // not under the export.
        let h = Harness::new().await;
        fs::write(h.local.path().join("f"), b"x").unwrap();
        let mut hello = Harness::hello(Flow::Push);
        hello.req.path = b"m/sub".to_vec();
        let out = h.run_hello(&o, hello, h.local_side()).await.unwrap();
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let sub = h.export.path().join("sub");
        assert_eq!(fs::read(sub.join("f")).unwrap(), b"x");
        assert!(
            sub.join(".p").is_dir(),
            "the partial dir was not made under the root"
        );
        assert!(!h.export.path().join(".p").exists());
        assert_eq!(
            fs::read_dir(sub.join(".p")).unwrap().count(),
            0,
            "a finished file left a .part"
        );

        // A dropped connection leaves the unfinished files' .part under it.
        let h = Harness::new().await;
        for i in 0..8u8 {
            fs::write(h.local.path().join(format!("f{i}")), vec![i; 2 << 20]).unwrap();
        }
        h.daemon.fault.drop_after_bytes(3 << 20);
        let ropts = irsync_engine::session::reconnect::ReconnectOpts {
            max: Duration::ZERO,
            ..Default::default()
        };
        let (res, _) = h.run_reconnect(&o, Flow::Push, ropts, h.local_side()).await;
        assert!(res.is_err(), "the drop should have ended the session");
        assert!(h.daemon.fault.fired());
        let parts: Vec<String> = fs::read_dir(h.export.path().join(".p"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(!parts.is_empty(), "no .part was kept under .p");
        assert!(parts.iter().all(|n| n.ends_with(".part")), "{parts:?}");
        for f in fs::read_dir(h.export.path()).unwrap() {
            let name = f.unwrap().file_name();
            assert!(
                !name.to_string_lossy().ends_with(".part"),
                "a .part beside its file: {name:?}"
            );
        }
        // The next run resumes from them and finishes.
        let out = h.run(&o, Flow::Push).await.unwrap();
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(fs::read_dir(h.export.path().join(".p")).unwrap().count(), 0);
        for i in 0..8u8 {
            assert_eq!(
                fs::read(h.export.path().join(format!("f{i}"))).unwrap(),
                vec![i; 2 << 20]
            );
        }
        // Removing the empty partial dir touches the root; a no-op run puts
        // the root's metadata back and makes nothing new.
        fs::remove_dir(h.export.path().join(".p")).unwrap();
        let out = h.run(&o, Flow::Push).await.unwrap();
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert!(!h.export.path().join(".p").exists());
        common::assert_trees_equal(h.local.path(), h.export.path(), &o.preserve);
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[cfg(unix)]
async fn push_without_perms_or_times_leaves_them_to_the_daemon() {
    use irsync_engine::platform::{mode_of, mtime_of, testutil::set_mode};
    within30(async {
        let h = Harness::new().await;
        let (src, dst) = (h.local.path().join("f"), h.export.path().join("f"));
        fs::write(&src, b"x").unwrap();
        set_mode(&src, 0o640).unwrap();
        set_mtime(&src, 1_600_000_000);
        // Recursion only: the daemon creates the file with its own mode and
        // leaves the mtime at "now".
        let out = h.run(&opts_with("-r", &[]), Flow::Push).await.unwrap();
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let md = fs::metadata(&dst).unwrap();
        assert_eq!(fs::read(&dst).unwrap(), b"x");
        assert_ne!(mode_of(&md) & 0o777, 0o640, "-p was not asked for");
        assert_ne!(mtime_of(&md).0, 1_600_000_000, "-t was not asked for");
        // With -a the client's flags reach the daemon: mode and mtime copied.
        let out = h.run(&opts(&[]), Flow::Push).await.unwrap();
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let md = fs::metadata(&dst).unwrap();
        assert_eq!(mode_of(&md) & 0o777, 0o640);
        assert_eq!(mtime_of(&md).0, 1_600_000_000);
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[cfg(unix)]
async fn push_without_links_or_specials_skips_them() {
    use irsync_engine::platform::testutil::{is_fifo, mkfifo, symlink};
    within30(async {
        let h = Harness::new().await;
        fs::write(h.local.path().join("f"), b"x").unwrap();
        symlink(std::path::Path::new("f"), &h.local.path().join("l")).unwrap();
        mkfifo(&h.local.path().join("p"), 0o644).unwrap();
        let out = h.run(&opts_with("-rt", &[]), Flow::Push).await.unwrap();
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert!(h.export.path().join("f").exists());
        assert!(
            h.export.path().join("l").symlink_metadata().is_err(),
            "a symlink arrived without -l"
        );
        assert!(
            h.export.path().join("p").symlink_metadata().is_err(),
            "a fifo arrived without -D"
        );
        let out = h.run(&opts(&[]), Flow::Push).await.unwrap();
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(
            fs::read_link(h.export.path().join("l")).unwrap().to_str(),
            Some("f")
        );
        assert!(is_fifo(
            h.export
                .path()
                .join("p")
                .symlink_metadata()
                .unwrap()
                .file_type()
        ));
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn push_hard_links_only_with_h() {
    use irsync_engine::platform::testutil::file_id;
    within30(async {
        let h = Harness::new().await;
        fs::write(h.local.path().join("a"), b"same").unwrap();
        fs::hard_link(h.local.path().join("a"), h.local.path().join("b")).unwrap();
        let inode = |n: &str| file_id(&h.export.path().join(n)).unwrap().1;
        let out = h.run(&opts(&[]), Flow::Push).await.unwrap();
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_ne!(inode("a"), inode("b"), "linked without -H");
        assert_eq!(fs::read(h.export.path().join("b")).unwrap(), b"same");
        let h2 = Harness::new().await;
        fs::write(h2.local.path().join("a"), b"same").unwrap();
        fs::hard_link(h2.local.path().join("a"), h2.local.path().join("b")).unwrap();
        let out = h2.run(&opts(&["-H"]), Flow::Push).await.unwrap();
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let inode2 = |n: &str| file_id(&h2.export.path().join(n)).unwrap().1;
        assert_eq!(inode2("a"), inode2("b"), "not linked with -H");
    })
    .await;
}

/// `--modify-window=1` takes a destination time one second off the
/// source's as the same, on a push (the daemon receives) and on a pull
/// (the client receives); without it, the time is set again (#891).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn modify_window_keeps_a_time_within_the_window() {
    within30(async {
        for flow in [Flow::Push, Flow::Pull] {
            let h = Harness::new().await;
            let (from, to) = match flow {
                Flow::Push => (h.local.path(), h.export.path()),
                Flow::Pull => (h.export.path(), h.local.path()),
            };
            let (src, dst) = (from.join("f"), to.join("f"));
            fs::write(&src, b"same").unwrap();
            set_mtime(&src, 1_600_000_000);
            fs::write(&dst, b"same").unwrap();
            set_mtime(&dst, 1_600_000_001);
            let mtime = |p: &std::path::Path| fs::metadata(p).unwrap().modified().unwrap();
            let at = |s| SystemTime::UNIX_EPOCH + Duration::from_secs(s);

            let out = h.run(&opts(&["--modify-window=1"]), flow).await.unwrap();
            assert!(out.errors.is_empty(), "{flow:?}: {:?}", out.errors);
            assert_eq!(mtime(&dst), at(1_600_000_001), "{flow:?}: kept");

            // Two seconds off is outside a window of 1.
            set_mtime(&dst, 1_600_000_002);
            let out = h.run(&opts(&["--modify-window=1"]), flow).await.unwrap();
            assert!(out.errors.is_empty(), "{flow:?}: {:?}", out.errors);
            assert_eq!(mtime(&dst), at(1_600_000_000), "{flow:?}: set");

            // Without the flag, one second off is a change.
            set_mtime(&dst, 1_600_000_001);
            let out = h.run(&opts(&[]), flow).await.unwrap();
            assert!(out.errors.is_empty(), "{flow:?}: {:?}", out.errors);
            assert_eq!(mtime(&dst), at(1_600_000_000), "{flow:?}: without");
        }
    })
    .await;
}

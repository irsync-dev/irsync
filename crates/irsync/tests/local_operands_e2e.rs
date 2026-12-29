//! Local operands and path options through the `irsync` binary, which
//! reads them as this system means them before the session starts: `.`
//! and `..` as a source still send only the contents, a relative
//! `--partial-dir` stays relative to the destination, and on Windows a
//! destination typed with a trailing dot is the directory Windows names.

mod common;

use common::{irsync_bin as irsync, irsync_bin_in, spawn_daemon_binary};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn ok(home: &Path, args: &[&str]) -> String {
    let o = irsync(home, args);
    assert!(o.status.success(), "{args:?}: {}", stderr(&o));
    String::from_utf8(o.stdout).unwrap()
}

/// A server with the rw export `photos` (holding `b.jpg`) granted to the
/// client, and a work directory for the client's files.
struct Setup {
    _daemon: common::BinaryDaemon,
    client: PathBuf,
    photos: PathBuf,
    work: PathBuf,
    daemon_id: String,
    address: String,
    /// Last, so it is dropped last: Windows keeps what is still open.
    _dir: tempfile::TempDir,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let tmp = dir.path();
    let server = tmp.join("server/home");
    let client = tmp.join("client/home");
    let photos = tmp.join("srv/photos");
    let work = tmp.join("work");
    for d in [&server, &client, &photos, &work] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(photos.join("b.jpg"), b"b").unwrap();
    let daemon = spawn_daemon_binary(&server);
    let (daemon_id, listen) = (daemon.id, daemon.listen);
    common::bin::add_client_key(&client);
    let client_id = ok(&client, &["id", "show"])
        .lines()
        .last()
        .unwrap()
        .to_string();
    ok(
        &server,
        &["export", "add", &format!("photos:{}", photos.display())],
    );
    ok(&server, &["grant", "add", "photos", &client_id]);
    Setup {
        _dir: dir,
        _daemon: daemon,
        client,
        photos,
        work,
        daemon_id: daemon_id.to_string(),
        address: format!("127.0.0.1:{}", listen.port()),
    }
}

impl Setup {
    /// `ID:path`.
    fn remote(&self, path: &str) -> String {
        format!("{}:{path}", self.daemon_id)
    }

    /// `irsync --address ADDR -a ARGS...` run in `cwd`, which must succeed.
    fn run_ok(&self, cwd: &Path, args: &[&str]) {
        let mut all = vec!["--address", &self.address, "-a"];
        all.extend_from_slice(args);
        let o = irsync_bin_in(&self.client, Some(cwd), &all);
        assert!(o.status.success(), "{args:?}: {}", stderr(&o));
    }
}

/// The names in `dir`, sorted.
fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

/// `irsync . host:photos/d`, `irsync .. host:…` and `irsync inner/..
/// host:…` send the contents of the directory they name, as rsync does:
/// the files land in `d` itself, not in `d/<that directory's name>`.
#[test]
fn dot_and_dot_dot_as_the_source_send_the_contents() {
    let s = setup();
    let src = s.work.join("src");
    fs::create_dir_all(src.join("inner")).unwrap();
    fs::write(src.join("f"), b"f").unwrap();
    fs::write(src.join("inner/g"), b"g").unwrap();
    for (cwd, typed, dst) in [
        (src.clone(), ".", "d1"),
        (src.join("inner"), "..", "d2"),
        (src.clone(), "inner/..", "d3"),
    ] {
        s.run_ok(&cwd, &[typed, &s.remote(&format!("photos/{dst}"))]);
        let got = s.photos.join(dst);
        assert_eq!(names(&got), ["f", "inner"], "{typed}");
        assert_eq!(fs::read(got.join("inner/g")).unwrap(), b"g", "{typed}");
    }
}

/// `--partial-dir .p` is relative to the destination, not to the current
/// directory: the binary leaves a relative one as it is.
#[test]
fn a_relative_partial_dir_stays_relative_to_the_destination() {
    let s = setup();
    s.run_ok(
        &s.work,
        &["--partial-dir", ".p", &s.remote("photos/"), "dst"],
    );
    assert_eq!(fs::read(s.work.join("dst/b.jpg")).unwrap(), b"b");
    assert!(
        s.work.join("dst/.p").is_dir(),
        "the partial dir was not made under the destination"
    );
    assert!(
        !s.work.join(".p").exists(),
        "the partial dir left the destination"
    );
}

/// `irsync host:photos/ dst.` from the binary: one directory `dst`, no
/// `dst.`.
#[cfg(windows)]
#[test]
fn a_destination_typed_with_a_trailing_dot_is_the_directory_windows_names() {
    let s = setup();
    s.run_ok(&s.work, &[&s.remote("photos/"), "dst."]);
    let verbatim = PathBuf::from(format!(r"\\?\{}", s.work.display()));
    assert_eq!(names(&verbatim), ["dst"]);
    assert_eq!(fs::read(s.work.join("dst/b.jpg")).unwrap(), b"b");
}

/// The `-i` lines of `irsync --address ADDR -a -n -i ARGS...` run in
/// `cwd`, which must succeed: (code, path) for each.
fn itemized(s: &Setup, cwd: &Path, args: &[&str]) -> Vec<(String, String)> {
    let mut all = vec!["--address", &s.address, "-a", "-n", "-i"];
    all.extend_from_slice(args);
    let o = irsync_bin_in(&s.client, Some(cwd), &all);
    assert!(o.status.success(), "{args:?}: {}", stderr(&o));
    String::from_utf8(o.stdout)
        .unwrap()
        .lines()
        .filter_map(|l| l.split_once(' '))
        .map(|(c, p)| (c.to_string(), p.to_string()))
        .collect()
}

/// The paths of those lines, sorted.
fn paths(lines: &[(String, String)]) -> Vec<&str> {
    let mut v: Vec<&str> = lines.iter().map(|(_, p)| p.as_str()).collect();
    v.sort();
    v
}

/// Without a trailing slash the source directory is copied itself, and
/// its lines start with its name, as rsync's do: `lisbon/` for the
/// directory, `lisbon/a.jpg` for a file in it (#1301). With the slash only
/// the contents are copied, and the lines name the files alone; so do they
/// for a single file.
#[test]
fn lines_name_a_source_directory_copied_itself() {
    let s = setup();
    let lisbon = s.work.join("lisbon");
    fs::create_dir_all(lisbon.join("day1")).unwrap();
    fs::write(lisbon.join("a.jpg"), b"a").unwrap();
    fs::write(lisbon.join("day1/c.jpg"), b"c").unwrap();
    fs::create_dir_all(s.photos.join("lisbon/day1")).unwrap();
    fs::write(s.photos.join("lisbon/a.jpg"), b"a").unwrap();
    fs::write(s.photos.join("lisbon/day1/c.jpg"), b"c").unwrap();
    let pulled = s.work.join("pulled");
    fs::create_dir_all(&pulled).unwrap();

    // A directory ends in a slash, as in rsync's `-i` (#1306).
    let named = [
        "lisbon/",
        "lisbon/a.jpg",
        "lisbon/day1/",
        "lisbon/day1/c.jpg",
    ];
    let contents = ["./", "a.jpg", "day1/", "day1/c.jpg"];
    let push_to = s.remote("photos/new");
    let pulled_to = format!("{}/", pulled.display());
    // Not there yet, as the push's `new`: its root is itemized as made.
    let contents_to = format!("{}/", s.work.join("contents").display());
    for (args, want) in [
        (["lisbon", push_to.as_str()], named),
        (["lisbon/", push_to.as_str()], contents),
        ([&s.remote("photos/lisbon"), pulled_to.as_str()], named),
        (
            [&s.remote("photos/lisbon/"), contents_to.as_str()],
            contents,
        ),
    ] {
        let lines = itemized(&s, &s.work, &args);
        assert_eq!(paths(&lines), want, "{args:?}: {lines:?}");
    }
    // A single file: the source's name, also when it is copied to a new
    // one (#1310), both ways.
    let new_here = s.work.join("new").display().to_string();
    for args in [
        ["lisbon/a.jpg", &s.remote("photos/")],
        ["lisbon/a.jpg", &s.remote("photos/new")],
        [&s.remote("photos/lisbon/a.jpg"), pulled_to.as_str()],
        [&s.remote("photos/lisbon/a.jpg"), new_here.as_str()],
    ] {
        let lines = itemized(&s, &s.work, &args);
        assert_eq!(paths(&lines), ["a.jpg"], "{args:?}: {lines:?}");
    }
}

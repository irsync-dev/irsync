//! How often receiving a file opens its directory from the root (a
//! "walk", see `irsync_engine::fs::safe::walks`). The counter is one for the
//! whole process, so these tests live in a binary of their own and take
//! turns.

use irsync_engine::fs::meta::ApplyOpts;
use irsync_engine::fs::paths::RelPath;
use irsync_engine::fs::safe::walks;
use irsync_engine::index::Index;
use irsync_engine::part_file::{FileWriter, PartialDir};
use irsync_proto::chunk::digest_bytes;
use irsync_proto::v1::{file_entry::Kind, FileEntry};
use std::fs;
use std::path::Path;
use tokio::sync::Mutex;

static ONE_AT_A_TIME: Mutex<()> = Mutex::const_new(());

const OPTS: ApplyOpts = ApplyOpts {
    perms: true,
    times: true,
    owner: false,
    group: false,
    local: irsync_engine::platform::Platform::CURRENT,
};

/// Receives `a/b/f.bin` into a fresh root whose `dirs` (the planner's
/// work) are there already, and gives the walks that took.
async fn walks_to_receive(partial_dir: Option<&PartialDir>, dirs: &[&str]) -> u64 {
    let _turn = ONE_AT_A_TIME.lock().await;
    let tmp = irsync_engine::platform::testdir::until_test_ends(tempfile::tempdir().unwrap());
    let (root, state) = (tmp.path().join("root"), tmp.path().join("state"));
    for d in dirs {
        fs::create_dir_all(root.join(d)).unwrap();
    }
    fs::create_dir_all(&state).unwrap();
    let index = Index::open(&state, &root).unwrap().into_handle();
    let data: Vec<u8> = (0..300_000u32).map(|i| (i * 7 % 251) as u8).collect();
    let cl = digest_bytes(&data);
    let rel = RelPath::new(b"a/b/f.bin").unwrap();
    let entry = FileEntry {
        path: b"a/b/f.bin".to_vec(),
        kind: Kind::Regular as i32,
        size: data.len() as u64,
        mtime_sec: 1_600_000_000,
        mode: 0o100644,
        ..Default::default()
    };

    let before = walks();
    let mut w = FileWriter::open(&root, &rel, &cl, partial_dir, index).unwrap();
    for (i, c) in cl.chunks.iter().enumerate() {
        let piece = &data[c.offset as usize..(c.offset + u64::from(c.len)) as usize];
        w.write_chunk(i as u32, piece).await.unwrap();
    }
    w.finalize(&entry, &OPTS).await.unwrap();
    let took = walks() - before;

    assert_eq!(fs::read(root.join("a/b/f.bin")).unwrap(), data);
    took
}

#[tokio::test]
async fn a_new_file_walks_once() {
    assert_eq!(walks_to_receive(None, &["a/b"]).await, 1);
}

/// The `.part` lies in a directory of its own: one walk for it, one for
/// the destination's.
#[tokio::test]
async fn walks_once_with_partial_dir() {
    let pd = PartialDir::new(Path::new(".p"));
    assert_eq!(walks_to_receive(Some(&pd), &["a/b", ".p/a/b"]).await, 2);
}

/// With the partial dir's directory still missing, the first file walks to
/// it, makes it, walks to it again, and then to the destination's.
#[tokio::test]
async fn a_missing_partial_dir_walks_four_times() {
    let pd = PartialDir::new(Path::new(".p"));
    assert_eq!(walks_to_receive(Some(&pd), &["a/b"]).await, 4);
}

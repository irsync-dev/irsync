use irsync_engine::fs::meta::ApplyOpts;
use irsync_engine::fs::paths::RelPath;
use irsync_engine::index::{Index, IndexHandle};
use irsync_engine::part_file::{FileWriter, FinalizeError, PieceBudget};
#[cfg(unix)]
use irsync_engine::platform::mode_of;
use irsync_engine::platform::mtime_of;
use irsync_engine::platform::testutil::file_id;
use irsync_engine::platform::testutil::symlink;
#[cfg(unix)]
use irsync_engine::platform::testutil::{blocks_of, errno, mkfifo, set_mode};
use irsync_proto::chunk::{digest_bytes, ChunkRecord, FileDigest};
use irsync_proto::v1::{file_entry::Kind, FileEntry};
use std::fs;
use std::path::{Path, PathBuf};

/// ~1.5 MiB of xorshift pseudo-random data, so FastCDC yields several chunks.
fn content(seed: u64) -> Vec<u8> {
    let mut x = seed | 1;
    let mut out = Vec::with_capacity(1_536 * 1024);
    while out.len() < 1_536 * 1024 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.extend_from_slice(&x.to_le_bytes());
    }
    out
}

fn chunk_list(data: &[u8]) -> FileDigest {
    digest_bytes(data)
}

/// `s` as the receiver gets a piece: its own bytes.
fn bytes(s: &[u8]) -> prost::bytes::Bytes {
    prost::bytes::Bytes::copy_from_slice(s)
}

fn piece<'a>(data: &'a [u8], cl: &FileDigest, idx: usize) -> &'a [u8] {
    let c = &cl.chunks[idx];
    &data[c.offset as usize..c.offset as usize + c.len as usize]
}

struct Env {
    root: PathBuf,
    index: IndexHandle,
    /// Kept until the test ends: the writers' tasks use the index in it.
    _tmp: irsync_engine::platform::testdir::TestDir,
}

fn env() -> Env {
    let tmp = irsync_engine::platform::testdir::until_test_ends(tempfile::tempdir().unwrap());
    let root = tmp.path().join("root");
    let state = tmp.path().join("state");
    fs::create_dir_all(root.join("dir")).unwrap();
    fs::create_dir_all(&state).unwrap();
    let index = Index::open(&state, &root).unwrap().into_handle();
    Env {
        _tmp: tmp,
        root,
        index,
    }
}

fn rel() -> RelPath {
    RelPath::new(b"dir/f.bin").unwrap()
}

fn part_path(root: &Path) -> PathBuf {
    root.join("dir").join(".irsync.f.bin.part")
}

fn final_path(root: &Path) -> PathBuf {
    root.join("dir").join("f.bin")
}

fn entry(size: u64) -> FileEntry {
    FileEntry {
        path: b"dir/f.bin".to_vec(),
        kind: Kind::Regular as i32,
        size,
        mtime_sec: 1_600_000_000,
        mtime_nsec: 0,
        mode: 0o100644,
        ..Default::default()
    }
}

const OPTS: ApplyOpts = ApplyOpts {
    perms: true,
    times: true,
    owner: false,
    group: false,
    local: irsync_engine::platform::Platform::CURRENT,
};

async fn write_all(w: &mut FileWriter, data: &[u8], cl: &FileDigest, idxs: &[u32]) {
    for &idx in idxs {
        w.write_chunk(idx, piece(data, cl, idx as usize))
            .await
            .unwrap();
    }
}

fn all(cl: &FileDigest) -> Vec<u32> {
    (0..cl.chunks.len() as u32).collect()
}

#[tokio::test]
async fn out_of_order_chunks_assemble_byte_exact() {
    let e = env();
    let data = content(7);
    let cl = chunk_list(&data);
    assert!(cl.chunks.len() >= 3, "want several chunks");
    let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    assert_eq!(w.missing_chunks(), all(&cl));
    let mut order = all(&cl);
    order.reverse();
    write_all(&mut w, &data, &cl, &order).await;
    assert!(w.missing_chunks().is_empty());
    assert_eq!(w.have().ranges.len(), 1);
    assert_eq!(w.have().ranges[0].length, data.len() as u64);
    // Bytes that do not match the chunk's hash are rejected before any write.
    let bad = vec![0u8; cl.chunks[0].len as usize];
    let err = w.write_chunk(0, &bad).await.unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    w.finalize(&entry(data.len() as u64), &OPTS).await.unwrap();
    assert_eq!(fs::read(final_path(&e.root)).unwrap(), data);
    assert!(!part_path(&e.root).exists());
    assert!(e.index.lock().unwrap().partial(&rel()).unwrap().is_none());
}

#[tokio::test]
async fn received_chunks_are_timed_and_counted_as_hashing() {
    use irsync_engine::side::Side;
    use irsync_engine::telemetry::meter::{Activity, Counter, Meter};
    use irsync_engine::telemetry::Role;
    let e = env();
    let data = content(3);
    let cl = chunk_list(&data);
    let meter = Meter::new(Side::Client, Role::Receiver, None, true);
    let mut w = FileWriter::open_tracked(
        &e.root,
        &rel(),
        &cl,
        None,
        e.index.clone(),
        Default::default(),
        Some(meter.clone()),
    )
    .unwrap();
    write_all(&mut w, &data, &cl, &all(&cl)).await;
    let u = meter.usage();
    assert_eq!(u.count(Counter::BytesHashed), data.len() as u64);
    assert!(!u.busy(Activity::Hash).is_zero());
    assert!(!u.busy(Activity::Write).is_zero());
}

#[tokio::test]
async fn received_counts_only_chunks_from_the_sender() {
    let e = env();
    let data = content(5);
    let cl = chunk_list(&data);
    assert!(cl.chunks.len() >= 2, "want several chunks");
    let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    let first = cl.chunks[0].len as u64;
    w.write_copied(0, piece(&data, &cl, 0)).await.unwrap();
    assert_eq!(w.received(), 0);
    let rest: Vec<u32> = (1..cl.chunks.len() as u32).collect();
    write_all(&mut w, &data, &cl, &rest).await;
    // A chunk written again (a re-sent stream) is not counted twice.
    w.write_chunk(1, piece(&data, &cl, 1)).await.unwrap();
    assert_eq!(w.received(), data.len() as u64 - first);
}

#[tokio::test]
async fn finalize_rejects_hash_mismatch_and_leaves_no_final_file() {
    let e = env();
    let data = content(11);
    let mut cl = chunk_list(&data);
    cl.hash = [0xAB; 32];
    let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    write_all(&mut w, &data, &cl, &all(&cl)).await;
    let err = w
        .finalize(&entry(data.len() as u64), &OPTS)
        .await
        .unwrap_err();
    match err {
        FinalizeError::HashMismatch { expected, actual } => {
            assert_eq!(expected, [0xAB; 32]);
            assert_eq!(actual, *blake3::hash(&data).as_bytes());
        }
        other => panic!("expected HashMismatch, got {other:?}"),
    }
    assert!(!final_path(&e.root).exists());
    assert!(part_path(&e.root).exists());
    assert!(e.index.lock().unwrap().partial(&rel()).unwrap().is_some());
}

#[tokio::test]
async fn adopts_partial_from_previous_writer() {
    let e = env();
    let data = content(17);
    let cl = chunk_list(&data);
    let n = cl.chunks.len() as u32;
    let evens: Vec<u32> = (0..n).filter(|i| i % 2 == 0).collect();
    let odds: Vec<u32> = (0..n).filter(|i| i % 2 == 1).collect();
    {
        let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
        write_all(&mut w, &data, &cl, &evens).await;
    }
    let p = e.index.lock().unwrap().partial(&rel()).unwrap().unwrap();
    assert_eq!(p.size, data.len() as u64);

    let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    assert_eq!(w.missing_chunks(), odds);
    write_all(&mut w, &data, &cl, &odds).await;
    w.finalize(&entry(data.len() as u64), &OPTS).await.unwrap();
    assert_eq!(fs::read(final_path(&e.root)).unwrap(), data);

    // A recorded range whose bytes were corrupted behind the record's back is dropped.
    let rel2 = RelPath::new(b"dir/g.bin").unwrap();
    {
        let mut w = FileWriter::open(&e.root, &rel2, &cl, None, e.index.clone()).unwrap();
        write_all(&mut w, &data, &cl, &[0, 1]).await;
    }
    let part2 = e.root.join("dir/.irsync.g.bin.part");
    let mut bytes = fs::read(&part2).unwrap();
    bytes[cl.chunks[1].offset as usize] ^= 0xFF;
    fs::write(&part2, &bytes).unwrap();
    let w = FileWriter::open(&e.root, &rel2, &cl, None, e.index.clone()).unwrap();
    assert_eq!(w.missing_chunks(), (1..n).collect::<Vec<_>>());
}

/// A writer stopped without a chance to save (Ctrl-C, SIGTERM, `kill -9`)
/// leaves chunks in the `.part` that its record does not list. The next
/// writer finds them on disk, keeps them and saves them (#734).
#[tokio::test]
async fn chunks_written_after_the_last_save_are_kept() {
    use std::io::{Seek, SeekFrom, Write};
    let e = env();
    let data = content(31);
    let cl = chunk_list(&data);
    let n = cl.chunks.len() as u32;
    assert!(n >= 4);
    {
        let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
        write_all(&mut w, &data, &cl, &[0]).await;
        w.close().await.unwrap();
    }
    // Chunks 1 and 2 reach the disk; the process dies before saving them.
    {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .open(part_path(&e.root))
            .unwrap();
        for i in [1, 2] {
            f.seek(SeekFrom::Start(cl.chunks[i].offset)).unwrap();
            f.write_all(piece(&data, &cl, i)).unwrap();
        }
    }
    let p = e.index.lock().unwrap().partial(&rel()).unwrap().unwrap();
    assert_eq!(p.ranges.ranges.len(), 1);
    assert_eq!(p.ranges.ranges[0].length, u64::from(cl.chunks[0].len));

    let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    assert_eq!(w.missing_chunks(), (3..n).collect::<Vec<_>>());
    // Saved at once, so a second stop loses them no more.
    let p = e.index.lock().unwrap().partial(&rel()).unwrap().unwrap();
    assert_eq!(p.ranges.ranges[0].length, cl.chunks[3].offset);
    let missing = w.missing_chunks();
    write_all(&mut w, &data, &cl, &missing).await;
    w.finalize(&entry(data.len() as u64), &OPTS).await.unwrap();
    assert_eq!(fs::read(final_path(&e.root)).unwrap(), data);
}

/// The pieces of a chunk that did not finish stay in the `.part` and in
/// the record: the next writer holds them, asks only for the rest, and
/// verifies the whole chunk once the rest is written.
#[tokio::test]
async fn pieces_of_an_unfinished_chunk_carry_over_to_the_next_writer() {
    let e = env();
    let data = content(29);
    let cl = chunk_list(&data);
    let first = piece(&data, &cl, 0);
    let cut = 20_000;
    {
        let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
        w.write_piece(0, 0, bytes(&first[..cut / 2])).await.unwrap();
        w.write_piece(0, (cut / 2) as u32, bytes(&first[cut / 2..cut]))
            .await
            .unwrap();
        assert_eq!(w.held_bytes(0), cut as u32);
        // Pieces are not verified chunks.
        assert_eq!(w.missing_chunks(), all(&cl));
        assert_eq!(w.received(), cut as u64);
    }
    let p = e.index.lock().unwrap().partial(&rel()).unwrap().unwrap();
    assert_eq!(p.held.len(), 1);
    assert_eq!((p.held[0].offset, p.held[0].length), (0, cut as u64));

    let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    assert_eq!(w.held_bytes(0), cut as u32);
    assert_eq!(
        w.held_of(&all(&cl)),
        std::collections::BTreeMap::from([(0, cut as u32)])
    );
    w.write_piece(0, cut as u32, bytes(&first[cut..]))
        .await
        .unwrap();
    w.complete_held(0).await.unwrap();
    assert_eq!(w.held_bytes(0), 0);
    assert!(!w.missing_chunks().contains(&0));
    let rest: Vec<u32> = (1..cl.chunks.len() as u32).collect();
    write_all(&mut w, &data, &cl, &rest).await;
    w.finalize(&entry(data.len() as u64), &OPTS).await.unwrap();
    assert_eq!(fs::read(final_path(&e.root)).unwrap(), data);
}

/// Held bytes that were damaged on disk fail the chunk's check: it is no
/// longer held, so it is asked for whole, and then verifies.
#[tokio::test]
async fn a_chunk_whose_held_bytes_were_damaged_is_asked_for_whole() {
    let e = env();
    let data = content(31);
    let cl = chunk_list(&data);
    let first = piece(&data, &cl, 0);
    {
        let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
        w.write_piece(0, 0, bytes(&first[..1000])).await.unwrap();
    }
    let mut on_disk = fs::read(part_path(&e.root)).unwrap();
    on_disk[10] ^= 0xFF;
    fs::write(part_path(&e.root), &on_disk).unwrap();
    let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    assert_eq!(w.held_bytes(0), 1000);
    w.write_piece(0, 1000, bytes(&first[1000..])).await.unwrap();
    let err = w.complete_held(0).await.unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    assert_eq!(w.held_bytes(0), 0);
    assert!(w.missing_chunks().contains(&0));
    w.write_chunk(0, first).await.unwrap();
    assert!(!w.missing_chunks().contains(&0));
}

/// Damages byte `at` of the `.part` behind the writer's back.
fn damage_part(root: &Path, at: u64) {
    let f = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(part_path(root))
        .unwrap();
    let mut b = [0u8];
    irsync_engine::platform::read_exact_at(&f, &mut b, at).unwrap();
    irsync_engine::platform::write_all_at(&f, &[b[0] ^ 0xFF], at).unwrap();
}

/// Pieces that all arrived in this writer are checked as received, in
/// memory, like a whole chunk: the chunk is not read back from the `.part`,
/// so a byte changed on disk behind the writer's back is not noticed.
#[tokio::test]
async fn a_chunk_whose_pieces_all_arrived_here_is_checked_in_memory() {
    let e = env();
    let data = content(41);
    let cl = chunk_list(&data);
    let first = piece(&data, &cl, 0);
    let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    w.write_piece(0, 0, bytes(&first[..1000])).await.unwrap();
    w.write_piece(0, 1000, bytes(&first[1000..])).await.unwrap();
    damage_part(&e.root, 10);
    w.complete_held(0).await.unwrap();
    assert!(!w.missing_chunks().contains(&0));
    let rest: Vec<u32> = (1..cl.chunks.len() as u32).collect();
    write_all(&mut w, &data, &cl, &rest).await;
    // The whole-file hash is folded from the bytes received.
    w.finalize(&entry(data.len() as u64), &OPTS).await.unwrap();
}

/// Without memory to keep a chunk's pieces in, the chunk is read back from
/// the `.part` and checked there, as a chunk continued from an earlier
/// writer is.
#[tokio::test]
async fn a_chunk_without_memory_for_its_pieces_is_read_back() {
    let e = env();
    let data = content(43);
    let cl = chunk_list(&data);
    let first = piece(&data, &cl, 0);
    let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    w.set_piece_budget(PieceBudget::new(0));
    w.write_piece(0, 0, bytes(&first[..1000])).await.unwrap();
    w.write_piece(0, 1000, bytes(&first[1000..])).await.unwrap();
    damage_part(&e.root, 10);
    let err = w.complete_held(0).await.unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    assert!(w.missing_chunks().contains(&0));
}

/// The memory a chunk's pieces took is given back once the chunk is
/// checked, and when the writer goes.
#[tokio::test]
async fn memory_for_pieces_is_given_back() {
    let e = env();
    let data = content(47);
    let cl = chunk_list(&data);
    let largest = cl.chunks.iter().map(|c| c.len as usize).max().unwrap();
    let budget = PieceBudget::new(largest);
    let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    w.set_piece_budget(budget.clone());
    for idx in 0..2u32 {
        let p = piece(&data, &cl, idx as usize);
        w.write_piece(idx, 0, bytes(&p[..100])).await.unwrap();
        assert_eq!(budget.available(), largest - p.len());
        w.write_piece(idx, 100, bytes(&p[100..])).await.unwrap();
        // The next chunk gets the memory back only if this one returned it.
        damage_part(&e.root, cl.chunks[idx as usize].offset + 5);
        w.complete_held(idx).await.unwrap();
        assert_eq!(budget.available(), largest);
    }
    let p = piece(&data, &cl, 2);
    w.write_piece(2, 0, bytes(&p[..100])).await.unwrap();
    assert_eq!(budget.available(), largest - p.len());
    drop(w);
    assert_eq!(budget.available(), largest);
}

/// A chunk started afresh drops what its earlier pieces kept, and a chunk
/// continued from an earlier writer is read back even with memory to spare.
#[tokio::test]
async fn a_chunk_continued_from_an_earlier_writer_is_read_back() {
    let e = env();
    let data = content(53);
    let cl = chunk_list(&data);
    let first = piece(&data, &cl, 0);
    {
        let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
        w.write_piece(0, 0, bytes(&first[..1000])).await.unwrap();
    }
    damage_part(&e.root, 10);
    let budget = PieceBudget::new(1 << 20);
    let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    w.set_piece_budget(budget.clone());
    w.write_piece(0, 1000, bytes(&first[1000..])).await.unwrap();
    assert_eq!(budget.available(), 1 << 20);
    let err = w.complete_held(0).await.unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    // Started afresh: kept in memory again, and checked there.
    w.write_piece(0, 0, bytes(&first[..500])).await.unwrap();
    w.write_piece(0, 0, bytes(&first[..1000])).await.unwrap();
    assert_eq!(budget.available(), (1 << 20) - first.len());
    w.write_piece(0, 1000, bytes(&first[1000..])).await.unwrap();
    w.complete_held(0).await.unwrap();
    assert_eq!(budget.available(), 1 << 20);
}

/// Every chunk of a file in small pieces that cross BLAKE3's 1 KiB leaves:
/// each is checked, and the whole-file hash folded, piece by piece.
#[tokio::test]
async fn a_file_in_small_odd_pieces_is_placed_whole() {
    let e = env();
    let data = content(59);
    let cl = chunk_list(&data);
    let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    for idx in all(&cl) {
        let p = piece(&data, &cl, idx as usize);
        for (k, part) in p.chunks(4097).enumerate() {
            w.write_piece(idx, (k * 4097) as u32, bytes(part))
                .await
                .unwrap();
        }
        w.complete_held(idx).await.unwrap();
    }
    assert!(w.missing_chunks().is_empty());
    w.finalize(&entry(data.len() as u64), &OPTS).await.unwrap();
    assert_eq!(fs::read(final_path(&e.root)).unwrap(), data);
}

/// A piece must continue the bytes held, or start the chunk afresh.
#[tokio::test]
async fn a_piece_that_does_not_continue_the_chunk_is_rejected() {
    let e = env();
    let data = content(37);
    let cl = chunk_list(&data);
    let first = piece(&data, &cl, 0);
    let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    w.write_piece(0, 0, bytes(&first[..100])).await.unwrap();
    let err = w
        .write_piece(0, 50, bytes(&first[50..150]))
        .await
        .unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    // Past the end of the chunk.
    let len = first.len() as u32;
    let err = w
        .write_piece(0, 100, bytes(&vec![0; len as usize]))
        .await
        .unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    // Not all of it written yet.
    assert!(w.complete_held(0).await.is_err());
    // From the start again: the held count starts over.
    w.write_piece(0, 0, bytes(&first[..10])).await.unwrap();
    assert_eq!(w.held_bytes(0), 10);
}

#[tokio::test]
async fn adopts_unrecorded_part_file_by_rechunking() {
    let e = env();
    let data = content(23);
    let cl = chunk_list(&data);
    let n = cl.chunks.len() as u32;
    assert!(n >= 3);
    // A .part holding exactly the first two chunks, with no index record.
    let cut = cl.chunks[2].offset as usize;
    fs::write(part_path(&e.root), &data[..cut]).unwrap();
    let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    assert_eq!(w.missing_chunks(), (2..n).collect::<Vec<_>>());
    assert_eq!(w.have().ranges.len(), 1);
    assert_eq!(w.have().ranges[0].offset, 0);
    assert_eq!(w.have().ranges[0].length, cut as u64);
    let missing = w.missing_chunks();
    write_all(&mut w, &data, &cl, &missing).await;
    w.finalize(&entry(data.len() as u64), &OPTS).await.unwrap();
    assert_eq!(fs::read(final_path(&e.root)).unwrap(), data);
}

#[tokio::test]
#[cfg(unix)]
async fn write_error_keeps_partial_and_no_final_file() {
    let e = env();
    let data = content(29);
    let cl = chunk_list(&data);
    let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    w.fail_write_at(2, 0);
    write_all(&mut w, &data, &cl, &[0, 1]).await;
    let written = w.bytes_written();
    let err = w.write_chunk(2, piece(&data, &cl, 2)).await.unwrap_err();
    assert_eq!(err.raw_os_error(), Some(errno::ENOSPC));
    // The failed write put nothing into the `.part`.
    assert_eq!(w.bytes_written(), written);
    assert!(part_path(&e.root).exists());
    assert!(!final_path(&e.root).exists());
    let p = e.index.lock().unwrap().partial(&rel()).unwrap().unwrap();
    assert_eq!(p.expected_hash, *blake3::hash(&data).as_bytes());
    assert_eq!(p.ranges.ranges.len(), 1);
    assert_eq!(p.ranges.ranges[0].offset, 0);
    assert_eq!(p.ranges.ranges[0].length, cl.chunks[2].offset);
    drop(w);
    assert!(!final_path(&e.root).exists());
}

/// The first write of a small file is all of it, so the `.part` gets its
/// size from that write. When it fails, at the start or part of the way,
/// the next one must give the `.part` its size: here it comes in pieces
/// and the last, all zeros, is left a hole.
#[tokio::test]
async fn a_failed_only_write_leaves_no_short_part() {
    let mut data = content(37)[..3000].to_vec();
    data.resize(6000, 0);
    let cl = chunk_list(&data);
    assert_eq!(cl.chunks.len(), 1);
    for in_pieces in [false, true] {
        for after in [0, 1000, 4000] {
            let e = env();
            let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
            w.set_sparse(true);
            w.fail_write_at(0, after);
            let failed = if in_pieces {
                w.write_piece(0, 0, bytes(&data)).await
            } else {
                w.write_chunk(0, &data).await
            };
            assert_eq!(failed.unwrap_err().kind(), std::io::ErrorKind::StorageFull);
            assert!(!w.is_open(), "kept a short .part open");
            // The write got that far, and nothing sized the file before it.
            assert_eq!(
                fs::metadata(part_path(&e.root)).unwrap().len(),
                after as u64
            );
            assert!(!final_path(&e.root).exists());

            w.write_piece(0, 0, bytes(&data[..3000])).await.unwrap();
            w.write_piece(0, 3000, bytes(&data[3000..])).await.unwrap();
            w.complete_held(0).await.unwrap();
            w.finalize(&entry(data.len() as u64), &OPTS).await.unwrap();
            assert!(
                fs::read(final_path(&e.root)).unwrap() == data,
                "in pieces: {in_pieces}, failed after {after} bytes"
            );
        }
    }
}

#[tokio::test]
async fn finalize_applies_mtime_and_mode() {
    let e = env();
    let data = content(31);
    let cl = chunk_list(&data);
    // An existing regular file at the destination is replaced atomically.
    fs::write(final_path(&e.root), b"old").unwrap();
    let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    write_all(&mut w, &data, &cl, &all(&cl)).await;
    let mut ent = entry(data.len() as u64);
    ent.mode = 0o100640;
    ent.mtime_sec = 1_234_567_890;
    ent.mtime_nsec = 500;
    w.finalize(&ent, &OPTS).await.unwrap();
    let m = fs::metadata(final_path(&e.root)).unwrap();
    // The mode half: Unix only, as Windows has no modes to apply.
    #[cfg(unix)]
    assert_eq!(mode_of(&m) & 0o7777, 0o640);
    assert_eq!(mtime_of(&m).0, 1_234_567_890);
    assert_eq!(mtime_of(&m).1, 500);
    assert_eq!(fs::read(final_path(&e.root)).unwrap(), data);
}

#[tokio::test]
async fn finalize_refuses_incomplete_and_directory_destination() {
    let e = env();
    let data = content(37);
    let cl = chunk_list(&data);
    let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    write_all(&mut w, &data, &cl, &[0]).await;
    let err = w
        .finalize(&entry(data.len() as u64), &OPTS)
        .await
        .unwrap_err();
    assert!(matches!(err, FinalizeError::Incomplete), "{err:?}");
    assert!(!final_path(&e.root).exists());

    fs::create_dir_all(final_path(&e.root).join("sub")).unwrap();
    let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    assert_eq!(
        w.missing_chunks(),
        (1..cl.chunks.len() as u32).collect::<Vec<_>>()
    );
    let missing = w.missing_chunks();
    write_all(&mut w, &data, &cl, &missing).await;
    let err = w
        .finalize(&entry(data.len() as u64), &OPTS)
        .await
        .unwrap_err();
    assert!(matches!(err, FinalizeError::Io(_)), "{err:?}");
    assert!(final_path(&e.root).join("sub").is_dir());
    assert!(part_path(&e.root).exists());
    assert!(e.index.lock().unwrap().partial(&rel()).unwrap().is_some());
}

#[tokio::test]
async fn partial_dir_and_copy_local() {
    let e = env();
    let data = content(41);
    let cl = chunk_list(&data);
    let src = e.root.join("src.bin");
    fs::write(&src, &data).unwrap();
    let pd = e.root.join(".partials");
    let pdir = irsync_engine::part_file::PartialDir::new(&pd);
    let mut w = FileWriter::open(&e.root, &rel(), &cl, Some(&pdir), e.index.clone()).unwrap();
    // A wrong source offset is caught by the hash check.
    let at = |p: &str| {
        irsync_engine::fs::safe::Beneath::new(&e.root, RelPath::new(p.as_bytes()).unwrap())
    };
    let src = at("src.bin");
    let err = w.copy_local(0, &src, 1).await.unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    // A source behind a symlinked directory is not read.
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("src.bin"), &data).unwrap();
    symlink(outside.path(), &e.root.join("lnk")).unwrap();
    let err = w.copy_local(0, &at("lnk/src.bin"), 0).await.unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
    for (idx, c) in cl.chunks.iter().enumerate() {
        w.copy_local(idx as u32, &src, c.offset).await.unwrap();
    }
    assert!(pd.join("dir/.irsync.f.bin.part").exists());
    w.finalize(&entry(data.len() as u64), &OPTS).await.unwrap();
    assert_eq!(fs::read(final_path(&e.root)).unwrap(), data);
    assert!(!pd.join("dir/.irsync.f.bin.part").exists());
}

#[tokio::test]
async fn missing_directory_is_created_when_the_writer_opens() {
    let e = env();
    let data = content(43);
    let cl = chunk_list(&data);
    let rel = RelPath::new(b"new/sub/f.bin").unwrap();
    let mut w = FileWriter::open(&e.root, &rel, &cl, None, e.index.clone()).unwrap();
    // The writer holds the file's directory from the start, so it is made
    // then; the `.part` waits for the first write.
    assert!(e.root.join("new/sub").is_dir());
    assert!(!e.root.join("new/sub/.irsync.f.bin.part").exists());
    write_all(&mut w, &data, &cl, &all(&cl)).await;
    assert!(e.root.join("new/sub/.irsync.f.bin.part").exists());
    w.finalize(&entry(data.len() as u64), &OPTS).await.unwrap();
    assert_eq!(fs::read(e.root.join("new/sub/f.bin")).unwrap(), data);
}

#[tokio::test]
#[cfg(unix)]
async fn read_only_mode_with_dir_dest_stays_resumable() {
    let e = env();
    let data = content(43);
    let cl = chunk_list(&data);
    fs::create_dir_all(final_path(&e.root)).unwrap();
    let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    write_all(&mut w, &data, &cl, &all(&cl)).await;
    let mut ent = entry(data.len() as u64);
    ent.mode = 0o100444;
    let err = w.finalize(&ent, &OPTS).await.unwrap_err();
    assert!(matches!(err, FinalizeError::Io(_)), "{err:?}");
    // The failure came after the read-only mode was applied: owner
    // read/write is restored on the `.part` before anything reopens it.
    let mode = mode_of(&fs::metadata(part_path(&e.root)).unwrap());
    assert_eq!(mode & 0o777, 0o644, "{mode:o}");
    let w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    assert!(w.missing_chunks().is_empty());
    // Even a .part left read-only by an older failure is reopened.
    drop(w);
    set_mode(&part_path(&e.root), 0o444).unwrap();
    let w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    assert!(w.missing_chunks().is_empty());
}

#[tokio::test]
async fn record_covering_part_of_a_chunk_does_not_adopt_it() {
    let e = env();
    let data = content(47);
    let cl = chunk_list(&data);
    let c1 = &cl.chunks[1];
    // The one byte of chunk 1 the record does not cover is wrong on disk.
    let mut on_disk = data.clone();
    on_disk[(c1.offset + u64::from(c1.len) - 1) as usize] ^= 0xFF;
    fs::write(part_path(&e.root), &on_disk).unwrap();
    let ranges = irsync_proto::index::v1::RangeSet {
        ranges: vec![irsync_proto::index::v1::Range {
            offset: 0,
            length: c1.offset + u64::from(c1.len) - 1,
        }],
    };
    e.index
        .lock()
        .unwrap()
        .put_partial(
            &rel(),
            &irsync_engine::index::Partial {
                expected_hash: *blake3::hash(&data).as_bytes(),
                size: data.len() as u64,
                ranges,
                held: Vec::new(),
                updated_at: 0,
            },
        )
        .unwrap();
    // Chunk 1 is asked for again. The chunks past it are whole on disk, and
    // the check past the record keeps them (#734).
    let w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    assert_eq!(w.missing_chunks(), [1]);
}

#[tokio::test]
async fn wrong_length_chunk_is_rejected() {
    let e = env();
    let data = content(53);
    let cl = chunk_list(&data);
    let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    let p = piece(&data, &cl, 0);
    let err = w.write_chunk(0, &p[..p.len() - 1]).await.unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    assert_eq!(w.missing_chunks(), all(&cl));
}

#[tokio::test]
async fn oversized_chunk_in_list_is_rejected() {
    let e = env();
    let data = vec![7u8; 2 * 1024 * 1024];
    // One 2 MiB "chunk": tiles the file, but exceeds the 1 MiB maximum.
    let hash = *blake3::hash(&data).as_bytes();
    let cl = FileDigest {
        size: data.len() as u64,
        hash,
        chunks: vec![ChunkRecord {
            offset: 0,
            len: data.len() as u32,
            hash,
        }],
    };
    let err = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone())
        .err()
        .expect("oversized chunk must be refused");
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    assert!(!part_path(&e.root).exists());
}

#[tokio::test]
async fn symlink_at_destination_is_replaced_and_target_untouched() {
    let e = env();
    let data = content(59);
    let cl = chunk_list(&data);
    let target = e.root.join("target.txt");
    fs::write(&target, b"keep me").unwrap();
    symlink(&target, &final_path(&e.root)).unwrap();
    let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    write_all(&mut w, &data, &cl, &all(&cl)).await;
    w.finalize(&entry(data.len() as u64), &OPTS).await.unwrap();
    let m = fs::symlink_metadata(final_path(&e.root)).unwrap();
    assert!(m.file_type().is_file());
    assert_eq!(fs::read(final_path(&e.root)).unwrap(), data);
    assert_eq!(fs::read(&target).unwrap(), b"keep me");
}

#[tokio::test]
async fn zero_size_file_finalizes_empty() {
    let e = env();
    let cl = chunk_list(b"");
    assert!(cl.chunks.is_empty());
    let w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    assert!(w.missing_chunks().is_empty());
    w.finalize(&entry(0), &OPTS).await.unwrap();
    assert_eq!(fs::read(final_path(&e.root)).unwrap(), b"");
    assert!(!part_path(&e.root).exists());
}

/// Random data with an 18 MiB zero run in the middle: at least 16 MiB of it
/// falls in whole zero chunks (FastCDC max is 1 MiB). APFS on a FileVault
/// volume zero-fills holes under 16 MiB on writeback.
fn with_zero_run() -> Vec<u8> {
    let mut data = content(5);
    data.extend(std::iter::repeat_n(0u8, 18 * 1024 * 1024));
    data.extend(content(6));
    data
}

#[tokio::test]
#[cfg(unix)]
async fn sparse_skips_zero_chunks_of_a_fresh_part() {
    let e = env();
    let data = with_zero_run();
    let cl = chunk_list(&data);
    let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    w.set_sparse(true);
    write_all(&mut w, &data, &cl, &all(&cl)).await;
    w.finalize(&entry(data.len() as u64), &OPTS).await.unwrap();
    assert!(fs::read(final_path(&e.root)).unwrap() == data);
    let m = fs::metadata(final_path(&e.root)).unwrap();
    assert!(
        blocks_of(&m) * 512 < data.len() as u64 - 1024 * 1024,
        "zero run was written: {} bytes allocated",
        blocks_of(&m) * 512
    );
}

#[tokio::test]
async fn sparse_never_leaves_stale_bytes_of_an_old_part() {
    // A `.part` from a different expected file (no record): its bytes lie
    // where the new file has zero chunks, so those must still be written.
    let e = env();
    let data = with_zero_run();
    let stale = content(99).repeat(3);
    fs::write(part_path(&e.root), &stale).unwrap();
    let cl = chunk_list(&data);
    let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    w.set_sparse(true);
    let missing = w.missing_chunks();
    write_all(&mut w, &data, &cl, &missing).await;
    w.finalize(&entry(data.len() as u64), &OPTS).await.unwrap();
    assert!(fs::read(final_path(&e.root)).unwrap() == data);
}

/// A file that arrives in one write is not sized first. One that another
/// writer left longer bytes of, after this writer looked, still is: in a
/// piece, and as a whole chunk.
#[tokio::test]
async fn a_file_in_one_write_drops_a_longer_old_part() {
    for pieces in [true, false] {
        let e = env();
        let data = content(5)[..5000].to_vec();
        let cl = chunk_list(&data);
        assert_eq!(cl.chunks.len(), 1);
        let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
        assert!(!w.is_open());
        fs::write(part_path(&e.root), content(6)).unwrap();
        if pieces {
            w.write_piece(0, 0, bytes(&data)).await.unwrap();
            w.complete_held(0).await.unwrap();
        } else {
            w.write_chunk(0, &data).await.unwrap();
        }
        w.finalize(&entry(data.len() as u64), &OPTS).await.unwrap();
        assert!(fs::read(final_path(&e.root)).unwrap() == data);
    }
}

/// Polls `f` once and hands it back unless that finished it.
fn poll_once<F: std::future::Future + Unpin>(f: &mut F) -> Option<F::Output> {
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    match std::pin::Pin::new(f).poll(&mut cx) {
        std::task::Poll::Ready(v) => Some(v),
        std::task::Poll::Pending => None,
    }
}

/// Keeps tokio's only blocking thread busy until dropped, so a step handed
/// to a blocking thread cannot finish, however quick it is.
struct BlockingPlug {
    _release: std::sync::mpsc::Sender<()>,
}

impl BlockingPlug {
    async fn new() -> Self {
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let (started, on_start) = tokio::sync::oneshot::channel();
        tokio::task::spawn_blocking(move || {
            started.send(()).unwrap();
            let _ = wait.recv();
        });
        on_start.await.unwrap();
        Self { _release: release }
    }
}

/// A small file is handed to a blocking thread twice: to be written and to
/// be placed. Checking it needs no thread of its own (#451). With
/// `--fsync` the verify step does. The runtime has one blocking thread,
/// kept busy across the checks, so they do not depend on timing (#999).
#[test]
fn a_file_in_one_piece_is_checked_without_another_thread() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        for sync in [false, true] {
            let e = env();
            let data = content(5)[..5000].to_vec();
            let cl = chunk_list(&data);
            let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
            w.set_sync(sync);
            w.write_piece(0, 0, bytes(&data)).await.unwrap();
            let plug = BlockingPlug::new().await;
            poll_once(&mut Box::pin(w.complete_held(0)))
                .expect("the chunk was checked by the write")
                .unwrap();
            let mut verify = Box::pin(w.verify());
            let first = poll_once(&mut verify);
            assert_eq!(
                first.is_none(),
                sync,
                "flushed off-thread only with --fsync"
            );
            drop(plug);
            let v = match first {
                Some(v) => v,
                None => verify.await,
            };
            v.unwrap()
                .commit(&entry(data.len() as u64), &OPTS)
                .await
                .unwrap();
            assert!(fs::read(final_path(&e.root)).unwrap() == data);
        }
    });
}

/// A chunk that came in one piece and does not match its hash is refused
/// and asked for again; the right bytes are then taken. With and without
/// memory to keep the piece in.
#[tokio::test]
async fn a_wrong_chunk_in_one_piece_is_refused_and_sent_again() {
    for budget in [1 << 20, 0] {
        let e = env();
        let data = content(5)[..5000].to_vec();
        let cl = chunk_list(&data);
        let mut wrong = data.clone();
        wrong[4000] ^= 1;
        let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
        w.set_piece_budget(PieceBudget::new(budget));
        w.write_piece(0, 0, bytes(&wrong)).await.unwrap();
        let err = w.complete_held(0).await.unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert_eq!(w.missing_chunks(), [0]);
        w.write_piece(0, 0, bytes(&data)).await.unwrap();
        w.complete_held(0).await.unwrap();
        w.finalize(&entry(data.len() as u64), &OPTS).await.unwrap();
        assert!(fs::read(final_path(&e.root)).unwrap() == data);
    }
}

/// A sparse file of zeros only, in one piece: nothing is written, so the
/// `.part` must get its size some other way.
#[tokio::test]
async fn a_sparse_file_of_one_zero_piece_gets_its_size() {
    let e = env();
    let data = vec![0u8; 5000];
    let cl = chunk_list(&data);
    let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    w.set_sparse(true);
    w.write_piece(0, 0, bytes(&data)).await.unwrap();
    w.complete_held(0).await.unwrap();
    assert_eq!(w.bytes_written(), 0);
    w.finalize(&entry(data.len() as u64), &OPTS).await.unwrap();
    assert!(fs::read(final_path(&e.root)).unwrap() == data);
}

#[tokio::test]
#[cfg(unix)]
async fn part_symlink_is_refused() {
    let e = env();
    let data = content(71);
    let cl = chunk_list(&data);
    // A symlink planted at the `.part` name, to an existing file and to a
    // name that does not exist yet: the writer must neither write through
    // it, chmod its target, nor create the target.
    let target = e.root.join("victim.txt");
    fs::write(&target, b"keep me").unwrap();
    set_mode(&target, 0o640).unwrap();
    symlink(&target, &part_path(&e.root)).unwrap();
    let err = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone())
        .err()
        .expect("open through a symlinked .part must fail");
    assert!(err.to_string().contains("symlink"), "{err}");
    assert_eq!(fs::read(&target).unwrap(), b"keep me");
    assert_eq!(mode_of(&fs::metadata(&target).unwrap()) & 0o7777, 0o640);
    assert!(!final_path(&e.root).exists());

    fs::remove_file(part_path(&e.root)).unwrap();
    let absent = e.root.join("created-through-link");
    symlink(&absent, &part_path(&e.root)).unwrap();
    assert!(FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).is_err());
    assert!(fs::symlink_metadata(&absent).is_err());
    assert!(fs::symlink_metadata(part_path(&e.root))
        .unwrap()
        .file_type()
        .is_symlink());
}

#[tokio::test]
#[cfg(unix)]
async fn part_that_is_not_a_regular_file_is_refused() {
    let e = env();
    let data = content(73);
    let cl = chunk_list(&data);
    mkfifo(&part_path(&e.root), 0o700).unwrap();
    let err = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone())
        .err()
        .expect("a FIFO at the .part name must be refused");
    assert!(err.to_string().contains("not a regular file"), "{err}");
}

#[tokio::test]
async fn part_swapped_before_rename_is_not_placed() {
    let e = env();
    let data = content(79);
    let cl = chunk_list(&data);
    let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    write_all(&mut w, &data, &cl, &all(&cl)).await;
    // Someone replaces the `.part` path while the writer holds the file.
    fs::remove_file(part_path(&e.root)).unwrap();
    fs::write(part_path(&e.root), b"unverified bytes").unwrap();
    let err = w
        .finalize(&entry(data.len() as u64), &OPTS)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("replaced"), "{err}");
    assert!(!final_path(&e.root).exists());
    assert_eq!(fs::read(part_path(&e.root)).unwrap(), b"unverified bytes");
}

#[tokio::test]
async fn temp_named_destination_is_refused() {
    let e = env();
    let data = content(83);
    let cl = chunk_list(&data);
    for name in [&b"dir/.irsync.x.part"[..], b"dir/.irsync.x.tmp"] {
        let rel = RelPath::new(name).unwrap();
        assert!(FileWriter::open(&e.root, &rel, &cl, None, e.index.clone()).is_err());
    }
    assert_eq!(fs::read_dir(e.root.join("dir")).unwrap().count(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn second_writer_waits_and_never_takes_a_placed_file() {
    let e = env();
    let data = content(89);
    let cl = chunk_list(&data);
    let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    // The first write creates and locks the `.part`; a second writer on
    // the same .part then waits for the lock...
    w.write_chunk(0, piece(&data, &cl, 0)).await.unwrap();
    let (root, cl2, index) = (e.root.clone(), cl.clone(), e.index.clone());
    let second =
        tokio::task::spawn_blocking(move || FileWriter::open(&root, &rel(), &cl2, None, index));
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert!(!second.is_finished(), "the second writer must wait");
    // ...while the first finishes; it then gets a fresh .part, never the
    // file the first one renamed into place.
    write_all(&mut w, &data, &cl, &all(&cl)).await;
    w.finalize(&entry(data.len() as u64), &OPTS).await.unwrap();
    let w2 = second.await.unwrap().unwrap();
    assert_eq!(w2.missing_chunks().len(), cl.chunks.len());
    assert_eq!(fs::read(final_path(&e.root)).unwrap(), data);
    drop(w2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn busy_part_waits_for_previous_holder() {
    let e = env();
    let data = content(97);
    let cl = chunk_list(&data);
    let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    w.write_chunk(0, piece(&data, &cl, 0)).await.unwrap();
    // The previous connection's writer (e.g. a finalize that outlived it)
    // lets go after 2 s.
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        drop(w);
    });
    let start = std::time::Instant::now();
    let (root, index) = (e.root.clone(), e.index.clone());
    let w2 = tokio::task::spawn_blocking(move || FileWriter::open(&root, &rel(), &cl, None, index))
        .await
        .unwrap()
        .expect("the second writer gets the .part once the first lets go");
    let waited = start.elapsed();
    assert!(
        waited >= std::time::Duration::from_millis(1500),
        "{waited:?}"
    );
    assert!(waited < std::time::Duration::from_secs(3), "{waited:?}");
    drop(w2);
}

mod temp_names {
    use irsync_engine::fs::temp_name::{is_temp_name, temp_name, NAME_MAX};

    #[test]
    fn short_names_are_wrapped_verbatim() {
        assert_eq!(temp_name(b"f.bin", b".part"), b".irsync.f.bin.part");
        assert_eq!(temp_name(b"f.bin", b".tmp"), b".irsync.f.bin.tmp");
    }

    #[test]
    fn longest_plain_form_is_kept() {
        let name = vec![b'a'; NAME_MAX - ".irsync.".len() - ".part".len()];
        let t = temp_name(&name, b".part");
        assert_eq!(t.len(), NAME_MAX);
        assert_eq!(&t[8..8 + name.len()], &name[..]);
        let name = vec![b'a'; NAME_MAX - ".irsync.".len() - ".tmp".len()];
        let t = temp_name(&name, b".tmp");
        assert_eq!(t.len(), NAME_MAX);
        assert_eq!(&t[8..8 + name.len()], &name[..]);
    }

    #[test]
    fn long_names_are_shortened_to_fit_and_stay_distinct() {
        for suffix in [&b".part"[..], &b".tmp"[..]] {
            for len in [NAME_MAX - 12, NAME_MAX - 1, NAME_MAX] {
                let mut a = vec![b'x'; len];
                let mut b = a.clone();
                *a.last_mut().unwrap() = b'1';
                *b.last_mut().unwrap() = b'2';
                let (ta, tb) = (temp_name(&a, suffix), temp_name(&b, suffix));
                assert_eq!(ta.len(), NAME_MAX, "len {len} {suffix:?}");
                assert!(ta.starts_with(b".irsync."));
                assert!(ta.ends_with(suffix));
                assert!(is_temp_name(&ta));
                assert_ne!(ta, tb, "names differing only past the cut must not collide");
                assert!(
                    ta.windows(NAME_MAX - 12 - 40).any(|w| w == &a[..w.len()]),
                    "prefix kept"
                );
            }
        }
    }

    #[test]
    fn shortening_is_deterministic() {
        let name = [0xC3u8, 0xA9].repeat(127);
        assert_eq!(temp_name(&name, b".part"), temp_name(&name, b".part"));
    }

    #[test]
    fn utf8_names_are_cut_on_a_character_boundary() {
        // 127 x "é" (2 bytes) + "a" = 255 bytes of valid UTF-8.
        let mut name = "é".repeat(127).into_bytes();
        name.push(b'a');
        assert_eq!(name.len(), NAME_MAX);
        let t = temp_name(&name, b".part");
        assert!(t.len() <= NAME_MAX);
        assert!(std::str::from_utf8(&t).is_ok(), "{t:?}");
    }

    /// A Windows name with a lone surrogate is WTF-8, not UTF-8. A cut
    /// inside its three bytes would leave a name the system cannot hold.
    #[test]
    fn names_with_a_lone_surrogate_are_cut_on_a_character_boundary() {
        let lone = [0xEDu8, 0xA0, 0x80];
        for lead in [222, 223, 224, 225] {
            let mut name = vec![b'a'; lead];
            name.extend_from_slice(&lone.repeat(10));
            assert!(name.len() <= NAME_MAX);
            let t = temp_name(&name, b".part");
            assert!(t.len() <= NAME_MAX);
            let kept = &t[".irsync.".len()..t.len() - "~".len() - 16 - ".part".len()];
            assert!(name.starts_with(kept), "lead {lead}");
            assert_eq!(
                (kept.len() - lead) % 3,
                0,
                "lead {lead}: cut inside a character"
            );
            assert_eq!(t[".irsync.".len() + kept.len()], b'~');
        }
    }

    #[test]
    fn non_utf8_names_are_cut_bytewise() {
        let name = vec![0xFFu8; NAME_MAX];
        let t = temp_name(&name, b".part");
        assert_eq!(t.len(), NAME_MAX);
        assert!(is_temp_name(&t));
    }
}

#[tokio::test]
async fn finalize_does_not_read_the_part_file_back() {
    let e = env();
    let data = content(13);
    let cl = chunk_list(&data);
    let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    write_all(&mut w, &data, &cl, &all(&cl)).await;
    // Every byte was verified in memory and the whole-file hash is folded
    // from those bytes: a byte changed on disk behind the writer's back is
    // not noticed (rsync's guarantee too), and there is no second full pass.
    let f = fs::OpenOptions::new()
        .write(true)
        .open(part_path(&e.root))
        .unwrap();
    irsync_engine::platform::write_all_at(&f, &[data[100] ^ 0xFF], 100).unwrap();
    drop(f);
    w.finalize(&entry(data.len() as u64), &OPTS).await.unwrap();
    let placed = fs::read(final_path(&e.root)).unwrap();
    assert_eq!(placed[100], data[100] ^ 0xFF);
    assert_eq!(placed.len(), data.len());
}

/// A temp root under `target/`, where the filesystem may support reflinks
/// (`/tmp` is usually tmpfs, which does not).
fn env_in_target() -> Env {
    let base = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"));
    fs::create_dir_all(base).unwrap();
    let tmp =
        irsync_engine::platform::testdir::until_test_ends(tempfile::tempdir_in(base).unwrap());
    let root = tmp.path().join("root");
    let state = tmp.path().join("state");
    fs::create_dir_all(root.join("dir")).unwrap();
    fs::create_dir_all(&state).unwrap();
    let index = Index::open(&state, &root).unwrap().into_handle();
    Env {
        _tmp: tmp,
        root,
        index,
    }
}

/// Whether `dir`'s filesystem clones files (`FICLONE`); tests that need it
/// skip otherwise.
fn reflinks(dir: &Path) -> bool {
    fs::write(dir.join(".probe-a"), b"probe").unwrap();
    // Open for reading: FICLONE refuses a write-only source (EBADF), which
    // would read as "cannot clone" on every filesystem.
    let a = fs::File::open(dir.join(".probe-a")).unwrap();
    let b = fs::File::create(dir.join(".probe-b")).unwrap();
    let ok = irsync_engine::part_file::reflink(&a, &b).is_ok();
    let _ = fs::remove_file(dir.join(".probe-a"));
    let _ = fs::remove_file(dir.join(".probe-b"));
    if !ok {
        eprintln!("skipping: {} does not support reflinks", dir.display());
    }
    ok
}

fn clone_source<'a>(
    file: &'a fs::File,
    digest: &'a FileDigest,
) -> irsync_engine::part_file::CloneSource<'a> {
    irsync_engine::part_file::CloneSource { file, digest }
}

#[tokio::test]
async fn clone_of_the_old_file_adopts_its_unchanged_chunks_without_writing_them() {
    let e = env_in_target();
    if !reflinks(&e.root) {
        return;
    }
    let old = content(61);
    let old_cl = chunk_list(&old);
    let mut new = old.clone();
    let changed = 1usize;
    let c = &old_cl.chunks[changed];
    new[c.offset as usize + 10] ^= 0xFF;
    let cl = chunk_list(&new);
    assert_eq!(cl.chunks.len(), old_cl.chunks.len());
    fs::write(final_path(&e.root), &old).unwrap();
    let old_file = fs::File::open(final_path(&e.root)).unwrap();
    let mut w = FileWriter::open_from(
        &e.root,
        &rel(),
        &cl,
        None,
        e.index.clone(),
        Default::default(),
        None,
        Some(clone_source(&old_file, &old_cl)),
    )
    .unwrap();
    assert!(w.cloned());
    // Every chunk the old file holds at the same offset is verified in place.
    assert_eq!(w.missing_chunks(), vec![changed as u32]);
    assert_eq!(w.bytes_written(), 0);
    w.write_chunk(changed as u32, piece(&new, &cl, changed))
        .await
        .unwrap();
    assert_eq!(w.bytes_written(), u64::from(cl.chunks[changed].len));
    let before = file_id(&final_path(&e.root)).unwrap().1;
    w.finalize(&entry(new.len() as u64), &OPTS).await.unwrap();
    assert_eq!(fs::read(final_path(&e.root)).unwrap(), new);
    assert_ne!(file_id(&final_path(&e.root)).unwrap().1, before);
    assert!(!part_path(&e.root).exists());
}

#[tokio::test]
async fn clone_is_skipped_when_a_part_already_holds_progress() {
    let e = env_in_target();
    if !reflinks(&e.root) {
        return;
    }
    let data = content(62);
    let cl = chunk_list(&data);
    fs::write(final_path(&e.root), content(63)).unwrap();
    let old_file = fs::File::open(final_path(&e.root)).unwrap();
    let old_cl = chunk_list(&content(63));
    {
        let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
        write_all(&mut w, &data, &cl, &[0]).await;
    }
    let w = FileWriter::open_from(
        &e.root,
        &rel(),
        &cl,
        None,
        e.index.clone(),
        Default::default(),
        None,
        Some(clone_source(&old_file, &old_cl)),
    )
    .unwrap();
    assert!(!w.cloned());
    assert_eq!(
        w.missing_chunks(),
        (1..cl.chunks.len() as u32).collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn clone_that_the_filesystem_refuses_falls_back_to_an_empty_part() {
    // The default temp dir is usually tmpfs, which cannot clone: nothing
    // may depend on the clone, and a refused one costs only the attempt.
    let e = env();
    let supported = reflinks(&e.root);
    let old = content(64);
    let old_cl = chunk_list(&old);
    let mut new = old.clone();
    new[5] ^= 1;
    let cl = chunk_list(&new);
    fs::write(final_path(&e.root), &old).unwrap();
    let old_file = fs::File::open(final_path(&e.root)).unwrap();
    let mut w = FileWriter::open_from(
        &e.root,
        &rel(),
        &cl,
        None,
        e.index.clone(),
        Default::default(),
        None,
        Some(clone_source(&old_file, &old_cl)),
    )
    .unwrap();
    assert_eq!(w.cloned(), supported);
    if !supported {
        assert_eq!(w.missing_chunks(), all(&cl));
    }
    let missing = w.missing_chunks();
    write_all(&mut w, &new, &cl, &missing).await;
    w.finalize(&entry(new.len() as u64), &OPTS).await.unwrap();
    assert_eq!(fs::read(final_path(&e.root)).unwrap(), new);
}

#[tokio::test]
async fn open_inplace_adopts_the_old_chunks_and_finalizes_without_a_rename() {
    let e = env();
    let old = content(71);
    let old_cl = chunk_list(&old);
    let mut new = old.clone();
    let changed = 2usize;
    new[old_cl.chunks[changed].offset as usize + 3] ^= 0xFF;
    let cl = chunk_list(&new);
    assert_eq!(cl.chunks.len(), old_cl.chunks.len());
    fs::write(final_path(&e.root), &old).unwrap();
    let old_file = fs::File::open(final_path(&e.root)).unwrap();
    let ino = file_id(&final_path(&e.root)).unwrap().1;
    let mut w = FileWriter::open_inplace(
        &e.root,
        &rel(),
        &cl,
        e.index.clone(),
        Default::default(),
        None,
        clone_source(&old_file, &old_cl),
    )
    .unwrap();
    assert_eq!(w.missing_chunks(), vec![changed as u32]);
    assert!(!part_path(&e.root).exists());
    w.write_chunk(changed as u32, piece(&new, &cl, changed))
        .await
        .unwrap();
    assert_eq!(w.bytes_written(), u64::from(cl.chunks[changed].len));
    w.finalize(&entry(new.len() as u64), &OPTS).await.unwrap();
    assert_eq!(fs::read(final_path(&e.root)).unwrap(), new);
    assert_eq!(file_id(&final_path(&e.root)).unwrap().1, ino);
    assert!(e.index.lock().unwrap().partial(&rel()).unwrap().is_none());
}

#[tokio::test]
async fn open_inplace_shrinks_the_file_only_at_finalize() {
    // Bytes above the new size may still be the source of forward copies:
    // the file keeps its old length until every chunk is in.
    let e = env();
    let old = content(72);
    let old_cl = chunk_list(&old);
    let new = old[..1024 * 1024].to_vec();
    let cl = chunk_list(&new);
    fs::write(final_path(&e.root), &old).unwrap();
    let old_file = fs::File::open(final_path(&e.root)).unwrap();
    let mut w = FileWriter::open_inplace(
        &e.root,
        &rel(),
        &cl,
        e.index.clone(),
        Default::default(),
        None,
        clone_source(&old_file, &old_cl),
    )
    .unwrap();
    assert_eq!(
        fs::metadata(final_path(&e.root)).unwrap().len(),
        old.len() as u64
    );
    let missing = w.missing_chunks();
    write_all(&mut w, &new, &cl, &missing).await;
    w.finalize(&entry(new.len() as u64), &OPTS).await.unwrap();
    assert_eq!(fs::read(final_path(&e.root)).unwrap(), new);
}

#[tokio::test]
async fn open_inplace_refuses_a_destination_that_is_not_the_hashed_file() {
    let e = env();
    let old = content(73);
    let old_cl = chunk_list(&old);
    fs::write(final_path(&e.root), &old).unwrap();
    let other = e.root.join("other.bin");
    fs::write(&other, &old).unwrap();
    let other_file = fs::File::open(&other).unwrap();
    let err = FileWriter::open_inplace(
        &e.root,
        &rel(),
        &old_cl,
        e.index.clone(),
        Default::default(),
        None,
        clone_source(&other_file, &old_cl),
    )
    .err()
    .expect("another inode at the destination must be refused");
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
}

#[tokio::test]
async fn fresh_writer_creates_the_part_only_on_its_first_chunk() {
    let e = env();
    let data = content(47);
    let cl = chunk_list(&data);
    let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    // Nothing on disk until there is something to write: a file waiting
    // for the sender's stream holds no descriptor.
    assert!(
        !part_path(&e.root).exists(),
        "fresh .part opened before any data"
    );
    assert_eq!(w.missing_chunks().len(), cl.chunks.len());
    w.write_chunk(0, piece(&data, &cl, 0)).await.unwrap();
    assert!(part_path(&e.root).exists());
    let missing = w.missing_chunks();
    write_all(&mut w, &data, &cl, &missing).await;
    w.finalize(&entry(data.len() as u64), &OPTS).await.unwrap();
    assert_eq!(fs::read(final_path(&e.root)).unwrap(), data);
    assert!(!part_path(&e.root).exists());
}

#[tokio::test]
async fn fresh_empty_file_is_placed_without_a_chunk() {
    let e = env();
    let cl = chunk_list(b"");
    assert!(cl.chunks.is_empty());
    let w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    assert!(w.missing_chunks().is_empty());
    w.finalize(&entry(0), &OPTS).await.unwrap();
    assert_eq!(fs::metadata(final_path(&e.root)).unwrap().len(), 0);
    assert!(!part_path(&e.root).exists());
}

/// The time trigger counts from the first chunk not yet persisted, not from
/// opening: a file whose data arrives late, but in one go, never writes a
/// partial record (each one is three index writes under the index lock).
// The persist interval reads tokio's clock, so the test skips ahead on the
// paused clock instead of waiting it out.
#[tokio::test(start_paused = true)]
async fn a_late_first_chunk_does_not_persist_a_record() {
    let e = env();
    let data = content(11);
    let cl = chunk_list(&data);
    assert!(cl.chunks.len() >= 2, "want several chunks");
    let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    tokio::time::advance(std::time::Duration::from_millis(2_100)).await;
    write_all(&mut w, &data, &cl, &[0]).await;
    assert!(e.index.lock().unwrap().partial(&rel()).unwrap().is_none());
    // Progress left unpersisted for the interval is recorded at the next chunk.
    tokio::time::advance(std::time::Duration::from_millis(2_100)).await;
    write_all(&mut w, &data, &cl, &[1]).await;
    let p = e.index.lock().unwrap().partial(&rel()).unwrap().unwrap();
    assert_eq!(p.size, data.len() as u64);
}

/// `--fsync` is opt-in, as in rsync: without `set_sync` finalize flushes
/// nothing, with it the flush is timed.
#[tokio::test]
async fn finalize_flushes_only_when_asked() {
    use irsync_engine::side::Side;
    use irsync_engine::telemetry::meter::{Counter, Meter};
    use irsync_engine::telemetry::Role;
    for sync in [false, true] {
        let e = env();
        let data = content(5);
        let cl = chunk_list(&data);
        let meter = Meter::new(Side::Client, Role::Receiver, None, true);
        let mut w = FileWriter::open_tracked(
            &e.root,
            &rel(),
            &cl,
            None,
            e.index.clone(),
            Default::default(),
            Some(meter.clone()),
        )
        .unwrap();
        if sync {
            w.set_sync(true);
        }
        write_all(&mut w, &data, &cl, &all(&cl)).await;
        w.finalize(&entry(data.len() as u64), &OPTS).await.unwrap();
        assert_eq!(fs::read(final_path(&e.root)).unwrap(), data);
        let flushed = meter.usage().count(Counter::FsyncNanos);
        assert_eq!(flushed > 0, sync, "sync {sync}: {flushed} ns flushing");
    }
}

/// Until a file is placed, its `.part` is for the owner only: the content
/// may belong in a file other users must not read. Placed without `-p`, it
/// gets the mode any new file gets; with `-p`, the sender's. Unix only:
/// Windows has no modes.
#[cfg(unix)]
#[tokio::test]
async fn part_file_is_private_until_placed() {
    let e = env();
    let data = content(57);
    let cl = chunk_list(&data);
    // What this process's umask gives a new file.
    let probe = e.root.join("probe");
    fs::write(&probe, b"").unwrap();
    let default = mode_of(&fs::metadata(&probe).unwrap()) & 0o7777;
    assert_eq!(irsync_engine::fs::meta::default_file_mode(), default);

    for (perms, sent, want) in [(false, 0o100640, default), (true, 0o100640, 0o640)] {
        let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
        write_all(&mut w, &data, &cl, &all(&cl)).await;
        let mode = mode_of(&fs::metadata(part_path(&e.root)).unwrap());
        assert_eq!(mode & 0o7777, 0o600, "{mode:o}");
        let mut ent = entry(data.len() as u64);
        ent.mode = sent;
        let opts = ApplyOpts { perms, ..OPTS };
        w.finalize(&ent, &opts).await.unwrap();
        let mode = mode_of(&fs::metadata(final_path(&e.root)).unwrap());
        assert_eq!(mode & 0o7777, want, "perms={perms}: {mode:o}");
        fs::remove_file(final_path(&e.root)).unwrap();
    }
}

/// The index names every file of the tree and its hashes: its directory is
/// for the owner only, also one that an older build left open.
#[test]
#[cfg(unix)]
fn index_directory_is_private() {
    let tmp = irsync_engine::platform::testdir::until_test_ends(tempfile::tempdir().unwrap());
    let (root, state) = (tmp.path().join("root"), tmp.path().join("state"));
    fs::create_dir_all(&root).unwrap();
    let mode = |p: &Path| mode_of(&fs::metadata(p).unwrap()) & 0o7777;
    drop(Index::open(&state, &root).unwrap());
    assert_eq!(mode(&state), 0o700);
    assert_eq!(mode(&state.join("index")), 0o700);
    set_mode(&state.join("index"), 0o755).unwrap();
    drop(Index::open(&state, &root).unwrap());
    assert_eq!(mode(&state.join("index")), 0o700);
}

/// The chunker cuts no chunk shorter than its minimum, except a file's
/// last. A list from the other side with tiny chunks is refused.
#[test]
fn chunk_list_with_tiny_chunks_is_refused() {
    let e = env();
    let data = content(71);
    let mut cl = chunk_list(&data);
    assert!(cl.chunks.len() >= 2, "the test needs more than one chunk");
    // An honest list opens.
    FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    // Split the first chunk into one byte and the rest.
    let first = cl.chunks[0];
    let mut rest = first;
    rest.offset = 1;
    rest.len = first.len - 1;
    let mut one = first;
    one.len = 1;
    cl.chunks.splice(0..1, [one, rest]);
    let err = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone())
        .err()
        .expect("a list with a one-byte chunk opened");
    assert!(
        err.to_string().contains("shorter than the minimum"),
        "{err}"
    );
}

fn names_in(dir: &Path) -> Vec<std::ffi::OsString> {
    let mut names: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    names.sort();
    names
}

/// The file's directory is swapped for a link out of the tree after the
/// writer was opened (a second session of the same peer can do that).
/// Nothing is created out there: not the `.part`, not a directory.
/// On Windows the writer holds the directory open, so removing it leaves
/// the writer a directory being deleted, and the create in it fails with
/// error 303 rather than on the link.
#[tokio::test]
async fn a_directory_swapped_for_a_link_gets_no_part_file() {
    let e = env();
    let outside = tempfile::tempdir().unwrap();
    let data = content(81);
    let cl = chunk_list(&data);
    let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    fs::remove_dir(e.root.join("dir")).unwrap();
    symlink(outside.path(), &e.root.join("dir")).unwrap();
    let err = w.write_chunk(0, piece(&data, &cl, 0)).await.unwrap_err();
    let err = format!("{err:?}");
    let being_deleted = cfg!(windows) && err.contains("code: 303");
    assert!(err.contains("symlink") || being_deleted, "{err}");
    assert!(names_in(outside.path()).is_empty());
}

/// The directory is moved away after the data is written, and a link out
/// of the tree put at its name. The file is placed in the directory it was
/// written for, now under its new name, and nothing goes where the link
/// leads: the writer holds the directory it reached without a symlink and
/// works from it (see "Symlinks in the destination" in the threat model).
/// Windows refuses to rename a directory that holds an open file, so there
/// the `.part` is kept in a partial dir elsewhere below the root, and the
/// destination's directory is free to be moved.
#[tokio::test]
async fn a_directory_moved_mid_file_keeps_the_file_in_it() {
    let e = env();
    let outside = tempfile::tempdir().unwrap();
    let data = content(83);
    let cl = chunk_list(&data);
    #[cfg(unix)]
    let pd = None;
    #[cfg(windows)]
    let pd = Some(irsync_engine::part_file::PartialDir::new(Path::new("p")));
    let mut w = FileWriter::open(&e.root, &rel(), &cl, pd.as_ref(), e.index.clone()).unwrap();
    write_all(&mut w, &data, &cl, &all(&cl)).await;
    fs::rename(e.root.join("dir"), e.root.join("moved")).unwrap();
    symlink(outside.path(), &e.root.join("dir")).unwrap();
    w.finalize(&entry(data.len() as u64), &OPTS).await.unwrap();
    assert_eq!(fs::read(e.root.join("moved/f.bin")).unwrap(), data);
    assert!(names_in(outside.path()).is_empty());
}

/// A relative partial dir is a path below the root like any other: a link
/// at its name is not followed, so no `.part` and no directory is made
/// where it leads.
#[tokio::test]
async fn a_partial_dir_that_is_a_link_is_not_followed() {
    let e = env();
    let outside = tempfile::tempdir().unwrap();
    symlink(outside.path(), &e.root.join("p")).unwrap();
    let data = content(85);
    let cl = chunk_list(&data);
    let pd = irsync_engine::part_file::PartialDir::new(Path::new("p"));
    let opened = FileWriter::open(&e.root, &rel(), &cl, Some(&pd), e.index.clone());
    let failed = match opened {
        Err(_) => true,
        Ok(mut w) => w.write_chunk(0, piece(&data, &cl, 0)).await.is_err(),
    };
    assert!(failed, "the write went through the link");
    assert!(names_in(outside.path()).is_empty());
    assert!(!final_path(&e.root).exists());
}

/// A chunk whose pieces were all written, but which the connection dropped
/// before it was checked, is held whole in the record: the next writer
/// checks it on disk and keeps it, instead of asking for it again (#548).
#[tokio::test]
async fn a_chunk_written_whole_in_pieces_but_unchecked_is_kept_by_the_next_writer() {
    let e = env();
    let data = content(43);
    let cl = chunk_list(&data);
    let first = piece(&data, &cl, 0);
    {
        let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
        w.write_piece(0, 0, bytes(&first[..1000])).await.unwrap();
        w.write_piece(0, 1000, bytes(&first[1000..])).await.unwrap();
        assert_eq!(w.held_bytes(0), cl.chunks[0].len);
    }
    let w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    assert!(!w.missing_chunks().contains(&0));
    assert_eq!(w.held_bytes(0), 0);
    let mut w = w;
    let rest: Vec<u32> = (1..cl.chunks.len() as u32).collect();
    write_all(&mut w, &data, &cl, &rest).await;
    w.finalize(&entry(data.len() as u64), &OPTS).await.unwrap();
    assert_eq!(fs::read(final_path(&e.root)).unwrap(), data);
}

/// The same chunk, damaged on disk before the next writer opens: it fails
/// the check there, so it is neither kept nor held, and is asked for whole.
#[tokio::test]
async fn a_damaged_chunk_written_whole_in_pieces_is_asked_for_again() {
    let e = env();
    let data = content(47);
    let cl = chunk_list(&data);
    let first = piece(&data, &cl, 0);
    {
        let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
        w.write_piece(0, 0, bytes(&first[..1000])).await.unwrap();
        w.write_piece(0, 1000, bytes(&first[1000..])).await.unwrap();
    }
    damage_part(&e.root, 10);
    let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    assert!(w.missing_chunks().contains(&0));
    assert_eq!(w.held_bytes(0), 0);
    w.write_chunk(0, first).await.unwrap();
    assert!(!w.missing_chunks().contains(&0));
}

/// A writer closed while another task holds the index still records its
/// chunks: it waits for the index, where a drop would give up.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_writer_closed_while_the_index_is_busy_keeps_its_chunks() {
    let e = env();
    let data = content(23);
    let cl = chunk_list(&data);
    let n = cl.chunks.len() as u32;
    let mut w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    write_all(&mut w, &data, &cl, &[0, 1]).await;
    let (locked, wait) = std::sync::mpsc::channel();
    let index = e.index.clone();
    let holder = std::thread::spawn(move || {
        let _busy = index.lock().unwrap();
        locked.send(()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
    });
    wait.recv().unwrap();
    w.close().await.unwrap();
    holder.join().unwrap();
    let w = FileWriter::open(&e.root, &rel(), &cl, None, e.index.clone()).unwrap();
    assert_eq!(w.missing_chunks(), (2..n).collect::<Vec<_>>());
}

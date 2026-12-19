use irsync_proto::chunk::{digest_bytes, digest_reader, CHUNK_PARAMS};
use serde::{Deserialize, Serialize};

/// Deterministic xorshift64 byte generator (Marsaglia shifts 13/7/17).
/// Each step emits the 8 little-endian bytes of the new state.
fn xorshift_bytes(seed: u64, n: usize) -> Vec<u8> {
    let mut s = seed;
    let mut out = Vec::with_capacity(n + 8);
    while out.len() < n {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        out.extend_from_slice(&s.to_le_bytes());
    }
    out.truncate(n);
    out
}

#[test]
fn empty_input_has_zero_chunks_and_blake3_of_empty() {
    let d = digest_bytes(&[]);
    assert_eq!(d.size, 0);
    assert!(d.chunks.is_empty());
    assert_eq!(d.hash, *blake3::hash(&[]).as_bytes());
}

#[test]
#[cfg_attr(miri, ignore = "megabytes of input: hours under Miri")]
fn chunks_cover_input_exactly() {
    let data = xorshift_bytes(1, 5 << 20);
    let d = digest_bytes(&data);
    assert_eq!(d.size, data.len() as u64);
    let mut next = 0u64;
    for c in &d.chunks {
        assert_eq!(c.offset, next);
        next += u64::from(c.len);
    }
    assert_eq!(next, data.len() as u64);
}

#[test]
#[cfg_attr(miri, ignore = "megabytes of input: hours under Miri")]
fn chunk_sizes_within_bounds() {
    let data = xorshift_bytes(2, 5 << 20);
    let d = digest_bytes(&data);
    assert!(d.chunks.len() > 1);
    let (last, rest) = d.chunks.split_last().unwrap();
    for c in rest {
        assert!(c.len >= CHUNK_PARAMS.min);
    }
    for c in rest.iter().chain([last]) {
        assert!(c.len <= CHUNK_PARAMS.max);
    }
}

#[test]
#[cfg_attr(miri, ignore = "megabytes of input: hours under Miri")]
fn chunk_hash_is_blake3_of_slice() {
    let data = xorshift_bytes(3, 3 << 20);
    let d = digest_bytes(&data);
    for c in &d.chunks {
        let s = &data[c.offset as usize..c.offset as usize + c.len as usize];
        assert_eq!(c.hash, *blake3::hash(s).as_bytes());
    }
}

#[test]
#[cfg_attr(miri, ignore = "megabytes of input: hours under Miri")]
fn whole_hash_is_blake3_of_input() {
    let data = xorshift_bytes(4, 3 << 20);
    assert_eq!(digest_bytes(&data).hash, *blake3::hash(&data).as_bytes());
}

#[test]
fn small_file_is_single_chunk() {
    let data = xorshift_bytes(5, 10 * 1024);
    let d = digest_reader(&data[..]).unwrap();
    assert_eq!(d.chunks.len(), 1);
    assert_eq!(d.chunks[0].offset, 0);
    assert_eq!(d.chunks[0].len, 10 * 1024);
    assert_eq!(d.chunks[0].hash, d.hash);
}

/// All-zero input never hits a content cut point, so every chunk but the tail
/// is forced to the maximum size.
#[test]
#[cfg_attr(miri, ignore = "megabytes of input: hours under Miri")]
fn low_entropy_input_is_cut_at_max() {
    let max = CHUNK_PARAMS.max as usize;
    let data = vec![0u8; 2 * max + 1000];
    let d = digest_bytes(&data);
    let lens: Vec<u32> = d.chunks.iter().map(|c| c.len).collect();
    assert_eq!(lens, [max as u32, max as u32, 1000]);
    assert_eq!(d.chunks[1].offset, max as u64);
    assert_eq!(d.chunks[2].offset, 2 * max as u64);
}

/// A tail shorter than the minimum is kept as its own (short) last chunk.
#[test]
#[cfg_attr(miri, ignore = "megabytes of input: hours under Miri")]
fn sub_minimum_tail_is_its_own_chunk() {
    let max = CHUNK_PARAMS.max as usize;
    let data = vec![0u8; max + 7];
    let d = digest_bytes(&data);
    let lens: Vec<u32> = d.chunks.iter().map(|c| c.len).collect();
    assert_eq!(lens, [max as u32, 7]);
    const { assert!(7 < CHUNK_PARAMS.min) };
    assert_eq!(d.chunks[1].hash, *blake3::hash(&data[max..]).as_bytes());
}

/// Serves `data`, at most `step` bytes a read, and keeps the size of the
/// largest buffer it was given.
struct Steps<'a> {
    data: &'a [u8],
    step: usize,
    largest: usize,
}

impl std::io::Read for Steps<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.largest = self.largest.max(buf.len());
        let n = buf.len().min(self.step).min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

/// The chunks are those of the fastcdc crate's own streaming chunker,
/// whatever the reads return: other builds of irsync cut with that one, and
/// a file's chunks must not depend on who cut them.
#[test]
#[cfg_attr(miri, ignore = "megabytes of input: hours under Miri")]
fn chunks_match_the_crates_stream_chunker() {
    use fastcdc::v2020::{Normalization, StreamCDC};
    let p = CHUNK_PARAMS;
    let (min, max) = (p.min as usize, p.max as usize);
    let mut inputs: Vec<Vec<u8>> = [
        1,
        min - 1,
        min,
        min + 1,
        max - 1,
        max,
        max + 1,
        2 * max,
        2 * max + 1,
        9 * max + 12_345,
    ]
    .iter()
    .map(|&n| xorshift_bytes(n as u64, n))
    .collect();
    // Chunks of the largest size, then chunks cut by content.
    let mut mixed = vec![0u8; 3 * max + 100];
    mixed.extend(xorshift_bytes(7, 3 * max));
    inputs.push(mixed);
    for data in &inputs {
        let want: Vec<(u64, usize)> =
            StreamCDC::with_level(&data[..], min, p.avg as usize, max, Normalization::Level1)
                .map(|c| c.map(|c| (c.offset, c.length)).unwrap())
                .collect();
        for step in [usize::MAX, max, min, 4096 + 1] {
            let d = digest_reader(Steps {
                data,
                step,
                largest: 0,
            })
            .unwrap();
            let got: Vec<(u64, usize)> = d
                .chunks
                .iter()
                .map(|c| (c.offset, c.len as usize))
                .collect();
            assert_eq!(got, want, "{} bytes, {step} a read", data.len());
            assert_eq!(d.size, data.len() as u64);
            assert_eq!(d.hash, *blake3::hash(data).as_bytes());
            for c in &d.chunks {
                let bytes = &data[c.offset as usize..c.end() as usize];
                assert_eq!(c.hash, *blake3::hash(bytes).as_bytes());
            }
        }
    }
}

/// Most files are small: one must not cost a buffer for the largest chunk.
#[test]
fn a_small_file_gets_a_small_buffer() {
    let data = xorshift_bytes(6, 10 * 1024);
    let mut r = Steps {
        data: &data,
        step: usize::MAX,
        largest: 0,
    };
    digest_reader(&mut r).unwrap();
    assert!(r.largest <= CHUNK_PARAMS.min as usize, "{}", r.largest);
}

#[test]
fn chunk_record_conversion_errors() {
    use irsync_proto::chunk::ChunkRecord;
    use irsync_proto::v1;
    let rec = |hash| v1::ChunkRecord { len: 2, hash };
    let err = ChunkRecord::from_wire(rec(None), 1).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    assert!(err.to_string().contains("missing hash"));
    for n in [0, 31, 33] {
        let err = ChunkRecord::from_wire(rec(Some(v1::Hash { bytes: vec![0; n] })), 1).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("32 bytes"));
    }
    let ok = ChunkRecord::from_wire(rec(Some(v1::Hash { bytes: vec![9; 32] })), 1).unwrap();
    assert_eq!((ok.offset, ok.len, ok.hash), (1, 2, [9; 32]));
    assert_eq!(ok.end(), 3);
}

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct GoldenChunk {
    offset: u64,
    len: u32,
    hash: String,
}

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct Golden {
    size: u64,
    hash: String,
    chunks: Vec<GoldenChunk>,
}

fn hex(b: &[u8; 32]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Input: 1 MiB from `xorshift_bytes(0x9E3779B97F4A7C15, 1 << 20)`.
/// The expected chunk list is pinned in tests/golden/chunk_1mib.json so other
/// implementations can reproduce the chunk boundaries exactly.
#[test]
#[cfg_attr(miri, ignore = "megabytes of input: hours under Miri")]
fn golden_vector_matches() {
    let data = xorshift_bytes(0x9E37_79B9_7F4A_7C15, 1 << 20);
    let d = digest_bytes(&data);
    let actual = Golden {
        size: d.size,
        hash: hex(&d.hash),
        chunks: d
            .chunks
            .iter()
            .map(|c| GoldenChunk {
                offset: c.offset,
                len: c.len,
                hash: hex(&c.hash),
            })
            .collect(),
    };
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/chunk_1mib.json");
    match std::fs::read_to_string(path) {
        Ok(s) => assert_eq!(serde_json::from_str::<Golden>(&s).unwrap(), actual),
        Err(_) => {
            std::fs::write(path, serde_json::to_string_pretty(&actual).unwrap() + "\n").unwrap();
            panic!("golden file did not exist; wrote {path}, review and commit it");
        }
    }
}

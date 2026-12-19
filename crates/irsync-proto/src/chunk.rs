//! Content-defined chunking (FastCDC 2020, normalisation level 1) and BLAKE3
//! digests. The parameters and hash choice are protocol constants.

use std::io::{self, Read};

use fastcdc::v2020::{FastCDC, Normalization};

use crate::v1;

/// FastCDC size parameters in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkParams {
    pub min: u32,
    pub avg: u32,
    pub max: u32,
}

/// The protocol's chunking parameters.
pub const CHUNK_PARAMS: ChunkParams = ChunkParams {
    min: 65536,
    avg: 262144,
    max: 1048576,
};

/// One content-defined chunk: its position and BLAKE3 hash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkRecord {
    pub offset: u64,
    pub len: u32,
    pub hash: [u8; 32],
}

/// Whole-file size and hash plus its chunk list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDigest {
    pub size: u64,
    pub hash: [u8; 32],
    pub chunks: Vec<ChunkRecord>,
}

/// The wire form leaves the offset out: it follows from the lengths before.
impl From<ChunkRecord> for v1::ChunkRecord {
    fn from(c: ChunkRecord) -> Self {
        v1::ChunkRecord {
            len: c.len,
            hash: Some(v1::Hash {
                bytes: c.hash.to_vec(),
            }),
        }
    }
}

impl ChunkRecord {
    /// The record `c` of a chunk list, at `offset`: the end of the record
    /// before it, or where the list starts.
    pub fn from_wire(c: v1::ChunkRecord, offset: u64) -> io::Result<ChunkRecord> {
        let bad = |m: &str| io::Error::new(io::ErrorKind::InvalidData, m.to_owned());
        let hash = c
            .hash
            .ok_or_else(|| bad("chunk record missing hash"))?
            .bytes
            .try_into()
            .map_err(|_| bad("chunk hash is not 32 bytes"))?;
        Ok(ChunkRecord {
            offset,
            len: c.len,
            hash,
        })
    }

    /// Where the next chunk starts.
    pub fn end(&self) -> u64 {
        self.offset + u64::from(self.len)
    }
}

/// The buffer a file starts with. Most files are smaller, and need no other.
const SMALL_BUF: usize = CHUNK_PARAMS.min as usize;

/// The buffer of a file that does not fit [`SMALL_BUF`]: several times the
/// largest chunk, so the bytes behind a cut are rarely moved.
const LARGE_BUF: usize = 4 * CHUNK_PARAMS.max as usize;

/// Bytes read ahead of the next cut.
struct Window<R> {
    source: R,
    buf: Vec<u8>,
    /// The unread part of `buf` is `start..end`.
    start: usize,
    end: usize,
    eof: bool,
}

impl<R: Read> Window<R> {
    fn new(source: R) -> Self {
        Window {
            source,
            buf: vec![0; SMALL_BUF],
            start: 0,
            end: 0,
            eof: false,
        }
    }

    /// The bytes from the last cut on: at least a chunk of the largest size,
    /// or all that is left. Empty at the end.
    fn fill(&mut self) -> io::Result<&[u8]> {
        let max = CHUNK_PARAMS.max as usize;
        while !self.eof && self.end - self.start < max {
            if self.end == self.buf.len() {
                self.make_room();
            }
            let to = self.buf.len().min(self.end + max);
            match self.source.read(&mut self.buf[self.end..to])? {
                0 => self.eof = true,
                n => self.end += n,
            }
        }
        Ok(&self.buf[self.start..self.end])
    }

    /// Moves the unread bytes to the front of the large buffer.
    fn make_room(&mut self) {
        if self.buf.len() < LARGE_BUF {
            // A new buffer rather than `resize`: the system hands out zeroed
            // memory page by page as it is used, where `resize` would write
            // the zeros to all of it.
            let mut large = vec![0; LARGE_BUF];
            large[..self.end - self.start].copy_from_slice(&self.buf[self.start..self.end]);
            self.buf = large;
        } else {
            self.buf.copy_within(self.start..self.end, 0);
        }
        self.end -= self.start;
        self.start = 0;
    }
}

/// Chunk and hash a reader in a single pass.
///
/// The cuts are those of the fastcdc crate's `StreamCDC`, which this
/// replaces: that one allocates a buffer of the largest chunk size for every
/// file, however small, and copies every chunk out of it.
pub fn digest_reader<R: Read>(r: R) -> io::Result<FileDigest> {
    let p = CHUNK_PARAMS;
    let mut window = Window::new(r);
    let mut whole = blake3::Hasher::new();
    let mut chunks = Vec::new();
    let mut size = 0u64;
    loop {
        let ahead = window.fill()?;
        if ahead.is_empty() {
            break;
        }
        let (_, len) = FastCDC::with_level(
            ahead,
            p.min as usize,
            p.avg as usize,
            p.max as usize,
            Normalization::Level1,
        )
        .cut(0, ahead.len());
        let data = &ahead[..len];
        let hash = *blake3::hash(data).as_bytes();
        chunks.push(ChunkRecord {
            offset: size,
            len: len as u32,
            hash,
        });
        // Less than a largest chunk ahead means the end of the file: this
        // one chunk is all of it, and its hash the file's.
        if size == 0 && len == ahead.len() && len < p.max as usize {
            return Ok(FileDigest {
                size: len as u64,
                hash,
                chunks,
            });
        }
        whole.update(data);
        size += len as u64;
        window.start += len;
    }
    Ok(FileDigest {
        size,
        hash: *whole.finalize().as_bytes(),
        chunks,
    })
}

/// Chunk and hash an in-memory buffer.
pub fn digest_bytes(b: &[u8]) -> FileDigest {
    digest_reader(b).expect("reading from a slice cannot fail")
}

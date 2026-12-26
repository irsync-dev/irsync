//! Length-prefixed protobuf framing.
//!
//! Each frame is a protobuf varint length followed by that many bytes of a
//! protobuf-encoded message. Nothing else goes on the wire.

use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use irsync_proto::capture::v1::{stream_event, Direction};
use irsync_proto::DATA_PIECE;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use super::tap::{StreamTap, WireMsg};
use crate::telemetry::publish::PoolUse;

/// Largest frame body accepted by [`read_msg`] (16 MiB).
pub const MAX_FRAME: usize = 16 * 1024 * 1024;

/// Initial body buffer size; larger bodies grow as their bytes actually
/// arrive. A data frame (a [`DATA_PIECE`] and its few bytes of framing)
/// fits, so it gets a buffer of its own size: doubled to 128 KiB, it would
/// come fresh from the kernel for every frame (above musl's `mmap`
/// threshold).
const INITIAL_BODY_CAPACITY: usize = DATA_PIECE + 1024;

/// Bodies at least this long (data frames) come from [`PIECES`] and go
/// back to it once nothing holds them, decoded data piece included.
const POOLED_FROM: usize = DATA_PIECE / 2;

/// How many idle data-frame buffers [`PIECES`] keeps (about 2 MiB).
const POOL_MAX: usize = 32;

/// Data-frame buffers to read the next frames into. Without it every
/// frame's buffer is new: musl hands a freed one of this size back to the
/// kernel, which then faults in, and zeroes, all its pages for the next
/// (about 650,000 page faults on a push of 2.5 GB).
static PIECES: Pool = Pool::new();

/// How [`PIECES`], the pool of data-frame buffers, has been used.
pub fn piece_pool_use() -> PoolUse {
    PIECES.usage()
}

/// Idle buffers of [`INITIAL_BODY_CAPACITY`] bytes.
struct Pool {
    idle: Mutex<Vec<Vec<u8>>>,
    reused: AtomicU64,
    new: AtomicU64,
    full: AtomicU64,
}

impl Pool {
    const fn new() -> Pool {
        Pool {
            idle: Mutex::new(Vec::new()),
            reused: AtomicU64::new(0),
            new: AtomicU64::new(0),
            full: AtomicU64::new(0),
        }
    }

    fn usage(&self) -> PoolUse {
        PoolUse {
            reused: self.reused.load(Ordering::Relaxed),
            new: self.new.load(Ordering::Relaxed),
            full: self.full.load(Ordering::Relaxed),
        }
    }

    /// An empty body of [`INITIAL_BODY_CAPACITY`] that goes back to `self`
    /// when dropped.
    fn take(&'static self) -> Body {
        let buf = self.idle.lock().unwrap_or_else(|e| e.into_inner()).pop();
        let buf = match buf {
            Some(buf) => {
                self.reused.fetch_add(1, Ordering::Relaxed);
                buf
            }
            None => {
                self.new.fetch_add(1, Ordering::Relaxed);
                Vec::with_capacity(INITIAL_BODY_CAPACITY)
            }
        };
        Body {
            buf,
            pool: Some(self),
        }
    }

    fn put(&self, mut buf: Vec<u8>) {
        // A buffer that grew is not one of ours any more.
        if buf.capacity() != INITIAL_BODY_CAPACITY {
            return;
        }
        let mut idle = self.idle.lock().unwrap_or_else(|e| e.into_inner());
        if idle.len() < POOL_MAX {
            buf.clear();
            idle.push(buf);
        } else {
            self.full.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// A frame body being read or decoded; a pooled one goes back to its pool
/// when dropped, also as the owner of the [`Bytes`](prost::bytes::Bytes)
/// a decoded data piece views.
struct Body {
    buf: Vec<u8>,
    pool: Option<&'static Pool>,
}

impl Body {
    fn into_vec(mut self) -> Vec<u8> {
        self.pool = None;
        std::mem::take(&mut self.buf)
    }
}

impl AsRef<[u8]> for Body {
    fn as_ref(&self) -> &[u8] {
        &self.buf
    }
}

impl Drop for Body {
    fn drop(&mut self) {
        if let Some(pool) = self.pool {
            pool.put(std::mem::take(&mut self.buf));
        }
    }
}

/// Appends the frame length prefix for a body of `len` bytes: a protobuf
/// varint (at most 4 bytes up to [`MAX_FRAME`]).
pub fn encode_prefix(len: usize, out: &mut Vec<u8>) {
    prost::encoding::encode_varint(len as u64, out);
}

/// The bytes `m` takes on its stream as one frame: its length prefix and
/// its body.
pub fn frame_len<M: prost::Message>(m: &M) -> u64 {
    let len = m.encoded_len();
    (prost::encoding::encoded_len_varint(len as u64) + len) as u64
}

/// The frames one side of a session wrote to and read from its streams,
/// in bytes, length prefixes included: what the `sent … received …` line
/// and `--stats` report, as rsync reports what it wrote to and read from
/// its socket. QUIC's own headers, encryption and retransmissions are not
/// in it; the connection's UDP counts are.
#[derive(Debug, Default)]
pub struct StreamBytes {
    sent: std::sync::atomic::AtomicU64,
    received: std::sync::atomic::AtomicU64,
}

impl StreamBytes {
    /// Counts `m` as written.
    pub fn sent<M: prost::Message>(&self, m: &M) {
        self.sent
            .fetch_add(frame_len(m), std::sync::atomic::Ordering::Relaxed);
    }

    /// Counts `m` as read.
    pub fn received<M: prost::Message>(&self, m: &M) {
        self.received
            .fetch_add(frame_len(m), std::sync::atomic::Ordering::Relaxed);
    }

    /// Bytes written so far.
    pub fn sent_total(&self) -> u64 {
        self.sent.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Bytes read so far.
    pub fn received_total(&self) -> u64 {
        self.received.load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// Writes `m` as one frame: a varint length, then the encoded body.
pub async fn write_msg<M, W>(w: &mut W, m: &M) -> io::Result<()>
where
    M: prost::Message,
    W: AsyncWrite + Unpin,
{
    let len = m.encoded_len();
    if len > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("frame of {len} bytes exceeds {MAX_FRAME}"),
        ));
    }
    let mut buf = Vec::with_capacity(len + 5);
    encode_prefix(len, &mut buf);
    m.encode(&mut buf)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    w.write_all(&buf).await
}

/// A frame longer than the reader takes. It is the inner error of the
/// [`io::ErrorKind::InvalidData`] that [`read_body`] and [`read_body_max`]
/// return for it; [`FrameTooLarge::of`] finds it.
#[derive(Debug, thiserror::Error)]
#[error("frame of {len} bytes exceeds {max}")]
pub struct FrameTooLarge {
    pub len: u64,
    pub max: usize,
}

impl FrameTooLarge {
    /// The [`FrameTooLarge`] inside `e`, if that is what `e` is.
    pub fn of(e: &io::Error) -> Option<&FrameTooLarge> {
        e.get_ref()?.downcast_ref()
    }
}

/// Reads one frame and returns its body, undecoded.
///
/// Returns `Ok(None)` on a clean end of stream before any byte of a new frame.
/// End of stream inside a frame is [`io::ErrorKind::UnexpectedEof`]; an
/// overlong prefix or a length over [`MAX_FRAME`] is
/// [`io::ErrorKind::InvalidData`].
pub async fn read_body<R: AsyncRead + Unpin>(r: &mut R) -> io::Result<Option<Vec<u8>>> {
    read_body_max(r, MAX_FRAME).await
}

/// [`read_body`] for frames of at most `max` bytes (itself at most
/// [`MAX_FRAME`]); a longer one is the error [`FrameTooLarge`], and its
/// body is left unread.
pub(crate) async fn read_body_max<R: AsyncRead + Unpin>(
    r: &mut R,
    max: usize,
) -> io::Result<Option<Vec<u8>>> {
    Ok(read_frame(r, max, None).await?.map(Body::into_vec))
}

/// [`read_body_max`], the body as a [`Body`], from `pool` when there is
/// one and it is a data frame's.
async fn read_frame<R: AsyncRead + Unpin>(
    r: &mut R,
    max: usize,
    pool: Option<&'static Pool>,
) -> io::Result<Option<Body>> {
    let max = max.min(MAX_FRAME);
    let mut len: u64 = 0;
    for i in 0..4 {
        let mut b = [0u8; 1];
        if r.read(&mut b).await? == 0 {
            if i == 0 {
                return Ok(None);
            }
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "end of stream inside frame length prefix",
            ));
        }
        len |= u64::from(b[0] & 0x7f) << (7 * i);
        if b[0] & 0x80 == 0 {
            return read_sized(r, len, max, pool).await.map(Some);
        }
    }
    // Four bytes hold 28 bits, enough for MAX_FRAME; a fifth is never needed.
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "frame length prefix too long",
    ))
}

async fn read_sized<R: AsyncRead + Unpin>(
    r: &mut R,
    len: u64,
    max: usize,
    pool: Option<&'static Pool>,
) -> io::Result<Body> {
    if len > max as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            FrameTooLarge { len, max },
        ));
    }
    let len = len as usize;
    // Grow the buffer as bytes arrive rather than reserving `len` up front, so a
    // bare length prefix cannot make us allocate MAX_FRAME per stream.
    let mut body = match pool {
        Some(pool) if (POOLED_FROM..INITIAL_BODY_CAPACITY).contains(&len) => pool.take(),
        _ => Body {
            buf: Vec::with_capacity(len.min(INITIAL_BODY_CAPACITY)),
            pool: None,
        },
    };
    (&mut *r)
        .take(len as u64)
        .read_to_end(&mut body.buf)
        .await?;
    if body.buf.len() != len {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "end of stream inside frame body",
        ));
    }
    Ok(body)
}

/// Reads one frame and decodes it as `M`; see [`read_body`] for the errors.
pub async fn read_msg<M, R>(r: &mut R) -> io::Result<Option<M>>
where
    M: prost::Message + Default,
    R: AsyncRead + Unpin,
{
    match read_frame(r, MAX_FRAME, Some(&PIECES)).await? {
        None => Ok(None),
        Some(body) => decode(body).map(Some),
    }
}

/// Decodes `body` as `M`. A `bytes` field generated as `Bytes` (a data
/// piece) is a view of `body`, not a copy of it, and keeps it from going
/// back to its pool until dropped.
fn decode<M: prost::Message + Default>(body: Body) -> io::Result<M> {
    M::decode(prost::bytes::Bytes::from_owner(body))
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// [`write_msg`], reporting `m` to `tap` as sent (and a failed write as a reset).
pub async fn write_msg_tapped<M, W>(w: &mut W, m: &M, tap: &StreamTap) -> io::Result<()>
where
    M: WireMsg,
    W: AsyncWrite + Unpin,
{
    if !tap.is_on() {
        return write_msg(w, m).await;
    }
    let len = m.encoded_len();
    if len <= MAX_FRAME {
        // Reported before the write so it precedes the peer's receive.
        tap.sent(m, len);
    }
    let res = write_msg(w, m).await;
    if let Err(e) = &res {
        tap.event(stream_event::Kind::Reset, Direction::Sent, &e.to_string());
    }
    res
}

/// [`read_msg`], reporting the message to `tap` as received, a clean end of
/// stream as finished and an error as a reset.
pub async fn read_msg_tapped<M, R>(r: &mut R, tap: &StreamTap) -> io::Result<Option<M>>
where
    M: WireMsg,
    R: AsyncRead + Unpin,
{
    read_msg_max_tapped(r, MAX_FRAME, tap).await
}

/// [`read_msg_tapped`] for frames of at most `max` bytes; see
/// [`read_body_max`]. A frame over the cap is reported as a reset.
pub async fn read_msg_max_tapped<M, R>(
    r: &mut R,
    max: usize,
    tap: &StreamTap,
) -> io::Result<Option<M>>
where
    M: WireMsg,
    R: AsyncRead + Unpin,
{
    let res = match read_frame(r, max, Some(&PIECES)).await {
        Ok(None) => Ok(None),
        Ok(Some(body)) => {
            let len = body.buf.len();
            decode(body).map(|m| Some((len, m)))
        }
        Err(e) => Err(e),
    };
    if !tap.is_on() {
        return res.map(|o| o.map(|(_, m)| m));
    }
    match res {
        Ok(None) => {
            tap.event(stream_event::Kind::Finished, Direction::Received, "");
            Ok(None)
        }
        Ok(Some((len, m))) => {
            tap.received(&m, len);
            Ok(Some(m))
        }
        Err(e) => {
            tap.event(
                stream_event::Kind::Reset,
                Direction::Received,
                &e.to_string(),
            );
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use irsync_proto::v1::{Hello, HelloAck};
    use prost::Message;

    async fn read_after<M: prost::Message + Default>(bytes: &[u8]) -> io::Result<Option<M>> {
        let (mut w, mut r) = tokio::io::duplex(1024);
        w.write_all(bytes).await.unwrap();
        drop(w);
        read_msg(&mut r).await
    }

    async fn read_after_body(bytes: &[u8]) -> io::Result<Option<Vec<u8>>> {
        let (mut w, mut r) = tokio::io::duplex(1024);
        w.write_all(bytes).await.unwrap();
        drop(w);
        read_body(&mut r).await
    }

    /// A data frame (a `DATA_PIECE` and a few bytes) is read into a buffer
    /// of its own size: one that grew to 128 KiB instead would come fresh
    /// from the kernel for every frame (above musl's `mmap` threshold), and
    /// cost page faults and an `munmap` each.
    #[tokio::test]
    async fn a_data_frame_is_read_into_a_buffer_of_its_size() {
        let m = irsync_proto::v1::DataChunk {
            data: vec![7u8; irsync_proto::DATA_PIECE].into(),
            compression: None,
            ops: vec![],
            unchanged_list: None,
        };
        let (mut w, mut r) = tokio::io::duplex(1 << 20);
        let writer = tokio::spawn(async move { write_msg(&mut w, &m).await.unwrap() });
        let body = read_body(&mut r).await.unwrap().unwrap();
        writer.await.unwrap();
        assert!(body.len() > irsync_proto::DATA_PIECE);
        assert_eq!(body.capacity(), body.len());
    }

    /// A data piece is decoded as a view of the frame it came in.
    /// `frame_len` is what `write_msg` writes, prefix included, for a
    /// short and a long body (a one- and a three-byte prefix).
    #[tokio::test]
    async fn frame_len_is_the_bytes_written() {
        for n in [10, 70_000] {
            let m = irsync_proto::v1::DataChunk {
                data: vec![7u8; n].into(),
                compression: None,
                ops: vec![],
                unchanged_list: None,
            };
            let mut buf = Vec::new();
            write_msg(&mut buf, &m).await.unwrap();
            assert_eq!(frame_len(&m), buf.len() as u64, "{n}");
        }
    }

    #[test]
    fn a_data_piece_is_decoded_without_a_copy() {
        let m = irsync_proto::v1::DataChunk {
            data: vec![7u8; 1000].into(),
            compression: None,
            ops: vec![],
            unchanged_list: None,
        };
        let body = m.encode_to_vec();
        let frame = body.as_ptr_range();
        let d: irsync_proto::v1::DataChunk = decode(Body {
            buf: body,
            pool: None,
        })
        .unwrap();
        assert_eq!(d, m);
        assert!(frame.contains(&d.data.as_ptr()));
    }

    fn pool() -> &'static Pool {
        Box::leak(Box::new(Pool::new()))
    }

    fn idle(pool: &Pool) -> usize {
        pool.idle.lock().unwrap().len()
    }

    async fn read_from<M: prost::Message + Default>(m: &M, pool: &'static Pool) -> M {
        let (mut w, mut r) = tokio::io::duplex(1 << 20);
        write_msg(&mut w, m).await.unwrap();
        let body = read_frame(&mut r, MAX_FRAME, Some(pool))
            .await
            .unwrap()
            .unwrap();
        decode(body).unwrap()
    }

    /// A data frame's buffer goes back to its pool once its decoded piece
    /// is dropped, and the next data frame is read into it.
    #[tokio::test]
    async fn a_data_frame_buffer_is_reused_once_its_piece_is_dropped() {
        let pool = pool();
        let m = irsync_proto::v1::DataChunk {
            data: vec![7u8; irsync_proto::DATA_PIECE].into(),
            compression: None,
            ops: vec![],
            unchanged_list: None,
        };
        let d = read_from(&m, pool).await;
        assert_eq!(d, m);
        let at = d.data.as_ptr();
        assert_eq!(idle(pool), 0, "held while the piece is");
        drop(d);
        assert_eq!(idle(pool), 1);
        let again = read_from(&m, pool).await;
        assert_eq!(again, m);
        assert_eq!(again.data.as_ptr(), at);
        assert_eq!(idle(pool), 0);
    }

    /// A small frame is read into a buffer of its own size, never a pooled one.
    #[tokio::test]
    async fn a_small_frame_does_not_use_the_pool() {
        let pool = pool();
        let m = HelloAck {
            resumed: true,
            ..Default::default()
        };
        assert_eq!(read_from(&m, pool).await, m);
        assert_eq!(idle(pool), 0);
    }

    /// The pool keeps at most POOL_MAX buffers, and none that grew.
    #[test]
    fn the_pool_keeps_a_bounded_number_of_buffers_of_its_size() {
        let pool = pool();
        pool.put(Vec::with_capacity(2 * INITIAL_BODY_CAPACITY));
        assert_eq!(idle(pool), 0);
        let bodies: Vec<Body> = (0..POOL_MAX + 1).map(|_| pool.take()).collect();
        drop(bodies);
        assert_eq!(idle(pool), POOL_MAX);
    }

    /// The pool counts the bodies it serves from an idle buffer and from a
    /// new one, and the buffers it frees for want of room.
    #[test]
    fn the_pool_counts_reused_new_and_overflowing_buffers() {
        let pool = pool();
        let bodies: Vec<Body> = (0..POOL_MAX + 1).map(|_| pool.take()).collect();
        drop(bodies);
        drop(pool.take());
        assert_eq!(
            pool.usage(),
            PoolUse {
                reused: 1,
                new: POOL_MAX as u64 + 1,
                full: 1,
            }
        );
    }

    #[tokio::test]
    async fn zero_length_body_round_trips() {
        let (mut w, mut r) = tokio::io::duplex(1024);
        write_msg(&mut w, &HelloAck::default()).await.unwrap();
        drop(w);
        assert_eq!(
            read_msg::<HelloAck, _>(&mut r).await.unwrap(),
            Some(HelloAck::default())
        );
        assert_eq!(read_msg::<HelloAck, _>(&mut r).await.unwrap(), None);
    }

    #[tokio::test]
    async fn write_refuses_oversize_message() {
        let msg = HelloAck {
            session_id: vec![0; MAX_FRAME],
            ..Default::default()
        };
        let mut sink = tokio::io::sink();
        let err = write_msg(&mut sink, &msg).await.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }

    #[tokio::test]
    async fn prefix_is_protobuf_varint() {
        // A 300-byte body has the prefix AC 02.
        let msg = HelloAck {
            session_id: vec![7; 297],
            ..Default::default()
        };
        assert_eq!(msg.encoded_len(), 300);
        let mut out = Vec::new();
        write_msg(&mut out, &msg).await.unwrap();
        assert_eq!(&out[..2], &[0xAC, 0x02]);
        assert_eq!(out.len(), 302);
    }

    #[tokio::test]
    async fn max_frame_prefix_then_eof_is_unexpected_eof() {
        let mut p = Vec::new();
        encode_prefix(MAX_FRAME, &mut p);
        // UnexpectedEof (not InvalidData): exactly MAX_FRAME passes the length check,
        // and the reader fails on missing bytes instead of pre-allocating the body.
        let err = read_after::<Hello>(&p).await.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
    }

    #[tokio::test]
    async fn prefix_over_max_frame_is_invalid_data() {
        let mut p = Vec::new();
        encode_prefix(MAX_FRAME + 1, &mut p);
        let err = read_after::<Hello>(&p).await.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[tokio::test]
    async fn eof_inside_prefix_is_unexpected_eof() {
        let err = read_after::<Hello>(&[0x80]).await.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
    }

    #[tokio::test]
    async fn overlong_prefix_is_invalid_data() {
        // Six continuation bytes: more than a u32 length can need.
        let err = read_after::<Hello>(&[0x80; 6]).await.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[tokio::test]
    async fn undecodable_body_is_invalid_data() {
        // Field 1 as a length-delimited value claiming 5 bytes, but only 1 follows.
        let err = read_after::<HelloAck>(&[3, 0x0a, 5, 0]).await.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[tokio::test]
    async fn read_body_returns_raw_bytes() {
        let mut buf = Vec::new();
        write_msg(
            &mut buf,
            &HelloAck {
                resumed: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let body = read_after_body(&buf).await.unwrap().unwrap();
        assert!(HelloAck::decode(&body[..]).unwrap().resumed);
    }
}

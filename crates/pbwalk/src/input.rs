//! The kinds of file `pbwalk` reads, and the reader for those that are not
//! captures: a file with one message, and a stream of messages that each
//! start with their length.

use std::io::{self, Read};

use crate::walk::read_varint;

/// What the input file holds.
#[derive(Clone, Copy, PartialEq, Eq, Debug, clap::ValueEnum)]
pub enum Input {
    /// A capture (pcapng, exported PDUs), each message in a wrapper record.
    Capture,
    /// One message and nothing else.
    Message,
    /// Messages one after the other, each after its length as a varint.
    Stream,
}

/// The largest message protobuf allows: 2 GiB less one byte.
const MAX_MESSAGE: u64 = 0x7fff_ffff;

/// The longest varint.
const MAX_VARINT: usize = 10;

/// One thing read from the file.
pub(crate) enum Item {
    Packet(pbcap::Packet),
    Plain {
        /// The bytes the length prefix takes in the file.
        prefix: u64,
        body: Vec<u8>,
    },
}

/// Why reading stopped before the end of the file.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Stop {
    /// The file ends in the middle of something.
    pub truncated: bool,
    pub why: String,
}

impl Stop {
    fn cut_off() -> Stop {
        Stop {
            truncated: true,
            why: "the file is cut off in the middle of a message".to_owned(),
        }
    }

    fn other(why: impl ToString) -> Stop {
        Stop {
            truncated: false,
            why: why.to_string(),
        }
    }
}

impl From<pbcap::Error> for Stop {
    fn from(e: pbcap::Error) -> Stop {
        Stop {
            truncated: matches!(e, pbcap::Error::Truncated),
            why: e.to_string(),
        }
    }
}

/// Reads the messages of a file that is not a capture. Nothing follows an
/// error.
pub(crate) struct PlainReader<R> {
    input: R,
    /// Each message has its length in front of it.
    prefixed: bool,
    done: bool,
}

impl<R: Read> PlainReader<R> {
    pub fn new(input: R, prefixed: bool) -> Self {
        PlainReader {
            input,
            prefixed,
            done: false,
        }
    }

    /// At most `limit` bytes. The buffer grows as bytes arrive, so a length
    /// the file only claims costs no memory.
    fn take(&mut self, limit: u64) -> Result<Vec<u8>, Stop> {
        let mut buf = Vec::new();
        match (&mut self.input).take(limit).read_to_end(&mut buf) {
            Ok(_) => Ok(buf),
            Err(e) => Err(Stop::other(e)),
        }
    }

    /// The next length and the bytes it takes, or `None` at the end.
    fn length(&mut self) -> Result<Option<(u64, u64)>, Stop> {
        let mut bytes = Vec::with_capacity(MAX_VARINT);
        while bytes.len() < MAX_VARINT {
            let Some(&b) = self.take(1)?.first() else {
                if bytes.is_empty() {
                    return Ok(None);
                }
                return Err(Stop::cut_off());
            };
            bytes.push(b);
            if b & 0x80 == 0 {
                break;
            }
        }
        match read_varint(&bytes) {
            Some((len, used)) => Ok(Some((len, used as u64))),
            None => Err(Stop::other("a length prefix that is not a varint")),
        }
    }

    fn read(&mut self) -> Result<Option<Item>, Stop> {
        if !self.prefixed {
            self.done = true;
            let body = self.take(MAX_MESSAGE + 1)?;
            check_length(body.len() as u64)?;
            return Ok(Some(Item::Plain { prefix: 0, body }));
        }
        let Some((len, prefix)) = self.length()? else {
            return Ok(None);
        };
        check_length(len)?;
        let body = self.take(len)?;
        if (body.len() as u64) < len {
            return Err(Stop::cut_off());
        }
        Ok(Some(Item::Plain { prefix, body }))
    }
}

fn check_length(len: u64) -> Result<(), Stop> {
    if len > MAX_MESSAGE {
        return Err(Stop::other(
            "a message over 2 GiB, more than protobuf allows",
        ));
    }
    Ok(())
}

impl<R: Read> Iterator for PlainReader<R> {
    type Item = Result<Item, Stop>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        let item = self.read();
        if !matches!(item, Ok(Some(_))) {
            self.done = true;
        }
        item.transpose()
    }
}

/// Every item of `reader`, as the listing takes them.
pub(crate) fn packets<R: io::Read>(
    reader: pbcap::Reader<R>,
) -> impl Iterator<Item = Result<Item, Stop>> {
    reader.map(|p| p.map(Item::Packet).map_err(Stop::from))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The (prefix, body) of every message, and why reading stopped.
    fn stream(bytes: &[u8]) -> (Vec<(u64, Vec<u8>)>, Option<Stop>) {
        let mut messages = Vec::new();
        for item in PlainReader::new(bytes, true) {
            match item {
                Ok(Item::Plain { prefix, body }) => messages.push((prefix, body)),
                Ok(Item::Packet(_)) => unreachable!(),
                Err(stop) => return (messages, Some(stop)),
            }
        }
        (messages, None)
    }

    #[test]
    fn an_empty_stream_holds_no_messages() {
        assert_eq!(stream(&[]), (vec![], None));
    }

    #[test]
    fn an_empty_file_is_one_empty_message() {
        let items: Vec<_> = PlainReader::new(&[][..], false).collect();
        assert!(matches!(&items[..], [Ok(Item::Plain { prefix: 0, body })] if body.is_empty()));
    }

    #[test]
    fn a_prefix_counts_the_bytes_it_takes() {
        // An empty message, then a length of 1 written in three bytes.
        let (messages, stop) = stream(&[0, 0x81, 0x80, 0, b'x']);
        assert_eq!(messages, [(1, vec![]), (3, b"x".to_vec())]);
        assert_eq!(stop, None);
    }

    #[test]
    fn a_cut_prefix_and_a_cut_message_are_cut_off() {
        for bytes in [&[1, b'x', 0x80][..], &[1, b'x', 5, b'y'], &[1, b'x', 5]] {
            let (messages, stop) = stream(bytes);
            assert_eq!(messages, [(1, b"x".to_vec())]);
            assert_eq!(stop, Some(Stop::cut_off()));
        }
    }

    #[test]
    fn a_length_that_only_claims_to_be_large_is_cut_off() {
        let (_, stop) = stream(&[0xff, 0xff, 0xff, 0xff, 0x07, 1, 2]);
        assert_eq!(stop, Some(Stop::cut_off()));
    }

    #[test]
    fn a_length_over_the_limit_and_a_bad_varint_stop() {
        let (_, stop) = stream(&[0x80, 0x80, 0x80, 0x80, 0x08]);
        assert!(stop.unwrap().why.contains("over 2 GiB"));
        let (_, stop) = stream(&[0xff; 12]);
        assert!(stop.unwrap().why.contains("not a varint"));
    }
}

//! An entry as the redb store keeps it: protobuf, in the `fileset.v1` schema.

use crate::model::{Entry, Flags, Kind, Timespec};
use anyhow::{anyhow, Context, Result};
use prost::Message;

#[allow(clippy::all)]
pub mod pb {
    include!(concat!(env!("OUT_DIR"), "/fileset.v1.rs"));
}

pub(super) fn to_pb(e: &Entry) -> pb::Entry {
    pb::Entry {
        kind: e.kind.as_u8() as u32,
        mode: e.mode,
        uid: e.uid,
        gid: e.gid,
        size: e.size,
        nlink: e.nlink,
        ino: e.ino,
        dev: e.dev,
        rdev: e.rdev,
        mtime_sec: e.mtime.sec,
        mtime_nsec: e.mtime.nsec,
        ctime_sec: e.ctime.sec,
        ctime_nsec: e.ctime.nsec,
        blake3: e.blake3.map(|b| b.to_vec()),
        target: e.target.clone(),
        xattrs: e
            .xattrs
            .iter()
            .map(|(n, v)| pb::Xattr {
                name: n.clone(),
                value: v.clone(),
            })
            .collect(),
        flags: e.flags.0,
        generation: e.generation,
    }
}

fn from_pb(p: pb::Entry) -> Result<Entry> {
    let blake3 = match p.blake3 {
        Some(b) => Some(
            <[u8; 32]>::try_from(b.as_slice())
                .map_err(|_| anyhow!("blake3 is {} bytes, expected 32", b.len()))?,
        ),
        None => None,
    };
    Ok(Entry {
        kind: Kind::from_u8(
            u8::try_from(p.kind).map_err(|_| anyhow!("entry kind {} out of range", p.kind))?,
        ),
        mode: p.mode,
        uid: p.uid,
        gid: p.gid,
        size: p.size,
        nlink: p.nlink,
        ino: p.ino,
        dev: p.dev,
        rdev: p.rdev,
        mtime: Timespec {
            sec: p.mtime_sec,
            nsec: p.mtime_nsec,
        },
        ctime: Timespec {
            sec: p.ctime_sec,
            nsec: p.ctime_nsec,
        },
        blake3,
        target: p.target,
        xattrs: p.xattrs.into_iter().map(|x| (x.name, x.value)).collect(),
        flags: Flags(p.flags),
        generation: p.generation,
    })
}

pub(super) fn decode(bytes: &[u8]) -> Result<Entry> {
    from_pb(pb::Entry::decode(bytes).context("decoding entry")?)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    #[test]
    fn decode_refuses_a_kind_that_is_no_byte() {
        let mut p = pb::Entry {
            kind: 0x101, // would truncate to 1, a regular file
            ..Default::default()
        };
        let e = decode(&p.encode_to_vec()).unwrap_err().to_string();
        assert!(e.contains("kind") && e.contains("257"), "{e}");
        p.kind = 7;
        assert_eq!(decode(&p.encode_to_vec()).unwrap().kind, Kind::Other);
    }

    pub(in crate::store) fn full_entry(generation: u64) -> Entry {
        Entry {
            kind: Kind::Symlink,
            mode: 0o120777,
            uid: 1,
            gid: 2,
            size: u64::MAX,
            nlink: 3,
            ino: 4,
            dev: 5,
            rdev: 6,
            mtime: Timespec { sec: -7, nsec: 8 },
            ctime: Timespec { sec: 9, nsec: 10 },
            blake3: Some([0xab; 32]),
            target: Some(b"t".to_vec()),
            xattrs: vec![
                (b"user.a".to_vec(), b"1".to_vec()),
                (b"user.b".to_vec(), vec![0, 255]),
            ],
            flags: Flags(3),
            generation,
        }
    }

    #[test]
    fn entry_proto_round_trip() {
        let e = full_entry(11);
        let bytes = to_pb(&e).encode_to_vec();
        let back = from_pb(pb::Entry::decode(bytes.as_slice()).unwrap()).unwrap();
        assert_eq!(back, e);
    }

    #[test]
    fn bad_blake3_length_is_an_error() {
        let mut p = to_pb(&full_entry(1));
        p.blake3 = Some(vec![1, 2, 3]);
        assert!(from_pb(p).is_err());
    }
}

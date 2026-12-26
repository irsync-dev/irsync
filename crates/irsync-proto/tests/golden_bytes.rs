//! Pins the exact wire bytes, so a field-number or wire-type change fails here
//! (a roundtrip test passes whatever the numbers are).

use irsync_proto::v1::{
    receiver_frame, sender_frame, ChunkListStart, ChunkRecord, DataStreamHeader, Hash, Heartbeat,
    ListRoom, MayPlace, NeedChunks, PlaceVerdict, ReceiverFrame, ResumeTotals, SenderFrame,
    SourceStat,
};
use prost::Message;

#[test]
fn protocol_version_is_pinned() {
    assert_eq!(irsync_proto::PROTOCOL_VERSION, 16);
}

fn sent(m: sender_frame::Msg) -> Vec<u8> {
    SenderFrame { msg: Some(m) }.encode_to_vec()
}

fn received(m: receiver_frame::Msg) -> Vec<u8> {
    ReceiverFrame { msg: Some(m) }.encode_to_vec()
}

#[test]
fn sender_heartbeat_golden_bytes() {
    // heartbeat = 10, walking = 1, skipped_bytes = 2
    let hb = sent(sender_frame::Msg::Heartbeat(Heartbeat {
        walking: Some(b"a".to_vec()),
        skipped_bytes: 5,
        deleted_count: 0,
        delete_total: 0,
        received_bytes: 0,
        udp: None,
        deleted_here: 0,
        counts: None,
    }));
    assert_eq!(hb, [0x52, 0x05, 0x0A, 0x01, 0x61, 0x10, 0x05]);
}

#[test]
fn receiver_heartbeat_golden_bytes() {
    // heartbeat = 27 (two-byte tag), received_bytes = 5
    let hb = received(receiver_frame::Msg::Heartbeat(Heartbeat {
        received_bytes: 300,
        ..Heartbeat::default()
    }));
    assert_eq!(hb, [0xDA, 0x01, 0x03, 0x28, 0xAC, 0x02]);
}

#[test]
fn heartbeat_udp_golden_bytes() {
    use irsync_proto::v1::UdpBufferUse;
    // udp = 6 (size = 1, percent = 2, peak = 3, dropped = 4); no drops is
    // sent as 0, where "not counted" is left out.
    let hb = Heartbeat {
        udp: Some(UdpBufferUse {
            size: 300,
            percent: 2,
            peak: 96,
            dropped: Some(0),
        }),
        ..Heartbeat::default()
    };
    assert_eq!(
        hb.encode_to_vec(),
        [0x32, 0x09, 0x08, 0xAC, 0x02, 0x10, 0x02, 0x18, 0x60, 0x20, 0x00]
    );
}

#[test]
fn resume_totals_golden_bytes() {
    // resume_totals = 28, listed_settled = 2, placed_before = 3
    let t = received(receiver_frame::Msg::ResumeTotals(ResumeTotals {
        listed: None,
        listed_settled: 4,
        placed_before: Some(6),
    }));
    assert_eq!(t, [0xE2, 0x01, 0x04, 0x10, 0x04, 0x18, 0x06]);
}

#[test]
fn list_room_golden_bytes() {
    // list_room = 17, records = 1 (varint 300)
    let room = received(receiver_frame::Msg::ListRoom(ListRoom { records: 300 }));
    assert_eq!(room, [0x8A, 0x01, 0x03, 0x08, 0xAC, 0x02]);
}

#[test]
fn may_place_golden_bytes() {
    // may_place = 20, file_id = 1 (varint 300), gen = 2
    let m = received(receiver_frame::Msg::MayPlace(MayPlace {
        file_id: 300,
        gen: 2,
    }));
    assert_eq!(m, [0xA2, 0x01, 0x05, 0x08, 0xAC, 0x02, 0x10, 0x02]);
}

#[test]
fn need_chunks_golden_bytes() {
    // need = 19, file_id = 1 (varint 300), chunk_idx = 2 (packed), list = 4
    let n = received(receiver_frame::Msg::Need(NeedChunks {
        file_id: 300,
        chunk_idx: vec![1, 2],
        list: 2,
        ..Default::default()
    }));
    assert_eq!(
        n,
        [0x9A, 0x01, 0x09, 0x08, 0xAC, 0x02, 0x12, 0x02, 0x01, 0x02, 0x20, 0x02]
    );
}

#[test]
fn place_verdict_golden_bytes() {
    // place_verdict = 4, file_id = 1, changed = 2, gen = 3
    let v = sent(sender_frame::Msg::PlaceVerdict(PlaceVerdict {
        file_id: 7,
        changed: true,
        gen: 4,
    }));
    assert_eq!(v, [0x22, 0x06, 0x08, 0x07, 0x10, 0x01, 0x18, 0x04]);
}

#[test]
fn links_checked_golden_bytes() {
    // links_checked = 9, empty
    let l = sent(sender_frame::Msg::LinksChecked(
        irsync_proto::v1::LinksChecked {},
    ));
    assert_eq!(l, [0x4A, 0x00]);
}

/// The two frames' field numbers do not overlap: one role's frame read as
/// the other's holds no message.
#[test]
fn a_frame_of_the_other_role_holds_no_message() {
    let need = received(receiver_frame::Msg::Need(NeedChunks {
        file_id: 1,
        ..Default::default()
    }));
    assert_eq!(SenderFrame::decode(need.as_slice()).unwrap().msg, None);
    let verdict = sent(sender_frame::Msg::PlaceVerdict(PlaceVerdict {
        file_id: 1,
        changed: false,
        gen: 1,
    }));
    assert_eq!(ReceiverFrame::decode(verdict.as_slice()).unwrap().msg, None);
}

#[test]
fn listing_frame_golden_bytes() {
    use irsync_proto::v1::{listing_frame::Frame, ListingEnd, ListingFrame};
    // end = 3, incomplete = 1, count = 2
    let f = ListingFrame {
        frame: Some(Frame::End(ListingEnd {
            incomplete: true,
            count: 5,
            foreign_links: 0,
        })),
    };
    assert_eq!(f.encode_to_vec(), [0x1A, 0x04, 0x08, 0x01, 0x10, 0x05]);
    // foreign_links = 3
    let f = ListingFrame {
        frame: Some(Frame::End(ListingEnd {
            incomplete: false,
            count: 1,
            foreign_links: 2,
        })),
    };
    assert_eq!(f.encode_to_vec(), [0x1A, 0x04, 0x10, 0x01, 0x18, 0x02]);
}

#[test]
fn session_done_warnings_and_foreign_links_golden_bytes() {
    use irsync_proto::v1::{ListTotals, SessionDone};
    // done = the field below; listed = 11 holding foreign_links = 6;
    // warnings = 12, a repeated string
    let d = SessionDone {
        listed: Some(ListTotals {
            foreign_links: 1,
            ..ListTotals::default()
        }),
        warnings: vec!["w".into()],
        ..SessionDone::default()
    };
    assert_eq!(
        d.encode_to_vec(),
        [0x5A, 0x02, 0x30, 0x01, 0x62, 0x01, b'w']
    );
}

#[test]
fn chunk_list_start_golden_bytes() {
    // chunk_list_start = 1, with a nested Hash, SourceStat and ChunkRecord
    let start = sent(sender_frame::Msg::ChunkListStart(ChunkListStart {
        file_id: 1,
        whole_hash: Some(Hash {
            bytes: vec![0xAB; 2],
        }),
        total: 3,
        stat: Some(SourceStat {
            size: 2,
            mtime_sec: 6,
            mtime_nsec: 7,
            ctime_sec: 11,
            ctime_nsec: 12,
            inode: 13,
            mode: 8,
            uid: 9,
            gid: 10,
        }),
        user: "u".into(),
        group: "g".into(),
        chunks: vec![ChunkRecord {
            len: 5,
            hash: Some(Hash { bytes: vec![0xCD] }),
        }],
    }));
    assert_eq!(
        start,
        [
            0x0A, 0x2D, 0x08, 0x01, 0x12, 0x04, 0x0A, 0x02, 0xAB, 0xAB, 0x18, 0x03, 0x22, 0x12,
            0x08, 0x02, 0x10, 0x06, 0x18, 0x07, 0x20, 0x0B, 0x28, 0x0C, 0x30, 0x0D, 0x38, 0x08,
            0x40, 0x09, 0x48, 0x0A, 0x2A, 0x01, 0x75, 0x32, 0x01, 0x67, 0x3A, 0x07, 0x08, 0x05,
            0x12, 0x03, 0x0A, 0x01, 0xCD
        ]
    );
}

#[test]
fn data_stream_header_golden_bytes() {
    let h = DataStreamHeader {
        session_id: vec![1, 2],
        file_id: 3,
        offset: 4,
        length: 5,
        first_chunk_idx: 6,
    };
    assert_eq!(
        h.encode_to_vec(),
        [0x0A, 0x02, 0x01, 0x02, 0x10, 0x03, 0x18, 0x04, 0x20, 0x05, 0x28, 0x06]
    );
}

#[test]
fn admin_commit_golden_bytes() {
    use irsync_proto::v1::{admin_request::Msg, AdminRequest, Commit};
    // commit = 2, an empty message
    let m = AdminRequest {
        msg: Some(Msg::Commit(Commit {})),
    };
    assert_eq!(m.encode_to_vec(), [0x12, 0x00]);
}

#[test]
fn admin_nack_golden_bytes() {
    use irsync_proto::v1::Nack;
    // change = 1, reason = 2
    let n = Nack {
        change: 2,
        reason: "x".into(),
    };
    assert_eq!(n.encode_to_vec(), [0x08, 0x02, 0x12, 0x01, 0x78]);
}

#[test]
fn hello_golden_bytes_carry_protocol_version_16() {
    use irsync_proto::v1::{hello, Hello, OpenAdmin, PlatformFamily};
    // protocol_version = 1, admin = 9 (an empty OpenAdmin), platform = 10
    let h = Hello {
        protocol_version: irsync_proto::PROTOCOL_VERSION,
        request: Some(hello::Request::Admin(OpenAdmin {})),
        platform: PlatformFamily::Windows as i32,
        ..Default::default()
    };
    assert_eq!(h.encode_to_vec(), [0x08, 0x10, 0x4A, 0x00, 0x50, 0x02]);
}

#[test]
fn pair_hello_golden_bytes() {
    use irsync_proto::v1::{hello, Hello, PairRequest, PlatformFamily};
    // pair = 11 { secret = 1, name = 2 }, platform = 10
    let h = Hello {
        protocol_version: irsync_proto::PROTOCOL_VERSION,
        request: Some(hello::Request::Pair(PairRequest {
            secret: vec![0xAB],
            name: "a".into(),
        })),
        platform: PlatformFamily::Unix as i32,
        ..Default::default()
    };
    assert_eq!(
        h.encode_to_vec(),
        [0x08, 0x10, 0x5A, 0x06, 0x0A, 0x01, 0xAB, 0x12, 0x01, 0x61, 0x50, 0x01]
    );
}

#[test]
fn invite_admin_golden_bytes() {
    use irsync_proto::v1::{admin_request, AdminRequest, CreateInvite, InviteGrant};
    // create_invite = 5 { grants = 1 { export = 1, ro = 2 }, lifetime_secs = 2 }
    let r = AdminRequest {
        msg: Some(admin_request::Msg::CreateInvite(CreateInvite {
            grants: vec![InviteGrant {
                export: "p".into(),
                ro: true,
            }],
            lifetime_secs: 60,
        })),
    };
    assert_eq!(
        r.encode_to_vec(),
        [0x2A, 0x09, 0x0A, 0x05, 0x0A, 0x01, 0x70, 0x10, 0x01, 0x10, 0x3C]
    );
}

#[test]
fn folders_admin_golden_bytes() {
    use irsync_proto::v1::{
        admin_reply, admin_request, read, AdminReply, AdminRequest, Folders, Read, ReadFolders,
    };
    // read = 3 { folders = 5 { path = 1 } }
    let r = AdminRequest {
        msg: Some(admin_request::Msg::Read(Read {
            what: Some(read::What::Folders(ReadFolders { path: "~".into() })),
        })),
    };
    assert_eq!(
        r.encode_to_vec(),
        [0x1A, 0x05, 0x2A, 0x03, 0x0A, 0x01, 0x7E]
    );
    // folders = 11 { names = 3, more = 4 }
    let a = AdminReply {
        msg: Some(admin_reply::Msg::Folders(Folders {
            names: vec!["a".into()],
            more: true,
            ..Folders::default()
        })),
    };
    assert_eq!(
        a.encode_to_vec(),
        [0x5A, 0x05, 0x1A, 0x01, 0x61, 0x20, 0x01]
    );
}

#[test]
fn compression_golden_bytes() {
    use irsync_proto::v1::{Compression, DataChunk, SyncRequest};
    // An optional enum set to its default value is still sent: zstd.
    // SyncRequest.compress = 29 (two-byte tag), DataChunk.compression = 3.
    let zstd = Some(Compression::Zstd as i32);
    let r = SyncRequest {
        compress: zstd,
        ..Default::default()
    };
    assert_eq!(r.encode_to_vec(), [0xE8, 0x01, 0x00]);
    let d = DataChunk {
        data: vec![0xAB].into(),
        ops: vec![],
        compression: zstd,
        unchanged_list: None,
    };
    assert_eq!(d.encode_to_vec(), [0x0A, 0x01, 0xAB, 0x18, 0x00]);
    assert_eq!(DataChunk::default().encode_to_vec(), [0u8; 0]);
}

#[test]
fn stream_mark_golden_bytes() {
    use irsync_proto::v1::DataChunk;
    // DataChunk.unchanged_list = 4, alone: the mark that ends a data stream.
    let d = DataChunk {
        unchanged_list: Some(3),
        ..Default::default()
    };
    assert_eq!(d.encode_to_vec(), [0x20, 0x03]);
}

#[test]
fn modify_window_golden_bytes() {
    use irsync_proto::v1::SyncRequest;
    // SyncRequest.modify_window = 30 (two-byte tag); 0 is not sent.
    let r = SyncRequest {
        modify_window: 1,
        ..Default::default()
    };
    assert_eq!(r.encode_to_vec(), [0xF0, 0x01, 0x01]);
    assert_eq!(SyncRequest::default().encode_to_vec(), [0u8; 0]);
}

#[test]
fn delete_system_files_golden_bytes() {
    use irsync_proto::v1::SyncRequest;
    // SyncRequest.delete_system_files = 31 (two-byte tag)
    let r = SyncRequest {
        delete_system_files: true,
        ..Default::default()
    };
    assert_eq!(r.encode_to_vec(), [0xF8, 0x01, 0x01]);
}

#[test]
fn hello_ack_platform_golden_bytes() {
    use irsync_proto::v1::{HelloAck, PlatformFamily};
    // platform = 5
    let a = HelloAck {
        platform: PlatformFamily::Unix as i32,
        ..Default::default()
    };
    assert_eq!(a.encode_to_vec(), [0x28, 0x01]);
}

#[test]
fn hello_ack_socket_buffers_golden_bytes() {
    use irsync_proto::v1::{socket_buffers::Os, HelloAck, SocketBuffers};
    // socket_buffers = 6 (recv = 1, send = 2, os = 3)
    let a = HelloAck {
        socket_buffers: Some(SocketBuffers {
            recv: 1,
            send: 2,
            os: Os::Linux as i32,
        }),
        ..Default::default()
    };
    assert_eq!(
        a.encode_to_vec(),
        [0x32, 0x06, 0x08, 0x01, 0x10, 0x02, 0x18, 0x01]
    );
}

#[test]
fn a_hello_without_a_platform_decodes_as_unspecified() {
    use irsync_proto::v1::{Hello, PlatformFamily};
    let h = Hello::decode(&[0x08, 0x0A][..]).unwrap();
    assert_eq!(h.platform(), PlatformFamily::Unspecified);
    assert_eq!(h.protocol_version, 10);
}

#[test]
fn hello_reply_error_golden_bytes() {
    // error = 1 (code = 1, message = 2). Hello.protocol_version and this
    // field keep their numbers in every version, so a refusal for a version
    // mismatch stays readable.
    use irsync_proto::v1::{error::Code, hello_reply, Error, HelloReply};
    let r = HelloReply {
        reply: Some(hello_reply::Reply::Error(Error {
            code: Code::VersionMismatch as i32,
            message: "x".into(),
        })),
    };
    assert_eq!(
        r.encode_to_vec(),
        [0x0A, 0x05, 0x08, 0x04, 0x12, 0x01, 0x78]
    );
}

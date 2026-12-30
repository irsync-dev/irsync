//! The `pbwalk` binary: its exit status and what it says on stderr.

use std::net::Ipv6Addr;
use std::path::Path;
use std::process::{Command, Output};

use irsync_proto::capture::v1::{record::Msg, Record};
use irsync_proto::v1;
use prost::Message as _;

const A: Ipv6Addr = Ipv6Addr::new(0xfd69, 0x7273, 0, 0, 0, 0, 0, 1);

fn hello_record(encoded_len: Option<u32>) -> Record {
    let hello = v1::Hello {
        protocol_version: 5,
        request: Some(v1::hello::Request::Probe(v1::Probe {
            path: b"m".to_vec(),
        })),
        ..Default::default()
    };
    Record {
        side: 1,
        direction: 1,
        encoded_len: encoded_len.unwrap_or(hello.encoded_len() as u32),
        msg: Some(Msg::Hello(hello)),
        ..Default::default()
    }
}

fn capture(records: &[Record]) -> Vec<u8> {
    let mut f = pbcap::pcapng::section_header();
    f.extend(pbcap::pcapng::interface(
        pbcap::LINKTYPE_WIRESHARK_UPPER_PDU,
        0,
    ));
    for r in records {
        let pdu = pbcap::pcapng::exported_pdu("irsync", A, A, 1, 1, &r.encode_to_vec());
        f.extend(pbcap::pcapng::packet(1, &pdu));
    }
    f
}

/// This crate's copy of irsync's `.proto` files.
const PROTOS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/proto");

fn pbwalk(file: &Path, extra: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_pbwalk"))
        .args(["--proto-path", PROTOS])
        .args(extra)
        .arg(file)
        .output()
        .unwrap()
}

fn write(dir: &Path, bytes: &[u8]) -> std::path::PathBuf {
    let path = dir.join("c.pcapng");
    std::fs::write(&path, bytes).unwrap();
    path
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn good_capture_exits_0() {
    let dir = tempfile::tempdir().unwrap();
    let file = write(dir.path(), &capture(&[hello_record(None)]));
    let out = pbwalk(&file, &[]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(String::from_utf8_lossy(&out.stdout).contains("protocol_version = 5"));
    assert!(out.stderr.is_empty(), "{}", stderr(&out));
}

#[test]
fn mismatch_exits_1_and_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let file = write(dir.path(), &capture(&[hello_record(Some(1))]));
    let out = pbwalk(&file, &[]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr(&out).contains("do not add up"), "{}", stderr(&out));
}

#[test]
fn truncated_exits_1_and_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let whole = capture(&[hello_record(None), hello_record(None)]);
    let file = write(dir.path(), &whole[..whole.len() - 5]);
    let out = pbwalk(&file, &[]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr(&out).contains("cut off"), "{}", stderr(&out));
}

#[test]
fn bad_type_exits_2() {
    let dir = tempfile::tempdir().unwrap();
    let file = write(dir.path(), &capture(&[hello_record(None)]));
    let out = pbwalk(&file, &["--type", "no.such.Type"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("no.such.Type"), "{}", stderr(&out));
    assert!(out.stdout.is_empty());
}

#[test]
fn no_proto_path_exits_2_and_says_to_pass_it() {
    let dir = tempfile::tempdir().unwrap();
    let file = write(dir.path(), &capture(&[hello_record(None)]));
    let out = Command::new(env!("CARGO_BIN_EXE_pbwalk"))
        .arg(&file)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(
        stderr(&out).contains("pass --proto-path DIR"),
        "{}",
        stderr(&out)
    );
    assert!(out.stdout.is_empty());
}

#[test]
fn missing_file_exits_2() {
    let dir = tempfile::tempdir().unwrap();
    let out = pbwalk(&dir.path().join("none.pcapng"), &[]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("none.pcapng"), "{}", stderr(&out));
    assert!(out.stdout.is_empty());
}

#[test]
fn malformed_block_exits_1_and_says_where_it_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let mut bytes = capture(&[]);
    // Where the first packet should be: a block whose two lengths differ.
    bytes.extend_from_slice(&6u32.to_le_bytes());
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&[0; 4]);
    bytes.extend_from_slice(&20u32.to_le_bytes());
    let file = write(dir.path(), &bytes);
    let out = pbwalk(&file, &[]);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    let err = stderr(&out);
    assert!(
        err.contains(
            "pbwalk: stopped reading: not a capture file this tool reads: \
             a block's two lengths differ; totals cover what was read"
        ),
        "{err}"
    );
    assert!(!err.contains("cut off"), "{err}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("By message"));
}

#[test]
fn version_flag_prints_the_long_version() {
    let out = Command::new(env!("CARGO_BIN_EXE_pbwalk"))
        .arg("--version")
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        format!("pbwalk {}\n", pbwalk::VERSION)
    );
    // Built in a checkout, so the commit follows the version.
    let v = pbwalk::VERSION;
    assert!(
        v.starts_with(concat!(env!("CARGO_PKG_VERSION"), " (")),
        "{v}"
    );
}

fn hello() -> v1::Hello {
    v1::Hello {
        protocol_version: 5,
        ..Default::default()
    }
}

/// `pbwalk --type irsync.v1.Hello` on a file with `bytes`.
fn plain(bytes: &[u8], extra: &[&str]) -> Output {
    let dir = tempfile::tempdir().unwrap();
    let file = write(dir.path(), bytes);
    pbwalk(&file, &[&["--type", "irsync.v1.Hello"], extra].concat())
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn message_input_lists_one_message() {
    let out = plain(&hello().encode_to_vec(), &["--input", "message"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.starts_with("#1  Hello  2 B\n"), "{text}");
    assert!(text.contains("protocol_version = 5"), "{text}");
    assert!(text.contains("Totals: 1 message read; 2 B"), "{text}");
    for only_capture in ["direction", "capture", "event", "packet"] {
        assert!(!text.contains(only_capture), "{only_capture}: {text}");
    }
}

#[test]
fn stream_input_lists_every_message_with_its_prefix() {
    let mut bytes = hello().encode_length_delimited_to_vec();
    bytes.extend(hello().encode_length_delimited_to_vec());
    let out = plain(&bytes, &["--input", "stream"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("#2  Hello  2 B + 1 B prefix\n"), "{text}");
    assert!(
        text.contains("Totals: 2 messages read; 6 B, length prefixes (2 B) included"),
        "{text}"
    );
    let out = plain(&bytes, &["--input", "stream", "--message", "2"]);
    let text = stdout(&out);
    assert!(!text.contains("#1 "), "{text}");
    assert!(text.contains("Totals: 1 message of 2 read; 3 B"), "{text}");
}

#[test]
fn cut_stream_lists_what_came_before_and_exits_1() {
    let mut bytes = hello().encode_length_delimited_to_vec();
    bytes.extend([200, 1, 8]);
    let out = plain(&bytes, &["--input", "stream"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr(&out).contains("cut off"), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("#1  Hello"), "{text}");
    assert!(
        text.contains("! stopped reading after 1 message:"),
        "{text}"
    );
}

#[test]
fn plain_input_needs_a_type() {
    let dir = tempfile::tempdir().unwrap();
    let file = write(dir.path(), &hello().encode_to_vec());
    for input in ["message", "stream"] {
        let out = pbwalk(&file, &["--input", input]);
        assert_eq!(out.status.code(), Some(2));
        assert!(stderr(&out).contains("--type"), "{}", stderr(&out));
    }
}

#[test]
fn plain_input_refuses_capture_options() {
    for option in [
        &["--where", "side=1"][..],
        &["--group-by", "side"],
        &["--message-type", "Hello"],
        &["--no-unwrap"],
    ] {
        let out = plain(&[], &[&["--input", "message"], option].concat());
        assert_eq!(out.status.code(), Some(2), "{option:?}");
        assert!(stderr(&out).contains(option[0]), "{}", stderr(&out));
    }
    let out = plain(&[], &["--input", "stream", "--prefix", "none"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("--prefix"), "{}", stderr(&out));
}

#[test]
fn bytes_that_do_not_parse_exit_1() {
    // A tag without its value: alone, and after a field that is whole.
    for bytes in [&[0x08][..], &[0x08, 5, 0x08]] {
        let out = plain(bytes, &["--input", "message"]);
        assert_eq!(out.status.code(), Some(1), "{}", stdout(&out));
        assert!(
            stdout(&out).contains("1 byte does not parse"),
            "{}",
            stdout(&out)
        );
    }
}

#[test]
fn plain_data_without_input_says_which_flag_to_pass() {
    let out = plain(&hello().encode_to_vec(), &[]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("--input"), "{}", stderr(&out));
}

#[test]
fn a_nested_message_that_does_not_parse_exits_1() {
    let mut bytes = v1::Hello {
        request: Some(v1::hello::Request::Probe(v1::Probe {
            path: b"m".to_vec(),
        })),
        ..Default::default()
    }
    .encode_to_vec();
    // The path's length, now longer than the message around it.
    let n = bytes.len();
    assert_eq!(bytes[n - 2..], [1, b'm']);
    bytes[n - 2] = 5;
    let out = plain(&bytes, &["--input", "message"]);
    assert_eq!(out.status.code(), Some(1), "{}", stdout(&out));
    assert!(
        stdout(&out).contains("3 bytes do not parse"),
        "{}",
        stdout(&out)
    );
}

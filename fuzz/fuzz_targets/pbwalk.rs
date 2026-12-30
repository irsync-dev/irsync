#![no_main]
use std::sync::LazyLock;

use pbwalk::{Parser as _, Schema};

static SCHEMA: LazyLock<Schema> =
    LazyLock::new(|| Schema::from_descriptor_set(irsync_proto::FILE_DESCRIPTOR_SET).unwrap());

// Any bytes as a record: the walker gives every byte to exactly one field.
// Any bytes as a capture file, unwrapped and as-is, with and without the
// hex columns, and as plain protobuf data: pbwalk must not panic.
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let record = SCHEMA.message("irsync.capture.v1.Record").unwrap();
    assert_eq!(pbwalk::own_bytes(&pbwalk::walk(&record, data)), data);
    for extra in [
        &[][..],
        &["--no-unwrap"][..],
        &["-C"][..],
        &["-C", "--no-unwrap"][..],
        &["-C", "--input", "message", "--type", "irsync.v1.Hello"][..],
        &["-C", "--input", "stream", "--type", "irsync.v1.Hello"][..],
    ] {
        let args = pbwalk::Args::parse_from(["pbwalk", "--full", "x"].iter().chain(extra));
        let _ = pbwalk::run_with(&SCHEMA, &args, data, &mut std::io::sink());
    }
});

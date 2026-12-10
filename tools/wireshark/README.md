# Wireshark and irsync captures

`IRSYNC_CAPTURE=<file>` makes irsync write every protocol message to a
pcapng file. It opens in stock Wireshark, with no plugin. Each packet is one
`irsync.capture.v1.Record` (`crates/irsync-proto/proto/irsync/capture/v1/record.proto`), which
Wireshark decodes with its built-in protobuf dissector. Fake addresses: the
daemon is `fd69:7273::1:0:0`, clients are `fd69:7273::<connection>`.

For byte counts, see "Count the bytes" in
`book/src/contributing/protocol-debugging.md`: `pbwalk` lists every field
of a capture with its size.

## Files

- `open-capture.py FILE` starts `wireshark` with the two settings below and
  the `crates/irsync-proto/proto/` directory found relative to the script. Nothing is saved.
  uv runs it; `open-capture.sh` and `open-capture.cmd` are stand-ins that
  start it. `wireshark` must be on `PATH`. On macOS it may not be: add
  `/Applications/Wireshark.app/Contents/MacOS` to `PATH`.
- `profile/` is a Wireshark configuration profile for those who want the
  settings kept. In Wireshark: Configuration Profiles, Import, From
  Directory, pick `profile/`. Then edit the one line in
  Preferences, Protocols, Protobuf, Protobuf search paths so it points to
  `crates/irsync-proto/proto/` in your clone (the shipped line is `~/irsync/crates/irsync-proto/proto`, which
  Wireshark does not expand; use the full path).

The two settings, also usable with `tshark`. The search path must be
absolute: Wireshark does not resolve a relative one against the current
directory.

```sh
-o protobuf.default_type:irsync.capture.v1.Record
-o 'uat:protobuf_search_paths:"/full/path/to/irsync/crates/irsync-proto/proto","TRUE"'
```

## tshark on Ubuntu

Ubuntu ships an AppArmor profile for `tshark` (`/etc/apparmor.d/tshark`)
that lets it read `/tmp` but not your home directory. With the clone in your
home, tshark cannot read `crates/irsync-proto/proto/`, says nothing, and shows every packet as
`Message: <UNKNOWN>`. `sudo journalctl -k | grep 'profile="tshark"'` shows
the denials. Copy the protos out first:

```sh
cp -r crates/irsync-proto/proto /tmp/irsync-proto
```

and give `/tmp/irsync-proto` as the search path. The Wireshark GUI has no
such profile and reads `crates/irsync-proto/proto/` in place.

## Checking the layout by hand

The test in `crates/irsync/tests/capture.rs` runs tshark by itself when it is
installed, and fails unless every packet decodes as a `Record`. To get a
capture to look at:

```sh
IRSYNC_KEEP_CAPTURE=/tmp/cap cargo test -q -p irsync --test capture
```

then, from the repository root (use `/tmp/irsync-proto` instead of
`$PWD/crates/irsync-proto/proto` on Ubuntu, see above):

```sh
tshark -r /tmp/cap/c.pcapng -o protobuf.default_type:irsync.capture.v1.Record \
  -o "uat:protobuf_search_paths:\"$PWD/crates/irsync-proto/proto\",\"TRUE\"" -V | grep -m3 'irsync.v1.Hello'
tshark -r /tmp/cap/c.pcapng -o protobuf.default_type:irsync.capture.v1.Record \
  -o "uat:protobuf_search_paths:\"$PWD/crates/irsync-proto/proto\",\"TRUE\"" -q -z flow,any,network
```

The first prints `Message: irsync.v1.Hello` lines. The second draws rows
between `fd69:7273::1:0:0` and a `fd69:7273::<connection>` address, each
labelled with the record's fields, such as `side=SIDE_CLIENT
direction=DIRECTION_SENT stream=STREAM_KIND_CONTROL ... hello`.

Checked with tshark 4.6.4: every message kind decodes, and the flow graph
shows both sides.

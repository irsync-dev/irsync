# ADR-0067: Tell pbwalk the input format with one flag

- **Status:** Accepted
- **Date:** 2026-12-24
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `pbwalk`, `area:protocol`, `area:fileset`
- **Issues:** [#1033](https://github.com/irsync-dev/irsync/issues/1033)
- **Pull requests:** [#1159](https://github.com/irsync-dev/irsync/pull/1159)
- **Supersedes:** none

## Summary

`pbwalk` reads two more kinds of file: one protobuf message, and a stream
of messages that each start with their length. The new flag `--input` says
which: `capture` (the default), `message` or `stream`. `pbwalk` does not
guess, because the first bytes of a capture can also start a protobuf
message.

## Context

`pbwalk` lists every field of a protobuf message with its size. Since
[#771](https://github.com/irsync-dev/irsync/issues/771) it has no messages
built in and loads any `.proto` files with `--proto-path`. But it reads
only pcapng captures in irsync's own format (`crates/pbcap`), so nobody can
use it on ordinary protobuf data.

The code that walks a message and counts its bytes already works for any
type. What is missing is reading the file, and output without the things
only a capture has: a time, addresses, a direction and cut content.

ADR-0028-protocol-capture-and-pbwalk left other input formats out, and
asked that they stay easy to add.

### Requirements

- Must: read a file that holds one message.
- Must: read a stream of messages, each after its length as a varint. This
  is what protobuf's own "delimited" functions write.
- Must: leave today's commands for captures as they are.
- Must: never panic on any bytes, and not reserve memory for a length that
  the file only claims.
- Must: say so, and exit with 1, when bytes do not parse or the file is cut
  off.

### Out of scope

- A page for `pbwalk` on irsync.org, and shipping it in releases. It is an
  internal debugging tool for now.
- Ordinary network captures, such as gRPC over TCP.
- Other length prefixes, such as four bytes.
- Protobuf groups, an old feature that `pbwalk` does not parse.

## Options considered

### Option 1: One flag, `--input`

- **Good:** clear, one place to document, and room for more formats.
- **Bad:** one more flag to type for ordinary data.
- **Cost to build:** small; `crates/pbwalk` only.
- **Cost to reverse:** small while `pbwalk` is not shipped.

### Option 2: Guess from the first bytes

- **Good:** nothing to type.
- **Bad:** wrong for some files. A capture starts with `0a 0d 0d 0a`. In
  protobuf, `0a 0d` starts field 1 with 13 bytes. A message and a stream
  cannot be told apart for certain either.

### Option 3: A command for each format

- **Good:** each command lists only the options it takes.
- **Bad:** today's commands would change, and the commands would share
  almost all their options.

## Decision

We will add `--input capture|message|stream` to `pbwalk`, with `capture` as
the default.

- **`--type`** must be given for `message` and `stream`. For a capture the
  default stays `irsync.capture.v1.Record`.
- **`stream`** counts each length prefix with the bytes it really takes in
  the file.
- **Options that need a capture** (`--where`, `--group-by`,
  `--message-type`, `--no-unwrap`) stop `pbwalk` with exit code 2 for the
  other two. So does `--prefix none` with `stream`.
- **The output** leaves out the time, the addresses, the table by direction
  and the row for bytes that are not in the capture.
- **Bytes that do not parse** mark the message with `DOES NOT ADD UP`, and
  `pbwalk` exits with 1. The usual cause is the wrong `--type` or
  `--input`.
- **A stream that is cut off** lists the messages before the cut, says where
  it stopped, and exits with 1.
- **A message over 2 GiB** is refused: protobuf allows none.

## Consequences

### What gets better

- `pbwalk` works on protobuf data that has nothing to do with irsync.

### What gets worse, or harder

- The listing and the totals have two forms, with and without a capture.

### Risks

- A wrong `--type` can still parse, because protobuf data does not name its
  type. The listing then shows numbers in place of field names.

## Impact

- **Users:** none; `pbwalk` is not shipped. Contributors get a new flag.
- **Wire protocol:** None.
- **Stored state:** None.
- **Security:** None. The new readers are fuzzed.
- **Platforms:** None.
- **Dependencies:** None.
- **Performance:** a message is held in memory while it is listed, as with
  a capture.
- **Documentation:** `book/src/contributing/protocol-debugging.md` and the
  crate's README.

## Implementation

One pull request: the two readers in `crates/pbwalk/src/input.rs`, the flag,
the output, the fuzz target and the book.

### How we will know it works

- Tests of the program for both formats, a cut stream, a missing `--type`
  and bytes that do not parse.
- The `pbwalk` fuzz target runs both formats on any bytes.

### When to revisit

- When `pbwalk` is to be shipped or gets its page: whether `capture` is
  still the right default then.

## References

- ADR-0028-protocol-capture-and-pbwalk: how `pbwalk` came to be.
- ADR-0063-project-pages: why `pbwalk` has no page yet.

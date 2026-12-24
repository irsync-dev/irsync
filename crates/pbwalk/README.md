# pbwalk

Shows where the bytes go in a protobuf capture, field by field. Pass it the
directory with your `.proto` files as `--proto-path DIR`. See [Trace and capture the protocol](https://irsync.org/book/contributing/protocol-debugging) in the book.

This crate is part of [irsync](https://irsync.org), a one-way directory
synchroniser in the mould of rsync, rebuilt for today's networks. It can be
used on its own, but its API may still change in any release.
To use irsync itself, install the `irsync` crate or see
[Install](https://irsync.org/book/introduction#install).

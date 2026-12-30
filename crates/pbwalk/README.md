# pbwalk

Shows where the bytes go in protobuf messages, field by field. It reads a file
with one message, a stream of messages that each start with their length, or
a capture:

```sh
pbwalk --proto-path protos --type my.package.Order --input message order.bin
pbwalk --proto-path protos --type my.package.Order --input stream orders.bin
```

`--proto-path DIR` is the directory with your `.proto` files. See [Trace and capture the protocol](https://irsync.org/book/contributing/protocol-debugging) in the book.

This crate is part of [irsync](https://irsync.org), a one-way directory
synchroniser in the mould of rsync, rebuilt for today's networks. It can be
used on its own, but its API may still change in any release.
To use irsync itself, install the `irsync` crate or see
[Install](https://irsync.org/book/introduction#install).

# irsync-proto

The messages irsync's two ends send each other, and the content-defined chunking they share.

This crate is part of [irsync](https://irsync.org), a one-way directory
synchroniser in the mould of rsync, rebuilt for today's networks. It is
built for irsync's own programs and has no stable API: it may change in any
release.
To use irsync itself, install the `irsync` crate or see
[Install](https://irsync.org/book/introduction#install).

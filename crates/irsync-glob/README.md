# irsync-glob

The wildcard matcher behind irsync's `--exclude` and `--include` patterns: a glob over raw bytes.

This crate is part of [irsync](https://irsync.org), a one-way directory
synchroniser in the mould of rsync, rebuilt for today's networks. It can be
used on its own, but its API may still change in any release.
To use irsync itself, install the `irsync` crate or see
[Install](https://irsync.org/book/introduction#install).

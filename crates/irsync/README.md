# irsync

irsync is a one-way directory synchroniser in the mould of rsync, rebuilt for
today's networks. It runs on both ends of a transfer and connects through
[iroh](https://iroh.computer), so two machines find each other through NATs
and firewalls without port forwarding, dynamic DNS or SSH tunnels. Traffic is
encrypted end to end, and each side is known by its key.

A sync session outlives any single network connection: when the wifi drops,
the laptop sleeps or the process is killed, running the same command again
resumes where it stopped.

> **Beta.** irsync is young. The command line and the network protocol may
> still change, also in later versions. Changes are backward compatible from
> v0.1.0 on, but not until v0.1.0 is out. Keep another copy of anything you
> sync with irsync.

## Install

Cargo does not pick a beta on its own, so name the version:

```sh
cargo install irsync@0.1.0-beta.12
```

Install it on the server too, or let `irsync pair` set the server up over
ssh. `cargo install` installs no man pages; the
[command-line reference](https://irsync.org/book/reference/command-line)
has the same text. Other ways to install, with the man pages and
`fileset`, are in [Install](https://irsync.org/book/introduction#install).

## Example

Push a photo library to a server you can already reach with `ssh myserver`.
Set the server up once, then push:

```sh
irsync pair myserver
irsync -av ~/Photos/ myserver:/srv/photos/
```

The flags are rsync's, but irsync is not a drop-in replacement: both ends
must run irsync, and some rsync options are missing. See
[Known limitations](https://irsync.org/book/reference/limitations) and the
[book](https://irsync.org/book/).

## License

MIT; see [LICENSE](https://github.com/irsync-dev/irsync/blob/main/LICENSE).

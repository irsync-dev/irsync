# irsync

[![CI](https://github.com/irsync-dev/irsync/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/irsync-dev/irsync/actions/workflows/ci.yml)
[![OpenSSF Scorecard](https://api.scorecard.dev/projects/github.com/irsync-dev/irsync/badge)](https://scorecard.dev/viewer/?uri=github.com/irsync-dev/irsync)
[![OpenSSF Best Practices](https://www.bestpractices.dev/projects/17931/badge)](https://www.bestpractices.dev/projects/17931)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Status: beta](https://img.shields.io/badge/status-beta-orange.svg)
[![Chat on Discord](https://img.shields.io/badge/chat-on%20Discord-5865F2.svg)](https://irsync.org/chat)

irsync copies a directory tree from one machine to another and keeps the copy
up to date: each run sends only what changed since the last one. It is a
one-way directory synchroniser in the mould of rsync, rebuilt for today's
networks. It runs on both ends of a transfer, and it ships with `fileset`, a
separate tool that checks that a copy is exact.

> **Beta.** irsync is young. The command line and the network protocol may
> still change, also in later versions. From v0.1.0 on, changes are backward
> compatible, and a new version converts the files an older one keeps on disk.
> Until v0.1.0, neither holds, and two versions may not talk to each other.
> Keep another copy of anything you sync with irsync.

## What it does

- **No open ports.** The two machines find each other through
  [iroh](https://iroh.computer), and get through NATs and firewalls without
  port forwarding, dynamic DNS or SSH tunnels. The server is reached by its
  key, its iroh identity, not by an address. When no direct path can be
  found, a relay helps the two sides connect; it cannot read the data. See
  [Connections](https://irsync.org/book/explanation/connections) and
  [Connect directly or through a relay](https://irsync.org/book/how-to/direct-and-relay).
- **Only the keys you allow.** Traffic is encrypted end to end, and each side
  is known by its key. The client connects only to the server key it was
  given, and the server lets in only the client keys it has granted. See
  [Identity and trust](https://irsync.org/book/explanation/identity-and-trust).
- **Survives a bad network.** A sync outlives any single network connection.
  When hotel wifi drops, the laptop sleeps or the process is killed, run the
  same command again and it resumes where it stopped, without starting the
  transfer over. See
  [Sessions and resume](https://irsync.org/book/explanation/sessions-and-resume).
- **Built to fill the link.** Many files are in flight at once, scanning runs
  alongside the transfer, and an index on disk makes repeat runs over a
  large, mostly unchanged tree cheap. See
  [The transfer algorithm](https://irsync.org/book/explanation/transfer-algorithm).
- **Correctness first.** A completed `irsync -a --delete` of a source that
  is not changing leaves an exact copy, and you can check it yourself with
  `fileset`. See
  [How we verify irsync's correctness](https://irsync.org/book/explanation/correctness).

## If you know rsync

The command line is rsync's: the flags irsync shares with rsync are spelled
the same, so `irsync -av SRC/ HOST:DEST/` does what you expect, and the
trailing-slash rule holds on both sides. But irsync is not a drop-in
replacement:

- It has its own protocol, so both ends must run irsync. It never talks to
  an rsync daemon or runs over ssh: `-e` is not there.
- Some rsync options are missing, such as `-X`, `-A`, `-x`, `--files-from`
  and `--link-dest`; irsync refuses them. See
  [rsync options irsync does not have](https://irsync.org/book/reference/limitations#rsync-options-irsync-does-not-have).
- A few flags keep rsync's spelling with a different meaning. `--delete`
  deletes after the transfer, like `--delete-after`, and partial files are
  always kept, so `-P` is only `--progress`. See
  [rsync spelling, different meaning](https://irsync.org/book/reference/command-line#rsync-spelling-different-meaning).

## Install

Every way of installing gives you both `irsync` and `fileset`. Release
binaries cover Linux on x86_64 and arm64, macOS on Apple Silicon, and Windows
on x64 and ARM64. The full list of ways, and how to remove irsync again, is
in [Install](https://irsync.org/book/introduction#install), in the book.

### Linux and macOS

The install script puts `irsync` and `fileset` in `~/.local/bin` and the
man pages in `~/.local/share/man`. It checks the installer's signature when
irsync or minisign is there to check it, and never edits your shell startup
files. Until v0.1.0 is out, add `--beta`:

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://irsync.org/install.sh | sh -s -- --beta
```

Homebrew, apt and dnf have stable, beta and alpha channels; until v0.1.0,
use beta (`brew install irsync-dev/tap/irsync-beta`).

### Windows

On Windows 10 (version 1809 or later) and Windows 11, winget installs both
programs and puts them on your `PATH`. Until v0.1.0 is out, install the beta
package:

```powershell
winget install irsync.irsync.beta
```

Without winget, the PowerShell install script puts them in
`%LOCALAPPDATA%\Programs\irsync` and adds that folder to your user `PATH`:

```powershell
& ([scriptblock]::Create((irm https://irsync.org/install.ps1))) -Beta
```

### From source

On any other machine, such as an Intel Mac, build from source with Rust's
`cargo`. You need Rust 1.96 or newer, from [rustup.rs](https://rustup.rs).
Cargo does not pick a beta on its own, so name the version; from v0.1.0 on,
`cargo install irsync fileset` is enough. `cargo install` installs no man
pages.

```sh
cargo install irsync@0.1.0-beta.12 fileset@0.1.0-beta.12
```

## A first sync

The machine you type on is the *client*. The machine that holds the copy is
the *server*, and it runs `irsync daemon`, the *daemon*. If `ssh myserver`
already logs you in to the server, irsync needs to be installed on the client
only.

`irsync pair` sets the server up once, over ssh: it installs irsync there
when it has none, gives this client's key access, starts the daemon as a
user service and saves `myserver` as a server. It prints what it did. Then
push your photos with the same flags you would give rsync. `-a` (archive)
copies the directory with everything in it, subdirectories included, and
keeps each file's modification time, permissions, owner and group, and
symlinks as symlinks. `-v` (verbose) lists each file as it is sent.
[rsync-compatible flags](https://irsync.org/book/reference/command-line#rsync-compatible-flags)
lists the others:

```sh
irsync pair myserver
irsync -av ~/Photos/ myserver:/srv/photos/
```

Only `pair` uses ssh; the sync itself connects over iroh. Run the same push
again later and it sends only what changed. If the daemon stops answering, a
sync waits 15 seconds, then stops and says what to check; `irsync pair
myserver` starts it again. `irsync list myserver` lists what the server
shares with this client.

Without ssh, or to share only named directories, set the server up by hand.
Each machine makes a key and prints its `EndpointId`; the server exports a
directory under a name, grants the client's key access to it, and serves:

```sh
irsync id add                              # client: prints its EndpointId
irsync export add photos:/srv/photos       # server: prints the daemon's EndpointId
irsync grant add photos <client-id>        # server: let the client's key in
irsync daemon                              # server: serve until interrupted
irsync -av ~/Photos/ <server-id>:photos/   # client: push
```

[Your first sync](https://irsync.org/book/tutorial/first-sync) walks
through both ways, and interrupts a transfer and resumes it. If something
goes wrong, see
[Troubleshoot a first sync](https://irsync.org/book/how-to/troubleshooting).

## Check a copy with fileset

`fileset` records a manifest of a tree, the hash of every file, and later
checks a copy, or the same tree, against it. It checks with code of its own,
not irsync's, so it works for copies made by any tool, rsync and rclone
included, and it finds bitrot. See the
[introduction to fileset](https://irsync.org/book/fileset/introduction).

## Verify a download

Every file on a release has a minisign signature (`FILE.minisig`), made with
a key that is kept offline. From v0.1.0-beta.13 on, every file also has a
post-quantum one (`FILE.minisig2`), which minisign 2 checks. The public keys,
first the one for `.minisig`, then the one for `.minisig2`:

```text
RWR6ngoFwyY7D9i4MAL2T4n1UkGwrCdSGA/SMowtANaffYWkTZdrAtAZ
U0yReumm9aZu5BRF+vrLUJPu/aBsSRrv9s1AwK7jTDD5gBtNyQOXOQG2
```

Check a file with `minisign -Vm FILE -P <key>`, and make sure the trusted
comment reads `irsync vX.Y.Z` for your version. More ways to check, with
`gh attestation verify` too, are in
[Verify a download](https://irsync.org/book/how-to/verify-a-download).
Releases from before signing started have no signatures.

## Documentation

The project's website is [irsync.org](https://irsync.org), and
[the book](https://irsync.org/book/) has the rest:

- [Your first sync](https://irsync.org/book/tutorial/first-sync), a guided
  tour from nothing to a first transfer.
- How-to guides, such as
  [Pair with a server over ssh](https://irsync.org/book/how-to/pair),
  [Run the daemon](https://irsync.org/book/how-to/run-the-daemon) (as a
  service under systemd or launchd: its config, its logs and what to do when
  it does not run) and
  [Change exports and settings](https://irsync.org/book/how-to/change-exports).
- The [command-line reference](https://irsync.org/book/reference/command-line)
  and the [configuration reference](https://irsync.org/book/reference/configuration).
- [Known limitations](https://irsync.org/book/reference/limitations), to
  read before you rely on irsync: extended attributes and ACLs are not
  copied, Windows has limits of its own, and relayed connections are much
  slower than direct ones.

To work on irsync itself, see [CONTRIBUTING.md](CONTRIBUTING.md).

## Getting help

Ask questions and talk to other users in the chat:
[Chat on Discord](https://irsync.org/chat). Without Discord, ask in
[GitHub Issues](https://github.com/irsync-dev/irsync/issues).

Report bugs in GitHub Issues, not in the chat, so that they do not get lost.
Say which version runs on each machine (`irsync --version`), which OS, the
command you ran and what it printed. Report security problems privately to
security@irsync.org instead; see [SECURITY.md](SECURITY.md).

The [code of conduct](CODE_OF_CONDUCT.md) applies in both places.

## License

irsync is licensed under the MIT License; see [LICENSE](LICENSE).

## Authors

- Michael Wildpaner ([@lambdanature](https://github.com/lambdanature))

# Introduction

`irsync` is a one-way directory synchroniser in the mould of rsync, rebuilt for
today's networks. It runs on both ends of a transfer and connects through
[iroh](https://iroh.computer), so two machines find each other and traverse
NATs and firewalls without port forwarding, dynamic DNS or SSH tunnels. The
daemon side is reached by its iroh identity, not by an address.

It is designed to fill whatever bandwidth the link has, and to survive a bad
one. A sync session outlives any single network connection: when hotel wifi
drops, the laptop sleeps or the process is killed, the next run of the same
command resumes where it stopped; when the interrupted run had finished
listing and no deletion is asked for, it does so without re-walking and
re-comparing the whole tree. Many files are in flight at once, scanning runs
alongside the transfer, and a persistent index makes repeat runs over a large,
mostly unchanged tree cheap.

Correctness comes first. [How we verify irsync's correctness](explanation/correctness.md)
states what a completed sync promises, and how you can check it yourself.

> **Beta.** irsync is young. The command line and the network protocol may
> still change, also in later versions. From v0.1.0 on, changes are backward
> compatible, and a new version converts the files an older one keeps on disk.
> Until v0.1.0, neither holds, and two versions may not talk to each other.
> Keep another copy of anything you sync with irsync.

## Install

Pick one way. Every package contains both `irsync` and `fileset`.

Other tools are called irsync too, and have nothing to do with this one. To
get this irsync, stick to the install instructions in this book.

The install script puts both in `~/.local/bin`, the man pages in
`~/.local/share/man` and this book, with the man pages as HTML inside it,
in `~/.local/share/doc/irsync/book`:

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://irsync.org/install.sh | sh
```

It installs the newest stable release. To try a beta, add `--beta` straight
after `sh -s --`. `--alpha` takes the newest release of any kind:

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://irsync.org/install.sh | sh -s -- --beta
```

The first stable release will be v0.1.0. Until it is out, add `--beta`.

The script checks the installer's signature before it runs it, with irsync
or [minisign](https://jedisct1.github.io/minisign/) if either is installed,
or else with OpenSSL, which most Linux systems have.
If none of them can, it warns and goes on. Add `--require-signature` (next to
`--beta`, before any other argument) to make it stop instead. Releases before
v0.1.0-beta.5 have no signatures, so the script never installs them.

Then `man irsync`, `man fileset` and `man irsync.toml` work, and so does
`irsync man`; `irsync man --html` opens the page in the book.

The script also puts `~/.local/bin` on your `PATH` and turns on tab
completion for `irsync` and `fileset`. It writes a small file for your
shell into `~/.local/share/irsync/shell` and adds one line that loads it
to your shell's startup file: `~/.bashrc` (`~/.bash_profile` on macOS)
or `~/.zshrc`. For fish it writes files of its own under
`~/.config/fish`. Both take effect in a new terminal. In zsh, completion
needs `compinit`, which most setups run already; if Tab completes
nothing, add `autoload -Uz compinit && compinit` to `~/.zshrc`.

To leave your startup files as they are, add `--no-modify-path` after the
channel flag. The script then says how to add the line yourself when
`~/.local/bin` is not on your `PATH`; on Linux, logging out and in again
is often enough for `PATH`. Other shells get the line to add, too.

Last, the script runs `irsync setup`. It asks whether this machine is a
client, a daemon or both, makes the keys for what you choose and, for a
daemon, makes it a user service (see
[Run the daemon](how-to/run-the-daemon.md#run-the-daemon-as-a-user-service)).
It asks on the terminal, also under `curl … | sh`. Flags answer it ahead,
after `sh -s --` and the channel flag: `--client=yes|no`,
`--daemon=yes|no`, `--yes` (the defaults for the rest: a client, no
daemon) and `--no-service`. To set up a server in one go:

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://irsync.org/install.sh | sh -s -- --beta --daemon=yes
```

With no terminal, over ssh without one say, it asks nothing: it sets up a
client without a daemon and says so.

To upgrade, run `irsync update` (see
[irsync update](reference/command-line.md#irsync-update)), or run the script
again. `irsync update` stays on the channel you installed from: a beta gets
newer betas, and the stable release once that is out. Either way the machine
keeps its roles, and a daemon restarts on the new build.

To remove what it installed (your config, keys and state stay), run it with
`--uninstall`. It first stops a daemon that `irsync setup` set up and
removes its service, and it takes its line out of your startup file. Drop `--beta` here too once v0.1.0 is out:

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://irsync.org/install.sh | sh -s -- --beta --uninstall
```

The Homebrew, apt and dnf packages install the man pages and tab completion
for bash, zsh and fish too. `cargo install` installs neither.

Homebrew (Linux and macOS):

```sh
brew install irsync-dev/tap/irsync
```

Debian, Ubuntu, Fedora and RHEL: the apt and dnf setup commands are on
[dist.irsync.org](https://dist.irsync.org).

Both have three channels, like the install script: stable, beta (betas
and stable releases) and alpha (all releases). Until v0.1.0 is out, use
beta: `brew install irsync-dev/tap/irsync-beta`, or the `beta` channel on
dist.irsync.org. Install only one of the three: each installs `irsync` and
`fileset`. Pre-releases reach Homebrew, apt and dnf from v0.1.0-beta.11
on.

On Windows 10 (version 1809 or later) and Windows 11, on x64 or ARM64,
winget installs both programs and puts them on your `PATH`:

```powershell
winget install irsync.irsync
```

Until v0.1.0 is out, install `irsync.irsync.beta` instead.
`irsync.irsync.alpha` takes the newest release of any kind. Install only
one of the three: each adds the commands `irsync` and `fileset`. Open a
new terminal afterwards, so it sees the new `PATH`. `winget upgrade`
updates irsync and `winget uninstall` removes it, with the same name.
winget sets up no tab completion; the install script below does, and
[irsync completions](reference/command-line.md#irsync-completions) says how
to load it by hand.
Windows has no `man`; there `irsync man` shows the manual, as HTML in
the browser or as text (see [irsync man](reference/command-line.md#irsync-man)).

Without winget, the PowerShell install script puts both programs in
`%LOCALAPPDATA%\Programs\irsync`, with the manual as HTML in its `doc`
folder, and adds that folder to your user `PATH`:

```powershell
irm https://irsync.org/install.ps1 | iex
```

To give it options, such as `-Beta`, run it as a script block:

```powershell
& ([scriptblock]::Create((irm https://irsync.org/install.ps1))) -Beta
```

It checks the installer's signature as `install.sh` does, and
`-RequireSignature` makes it stop when it cannot. It also turns on tab
completion: it writes `shell\irsync.ps1` beside the programs and adds a
line that loads it to your PowerShell profile, for Windows PowerShell and,
when it is installed, PowerShell 7. Windows PowerShell runs no profile
until you allow local scripts
(`Set-ExecutionPolicy -Scope CurrentUser RemoteSigned`); the script says
so when that is the case. `-NoModifyPath` leaves `PATH` and the profiles
alone, and `-Uninstall` removes what it installed. Last, it runs
`irsync setup`, which sets the machine up as a client, a daemon or both;
on Windows the daemon becomes a Windows service.
`-Client yes|no`, `-Daemon yes|no`, `-Yes` and `-NoService` answer its
questions ahead, and `-Uninstall` first removes the daemon's service. Releases before
v0.1.0-beta.8 have no Windows files.

You can also download a tarball or a Windows zip from the
[GitHub Releases page](https://github.com/irsync-dev/irsync/releases).

For anything else, build from source with Rust's `cargo`. From
v0.1.0-beta.10 on, irsync and fileset are on crates.io. You need Rust 1.96
or newer. If you have no Rust yet, or an older one, get it from
[rustup.rs](https://rustup.rs) first. The build takes a few minutes.
`cargo install` installs no man pages.

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh   # only if you have no Rust
cargo install irsync@0.1.0-beta.12 fileset@0.1.0-beta.12
```

On Windows, get `rustup-init.exe` from [rustup.rs](https://rustup.rs) in
place of the `curl` line. The build needs the Visual Studio Build Tools with
the C++ tools and a Windows SDK, and works with the MSVC toolchain only; see
[Windows](contributing/setup.md#windows) in the contributor guide.

Cargo does not pick a beta on its own, so name the version. From v0.1.0 on,
`cargo install irsync fileset` gets the latest stable release.

Release binaries cover Linux on x86_64 and arm64, macOS on Apple Silicon,
and Windows on x64 and ARM64. Other Linux and macOS machines can build from
source. All of these are supported, as client and as daemon. A change that
breaks one of the release binaries is not merged. One that breaks a build
from source on Linux is fixed before the next release. Intel Macs and
FreeBSD are built, but not tested, and a fix there may wait. A release may
also carry best-effort tarballs for them, listed under "Best-effort builds"
in its notes; the installers do not use them.

On FreeBSD, irsync needs FreeBSD 14 or newer, on x86_64 or arm64. The
FreeBSD tarballs are built for 14 and do not start on 13, whose support
ended in April 2026. There they stop at once with this message:
`Undefined symbol "__libc_start1@FBSD_1.7"`.

With ssh, the client is enough: `irsync pair` installs irsync, fileset and
the manual pages on the server when it has none. A released irsync first lets
the server download its release. When the server cannot, it downloads the
release files for the server's platform on this machine, whatever that
platform is, and sends them; if that fails too and the server has the same
OS and CPU, it sends this machine's own files instead. Then the server needs
no internet access. A build from
crates.io counts as a released irsync here. A build from a git checkout
sends only its own files, so it can set up only a server with the same OS and
CPU. For another server, and for a platform with no release files (an Intel
Mac, for example), install irsync on both machines and set the server up by
hand ([Your first sync](tutorial/first-sync.md#set-the-server-up-by-hand)).
`pair` does not run on Windows yet, and cannot set up a Windows server
either ([Windows](reference/limitations.md#windows)).

## Quick start

If `ssh myserver` logs you in to the server, irsync needs to be installed on
the client only. `irsync pair` sets the server up once, over ssh: it installs
irsync there, grants this client access to any path (`all_paths = "rw"`),
starts the daemon as a user service and saves `myserver` as a server. It is
the only command that uses ssh. Syncs connect over iroh. Then push to any
path your account there can reach. `-a` (archive) copies the directory with
everything in it, subdirectories included, and keeps each file's
modification time, permissions, owner and group, and symlinks as symlinks.
`-v` (verbose) lists each file as it is sent.
[rsync-compatible flags](reference/command-line.md#rsync-compatible-flags)
lists the others:

```sh
irsync pair myserver
irsync -av ~/Photos/ myserver:/srv/photos/
```

To share only named directories instead, set the server up by hand: export a
directory, grant the client access to it and start the daemon.
[Your first sync](tutorial/first-sync.md) walks through both ways.

## Who this book is for

People who copy large directory trees between a client and a server, both
machines they control, and who want a transfer to finish after the network has
failed along the way. If you know rsync, you know most of the command line:
irsync accepts many of rsync's flags, some with a different meaning, and adds
its own; the [command-line reference](reference/command-line.md) lists them,
and [Known limitations](reference/limitations.md#rsync-options-irsync-does-not-have)
lists the rsync options it does not have.

## How the book is organised

The pages come in four kinds, and each kind answers a different question.

- **Tutorial.** One guided run from nothing to a first transfer, for someone
  who has not used irsync before.
- **How-to guides.** Short recipes for a task you already have in mind:
  troubleshooting a first sync, pairing with a server over ssh, running the
  daemon, changing exports, choosing a connection path, cleaning up,
  measuring a transfer.
- **Reference.** Every flag, command, configuration key, file and metric, and
  the wire protocol, stated as the code has it.
- **Explanation.** Why irsync behaves as it does: how we verify its correctness,
  sessions and resume, identity and trust, connections, and the transfer
  algorithm.

A separate part, **fileset**, covers a companion tool that checks with code of
its own, not irsync's. It checks a copy against a recorded manifest, whichever tool made the
copy, and finds bitrot. Start at [Introduction to fileset](fileset/introduction.md).

A last part, **Contributing**, is for people who work on irsync itself:
setting up a checkout, running the tests, the stress and network-stress
tools, and how this website is built.

The source is at [github.com/irsync-dev/irsync](https://github.com/irsync-dev/irsync).

## Get help

- **A first sync fails.** [Troubleshoot a first sync](how-to/troubleshooting.md)
  goes through the common causes and their fixes.
- **Questions.** Ask them, and talk to other users, in the chat:
  [Chat on Discord](https://irsync.org/chat). Without Discord, ask in
  [GitHub Issues](https://github.com/irsync-dev/irsync/issues). The
  [code of conduct](../../CODE_OF_CONDUCT.md) applies in both.
- **Bugs.** Report them in
  [GitHub Issues](https://github.com/irsync-dev/irsync/issues), not in the
  chat, so that they do not get lost. Say which version runs on each machine
  (`irsync --version`), which OS, the command you ran and what it printed.
- **Security problems.** Do not open a public issue. Email
  [security@irsync.org](mailto:security@irsync.org) instead; the
  [security policy](../../SECURITY.md)
  says what to include.

## License

irsync, and the tools in its repository, are MIT licensed; see the
[LICENSE](../../LICENSE) file.

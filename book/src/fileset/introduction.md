# Introduction to fileset

`fileset` checks that a copy of a directory tree is the same as the original.
You use it for two things:

- **Verify transfers and backups made with other tools,** such as rsync or
  rclone.
- **Check important data sets in storage for bitrot.** Bitrot is data that
  changes on disk without anyone writing to it.

`fileset` is a separate tool, and you do not need `irsync` to use it. What
it records and checks is its own code, not `irsync`'s. That is on purpose: a
check made with the same code as the copy can repeat the copy's mistakes. The
one part they share is the wildcard matcher of `fileset list`. This part of the book assumes you
have never used `irsync`.

## The idea

You record a manifest of the tree once. A manifest is a small database that
holds each file's checksum and metadata. Later you check a tree against it.
`fileset` lists every difference. It changes nothing.

```text
fileset init  ~/Photos     record a manifest of the tree
fileset check <copy>       compare a copy, or the same tree later, with it
fileset update ~/Photos    bring the manifest up to date after real changes
fileset list ~/Photos      print what the manifest holds
```

The manifest is a file named `.fileset.sqlite` at the top of the tree. A
copy tool that copies the whole tree copies the manifest too, so the copy can
check itself.

## Install

`fileset` comes in the same packages as irsync, so every way of installing
irsync installs it too; [Install](../introduction.md#install) has them all.
Install it on every machine where you want to run a check.

On Linux and macOS, the quickest is the install script. It puts the programs
in `~/.local/bin` and the man pages in `~/.local/share/man`, so `man fileset`
works. If `~/.local/bin` is not on `PATH`, it says how to add it; on Linux,
logging out and in again is usually enough. Until the first stable release,
v0.1.0, is out, add `--beta`:

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://irsync.org/install.sh | sh -s -- --beta
```

To remove it all, run it again with `--uninstall` after `--beta`. Homebrew
(`brew install irsync-dev/tap/irsync`, or `irsync-beta` until v0.1.0) and
apt and dnf ([dist.irsync.org](https://dist.irsync.org)) work the same way. The tarballs on the
[GitHub Releases page](https://github.com/irsync-dev/irsync/releases) work
too. All of them cover Linux on x86_64 and arm64 and macOS on Apple Silicon.

On Windows 10 (version 1809 or later) and Windows 11, on x64 or ARM64,
winget installs `fileset` with irsync and puts both on your `PATH`. Until
v0.1.0 is out, install the beta package:

```powershell
winget install irsync.irsync.beta
```

Without winget, use the PowerShell install script:

```powershell
& ([scriptblock]::Create((irm https://irsync.org/install.ps1))) -Beta
```

Windows has no `man`; there `fileset man` shows the manual.

On any other machine, build `fileset` from source with Rust's `cargo`. This
needs Rust 1.96 or newer; get it from <https://rustup.rs>. Cargo does not
pick a beta on its own, so name the version. `cargo install` installs no man
pages.

```sh
cargo install fileset@0.1.0-beta.11
```

## Where to go next

- [Tutorial](tutorial.md): record a manifest, copy with `rsync`, check the
  copy.
- [Verify an rsync or rclone transfer](verify-other-tools.md)
- [Verify an irsync transfer](verify-irsync.md)
- [Check data for bitrot](bitrot.md)
- [Keep a manifest current](keep-current.md)
- [Reference](reference.md): every command, option, output line and exit
  code.
- [How fileset works](how-it-works.md): what a manifest records, and what
  `fileset` cannot catch.

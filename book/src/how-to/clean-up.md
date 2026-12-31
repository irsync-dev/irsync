# Clean up state

An interrupted transfer leaves state behind on purpose, so that the next run
can resume: partial files beside their destinations (or under
`--partial-dir`), and a dormant session in the index under `state_dir`.
Garbage collection removes what nobody is coming back for. It also forgets the
index entries of files that are gone or were replaced.

Most of the time you need not do anything: the client and the daemon collect
on their own. Run `irsync gc` when you want the space back now, or after you
stopped syncing a directory for good.

## What runs on its own

- **The client**, at the start of each sync that is not a dry run, collects
  under that sync's local root. It walks the root at most once a day, or
  sooner once a partial-file record has gone an hour without being touched.
  It removes partial files and sessions older than 7 days.
- **The daemon** checks each export once an hour, starting a minute after the
  export's index is opened. It walks an export at most once a day, unless
  partial-file records have become collectable since the last walk. It removes
  partial files and sessions older than `dormant_session_timeout`, 7 days by
  default (see [Configuration](../reference/configuration.md#daemon)). Each
  walk logs a summary at `info`. A file it cannot remove is logged and
  reported, and the walk carries on.
- **The daemon** also drops a client key's oldest dormant sessions as soon as
  the key has more than `max_dormant_sessions_per_key` of them in an export,
  25 by default. Their partial files stay until the hourly check removes them.

A partial file is kept as long as a stored session still plans to write it.
An export that holds another export (such as `~/Photos`, when
`~/Photos/2026` is an export too) leaves that inner export's tree to its own
collection; `irsync gc` does the same for indexes whose roots lie inside one
another.

## Collect by hand

1. See what would go:

   ```sh
   irsync gc -n
   ```

   It lists every partial file it would remove, then a summary line:
   `N part file(s), N session(s), N index entries would be removed`.

2. Remove it:

   ```sh
   irsync gc
   ```

`irsync gc` visits every root that has an index under `state_dir`: each local
directory this account has synced or indexed, and the exports of a daemon that
runs in this account with the same config. For each root it removes partial
files and dormant sessions older than 7 days, and the index entries of regular
files that are gone or were replaced by another file. It also removes the
index files an older irsync left behind, unless a process still has one
open. Use `--config PATH` when
the `state_dir` you mean is set in another config file.

An entry under a directory that could not be read is kept, since the file may
only be unreadable. A walk that finds no file at all removes no entries, since
the root may be a mount point whose file system is not mounted.

## Uninstall irsync

If you installed with the install script, run it again with `--uninstall`.
Until v0.1.0 is out, the channel flag `--beta` has to come first:

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://irsync.org/install.sh | sh -s -- --beta --uninstall
```

First it runs `irsync setup --client=no --daemon=no`, which stops a daemon
that `irsync setup` or `irsync pair` set up and removes its service file,
so nothing is left running a removed `irsync`. Then it removes these files,
and says so for each one it finds:

- `~/.local/bin/irsync` and `~/.local/bin/fileset`
- `~/.local/share/man/man1/irsync.1` and `~/.local/share/man/man1/fileset.1`
- `~/.local/share/man/man5/irsync.toml.5`
- the book in `~/.local/share/doc/irsync/book`, the HTML man pages that
  releases before it put in `~/.local/share/doc/irsync`, and that
  directory once it is empty
- the shell files in `~/.local/share/irsync/shell`, and for fish
  `~/.config/fish/conf.d/irsync.fish` and the completions in
  `~/.config/fish/completions`
- the line it added to `~/.bashrc`, `~/.bash_profile` or `~/.zshrc`,
  with the comment above it. The rest of the file stays as it was. A line
  you changed stays too, and the script names it so you can take it out.

It leaves the directories, your config (`~/.config/irsync`) and your state
(`~/.local/state/irsync` by default, or wherever `state_dir` points).
Delete those by hand when you want them gone. If you installed with
Homebrew, apt or dnf, remove irsync with that tool instead.

On Windows, run `install.ps1` again with `-Uninstall`. Until v0.1.0 is out,
add the channel, `-Beta`:

```powershell
& ([scriptblock]::Create((irm https://irsync.org/install.ps1))) -Beta -Uninstall
```

It removes `irsync.exe` and `fileset.exe` from
`%LOCALAPPDATA%\Programs\irsync`, the HTML manual pages in its `doc`
folder, the tab completion in its `shell` folder, both folders once they
are empty, that folder from your user `PATH`, and the line it added to
your PowerShell profiles, as on Linux and macOS. First it runs
`irsync setup --client=no --daemon=no`, which removes the daemon's
Windows service, its firewall rule and what it was allowed to open; that
asks for an administrator when there is a service. The copy in
`%ProgramFiles%\irsync` stays, since another user's service may run it:
delete that folder as an administrator once no irsync service is left. It leaves your config and the daemon's key
(`%APPDATA%\irsync`), the client's key (`%USERPROFILE%\.irsync`) and your
state (`%LOCALAPPDATA%\irsync`), and says so. Delete those by hand when you
want them gone. If you installed with winget, `winget uninstall` removes
irsync, with the same name you installed it by.

## See also

- [Seed the index](seed-the-index.md)
- [Command line](../reference/command-line.md#irsync-gc): the flags of
  `irsync gc`.

# Known limitations

- **The command line and the protocol may still change.** irsync is young,
  and v0.1.0 does not fix either of them for good. From v0.1.0 on, changes
  are backward compatible, and a new version converts the files an older one
  keeps on disk. Versions before v0.1.0 promise neither, and two of them may
  not talk to each other. Keep another copy of anything you sync.
- **Idle connections are dropped.** The daemon drops an authenticated
  connection that has had no traffic and no local progress, such as hashing or
  writing, for `idle_timeout`, 30 minutes by default. The client reconnects
  and resumes. See [Configuration](configuration.md#daemon).
- **Only file-based Ed25519 keys.** Hardware keys and ssh-agent keys cannot be
  used. irsync never reads `~/.ssh`: to use a key from there, copy it in
  with `irsync id set client ~/.ssh/id_ed25519`, or name it with
  `[defaults] identity` in the config file or `--identity`. See
  [Configuration](configuration.md#identity-and-state).
- **Syncs need a direct path by default.** n0's public relays are used only
  to connect. A sync runs over a direct path, or over a relay of your own,
  and stops when it finds neither within `direct_timeout` (15 seconds). The
  throughput target, filling a 1 Gbit/s link, applies to direct connections;
  relays are much slower. When one end sits behind a symmetric NAT and the
  other behind a symmetric or port-restricted NAT, hole punching fails. Then
  run a self-hosted relay and point `relay` in `[defaults]` and `[daemon]`
  at it, or set `relay = "transfer"` to accept n0's relays. When the direct
  path dies during a sync, the sync stops after 10 seconds without a
  packet, before iroh would send its data over n0's relay; iroh's own
  messages still pass through the relay.
  [Configuration](configuration.md#defaults) has the keys, and
  [Connections](../explanation/connections.md#relays) explains relays.
- **Several sources with `--delete` can delete what an earlier source
  copied.** Each source is its own session, one after the other. In
  `irsync --delete a.iso photos/ myserver:T/`, the `photos/` session deletes
  the `T/a.iso` that was just copied. rsync merges the sources into one list
  and does not. The same happens with `a/ b/`.
- **Tab completes nothing on a server.** [`irsync completions`](command-line.md#irsync-completions)
  completes commands, flags, the files on this machine and the names in its
  config file. It never asks a server, so `myserver:/srv/pho<Tab>` completes nothing: type the path in
  full, or look it up with `irsync ls myserver:/srv/`. This is on purpose:
  completing there would connect to the server on every Tab, and hang while
  it is out of reach.
- **Linux, macOS and Windows**, on x86_64 and aarch64, as client and as
  daemon. Windows and macOS have limits of their own; see [Windows](#windows)
  and [macOS](#macos).
- **No extended attributes or ACLs.** `irsync` copies neither; see
  [rsync options irsync does not have](#rsync-options-irsync-does-not-have).
- **Some volumes keep times only to the second.** ext4 made with 128-byte
  inodes (older systems, small partitions), ext3 and HFS+ drop the part of
  a second from a file's time. irsync notices this when a sync starts, from
  the destination folder's own times. It then compares times to the
  second, so the next run sends nothing again. The check is a guess: on
  a volume that keeps finer times, it is wrong about once in a billion
  syncs, and that sync compares times to the second too, as rsync does by
  default. Where irsync cannot tell, such as on a network share, give
  [`--modify-window`](command-line.md#rsync-compatible-flags) yourself.
- **FAT32 and exFAT keep less than other volumes.** Most USB sticks and SD
  cards use one of them. On Linux and macOS, irsync keeps times there only
  from 1980 to 2099, and writes any other as the nearest one inside. FAT32
  keeps a file's time in steps of 2 seconds and exFAT in steps of a
  hundredth of a second, both rounded down. irsync writes and compares
  times that way there, so the next run sends nothing again. Such a volume
  holds no permissions and no owners, so `-p`, `-o` and `-g` do nothing
  there. It has no hard links either: with `-H` each name of a hard-linked
  file arrives as a copy of its own. macOS can make symlinks there; on
  Linux each one fails by itself with
  `this volume cannot hold symlinks (exFAT and FAT32 have none)`. Windows
  rounds times up to 2 seconds on both, so the first sync after a stick
  moves between Windows and another system can set times again;
  `--modify-window=2` prevents that. Both ignore case, so of two names that
  differ only by case the second fails with `differs only by case from
  NAME`. macOS keeps extended attributes there
  in files of its own, named `._NAME`. On a Mac, `--delete` leaves one alone
  as long as `NAME` is there, unless you add `--delete-system-files`. On
  Linux and Windows they are files like any other, so a sync there with
  `--delete` removes those the source does not have. See
  [Windows](#windows) for the rest of what differs there.

## rsync options irsync does not have

`irsync` rejects these with exit code 2. The list is not every rsync option,
only those an rsync user is likely to reach for.

| rsync option | In `irsync` |
| --- | --- |
| `-X`, `--xattrs` | Extended attributes are not copied. |
| `-A`, `--acls` | ACLs are not copied. |
| `-x`, `--one-file-system` | The walk does not stop at filesystem boundaries. |
| `-R`, `--relative` | Paths are relative to the source operand; a trailing `/` copies a directory's contents. |
| `--files-from` | Select files with `--include` and `--exclude`. |
| `--link-dest`, `--compare-dest` | No hard-link or comparison directories. Chunks of any file the receiver's index knows are reused. |
| `--backup` | Replaced and deleted files are not kept. |
| `-e` | The transport is always iroh QUIC. `irsync pair --rsh` names the ssh command, but only for setting the server up, never for the data. |
| `-W`, `--whole-file` | No switch to turn the delta off. |
| `-L`, `--copy-links` | Symlinks are copied as symlinks with `-l`, or skipped. |
| `--partial` | Partial files are kept and resumed without a flag; `--partial-dir` moves them. `-P` is accepted, as `--progress`. |
| `--size-only`, `--ignore-existing`, `--existing`, `--remove-source-files`, `--chmod` | Not available. |

## Windows

`irsync` runs on Windows as client and as daemon, and syncs with Linux and
macOS in both directions. What is different there:

- **Windows 10 version 1809 or later,** or Windows Server 2019 or later, on
  x86_64 or ARM64. irsync replaces and deletes files in ways that version
  brought in. It does not check the version when it starts.
- **No man pages, but `irsync man`.** From v0.1.0-beta.8 on, each release
  has a zip for x64 and one for ARM64, which winget and `install.ps1`
  install. Windows has no `man`, so the zips hold the manual as HTML
  instead, and `irsync man` and `fileset man` show it, or print it as text
  (see [irsync man](command-line.md#irsync-man)). To build from
  source instead, `cargo` on Windows needs the MSVC build tools (Visual
  Studio Build Tools with the C++ tools and a Windows SDK). "Windows" in
  [Set up a development checkout](../contributing/setup.md#windows) says
  how, and warns about paths over 260 characters.
- **Local NTFS, ReFS, exFAT and FAT32 only.** Each root, the source, the
  destination or an export, must be on a volume of this machine (a fixed
  or removable disk, or a RAM disk) formatted NTFS, ReFS (a Dev Drive),
  exFAT or FAT32 (most USB sticks and SD cards). Any other root is refused
  at the start with `ROOT is not on a local NTFS, ReFS, exFAT or FAT32
  volume`. That leaves out network shares, mapped network drives, and
  older or rarer file systems such as FAT16 and UDF. At the top of a
  volume, `System Volume Information` and `$RECYCLE.BIN` are left out:
  never synced, never deleted.
- **exFAT and FAT32 keep less than NTFS.** They keep a file's time in
  steps of 2 seconds, and only from 1980 to 2107. irsync writes a time
  there rounded up to the next even second, and a time outside those
  years as the nearest one inside, and compares with that, so the next
  run sends nothing again. They hold no links: each symlink fails by
  itself with `this volume cannot hold symlinks (exFAT and FAT32 have
  none)`, and with `-H` each name of a hard-linked file arrives as a
  copy of its own. A file there that another program has open is not
  replaced, even if that program lets others delete it; it fails by
  itself. FAT32 cannot hold a file of 4 GiB or more.
- **No ssh onboarding.** `irsync pair` stops at once with exit code 2 and
  `irsync: ssh onboarding is not available on Windows yet`. So `pair` cannot
  set up a Windows server either. Install irsync on both machines and set the server up by hand.
- **No reload.** The daemon does not re-read its `[daemon]` settings while
  it runs: Windows has no SIGHUP. Restart the daemon to apply them.
  Exports, grants and clients still apply from the next connection, as on
  Unix. Ctrl-C, Ctrl-Break and closing the daemon's console window stop it
  cleanly. A daemon that `irsync setup --no-service` started has no window:
  setup restarts it when it changes its settings, and
  `irsync setup --daemon=no` stops it.
- **The daemon's service needs an administrator** to set it up, change
  it and remove it. Stopping and starting it does not: the user who set
  it up can. Over ssh, setup cannot ask for an administrator: run it as
  one there. The web admin panel cannot be set up on Windows.
- **Symlinks need the right to make them:** Developer Mode, an elevated
  process, or the privilege to create symbolic links. Without it, each
  symlink fails by itself and the rest of the sync goes on.
- **A symlink has a kind on Windows,** file or directory, and the protocol
  does not carry it. A link gets the kind of what its target is when the
  link is made, and is a file link when its target is not there yet. At the
  end of the session, links whose target was missing are looked at again
  and made again as directory links where the target is now a directory.
  Each later run checks the kind too and fixes a link of the wrong kind.
  The repair at the end of a session that resumed after a dropped
  connection is not tested yet.
- **Links to network paths are not made.** A symlink whose target Windows
  would read as a network or device path, such as `\\server\share`,
  `//server`, `\\?\UNC\server\x` or `\\.\pipe\x`, fails with `a link to a
  network or device path is not created on Windows`. The long form of a
  path on a drive, such as `\\?\C:\x`, is made like `C:\x`. Windows needs
  that form for a target of 260 characters or more. A link to a path relative to a drive's
  current folder (`C:x`) is made as a file link, and irsync never looks up
  what it points at. A target on a drive letter (`Z:\x`) is looked up like
  any other, also when `Z:` is a mapped network drive: irsync cannot tell
  that from a local drive. Its kind is checked on every run.
- **Names Windows cannot hold fail.** A name with `< > : " | ? * \` or a
  control character fails with `holds a character Windows does not allow`;
  a name that is not valid text on Windows fails with `not a valid name on this
  system`. Only that entry fails. Names Windows allows but that are awkward,
  such as `CON` or one that ends in a dot or a space, are made as they are.
  Paths longer than 260 characters work.
- **Names that differ only by case clash.** By default, NTFS folders ignore case. A new
  name that differs only by case from one already in its folder fails with
  `differs only by case from NAME`, and the one there stays as it is. This
  also holds for a file renamed by case only, such as `readme` to `README`:
  with `--delete` the old name stays, and every run reports the clash. Sync
  once with `--delete-before`, which removes the old name first, or rename
  it by hand. `--delete-during` also removes a renamed folder's old name
  first when that name sorts before the new one, as `Docs` does before
  `docs`: the folder is then sent again under its new name.
- **A short name of another entry fails.** A volume that makes 8.3 short
  names answers to `LONGFI~1.TXT` for `longfilename.txt`. A new name that
  is such a second name of an entry already in its folder fails with `is
  another name of NAME`, and the one there stays as it is. Rename it on the
  sending side.
- **Files in use.** When another program holds a file so that it cannot be
  replaced or removed, or a source file is held open with no sharing for
  reading, irsync tries again for about a second, then fails that file with
  `in use by another program`. Read-only files are replaced
  and deleted like any other.
- **Junctions and other reparse points are skipped.** In a source, a
  junction, a mounted folder, a OneDrive file, a deduplicated file on
  Windows Server and any other reparse point that is not a symlink is
  neither followed nor sent. One warning gives the count:
  `skipped N links of a kind irsync does not copy`. With Files On-Demand
  on, OneDrive may keep its files as reparse points even once they are
  downloaded, so irsync may skip most of such a folder. Look at the count.
  To copy it in full, turn Files On-Demand off for it first.
- **Two checks are not made yet.** On Unix, irsync refuses a config file, key
  or passphrase file that other users can read or write, or that belongs to
  another user, and the daemon refuses to run as root. On Windows neither is checked, and `unsafe_config_allowed`
  changes nothing. The files irsync makes in your profile get the access
  the profile folder passes on, which is usually only you and the machine's
  administrators. A daemon run as administrator (elevated) starts like any
  other. Keep the config and the keys in your profile, and do not run the
  daemon elevated.
- **No CPU time, peak memory or page faults.** `process_cpu_seconds_total`,
  `process_max_resident_memory_bytes` and `process_minor_page_faults_total`
  are always 0 on Windows.

## Between Unix and Windows

Each side says in the handshake whether it runs on Unix or on Windows. An
irsync without Windows support cannot talk to this one: update the client
and the daemon together. What a Windows
side does with each thing a sync carries:

| Carried | Windows receives | Windows sends |
| --- | --- | --- |
| Content and size | As on Unix. | As on Unix. |
| Modification time (`-t`) | Kept in steps of 100 ns, the finest NTFS holds. A time before 1601, or after the last NTFS can hold, is moved to the nearest it can. | As stored. |
| Permissions (`-p`) | Ignored. | `0644` for a file, `0755` for a directory, `0777` for a symlink. |
| Owner and group (`-o`, `-g`) | Never carried. | Never carried. |
| Symlinks (`-l`) | Made where the user may (see [Windows](#windows)). | Sent with their target. |
| Hard links (`-H`) | Kept, up to the 1024 names NTFS allows for one file. A name beyond that fails with an error by itself; the rest of the sync goes on. | Found by file id and volume. |
| FIFOs and devices (`-D`) | Skipped, with one warning. | None exist. |
| Sparse files (`-S`) | The content arrives, but the file is not made sparse. | Never reported as sparse. |

- **From Windows to Unix, `-p` sets fixed permissions.** Windows has no
  Unix permissions to send, so with `-p` (or `-a`, which includes it) every
  file is set to `0644` and every directory to `0755`, on every run, also
  files that did not change. That takes the execute bit off scripts and
  programs. Without `-p` (sync with `-rlt` instead of `-a`), files that did
  not change keep their permissions; a file irsync writes gets the mode of
  a new file under your umask, usually `0644`. Either way, set the execute
  bit again on the Unix side after the sync where you need it.
- **Owners and groups are never carried** between Unix and Windows, whatever
  `-o` and `-g` say. Windows has none to send, and a Unix receiver running
  as root would make every file root's.
- **Times are compared in steps of 100 ns** whenever one side is Windows, so
  a file is not sent again because NTFS dropped the last digits of its time.
- **Symlink targets.** A relative target has its `/` turned into `\` on the
  way to Windows, and its `\` into `/` on the way back. An absolute target
  of Windows, such as `C:\x`, is kept as it is. An absolute target of Unix,
  such as `/Users/me/x`, has no drive letter, so Windows reads it as a path
  from the top of the drive the link is on: it arrives as `\Users\me\x`, and
  goes back to Unix as `/Users/me/x`.
- **A `\` shows as `\134` on Unix.** irsync shows a character it cannot print
  as `\` and three octal digits, so on Unix it shows a `\` in a name or a
  link target that way too: a link to `C:\Windows` is listed as
  `C:\134Windows`. Only what is printed changes; the name stays as it is.
- **Attributes and streams stay behind.** A file's Windows attributes, such
  as read-only or hidden, and its alternate data streams are not sent. Only
  the main content arrives.
- **Special files.** The skipped FIFOs and devices do not make the session
  fail. The warning, `skipped N special files: this system has none`, comes
  once per session. When a session whose plan was complete resumes after a
  dropped connection, the new connection does not repeat it; the next run
  shows it again.

The same rules hold between two Windows machines.

## macOS

- **Names that differ only by case, or only by Unicode form, clash.** A Mac
  volume ignores case by default, and it always takes the two Unicode forms
  of a name as the same name: `é` written as one character, or as `e`
  followed by an accent. When a source holds both names of such a pair, such
  as a case-sensitive folder on Windows or Linux, the first arrives. The
  second fails with `differs only by case from NAME` or `differs only by
  Unicode form from NAME`, and the one there stays as it is. This also holds
  for a file renamed by case only; see [Windows](#windows) for what to do
  then. Rename one name of a pair at the source.
- **HFS+, FAT32 and exFAT change the form of accented names.** On these
  volumes a Mac stores `é` as `e` followed by an accent, whichever form
  arrives. irsync takes the two for the same name, so a repeated sync onto
  such a volume sends nothing again. A sync from it sends the names in the
  changed form. APFS keeps names as they arrive.
- **Names that are not valid text fail.** A Mac volume holds only names that
  are valid UTF-8. A name that Windows allows but that is not valid text,
  one with half of a UTF-16 pair, fails by itself with `not a valid name on
  this system`, and the rest of the sync goes on.
- **macOS's own files are synced like any other.** `.DS_Store`, `._NAME`
  files and folders such as `.Trashes` and `.Spotlight-V100` are sent like
  other files, also to Linux and Windows. At the top of a volume, so is
  `.fseventsd`. Leave them out with `--exclude`. File flags such as `uchg`
  (locked) and the creation time are not sent.

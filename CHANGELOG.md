# Changelog

What changed in each irsync release, for people who run it: what is new,
what to do when upgrading, and what was fixed. The newest release is on top.
Each section is also the top of that release's notes on GitHub, where the
full list of changes follows it.

## Next release

### Fixed

- On a Synology NAS, Package Center now says so when irsync stops right after
  its start, for example on a bad config, instead of showing it as running.
  A forced stop also ends the daemon and the panel, and the DSM 7 package
  installs on every model with an Intel or AMD processor. [#1459]

## v0.1.0-beta.13

This release adds packages for Synology NAS, and on Windows the daemon can
run as a service that starts with Windows. Every release file now has a
second, post-quantum signature. A repeated sync of many files takes less
time, and irsync runs on older Linux kernels.

### Upgrading

- The web admin panel now listens on port 8733 by default, not 8443, which
  many other programs use too. After the upgrade, open the panel at
  `https://myserver:8733/`, and change firewall rules and a container's
  `-p 8443:8443` to the new port. To keep the old one, run
  `irsync config set panel.listen 8443`. A `[panel] listen` you have set
  stays as it is. [#1426]

### New

- Packages for Synology NAS models with an Intel or AMD processor, on DSM 7
  and DSM 6.2. Add the package source for your DSM in Package Center, and it
  installs and updates irsync like any other app. Until the first stable
  release, that is `https://dist.irsync.org/synology/beta/dsm7.json` (or
  `dsm6.json`); stable releases come in `synology/dsm7.json` too. The
  package runs the daemon and the web admin panel as a user of its own. See
  "Run the daemon on a Synology NAS" in the book. [#1321]
- `irsync serve --panel-listen ADDR` sets where the web admin panel listens,
  such as `--panel-listen 8734`, so a container can choose the port without a
  change to `irsync.toml`. [#1322]
- `irsync health` says whether the daemon and the web admin panel are well, as
  its exit code. The container image runs it as its health check, so Docker
  and a NAS show whether irsync works. [#1322]
- The warning that a kernel limits irsync's UDP buffers now comes only when
  that machine has really dropped packets in this sync, with their number.
  Before, it came at the start of every sync, also on links where the limit
  does no harm. The daemon still logs it at startup. [#1355]
- The `udp` line of `-P` and the `network` lines of `-vv` show dropped
  packets on macOS and FreeBSD too, and how full the buffer is on FreeBSD.
  [#1355]
- On Windows, `irsync setup --daemon=yes` sets the daemon up as a Windows
  service, `irsync-USER`, that starts with Windows, before anyone signs
  in. It runs as an account of its own, which opens only your irsync
  folders and your exports, from a copy of irsync in
  `%ProgramFiles%\irsync`. Setup asks Windows for an administrator when
  it needs one, and adds a firewall rule that lets the service receive
  connections on every network. You can stop and start your own service
  (`Restart-Service irsync-USER`) without an administrator.
  `--service-account=user` runs it as your own account instead, with your
  password. `install.ps1` takes `-Daemon yes|no` and `-NoService`, and
  `-Uninstall` removes the service first. [#791] [#1402]
- Releases are signed twice from this one on: each file has a
  `FILE.minisig2`, made with a new post-quantum key, next to the
  `FILE.minisig` of the Ed25519 key. The install scripts check the new
  signature when they find minisign 2 or an irsync of this release or
  newer, and the Ed25519 one otherwise. An install over ssh requires the
  new signature for this release and later ones. See "Verify a download"
  in the book. [#767]

### Faster

- A repeated sync of a tree with many files takes about a third less time
  and CPU on both sides. In a test with 63,000 files and nothing changed,
  it took 5 s instead of 7 s. [#1392]
- The Linux builds of each release use a faster memory allocator
  (jemalloc). A daemon needs about a quarter less CPU for a repeated sync.
  A client uses about 25 MiB more memory at its peak, on arm64 about
  45 MiB. On an arm64 kernel with 16 or 64 KiB memory pages, such as the
  Raspberry Pi 5's default one, irsync keeps the allocator it had.
  [#1395] [#1468]

### Fixed

- A pull that says "the sender's listing is incomplete" now also names the
  folder that could not be listed. Before, the folder was missing when a
  file went away while the server listed it, and when the connection
  dropped and the sync went on over a new one. [#1417]
- `irsync pair`, `irsync list` and a pull no longer fail when the daemon
  drops the connection just as they ask their first question, as it does
  while it reloads its settings. They connect again instead. `irsync pair`
  could report that the daemon "refused this client" right after it set
  the server up. [#1379]
- `irsync remote` and the web admin panel connect again when the daemon
  drops the connection while it reloads its settings, instead of failing.
  A change that was already sent is not sent twice: if its answer is lost,
  the command still fails, and `irsync remote SERVER show` shows whether
  it was applied. [#1422]
- When `irsync pair` reaches the new daemon but keeps losing the connection
  before it answers, it now says so and names the daemon's log. Before, it
  said the daemon "refused this client". [#1423]
- On Windows, a first sync of many small files into deep folders is faster
  again. Since v0.1.0-beta.12 the check for 8.3 short names walked down to
  the folder for every new file; now it does so once for each folder.
  [#1246]
- On a Mac, a sync with a server outside the Mac's own network could hang
  for minutes after the connection dropped, for example after a change of
  Wi-Fi. This was new in v0.1.0-beta.12. [#1303]
- In the container image, a daemon run as another user (`--user`, or
  `user:` in Compose) can now export folders mounted under `/data`.
  Before, `irsync export add` said "not a directory". [#1322]
- When another program keeps the port of mDNS (UDP 5353) to itself, as on
  TrueNAS, the daemon and the client now warn and go on without mDNS.
  Before, they stopped with "Cannot bind to IPv4 or IPv6". [#1322]
- On Windows, `irsync export add` refuses a path with a drive in the middle,
  such as `k:\\?\C:\Photos`, where `k:` is read as drive K. Before, it could
  export another folder than the one you typed. [#1238]
- On Windows, a sync into the top of a drive, such as `E:\`, no longer
  writes into the drive's own `$RECYCLE.BIN` or `System Volume
  Information` when the other side has folders of those names, as a copy
  of a Windows drive does. They are left out, as the book says. Before,
  such files landed in the Recycle Bin and were sent again on every run.
  [#1234]
- irsync now runs on Linux kernels older than 3.17, such as those of
  Synology's DSM 6 and CentOS 7. Before, it stopped at start with
  "getentropy failed.". On such a kernel a start can take a few seconds and
  print lines about `RNDGETENTCNT`; that is not an error. [#1420]
- irsync's own temporary names, `.irsync.NAME.part` and `.irsync.NAME.tmp`,
  are now told apart in any mix of upper and lower case, on every system. A
  name such as `.IRSYNC.x.TMP` from the other side is refused, as the
  lower-case one always was, so it cannot stand in for a temporary file on
  a volume that ignores case. Such names are not synced. [#1233]
- On Windows, a daemon that `irsync setup --no-service` started can now be
  stopped and replaced by `irsync setup`, and a Ctrl-Break in the window
  it was started from no longer stops it. When setup ran over ssh, the
  daemon now keeps running after the ssh session ends. [#1403] [#1430]

### Behind the scenes

- The release archives no longer hold `CHANGELOG.md`. Each release's notes
  are on its page on GitHub. [#1332]
- The releases are built with Rust 1.101. [#1398]

## v0.1.0-beta.12

This release adds the web admin panel, an app in the browser that manages a
server. New devices can pair with a one-time code, `irsync update` upgrades
irsync here or on a server, and there is a container image. Many small files
now sync faster over long links.

### Upgrading

- Both ends need this version: the protocol changed (version 16), and an
  older irsync on the other end is refused with a version mismatch. For a
  server you set up with `irsync pair`, upgrade the client and run
  `irsync pair myserver` again: it offers to upgrade the server. [#1111]
- An export may no longer hold irsync's own files: its config, its keys or
  its state directory. `export add` refuses such a folder, and the daemon no
  longer serves one that is already in the config; it says so in its log.
  This includes your whole home folder and `/`. Export the folders inside
  it instead. [#957]
- The install scripts now change your shell's startup files. `install.sh`,
  and the copy `irsync pair` runs on a server, adds one line, below a note,
  to `~/.bashrc` (`~/.bash_profile` on macOS) or `.zshrc`; fish gets files
  of its own under `~/.config/fish`. `install.ps1` adds a line to your
  PowerShell profiles. The line puts `~/.local/bin` on `PATH` and turns on
  tab completion. To leave the files alone, add `--no-modify-path`
  (`-NoModifyPath` on Windows) or set `IRSYNC_NO_MODIFY_PATH=1`: the
  installer then prints the line instead. `--uninstall` (`-Uninstall`) takes
  it out again. [#367]
- `irsync pair` has no flag for this. To keep a server's startup files
  untouched, install irsync there by hand with `--no-modify-path`. [#367]
- Several metrics have new names, so dashboards and alerts need a change:
  - `irsync_bytes_literal_total`, `irsync_bytes_matched_total` and
    `irsync_bytes_hashed_total` are now `irsync_literal_bytes_total`,
    `irsync_matched_bytes_total` and `irsync_hashed_bytes_total`.
  - `irsync_files_hashed_total` is now `irsync_hashed_files_total`, and
    `irsync_deleted_total` is now `irsync_deleted_entries_total`.
  - `irsync_file_transfer_seconds`, `irsync_hash_wait_seconds` and
    `irsync_fsync_seconds` now end in `_duration_seconds`.
  - The label `dir` of `irsync_wire_bytes_total` is now `direction`.
  - `irsync_files_total` counts regular files only, as `transferred` or
    `skipped`. What it counted as `created` and `failed` is now in
    `irsync_created_entries_total` and `irsync_failed_entries_total`.
  - `/metrics` serves real histograms, with buckets, instead of summaries.

  [#443] [#1157]
- `fileset` no longer has the `fjall` manifest store. For a tree with a
  `.fileset.fjall` manifest, make a new one with `fileset init`. [#1034]
- On a ReFS volume, irsync now tells files apart by their full 128-bit id.
  The numbers it stored for files there no longer match, so the first run
  after upgrading reads and hashes those files again, and a transfer that
  was interrupted there may start over. NTFS, FAT32 and exFAT are not
  affected. [#1235]
- `fileset` does the same. A manifest of a tree on ReFS holds the old
  numbers, so the first `fileset update` after upgrading hashes every file
  there again. Run `fileset check` before that update, as always. [#1243]
- `pbwalk` no longer has irsync's message definitions built in: pass them
  with `--proto-path`. [#771]
- `irsync` and `fileset` with no arguments at all now exit with 0, not 2.
  They still print the short help, now on stdout. [#1140]

### New

- The web admin panel: an app in the browser that manages a server's
  daemon. Share folders, connect a new device with a one-time code, and
  see and change what each device may use. `irsync setup --panel=yes`
  sets it up beside the daemon, on port 8443, and `irsync pair --code`
  connects a device with the code it makes. See "Manage a server with the
  web admin panel" in the book. [#358]
- Pair a new device without ssh: `irsync remote myserver invite add photos=rw`
  prints a one-time code, and `irsync pair --code CODE` on the new device
  uses it. A code works for an hour unless you give `--expires`. [#958]
- `irsync update` upgrades irsync on this machine, and `irsync update myserver`
  on a server, over ssh. A beta follows the betas until a stable release is
  newer; `--beta` and `--alpha` choose another channel. It works for an
  irsync that the install script placed. [#801] [#1175]
- A container image with each release, for x86_64 and arm64:
  `ghcr.io/irsync-dev/irsync`. Without a command it starts
  `irsync serve --setup -vv`, which makes the keys it needs and runs the
  daemon and the web admin panel. It shares only folders mounted from
  outside the container, since anything else is lost when the container is
  replaced. See "Run the daemon in a container" in the book. [#359] [#963]
  [#1199]
- `irsync serve` runs the daemon and the web admin panel together, for a
  container, where no service manager runs them. It starts either one again
  when it stops, and marks each line of their output with which one wrote
  it. `--setup` first sets up both, without starting them as a service.
  [#963]
- `irsync remote myserver` with no command opens a prompt for that server.
  `begin` collects changes and `commit` sends them as one. [#300]
- Tab completion for bash, zsh, fish and PowerShell. `irsync completions SHELL`
  and `fileset completions SHELL` print the script, the install scripts turn
  it on, and the deb, rpm and Homebrew packages install it for bash, zsh and
  fish. [#367]
- Tab in `irsync` also completes the names in your config file: saved
  servers (`my<Tab>` gives `myserver:`), clients and exports, and the keys
  of `irsync config`. Flags are offered once you type a `-`. [#967]
- The whole book now comes with irsync, to read offline. `irsync man --html`
  and `fileset man --html` open their pages in it. [#842] [#843]
- On a machine without AES instructions, such as a Raspberry Pi 4, irsync
  now encrypts with ChaCha20, which made syncs there about twice as fast.
  For a daemon, `irsync setup` writes `ciphers = "chacha20"` under
  `[daemon]`. [#933]
- `--modify-window NUM` (`-@ NUM`), as in rsync: times that differ by no more
  than `NUM` seconds count as the same. [#891]
- With a relay of your own on both sides, the client finds the daemon on
  that relay without a lookup: `dns`, `dht` and `mdns` can all be off.
  When the daemon is not there and the lookups are off, each try gives up
  after 10 seconds, and the error says so and names what to change.
  [#1272] [#1285]
- `fileset` seals each manifest it writes with a checksum over the whole
  file, and warns when a seal is missing or broken. `--require-seal` makes
  that an error, and `--no-seal` leaves the seal off. [#537]
- `-P` shows how full the network receive buffers are on both machines, on
  Linux and macOS. [#382]
- The metrics now say which irsync they come from: `irsync_build_info` is
  always 1 and carries the `version` and the `commit` as labels, so a
  dashboard can tell the numbers before an upgrade from those after. [#1158]
- `pbwalk` also reads ordinary protobuf data, with `--input message` or
  `--input stream` and `--type`. [#1033]

### Faster

- Many small files over a long link: each file whose data goes over the
  network takes one round trip less to finish, a file no longer holds up the
  next one while it waits for an answer, and `--parallel` is now 256 by
  default, not 128. [#1111]
- A push of many small files takes less CPU on both sides, and the daemon
  writes about half as much to its index. [#384] [#455] [#538]
- A push of many small files from a Mac no longer spends most of its CPU
  time opening files. `concurrent_opens` in the config changes how many it
  opens at once. [#1051]
- On a Mac, a push to a server on the same local network is about as fast
  when irsync finds the server by itself as with its `address` in the
  config. In a test over a 1 Gbit/s network, 2.3 GB took 22 s instead of
  33 s, with a third of the CPU time. [#1106] [#1303]
- With `congestion = "cubic"`, a connection starts without a short wait.
  [#434]
- `fileset check` on Windows is much faster on very deep trees. [#636]

### Fixed

- When a direct path between the two machines goes silent, irsync now closes
  the connection before any of the sync's data can move onto a public relay
  it was told to use only for connecting. [#1169]
- Several short network failures that ended a sync for good now make it
  reconnect and resume: a direct path that takes over 10 s to come up, a
  file list that arrives late, and a single stream that breaks. [#808] [#809]
  [#820]
- When the connection drops at the very end of a push, the client no longer
  runs the whole sync again. [#819]
- When a relay does not answer at once, as on a slow mobile link, irsync now
  finds it within seconds. It used to take 20 to 26 s. [#1212]
- USB sticks and SD cards with FAT32 or exFAT: on Linux and macOS, a repeated
  sync no longer sets every time and permission again, and `-H` makes a copy
  where it used to fail. On a Mac, files can now be placed on such a volume
  at all. [#892] [#939]
- On volumes that keep times to the second only, such as HFS+ and some ext4,
  a repeated sync no longer sees every file as changed. [#873]
- On a Mac, `--delete` onto FAT32 or exFAT leaves the `._NAME` files alone in
  which macOS keeps a file's attributes. `--delete-system-files` deletes them
  as before. [#938]
- A symlink is no longer made again on every run with `-p` between a Mac and
  another system. [#1187]
- A client that lost its key and made a new one can pair again over ssh. A
  client you removed gets access again too when it pairs this way, since it
  needs an ssh login to the server for that. [#866]
- A daemon with a fixed port in `listen` now applies its changed settings on
  a reload. [#950]
- `irsync setup` no longer says the daemon has started before it has. [#909]
- A failing mDNS send (the lookup on the local network) is shown once, not
  every second. On macOS, the daemon under launchd still cannot send mDNS;
  clients find it in other ways. [#886]
- On Windows, a cloud folder that irsync cannot read as a normal folder is
  skipped with a warning. It used to give an error and hold back `--delete`.
  [#1240]
- Two `fileset update` runs on one SQLite manifest no longer run over each
  other: the second is refused. [#1084]
- `fileset update` no longer misses a change made in the same instant as the
  update before it.
- On Windows, a name sent by the other end that is the 8.3 short name of a
  file or folder already there, such as `LONGFI~1.TXT` for
  `longfilename.txt`, no longer replaces that file or lands in that folder.
  It fails by itself with `is another name of NAME`. [#1232]
- A folder very deep in a tree, whose path below the synced folder is
  longer than 4096 bytes on Linux or 1024 on macOS, no longer fails with
  `File name too long` on the receiving side. [#1239]
- A dry run with `-c`, such as `irsync -acni`, now reads both sides and
  lists only the files whose content differs. It used to list every file
  as changed, even when both copies were the same. [#1284]
- When the source has no trailing slash, the lines of `-v` and `-i`
  now start with the source folder's name, as rsync's do:
  `lisbon/IMG_0412.jpg` for `irsync -av ~/Photos/lisbon myserver:photos/`,
  where the folder itself is copied. [#1301]
- An `-i` line for a folder now ends in a slash, as rsync's does:
  `cd+++++++++ day1/`. [#1306]
- A single file copied to a new name, as in
  `irsync -av a.jpg myserver:photos/new`, is now listed by `-v` and `-i`
  under its own name, `a.jpg`, as rsync lists it. [#1310]
- On a push, the progress percent no longer counts a file twice when the
  server finds its content unchanged and leaves it in place. Such a file is
  no longer counted as transferred in the progress display or listed by
  `-v`, as on a pull. [#1221]
- On a Mac, a name that is not valid text now fails with `not a valid name on
  this system` instead of `Illegal byte sequence (os error 92)`. [#1188]
- On a Mac, two names that differ only by case or only by Unicode form (`é`
  as one character, or as `e` and an accent) no longer land in one file. The
  second fails by itself with `differs only by case from NAME` or `differs
  only by Unicode form from NAME`, and the first stays. The same holds for
  case on FAT32 and exFAT sticks on Linux. [#1186]
- On a Mac, a repeated sync with `--delete` onto an HFS+ or FAT32 volume
  no longer deletes files with an accent in their name. [#1186]
- On a Mac, a repeated sync onto an HFS+, FAT32 or exFAT volume no longer
  sends unchanged files with an accent in their name again. With `--delete`,
  files the source no longer has now also go from folders with an accent in
  their name. [#1194]
- A session that failed, for example because the connection was lost, no
  longer leaves the metrics without its wire bytes, the files it transferred
  and the entries it deleted. `irsync_wire_bytes_total` now also moves once
  a second during a transfer, not only at its end. [#1155] [#1202]
- On the sending side, `irsync_file_transfer_duration_seconds` and
  `irsync_file_size_bytes` no longer get a sample for a file the receiver
  found unchanged and left in place. [#1213]
- A session that fails and is never resumed now also counts the entries it
  listed, the files it skipped and the entries it created. A session spread
  over several connections counts each of these once: a file an earlier
  connection transferred is no longer also counted as `skipped`, and the
  sending side now counts skipped files too. [#1203]
- A file placed just as a connection was lost is no longer missing from
  `irsync_files_total{result="transferred"}` once the session resumes. It
  went uncounted on the side that did not hear of it in time, the sending
  side or both. [#1267]

### Behind the scenes

- The book has new pages: irsync or rsync, running your own relay, which
  outside servers irsync contacts, and how irsync is built. [#1262]
- The parts that run a sync are rewritten as state machines, with tests that
  play a faulty other side. [#805]
- iroh and noq, the network libraries, are now at 1.7, with fixes of our own
  on top in the release builds. A build with `cargo install` does not have
  those fixes, so it can be slower. Other dependencies are updated too, one
  of them for a security fix. [#1121]

## v0.1.0-beta.11

This release adds `irsync setup`, which makes a machine a client, a server
or both, and which the install scripts now run for you. irsync no longer
makes keys on its own. Betas now also come through Homebrew, apt and dnf.

### Upgrading

- The protocol changed again. An older irsync cannot talk to this one, so
  update the client and every server together. For a server you set up with
  `irsync pair`, upgrade the client and run `irsync pair myserver` again: it
  offers to upgrade the server. [#566] [#756]
- irsync no longer makes a key on its own and no longer uses
  `~/.ssh/id_ed25519`. Without a key, a sync and the daemon stop and say what
  to run: `irsync id add` or `irsync id add daemon`. Keys irsync made before
  keep working. If your client used `~/.ssh/id_ed25519`, copy it in with
  `irsync id set client ~/.ssh/id_ed25519` to keep its access; a new key
  would need new grants. [#753]
- The install scripts now end with `irsync setup`, which asks on the terminal
  what this machine is for. In a script, answer ahead with `--client=yes|no`,
  `--daemon=yes|no` or `--yes` (`-Client` and `-Yes` on Windows).
  `--uninstall` now also stops the daemon and removes its service. [#755]
- `irsync pair` asks before it upgrades a machine or sets up a daemon on a
  server that already has irsync. In a script, add `--yes`; without it and
  without a terminal, `pair` stops when it has something to ask. [#756]
- `irsync ls HOST:PATH` now lists, like `irsync list`. It used to push a
  local file named `ls`. To copy such a file, write
  `irsync sync ls HOST:PATH`. [#786]
- `sent` and `received` at the end of a run now count irsync's own data, as
  rsync does, and no longer the network's overhead. `-v` also prints a line
  for each directory it creates or changes. Scripts that read this output may
  need a change. [#387] [#440]

### New

- `irsync setup` makes the keys a machine needs and, for a server, installs
  and starts the daemon as a service. Run it again at any time: it keeps what
  is there and asks nothing. Windows can only be a client for now. [#754]
- `irsync pair` uses the irsync a server already has when the two can talk to
  each other, and starts its daemon again if it has stopped. [#756]
- Betas and alphas now also go to Homebrew, apt and dnf, each in a channel of
  its own: `brew install irsync-dev/tap/irsync-beta`, or the `beta` channel
  on dist.irsync.org. [#523]
- The macOS programs are signed with an Apple Developer ID and checked by
  Apple (notarized). [#370]
- The daemon keeps its own log small: at 10 MiB it starts a new file and keeps
  one old one. `log_size` under `[daemon]` changes the size, and
  `irsync daemon --log-file FILE` writes the log to a file of your choice. On
  macOS the log is in `~/Library/Logs/irsync/`. Under systemd the journal
  keeps it, as before. [#283] [#754]
- Every `list` command has the short form `ls`, and every `remove` the short
  form `rm`. `irsync config unset` is now `irsync config remove`; `unset`
  still works. [#786]
- `install.sh` can check the installer's signature with OpenSSL 1.1.1 or
  newer, so a first install on most Linux machines no longer needs minisign
  for that.
- `irsync id list -v` and `irsync server list -v` also print each id in the
  form DNS uses, for checking a lookup by hand. [#337]
- irsync has a Discord server for questions and for meeting others who use it:
  [irsync.org/chat](https://irsync.org/chat). Bugs still go to GitHub Issues.
  [#357]

### Fixed

- After a sync or a daemon is stopped hard (Ctrl-C, `kill -9`, a power cut),
  the next run keeps the pieces that had already arrived instead of asking
  for the last few seconds again. [#734]
- A resumed run no longer shows 100% too early: it shows no percentage until
  the total is known. [#392]
- A dry-run push to a new path leaves no index file behind on the server.
  [#732]
- On Windows, adding an automatic export no longer fails now and then with
  "Access is denied". [#795]
- When a local file or folder is named like a command, as in
  `irsync -a ls myserver:photos/` or `irsync server myserver:photos/`, the
  error now says how to copy it. [#793] [#813]
- The warning about small UDP buffers goes to stderr like every other warning,
  and no longer calls the size a limit on macOS and FreeBSD. [#380]
- A failed connection attempt from an unknown machine no longer fills the
  daemon's log with warnings. `-vvv` shows it, with the address it came from.
  [#386]
- A command typed without what it needs, such as `irsync pair`, prints a short
  help instead of every option. [#740]
- Receiving many small files takes the daemon a little less CPU. [#736]

### Behind the scenes

- The book has new pages on security, on how irsync finds a daemon and picks
  a path, and tables of the protocol's states. The README was rewritten.
  Maintainers can install a draft release to test it before it is public, and
  the release scripts are tested on Windows and macOS too. New tests cover a
  file that arrives damaged and a write that fails part of the way. [#334]
  [#337] [#340] [#355] [#516] [#720] [#807] [#828]

## v0.1.0-beta.10

This release adds compression with `-z`, shows symlinks in listings and
under `-v`, and makes `irsync show` safe to paste into a public issue. It
also makes resuming lose less work after a dropped connection.

### Upgrading

- The protocol changed again. An older irsync cannot talk to this one, so
  update the client and every server together. [#567]
- `irsync show` now hides private details: names, folders, ids, host and
  user. Scripts that read its output need `--redacted=no`, which gives the
  old output. [#667]
- A command that needs more words, such as `irsync client` or
  `irsync server`, now prints a short help and exits with status 2 instead
  of listing. Type `list` to list: `irsync client list`. [#519]
- `irsync id list` prints one line per identity: `client` or `daemon`,
  then its id. It no longer creates the client's key. Scripts that read it
  must follow the new format. [#519]

### New

- `-z` (`--compress`) compresses file data with zstd, on a push and on a
  pull. It is off by default, as in rsync. `--stats` counts literal data
  before compression; the saving shows in the bytes sent and received.
  [#567]
- `irsync id add`, `irsync id set` and `irsync id remove` manage the
  client and daemon identities. A bare `irsync`, or a word that is not a
  command, prints a short help. [#519]
- `irsync show --debug` prints a full report of the install, and
  `--debug=json` prints it as JSON. Both hide private details unless you
  add `--redacted=no`. Plain `irsync show` no longer asks for a key's
  passphrase. [#667]
- Listings with `irsync HOST:PATH` show symlinks as `link -> target`, as
  rsync does. [#682]
- `irsync -v` and `irsync -n -v` list the symlinks they make or would
  make, as `link -> target`. [#706] [#715]
- `irsync pair` now also copies the HTML manual to the server, so
  `irsync man --html` works there. [#557]
- With Homebrew, `irsync man --html` now finds the HTML manual. [#558]
- `irsync show` lists the daemon identity right after the client
  identity, instead of among the exports. [#671]

### Fixed

- A dry-run push (`irsync -n`) no longer changes the server: it creates
  no folder and adds no automatic export. [#456]
- When a server allows syncs only over a direct path, a client with a short
  `--idle-timeout` now shows the server's reason instead of "no reply to
  Hello". [#459]
- After a dropped connection, the next one resends less: a chunk already
  written whole is kept when it checks out, and a writer's progress is
  saved even while the index is busy. [#548] [#679]
- `--stats` counts every created item after a resume that had to plan
  again. [#704]
- A source folder named like irsync's temporary files is left out whole.
  When a folder can't be created, irsync prints one line with how many
  entries below it were not created, instead of one error each. [#528]
- An unreadable source folder prints only `irsync:` lines, without a log
  line or an empty path. [#681]
- Warnings from the libraries irsync uses look like irsync's own
  (`irsync: warning: ...`) up to `-v`. [#385]
- `irsync show` hides a few more private details: a relative `--config`
  path, `file://` URLs and names with accented letters. [#672]

### Behind the scenes

- Releases are made from a prerelease run that already passed, and the
  crates go to crates.io from the release itself. Intel Mac and x86_64
  FreeBSD are built but not tested, and arm64 FreeBSD is no longer built.
  Several flaky tests were fixed. [#627] [#692] [#696]

## v0.1.0-beta.9

The first release on crates.io: `cargo install irsync@0.1.0-beta.9` now
works. It also brings rsync-style listings, the manual on Windows, and fixes
for resuming and for changed files.

### Upgrading

- The protocol changed again. An older irsync cannot talk to this one, so
  update the client and every server together. [#620]
- `irsync HOST:PATH` and `irsync list HOST:PATH` list only the top level
  of the directory, as rsync does. Add `-r` to list the whole tree.
  `--no-recursive` no longer applies to listings. [#520]

### New

- Every crate is on crates.io. `cargo install irsync@0.1.0-beta.9` and
  `cargo install fileset@0.1.0-beta.9` build the programs from source. A
  build from crates.io counts as this release, so `irsync pair` can set up
  a server of another system or CPU from it. [#626]
- Listings show directories, with a `/` at the end, and symlinks. [#520]
- `irsync man` and `fileset man` show the manual on every system. On
  Windows they open an HTML copy in the browser, or print the page as text
  over SSH or into a pipe. Every download and package now has HTML copies
  of the man pages. [#546]
- Every release now goes to winget by itself, a beta as
  `irsync.irsync.beta` and `irsync.irsync.alpha`.
- `--version` of every program shows the commit it was built from and its
  date, like `0.1.0-beta.9 (882c501c8 2026-12-12)`. `pbwalk` has a
  `--version` now.
- The daemon removes `daemon.addr` when it stops cleanly. [#393]

### Fixed

- A session whose connection broke right after it started could not be
  resumed and started over. It now resumes. [#423]
- A file that changed while it was sent could end with a protocol error on
  the sender, although it arrived intact. [#620]
- On Windows, a symlink to a path of 260 characters or more can be synced.
  [#592]
- `fileset check` of an irsync copy no longer reports the junctions irsync
  skips as deleted. It counts them under `notpossible`. [#494]
- On FreeBSD, the open-file count in the metrics is exact. [#313]

### Behind the scenes

- iroh 1.6.0 from crates.io, and all dependencies upgraded, serde_json for
  two advisories among them. Many flaky tests fixed, the stress harnesses
  tested on Windows, and CI faster and stricter.

## v0.1.0-beta.8

The Windows release. irsync now runs on Windows and syncs between Windows,
Linux and macOS in either direction, and the release comes with Windows
downloads and an install script. Sync data also stays off n0's relays
unless you allow it, so read "Upgrading" first.

### Upgrading

- The protocol changed. An older irsync cannot talk to this one, so update
  the client and every server together.
- Sync data no longer goes through n0's relays by default. `relay` (in
  `[defaults]`, a server's entry and `[daemon]`, and `--relay`) now
  defaults to `connect`: n0's relays help the two sides connect, and the
  data takes a direct path, or a relay you run yourself. Set `relay = "transfer"` to let the data go
  through the relay as before. `relay = "default"` is refused. A sync fails
  when no direct path appears within `direct_timeout` (`--direct-timeout`,
  default 15 s). A daemon applies its own setting too, and the stricter
  side wins. [#433]
- On a machine with no home folder (or, on Windows, no app data folder),
  irsync no longer falls back to the current directory. It asks for
  `--config PATH` to write the config, for `state_dir` to sync, run the
  daemon, `irsync index` or `irsync gc`, and for `--identity` or
  `identity` for keys. A `~` with no home folder is refused. [#394]
- A session interrupted under this version saves its plan in a new way.
  Resume it with this version or a later one, not with beta.7. [#445]
- `filegen` makes trees of at most 4 GB by default, down from 25 GB, so a
  seed makes a different tree than before. `--max-total-size 25G` gives
  the old size. [#484]

### New

- irsync runs on Windows (x86_64 and arm64):
  - Download the zip from the release, or install with
    `irm https://irsync.org/install.ps1 | iex`. It puts `irsync.exe` and
    `fileset.exe` in `%LOCALAPPDATA%\Programs\irsync` and adds that
    folder to your `PATH`. `-Beta`, `-Alpha`, `-RequireSignature`,
    `-NoModifyPath` and `-Uninstall` work as their names say. [#369]
  - Syncs work in either direction between Windows and Unix. Owners and
    groups are not sent, special files and junctions are skipped with a
    warning, and symlink targets are translated.
  - A sync root can be on NTFS, ReFS, exFAT or FAT32. On exFAT and FAT32,
    times are rounded to 2 seconds, a symlink fails with a clear message,
    and with `-H` a hard-linked file arrives as a copy. [#399]
  - The client key is `%USERPROFILE%\.irsync\id_ed25519`. `irsync pair`
    and `irsync ssh-setup` are not available on Windows yet.
  - The daemon stops on Ctrl-C, Ctrl-Break or when its console closes.
- `fileset check` and `fileset list` read a manifest made on the other
  kind of system, Unix or Windows, and say what cannot be compared there
  (`notpossible=N`). On Windows, a manifest records a symlink's target as
  Windows shows it. [#408]
- `irsync remote myserver index` starts an indexing run on the server and
  follows it to the end. `irsync remote` also runs `export set` and
  `export rename`.
- `irsync pair` can set up a client that may only sync:
  `--export NAME=rw|ro`, `--all-exports rw|ro` and `--admin` give it
  exactly those rights. [#286]
- irsync warns when the kernel allows smaller UDP buffers than irsync asks
  for, on the client and on the daemon's machine, and says how to raise
  the limit. The book has a new section, "Tune the kernel for
  long-distance links". [#375]
- `irsync myserver:` says so when the server shares no exports with this
  client, instead of printing nothing. [#353]
- The client prints the daemon's warnings as `irsync: warning: …`. `-q`
  hides them.
- New metrics: `process_minor_page_faults_total`,
  `irsync_piece_buffers_total` and `irsync_piece_buffers_freed_total`.

### Fixed

- On a volume that ignores case, such as the default on macOS, a client
  can no longer reach an inner export by spelling its path in another
  case, so the inner export's `read_only` and read-only grants hold.
  [#295]
- `fileset check` and `fileset list` check a redb manifest when they
  open it, so a damaged or crafted one gives an error instead of a scan
  that never ends. [#250]
- A resumed sync counts what earlier runs already placed, so its progress
  percent is right. [#310]
- A push into an automatic export whose folder was deleted on the server
  makes the folder again, instead of failing. [#374]
- A pull names each path the server could not list, instead of only
  saying the listing is incomplete. [#475]
- `irsync remote` says "request too large" for a change over 64 KiB, and
  gives up after 60 s on a server that does not answer. [#299]
- The receiving side uses less CPU: it opens fewer folders per file,
  copies data less often, checks a chunk in memory and writes the index
  much faster.
- On Windows:
  - Sending is several times faster. [#416]
  - An export set up with a short folder name (such as `RUNNER~1`)
    matches a request that spells the folder in full. [#395]
  - The daemon no longer fails with "Access is denied" while the lock on
    its config is being removed. [#489]

### Behind the scenes

- The code is split into crates: `irsync-engine`, `irsync-cli`,
  `irsync-client`, `irsync-daemon`, `irsync-platform` and others. Log
  lines of the moved code are named after their new crate;
  `RUST_LOG=irsync=debug` still works.
- CI tests every change on Windows, and the scripts in the repository
  run on Python under uv.
- curve25519-dalek is updated to 5.1.0 (RUSTSEC-2026-0620). The faulty
  code is not part of irsync's build.
- `tools/bench-link.sh` times a push against rsync and `tar | nc`.
- Several flaky tests are fixed.

## v0.1.0-beta.7

A release about safety and a cleaner setup. A review of everything the
other side of a sync can send led to many fixes, every connection offers a
key exchange that holds against a future quantum computer, and the new
`irsync pair` is now the only command that uses ssh. The configuration and
the command line were cleaned up, so read "Upgrading" first.

### Upgrading

- The protocol changed. An older irsync cannot talk to this one, so update
  the client and every server together.
- `irsync.toml` has a new layout, and irsync refuses a file from beta.6 at
  the first line it no longer knows. Change it by hand, with the
  configuration reference at hand:
  - `[hosts.NAME]` is split into `[servers.NAME]`, the machines you
    connect to, and `[clients.NAME]`, the machines your daemon lets in.
    Grants name clients. The file starts with `config_version = 2`. [#202]
  - `[client]` is now `[defaults]`, and the top-level `identity` moves
    into it.
  - `[all]` and `[immediate]` are now `all_exports` and `all_paths` on
    the client, and `[daemon] immediate` is now `allow_all_paths`. [#284]
  - One `relay = "default" | "disabled" | "URL"` replaces `relay` and
    `relay_mode`. `dht`, `dns` and `mdns` are plain keys in `[daemon]`,
    `[defaults]` and each server, and `[daemon.discovery]` is gone.
  - The export setting `warm_index` is now `index_at_start`.
- The first command that changes `irsync.toml` writes it in a fixed order.
  Comments stay, blank lines do not.
- irsync refuses a config file, a private key or a passphrase file that
  other users can read or write, or that belongs to another user, as sshd
  does. `chmod 600` fixes it. `unsafe_config_allowed = true` at the top of
  `irsync.toml` turns the check off.
- A sync no longer uses ssh. `irsync pair myserver` sets a server up: it
  installs irsync there, lets your client in, starts the daemon as a user
  service and saves the server. A sync to a name that is not a saved server
  stops and points to `irsync pair`. Run `irsync pair` once for each server
  you set up before, to update it. [#277]
- Commands and flags that changed:
  - `irsync host` is gone. Use `irsync server` and `irsync client`.
  - `--ssh`, `--rsh`, `--no-install` and `--no-remote-dht` left the sync.
    `irsync pair` has `--rsh`, `--no-ssh-install` and `--server-no-dht`.
  - `--timeout SECS` is now `--idle-timeout DUR`.
  - `--relay default|disabled|URL` replaces `--no-relay` and the old
    `--relay URL`, and `server add --relay-mode` is gone.
  - `export add --ro` is now `--read-only`.
  - `irsync export update` is now `irsync index --export NAME`.
  - `grant add` and `grant remove` no longer take `all` or `immediate`.
    Use `irsync client set`.
- Every mistake on the command line exits with 2. Some used to exit with 1.
- A push of one file onto a symlink is refused when the link has an
  absolute target or leads out of the export.
- A client with a grant for only one of two exports of the same directory
  can no longer use the other export's name.
- `fileset` refuses a manifest written by an older version. Make it again
  with `fileset init`.

### New

- `irsync pair` ends by reaching the daemon over iroh, the way a sync
  will, and says so when it cannot. [#312]
- `irsync remote myserver` manages a server's exports, clients and grants
  from your client, with no shell on the server. The server gives a client
  that right with `irsync client set myclient admin=rw`, or `admin=ro` to
  only read. `irsync pair` gives it to your client. [#203]
- `irsync client set` sets a client's `all_exports`, `all_paths` and
  `admin`. `all_paths = "ro"` is new: read any path, write none. [#284]
- `irsync export set`, `irsync export rename` and `export add --fsync`.
  `export add` also changes an export that is already there.
- `--identity` works on every command, and `-q` quiets the management
  commands.
- Every connection offers the hybrid key exchange `X25519MLKEM768` first.
  A recorded connection between two irsync of this version stays safe from
  a future quantum computer. `pq_key_exchange = "require"`, or
  `--pq-key-exchange require`, refuses a connection without it. `-vv`
  shows which key exchange a connection got. [#240] [#241] [#255]
- A chunk that a dropped connection left half done continues where it
  stopped. On a link that drops more often than one chunk can cross, a
  transfer now finishes. [#281]
- A big push over a link that drops often keeps going, as long as each
  connection moves data. [#271]
- The daemon setting `max_dormant_sessions_per_key`, default `25`, limits
  the interrupted sessions one client key may leave in an export.
- A run with several sources names each session in the progress block, and
  the name stays above its finished lines. [#112]
- `fileset init --store redb` keeps the manifest in one small file, for a
  tree that travels. It can be read on media that cannot be written to.
  [#192] [#206]
- `fileset` runs on Windows.
- The book has a page on the threat model. Security problems can be
  reported privately on the repository's Security tab.
- The landing page has the version switcher, and the book of the
  development version moved to dev.irsync.org. [#288] [#318]

### Fixed

- irsync checks what the other side of a sync sends much more strictly:
  - A receiver places only the one file of a single-file sync, and nothing
    that its own filter rules exclude.
  - Files are read and written through directories opened without
    following symlinks, so a sync stays inside the export and the
    destination even when a directory is swapped for a symlink.
  - A sender learns nothing about the old copy of a file it updates.
  - A session holds a limited number of filter rules, paths and hard-link
    checks.
  - Text from the other side is printed with control characters and
    characters that change the direction of text escaped, and a log entry
    stays on one line.
  - An export's name counts only for a client with a grant for it.
- Partial files, the index, the daemon's log and a new config file can be
  read by their owner only. Saving the config keeps its permissions.
- `fileset` trusts a manifest that came with a tree less: it refuses one
  that is a symlink or holds links, views or triggers.
- `--reconnect` counts an outage from the first dropped connection, not
  from the start of the run. A long first connection that drops is always
  dialled again. [#223]
- On a lossy link, the daemon's last answer, such as a refusal, reaches the
  client. [#298]
- A daemon's refusal no longer looks like an empty list of exports, and a
  refused listing no longer prints an error from iroh first. [#256]
- The progress block:
  - A file that is fully sent and waits for the other side no longer shows
    as stalled. [#120]
  - On a pull, a file gets its row when its data arrives, not while it
    waits its turn. [#114]
  - The rows show the files that are moving, not the largest ones, and the
    last line says how many hidden rows are stalled. [#121]
- `irsync show` no longer creates a daemon key, `irsync config get` prints
  the default of every key, and help, errors and the book were corrected
  in many places.

### Behind the scenes

- irsync builds on Windows, but does not run there yet. `tools/ci.sh
  typecheck` checks every platform from one machine.
- `pbwalk` shows where every byte of a protocol capture goes. [#231]
- aws-lc-rs replaces ring, iroh comes from upstream instead of a fork, and
  `cargo deny` refuses a new duplicate crate version. OpenSSF Scorecard
  checks the repository. [#124] [#209]
- Release notes live in `CHANGELOG.md`, and every release line gets a
  release branch. [#322]
- Several flaky tests are fixed.

## v0.1.0-beta.6

irsync and the install script now check a release's signature before they
install it. The progress block and the summary are right after a resume,
and the code is checked by more tools.

### New

- `--bwlimit` now limits a pull too, not only a push. [#111]
- irsync and the install script check the signature of a release before
  they install it. The install script never installs an unsigned release.
  [#89]
- The website holds the documentation once per release channel, and the
  book's header switches between them. The homepage shows the current
  versions. [#105] [#123]
- The man pages name the authors and the license.

### Fixed

- After a resume, the progress block and the summary report the right
  totals, percent and number of created files. [#26] [#103] [#133] [#139]
- A failed session says "failed" in the progress block, not "done". [#116]
- After a push of several sources, the finished lines of the last source
  stay on screen too. [#27]

### Behind the scenes

- The code that reads data from a peer is fuzzed every night.
- CodeQL, Miri and zizmor check the code and the workflows, and shellcheck
  checks every shell script.

## v0.1.0-beta.5

irsync now runs on FreeBSD, and the first sync to a new server installs
irsync there the same way the install script does. Releases are signed
from this one on.

### Upgrading

- The host setting `ssh_also` is now called `ssh_aliases`. Rename it in
  `irsync.toml`.
- An ssh setup now installs irsync on the server into `~/.local/bin`. A
  server set up by an older version is moved there from
  `~/.local/share/irsync/bin` the next time it is set up. [#28]

### New

- FreeBSD: irsync builds and passes its tests there, and a FreeBSD client
  can set up a FreeBSD server over ssh. There is no FreeBSD download yet,
  so you build it yourself.
- `irsync sync` and `irsync list` are commands of their own. The short
  form without a command name still works. [#62]
- `-v`, `-q`, `--config` and `--passphrase-file` work on every command. [#31]
- `irsync id generate --passphrase-file` writes an encrypted key. Where
  `--passphrase-file` is given, irsync refuses a key that is not
  encrypted.
- The progress block shows the current transfer rate, not only the
  average. [#25]
- The first sync to a server saves its host name as an alias, so the
  name you typed keeps working. The server grants access to the client by
  its host name too. [#33]
- A remote host can be an IPv6 address in brackets.
- `--no-install` and the `ssh_install` setting stop irsync from installing
  itself on a server.
- `irsync host add --client-id` adds a host that only connects to you.
- Every release is signed with minisign, on a machine that is not part of
  the build. The book explains how to check a download. [#89]

### Behind the scenes

- The developer setup script downloads its tools, with checksums, instead
  of compiling them. [#35]
- A release is built as a draft and published only after it is signed.

## v0.1.0-beta.4

The first release that calls itself a beta. The configuration moves into
one file, man pages arrive, and irsync has its own installer.

### Upgrading

- `hosts.toml` and `exports.toml` are no longer read. Everything lives in
  `irsync.toml`. Move what you still keep in the two old files there.
- The daemon refuses to run as root unless you opt in. An ssh setup
  refuses a root account as well. [#34]
- irsync writes host aliases, not raw IDs, into the grant lists whenever it
  saves the configuration. [#38]

### New

- Man pages: `irsync(1)`, `irsync.toml(5)` and one for fileset. They come
  with the tarballs, the Homebrew formula and the deb and rpm packages. [#51]
- A new install script, written for irsync. It also installs the man
  pages, and it works under Rosetta.
- `irsync host rename` renames a host and updates its grants. [#37]
- `irsync id list` lists the keys. A management command given alone, like
  `irsync host`, lists. [#32]
- `irsync host remove` refuses to remove a host that grants still name.
- `fileset list` prints what a manifest holds. [#29]
- `fileset -v` prints one line per entry, and the spinner shows the
  hashing speed. [#30]

### Fixed

- A hostile include or exclude pattern can no longer keep the matcher busy
  for a long time.

### Behind the scenes

- The website and the book share one design.
- Releases are cut from release branches, and the tag is created last, so a
  failed release leaves no tag behind.
- CI runs the same script a developer runs locally.

## v0.1.0-beta.3

Only the release process changed. irsync itself is the same as in beta.2.

### Behind the scenes

- A release starts with a pull request that changes the version.
- Every file of a release has a build attestation, not just the archives.

## v0.1.0-beta.2

This release makes the protocol visible, for debugging, and lets the first
sync install irsync on a server that runs another system than yours.

### Upgrading

- The way messages are framed on the wire changed, and the protocol
  version went up. An older irsync cannot talk to this one, so update
  both sides together.

### New

- `-vvvvv` prints every protocol message, on the client and on the
  daemon.
- irsync can write what it sends and receives as a capture file for
  Wireshark. The book has a page on debugging the protocol with it.
- An ssh setup works when the server has another operating system or CPU.
  irsync downloads the matching release, checks it and installs it there.
- The daemon counts `-v` the same way the client does.

### Fixed

- `--address` uses only the address you gave.
- The install script refuses downloads over plain HTTP.

### Behind the scenes

- Release files carry build attestations. The book explains how to verify
  a release.
- Every GitHub Action is pinned to a commit, and new dependencies are
  checked for known problems and licenses.

## v0.1.0-beta.1

The source of a sync can now be a single file.

### New

- Push or pull one file, not only a directory. It resumes like any other
  transfer, and the result is checked against rsync's.

### Fixed

- A push onto a symlink that points to a directory is refused.
- The first contact with a server retries when the connection drops, and
  `--timeout` limits how long it waits.

## v0.1.0-alpha.4

A release about trust in the result: irsync is now tested while the source
changes during the sync.

### Upgrading

- A sync prints nothing by default unless a file fails, like rsync. The
  live progress block now needs `--progress` or `-P`.
- `-v` lists the files, as rsync's `-v` does. The summary of a session
  moved to `-vv`.

### Fixed

- A file is placed with the permissions and owner it was checked under.
- Names of hard links are checked before they are linked.
- On macOS, the destination is kept when the source is missing.

### Behind the scenes

- The stress tests can write to the source while a sync runs, and judge
  every file at the destination against the history of the source.
- The Rust version is pinned, and CI runs the tests with cargo-nextest.

## v0.1.0-alpha.3

The first release published on GitHub. It carries the same irsync as
alpha.1, with updated dependencies.

### Behind the scenes

- Dependencies updated.
- CI builds the Linux release binaries on every change.
- A test makes sure existing keys keep their ID.

## v0.1.0-alpha.2

Tagged but never published. It fixed the lock file that kept alpha.1 from
building as a release.

## v0.1.0-alpha.1

The first tagged version, never published. It holds everything built up to
then, so this section describes what irsync was at the start.

### New

- **Sync over iroh.** irsync copies directory trees like rsync, with
  rsync's flags, over encrypted connections that need no open port.
  Without a direct path, a relay carries the data. `--address` connects
  directly on networks with no internet.
- **Resume.** A transfer survives a dropped connection and a restart of
  either side. It picks up where it stopped.
- **Fast transfers.** Files are cut into chunks, and only chunks the other
  side lacks are sent, on many streams at once. Renamed and copied files
  are found and not sent again.
- **What rsync users expect.** Deletion modes, include and exclude rules,
  hard links, sparse files, special files, owners and groups, `--inplace`,
  `--append`, `--bwlimit`, dry runs and itemized output.
- **Checked results.** irsync notices a source file that changes while it
  is read. `--paranoid` hashes everything a second time before it places
  a file.
- **Set up over ssh.** The first sync to a new server installs irsync
  there over ssh, starts the daemon and saves the host. After that, ssh
  is no longer needed.
- **Keys and access.** Each side has an Ed25519 key, and an existing ssh
  key works. A daemon serves named exports, and each one lists who may
  read or write it. `irsync host`, `export`, `grant`, `id` and `config`
  manage all of it in `irsync.toml`.
- **Progress and numbers.** A live progress block on a terminal, a time
  and resource summary with `-v`, and metrics and traces over
  OpenTelemetry.
- **fileset.** A separate tool that records a tree in a manifest and
  reports what was added, deleted or changed since.
- **Installing.** An install script, deb and rpm packages with signed
  repositories, and Homebrew.
- **Documentation.** The website and the book: a tutorial, how-to guides,
  the reference and how irsync works.

### Behind the scenes

- Every sync mode is compared with GNU rsync.
- A stress harness changes a tree at random, syncs it and compares both
  sides. A second one does the same over a simulated bad network with
  loss, dead zones and handovers.

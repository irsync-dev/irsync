# ADR-0011: Use ssh only once, in irsync pair, to install a lasting daemon

- **Status:** Accepted
- **Date:** 2026-11-10
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-cli`, `irsync-daemon`, `area:client`, `area:packaging`, `area:site`, `area:book`
- **Issues:** [#28](https://github.com/irsync-dev/irsync/issues/28), [#33](https://github.com/irsync-dev/irsync/issues/33), [#89](https://github.com/irsync-dev/irsync/issues/89), [#277](https://github.com/irsync-dev/irsync/issues/277), [#283](https://github.com/irsync-dev/irsync/issues/283), [#284](https://github.com/irsync-dev/irsync/issues/284), [#286](https://github.com/irsync-dev/irsync/issues/286), [#293](https://github.com/irsync-dev/irsync/issues/293), [#312](https://github.com/irsync-dev/irsync/issues/312), [#355](https://github.com/irsync-dev/irsync/issues/355), [#356](https://github.com/irsync-dev/irsync/issues/356), [#396](https://github.com/irsync-dev/irsync/issues/396), [#397](https://github.com/irsync-dev/irsync/issues/397), [#460](https://github.com/irsync-dev/irsync/issues/460), [#466](https://github.com/irsync-dev/irsync/issues/466), [#557](https://github.com/irsync-dev/irsync/issues/557)
- **Pull requests:** [#63](https://github.com/irsync-dev/irsync/pull/63), [#68](https://github.com/irsync-dev/irsync/pull/68), [#71](https://github.com/irsync-dev/irsync/pull/71), [#78](https://github.com/irsync-dev/irsync/pull/78), [#83](https://github.com/irsync-dev/irsync/pull/83), [#84](https://github.com/irsync-dev/irsync/pull/84), [#85](https://github.com/irsync-dev/irsync/pull/85), [#87](https://github.com/irsync-dev/irsync/pull/87), [#88](https://github.com/irsync-dev/irsync/pull/88), [#98](https://github.com/irsync-dev/irsync/pull/98), [#282](https://github.com/irsync-dev/irsync/pull/282), [#290](https://github.com/irsync-dev/irsync/pull/290), [#296](https://github.com/irsync-dev/irsync/pull/296), [#303](https://github.com/irsync-dev/irsync/pull/303), [#316](https://github.com/irsync-dev/irsync/pull/316), [#376](https://github.com/irsync-dev/irsync/pull/376), [#383](https://github.com/irsync-dev/irsync/pull/383), [#444](https://github.com/irsync-dev/irsync/pull/444), [#447](https://github.com/irsync-dev/irsync/pull/447), [#543](https://github.com/irsync-dev/irsync/pull/543), [#545](https://github.com/irsync-dev/irsync/pull/545). The first two rounds (ssh onboarding and the first-use pass of 2026-11-10, the cross-platform install of 2026-11-14) predate the project's use of pull requests for this work and went in as plain commits.
- **Supersedes:** none

This ADR is written after the fact. It gathers how a new server is set up,
from five specifications and one ruling that no longer exist as files: the
designs `docs/superpowers/specs/2026-11-10-ssh-onboarding-design.md`,
`2026-11-10-first-use-design.md` (with its mockup
`2026-11-10-first-use/home-mockup.html`),
`2026-11-14-cross-platform-install-design.md`,
`2026-11-17-ssh-install-matches-installer-design.md` and
`2026-11-24-pair-command-design.md`, and ruling R44 of
`docs/IRSYNC_DECISIONS.md` with its three amendments. It tells the story in
time order, from the first design of 2026-11-10 to the `irsync pair` command
of 2026-11-24, and says for each part what the code does today.

## Summary

irsync uses ssh for one thing only: `irsync pair HOST` logs in to a server
once, installs irsync there the way `install.sh` does, grants this client,
makes the daemon a user service, and saves the server on the client. Every
sync after that dials the daemon over iroh and never runs ssh. The reason
is the first-use experience: an rsync user who can `ssh myserver` should
get a first sync without copying ids between machines, and should still
see clearly that the data does not travel over ssh.

## Context

Before 2026-11-10, a first sync against a new server took five steps on
two machines: show the client's id, add an export on the server, grant
the client's id, start the daemon, then sync using the server's id. People
copied identities between machines by hand and had to declare an export
before they could move one file. rsync over ssh has none of that:
`rsync -av ~/Photos/ myserver:/srv/photos` works if `ssh myserver` works.

The website and the book still told the older story. The home page opened
with `irsync host add myserver <64 hex chars>`, an id that came out of
nowhere, and said to install on both machines. The one real first-run
failure seen by then was a copy mistake that the tool did nothing to
catch: in the manual setup a user ran `irsync id show` on the server, got
the server's *client* id, gave it to the client as the server's id, and
the connection timed out with nothing pointing at the cause.

rsync's ssh mode starts a server per run. irsync cannot work that way and
keep its promise: a session must survive the connection
([ADR-0001](ADR-0001-sessions-that-outlive-connections.md)), and later
runs must work from networks where ssh cannot reach the server. So the
daemon that ssh starts has to stay.

Four later facts pushed the design on:

- 2026-11-11: releases and `install.sh` arrived
  ([ADR-0027](ADR-0027-release-flow-and-branches.md)), so a release binary
  for another platform could be downloaded.
- 2026-11-15: user feedback in
  [#28](https://github.com/irsync-dev/irsync/issues/28): after a first sync over ssh, logging in to the server and
  typing `irsync` or `fileset` gave "command not found". A second round of
  feedback said the same for dash, fish and nushell, where the installer's
  `PATH` advice did not help.
- 2026-11-18: releases became signed
  ([ADR-0031](ADR-0031-release-gate-and-verifiable-files.md), [#89](https://github.com/irsync-dev/irsync/issues/89)).
- 2026-11-24: [#277](https://github.com/irsync-dev/irsync/issues/277): a sync that quietly logs in over ssh to restart a
  daemon is hard to see, and suggests that irsync keeps using ssh.

### Requirements

From the designs, in the order they were set:

- Must: with irsync on the client only and a working `ssh myserver`, one
  command sets the server up and a sync follows, with no id copied by hand.
- Must: everything on the server happens as the ssh user. No root, no
  `sudo`; the install lives in the user's home.
- Must: irsync calls the system `ssh` and has no ssh code of its own, so
  `user@host`, `~/.ssh/config`, agents, jump hosts and known-hosts
  behaviour work as they do for rsync.
- Must: on the server, only a POSIX shell and `uname` are assumed (since
  2026-11-17 also plain `tar`). The server needs no internet access.
- Must: running the setup against a server that is already set up changes
  nothing and succeeds. Each step checks before it acts.
- Must: the setup never re-adds a grant in answer to a refusal, so a
  choice the server's owner made is not undone.
- Must: the server only ever gets the client's exact build. A failure
  changes nothing on the server.
- Must (2026-11-17): the ssh install and `install.sh` give the same
  result, from one script, and neither edits shell startup files.
- Must (2026-11-24): a sync (push, pull, list) never runs ssh, and never
  fails without saying what to do next.
- Must (first use): a first example never needs an id the reader does not
  have yet; the pre-release status is not hidden in small print; the home
  page tabs work without JavaScript.
- Should: no confirmation prompt. The setup makes the changes, then prints
  a short summary of what it did.

### Out of scope

- The grant model itself, the "any path" right (first `[immediate]`, now
  `all_paths` on the client entry), automatic exports and the names under
  which servers and clients are saved:
  [ADR-0002](ADR-0002-peer-identity-and-grants.md). This ADR keeps only
  what the onboarding design decided about them, as history.
- The config file and `[servers]` / `[clients]`:
  [ADR-0003](ADR-0003-zero-config-single-config-file.md).
- How a sync finds a daemon (DNS, DHT, relays):
  [ADR-0009](ADR-0009-discovery-relays-and-isolated-networks.md).
- The command grammar and the operand syntax `HOST:PATH`:
  [ADR-0021](ADR-0021-command-grammar-and-operands.md).
- The daemon refusing to run as root:
  [ADR-0022](ADR-0022-daemon-reload-and-no-root.md).
- The landing page, the book's structure and styles:
  [ADR-0026](ADR-0026-website-and-book.md); the version switcher and the
  book per channel: [ADR-0034](ADR-0034-docs-per-release-channel.md).
- Releases, `install.sh` and release signatures:
  [ADR-0027](ADR-0027-release-flow-and-branches.md) and
  [ADR-0031](ADR-0031-release-gate-and-verifiable-files.md).
- The man pages the install carries: [ADR-0032](ADR-0032-man-pages.md).
- Managing a paired server afterwards with `irsync remote`:
  [ADR-0037](ADR-0037-admin-service.md).
- The Windows port, where `pair` is refused for now:
  [ADR-0010](ADR-0010-windows-port-and-platform-crate.md).
- Transparent, mosh-style daemon spawn over ssh. The decision records
  listed it as out of scope for version one, "planned for a later
  version". R44 took a different road: the daemon is installed and stays.

Non-goals named in the designs and still true: our own ssh implementation;
backward compatibility of config files and protocol (no users yet);
editing shell startup files; editing a user's own systemd or launchd
files; signing was a non-goal of the install designs and came through
[#89](https://github.com/irsync-dev/irsync/issues/89) instead.

## Options considered

The designs recorded options for four of the five decisions. Costs to
build and to reverse were not recorded at the time.

### 1. How a first sync reaches a new server (2026-11-10)

Not recorded at the time as a list of options. The design started from
the experience wanted (rsync's) and from rules the user set. Three things
it did rule out, with reasons:

- **A server spawned per run, as rsync does.** Later runs must work
  without ssh, so the daemon stays (R44).
- **An ssh implementation inside irsync.** Lost to the system `ssh`, which
  already honours the user's config, agents and jump hosts.
- **Persistent services** (a systemd unit, a launchd agent, cron). A
  non-goal on 2026-11-10: irsync started the daemon in the background and
  printed a how-to for a user service. Reversed on 2026-11-24, see below.

One more was weighed in the first-use design: **let the ssh setup accept
an irsync found on the server's `PATH`**. Left for later; release binaries
were named as the real fix.

### 2. Installing on a server with another OS or CPU (2026-11-14)

- **Option 1: the client's `curl` and `tar`, with a SHA-256 check.**
  Chosen by the user.
  - **Good:** no new dependencies; matches how irsync already uses the
    system `ssh`.
  - **Bad:** the checksum catches a damaged download only. Protection
    against tampering is HTTPS to GitHub, the same trust the client's own
    binary came with.
- **Option 2: download and unpack inside irsync.**
  - **Good:** no reliance on client tools.
  - **Bad:** adds xz and tar libraries to every build for a rarely used
    path. Same trust as option 1.
- **Option 3: option 1 plus a signature against a key built into irsync.**
  - **Good:** protects against a swapped release file.
  - **Bad:** needs a release key and a release workflow step. Deferred on
    2026-11-14 because it should cover `install.sh` too. Done on
    2026-11-19, see "What the code does today".

Decided earlier and confirmed here: the client downloads, not the server.
The check then happens on the trusted machine, and the server needs no
internet access. Running `install.sh` on the server was an anti-goal: at
that time it installed things the user had not agreed to.

### 3. Making the ssh install match install.sh (2026-11-17)

- **Option A: run the release installer on the server, fed a local
  tarball.** The client downloads the tarball and the installer and copies
  both over.
  - **Good:** identical result.
  - **Bad:** the server needs `tar` with xz and `sha256sum`, so Alpine and
    BusyBox servers fail; development builds need a second install path
    anyway.
- **Option B: no installer; irsync places the files itself**, and writes
  the `PATH` advice in Rust.
  - **Good:** the server needs only `sh`.
  - **Bad:** two install routines again. That drift was the bug.
- **Option C: give the installer an "install from this unpacked
  directory" mode.** Picked.
  - **Good:** one script does the placing, the write checks and the `PATH`
    advice for both installs; the server needs only `sh` and plain `tar`;
    development builds use the same path.
  - **Bad:** a second installer mode to test.

### 4. Where the ssh setup lives (2026-11-24)

- **Option A: a new top-level command, `irsync pair HOST`.** Chosen.
  - **Good:** easy to find in `--help`; sits next to `daemon`, `export`
    and `grant`; keeps all ssh code out of a sync.
- **Option B: `irsync host pair HOST`.**
  - **Good:** fewer top-level commands.
  - **Bad:** the setup does much more than save a name (install, grant,
    daemon start), so `host` hides it.
- **Option C: keep the setup in a sync behind a flag (`--setup`).**
  - **Good:** smallest change.
  - **Bad:** setup and data stay on one command line, which is the
    confusion.

The name `pair` won over `connect` (suggests a lasting connection),
`setup` and `install` (both say too little about the trust step and read
oddly for a restart) and `associate` (same meaning, longer).

### 5. The first-use story on the site (2026-11-10)

Not recorded at the time, beyond this: a mockup of the home page was
agreed in the brainstorm in its "tabs version" (two tabs, "With ssh" and
"Without ssh", in pure CSS). What the other versions were is not
recorded.

### Comparison

| Requirement | Spawn per run | Setup inside a sync (2026-11-10) | `irsync pair` (2026-11-24) |
| ----------- | ------------- | -------------------------------- | -------------------------- |
| Later runs need no ssh | no | yes, except a silent restart over ssh | yes, always |
| No ids copied by hand | yes | yes | yes |
| Clear that data is not on ssh | no | no: setup and data share a command | yes: one command owns ssh |
| Daemon survives a reboot | not applicable | no, how-to printed | yes, user service where there is one |

## Decision

We will use ssh in exactly one command, `irsync pair HOST`, which installs
a lasting daemon on the server and saves it on the client; syncs go over
iroh and never run ssh. The parts were decided in five steps.

### 1. Ad-hoc mode over ssh installs a daemon that stays (2026-11-10)

This was R44 in `IRSYNC_DECISIONS.md`. The first form put the setup inside
the first sync: `irsync -av ~/Photos/ myserver:/srv/photos` to a host with
no saved identity went through ssh once, then synced over iroh.

Decided then:

- **Telling a saved name from an ssh host.** A saved alias or a literal
  `EndpointId` is dialled directly. Anything else is an ssh destination
  (the user's rule: ssh is used whenever no identity is configured for
  the other host).
- **The first run**, all as the ssh user: find or install irsync; grant
  the client; start the daemon in the background, detached from the ssh
  session; read the daemon's `EndpointId`; save the alias with that id on
  the client; report; sync.
- **irsync keeps its own copy on the server**, then at
  `~/.local/share/irsync/bin/irsync`, and always uses it, never an irsync
  the user installed elsewhere (the user's decision). Any other irsync on
  the server is left untouched. irsync only stops or restarts a daemon it
  started itself from its own copy.
- **Same OS and CPU only**, for now: the client copies its own running
  binary. With another OS or CPU and no irsync there, stop with a clear
  message and change nothing.
- **Remember the server, with its ssh destination**, so a later run knows
  where to log in.
- **Later runs** dial the saved id. If the daemon did not answer, the run
  fell back to ssh, reran the whole setup (which restarts the daemon) and
  retried. If the daemon's id had changed, for example on a rebuilt
  server, the alias was updated and the run said so. The fallback fired
  only on "no answer". A daemon that answers and refuses the client stops
  the run with a clear error (builder-check call).
- **Immediate transfers.** `myserver:PATH` reaches any path the ssh user
  can, like rsync: relative paths under the home, absolute paths as
  typed. A new grant kind allows a key any path the daemon's user can
  access. Such transfers keep resume, the index and cleanup by *being*
  exports (the user's decision): the daemon adds an export for the path,
  granted to that client only, and reuses it for that path and below. The
  daemon adds it, not the client over ssh, so a later run to a new path
  still needs no ssh (designer's call). A daemon setting rejects
  immediate mode; then the grant is ignored and the error points to
  exports. When a first run met that setting it still saved the alias,
  said immediate mode was off, and tried the sync (builder-check call).
  [ADR-0002](ADR-0002-peer-identity-and-grants.md) holds this model and
  its later names.
- **Such daemons publish to the DHT by default**, since syncs must find
  them without ssh. A flag turns that off.
- **Flags on the sync, at that time:** `--ssh` to rerun the setup,
  `--rsh` and `IRSYNC_RSH` for another ssh command, `--no-remote-dht`.
- **A later item** was written down for when releases exist: for a server
  with another OS or CPU, the client downloads the matching binary for
  exactly its own release tag (or `latest` for a development build),
  verifies it and copies it over. A checksum file served next to the
  binary only guards against corruption; a signature against a key built
  into irsync, for example minisign, also guards against a tampered
  download. A development client paired with a `latest` server may not
  speak the same protocol, and the error must say so plainly.

Left to the builder then: the exact ssh commands and how the binary is
copied; the install place and how to find an existing irsync under ssh's
minimal `PATH`; how the daemon is started and where its log goes; how the
grant and the reject setting are spelled; how automatic exports are named,
nested and cleaned up; how irsync tells its own daemon from the user's;
how long to wait before "daemon not running"; how `user@myserver` becomes
an alias name; the summary wording; whether the client identity is made
silently; the book and README updates.

### 2. The first-use pass: site, book and three CLI hints (2026-11-10)

Written for one reader: an rsync user who follows a link, knows `-av`,
trailing slashes and ssh, and decides within a minute or two whether
irsync is worth trying. Designing for that reader covers people sent to
the site directly.

Decided then:

- **Home page**, top to bottom: an alpha notice above the headline in the
  site's warning colours (the command line and the protocol may change
  before the beta; keep another copy of anything you sync); a headline and
  intro for the rsync reader that say early that the flags and the
  trailing-slash rule are rsync's, and keep the two claims (through NATs
  and firewalls without port forwarding; a transfer outlives the
  connection); one line on what you need; the buttons "Install irsync" and
  "Your first sync"; two tabs, "With ssh" (selected by default) and
  "Without ssh", each with a terminal example in which every id
  placeholder has a visible source and each command is marked `client$`
  or `server$`; the live progress block below, shared by both tabs; then
  the cards and book map as before; an install section that says irsync
  builds from source with `cargo`, names rustup, and says that release
  binaries come with the beta.
- **Tabs in pure CSS**, usable by keyboard, with a focus ring. Adding
  JavaScript to the site was an anti-goal. No web fonts, no new runtime
  dependencies. Example names: client `myclient`, server `myserver`.
- **README and book introduction:** the same alpha notice and install
  wording.
- **Tutorial** (`book/src/tutorial/first-sync.md`): part one is the ssh
  way as a complete short first success (one command and its output; run
  again and nothing is sent; interrupt and resume; pull back). Part two is
  "Set the server up by hand", and says plainly that the id to copy is
  the *daemon's*, and that the server's own `irsync id show` is the wrong
  one. The ssh extras move out of the tutorial into a how-to page.
- **A troubleshooting page**, each entry with the message, the cause and
  the fix. Only failures whose messages exist in the code, quoted exactly.
- **Three small CLI changes**, no new features:
  - `irsync id show` labels its output `client:` or `daemon:`, one style
    for all three forms (designer's call). On a machine that also has a
    daemon identity, the default form adds a note that clients need the
    daemon's id and how to print it.
  - A hand-added host that does not answer gets a hint: the id must be
    the server's daemon id; run `irsync id show --daemon` there and
    compare. Hosts set up over ssh did not get it then, since they were
    re-checked over ssh.
  - The "different OS or CPU" message stops saying "install irsync on
    {dest} by hand". That led nowhere: the setup only accepts its own
    copy of exactly the client's build, so a `cargo install` on the
    server changed nothing. It now says to install on both machines and
    set the server up by hand, with a pointer to the tutorial.

Non-goals then: release binaries or an install script (install stayed
`cargo install` until the beta); a redesign of the site's look, tokens or
build; rewriting reference pages beyond what the changes touch.

### 3. A release build installs on another OS or CPU (amendment of 2026-11-14)

The first amendment of R44, following the "later item" above.

- A release build (alpha, beta or full) that finds another OS or CPU on
  the server downloads the release binary for its own tag,
  `v<CARGO_PKG_VERSION>`, on the client with `curl` (https only, fail on
  HTTP errors) or `wget`, into a fresh temporary directory; hashes the
  tarball in-process with SHA-256 and compares with its line in
  `sha256.sum`; unpacks it with `tar`; and copies the binary over.
  `install.sh` never runs on the server.
- Release targets by server platform:

  | Server        | Target                       |
  |---------------|------------------------------|
  | linux x86_64  | `x86_64-unknown-linux-musl`  |
  | linux aarch64 | `aarch64-unknown-linux-musl` |
  | macos aarch64 | `aarch64-apple-darwin`       |

  Anything else (macOS x86_64, an unknown OS or CPU) stops with the "set
  the server up by hand" message, naming the platform.
- **A development build still needs the same OS and CPU** (the user's
  decision). A build that is dirty or whose commit is unknown stops
  before any download.
- **Version check on the server, on both paths.** The server runs the new
  binary with `--version` and replaces the old one only if it reports the
  client's exact build. Otherwise the temporary file is removed and
  nothing is replaced. This also covers a same-platform copy that does
  not run on the server (an older glibc, say), which until then was an
  open item.
- **Signatures stayed open**, marked critical in `TODO.md`: release files
  were checked by SHA-256 over HTTPS only.

Designer's calls: no download cache (the download runs only when the
server's version differs); SHA-256 in-process, because `sha256sum` and
`shasum` differ between Linux and macOS; a same-platform copy that does
not run does not fall back to the release binary ("it could later").
Non-goals: installing `fileset`, a cache, downloading on the server,
updating a reachable older daemon without ssh.

### 4. The ssh install gives the same result as install.sh (amendment of 2026-11-17)

The second amendment of R44, for [#28](https://github.com/irsync-dev/irsync/issues/28), merged in [#71](https://github.com/irsync-dev/irsync/pull/71). It reverses
two points of the earlier steps: the private copy in
`~/.local/share/irsync/bin` and the "one binary only" rule of 2026-11-14.

- **One script does both installs.** `irsync-installer.sh` gets a mode
  `--from DIR` that installs from an unpacked directory in the tarball's
  layout: no download, no checksum, no `tar`, no platform check; the
  caller vouches for the files. `irsync` is required; `fileset` and the
  man pages are installed when present, and the script says what it
  skipped. `--from` cannot be combined with `--uninstall`.
- **The result:** `~/.local/bin/irsync`, `~/.local/bin/fileset` and the
  three man pages under `~/.local/share/man`, with the same `PATH` advice.
  Nothing goes to `~/.local/share/irsync/bin` any more.
- **The installer is built into irsync**, with its version filled in. The
  ssh install never downloads the script, so it always matches the
  client's build, and development builds have it too. The download mode
  of the built-in copy must not be able to install an unchecked tarball.
- **Print, never edit.** The issue assumed the old dist installer, which
  edited shell startup files. irsync's own installer had replaced it and
  deliberately does not. So "the same as `install.sh`" means: print the
  line to add.
- **A better `PATH` check, for both installs.** The installer also asks
  the login shell (`$SHELL`) whether it finds `irsync`, started as an
  interactive login shell, with stdin from `/dev/null` and stderr dropped
  (`$SHELL -l -i -c 'command -v irsync'`; nushell has its own form). It
  must be interactive, because the advice names `~/.zshrc` and
  `~/.bashrc`, which a plain `-l -c` shell does not read. `irsync` counts
  as found if either the probe or the installer's own `PATH` finds the
  copy just installed; advice is printed only when both miss (designer's
  call). Only the last line of the probe's output is read, and only as a
  path, so a noisy startup file does no harm.
- **What the client sends:** a directory in the tarball's layout, streamed
  with the installer in one ssh call as a plain, uncompressed tar.

  | This build | Server platform | Files come from |
  |---|---|---|
  | Release build | has a release tarball | the release tarball for this build's tag, downloaded and checked on the client. All five files. |
  | Any build | same OS and CPU, and no tarball applies (development build; FreeBSD) | this machine: the running `irsync`; `fileset` if it sits beside it; the man pages if present. |
  | Anything else | | fails with the earlier messages. |

  A release build now downloads the tarball even when the OS and CPU
  match: it is the only reliable source for `fileset` and the man pages.
  On this machine, man pages are looked for in `man/` beside the binary,
  then in `../share/man`; all three pages or none (designer's call).
- **Fallback, same OS and CPU only** (designer's call): when the download
  fails, or the server rejects the tarball's `irsync` as another build,
  the client says so in one line and installs this machine's own files.
  So every same-platform setup that worked before keeps working.
- **On the server, one ssh call:** unpack into a fresh work directory
  under the home (not `/tmp`, which hardened servers mount noexec); check
  that all bytes arrived; run the unpacked `irsync --version` and require
  the client's exact build, with three distinct failures (cut short,
  another version, does not run); run the installer with `--from`; remove
  the work directory on every exit. Nothing is installed or replaced
  before the version check passes.
- **`--no-install`** and a client config item (`ssh_install = false`) copy
  nothing: the setup uses the irsync already at `~/.local/bin/irsync` and
  fails, changing nothing, if it is missing or not the client's exact
  build. The flag had first been thought of when the install was going to
  edit startup files; with no editing left, this is its meaning.
- **The old directory.** A server set up earlier had its daemon running
  from `~/.local/share/irsync/bin`. Decided: if no service file
  (`~/.config/systemd/user/irsync.service` or
  `~/Library/LaunchAgents/org.irsync.daemon.plist`) pointed at the old
  binary, the setup treated that daemon as its own, restarted it from
  `~/.local/bin` and removed the old binary. If one did, the daemon was
  the service's: left alone, with a warning naming the file and the new
  path. Stopping it would fight systemd or launchd. Deleting a binary
  that a service file still starts was an anti-goal.

Bugs this closed: the "command not found" of [#28](https://github.com/irsync-dev/irsync/issues/28); the empty directory
left after a rejected install and the temporary file left after a failed
step of the old upload command (two `TODO.md` items).

Risks named in [#71](https://github.com/irsync-dev/irsync/pull/71): a daemon started by a service file that names the
old path stays on the old version; a service file under a name the setup
does not look for is not found; the login-shell check runs the real shell
once, so zsh may write its `.zcompdump`; the check is cut off after 5
seconds. The first risk ended on 2026-11-25, when [#296](https://github.com/irsync-dev/irsync/pull/296) removed the old
path. The second changed shape with [#282](https://github.com/irsync-dev/irsync/pull/282): `pair` now writes the
service file itself and still does not see one kept somewhere else.

### 5. Only irsync pair uses ssh (amendment of 2026-11-24)

The third amendment of R44, for [#277](https://github.com/irsync-dev/irsync/issues/277), merged in [#282](https://github.com/irsync-dev/irsync/pull/282). It reverses
the "setup inside the first sync" and the "fall back to ssh when the
daemon does not answer" of step 1, and the "no persistent services"
non-goal.

- **`irsync pair HOST`** does what the first sync did: install or update
  irsync on the server, grant this client, start the daemon, save the
  server. `HOST` is a saved name, an ssh destination, `user@host`, an IP
  address or `[ipv6]`. `pair` only pairs; it does not sync. It accepts
  `myserver` and `myserver:` alike.
- **`pair` makes the daemon a user service** where the server has systemd
  (Linux) or launchd (macOS), so it survives reboots and logouts. On Linux
  it writes the unit, enables and starts it, and turns on linger. Without
  linger a systemd user service stops when the ssh session ends, so linger
  counts as part of the service. On macOS it writes the LaunchAgent plist
  and loads it. A daemon that irsync started in the background earlier is
  stopped first, so the service can take the lock.
- **No service manager, or it fails** (no systemd, no user session bus,
  linger refused): start the daemon in the background as before, warn, and
  print the manual steps. `--no-service` asks for that, for people who run
  the daemon their own way.
- **A service file irsync did not write is never overwritten.** `pair`
  uses it if it starts `~/.local/bin/irsync daemon`, and otherwise warns
  and leaves it alone.
- **Running it again** for a saved server checks, updates and restarts,
  as `--ssh` did, and never adds back a grant the owner removed. After an
  update it restarts the service, so the new binary runs. It also covers
  a machine saved as a client only.
- **A sync to an unknown name stops** and names `irsync pair`. Finding a
  saved server by its `ssh` value stays: that needs no ssh.
- **A sync to a saved server whose daemon does not answer stops** where
  it used to switch to ssh. The message says how to check the daemon on
  the server and how to start it again with `irsync pair`. This applies
  before the first connection only; redialling after a drop in the middle
  of a transfer is unchanged
  ([ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md)).
- **Flags move from sync to `pair`:** `--rsh` (and `IRSYNC_RSH`),
  `--no-install` (and `ssh_install`), and `--no-remote-dht`, which became
  `--no-dht` on `pair` since there is only one remote side there. `--ssh`
  is removed. No deprecation period: irsync has no users yet.
- **`pair` ends with a line that says ssh is done**:
  `paired with myserver; syncs go over iroh, not ssh`, and says how the
  daemon runs.
- The hidden server-side command `irsync ssh-setup` stays.
- **Windows later.** Once the daemon works on Windows, `pair` should
  register a Windows service there. The service code leaves room for a
  third kind next to systemd and launchd.

Non-goals: changing what the setup does on the server, or how a sync
finds a daemon.

### What the code does today

Checked against the code and the book on 2026-12-10. The decision stands;
these details moved after the designs.

- **Where it lives.** The client side is in
  `crates/irsync-cli/src/ssh/`: `pair.rs` (which server a pairing is
  for), `onboard.rs`, `client.rs` (the ssh calls), `release.rs` (the
  download), `payload.rs` (the files sent), `installer.rs` (the built-in
  script), `service.rs` and `setup.rs` (the server side, `irsync
  ssh-setup`). The designs name `crates/irsync/src/ssh/` and `main.rs`;
  the code moved with the crate split
  ([ADR-0038](ADR-0038-one-job-per-crate.md)).
- **Flag names.** [#303](https://github.com/irsync-dev/irsync/pull/303) renamed `--no-install` to `--no-ssh-install`
  and `pair --no-dht` to `--server-no-dht` (a sync has its own `--no-dht`
  for lookups). The config key is `ssh_install` under `[defaults]`.
  `--server-no-dht` writes `dht = false` under `[daemon]` on the server;
  without it the server's setting is left alone.
- **Release signatures are checked.** Since [#98](https://github.com/irsync-dev/irsync/pull/98) (2026-11-19, part of
  [#89](https://github.com/irsync-dev/irsync/issues/89)) the client downloads `sha256.sum.minisig` and checks it
  against the release keys built into irsync, for exactly its own tag,
  before it trusts `sha256.sum` or downloads the tarball. A missing or
  wrong signature is a hard error. The "open and critical" point of the
  2026-11-14 amendment is closed for this path.
- **The old-directory move is gone.** [#296](https://github.com/irsync-dev/irsync/pull/296) (2026-11-25, round one of
  [#293](https://github.com/irsync-dev/irsync/issues/293)) removed it with all other backward-compatibility code, since
  irsync has no users to move. `~/.local/share/irsync/bin` is not looked
  at any more.
- **The work directory** on the server is `$HOME/.irsync-install.XXXXXX`.
- **`pair` ends with a connection check** ([#312](https://github.com/irsync-dev/irsync/issues/312), [#316](https://github.com/irsync-dev/irsync/pull/316)): it dials
  the new daemon over iroh as a sync would, for up to 30 seconds, and
  fails if it cannot be found; the server stays set up and saved. The
  bug behind it: a sync right after `pair` failed when only the DHT knew
  the new daemon, because a paired server gets no dial retries.
- **A paired server is dialled once**, for 15 seconds, unless
  `--dial-retries N` or `dial_retries` in the server's table or in
  `[defaults]` says otherwise (`crates/irsync-engine/src/config/dial.rs`).
  [#282](https://github.com/irsync-dev/irsync/pull/282) said that only the flag counts; the code now reads the config
  too.
- **`pair` can set up a client that may only sync** ([#286](https://github.com/irsync-dev/irsync/issues/286), [#383](https://github.com/irsync-dev/irsync/pull/383)):
  `--export NAME=rw|ro`, `--all-exports rw|ro` and `--admin[=BOOL]` set
  the client's rights to exactly what is asked. By default `pair` gives
  `all_paths = "rw"` and `admin = "rw"`.
- **Names.** "Immediate mode" is now the `all_paths` right on the client
  entry, and the daemon setting is `daemon.allow_all_paths` ([#284](https://github.com/irsync-dev/irsync/issues/284),
  [#290](https://github.com/irsync-dev/irsync/pull/290)). "Host aliases" are `[servers]` and `[clients]`; `irsync host
  add` is `irsync server add`. Which names `pair` saves for `user@host`
  and addresses came from [#33](https://github.com/irsync-dev/irsync/issues/33) ([#68](https://github.com/irsync-dev/irsync/pull/68), with follow-ups [#78](https://github.com/irsync-dev/irsync/pull/78), [#83](https://github.com/irsync-dev/irsync/pull/83) and
  [#87](https://github.com/irsync-dev/irsync/pull/87)) and is in `book/src/how-to/pair.md`.
- **The service.** irsync marks the files it writes with the comment
  `Written by irsync pair`. On macOS it loads the agent into `gui/UID`,
  else `user/UID`. The agent starts after a reboot only once someone logs
  in on the Mac; the design had asked for a start without a screen login,
  or else to count it as "service fails". The code and the book state the
  limit and keep the service. Which manager a platform has is asked from
  the platform crate ([#396](https://github.com/irsync-dev/irsync/issues/396), [#447](https://github.com/irsync-dev/irsync/pull/447)): systemd on Linux, launchd on
  macOS, none on FreeBSD and Windows, where the daemon starts in the
  background.
- **Windows.** `irsync pair` and `irsync ssh-setup` stop at once on
  Windows with `ssh onboarding is not available on Windows yet` ([#376](https://github.com/irsync-dev/irsync/pull/376);
  wording fixed in [#397](https://github.com/irsync-dev/irsync/issues/397), [#444](https://github.com/irsync-dev/irsync/pull/444)). `pair` cannot set up a Windows
  server either.
- **A failed setup after an install** says so: the error ends with a line
  that irsync was installed on the server before this, and that it stays
  ([#85](https://github.com/irsync-dev/irsync/pull/85)).
- **The site.** The tabs were built on 2026-11-10 and removed on
  2026-11-13, when the home page was cut down to one screen: one install
  command and one sync example, with the walkthroughs left to the book.
  The install command has been `install.sh` since the same day, not
  `cargo install`. The page now shows `irsync pair myserver` and the
  push, with a link to the setup by hand, and a pre-release notice that
  follows the release channel (Beta today). The site has JavaScript since
  the version switcher
  ([ADR-0034](ADR-0034-docs-per-release-channel.md)); the "no JavaScript"
  anti-goal of 2026-11-10 no longer holds.
- **The book.** The ssh how-to is `book/src/how-to/pair.md` ("Pair with a
  server over ssh"); the troubleshooting page is
  `book/src/how-to/troubleshooting.md`; the tutorial leads with "The quick
  way: over ssh" and then "Set the server up by hand".

## Consequences

### What gets better

- A first sync needs two commands on one machine, and no id is copied by
  hand.
- It is plain where ssh is used. A sync that cannot reach a daemon says
  what to do; it never logs in anywhere on its own.
- The daemon survives reboots and logouts where there is a user service
  manager.
- A paired server looks like one set up with `install.sh`: `irsync`,
  `fileset` and the man pages on the usual paths, with `PATH` advice that
  is right for the login shell.
- One installer script places files for both installs, so they cannot
  drift apart.
- The server never needs internet access, and never runs a binary that
  is not the client's exact build.

### What gets worse, or harder

- A sync no longer heals a stopped daemon. The user runs `irsync pair`
  again.
- `pair` replaces an irsync the user installed with `install.sh` in
  `~/.local/bin` when its version differs. The first design's promise to
  leave any other irsync untouched ended with the move to that path.
- The installer has two modes to test, and the built-in copy of the
  script must be kept equal to `packaging/installer/irsync-installer.sh.in`
  (a test does).
- A release client needs `curl` or `wget` and a `tar` that reads `.xz`.
- By default `pair` gives the client full power on the server
  (`all_paths` and `admin`). That suits one's own laptop and must be
  narrowed by flag for anything else.

### Risks

- **A paired daemon publishes to the public DHT by default.** Needed so
  syncs find it without ssh; `--server-no-dht` turns it off.
- **A login shell with a slow or noisy startup file** during the `PATH`
  probe. Only the last line is read, as a path, and the probe is cut off
  after 5 seconds.
- **A daemon the setup does not recognise as its own** is reported as
  foreign and left alone, so `pair` may not be able to update it.
- **A clean build ahead of its release** (a committed branch, `cargo
  install --git`) counts as a release build, so every pairing tries a
  download first. On the same OS and CPU it falls back to this machine's
  files; on another it stops.

### Open points

- Updating a reachable older daemon without ssh. Open since 2026-11-10;
  only `irsync pair` updates a server (`TODO.md`).
- A same-platform copy that does not run on the server (older glibc, a
  NixOS build) could fall back to the release binary, which is static on
  Linux (`TODO.md`).
- `pair` makes three ssh connections (probe, install, setup), so password
  users get three prompts (`TODO.md`).
- The download has no timeout or retry, and other minors of the download
  step, are listed in `TODO.md` under the cross-platform install.
- `install.sh` on a machine with neither irsync nor `minisign` cannot
  check the installer's signature and only warns (`TODO.md`). `pair`
  always checks.
- `pair` sends the man pages but not their HTML copies: [#557](https://github.com/irsync-dev/irsync/issues/557).
- Where the daemon log goes and how it is kept from growing: [#283](https://github.com/irsync-dev/irsync/issues/283).
- One book section on running and debugging the daemon under systemd and
  launchd: [#356](https://github.com/irsync-dev/irsync/issues/356). A README that stands on its own, with tidy install
  sections: [#355](https://github.com/irsync-dev/irsync/issues/355).
- A Windows service, and `pair` on or to Windows: parked until the daemon
  port allows it
  ([ADR-0010](ADR-0010-windows-port-and-platform-crate.md)).
- A launchd agent that starts without a screen login.
- Transparent, mosh-style daemon spawn over ssh: listed for a later
  version, not planned in detail.

## Impact

- **Users:** the command `irsync pair HOST` with `--rsh` (`IRSYNC_RSH`),
  `--no-ssh-install`, `--server-no-dht`, `--no-service`, `--export`,
  `--all-exports`, `--admin` and the connection flags of a sync. The
  config key `ssh_install`. A sync to an unknown name, or to a paired
  server that does not answer, stops with a message that names `irsync
  pair`. `--ssh`, and `--rsh`, `--no-install` and `--no-remote-dht` on a
  sync, are gone. `irsync id show` labels what it prints.
- **Wire protocol:** none.
- **Stored state:** on the client, a `[servers.NAME]` entry with the
  daemon's `endpoint_id` and the `ssh` value. On the server, the daemon
  identity, a `[clients.NAME]` entry with its rights, the files under
  `~/.local/bin` and `~/.local/share/man`, and the service file
  (`~/.config/systemd/user/irsync.service` or
  `~/Library/LaunchAgents/org.irsync.daemon.plist`). No migration from
  the old install place.
- **Security:** the setup runs as the ssh user, never as root. The remote
  command is fixed text built by irsync plus an `EndpointId` and a
  hex-encoded name; it carries no user input. The server runs only the
  client's exact build. A downloaded release is checked by signature and
  SHA-256 on the client; only its five known files are sent, and a
  symlink among them is an error. `pair` never adds back a right the
  server's owner removed from a client the server still knows; a key it does
  not know is granted as on a first pairing
  ([#866](https://github.com/irsync-dev/irsync/issues/866), [ADR-0002](ADR-0002-peer-identity-and-grants.md)).
- **Platforms:** `pair` can install release files on Linux x86_64 and
  aarch64 and on macOS aarch64. A release also carries Windows zips,
  which `pair` does not use. FreeBSD and development builds install on the same OS
  and CPU only. User services: systemd on Linux, launchd on macOS, none
  elsewhere. Not on Windows.
- **Dependencies:** none for the install itself (system `ssh`, `curl` or
  `wget`, `tar`; `sha2` was already in the tree). The signature check
  added `minisign-verify`
  ([ADR-0031](ADR-0031-release-gate-and-verifiable-files.md)).
- **Performance:** none. A paired server is dialled once for 15 seconds
  before a sync gives up.
- **Documentation:** `book/src/tutorial/first-sync.md`,
  `book/src/how-to/pair.md`, `book/src/how-to/troubleshooting.md`,
  `book/src/how-to/run-the-daemon.md`, `book/src/introduction.md`,
  `book/src/reference/limitations.md`, the man page sources, `README.md`
  and `site/index.html`.

## Implementation

Done, in five rounds:

1. 2026-11-10: ssh onboarding inside the first sync, with the daemon lock,
   `ssh-setup` and the saved alias. Plain commits.
2. 2026-11-10: the first-use pass: labelled `id show`, the daemon-id hint,
   the tabs, the alpha notice, the tutorial and the troubleshooting page.
   Plain commits.
3. 2026-11-14: the release download for another OS or CPU and the version
   check on the server. Plain commits.
4. 2026-11-17 and 2026-11-18: the installer's `--from` mode and the
   install into `~/.local/bin`, [#71](https://github.com/irsync-dev/irsync/pull/71); the better `PATH` advice had
   started in [#63](https://github.com/irsync-dev/irsync/pull/63).
5. 2026-11-24: `irsync pair` and the user service, [#282](https://github.com/irsync-dev/irsync/pull/282).

Follow-ups are named under "What the code does today". No migration: the
project has no users yet.

### How we know it works

- `crates/irsync/tests/onboard_e2e.rs`, `ssh_client.rs` and
  `ssh_provision.rs` run the pairing through a fake ssh, with no network.
  `ssh_release.rs` runs the download against a fake release in a local
  directory.
  A test-only override (`IRSYNC_TEST_RELEASE_URL`, behind the
  `test-hooks` feature) points the download at local files, and
  `IRSYNC_TEST_RELEASE_KEYS` replaces the key list; neither can turn a
  check off.
- `packaging/tests/test_installer.py` tests the installer's `--from` mode
  and the login-shell probe.
- Unit tests beside the code in `crates/irsync-cli/src/ssh/` cover the
  service files, the built-in installer (no placeholder left; the
  download mode can never pass its checksum) and the pairing target.
- `site/tools/check.py` checks the site's links and that the flags it
  names exist in the built `irsync`.
- Flaky tests found and fixed on the way: ports shared between test
  processes ([#466](https://github.com/irsync-dev/irsync/issues/466), [#543](https://github.com/irsync-dev/irsync/pull/543)) and a too-short check limit under load
  ([#460](https://github.com/irsync-dev/irsync/issues/460), [#545](https://github.com/irsync-dev/irsync/pull/545)). Slow tests were sped up too: [#88](https://github.com/irsync-dev/irsync/pull/88) shortened long dial timeouts that cost minutes of test time.
  [#84](https://github.com/irsync-dev/irsync/pull/84) repaired a probe test that stopped compiling once [#71](https://github.com/irsync-dev/irsync/pull/71) and
  [#83](https://github.com/irsync-dev/irsync/pull/83) were both merged.
- [#71](https://github.com/irsync-dev/irsync/pull/71) noted what had not been tried on real systems at the time,
  among them Alpine and BusyBox servers.

### When to revisit

- When the daemon runs as a Windows service: add the third service kind
  and let `pair` work on and to Windows.
- When a daemon can be updated over iroh by a client with `admin`
  ([ADR-0037](ADR-0037-admin-service.md)): the "only `pair` updates" rule
  could go.
- When release files exist for more platforms (FreeBSD, macOS x86_64):
  extend the target table.
- If three password prompts, or a Mac that needs a login after reboot,
  turn out to hurt first use.

## References

- [#28](https://github.com/irsync-dev/irsync/issues/28): the feedback that the ssh install and `install.sh` differed.
- [#277](https://github.com/irsync-dev/irsync/issues/277) and [#282](https://github.com/irsync-dev/irsync/pull/282): moving the ssh setup into `irsync pair`.
- [#312](https://github.com/irsync-dev/irsync/issues/312), [#286](https://github.com/irsync-dev/irsync/issues/286): the connection check and the limited client.
- [#89](https://github.com/irsync-dev/irsync/issues/89), [#98](https://github.com/irsync-dev/irsync/pull/98): release signatures in the pairing download.
- `book/src/how-to/pair.md`: the options of `pair` and what it installs.
- `book/src/tutorial/first-sync.md`: the first-use walk, both ways.
- `book/src/how-to/troubleshooting.md`: each message, its cause and fix.
- `docs/PRODUCT.md` and `docs/DESIGN.md`: who the site is for and how it
  looks today.
- [ADR-0002](ADR-0002-peer-identity-and-grants.md),
  [ADR-0026](ADR-0026-website-and-book.md),
  [ADR-0027](ADR-0027-release-flow-and-branches.md),
  [ADR-0031](ADR-0031-release-gate-and-verifiable-files.md): the
  neighbouring decisions.

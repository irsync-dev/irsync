# ADR-0046: Let `irsync setup` own installing and upgrading a machine

- **Status:** Proposed
- **Date:** 2026-12-14
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `area:packaging`, `area:client`, `area:daemon`, `area:security`
- **Issues:** [#751](https://github.com/irsync-dev/irsync/issues/751), [#283](https://github.com/irsync-dev/irsync/issues/283), [#756](https://github.com/irsync-dev/irsync/issues/756), [#801](https://github.com/irsync-dev/irsync/issues/801), [#1175](https://github.com/irsync-dev/irsync/issues/1175)
- **Pull requests:** [#764](https://github.com/irsync-dev/irsync/pull/764), [#787](https://github.com/irsync-dev/irsync/pull/787), [#1172](https://github.com/irsync-dev/irsync/pull/1172), [#1179](https://github.com/irsync-dev/irsync/pull/1179)
- **Supersedes:** in [ADR-0011](ADR-0011-pairing-and-first-use-over-ssh.md), the parts of decisions 4 and 5 that make `pair` require the client's exact build on the server and set the daemon's service up inside `irsync ssh-setup`; in [ADR-0002](ADR-0002-peer-identity-and-grants.md), decision 4 (the client's key looked up like an ssh key, ending with a generated key); every "generated when missing" for the daemon's key

## Summary

A new command, `irsync setup`, sets a machine up and keeps it set up: it
asks whether the machine is a client, a daemon or both, makes the keys for
the roles chosen, and installs, updates and restarts the daemon's systemd
or launchd service. The installers stay as small as they are and run it
once the files are in place. No key is ever made without being asked for,
and the client no longer borrows `~/.ssh/id_ed25519`. `irsync pair`
becomes a user of all this: it pairs with any irsync on the server that
this client can talk to, installs one when there is none, and when the two
cannot talk offers to upgrade whichever side is older.

## Context

How a machine gets irsync and how it is set up live in two places today.

- **The installers** (`site/install.sh`, `site/install.ps1`, both built
  from `packaging/installer/`) download a release, check its signature,
  put `irsync`, `fileset` and the man pages under `~/.local`, and help
  with `PATH`. They set up no service and make no key.
- **`irsync pair HOST`** ([ADR-0011](ADR-0011-pairing-and-first-use-over-ssh.md))
  probes the server over ssh. Unless the server already has the client's
  exact build at `~/.local/bin/irsync`, it downloads the release for the
  server's platform on the client, or takes the client's own files, sends
  them with the built-in installer, and installs them. Then it runs the
  hidden `irsync ssh-setup` on the server
  (`crates/irsync-cli/src/ssh/setup.rs`). That one command makes the
  daemon's key, grants the client, writes and starts the systemd user
  service or launchd agent (`crates/irsync-cli/src/ssh/service.rs`), or
  falls back to a background daemon, and reports the daemon's address.

So a server set up with `install.sh` by hand has no service, and the only
way to get one, or to upgrade it with its service restarted, is to run
`pair` from a client. Decisions that are about the machine, such as where
the daemon's log goes and how it is kept small
([#283](https://github.com/irsync-dev/irsync/issues/283)), have no home
outside `pair`.

Keys are made silently in four places:

- the client's key on first use (`load_client_identity` in
  `crates/irsync-engine/src/identity.rs`), after it has looked for
  `~/.ssh/id_ed25519`;
- the daemon's key when the daemon starts
  (`load_or_generate_identity` in `crates/irsync-daemon/src/daemon.rs`);
- the daemon's key in `ssh-setup`;
- any command that loads a key through `identity_of` in
  `crates/irsync-cli/src/program.rs`.

All four go through `load_or_generate`. A key nobody asked for is a
surprise: it decides what every grant names, and a typo in a path makes a
second identity instead of an error.

`pair` also asks too much of the server. It accepts only the client's
exact build (`build_id` in `crates/irsync-cli/src/ssh/client.rs`), so
every client upgrade upgrades every server it pairs with again. What the
two sides really need to share is narrower: the daemon accepts a client
whose protocol number (`PROTOCOL_VERSION` in `crates/irsync-proto`, 12
today) equals its own (`crates/irsync-daemon/src/daemon.rs`), and `pair`
needs the server's irsync to understand the commands it runs there.

### Requirements

- One command sets up a machine as a client, a daemon or both, from the
  installer or by hand, and asks only what flags have not decided.
- Running it again, for example after an upgrade, keeps the roles the
  machine has and restarts the daemon on the new binary.
- A key exists only because `irsync setup` or `irsync id add` made it.
- `pair` changes a server only as far as it must to pair, and never
  downgrades one.
- The installers stay plain `/bin/sh` and PowerShell scripts that only
  download, check and place files ([ADR-0011](ADR-0011-pairing-and-first-use-over-ssh.md)
  decision 4, AGENTS.md "Scripts").

### Out of scope

- A daemon on Windows. `irsync setup --daemon=yes` says there is none
  yet ([#369](https://github.com/irsync-dev/irsync/issues/369)).
- Packages (Homebrew, apt, dnf, winget). They can run `irsync setup` in
  their own post-install step later.
- A system-wide daemon run as another user.
- Importing an ssh key as the irsync key. `irsync id set client KEYFILE`
  already copies a key into place for anyone who wants that.

## Options considered

### Where the setup logic lives

#### Option A: in the installer scripts

The installers ask the questions, write the systemd unit or launchd plist,
and make the keys. It means writing the service code twice more, in
`/bin/sh` and in PowerShell, next to the Rust that `pair` needs anyway,
and testing it on every platform. Rejected.

#### Option B: in `irsync setup`, run by the installers (chosen)

The installers stay as they are and run the installed `irsync setup` at
the end. The service code already exists in Rust and moves out of
`ssh-setup`. A server set up by hand, by a package, or by `pair` ends up
the same.

### What `pair` accepts on the server

#### Option C: the client's exact build only (today)

Simple and safe, but every client upgrade forces a server upgrade. Rejected.

#### Option D: any irsync that can talk to this client, offer to upgrade an older one (chosen)

The server's owner keeps control of its version; `pair` still helps bring
an old one up to date. It needs a version check that a machine can read.
An upgrade is offered only when the two cannot talk: a server that works
with this client is left at its version.

#### Option E: any version, never upgrade

Leaves the user with no help when the server is too old to talk to.
Rejected.

### A server newer than the client

#### Option F: stop, and say to upgrade the client

Nothing on the server changes, but the user has to find and install the
right version by hand. Rejected.

#### Option G: upgrade the client first, then carry on

`pair` would go on running from a binary it has just replaced. Rejected.

#### Option G2: offer to upgrade the client to the server's version, then stop (chosen)

The client runs the installer of the server's release, with its signature
checked as for any download, and `pair` stops and says to run it again.
Nothing on the server changes, and the next `pair` is the new build.

#### Option H: install the client's older version on the server

A downgrade of a working server that may serve other clients. Rejected.

## Decision

### 1. Keys are made only on purpose

- `load_or_generate` goes. The client, the daemon and every command only
  load a key. When it is missing they stop with a message that names the
  path and the command to make it: `irsync setup`, or
  `irsync id add client` / `irsync id add daemon`.
- The client's key is `--identity`, else `identity` in the config, else
  irsync's own key file. `~/.ssh/id_ed25519` is never read. A path the
  user named is still the whole answer, and it is no longer created when
  empty.
- `irsync id list` and `irsync show` report a missing key as missing and
  make none.
- No migration. irsync has no stable release yet. The release notes say,
  under "Upgrading", that a client which used its ssh key runs
  `irsync setup` and pairs again, or copies the key in with
  `irsync id set client ~/.ssh/id_ed25519`.

### 2. `irsync setup` sets a machine up

`irsync setup [--client=yes|no] [--daemon=yes|no] [--yes] [--no-service]`

- **Questions.** "Use this machine as a client?" (default yes) and "Run a
  daemon on this machine, so others can sync with it?" (no default: the
  user answers). A flag answers its question. `--yes` takes the defaults
  for what is left, and a daemon question without a flag is then "no".
  Answers are read from the terminal; with none (ssh without a tty, CI),
  setup behaves as with `--yes` and says what it chose. Under
  `curl … | sh` stdin is the script, so the installer hands setup the
  terminal (`/dev/tty`) when there is one, and it asks there (decision 3).
- **The client role** makes the client key if there is none.
- **The daemon role:**
  - makes the daemon key if there is none;
  - writes or updates the systemd user unit or the launchd agent, turns
    on linger on Linux, and starts the service, as `ssh-setup` does
    today ([ADR-0011](ADR-0011-pairing-and-first-use-over-ssh.md)
    decision 5), with the same rules: a service file irsync did not
    write is never overwritten, and with no service manager, or with
    `--no-service`, the daemon is started in the background and setup
    says it will not survive a reboot;
  - on a CPU without AES instructions, sets `ciphers = "chacha20"` in
    `[daemon]` when the file has no `ciphers` yet
    ([ADR-0035](ADR-0035-cryptography-and-key-exchange.md) decision 6);
  - decides where the daemon's log goes and how it is kept small. That is
    [#283](https://github.com/irsync-dev/irsync/issues/283), reopened as
    part of this work: `setup` is now the one place that knows how the
    daemon runs.
- **Running it again** finds the roles already there (a key, and for the
  daemon its service file or running daemon) and keeps them without
  asking. A flag can still add a role or take one away. `--daemon=no` on
  a machine with a daemon stops and removes the service irsync wrote and
  leaves the keys alone.
- **After an upgrade** it restarts the daemon if the running one is
  another build, so the new binary runs.
- **On Windows**, for now, `--daemon=yes` stops with a message that there
  is no daemon on Windows yet; the client role works.
- It prints one line per thing it did, and a last line on how the daemon
  runs and where its log is, in the style of `pair`'s summary today.

### 3. The installers run `irsync setup`

- `install.sh`, `install.ps1` and their template keep doing what they do,
  then run the newly placed `irsync setup`, passing `--client`,
  `--daemon`, `--yes` and `--no-service` through. The shell installer
  gives setup `/dev/tty` as its stdin when it can open it, so
  `curl … | sh` asks on the terminal, and `/dev/null` otherwise. What
  setup prints goes to stderr, with the rest of the installer's output. A
  failed setup fails the install and leaves the files in place.
- The PowerShell installer takes `-Client yes|no` and `-Yes`: on Windows
  there is only the client role so far.
- `--from DIR`, the mode `pair` uses, runs it the same way, with the flags
  `pair` gives: `--client=no --daemon=yes --yes`, and `--no-service`
  when it has it (decision 4).
- `--uninstall` first runs `irsync setup --client=no --daemon=no`, so no
  service is left pointing at a removed binary and no key is made on a
  machine that has none. A failure there only warns. On Windows, with no
  daemon, `-Uninstall` runs no setup.

### 4. `pair` uses what is on the server

`pair HOST` keeps its ssh login, its flags and its summary. What changes is
what it does on the server:

1. **Ask what is there.** The probe asks the server's irsync for its
   version, the protocol versions it speaks and the versions of the
   commands `pair` runs there (the setup interface), each a list, so a
   build can speak more than one. An irsync too old to answer counts as
   older. The two can talk when both lists share a version with this
   client's.
2. **They can talk:** pair with it, whatever its version. No upgrade is
   offered.
3. **They cannot talk, and every version the server speaks is older than
   every one this client speaks:** offer to upgrade the server. Declining
   stops, and nothing on the server changes.
4. **They cannot talk, and the server's versions are all newer:** offer
   to upgrade this client to the server's version, with the installer of
   that release (Option G2), then stop and say to run `pair` again.
   Declining stops. Nothing on the server changes either way.
5. **They cannot talk, and the lists interleave** (neither side is
   simply older): stop, naming both lists. No offer.
6. **Nothing installed, or upgrading:**
   - first, install on the server directly: run the built-in installer
     there in its download mode, for this client's release tag, so the
     server fetches and checks the release itself;
   - if that fails (no `curl` or `wget` there, no internet, a
     development build with no release), download the release here, or
     take this machine's own files on the same OS and CPU, upload them and
     install with `--from`, as today.

   Either way the installer runs `irsync setup --client=no --daemon=yes
   --yes`, and `--no-service` when `pair` was given it.
7. **A server with irsync but no daemon role:** offer to run
   `irsync setup --daemon=yes` there, without installing. A daemon that
   was started in the background and has since stopped counts as no role.
8. **Grant and report.** `ssh-setup` shrinks to `pair`'s own part: grant
   this client, apply `--server-no-dht`, and report the daemon's id and
   address. It no longer makes keys or services; it stops if the daemon
   role is missing.

Offers are questions on the client's terminal; `pair --yes` (`-y`)
accepts them all. With neither, `pair` changes nothing it would have
asked about: it pairs when the two can talk and the daemon role is there,
and otherwise stops, naming `--yes`. `--no-ssh-install` (and
`ssh_install = false`) still means "never install or upgrade the server":
`pair` pairs with what is there or stops. It may still add the daemon role
to an irsync that is there, and upgrade this client.

### 5. `irsync update` upgrades on request

Added 2026-12-25 for [#801](https://github.com/irsync-dev/irsync/issues/801);
the channels for [#1175](https://github.com/irsync-dev/irsync/issues/1175).
`pair` leaves a server it can talk to at its version (decision 4), so
upgrading one, or this machine, needs a command of its own:
`irsync update [HOST] [--beta | --alpha] [--yes] [--force] [--rsh CMD]`.

- **Version.** The newest release on a channel when it is the same as or
  newer than the irsync that runs the command, else that irsync's own
  version. A machine on a newer beta gives a server that beta, not an older
  stable release.
- **Channel.** Stable, beta (betas and stable releases) or alpha (all), as
  in the install scripts. `--beta` and `--alpha` choose it; without them it
  is the channel of the irsync that runs the command, also for a server. So
  a beta follows betas, and ends on stable once the stable release is out.
- **The list.** GitHub's list of releases, which is not signed, only says which
  release to look at: the release's files are checked as in `pair`, and an
  older version is refused, so a false list cannot bring back an old one.
- **This machine.** The release's own installer runs here, its signature
  checked first: `irsync-installer.sh`, or `irsync-installer.ps1` on
  Windows. An irsync that the installer did not place (Homebrew, apt,
  winget, cargo) is refused, as a second copy beside it would leave two.
- **A server.** The routes of decision 4 step 6, for any release and not
  only this build: the server downloads it, or gets the files from here with
  that release's own installer. The check there compares the version, as this
  build does not know another release's commit. The installer runs
  `irsync setup --client=no --yes`, which keeps the roles, makes no key and
  restarts the daemon. A server with no irsync is left to `pair`.
- **Questions.** It asks first; `--yes` agrees. With no terminal and no
  `--yes` it stops, naming `--yes`.
- **`--force`** installs over the same version, over a newer one, and beside
  an irsync the installer did not place.
- **`ssh_install = false`** does not stop it: that setting is about what
  `pair` does unasked.

### Calls made in building it

- The version check is a hidden `irsync ssh-info`, which prints
  `key=value` lines: `version`, `protocols`, `setup` (comma-separated
  lists), `client` and `daemon` (`yes` or `no`), and `daemon_id` when
  the machine has a daemon key. Unknown keys are ignored. The setup
  interface is a number, 1 for this design, raised when what `pair` runs
  on the server changes in a way an older client cannot use.
- The flag is `pair --yes`.
- A machine has the daemon role when it has a daemon key and its service
  file or a running daemon (`setup` and `ssh-info` agree).
- `setup` refuses the daemon role as root, before it makes a key, as the
  daemon refuses to run as root.
- When `pair` adds the daemon role, a grant the server's owner took away
  is not added back if the server reports the daemon's id that this client
  has saved.

## Consequences

### What gets better

- A server set up by hand with `install.sh` gets its service and its
  upgrades the same way `pair` gives them.
- A client upgrade no longer drags every server along.
- Every key on a machine is one someone asked for.
- The daemon log, the service and the keys have one owner.

### What gets worse, or harder

- The installers now run irsync, so a binary that does not start on the
  machine fails the install instead of leaving files that do not work. The
  ssh install already checks this; the plain one did not.
- Users who relied on their ssh key as the client identity must act once
  after upgrading.
- `pair` has more paths to test: five server states times two install
  routes.

### Risks

- **Two versions disagreeing on what `pair` runs.** The setup interface
  version guards this; an unknown one counts as not able to talk.
- **A server installing from the internet** depends on its network and on
  the same signature check as `install.sh`. The fallback through the
  client keeps today's behaviour when that fails.
- **An installer run with no terminal** that silently installs no daemon.
  `setup` always prints what it chose, and `pair` always passes
  `--daemon=yes`.

## Impact

- **Users:** new commands `irsync setup` and `irsync update`. The installers end by running it.
  Keys are no longer made on first use, and `~/.ssh/id_ed25519` is no
  longer read. `pair` keeps a server it can talk to at its version, and
  upgrades either side only when the user agrees. New flag `pair --yes`.
- **Wire protocol:** none.
- **Stored state:** none new. The service files and key paths stay where
  they are.
- **Security:** no implicit keys; no reading of the user's ssh key. The
  server-side download uses the installer's signature check.
- **Platforms:** Linux and macOS get the full setup, FreeBSD the background
  daemon, Windows the client role only.
- **Documentation:** the tutorial's first sync and "set the server up by
  hand", `book/src/how-to/pair.md`, `book/src/how-to/run-the-daemon.md`,
  `book/src/reference/files-and-state.md`, `book/src/reference/command-line.md`
  and the man pages built from it, the README's install section, and the
  landing page's install lines.

## Implementation

Four pieces, each its own sub-issue of
[#751](https://github.com/irsync-dev/irsync/issues/751) and its own pull
request, in this order:

1. Keys only on purpose (decision 1).
2. `irsync setup` (decision 2), with the daemon log of
   [#283](https://github.com/irsync-dev/irsync/issues/283).
3. The installers run `irsync setup` (decision 3).
4. `pair` reworked (decision 4).

Piece 1 can ship alone; `pair` keeps working because `ssh-setup` makes the
daemon key explicitly until piece 4.

### How we will know it works

- Tests that no command makes a key, and that each one's message names
  the command to make it.
- `irsync setup` tests for every mix of flags, with and without a
  terminal, and for a second run that keeps the roles.
- The installer tests (`tools/tests`) see `irsync setup` run with the
  flags passed through.
- `pair` tests with a fake ssh for each server state: same build, older
  and compatible, older and not, newer, interleaved, nothing installed,
  no daemon role; and for each install route.

### When to revisit

- A daemon on Windows: `setup` registers a Windows service.
- Packages start running `irsync setup` themselves.
- A build starts speaking more than one protocol version: the lists of
  step 4.1 are ready for it, and the rules of steps 2 to 5 should be
  checked against real version ranges.

## References

- [#751](https://github.com/irsync-dev/irsync/issues/751): the issue.
- [#283](https://github.com/irsync-dev/irsync/issues/283): where the daemon's log goes.
- [ADR-0011](ADR-0011-pairing-and-first-use-over-ssh.md): `pair` and the ssh install.
- [ADR-0002](ADR-0002-peer-identity-and-grants.md): keys and grants.
- [ADR-0010](ADR-0010-windows-port-and-platform-crate.md): the Windows key path.

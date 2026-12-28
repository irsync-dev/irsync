# ADR-0071: Run each Windows daemon as a Windows service with a virtual account of its own

- **Status:** Accepted
- **Date:** 2026-12-28
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-platform`, `irsync-cli`, `irsync-daemon`, `area:daemon`,
  `area:platform`, `area:packaging`, `area:security`, `os:windows`
- **Issues:** [#791](https://github.com/irsync-dev/irsync/issues/791)
- **Pull requests:** [#1245](https://github.com/irsync-dev/irsync/pull/1245)
- **Supersedes:** in [ADR-0046](ADR-0046-irsync-setup-owns-install.md), the
  part of decision 2 that makes `irsync setup --daemon=yes` stop on Windows,
  and the parts of decision 3 that give the PowerShell installer only the
  client role and run no setup on `-Uninstall`

## Summary

`irsync setup --daemon=yes` will install the daemon as a Windows service,
through the Service Control Manager (SCM), with the `windows-service`
crate. Each user who sets one up gets a service of their own, run by a
virtual account of its own, `NT SERVICE\irsync-USER`: no password to give
or keep, and only the rights the daemon needs. The service starts at boot
with nobody logged in, Windows restarts it when it fails, and it stops
cleanly when the SCM asks. Installing and upgrading it needs an admin. A
user who wants the daemon to run as themselves can choose that, with their
password.

## Context

`irsync daemon` runs on Windows, but nothing keeps it running: it stops
when its console window closes and does not start again after a reboot. So
Windows has only the client role:

- `Platform::sets_up_a_daemon` (`crates/irsync-platform/src/lib.rs`) is
  `false` on Windows, and `irsync setup --daemon=yes` and `--panel=yes`
  refuse there (`crates/irsync-cli/src/program/setup.rs`).
- `ServiceManager` knows systemd and launchd only, and the service code in
  `crates/irsync-cli/src/service.rs` writes their files.
- The daemon stops on Ctrl-C, Ctrl-Break or its console closing
  (`stop_signal` in `crates/irsync-platform/src/windows/process.rs`). No
  other process can ask it to stop.
- The PowerShell installer puts `irsync.exe` in
  `%LOCALAPPDATA%\Programs\irsync`, inside the user's profile, and has no
  `-Daemon` or `-NoService`.
- The daemon listens on a port it picks at start unless `[daemon] listen`
  names one, so several daemons on one machine do not clash.

### What we learned from a scheduled task

We first chose a scheduled task that starts at logon, with a hidden keeper
command in `irsync.exe` that ran the daemon (proposed as ADR-0049 on the
branch of [#791](https://github.com/irsync-dev/irsync/issues/791), never merged). A throwaway program tried it on Windows
11 with a standard account, on 2026-12-18 and 2026-12-26:

- A standard user could register the task, and no console window showed at
  logon.
- Ending the task, from Task Scheduler or `schtasks /End`, sent a close
  message and killed the keeper and the daemon about one second later, with
  or without the setting that should prevent it.
- At sign-out, Windows ended a process with a hidden console at once. A
  clean stop needed a daemon with no console at all, a hidden window of its
  own, and a stop that finished inside its sign-out message handler.
- A process started over ssh runs with a network logon, which cannot open
  folders that only allow users signed in at the machine.
- The machine crashed during the tests, and the daemon was down until the
  user logged in again.

Each problem had a workaround, but together they made a fragile design, and
every check needed a person to sign in and out by hand.

### What a service gives, and costs

- The SCM starts a service at boot, before anyone logs in, and restarts it
  by its failure actions.
- It asks a service to stop with a control request (stop, and pre-shutdown
  before the machine shuts down). The service reports that it is stopping
  and how long it needs.
- A service has no window. It does still get the console's log-off and
  shutdown events, so a daemon that listens for them would stop when any
  user signs out.
- An admin on a CI runner can install, start, stop and remove a real service
  in a test. GitHub's Windows runners run as an admin.
- Creating, changing or deleting a service needs an admin.
- A virtual account (`NT SERVICE\NAME`) exists for each service; Windows
  makes it and manages it, and it needs no password. It reads only what is
  granted to it, or to everyone.
- To run as a person's own account, the SCM needs that account's password,
  and the account needs the right to log on as a service. When the password
  changes, the service fails at its next start. A user who signs in only with
  a PIN or Windows Hello may not know a password at all; a domain or Entra ID
  account may not be allowed to run a service.

### Requirements

- Must: the daemon starts at boot with nobody logged in, and again after a
  failure.
- Must: it works for every kind of Windows account, with no password by
  default.
- Must: each user of a machine can run a daemon of their own.
- Must: irsync never stores a password.
- Must: it stops cleanly when the SCM asks, on stop and before shutdown, and
  never because a user signs out.
- Must: the program the service runs cannot be replaced by a user who is
  not an admin.
- Must: `--daemon=no` and `-Uninstall` leave no service behind.
- Must: CI tests install, run, stop and remove a real service, with no person
  at the machine.
- Should: `irsync setup` and `irsync show` say what they did and how the
  daemon runs, as on Unix.

### Out of scope

- The web admin panel as a service
  ([ADR-0059](ADR-0059-web-admin-with-dioxus.md)). It follows this design in
  its own issue; its fixed default port needs a choice per user first.
- `irsync pair` to or from Windows.
- Reloading `[daemon]` settings without a restart.
- Refusing a daemon run as an admin (a known gap in
  [ADR-0010](ADR-0010-windows-port-and-platform-crate.md)).

## Options considered

### Option 1: A service per user, with a virtual account of its own (chosen)

- **Good:** starts at boot, stops cleanly, can be tested in CI. No password
  to give, keep or lose. Works for every kind of account. Few rights.
- **Bad:** the daemon has its own config, keys and state, apart from the
  user's, and reads only folders granted to it. An admin installs and
  upgrades it.
- **Cost to build:** medium; `irsync-platform`, `irsync-cli`,
  `irsync-daemon`, the installers, and the `windows-service` crate.
- **Cost to reverse:** low. Setup removes the service.

### Option 2: A service as the user's own account

- **Good:** the daemon keeps the user's config, keys and access to files.
- **Bad:** needs the user's password, and is down after a reboot once that
  password changes, when nobody is watching. Not possible for every account.
  Kept as a choice (decision 3), not the default.

### Option 3: A service as LocalSystem

- **Good:** no password, reads everything.
- **Bad:** a daemon that answers the network would have full control of the
  machine. Too much power for a bug to reach.

### Option 4: A scheduled task at logon

What we tried first (see Context).

- **Good:** no admin, no password.
- **Bad:** down until someone logs in; clean stops need a keeper, stop events
  and sign-out handling; only testable by hand.

### Comparison

| | Virtual account (default) | User's account | LocalSystem | Logon task |
| --- | --- | --- | --- | --- |
| Starts | at boot | at boot | at boot | at logon |
| Admin to install | yes | yes | yes | no |
| Password | none | the user's | none | none |
| Files it reads | those granted to it | the user's | all | the user's |
| Clean stop | SCM | SCM | SCM | workarounds |
| Tested in CI | yes | yes | yes | no |

## Decision

We will run each Windows daemon as a Windows service, installed by
`irsync setup` through the SCM with the `windows-service` crate, run by a
virtual account of its own. `--service-account=user` runs it as the user's
own account instead. Option 2 loses as the default on its password, option 3
on its power, option 4 on starting, stopping and testing.

### 1. The program

The service runs `irsync.exe` from `%ProgramFiles%\irsync`, a folder only
admins can change. Setup copies the `irsync.exe` it runs from there when it
installs the service, and again when it finds a newer build there than in
use. All of a machine's irsync services share that one copy. The client
keeps running from the user's own install.

### 2. The service

- **Name.** `irsync-USER`, shown as "irsync daemon (USER)", where `USER` is
  the name of the account that set it up. Its virtual account is
  `NT SERVICE\irsync-USER`. A name Windows does not allow in a service name
  is changed to one it does, and setup says which.
- **Command.** `irsync.exe service-daemon --config PATH`, a hidden command.
  The full paths of the config and the state directory are on the command
  line, as the systemd unit names the config: a service's environment is not
  the user's shell's.
- **Start.** Automatic, delayed, so it does not slow down boot.
- **Failure actions.** Restart after 5 s, 30 s and 60 s; the count resets
  after a day. Also when it exits with an error, not only when it crashes.
- **Description** holds the marker that says irsync wrote it. A service of
  that name without the marker is never changed or removed, by the same rules
  as a service file on Unix.
- **Who may control it.** Its security descriptor lets the user who set it
  up start, stop and query it, as well as admins and the system. Creating,
  changing and removing it need an admin.

### 3. The account

- **The virtual account** (the default). The daemon's config, keys and state
  live in `%ProgramData%\irsync\USER`, which only that service, that user,
  admins and the system can open. So the user changes the daemon's config,
  such as its exports, with `irsync config` and no admin. Setup makes the
  daemon key there, or copies the user's existing daemon key, so clients
  already granted keep working. For each export, setup grants the virtual
  account access to the folder, as it runs as an admin anyway; for an export
  added later, `irsync show` and the daemon's log name a folder it cannot
  read, and the book shows the one `icacls` command. Files the daemon writes
  take the folder's inherited permissions, so the user can open them.
- **The user's own account** (`--service-account=user`). For local and
  Microsoft accounts only; setup refuses others and points to the virtual
  account. Setup asks for the password without showing it, checks it with
  Windows, gives it to the SCM and forgets it, and grants the user the right
  to log on as a service. The daemon uses the user's own config, keys and
  state. Without a terminal, setup cannot ask for a password and stops. When
  the service cannot log on (a changed password), `irsync show` says so, and
  setup asks for the password again.

### 4. Running inside the service

`service-daemon` calls `service_dispatcher::start` on its main thread, which
the SCM keeps until it calls `service_main`. `service_main` then:

- registers a control handler that takes stop and pre-shutdown, and reports
  that it accepts them;
- reports "start pending", builds the Tokio runtime, starts the daemon as
  `irsync daemon` does, and reports "running" once it holds the daemon lock;
- on a stop or pre-shutdown request, cancels the daemon's shutdown token,
  the one Ctrl-C cancels today, and reports "stop pending" with a wait hint
  and a rising checkpoint until the daemon has stopped;
- reports "stopped" with the daemon's exit code, so the failure actions see
  an error as one.

In the service, the daemon does not listen for console events: a log-off
event from any user would stop it. `stop_signal` gets a form for the service
that waits for the control handler only. The pre-shutdown timeout is 30 s.
The runtime lives inside `service_main`, never around
`service_dispatcher::start`.

### 5. Admin rights

Setup needs an admin to copy the program, create, change, restart after an
upgrade or remove the service, grant folder access and the logon right, and
add the firewall rule. Run without admin rights on a desktop, it asks
Windows to run an elevated copy of itself for those steps, which shows the
usual prompt. Over ssh, or without a desktop, it stops and says to run it
from an admin prompt. An admin's ssh session on Windows already has full
rights.

### 6. The firewall

A service has no desktop, so Windows never asks whether to let it receive
connections. Setup adds a rule for each service that lets it receive UDP on
every kind of network, public ones included, and says so. Relays only
help two machines find each other; the data goes directly between them, so
a laptop on a public network needs the same access as a server at home.
The rule names the service, not the program: it applies to
`irsync-USER` alone, and not to an `irsync daemon` someone starts by hand.
It goes with its service.

Outgoing traffic is not limited: the daemon reaches relays and peers on
ports that change. On a network share, a virtual account shows up as the
computer itself (`DOMAIN\COMPUTER$`). irsync serves exports on local drives
only ([ADR-0010](ADR-0010-windows-port-and-platform-crate.md)), so the
daemon has no reason to open shares; this design does not limit it further.

### 7. Setup and the installers

- `sets_up_a_daemon` becomes `true` on Windows, and `ServiceManager` gets a
  third kind, for the SCM. The service code learns that this kind has no
  service file: it reads and writes the service's settings through the SCM.
- A daemon run by hand that holds the user's lock is left alone, as on Unix;
  setup says to stop it.
- After an upgrade, setup copies the new program to `%ProgramFiles%\irsync`
  and restarts every irsync service that ran the old one. This needs an
  admin; until it runs, the daemons keep running the old build.
- `--no-service` starts the daemon in the background, and setup says it
  runs only until the user signs out or the machine reboots.
- Both PowerShell scripts take `-Daemon yes|no` and `-NoService` and pass
  them on. `-Uninstall` first runs `irsync setup --client=no --daemon=no`; a
  failure there only warns.

### 8. The log

The daemon writes `daemon.log` in its state directory and keeps it small
itself, as with `--log-file` elsewhere. What comes before that log is open
goes to `daemon.err` beside it. The SCM records start failures, such as a
failed logon, in the System event log, and `irsync show` points there.

### Calls left to the builder

- How to ask for the elevated copy of setup, and how the two talk.
- How the stop pending wait hint and checkpoints are paced.
- The wording of questions and messages, in the book's style.

## Consequences

### What gets better

- A Windows machine can be a server that runs with nobody logged in, for
  each of its users.
- The daemon stops cleanly when Windows asks, and comes back after a crash.
- The tests run on CI, not by hand.

### What gets worse, or harder

- Setting up and upgrading a daemon on Windows needs an admin.
- By default the daemon has its own config and keys, apart from the user's,
  and needs access to each export folder.
- An upgrade restarts every user's daemon.
- A third kind of service to keep working.

### Risks

- **An export added later that the daemon cannot read.** It fails to serve
  that export, and says so in its log and in `irsync show`; the fix is one
  command.
- **A changed password** stops a daemon run as the user's own account. Not
  the default; `irsync show` and the event log name the failure.
- **The firewall rule** opens the daemon to every network, public ones too.
  That is what a daemon is for, and it still accepts only granted clients
  ([ADR-0002](ADR-0002-peer-identity-and-grants.md)). The rule applies to
  the service alone.

## Impact

- **Users:** on Windows, `irsync setup` asks the daemon question and takes
  `--daemon=yes`, `--no-service` and `--service-account=virtual|user`. The
  installers take `-Daemon` and `-NoService`. A daemon's config and keys
  are in `%ProgramData%\irsync\USER` by default.
- **Wire protocol:** None.
- **Stored state:** the daemon's config, keys and state in
  `%ProgramData%\irsync\USER`; the shared program in `%ProgramFiles%\irsync`.
- **Security:** no password by default, and none stored by irsync. The service
  runs with a virtual account's rights, never LocalSystem's, from a program
  only admins can change. Setup adds one firewall rule per service, for UDP
  on every network, and grants the virtual account access to export folders.
- **Platforms:** Windows only. The Windows calls go in
  `crates/irsync-platform/src/windows/`.
- **Dependencies:** `windows-service` (Mullvad, MIT or Apache-2.0), on
  Windows only, used by `irsync-platform` alone; perhaps more features of
  `windows-sys`.
- **Performance:** None.
- **Documentation:** `limitations.md`, `files-and-state.md`,
  `command-line.md` and the man pages built from it, `run-the-daemon.md`,
  `troubleshooting.md`, the book's install section and `CHANGELOG.md`. They
  also say that a changed `[daemon]` setting still needs a restart.

## Implementation

Each its own pull request:

1. The service itself: `service-daemon`, `service_main` with the Tokio
   runtime inside, stop and pre-shutdown, no console events. A CI test
   installs a test build as a service, with a virtual account and with a
   throwaway local user and a generated password, starts it, checks that it
   holds the lock, stops it, checks the clean stop in its log, and removes
   it.
2. `irsync setup` and `irsync show` on Windows: the program copy, the
   accounts, folder access, elevation, the firewall rule, upgrades,
   `--daemon=no`.
3. The installers and the book.

Nothing to migrate: no earlier version set up a daemon on Windows.

### How we will know it works

- The CI test of step 1 on every pull request, on GitHub's x64 Windows runner
  only. It runs only where an environment variable allows it, so a
  developer's own machine never gets a service it did not ask for, and it
  removes its user and service even when it fails.
- Setup tests for every mix of flags with a stand-in for the SCM, as the
  Unix tests use stand-ins for `systemctl` and `launchctl`.
- A test that a second user's service runs beside the first, and that
  removing one leaves the other and its firewall rule.
- A test that the user who set it up can stop and start it without an admin.
- The installer tests see `-Daemon` and `-NoService` passed on, and setup
  run on `-Uninstall`.
- By hand, once, before the release: install, reboot without logging in,
  and sync from another machine.

### When to revisit

- The panel needs to run as a service too.
- Reloading settings without a restart.
- Upgrading without an admin becomes important.

## References

- [#791](https://github.com/irsync-dev/irsync/issues/791): the issue, with the results of the scheduled task tests.
- [ADR-0046](ADR-0046-irsync-setup-owns-install.md): `irsync setup` and its
  rules for services.
- [ADR-0010](ADR-0010-windows-port-and-platform-crate.md): the Windows port.
- [windows-service](https://github.com/mullvad/windows-service-rs): the
  crate.
- Microsoft, [Service control handler function](https://learn.microsoft.com/en-us/windows/win32/services/service-control-handler-function):
  stop and pre-shutdown.
- Microsoft, [Service user accounts](https://learn.microsoft.com/en-us/windows/win32/services/service-user-accounts):
  which account a service runs as.
- Microsoft, [HandlerRoutine](https://learn.microsoft.com/en-us/windows/console/handlerroutine):
  the console events a service still gets.

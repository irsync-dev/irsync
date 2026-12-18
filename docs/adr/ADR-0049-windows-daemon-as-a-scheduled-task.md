# ADR-0049: Run the Windows daemon as a scheduled task that starts at logon

- **Status:** Accepted
- **Date:** 2026-12-18
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-platform`, `irsync-cli`, `area:daemon`, `area:platform`, `area:packaging`, `os:windows`
- **Issues:** [#791](https://github.com/irsync-dev/irsync/issues/791)
- **Pull requests:** none yet
- **Supersedes:** in [ADR-0046](ADR-0046-irsync-setup-owns-install.md), the part of decision 2 that makes `irsync setup --daemon=yes` stop on Windows, and the parts of decision 3 that give the PowerShell installer only the client role and run no setup on `-Uninstall`

## Summary

`irsync setup --daemon=yes` will work on Windows. It registers a task with
the Windows Task Scheduler that starts the daemon when the user logs in.
The task runs under the user's own account, without a password and, by
Microsoft's rules, without an admin. It runs a hidden command of
`irsync.exe` that starts the daemon, starts it again when it fails and
stops it cleanly. The price is that after a reboot the daemon waits until the
user logs in. A real Windows service can be added later for servers where
nobody does.

## Context

`irsync daemon` runs on Windows, but nothing keeps it running. It stops
when its console window closes, and it does not start again after a reboot.
So Windows only has the client role:

- `Platform::sets_up_a_daemon` (`crates/irsync-platform/src/lib.rs`) is
  `false` there, and `irsync setup --daemon=yes` refuses.
- `service_manager` in the same file knows systemd and launchd only.
- `send_stop` in `crates/irsync-platform/src/windows/daemonize.rs` returns
  an error, and `new_session` does nothing. irsync can neither stop a
  running daemon nor start one that outlives the console.
- The PowerShell scripts (`packaging/installer/irsync-installer.ps1.in`,
  `site/install.ps1`) have no `-Daemon` or `-NoService`.

On Linux and macOS, setup ([ADR-0046](ADR-0046-irsync-setup-owns-install.md), decision 2) writes a
systemd user service or a launchd agent. The launchd agent starts at login
too, so macOS already has the limit this decision accepts.

What Windows gives us to work with:

- **Who may register a task.** Microsoft's rules let a user who is not an
  admin register a task that starts at logon, if the trigger names that
  same user. A logon trigger for any user needs an admin.
- **Tasks have defaults that suit short jobs.** Unless told otherwise, a
  task does not start on battery power, stops when the machine goes to
  battery, is ended after 3 days, and runs at lower priority.
- **A console program started by such a task opens a window** on the
  user's desktop. Closing that window stops the daemon.
- **Ending a task** sends the program a close message (`WM_CLOSE`), then
  kills it if it does not go. A console program has no window of its own
  to get that message.
- **There is no SIGTERM.** The daemon stops on Ctrl-C, Ctrl-Break or its
  console closing (`stop_signal` in
  `crates/irsync-platform/src/windows/process.rs`). None of these can be
  sent easily to a daemon with another console.

A daemon that is killed loses no data: sessions resume
([ADR-0001](ADR-0001-sessions-that-outlive-connections.md)). A clean stop still matters. It lets
the daemon remove `daemon.addr` and send its last telemetry.

- **The firewall.** The first time a program listens for connections,
  Windows may ask whether to allow it. When the user is not an admin,
  Microsoft says Windows then blocks incoming connections to that program,
  whatever they answer. irsync can still connect by hole punching or
  through a relay, but a direct connection from outside may fail.

We have read these rules but not tried them all. "Prove first" below lists
what must be tried before the rest is built.

### Requirements

- Must: the daemon outlives the console that set it up, and starts again
  after a reboot once the user logs in.
- Must: setup works without an admin and never asks for a password.
- Must: the daemon runs as the user, with the same config, keys and access
  to files as when the user starts it by hand.
- Must: it stops cleanly when setup stops it or the task is ended.
- Must: no console window stays open.
- Should: no console window appears at all, not even for a moment.
- Must: a failed daemon starts again without a new login.
- Must: `--daemon=no` and `-Uninstall` leave no task behind.
- Should: `irsync setup`, its messages and `irsync show` work as on macOS.

### Out of scope

- A daemon that runs before anyone logs in (see "When to revisit").
- `irsync pair` to or from Windows. It stays refused.
- Reloading `[daemon]` settings without a restart.
- Checking who can read key files, or refusing a daemon run as an admin.
  Both are known gaps in [ADR-0010](ADR-0010-windows-port-and-platform-crate.md).

## Options considered

### Option 1: A scheduled task at logon (chosen)

- **Good:** one command, no admin, no password. It runs as the user. It
  behaves like the launchd agent.
- **Bad:** nothing runs until the user logs in, and the daemon ends when
  they log out. After an update, Windows often signs the last user in again
  by itself and locks the screen, which should start the task. Where that
  is off, as on servers, or after a power cut, the daemon stays down until
  someone logs in. Hiding the window and stopping cleanly take extra work.
- **Cost to build:** medium; `irsync-platform`, `irsync-cli` and the
  installers.
- **Cost to reverse:** low. Setup removes the task and registers something
  else.

### Option 2: A Windows service

- **Good:** starts at boot with nobody logged in. Windows restarts it, and
  has a proper way to ask it to stop.
- **Bad:** needs an admin to install. To run as the user it needs their
  password, and breaks when that changes. Under a system account it has
  another profile, so another config and other keys, and may not be able to
  read the user's files.
- **Cost to build:** larger; the service protocol, admin prompts, and
  either password handling or a second place for config and keys.
- **Cost to reverse:** medium. Removing it needs an admin again.

### Option 3: A scheduled task that runs without a login

The task is registered to run "whether the user is logged on or not",
without storing a password.

- **Good:** runs as the user with nobody logged in, with no password kept.
- **Bad:** Microsoft says such a task has no access to encrypted files, or
  to the network as the user. We do not know whether a user who is not an
  admin may start one at boot.
- **Cost to build:** like option 1.
- **Cost to reverse:** low.

### Option 4: Do nothing

- **Good:** no work.
- **Bad:** Windows stays client only.

### Comparison

| | Logon task | Service | Task without a login |
| --- | --- | --- | --- |
| Starts | at logon | at boot | at boot, if allowed |
| Admin | no | yes | not known |
| Password | no | yes, to run as the user | no |
| Reads the user's files | yes | only when run as the user | all but encrypted ones |

## Decision

We will run the Windows daemon as a scheduled task that starts at logon.
It is the only option known to set up without an admin or a password, and
it treats the user's files, config and keys as a daemon started by hand
does. The service loses on setup; the task without a login loses on what
we do not know about it.

### 1. The task

- It is named `irsync-daemon-SID`, where `SID` is Windows' id for the
  user's account. All users share one list of tasks, so each needs a name
  of their own.
- Its trigger is the logon of that user, and it runs as that user, only
  while they are logged in, with normal (not admin) rights.
- It turns the defaults for short jobs off: it starts and stays on battery,
  has no time limit, and runs at normal priority. A second copy is not
  started while one runs.
- Its description holds the marker that says irsync wrote it. A task of
  that name without the marker is never changed or removed, by the same
  rules as a service file today.
- `schtasks.exe`, by its full path in the Windows system folder, registers,
  starts, reads and removes it. This matches how we call `systemctl` and
  `launchctl`, and needs no new dependency. The task is written and read
  back as XML, because the tool's other output is translated. The XML does
  not say whether the task runs; `keeper.lock` does (decision 2).

### 2. A keeper inside `irsync.exe` keeps the daemon running

The task starts `irsync.exe daemon-keeper`, a hidden command like
`irsync ssh-setup`, not meant to be run by hand. We call the process it
starts the keeper.

- It starts `irsync.exe daemon -vv --config PATH --log-file LOG` with no
  window, as a process of its own, so a crash of the daemon does not take
  the keeper with it.
- When the daemon fails, it starts it again: after 5 seconds at first, then
  with longer waits up to 1 minute. When the daemon stops because it was
  asked to, the keeper ends too.
- When Windows asks it to close (the task is ended, or the user logs out),
  it asks the daemon to stop and waits for it, as long as Windows allows.
  It has a hidden window to get that message.
- If the keeper is killed, Windows ends the daemon with it, so no daemon is
  left that the task does not know about.
- It holds a lock of its own, `keeper.lock` in the state directory, with
  its pid and a stop event like the daemon's (decision 3). So setup can tell
  a daemon run by the task from one in the background, and can stop the
  keeper also while it waits to try again. Asked to stop, it stops its
  daemon, starts no other and ends.

**No console window.** `irsync.exe` is a console program, so Windows gives
it a window when a task starts it. Two things prevent that:

- `irsync.exe` gets a manifest, a small description built into the file,
  with `consoleAllocationPolicy` set to `detached`. On Windows 11 24H2,
  Windows Server 2025 and later, Windows then opens no console for it. In a
  terminal nothing changes: irsync uses the terminal's console and the
  shell waits for it.
- Older versions do not have this setting. There a window may show for a
  moment at logon, until the keeper lets go of its console.

With the manifest, starting `irsync.exe` from Explorer shows nothing on new
versions, where today a window opens and closes at once.

We weighed a second program without a console, `irsyncw.exe`. It shows no
window on any version, but it is one more file to build, check and install,
in the release archive, the installer, winget and `cargo install`, and setup
would need a plan for when it is missing. A short flash at logon on older
versions is the smaller cost. `conhost.exe --headless` hides the window
too, but Microsoft does not document it. Task Scheduler can retry a task by
itself, but it is not clear that it does so when the program starts and then
fails.

### 3. Stopping a daemon

The daemon listens on a named event, a flag that another process can set,
besides the console events it listens to now.

- The name is random and made at each start. It stands in `daemon.lock` on
  a new line, `stop=NAME`. Older builds skip lines they do not know.
- The event works across login sessions, so setup run over ssh can stop a
  daemon on the desktop.
- Only the same user, admins and the system may set it.
- `send_stop` on Windows sets it. Setup then waits for the lock to go, as
  on Unix. The shared `stop_daemon` hands over what it read from the lock,
  not only the pid.

A daemon from before this change has no `stop=` line, so setup cannot stop
it, and does not kill it. Setup still registers and starts the task, says to
stop the old daemon by hand, and succeeds, so an upgrade does not fail.
The keeper takes over once the old daemon has gone.

A daemon started by hand counts as the daemon role, as on Unix
([ADR-0046](ADR-0046-irsync-setup-owns-install.md), decision 2). So an upgrade with such a
daemon running gives it a task without asking, and says so.

### 4. Without the task

With `--no-service`, or when Windows refuses the task (a company policy,
say), setup starts the daemon in the background with no window and says it
runs until the user logs out or the machine reboots.

When the user has no desktop session, as over ssh, the task can be
registered but not started. Setup asks Windows for the user's sessions
before it starts the task, rather than guess from a failed start. With
none, it keeps the task, starts the daemon in the background for now, and
says that the task takes over at the next login. Until the background daemon ends, the keeper finds the lock taken
and keeps trying once a minute. A task that fails to start the daemon while
there is a session is removed again, as a service is on Unix.

### 5. The log

The daemon writes `daemon.log` in the state directory
(`%LOCALAPPDATA%\irsync`) and keeps it small itself, as it does with
`--log-file` elsewhere. `daemon.err` beside it holds what came before the
log was open, and why the keeper could not start the daemon.

### 6. Setup and the installers

- `sets_up_a_daemon` becomes `true` on Windows, and `ServiceManager` gets a
  third kind, for the Task Scheduler.
- Running setup again after an upgrade restarts a daemon of another build.
  It stops the keeper first and waits for its lock to go, then stops a
  background daemon if there is one, and only then starts the task. In
  another order the old keeper could start a daemon in between, or
  Windows could ignore the new start.
- Both PowerShell scripts take `-Daemon yes|no` and `-NoService`. The installer already moves a running program
  aside, so an upgrade does not need the daemon stopped first.
- `-Uninstall` first runs `irsync setup --client=no --daemon=no`. A failure
  there only warns, as on Unix.

### 7. The firewall

Setup does not change the firewall: that needs an admin. The book says what
a user without admin rights may lose, and gives the one command an admin can
run to allow irsync. Setup's last lines point there.

### Calls left to the builder

- How the manifest gets into `irsync.exe`, also for `cargo install`.
- The wording of messages, in the book's style.
- How the code that handles service files makes room for a task, which has
  no file of its own.

## Consequences

### What gets better

- A Windows machine can be a server, set up with one command.
- `irsync setup` can stop and restart a daemon on Windows.
- Closing a console window no longer stops the daemon.

### What gets worse, or harder

- After a reboot the daemon is down until the user logs in, and it ends
  when they log out. The book and setup's last line say so.
- On Windows before 11 24H2, a console window may flash at logon.
- There is a third kind of service to keep working, with its own tests.

### Risks

- **Windows may not behave as its documents say.** "Prove first" comes
  before the rest of the work, and a failure there reopens this decision.
- **The firewall may block direct connections,** so a sync goes through a
  relay and is slower. "Prove first" shows how often to expect it.
- **Setup run as an admin** may make a task the user cannot change later
  without an admin. When Windows denies access, setup says to run it again
  from an admin prompt.
- **A security program may distrust** a program started at logon without
  a window. The task's name and description say what it is.

## Impact

- **Users:** on Windows, `irsync setup` asks the daemon question and takes
  `--daemon=yes` and `--no-service`. The installers take `-Daemon` and
  `-NoService`. An install without a terminal still sets up no daemon unless
  told to, or unless one runs there already.
- **Wire protocol:** None.
- **Stored state:** on Windows, `daemon.lock` gets a `stop=` line, and
  `keeper.lock` is new in the state directory.
- **Security:** no password is stored and no admin rights are used. The
  stop events are closed to other users who are not admins.
- **Platforms:** Windows only. The calls go in
  `crates/irsync-platform/src/windows/`.
- **Dependencies:** no new crates expected; perhaps more features of
  `windows-sys`.
- **Performance:** one more small process while the daemon runs.
- **Documentation:** `limitations.md`, `files-and-state.md`,
  `command-line.md` and the man pages built from it, `run-the-daemon.md`,
  `troubleshooting.md`, the book's install section and `CHANGELOG.md`. They
  also say that a changed `[daemon]` setting still needs a restart, because
  Windows has no SIGHUP.

## Implementation

**Prove first,** with a throwaway program, on an account that is not an
admin:

1. `schtasks.exe` registers, starts and removes such a task.
2. No window appears at logon on Windows 11 24H2 or later, and how long one
   shows on an older version. Microsoft's page does not mention tasks.
3. Ending the task, and logging out, reach the keeper in time for a clean
   stop.
4. A daemon started in the background over ssh outlives the ssh session.
5. What the firewall does when the task starts the daemon, and whether
   another machine still connects.
6. Whether the task starts after a Windows Update reboot.
7. Whether `winget upgrade` and `cargo install` can replace `irsync.exe`
   while it runs.

If 1 fails, this decision is reopened. If 2 or 3 fails, decision 2 changes.
If 4 fails, setup over ssh registers the task and says the daemon starts at
the next login. 5 to 7 only change what the book says.

Then, each its own pull request:

1. The stop event, and starting a daemon in the background.
2. The manifest, the keeper, the task, and `irsync setup` and `irsync show`
   on Windows. `-Uninstall` runs setup from here on, so no build in between
   leaves a task behind.
3. `-Daemon` and `-NoService` in the installers, and the book.

There is no stored state to migrate. Decision 3 says what happens to a
daemon started by hand from an older build.

### How we will know it works

- Tests in `irsync-platform` that the stop event stops a daemon cleanly,
  and that a daemon without one is reported, not killed.
- Tests of the task's XML: the user, the marker, and every default turned
  off.
- The setup tests (`crates/irsync/tests/setup_e2e.rs`) run on Windows with a
  stand-in for `schtasks.exe`, so they never touch the machine's own tasks.
- Tests that the keeper restarts a failed daemon, ends after a clean
  stop, takes the daemon with it when killed, and stops when asked while it
  waits to try again.
- A setup test with a running daemon that has no `stop=` line: setup warns
  and succeeds.
- The installer tests see `-Daemon` and `-NoService` passed on, and setup
  run on `-Uninstall`.
- By hand, before the release: install, reboot, log in, and sync from
  another machine.

### When to revisit

- Someone needs a Windows server that runs with nobody logged in. Option 3
  is the first to try, then option 2 as a choice beside the task.
- A way to ask a running daemon to reload is built. The stop event shows one
  way to do it.
- `irsync pair` learns to set up a Windows server.

## References

- [#791](https://github.com/irsync-dev/irsync/issues/791): the issue. [#755](https://github.com/irsync-dev/irsync/issues/755): the installers run setup.
- [ADR-0046](ADR-0046-irsync-setup-owns-install.md): `irsync setup` and its rules for services.
- [ADR-0010](ADR-0010-windows-port-and-platform-crate.md): the Windows port, and why there is no reload.
- [ADR-0022](ADR-0022-daemon-reload-and-no-root.md): the reload on Unix.
- [ADR-0001](ADR-0001-sessions-that-outlive-connections.md): why a killed daemon loses no transfer.
- Microsoft, [Task Registration Security Checks](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-tsch/d90eccec-83e9-450c-b144-17633c47be9a): who may register which task.
- Microsoft, [Principal.LogonType](https://learn.microsoft.com/en-us/windows/win32/taskschd/principal-logontype): what a task without a login cannot do.
- Microsoft, [Console allocation policy](https://learn.microsoft.com/en-us/windows/console/console-allocation-policy): a console program without a window of its own.
- Microsoft, [Windows Firewall rules](https://learn.microsoft.com/en-us/windows/security/operating-system-security/network-security/windows-firewall/rules): what happens when a program first listens.
- Microsoft, [Winlogon automatic restart sign-on](https://learn.microsoft.com/en-us/windows-server/identity/ad-ds/manage/component-updates/winlogon-automatic-restart-sign-on--arso-): signing in again after an update.
- Microsoft, [TaskSettings.AllowHardTerminate](https://learn.microsoft.com/en-us/windows/win32/taskschd/tasksettings-allowhardterminate): how a task is ended.

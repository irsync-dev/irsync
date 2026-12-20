# ADR-0060: An admin shell on esh that keeps a group of changes on the client until commit

- **Status:** Accepted
- **Date:** 2026-12-20
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-cli`, `irsync-client`, `area:client`, `area:daemon`, `dependencies`
- **Issues:** [#300](https://github.com/irsync-dev/irsync/issues/300), [#365](https://github.com/irsync-dev/irsync/issues/365), [lambdanature/esh#89](https://github.com/lambdanature/esh/issues/89), [lambdanature/esh#100](https://github.com/lambdanature/esh/issues/100), [lambdanature/esh#103](https://github.com/lambdanature/esh/issues/103)
- **Pull requests:** none yet
- **Supersedes:** none

## Summary

`irsync remote SERVER` with no command opens a prompt, built on the esh
crate, where the `remote` commands are typed one after another. Each
command applies at once, as `irsync remote` does today. `begin` starts a
group that the shell keeps on the client and sends to the server as one
transaction at `commit`, so a group can't be lost to the server's idle
timeout or a dropped connection. esh lets the TUI's console (#365) run the
same shell later, with its own text box and output pane.

## Context

- The admin service ([ADR-0037](ADR-0037-admin-service.md)) lets a client
  with `admin = "rw"` change a server's exports, clients and grants. The
  server collects changes on an admin stream and applies them all or none
  at `COMMIT`. The command line never uses that: each `irsync remote
  SERVER COMMAND` opens a connection, sends one change and `COMMIT` (or one
  read), prints the answer and ends
  (`crates/irsync-cli/src/program.rs`, `run_remote`;
  `crates/irsync-client/src/admin.rs`, `run_remote` and `converse`).
- [#203](https://github.com/irsync-dev/irsync/issues/203) decided to wait for
  an interactive shell rather than add a syntax for several changes in one
  call. [#300](https://github.com/irsync-dev/irsync/issues/300) part 1 holds
  that shell.
- The TUI ([#365](https://github.com/irsync-dev/irsync/issues/365)) plans a
  drop-down console for typing irsync commands while a transfer runs, built
  on this shell. Its lines come from a text box, and anything written to
  stdout or stderr would garble the screen.
- esh (`lambdanature/esh`) is a small library that gives a clap program an
  interactive prompt running the same subcommands. irsync already uses its
  sibling crate `esh-version`
  ([ADR-0040](ADR-0040-version-from-esh-version.md)). esh 0.2.3 added what
  embedding needs ([esh#89](https://github.com/lambdanature/esh/issues/89),
  esh's ADR-005): `Shell::run_prompt_with` with the program's own
  `LineSource` and `PromptOutput`, `Shell::write_output` for handlers,
  `ShellConfig::prompt_text`, called before every line, and
  `ShellConfig::on_prompt_end`, called at `exit` and end of input, which
  can keep an interactive prompt running. A spike ran irsync's real
  `RemoteCmd` in that prompt, on a thread of its own, with handlers waiting
  on tokio; it built for Windows and FreeBSD too.
- Facts of the server that shape a group
  (`crates/irsync-daemon/src/daemon/admin.rs`):
  - one admin stream per connection; uncommitted changes are dropped when
    the stream closes;
  - an idle stream closes after 10 minutes (`ADMIN_IDLE`);
  - a transaction holds at most 100 changes (`ADMIN_MAX_CHANGES`) or 1 MiB
    (`ADMIN_MAX_PENDING`); one request at most 64 KiB;
  - the server does not answer a change, only the `COMMIT`: `Ack` with one
    result line per change, or `Nack` naming the failed change (1-based)
    or 0 for the whole transaction;
  - reads answer from the saved config, never from pending changes.
- Today a bare `irsync remote SERVER` prints the command's help and exits 2
  (`arg_required_else_help` in `crates/irsync-cli/src/cli.rs`;
  `book/src/reference/command-line.md`).
- The printers in `crates/irsync-cli/src/program/remote.rs` (`print`,
  `print_indexed`) write with `println!` and `eprintln!`.

### Requirements

- Must: `irsync remote SERVER` with no command opens a prompt that runs
  every `irsync remote` command (`export`, `grant`, `client`, `show`,
  `config`, `index`), with the same arguments and the same output.
- Must: a change typed at the prompt applies at once, as the same
  `irsync remote` call would.
- Must: `begin` starts a group; `commit` applies the whole group or
  none of it; `discard` drops it.
- Must: a group is never partly applied, and never lost without the user
  being told.
- Must: the prompt shows whether a group is open and how many changes it
  holds.
- Must: lines can be piped in (`irsync remote SERVER < changes.txt`); a
  failure makes the exit code non-zero.
- Must: the shell can be run with another line source and output, so the
  TUI console can reuse it without its own copy of the commands.
- Must: nothing changes on the wire or in stored state.
- Should: a command after a long pause works without the user doing
  anything, even if the server or the network dropped in between.

### Out of scope

- The TUI console itself (#365). This ADR only makes the shell reusable.
- Remote `config set` and `config remove` (#300 part 2; left out until
  something needs them).
- A stream that pushes news ([#362](https://github.com/irsync-dev/irsync/issues/362)).
- Several changes in one command-line call.
- History saved across runs, tab completion and variables: esh has none
  of these yet.
- Showing pending changes in reads (`show`, `export list`, ...). Reads
  show the saved config.

## Options considered

### How the shell is built

#### Option A: On esh (picked)

- **Good:** the prompt runs the existing clap `RemoteCmd` unchanged, so
  the shell and the command line can't drift apart. Line editing, history
  within a run, quoting and piped input come with it. A program can feed
  the lines and catch the output, which is what the TUI console needs.
- **Bad:** one more dependency, with rustyline under it. rustyline 19 is on
  `nix` 0.31 while irsync is on 0.32, so `deny.toml` needs an exception
  until rustyline releases its `main`, which is already on 0.32
  ([kkawakam/rustyline#1000](https://github.com/kkawakam/rustyline/pull/1000)).
- **Cost to build:** a module in `irsync-cli`, a change to `irsync-client`'s
  `RemoteRequest`, the printers taught to write to a writer.
- **Cost to reverse:** low. The commands and the group logic are irsync's;
  only the prompt loop is esh's.

#### Option B: A prompt loop of irsync's own

- **Good:** no new dependency.
- **Bad:** irsync would write line reading, quoting and the embedding hooks
  itself, the work esh exists to share.

### Where a group lives

#### Option 1: On the client, sent at commit (picked)

`begin` and each change after it are checked locally, as `irsync remote`
checks a command before it dials, and queued. `commit` opens one
connection, sends every queued change and `COMMIT` on one admin stream,
and reads the `Ack` or `Nack`.

- **Good:** nothing is held on the server between commands, so the
  10-minute idle timeout and a dropped connection can't lose a group. Every
  command dials as `irsync remote` does today, which already copes with a
  flaky network. The server checks a change at `COMMIT` either way,
  because it answers nothing before.
- **Bad:** a change that the server would refuse is found only at
  `commit`. The same is true of option 2.
- **Cost to build:** `RemoteRequest::Change` becomes a list of changes.
- **Cost to reverse:** low; the wire is unchanged.

#### Option 2: On the server, over one connection kept open

The shell keeps one connection and admin stream for the whole run and
sends each change as it is typed.

- **Good:** follows the server's design to the letter.
- **Bad:** a group dies with the stream, after 10 idle minutes or a network
  drop. The shell would need code to reconnect, and to tell the user which
  group was lost.
- **Cost to build:** a long-lived session in `irsync-client`, plus
  reconnecting.

### What `commit` is

#### Option X: Each command applies at once; `begin` ... `commit` groups (picked)

- **Good:** the prompt does what `irsync remote` does, which suits a
  console used for one change while a transfer runs. Grouping is there when
  asked for.

#### Option Y: Nothing applies until `commit`

- **Bad:** surprising in the console, and easy to leave changes unsent.

## Decision

We will build `irsync remote SERVER`'s prompt on esh 0.2.4. Each command
applies at once. `begin` starts a group that the shell keeps on the
client until `commit` sends it as one transaction. The maintainer picked
esh so the TUI console can reuse the shell, apply-at-once with `begin` and
`commit`, and the group kept on the client.

### The prompt

- `irsync remote SERVER` with no command opens the prompt. `irsync remote`
  alone and `irsync remote --help` still print the help.
- Commands: the `remote` subcommands, `begin`, `commit`, `discard` and
  `pending`, and esh's own `exit` (or `quit`), `alias`, `unalias` and
  `help`.
- The prompt is `SERVER> `, and `SERVER (begin, N)> ` while a group of N
  changes is open. `SERVER` is the name as typed, escaped for the
  terminal.
- Global flags given before `remote` (`-q`, `-v`, the trace and capture
  flags) apply to the whole prompt.

### Commands and what they send

| Typed | No group open | Group open |
| --- | --- | --- |
| a change (`export add`, `grant remove`, ...) | dial, send it and `COMMIT`, print as `irsync remote` does | check it, queue it, print `queued (N)` |
| a read (`show`, `export list`, `config get`, ...) | dial, read, print | the same, plus one line saying the N queued changes are not on the server yet |
| `index EXPORT` | start and wait, as `irsync remote` does | the same: indexing is never part of a transaction ([ADR-0037](ADR-0037-admin-service.md)) |
| `begin` | open an empty group | error: a group is already open |
| `commit` | error: no group is open, changes apply at once | send the group (see below) |
| `discard` | error: no group is open | drop the group, say how many changes |
| `pending` | say no group is open | list the queued changes, numbered from 1 |

`commit` of a group:

- Empty group: closes it and sends nothing.
- Otherwise it sends every change and `COMMIT` over one connection.
  - `Ack`: prints each change's result line, as `irsync remote` does,
    and closes the group.
  - `Nack` for change N: prints `change N (` the change `): ` the
    reason. `Nack` 0: the reason. The group stays open, so the user can
    `discard` it or retry. The server changed nothing.
  - No answer (network, timeout): says it is not known whether the server
    applied the group, and keeps the group open. A retried `commit` of a
    group that did apply either leaves things as they were (an `add` or
    `set` writes the same values again) or is refused whole (a `remove`
    or `rename` of what is gone, so the server applies none of it).
    That is the same as rerunning `irsync remote` after a timeout today.
- The shell refuses a change that would make the group bigger than the
  server takes (100 changes, or 1 MiB encoded), before it queues it.

### Ending the prompt

- `exit` or Ctrl-D with a group open, in an interactive prompt: the
  shell warns once (`N changes not committed; type exit again to drop
  them`) and keeps the prompt. A second `exit` or Ctrl-D leaves.
- End of piped input with a group open: an error saying the N changes were
  not committed, and exit code 1.
- In piped input, a line that fails inside a group marks the group as
  failed, and its `commit` refuses with a message to `discard`. A script
  must never commit a group that silently lost a line. esh reports a line
  that fails before any handler runs (unknown command, bad argument,
  quoting) itself; its `ShellConfig::on_line_failed` hook, new in 0.2.4
  ([esh#100](https://github.com/lambdanature/esh/issues/100)), tells
  irsync about every such line, with the line and the kind of failure
  (`LineFailure`). At an interactive
  prompt the user sees the error, so the group stays usable.
- Exit code of piped input: 1 when any line failed (esh's rule).

A change is shown in `pending` and in a `Nack` as the line the user
typed, before aliases are expanded, which the handler reads with esh
0.2.4's `Shell::current_line`
([esh#103](https://github.com/lambdanature/esh/issues/103)). A change
queued without a line, as from the TUI console's own controls, is shown
as a command rebuilt from what was queued
(`export add photos:~/Photos --read-only`). (Call made while writing
this ADR.)

### Connections, runtime and cancelling

- The function that builds the shell takes a tokio runtime `Handle`, an
  iroh endpoint (`irsync_client::Connected`) and a way to cancel the
  command that is running. The shell never makes its own runtime or
  endpoint, so the TUI can give it the ones its transfer uses. It must run
  on a thread that is not one of the runtime's workers, since each handler
  waits on the runtime with `Handle::block_on`.
- `irsync remote SERVER` makes the runtime and the endpoint
  (`irsync_client::connect`) when the prompt opens, runs the prompt on the
  main thread, and closes the endpoint when the prompt ends. It dials the
  server for each command, as `run_remote` does.
- Ctrl-C at the prompt drops the line being typed (esh). During any
  command it cancels that command and returns to the prompt, with the
  group as it was; a `commit` cancelled mid-way is reported like one with
  no answer. During `index EXPORT` the run goes on on the server, as with
  `irsync remote`. In piped input, Ctrl-C ends the run with exit code 130,
  saying how many changes were queued and not committed, or, when it cut
  off a `commit` or a change sent on its own after it went out, that it
  is not known whether the server applied it (#981);
  a command that starts after that Ctrl-C sends nothing. The TUI console
  cancels with a key of its own. (Calls made while writing this ADR.)

### Output and reuse

- Everything the shell's commands print goes through esh's
  `Shell::write_output`: standard output as `OutputKind::Normal`, standard
  error as `OutputKind::Error`. The printers in `remote.rs` write to a
  writer, which is stdout and stderr for a one-off `irsync remote` call.
- `irsync-cli` offers one function that builds the shell for a server and
  its options. The command line runs it with esh's `run_prompt`; the TUI
  console will run the same shell with `run_prompt_with`, its own
  `LineSource` and `PromptOutput`.

## Consequences

### What gets better

- Several changes can be applied together from the command line, all or
  none. A script of changes can be piped in.
- Managing a server is quicker: no `irsync remote SERVER` before every
  command, and no new process per command.
- The TUI console has a shell to run.

### What gets worse, or harder

- A new dependency, esh, with rustyline under it (and a `nix` exception
  in `deny.toml` until rustyline releases).
- A bare `irsync remote SERVER` no longer prints help and exits 2; a
  script that relied on that would now wait at a prompt, or read its stdin.
- A group's changes are checked by the server only at `commit`. A typo in
  the third of ten changes is found at the end.

### Risks

- A `commit` that timed out may have applied. The shell says so and keeps
  the group; a retry then either fails harmlessly or leaves things as
  they were. Watched by a test that a retried group gets a clear answer.
- esh is young (0.2), and its embedding API is new. Its maintainer is
  irsync's, which keeps fixes close.
- Clap's help inside the prompt shows the subcommand alone as the usage
  (`Usage: export [COMMAND]`), and the examples in the help name the full
  `irsync remote nas ...` form. Readable, but not exact.

## Impact

- **Users:** `irsync remote SERVER` with no command opens a prompt, with
  `begin`, `commit`, `discard` and `pending`. No new flags or config
  keys.
- **Wire protocol:** none. The shell sends the messages the server already
  takes: several `Change` messages, then `Commit`.
- **Stored state:** none.
- **Security:** none new. The server checks the `admin` right at every
  commit and read, as now. The shell can't do anything a series of
  `irsync remote` calls can't.
- **Platforms:** esh picks the quoting of the user's shell: POSIX on Linux,
  macOS and FreeBSD, PowerShell on Windows. esh does not expand `~`, so
  `photos:~/Photos` needs no quotes at the prompt, and the check for a
  home path the shell expanded is skipped there.
- **Dependencies:** `esh` 0.2.4 (MIT or Apache-2.0), without its default
  `local-time` and `git-version` features, with `rustyline`; `esh-version`
  moves to the version esh 0.2.4 uses, so there is one copy. `deny.toml` skips `nix@0.31` until
  rustyline releases.
- **Performance:** none worth measuring. Each command dials as before.
- **Documentation:** a section on the shell in
  `book/src/how-to/remote-admin.md`; `irsync remote` in
  `book/src/reference/command-line.md`, which is a man page chapter, so the
  Windows text man pages are rebuilt; [ADR-0037](ADR-0037-admin-service.md)'s
  out-of-scope line about the shell points here; `CHANGELOG.md` at the next
  release.

## Implementation

1. Dependencies: `esh` 0.2.4 and the matching `esh-version`, the `nix@0.31` skip in
   `deny.toml`, `tools/sync-fuzz-lock.sh`.
2. `irsync-client`: `RemoteRequest::Change` carries a list of changes, sent
   on one stream before `COMMIT`; one-off calls send a list of one.
3. `irsync-cli`: the printers write to a writer; the shell module, beside
   `crates/irsync-cli/src/program/remote.rs`, with the group state and the
   esh config; `irsync remote SERVER` with no command runs it.
4. Book, man pages, ADR-0037's pointer.

No flag and no rollout stage: a bare `irsync remote SERVER` did nothing
useful before.

### How we will know it works

- Unit tests of the group: `begin`, `commit` and `discard` with no group
  and with one; the size limits; the failed-line rule for piped input; the
  prompt text; `exit` with a group open, interactive and piped. They run on
  esh's `run_prompt_with` with a scripted line source and a fake transport.
- End-to-end in `crates/irsync/tests/remote_e2e.rs`, against a real daemon,
  with lines piped into `irsync remote SERVER`:
  - a group of changes commits all of them, and the server's
    `irsync.toml` shows them;
  - a group whose second change fails leaves `irsync.toml` untouched and
    names change 2;
  - a change without a group applies at once;
  - input that ends with a group open exits 1 and changes nothing.
- The one-off `irsync remote` tests still pass unchanged.

### When to revisit

- The TUI console finds it needs something the shell can't give.
- The news stream (#362) arrives and the shell should show what other
  admins change.
- rustyline releases its `nix` 0.32 update: drop the `deny.toml` skip.

## References

- [ADR-0037](ADR-0037-admin-service.md): the admin service, its
  transactions and limits.
- [ADR-0040](ADR-0040-version-from-esh-version.md): irsync's first use of
  an esh crate.
- [#300](https://github.com/irsync-dev/irsync/issues/300): the shell, part 1.
- [#365](https://github.com/irsync-dev/irsync/issues/365): the TUI and its
  console.
- [lambdanature/esh#89](https://github.com/lambdanature/esh/issues/89) and
  esh's `docs/ADR-005-embed-prompt.md`: the embedding API.
- [kkawakam/rustyline#1000](https://github.com/kkawakam/rustyline/pull/1000):
  rustyline's move to `nix` 0.32, not released yet.

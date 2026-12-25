# ADR-0070: Let irsync answer Tab, through shell scripts of our own

- **Status:** Accepted
- **Date:** 2026-12-25
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-cli`, `area:client`
- **Issues:** [#967](https://github.com/irsync-dev/irsync/issues/967)
- **Pull requests:** [#1178](https://github.com/irsync-dev/irsync/pull/1178)
- **Supersedes:** none. It extends decision 1 of
  [ADR-0054](ADR-0054-shell-path-and-completion.md), which left this for
  later.

## Summary

On each Tab, the completion script asks `irsync` what fits, so Tab also
completes saved servers, clients, exports and config keys. The
`clap_complete` crate finds the matches. The scripts, and the way they
call `irsync`, are our own: the crate's scripts get `myserver:` wrong,
and their call can start a real sync when it reaches an older irsync.

## Context

- `irsync completions SHELL` prints a fixed script
  ([ADR-0054](ADR-0054-shell-path-and-completion.md)). It knows the
  commands and flags, but nothing from the user's own `irsync.toml`.
- So `irsync -av ~/Photos/ my<Tab>` does not offer `myserver:`, and
  `irsync server remove <Tab>` offers no server. The names are all on this
  machine, so no network is needed.
- `clap_complete` can answer a Tab from inside the program, behind its
  `unstable-dynamic` feature. It has two parts: a matcher
  (`engine::complete`), and a script for each shell with the call between
  them (`CompleteEnv`). The crate promises stability for neither, and says
  that a script and a program of different versions may not work together.
- Our scripts are saved to files by the installers, the packages and
  Homebrew. The `irsync` that a script finds on `PATH` can be another
  version, for example after a downgrade or with two installs.
- irsync reads any word it does not know as a path, since a sync needs no
  command word ([#62](https://github.com/irsync-dev/irsync/issues/62)).

### What the trials showed

On an M4 Max with macOS, with throwaway builds:

- **Speed:** a Tab takes about 8 ms with a release build, of which 2 ms is
  starting any program. The binary grows by 0.1 MB. On GitHub's runners,
  with a debug build, irsync's answer took about 13 ms on Linux and 25 ms on
  Windows, both x86_64, and 55 ms on arm64 Windows: the average of 19 in a
  row.
- **The crate's scripts:** in bash, Tab after `myserver:` lists every flag,
  because bash splits words at `:`. In zsh a space is added after
  `myserver:`, and a file name in quotes does not complete.
- **The crate's call:** the script runs `irsync -- irsync a host:b` with a
  variable set in the environment. 0.1.0-beta.11 does not know the
  variable and reads the line as a sync of `irsync` and `a` to `host:b`.
  It stopped only because `host` was not a saved server.
- **A call that starts with an unknown flag:** 0.1.0-beta.11 refuses it as
  a usage error, exit 2, and does nothing.
- **Scripts of our own:** a first version completed `myserver:`, names and
  config keys in bash 3.2 (the one macOS ships), bash 5, zsh, fish and
  PowerShell 7.

### Requirements

- Must: complete saved servers, clients, exports and config keys, in bash,
  zsh, fish and PowerShell.
- Must: a Tab never uses the network, never writes a file, never asks a
  question and never starts a sync, whichever version of irsync answers.
- Must: after `myserver:` there is no space, and Tab there offers neither
  flags nor local files. bash 3.2 may still offer local files.
- Must: with a missing or broken `irsync.toml`, commands, flags and files
  still complete, and no error shows on the command line.
- Must: commands, flags and files complete at least as well as today.
- Should: an answer within 50 ms, so that Tab feels immediate.

### Out of scope

- Completing anything on a server. ADR-0054 decided against it.
- Names after `irsync remote SERVER`. They are the server's names, not
  this machine's, so nothing is offered for them.
- Values: `config set KEY <Tab>`, and the `KEY=VALUE` words of
  `export set` and `client set`.
- Host names for `irsync pair`.
- `fileset`. It has no saved names and keeps its fixed script.

## Options considered

### Option 1: The crate's matcher, with scripts and a call of our own (chosen)

- **Good:** meets every requirement. The script and the call are ours, so
  they change only when we change them.
- **Good:** the crate still does the larger part: which command, flag or
  argument the cursor is on.
- **Bad:** four shell scripts to look after, and an unstable feature of a
  dependency.
- **Cost to build:** one module in `irsync-cli`, four scripts of 10 to 50
  lines, and tests that press Tab in each shell.
- **Cost to reverse:** small. `irsync completions` prints the fixed scripts
  again, and the next install replaces the files.

### Option 2: The crate's scripts as they are

- **Good:** the least code, about 50 lines.
- **Bad:** `myserver:`, the main case, works badly in bash and zsh.
- **Bad:** a Tab can start a real sync with an older irsync. That alone
  rules it out.
- **Cost to build:** small.
- **Cost to reverse:** small.

### Option 3: Wait until the crate's feature is stable

- **Good:** nothing to look after.
- **Bad:** no date is known. A stable version would still need checking for
  `myserver:` and for the call to an older irsync.

## Decision

We will take option 1: `irsync` answers each Tab with `clap_complete`'s
matcher, called by scripts that we write.

### 1. The call

- The script runs `irsync --tab-complete WORD...`. The words are the
  command line up to the cursor, starting with `irsync`. The last one is
  the word being typed, and may be empty.
- `--tab-complete` counts only as the first argument. `main` looks for it
  before it reads the command line or sets anything up. No help or man page
  shows it.
- It must stay a flag. An older irsync refuses an unknown flag, but would
  take a new command word for a path.
- The script runs the `irsync` on `PATH`, not the program as typed:
  pressing Tab after `./irsync` must not run a file from the current
  folder.

### 2. The answer

- The first line is `files` when a local path can go here, else `-`. Each
  further line is one match.
- irsync never lists files itself. The shell does, and it already handles
  quotes, `~` and spaces.
- A match that ends in `:` gets no space after it.
- Flags are offered only once the word starts with `-`.
- Hidden commands and flags are left out, as today.
- A name with a control character is left out, since it could break the
  lines apart. The scripts quote every match for their shell, so a name
  such as `$(x)` is never run.
- On any error the script offers files alone, and drops what irsync printed
  on stderr.

### 3. What is completed

| Where | Offered |
| ----- | ------- |
| the paths of a sync | `SERVER:` and files |
| `list` | `SERVER:` |
| `remote`, `update`, `server remove`, `server rename` | servers |
| `client remove`, `client rename`, `client set` | clients |
| `export remove`, `export rename`, `export set`, `index --export` | exports |
| `grant add`, `grant remove` | exports, then clients and files (a client can be a `.pub` file) |
| `grant list` | exports and clients |
| `config get`, `config set`, `config remove` | keys, those of each saved server, client and export included |

- An argument that takes a path offers files, as before.
- `rename` completes the old name only.
- The names come from the file that `--config` names on the line, else from
  the usual one.
- This table lives in one place in `irsync-cli`, by command and argument.
  It cannot sit on the arguments themselves: `irsync grant` and
  `irsync remote SERVER grant` share theirs, and only the first may offer
  local names.

### 4. Installing

`irsync completions SHELL` stays the way to get the script. So the
installers, the packages and Homebrew need no change, and an upgrade
replaces the script as it does today.

## Consequences

### What gets better

- Tab completes the names people type most.
- A new command or flag works on Tab without a new script.

### What gets worse, or harder

- Each Tab starts irsync. Opening a shell still does not.
- We look after four shell scripts, and bash 3.2 needs care of its own.
- Without `irsync` on `PATH`, only files complete. The fixed script still
  completed flags then.

### Risks

- **An update of `clap_complete` breaks the matcher.** `Cargo.lock` holds
  the version, so it can only happen in an update. The build or the Tab
  tests then fail in that pull request.
- **A script meets a newer irsync.** The call and the answer are now
  something we keep: a change to either must leave older scripts working,
  or offer nothing.
- **bash 3.2 offers local files where none fit,** such as
  `irsync server remove zz<Tab>`. It has no way to turn them off for a
  single Tab. It also adds no space after a file name in quotes. The book
  names the first.
- **Slow starts on Windows,** where a virus scanner may check the program.
  On GitHub's Windows runners it took 25 to 55 ms with a debug build. A
  machine with a stricter scanner may take longer.
- **Names outside ASCII in Windows PowerShell,** which may read irsync's
  output in an old character set. A test covers it.

## Impact

- **Users:** Tab offers saved names. Flags show only after a `-`. Nobody
  has to change a setting.
- **Wire protocol:** None.
- **Stored state:** None. `irsync.toml` is only read.
- **Security:** names go to the user's own shell, quoted. A config file
  that is open to other users is refused as everywhere else, so it gives no
  names.
- **Platforms:** the same on all. No new platform-specific code.
- **Dependencies:** the `unstable-dynamic` feature of `clap_complete`,
  which brings in `is_executable` and `shlex`. `cargo deny` checks their
  licences.
- **Performance:** about 8 ms for a Tab on an M4 Max. The trials above have
  the other systems.
- **Documentation:** `book/src/reference/command-line.md` (irsync
  completions), `book/src/reference/limitations.md`, the Windows text man
  pages and `CHANGELOG.md`.

## Implementation

1. `--tab-complete` in `irsync-cli`, with the table of decision 3.
2. The four scripts, printed by `irsync completions`.
3. The tests below, then the book and the man pages.

All in one pull request. No migration, and no flag to turn it on.

### How we will know it works

- Tests of `--tab-complete` alone, on every platform: each row of the
  table, `--config`, a missing and a broken config, no local names after
  `irsync remote SERVER`, and no hidden commands.
- A test that every command and argument in the table exists, so a renamed
  one fails instead of silently offering nothing.
- Tests that press Tab in a real bash, zsh, fish and PowerShell:
  `myserver:` without a space, a second Tab after it, a file name with a
  space, one in quotes, and a client name with `$(...)` in it. In CI a
  missing shell fails the test instead of skipping it, except PowerShell
  on Unix.
- The existing installer and package tests pass unchanged.

### When to revisit

- `clap_complete` makes the feature stable, or drops it.
- A Tab takes longer than 50 ms on a system we support.

## References

- [#967](https://github.com/irsync-dev/irsync/issues/967): the issue.
- [ADR-0054](ADR-0054-shell-path-and-completion.md): the fixed scripts, and
  how they are installed.
- [#62](https://github.com/irsync-dev/irsync/issues/62): a sync without a
  command word.
- `clap_complete`'s `CompleteEnv`, with its warning about versions:
  https://docs.rs/clap_complete/latest/clap_complete/env/index.html

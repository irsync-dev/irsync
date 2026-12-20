# ADR-0054: Hook irsync into the user's shell: PATH and tab completion

- **Status:** Accepted
- **Date:** 2026-12-19
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-cli`, `fileset`, `area:client`, `area:packaging`
- **Issues:** [#367](https://github.com/irsync-dev/irsync/issues/367)
- **Pull requests:** [#945](https://github.com/irsync-dev/irsync/pull/945)
- **Supersedes:** in [ADR-0032](ADR-0032-man-pages.md), "Never edits shell
  startup files" (decision 3) and `--no-modify-path` being ignored; in
  [ADR-0011](ADR-0011-pairing-and-first-use-over-ssh.md), the requirement
  that neither install edits shell startup files, and "Print, never edit"

## Summary

`irsync` and `fileset` get a `completions SHELL` command that prints a
tab completion script for bash, zsh, fish or PowerShell. The shell installer writes a
small startup file per shell under `~/.local/share/irsync/shell/`, which
puts `~/.local/bin` on `PATH` and turns completion on, and by default
adds one line to the login shell's startup file to load it.
`--no-modify-path` turns the edit off again, and `--uninstall` takes it
out. On Windows, `install.ps1` does the same for PowerShell, with a line
in each PowerShell profile. The `.deb`, `.rpm` and Homebrew packages ship
the completion scripts in the system's places and change no `PATH`.

## Context

- After an install with `site/install.sh`, `irsync` is often not found
  until the user edits a startup file by hand, and nothing completes on
  Tab ([#367](https://github.com/irsync-dev/irsync/issues/367)).
- The shell installer (`packaging/installer/irsync-installer.sh.in`,
  with a copy built into irsync for `pair` in
  `crates/irsync-cli/src/ssh/irsync-installer.sh.in`) places `irsync`
  and `fileset` in `~/.local/bin` and never edits startup files. That
  was a choice made when it replaced dist's installer
  ([ADR-0032](ADR-0032-man-pages.md), decision 3): dist's installer
  edited them unless told not to, and printing "was simpler and never
  surprises". [ADR-0011](ADR-0011-pairing-and-first-use-over-ssh.md) made
  the ssh install of `irsync pair` follow the same rule.
- Today, when neither the installer's own `PATH` nor the user's login
  shell (`$SHELL -l -i -c 'command -v irsync'`) finds the new `irsync`,
  the installer prints the line to add, naming the file per shell: bash,
  zsh, fish, sh and its kin, nu, csh. It accepts `--no-modify-path` and
  `IRSYNC_NO_MODIFY_PATH` and ignores both.
- Many Linux systems put `~/.local/bin` on `PATH` at login once it
  exists; macOS never does. So a new Mac user always has to edit a file.
- The PowerShell installer (`packaging/installer/irsync-installer.ps1.in`,
  served as `install.ps1`; winget is the other way to install on Windows)
  already adds its folder to the user `PATH` in the registry, and
  `-NoModifyPath` turns that off. On Windows only completion is missing.
  Windows PowerShell 5.1 and PowerShell 7 each have a profile of their
  own, and Windows PowerShell on Windows 10 and 11 runs no profile at all
  until the user allows local scripts.
- The `.deb` and `.rpm` packages (`packaging/nfpm.yaml`) put the
  programs in `/usr/bin`, which is always on `PATH`. The Homebrew
  formula comes from dist, and `.github/workflows/publish-homebrew.yml`
  already adds lines to it ([ADR-0032](ADR-0032-man-pages.md),
  decision 4).
- Both programs use clap 4 with derive (`crates/irsync-cli/src/cli.rs`,
  `crates/fileset`). The `clap_complete` crate, from the clap project,
  writes completion scripts for bash, zsh, fish, PowerShell and elvish
  from the same definitions. They complete commands and flags, and files
  where an argument is a path.
- A sync needs no command word: `irsync SRC DST` is a sync
  ([#62](https://github.com/irsync-dev/irsync/issues/62)), so the top
  level takes both commands and paths.
- Startup files are the user's own. Some are links into a dotfiles
  repository, some are managed by a tool, and some users read every line
  in them.

### Requirements

- Must: after `install.sh` and a new terminal, `irsync` is found and Tab
  completes its commands and flags, on Linux and macOS, in bash and zsh.
- Must: `--no-modify-path` (and `IRSYNC_NO_MODIFY_PATH=1`) leaves every
  startup file as it was, as the flag's name has always promised.
- Must: installing twice adds nothing twice, and `--uninstall` removes
  exactly what the installer added.
- Must: a broken or missing irsync never breaks the user's shell.
- Should: fish works without editing any file of the user's.
- Should: packages give completion too.

### Out of scope

- Completing what only irsync knows at Tab time: config keys, saved
  server names and the names of clients and exports in this machine's
  config. That needs a completer that runs `irsync` on each Tab; it may
  come later.
- Completing anything on a server, its exports or its paths
  (`myserver:pho<Tab>`). Decided against: it would connect to the server
  on every Tab, and hang while the server is out of reach. It is listed
  under "Known limitations" in `book/src/reference/limitations.md`.
- Completion for winget installs: winget runs no step of ours after it
  installs.
- sh, ksh, nu and csh. They keep today's printed advice.

## Options considered

### Option 1: Keep printing the line (today)

- **Good:** never touches a user's file.
- **Bad:** a new Mac user always has a step left, and completion would be
  one more thing to paste. The installer's best guess at the right file
  is printed but not used.

### Option 2: Append the shell code itself to the startup file

What dist's installer did with `env.sh`, but with the lines inline.

- **Good:** one file fewer.
- **Bad:** a completion script is hundreds of lines and changes with each
  release; it would have to be found and replaced inside the user's file.

### Option 3: One line in the startup file that loads a file irsync owns (chosen)

The installer writes `~/.local/share/irsync/shell/irsync.bash` (and
`.zsh`) on each install and adds one guarded line that loads it.

- **Good:** the user's file changes once, by two lines, and they are easy
  to see and to remove. Upgrades rewrite only irsync's own file.
  Uninstall removes two known lines.
- **Bad:** it is still an edit of a user's file. The default flips, so
  every page that says the installer never edits startup files changes.
- **Cost to build:** a `completions` command in each CLI, a few dozen
  lines of `sh` in the installer, its tests, and the book.
- **Cost to reverse:** `--uninstall` already knows how to take it out.

### Option 4: Only ship completion scripts, never touch PATH

- **Good:** no edits.
- **Bad:** bash and zsh in a home directory only load completions from a
  place the user's startup file names, so it does not work without an
  edit either. Fixes only packages.

## Decision

We will take option 3: the shell installer hooks irsync into the login
shell by default, through one line that loads a file irsync owns.

### 1. `irsync completions SHELL` and `fileset completions SHELL`

- A visible command in each program that prints the completion script
  for `bash`, `zsh`, `fish` or `powershell` on stdout, made with `clap_complete`
  from the program's own definitions. Packagers and users of other
  setups can use it too.
- It completes commands, flags, flag values that are a fixed list, and
  file names where an argument is a path. At the top level of `irsync`
  it offers both the commands and files, since a sync needs no command
  word ([#62](https://github.com/irsync-dev/irsync/issues/62)).
- Hidden commands, such as `ssh-setup`, and hidden flags are not
  offered.

### 2. The shell files

On each install, before it runs `irsync setup`, the installer writes,
from the `irsync` and `fileset` it has just placed:

- `~/.local/share/irsync/shell/irsync.bash`: puts `~/.local/bin` at the
  front of `PATH` when it is not on it, then the bash completion for
  both programs.
- `~/.local/share/irsync/shell/irsync.zsh`: the same `PATH` step; adds
  `~/.local/share/irsync/shell/zsh`, which holds `_irsync` and
  `_fileset`, to `fpath`; and when `compinit` has already run
  (`compdef` is defined), registers them at once. It never runs
  `compinit` itself: that is the user's call, and slow.
- For fish, only when it is the login shell, so no `~/.config/fish` is
  made for anyone else: `~/.config/fish/completions/irsync.fish` and
  `fileset.fish` hold the completion, which fish loads on first use, and
  `~/.config/fish/conf.d/irsync.fish` adds `~/.local/bin` to `PATH`.
  fish reads both folders by itself, so no file of the user's changes. A
  file of the same name that the user wrote is left alone.

The files are written each install, so they always match the installed
version, and they say at the top that the installer writes them. When
`completions` fails, the installer warns and writes the `PATH` step
alone.

### 3. The line in the user's startup file

- Which file: the login shell's (`$SHELL`), as the advice today picks
  it. bash: `~/.bashrc` on Linux and FreeBSD, `~/.bash_profile` on
  macOS, where terminals start login shells. zsh: `$ZDOTDIR/.zshrc`, or
  `~/.zshrc` when `ZDOTDIR` is not set. Only that shell; other shells
  keep their printed advice, and the book shows the line for each.
- What: two lines at the end of the file, created when it does not
  exist:

  ```sh
  # Added by the irsync installer; 'irsync-installer.sh --uninstall' removes it.
  [ -f ~/.local/share/irsync/shell/irsync.bash ] && . ~/.local/share/irsync/shell/irsync.bash
  ```

  The test means a removed irsync leaves a shell that still starts.
- When the line is already there, nothing is added. The installer looks
  for the exact line, so a line the user changed counts as theirs and is
  left alone, with a note.
- The file is written in place (`cat >>`), never replaced by a renamed
  copy, so a startup file that is a link keeps pointing where it did.
- The installer says what it added and where, in one line, and that a
  new terminal picks it up.
- When the line went in, the "not on your PATH" advice is not printed.
  For sh, ksh, nu, csh and unknown shells it stays as it is.

### 4. `--no-modify-path` and `--uninstall`

- `--no-modify-path` and `IRSYNC_NO_MODIFY_PATH=1` mean what their
  names say: no startup file is created or changed, fish's `conf.d`
  file included. The files under `~/.local/share/irsync/shell/` and
  fish's completion files are still written. When `~/.local/bin` is not
  on `PATH`, the installer prints the line to add, as it does today; for
  bash and zsh that is now the line that loads irsync's shell file.
- `--uninstall` removes the two lines it added, and the blank line
  before them, wherever it finds the exact pair in `~/.bashrc`,
  `~/.bash_profile` and the zsh file, then the shell files and fish's
  files that start with the installer's first line. A startup file left
  empty was the installer's, and goes. A line the user changed stays, with
  a note naming it.

### 5. `irsync pair` installs the same way

`pair` runs the same installer on the server, so the server's login
shell gets the line too, and `pair` shows the installer's line about it.
`pair` has no flag to turn it off; a user who does not want it runs the
installer by hand on the server with `--no-modify-path`.

### 6. Packages and Windows

- `.deb` and `.rpm`: the completion scripts in
  `/usr/share/bash-completion/completions/`,
  `/usr/share/zsh/vendor-completions/` (Debian) or
  `/usr/share/zsh/site-functions/` (Fedora), and
  `/usr/share/fish/vendor_completions.d/`. No `PATH` change.
- Homebrew: `formula-man-pages.sh`, which `publish-homebrew.yml` runs on
  dist's formula, adds a `generate_completions_from_executable` line for
  each program. brew runs `irsync completions bash` (zsh, fish) at
  install time and puts the scripts where each shell looks.
- The scripts are the same on every CPU, so `build-packages.sh` makes them
  once, with the archive whose programs run on the build machine (CI's is
  x86_64 Linux), and both architectures' packages take them from there.
  It stops when neither archive's programs run.
- The PowerShell installer keeps its `PATH` change, and writes
  `shell\irsync.ps1` beside the programs: the PowerShell completion of
  both, as UTF-8 with a byte order mark, which Windows PowerShell needs.
  It adds a note and a guarded line that loads it to the profile every
  host reads (`$PROFILE.CurrentUserAllHosts`) of Windows PowerShell, and
  of PowerShell 7 when `pwsh` is installed or its profile folder exists.
  A profile keeps its encoding and its line ends. `-NoModifyPath` leaves
  the profiles alone and prints the line; `-Uninstall` takes it out as
  on Unix. When the execution policy lets no profile run, the installer
  says how to allow it, and does not change it: that is the user's
  security choice.

## Consequences

### What gets better

- A new Mac or Linux user types `irsync` in a new terminal and it is
  there, and Tab completes it.
- `--no-modify-path` does what it says instead of nothing.
- Packaged installs get completion too.

### What gets worse, or harder

- The installer touches a file the user owns. Some users will not want
  that and must know about `--no-modify-path`. The installer's header,
  its `--help`, `book/src/introduction.md`,
  `book/src/tutorial/first-sync.md`, `book/src/how-to/pair.md` and
  `book/src/contributing/releasing.md` all say it never edits them, and
  change.
- Every new bash or zsh starts by reading one more file. It holds no
  call to `irsync`, so it costs no process start.
- One more command in each CLI to keep working as the flags change. It
  needs no upkeep of its own: it reads the flags clap already has.

### Risks

- **A startup file managed by a tool** (Home Manager, a dotfiles repo
  with links). The edit goes through the link into the repository, or
  fails on a read-only file. A failed edit only warns, prints the line,
  and the install carries on. The book names `--no-modify-path`.
- **zsh without `compinit`**: `PATH` works, completion does not until
  the user turns it on. The book says how.
- **A clap feature `clap_complete` cannot express**, such as the
  command-or-paths top level. A test runs each script in its shell and
  checks what Tab offers at the top level, after `sync` and after a
  flag.

## Impact

- **Users:** the installer adds a line to the login shell's startup file
  unless given `--no-modify-path`; `--uninstall` removes it. New
  commands `irsync completions SHELL` and `fileset completions SHELL`.
  Packages install completion scripts.
- **Wire protocol:** none.
- **Stored state:** none. New files under `~/.local/share/irsync/shell/`
  and, for fish, under `~/.config/fish/`.
- **Security:** the line sources a file in the user's own home that the
  installer writes; it adds nothing another user could write to.
- **Platforms:** Linux, macOS and FreeBSD through the shell installer;
  Windows through `install.ps1`. winget installs get no completion.
- **Dependencies:** `clap_complete`, MIT or Apache-2.0, from the clap
  project.
- **Performance:** none worth measuring at shell start.
- **Documentation:** the pages named above, the command-line reference
  and the man pages built from it (and the Windows text pages), and
  `CHANGELOG.md` under "Upgrading".

## Implementation

1. `completions` in both CLIs, with `clap_complete` (decision 1).
2. The installer: shell files, the line, `--no-modify-path`,
   `--uninstall`, in both copies of `irsync-installer.sh.in`, with tests
   in `packaging/tests/test_installer.py` (decisions 2 to 5).
3. Packages and Homebrew (decision 6).
4. The book and the man pages.

All four went into one pull request.

### How we will know it works

- Installer tests, with a fake `HOME`: the line goes into the right file
  for bash on Linux and macOS and for zsh with and without `ZDOTDIR`;
  installing twice adds it once; `--no-modify-path` and the variable
  change no startup file; `--uninstall` restores each file exactly; a
  changed line is left alone; a startup file that is a link stays a link.
- A test runs bash and zsh, interactive, with the new line and a bare
  `PATH`, and checks that `command -v irsync` finds `~/.local/bin/irsync`
  and that `complete -p irsync` (bash) or `$_comps[irsync]` (zsh) is set.
- Unit tests that `irsync completions bash|zsh|fish` print a script that
  each shell parses (`bash -n`, `zsh -n`, `fish -n`) and that names no
  hidden command.

### When to revisit

- Users ask for completion of server names or remote paths: the
  follow-up issue for dynamic completion.
- Complaints about the edit: make it a question on the terminal instead
  of a default.

## References

- [#367](https://github.com/irsync-dev/irsync/issues/367): the issue.
- [#62](https://github.com/irsync-dev/irsync/issues/62): a sync without a
  command word.
- [ADR-0032](ADR-0032-man-pages.md): the shell installer, and why it
  stopped editing startup files.
- [ADR-0011](ADR-0011-pairing-and-first-use-over-ssh.md): the ssh install
  and the login-shell `PATH` check.
- [ADR-0046](ADR-0046-irsync-setup-owns-install.md): the installers stay
  small and run `irsync setup`.
- `clap_complete`: https://docs.rs/clap_complete

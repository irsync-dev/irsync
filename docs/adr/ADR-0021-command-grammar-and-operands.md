# ADR-0021: Give every command a noun-verb grammar, name the sync, and use one operand syntax

- **Status:** Accepted
- **Date:** 2026-10-28
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-cli`, `irsync`, `area:client`
- **Issues:** [#31](https://github.com/irsync-dev/irsync/issues/31), [#32](https://github.com/irsync-dev/irsync/issues/32), [#37](https://github.com/irsync-dev/irsync/issues/37), [#62](https://github.com/irsync-dev/irsync/issues/62), [#126](https://github.com/irsync-dev/irsync/issues/126), [#202](https://github.com/irsync-dev/irsync/issues/202), [#253](https://github.com/irsync-dev/irsync/issues/253), [#256](https://github.com/irsync-dev/irsync/issues/256), [#284](https://github.com/irsync-dev/irsync/issues/284), [#293](https://github.com/irsync-dev/irsync/issues/293), [#295](https://github.com/irsync-dev/irsync/issues/295), [#353](https://github.com/irsync-dev/irsync/issues/353), [#395](https://github.com/irsync-dev/irsync/issues/395), [#456](https://github.com/irsync-dev/irsync/issues/456), [#485](https://github.com/irsync-dev/irsync/issues/485), [#519](https://github.com/irsync-dev/irsync/issues/519), [#520](https://github.com/irsync-dev/irsync/issues/520), [#528](https://github.com/irsync-dev/irsync/issues/528), [#786](https://github.com/irsync-dev/irsync/issues/786), [#793](https://github.com/irsync-dev/irsync/issues/793), [#813](https://github.com/irsync-dev/irsync/issues/813)
- **Pull requests:** [#39](https://github.com/irsync-dev/irsync/pull/39), [#56](https://github.com/irsync-dev/irsync/pull/56), [#61](https://github.com/irsync-dev/irsync/pull/61), [#67](https://github.com/irsync-dev/irsync/pull/67), [#83](https://github.com/irsync-dev/irsync/pull/83), [#161](https://github.com/irsync-dev/irsync/pull/161), [#194](https://github.com/irsync-dev/irsync/pull/194), [#197](https://github.com/irsync-dev/irsync/pull/197), [#199](https://github.com/irsync-dev/irsync/pull/199), [#272](https://github.com/irsync-dev/irsync/pull/272), [#280](https://github.com/irsync-dev/irsync/pull/280), [#290](https://github.com/irsync-dev/irsync/pull/290), [#303](https://github.com/irsync-dev/irsync/pull/303), [#333](https://github.com/irsync-dev/irsync/pull/333), [#366](https://github.com/irsync-dev/irsync/pull/366), [#477](https://github.com/irsync-dev/irsync/pull/477), [#486](https://github.com/irsync-dev/irsync/pull/486), [#527](https://github.com/irsync-dev/irsync/pull/527), [#788](https://github.com/irsync-dev/irsync/pull/788), [#802](https://github.com/irsync-dev/irsync/pull/802), [#827](https://github.com/irsync-dev/irsync/pull/827). The first three decisions (the noun-verb grammar, the remote path and single-file sources) predate the project's pull requests.
- **Supersedes:** none

This ADR is written after the fact. It covers the shape of the irsync
command line, as it was decided in six steps between 2026-10-28 and
2026-11-17. Its sources are six design specifications
(`docs/superpowers/specs/2026-10-28-config-cli-design.md`,
`2026-10-28-remote-path-design.md`, `2026-11-13-single-file-design.md`,
`2026-11-16-default-to-list-design.md`,
`2026-11-16-global-verbose-quiet-design.md` and
`2026-11-16-sync-list-commands-design.md` in the same folder) and ruling
R48 of the decision log `docs/IRSYNC_DECISIONS.md`. None of these files
exists any more. Where later work changed a detail, the text says so, and
says what the code does today.

## Summary

Every management command is `irsync NOUN VERB`, and a noun on its own
runs its `list`. The copy has a name, `irsync sync`, and so has the
listing, `irsync list`; the rsync-style line without a command name stays
as shorthand for both. `-v`, `-q`, `--config` and `--passphrase-file`
work before or after any command. A remote operand is `HOST:PATH`, where
`PATH` is an export name, a path under the daemon's home, or an absolute
path, and exports decide access rather than naming. A single file may be
the source, and it lands where rsync would put it. The common reason: a
user who knows rsync and ssh should be able to guess every line.

## Context

By 2026-10-28 the management commands had grown in three grammars.
Exports were bare verbs (`irsync add`, `irsync remove`) that did not say
what they add. Grants were a second pair of bare verbs (`allow`,
`revoke`). Hosts were a noun namespace (`irsync host add`). The three
file flags were declared on every command separately. `revoke` was the
one command whose positionals changed meaning by count.

A remote operand was `HOST:EXPORT/PATH`: the first path component had to
be an export name. `myserver:/srv/photos` was a usage error that told the
user to export the directory under a name. That is rsync's module syntax.
The maintainer had not used it in twenty years and found it clunky; what
he used every day was `host:/path` over ssh. Two journeys drove the
operand design. A backup is a one-liner pushed by hand from shell
history, `irsync -av ~/Documents/ myserver:/backup/myclient/Documents/`,
and should read like the rsync-over-ssh line it replaces. A photo sync is
a short script around one destination, `irsync -av myserver:photos/
~/Photos`, where the short name keeps the script stable if the server
moves its photos.

On 2026-11-13 the maintainer ran `irsync
ubuntu-26.04.1-desktop-amd64.iso myserver:tmp` and got `source … is not
a directory`. Version one refused single-file sources ("directories
only"). Copying one big file is an everyday rsync line, and a big file is
where delta transfer and resume count most. It failed because every
session was "one root directory on each side": the sender refused a root
that was not a directory, the client sent the source's basename as
`Hello.name` for the daemon to join below the remote path, and the result
became a receiving root directory.

On 2026-11-16 three issues were on the table. Two came from a study
user's feedback, filed late on 2026-11-15 (UTC); the third was the
maintainer's own proposal, filed on 2026-11-16.
[#32](https://github.com/irsync-dev/irsync/issues/32): a user typed
`irsync id` and got a help page, then `irsync id list` and got
"unrecognized subcommand", because every other noun had `list`.
[#31](https://github.com/irsync-dev/irsync/issues/31): `irsync -v id
show` answered "neither source nor destination is remote", `irsync -v
gc` asked for `<SRC>... <DEST>`, and `irsync id show -v` said
"unexpected argument '-v'". `--config` was defined three times and
`--passphrase-file` five times, and neither worked before a command.
[#62](https://github.com/irsync-dev/irsync/issues/62): the main
operation had no name. It was whatever was not one of the nine named
commands, so a future command could take over a spelling that scripts
used.

There were no users yet at any of these points. None of the decisions
keeps compatibility with an older command, file layout or protocol
version.

### Requirements

- Must: every management command is `irsync NOUN VERB ...`, with the same
  verbs for every noun. No positional changes meaning by count.
- Must: everything the old commands did, the new ones do: the same
  validation, atomic writes, kept comments, and the daemon's read of the
  config on each connection.
- Must: a bare noun only lists. It never changes exports, grants or
  hosts.
- Must: no command line that worked before a change stops working or
  prints something else, unless the change says so. An rsync-style line
  keeps its meaning; a sync whose path is named like a command keeps
  working where it worked (`irsync -a myserver:photos/ config` stays a
  pull into `config`).
- Must: a flag before a command is never dropped without a word.
  `irsync -a gc` fails; it does not run `gc`.
- Must: no command given `--passphrase-file` writes an unencrypted key.
- Must: one spelling, `HOST:PATH`, for an export name, a path under the
  daemon's home and an absolute path, with one resolution order.
- Must: fail closed. Nothing outside an export is reachable, a daemon
  with no exports serves nothing, and a peer that may not use a path
  learns nothing about the server's layout.
- Must: a single file lands where rsync puts it, in both directions, and
  uses the normal machinery: delta transfer, `.part` files, `--inplace`,
  `--append`, `-c`, `-u`, `--dry-run`, `-i`, the metadata flags,
  progress and resume.
- Must: a single-file copy never deletes, renames or rewrites another
  entry of the destination directory, and never places a file outside
  the export or follows a symlink out of it.
- Must: no silent fallback. A peer too old for single files gets a clear
  error, never a directory-shaped copy of the wrong thing.
- Must: both spellings of the sync and of the listing run the same code,
  by construction.
- Should: the help pages show what exists: `list`, `sync` and the global
  flags appear in `--help`.

### Out of scope

- The config file, its tables and `irsync config`:
  [ADR-0003](ADR-0003-zero-config-single-config-file.md). It also holds
  the split of `[hosts]` into servers and clients, which renamed the
  `host` noun of this ADR.
- Who may connect, what a grant means, `all_exports`, `all_paths` and
  automatic exports:
  [ADR-0002](ADR-0002-peer-identity-and-grants.md).
- What a sync prints, and what `-v` shows during one:
  [ADR-0004](ADR-0004-cli-output-and-progress.md).
- The `Hello` message as a whole and the options it carries:
  [ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md).
- How the receiver keeps writes inside the destination:
  [ADR-0014](ADR-0014-receiver-write-containment.md).
- `irsync pair`: [ADR-0011](ADR-0011-pairing-and-first-use-over-ssh.md).
  `irsync remote`: [ADR-0037](ADR-0037-admin-service.md). `irsync man`:
  [ADR-0032](ADR-0032-man-pages.md).
- The move of the command line into the `irsync-cli` crate:
  [ADR-0038](ADR-0038-one-job-per-crate.md).
- Non-goals named at the time, and still true: both operands remote,
  `rsync://` URLs, `~user/path`, local-to-local copies, several sources
  on a pull, `--mkpath`, named destinations or saved flag sets in irsync
  ("the shell owns those"), a built-in export over `/` or the home
  directory, making other sync flags work before a command
  (`irsync -n gc`), and a shorter `irsync --help`.

## Options considered

### The grammar of the management commands (2026-10-28)

#### Option 1: Noun first (`irsync host add`)

- **Good:** `irsync host --help` shows everything about hosts. A noun can
  grow verbs of its own later (`export index` and `host ping` were the
  examples). No plural problem.
- **Bad:** Every old spelling goes.
- **Cost to build / to reverse:** Not recorded at the time.

#### Option 2: Verb first (`irsync add host`)

- **Good:** Not recorded at the time.
- **Bad:** Weaker help discoverability, no room for noun-specific verbs,
  and the plural problem of `list hosts`.

Also weighed and lost: `allow` / `revoke` as the words for grants
(`grant add` / `grant remove` won, for one set of verbs); `export index`
as the name for indexing an export (rejected the same day as ambiguous
between exporting an index and indexing an export; `export update` was
used instead); aliases for the old spellings (rejected: removed
outright); migrating or silently accepting old-layout files (rejected:
an error that names the new location).

### A noun on its own (2026-11-16, [#32](https://github.com/irsync-dev/irsync/issues/32))

1. **A real `list` command for `id`, and an optional subcommand on each
   noun that falls back to `list`.** Chosen. `list` shows up in
   `--help`, the parser's own errors stay correct, and `show` is not
   touched.
2. **A hidden flag on `show`**, with `list` mapped onto it. Rejected:
   `list` is to stay separate from `show`.
3. **Rewrite the arguments before parsing** (`irsync id` becomes
   `irsync id list`). Rejected: the default is invisible in `--help`,
   and usage errors would name a command the user did not type.

### Flags on every command (2026-11-16, [#31](https://github.com/irsync-dev/irsync/issues/31))

1. **Drop clap's `args_conflicts_with_subcommands` and make the flags
   global on the top-level command.** Chosen. The parser does the work,
   the flags show in every `--help`, and there is one definition. It was
   checked with a throwaway test against clap 4.6.7: every form in the
   goals parsed, and a path named like a command was still a path once
   another path or a sync had started (`irsync src gc`, `irsync -a
   host:photos/ config`). The cost: the parser no longer rejects sync
   flags given with a command, so irsync checks that itself.
2. **Keep the setting and move leading `-v`/`-q` behind the command
   before parsing.** Rejected: hand-written argument handling that the
   parser can do itself, and errors would describe a line the user did
   not type.
3. **Two parsers**, one for a sync and one for the commands, chosen by
   looking at the arguments first. Rejected: it touches help, version
   output and many tests, too much for the issue.

Marking the flags global while keeping the setting does not work: clap
stops looking for a command once it has seen any flag, global or not.

### Naming the sync and the listing (2026-11-17, [#62](https://github.com/irsync-dev/irsync/issues/62))

1. **Real subcommands, then one form at parse time.** Chosen. `sync` and
   `list` are ordinary clap subcommands, so they appear in help. Right
   after parsing, the short forms are rewritten into the long ones. The
   maintainer set the direction: short into long, so the named commands
   are the real ones and the rsync-style forms are shorthand.
2. **Real subcommands, dispatched separately next to the existing
   no-command branch.** Rejected: two paths into the same code that can
   drift.
3. **Strip the word `sync` from the arguments before clap sees it.**
   Rejected: the commands would never show in `--help`.

The issue also offered guessing whether `sync` is a path. Rejected: less
predictable, and the other command names do not do it either.

### A command on its own, again (2026-12-14, [#519](https://github.com/irsync-dev/irsync/issues/519))

1. **Help for every command that needs more words.** Chosen by the
   maintainer. One rule, and no command runs something the user did not
   name.
2. **A default action everywhere, with a note that says which one ran.**
   Rejected: a bare `remote HOST` or `pair` has no harmless default, so
   the rule would still have exceptions; and a failing default (a config
   the mode check refuses) hides that a command ran at all.

### Short names for the verbs (2026-12-15)

1. **Aliases that clap knows and shows.** Chosen. `--help` prints
   `[alias: ls]` by itself, the parser and its errors handle both
   words, and `fileset ls` already works this way.
2. **Hidden aliases.** Rejected: the maintainer wants them documented.
3. **Rewrite the words before parsing** (`ls` becomes `list`).
   Rejected: hand-written argument handling that the parser can do
   itself, and errors would name a word the user did not type.

### Remote paths and single files

Not recorded at the time as competing options. The decisions below name
the choices that were weighed inside each design.

## Decision

### 1. Three nouns, three verbs (2026-10-28)

We will spell every management command `irsync NOUN VERB`, with the
nouns `host`, `export` and `grant` and the verbs `add`, `remove` and
`list`:

```sh
irsync host   add ALIAS ID [flags]    irsync host   remove ALIAS        irsync host   list
irsync export add NAME:PATH | PATH    irsync export remove NAME         irsync export list
irsync grant  add EXPORT|all WHO      irsync grant  remove EXPORT|all WHO|all
irsync grant  list [EXPORT | WHO]
```

The maintainer's decisions: noun first; `grant add` and `grant remove`
as the words; and config tables that match the commands, with exports
under `[exports.NAME]`, hosts under `[hosts.ALIAS]`, and the grants for
every export in a table called `[all]`, the word the command line uses.
The file side of this is in
[ADR-0003](ADR-0003-zero-config-single-config-file.md).

The designer's calls, recorded as open to change:

- `grant remove` always takes two positionals. `grant remove all WHO`
  replaces the old one-argument `revoke WHO`; `grant remove photos all`
  empties one export's grants; `grant remove all all` empties them all.
  Nothing to remove is an error naming what was looked for.
- `grant list` exists in three forms: every grant; one export's grants;
  and, for an argument that resolves to a peer, one line per export that
  peer may reach, marked `(all)` when inherited and `(read_only export)`
  when a read-write grant is capped. When an export and an alias share a
  name, the export wins. An argument that is none of the three is an
  error naming all three.
- `all` stays reserved as an export name, refused by `export add` and by
  the parser with one message, because the command keyword needs it.
  `rw` and `ro` stop being reserved.
- `host add` refuses the aliases `all` and `*`: neither could ever be
  granted. `grant add` with a `WHO` of `all` or `*` is an error: there
  is no open access.
- The file flags are accepted anywhere after the noun, not before it.
  (Decision 4 lifted that limit.)
- `host list` and `export list` print the matching section of `show`
  line for line, and every grant line of `grant list` appears verbatim
  in `show`, so a grant is spelled one way wherever it is printed.
- Old spellings are removed, not aliased. An old-layout file is an error
  that names the file, the line and the new location; it never parses as
  an empty one.
- `export add` and `host add` write only the keys their flags set.
- Exit codes: 0 on success, 1 on any error.

The same day, the nouns were finished. `index --daemon` became `export
update`. `daemon --show-id` was removed and `id` became a noun: `irsync
id show [--daemon|--all]`. `keygen` became `irsync id generate [--daemon
| --out PATH]`. A command that edits `irsync.toml` (`config set`) was a
non-goal of this design and arrived with the single config file, also
that day.

Left to the builder: how the flags are declared in clap, the module
layout, the exact text of the `show` and `list` blocks, how the "where
it moved" messages are made, and the order of the `grant list WHO`
lines.

### 2. One remote-path syntax; exports become the access boundary (2026-10-28)

We will accept `HOST:PATH`, send `PATH` to the daemon as typed, and let
the daemon resolve it. An operand is remote when a `:` appears before
any `/` (rsync's rule); a local path with a colon is written `./a:b`.
The client strips a trailing `/` and sets `contents_only`. A lone `/` is
kept: `myserver:/` is the root of the daemon's file system, not its home
(the designer's call, after the reviewer asked). The client no longer
splits off an export name and no longer rejects a leading `/`.

The daemon resolves `PATH` in this order:

1. **Short name.** A relative `PATH` whose first component names an
   export: the export's directory plus the rest.
2. **Home-relative.** Any other relative `PATH`, including empty, `~`
   and `~/x`: the home directory of the account the daemon runs as
   (`$HOME` of the daemon process, else the account's passwd entry).
3. **Absolute.** `PATH` starts with `/`: that path.

Resolution is lexical. `.` components are dropped; a `..` component or
a NUL byte is refused (`BAD_PATH`). Symlinks are not resolved at this
step. The design also refused an empty component (`a//b`); the code
today drops it, as it drops `.`.

The resolved path must lie inside an exported directory the peer has a
grant for. Among several such exports the one with the longest path
governs. Between exports with the same path, the one a short name named
wins, then the peer's best effective access, read-write over read-only.
The chosen export is the session's root and its index is the one used,
exactly as if the client had named the export.

**Amended at the branch review, 2026-10-28.** The first text let an
ungranted inner export shadow a granted outer one. That revealed where
the inner export sat and protected nothing. Now exports the peer may not
use take no part in the choice: a grant on an outer export reaches
everything below it, an ungranted or `read_only` inner export included,
and the reply for a path never depends on where ungranted exports sit.

With exports `photos = /srv/photos` and `backup = /backup`:

| Operand | Resolves to | Export |
| --- | --- | --- |
| `myserver:photos/2024` | `/srv/photos/2024` | photos |
| `myserver:/srv/photos/2024` | `/srv/photos/2024` | photos |
| `myserver:/backup/myclient` | `/backup/myclient` | backup |
| `myserver:Pictures` | `Pictures` under the daemon's home | none unless the home is exported |
| `myserver:` (as an operand of a copy) | the daemon's home | none unless the home is exported |
| `myserver:/etc` | `/etc` | none |

Opening more is explicit: `irsync export add home:~` exports the home
directory, `irsync export add root:/` everything the daemon's account
can reach.

**The trailing-slash rule moves to the daemon.** The client used to
append the source's basename to the remote path before sending. Under
the new order that would turn `irsync -av ~/photos myserver:` into a
request for the export named `photos`. So `Hello` carries `PATH` as
typed plus a separate `name`, the basename to append once the path is
resolved; it is empty when the source had a trailing slash or the daemon
sends. (The designer's call; the reviewer found the collision.)

**One answer for every refusal.** A path outside every export, inside an
export the peer has no grant for, or missing gets the same reply:
`UNAUTHORIZED`, "no access to PATH" with the path as typed. Only a peer
that may use the containing export learns that a path is invalid
(`BAD_PATH`) or that the export is read-only for it (`READ_ONLY`).
`NO_SUCH_EXPORT` had no use left and was removed. The client's hint can
no longer name the export. It says the daemon rejected this client's key
for `HOST:PATH`, prints the client's id, and names what to run on the
daemon's machine: `irsync grant list ID`, `irsync grant add EXPORT ID`
and `irsync export add NAME:PATH`. Both signals get that message: the
close a key with no grants receives before `Hello`, and the refusal of a
`Hello`.

**A single remote operand is a listing.** `irsync HOST:` prints the
exports this client may reach, sorted by name, one `NAME PATH ACCESS`
line each, `ACCESS` being `rw` or `ro` with `read_only` applied. Only
exports the peer has a grant for appear. The real path is shown because
the client needs it for the absolute form. It is the client-side
counterpart of `irsync grant list WHO`. `irsync HOST:PATH` with a
non-empty path prints that directory as a dry-run pull does, and writes
nothing: the listing runs the dry-run pull against an empty temporary
directory, with the index under it, both removed at the end (the
designer's call). A single local operand stays a usage error.

**Protocol.** `Hello` lost `export`, kept `path` and `contents_only`,
and gained `name`. The export listing got a request and a reply.
`PROTOCOL_VERSION` became 2.

Left to the builder: the wire shape of the export listing, how the
daemon finds its home, where the lexical normalization lives, and
whether the resolved export is logged at `info`.

### 3. A single file may be the source (2026-11-13; was R48 in `IRSYNC_DECISIONS.md`)

We will accept a single file as the source of a copy, in both
directions, placed by rsync's rules. This removed the version-one limit
"single-file sources are refused in v1 (directories only)" (§2.3 of the
decision log). `T` is the destination as typed:

| Command | `T` is a directory | `T` doesn't exist | `T` is a file |
| --- | --- | --- | --- |
| `irsync f.iso myserver:T` | `T/f.iso` | a file named `T` | `T` is updated |
| `irsync f.iso myserver:T/` | `T/f.iso` | directory `T` is created, then `T/f.iso` | error |
| `irsync myserver:dir/f.iso L` | `L/f.iso` | a file named `L` | `L` is updated |
| `irsync myserver:dir/f.iso L/` | `L/f.iso` | directory `L` is created, then `L/f.iso` | error |

The maintainer decided the placement rules and the automatic-export
rule. The rest were the designer's calls, most of them "as rsync does":

- Several sources on a push may mix files and directories. The
  destination is then always a directory, and each file lands under its
  own name.
- `irsync myserver:dir/f.iso` with no destination lists that one file.
- A trailing slash on a file source is an error.
- `--delete`, `--delete-excluded` and `--max-delete` are accepted and do
  nothing for one file.
- `--include` and `--exclude` match the file's name. An excluded single
  file is not copied; the run exits 0.
- A source that is a symlink or a special file is handled as the same
  entry would be inside a directory copy: a link with `-l`/`-a`, a
  device or special file with `-D`/`-a`, skipped with a notice
  otherwise. A source symlink is never followed. (A push still follows a
  symlinked root *directory*; that did not change.)
- Missing parents of the destination are handled as for a directory
  destination. A dry run creates nothing.
- `.part` files, or `--partial-dir`, go next to the final file.

Who decides placement follows from who can see what. Only the receiving
side can see what `T` is; only the sending side knows the source is a
file. The design left the internal shape to the builder, with two routes
named: the file's parent as the session root with a one-entry listing,
or a session whose root is the file itself. The build settled it in nine
rulings, each recorded with its cost if wrong:

- **The receiver's name goes on the wire.** `single_file` marks the
  session and `name` is one component. On a push the daemon picks the
  name the file gets (`T` itself when `T` is new) and returns it in
  `HelloAck.single_name`; the sender maps its own name to it. Why: only
  the receiver can see what `T` is, and the file can be renamed. Cost if
  wrong: a protocol change. `PROTOCOL_VERSION` went from 3 to 4 with no
  compatibility path, so an older peer gets the version error, never a
  directory-shaped copy.
- **The holding directory is the session root.** The listing has one
  entry, the file, and the planner never deletes or restamps the root.
  Why: the receiver's safety checks, index and resume work unchanged,
  and no sibling can be touched. The session key includes the name, so a
  rerun resumes and never collides with a directory session at the same
  place. Cost if wrong: a second kind of root in the engine.
- **A pull probes first.** Without a trailing slash the client sends a
  `probe` Hello and gets `PathInfo` (`MISSING`, `DIRECTORY` or `FILE`)
  or an `Error`. Nothing local is created until the answer is `FILE`. A
  remote symlink as the last component is `FILE` and is pulled as a
  link; a missing remote file is an error. Cost if wrong: one extra
  connection per pull, and people who expect a followed directory link
  get a link.
- **An automatic export covers the parent.** A file push to a missing
  `T` exports `T`'s parent, which must exist, and creates nothing. The
  client gets lasting read-write access to the whole parent. The
  maintainer chose this knowing what it costs. Cost if wrong: a wider
  grant than the one file.
- **Both sides check the path above the file.** A symlinked or
  non-directory parent fails a push or pull, and a probe answers
  `MISSING` for it, before anything below it is looked at, so neither
  leaks what exists outside an export.
- **The daemon does not follow a symlink at `T`.** A symlink to a file,
  or a dangling one, is replaced by the file. A symlink to a directory
  is refused (`BAD_PATH`, "is a symlink to a directory"): replacing the
  link would surprise a user who meant the directory, and writing
  through it could reach outside the export. Cost if wrong: a user must
  name the real directory instead of the link.
- **No directory is ever replaced by a file.** An empty directory at
  `T/f.iso` fails, where rsync replaces it. Cost if wrong: one rsync
  divergence.
- **A lone `f.iso/` source exits 1**, as every "all sources failed" run
  does; with other sources the run exits 23.
- **`--delete` does nothing for one file.** Several sources with
  `--delete` can still delete what an earlier source copied, because
  each source is its own session. rsync merges the sources into one list
  and does not. This is a known limitation, listed in
  `book/src/reference/limitations.md`; the same already happened with
  `a/ b/`.

### 4. A noun on its own runs `list` (2026-11-16, [#32](https://github.com/irsync-dev/irsync/issues/32), [#39](https://github.com/irsync-dev/irsync/pull/39); replaced by decision 7)

We will run `list` when `id`, `host`, `export` or `grant` is given
with no subcommand, and add `irsync id list`. `irsync id show` keeps its
behaviour and output.

`id list` prints the client identity, and the daemon identity when one
exists, each under a `client:` or `daemon:` label. A machine without a
daemon identity prints only the `client:` block and exits 0.

The designer's calls, marked "not yet confirmed" in the design and built
as written:

- The blocks are the ones `show -a` prints, from the same code.
- No stderr note about the daemon identity.
- A missing client identity is created, as `show` and a sync do;
  otherwise `irsync id` on a fresh machine would print nothing. A
  missing daemon identity is never created.
- `irsync config` alone runs its `list` too, or it would be the only
  noun that still printed help.
- Options of `list` itself, such as a grant target, need `list` typed
  out.
- `irsync NOUN --help` still prints the help page.

### 5. `-v`, `-q`, `--config` and `--passphrase-file` on every command (2026-11-16, [#31](https://github.com/irsync-dev/irsync/issues/31), [#61](https://github.com/irsync-dev/irsync/pull/61))

We will accept these four flags before the command, after it, and after
a nested command (`irsync -v gc`, `irsync gc -v`, `irsync id -v show`,
`irsync id show -vv`), each defined once. The design began with `-v` and
`-q`; `--config` and then `--passphrase-file` joined in the same
discussion.

One rule for what they mean, the one a sync already followed:

- `-v` turns on the command's own extra output. A command with nothing
  extra to say shows nothing more.
- `-vv` and up raise the log level: `-vv` info, `-vvv` debug, `-vvvv`
  trace, `-vvvvv` trace plus every protocol message.
- `-q` logs errors only and drops summaries. `-v` with `-q` is accepted
  everywhere and `-q` wins (the designer's call; four commands used to
  reject the pair).
- `RUST_LOG` still overrides the level.

| Command | `-v` | `-vv` and up | `-q` |
| --- | --- | --- | --- |
| sync, listing | as before | as before | as before |
| `daemon` | nothing extra | log level | errors only |
| `gc`, `index`, `export update` | nothing extra (changed: it used to give info logs) | log level, `-vv` is info | errors only, no summary |
| `id`, `host`, `export`, `grant`, `config`, `show`, `ssh-setup` | nothing extra | logging is turned on at that level | accepted, nothing to quiet |

The management commands did not set up logging before. They started to,
at warning level, so they may print a warning they used to drop.

After parsing, when a command was given, any sync flag set on the
command line is an error that names the flag and the command: `-a is a
sync option and cannot be used with 'gc'`. It exits 2.

**`id generate --passphrase-file` encrypts.** The new private key is
written in OpenSSH's encrypted format, so the same flag and file unlock
it afterwards. The passphrase is the first line of the file. Its line
ending is stripped, LF or CR+LF, so a file copied from the other kind of
system gives the same passphrase; nothing else is trimmed. One function
reads the file for unlocking and for generating. A file that cannot be
read, or whose first line is empty, is an error (`passphrase file PATH
is empty`); no key is written, and with `--force` the old key is not
removed. The designer's reason: an empty passphrase would look like
protection and give none. Without the flag the key is unencrypted, even
when `IRSYNC_PASSPHRASE` is set: the variable is often set to unlock
another key.

**No key generated on the side with `--passphrase-file`.** A sync, a
listing, `id show`, `id list`, `show` and the daemon's first start used
to generate a missing key, unencrypted. With the flag they fail instead,
write nothing, and name `irsync id generate --passphrase-file PATH`
(`--daemon` for the daemon's key). The reason: someone who passes a
passphrase expects a protected key. It applies only when no key serves;
an existing key, or `~/.ssh/id_ed25519` for a client without an irsync
key, is loaded as before. Only the flag triggers it, not
`IRSYNC_PASSPHRASE`. Non-goals: encrypting keys generated on the side,
encrypting with the variable or a prompt, and changing the passphrase of
an existing key.

**Behaviour that changed on purpose:** `gc -v`, `index -v` and `export
update -v` no longer show info logs (`-vv` does). `irsync -v gc
host:path` used to sync a local directory called `gc`; it now runs `gc`
and fails on the extra argument, and the directory is written `./gc`.
`--passphrase-file` is accepted and ignored by commands that load no
key.

**Found in the whole-branch review, and fixed on the branch:**

- A flag between a sync's paths. Once a flag ends the run of paths, clap
  looks for a command again, so `irsync host:photos/ -v gc` ran `gc`.
  Now a line whose first operand is a path is read as a sync: when the
  first parse finds a command but paths were given, the line is parsed
  again with `args_conflicts_with_subcommands` on.
- `export add` generates the daemon's key too, and ignored the flag. It
  now unlocks an encrypted daemon key and refuses to generate a missing
  one.
- `ssh-setup` run by hand with the flag refuses in the same way. The
  client never passes the flag on, so ssh onboarding is unchanged.
- `daemon` checked for the key after taking its lock, so a refusal left
  a lock file. It now checks first and writes nothing.
- `show` reads both keys. With the flag it fails when the daemon's key
  is missing, also on a client-only machine, and names `id generate
  --daemon`. Left as it is and documented.
- An empty passphrase is refused by the function that writes the key,
  not only by `id generate`.

Known leftovers, message quality only: when a line has a path first and
neither reading parses (`irsync h:x -v gc --bogus`), the error shown is
the command's; and some identity errors print the system error text
twice.

### 6. `irsync sync` and `irsync list` (2026-11-17, [#62](https://github.com/irsync-dev/irsync/issues/62), [#67](https://github.com/irsync-dev/irsync/pull/67))

We will name the copy `irsync sync` and the listing `irsync list`, and
keep the rsync-style forms, unchanged and not deprecated: anyone
replacing `rsync` with `irsync` keeps working. The docs call the short
form the rsync-compatible shorthand, not legacy.

- `sync` takes exactly the options and operands of the rsync-style form.
  Output, exit codes and resume are identical.
- `list` takes one operand: `HOST`, `HOST:` or `HOST:PATH`. The colon
  is optional because the operand is always remote.
- `irsync --help` keeps every transfer option at the top level and gains
  `sync` and `list` in its command list.
- A command name is recognised only as the first argument. A local path
  named like a command is written `./sync`. This was already true of the
  nine existing names; the docs state the rule once, for all.
  Since 2026-12-17 the docs recommend `irsync sync` first instead
  ([#793](https://github.com/irsync-dev/irsync/issues/793)):
  `irsync sync -a ls nas:photos/` reads every name after `sync` as a
  path, also the name of a command added later. `./ls` still works. When
  a sync option comes before a command name and the current folder has a
  file or folder of that name, the error adds a hint with that form. So
  does the error of a command that fails to parse, without such an
  option, when the line with `sync` first would push local paths that
  all exist ([#813](https://github.com/irsync-dev/irsync/issues/813)):
  `irsync server nas:photos/` next to a folder `server`, but not the typo
  `irsync server lsit`.
- Right after parsing, the short forms are rewritten into the long ones:
  an rsync-style sync becomes `Command::Sync`, a one-remote-operand call
  (and `sync HOST:...` with one operand) becomes `Command::List`, and a
  bare `HOST` given to `list` becomes `HOST:`. The program only ever
  sees the long forms. The include/exclude order is read from whichever
  level held the options.
- `irsync sync localdir`, and `irsync list` with no operand or two, are
  usage errors.

### 7. A command on its own prints help; `id` gets `add`, `set` and `remove` (2026-12-14, [#519](https://github.com/irsync-dev/irsync/issues/519))

This replaces decision 4. A command that needs more words, typed
alone, prints a short help with examples and exits 2: the nouns
`server`, `client`, `export`, `grant`, `id` and `config`, `remote`,
`remote SERVER` and the remote nouns, `index` and `pair`. A file flag
(`irsync client --config C`) is no verb: still the help. `daemon`, `gc`
and `show` need no more words and run.

`irsync` alone prints its own short help, the command list and a few
examples, not the sync options of `--help`. A lone first word that is no
command and no existing path, made of letters, digits, `-` and `_`
(`irsync bogus`), is reported as `unrecognized command`, with the same
short help. Anything that looks like a path (`./bogus`, `.`) is still a
sync that lacks its destination.

`id` reads like the other nouns:

- `id list` prints one line per identity, `client ID` then `daemon ID`,
  and makes no key (it used to make the client's).
- `id add [-f] [NAME]` makes one: `client` by default, or `daemon`.
  Other names are refused for now. It refuses an identity that exists,
  also when that is the user's ssh key, without `-f`.
- `id set NAME KEYFILE` copies a private key into place. The issue asked
  for `id set NAME ENDPOINTID`, but an EndpointId is only the public half
  of a key: nothing can be set from it. The file is copied byte for byte,
  so an encrypted key stays encrypted.
- `id remove -f NAME` deletes the key and its `.pub`; without `-f` it
  only says what it would delete. It never deletes the ssh key.
- `id show` and `id generate` stay as hidden commands, so scripts and
  the stress harness that read their output keep working. `--out` is on
  `generate` only.

The help is built by clap itself: in `Args::try_parse_from`, a group
parsed without its subcommand is parsed again, alone, as a copy of that
subcommand with `arg_required_else_help`, which gives clap's own help
error. The messages that name `id show --daemon` after a failed dial
still do; that command still works.

### 8. `ls` and `rm` everywhere; `config unset` becomes `config remove` (2026-12-15, [#786](https://github.com/irsync-dev/irsync/issues/786))

The maintainer wants the verbs to be consistent: what
works after one command works after every command. Until now only
`fileset` took `ls`, nothing took `rm`, and `config` alone said `unset`
where every other noun says `remove`.

- Every `list` has the alias `ls`: after `server`, `client`, `export`,
  `grant`, `id` and `config`, after the same nouns under `irsync remote
  SERVER` (which has no `server` or `id`), and at the top level
  (`irsync ls HOST:PATH`). `fileset ls` stays.
- Every `remove` has the alias `rm`, after the same nouns. The remote
  `config` has no `remove`, so it has no `rm`.
- `config unset` is renamed `config remove`, with the aliases `rm` and
  `unset`, the word `git config` uses. This departs from
  decision 1, "old spellings are removed, not aliased", for this one word.
- An alias is the same command: the same options, output, exit codes and
  checks. `id rm` still needs `-f`. Messages name the full word, so
  `config unset` reports as `config remove`.
- Aliases are documented. `--help` shows them, and the book states the
  rule once in `management.md` and `command-line.md`, which the man
  pages are built from. Examples use the full words.
- A local path named `ls` is written `./ls` when it comes first, the
  rule of decision 6. Before, `irsync ls HOST:PATH` pushed that file.
  The docs now recommend `irsync sync ls HOST:PATH` (see decision 6);
  `irsync ls HOST:PATH` is a valid listing, so it gets no hint.
- No other verb gets an alias.

A test walks the command tree and fails when a `list` lacks `ls` or a
`remove` lacks `rm`, so a new noun cannot forget them. Others check that
each alias parses to the same command as its full word.

### What is true now

Decisions 1 to 3, 5, 6 and 8 stand; decision 7 replaced decision 4. Later work changed these details; the code and
the book are the reference.

- **The nouns.** `host` was split into `server` (a daemon this machine
  connects to) and `client` (a machine the daemon lets in) on 2026-11-24
  ([#202](https://github.com/irsync-dev/irsync/issues/202),
  [#272](https://github.com/irsync-dev/irsync/pull/272); see
  [ADR-0003](ADR-0003-zero-config-single-config-file.md)). Before that,
  `host rename` was added
  ([#37](https://github.com/irsync-dev/irsync/issues/37),
  [#56](https://github.com/irsync-dev/irsync/pull/56)); today `server`,
  `client` and `export` have `rename`, and `client` and `export` have
  `set`. The `Command` enum in `crates/irsync-cli/src/cli.rs` holds
  `sync`, `list`, `daemon`, `gc`, `index`, `server`, `client`,
  `export`, `grant`, `id`, `config`, `pair`, `show`, `man` and
  `remote`, plus two that help does not show, `ssh-setup` and
  `verify-signature`. `irsync remote SERVER` puts the same nouns in front of a
  server ([ADR-0037](ADR-0037-admin-service.md)).
- **`[all]` is gone.** The grants for every export moved onto the client
  entry as `all_exports`, next to `all_paths` and `admin`
  ([#284](https://github.com/irsync-dev/irsync/issues/284),
  [#290](https://github.com/irsync-dev/irsync/pull/290); see
  [ADR-0002](ADR-0002-peer-identity-and-grants.md)). `grant add all` is
  now refused with a hint to `irsync client set`. `grant remove all WHO`
  and `grant remove EXPORT all` remain. `grant list WHO` marks
  `(all_exports)` where it marked `(all)`. `all` is still a reserved
  export name; the reserved words are listed in
  `book/src/reference/management.md`.
- **The command-line clean-up of 2026-11-26**
  ([#303](https://github.com/irsync-dev/irsync/pull/303), part of
  [#293](https://github.com/irsync-dev/irsync/issues/293)): every
  command-line mistake exits 2; `export add --ro` became `--read-only`,
  so it no longer shares a name with `grant add --ro`; `export add`
  creates or updates, like the other `add` commands (it used to refuse
  an existing name); `irsync export update` became `irsync index
  --export NAME|all`; `--identity` became the fifth flag every command
  takes; `-q` now quiets the management commands, where decision 5 had
  "nothing to quiet"; and `list` got flags of its own, so `irsync HOST:`
  refuses a sync-only flag (`… is a sync option and cannot be used with
  a listing`).
- **The separate file flags.** `--hosts` and `--exports` went when the
  split files did; `--config` is the one file flag.
- **Short names need a grant.** Decision 2 read the first component as
  an export name "whether or not the peer may use the export". The path
  review ([#126](https://github.com/irsync-dev/irsync/issues/126),
  [#194](https://github.com/irsync-dev/irsync/pull/194)) found that a
  client reaching the home through another export could so tell that an
  export of that name existed.
  [#197](https://github.com/irsync-dev/irsync/pull/197) made a name
  count only if the client may use that export's directory, and
  [#199](https://github.com/irsync-dev/irsync/pull/199) narrowed it to a
  grant on that export (or `all_exports`). Any other export's name is
  read as a folder under the home, as if the export were not there.
- **A symlink at `T`.** The same review changed the sixth single-file
  ruling. The daemon looks at `T` from the export's directory, with no
  symlink followed on the way
  ([#194](https://github.com/irsync-dev/irsync/pull/194)), and works out
  where a link leads only inside the export
  ([#197](https://github.com/irsync-dev/irsync/pull/197)). A link to a
  file there, or to a name that is not there, is still replaced; a link
  to a directory there is still refused. A link with an absolute target,
  one that leads out of the export, or one that leads through another
  symlink is refused as "is a symlink the daemon does not follow",
  whatever it leads to. Before, such a link was replaced when it led to
  a file, and the answer told a client something about paths outside the
  export.
- **A single-file session takes only its one file.** The receiver
  planned every entry a sender listed, so a sender could place extra
  entries in the holding directory.
  [#161](https://github.com/irsync-dev/irsync/pull/161) made the
  receiver refuse every entry but the session's file.
- **Nested exports by identity.** On a volume that ignores case, another
  spelling of an inner export's path got around its rules
  ([#295](https://github.com/irsync-dev/irsync/issues/295)). The daemon
  now compares directories by identity
  ([#333](https://github.com/irsync-dev/irsync/pull/333)), and matches a
  Windows short name to its export
  ([#395](https://github.com/irsync-dev/irsync/issues/395),
  [#486](https://github.com/irsync-dev/irsync/pull/486)). A path that
  reaches another granted export is refused with "ask for it by that
  export". The rule "the longest path wins" still decides between
  exports the client may use.
- **The listing.** `irsync HOST:PATH` lists the top level only, each
  directory with a trailing `/`, and the whole tree with `-r`, as rsync
  does ([#520](https://github.com/irsync-dev/irsync/issues/520),
  [#527](https://github.com/irsync-dev/irsync/pull/527)). It is still a
  dry-run pull into a temporary directory. `irsync HOST:` with nothing
  to show says on stderr that it connected and that the server shares no
  exports with this client
  ([#353](https://github.com/irsync-dev/irsync/issues/353),
  [#366](https://github.com/irsync-dev/irsync/pull/366)). A refused
  export listing closes the endpoint cleanly
  ([#256](https://github.com/irsync-dev/irsync/issues/256),
  [#280](https://github.com/irsync-dev/irsync/pull/280)). Bracketed IPv6
  hosts were documented in
  [#83](https://github.com/irsync-dev/irsync/pull/83).
- **The wire.** `Hello` now holds a `oneof request` (`push`, `pull`,
  `list_exports`, `probe`, `admin`). `path`, `contents_only`, `name`
  and `single_file` are fields 2 to 5 of `SyncRequest`, and
  `single_name` is field 4 of `HelloAck` (R48 named them
  `Hello.single_file` (31) and `HelloAck.single_name` (5)).
  `PROTOCOL_VERSION` was 5 the day after single files landed (frame
  lengths became varints, 2026-11-14) and is 11 today.
- **Where the code lives.** The parser moved out of the `irsync` crate
  into `crates/irsync-cli/src/cli.rs`
  ([#477](https://github.com/irsync-dev/irsync/pull/477),
  [ADR-0038](ADR-0038-one-job-per-crate.md)).

## Consequences

### What gets better

- One grammar to learn. `irsync NOUN` shows what is there; `irsync NOUN
  --help` shows what can be done.
- `myserver:/backup/myclient` reads like the rsync-over-ssh line it
  replaces, and a short export name still keeps scripts stable.
- An export's name matters for grants and for the short form, nothing
  else. Exports are the access boundary.
- Scripts can say `irsync sync` and `irsync list`, which no later
  command can take over.
- Copying one ISO works, with delta transfer and resume.
- `-v` and `--config` work wherever the user puts them.

### What gets worse, or harder

- irsync checks "a sync flag with a command" itself, because clap no
  longer does.
- The parser reads some lines twice: once for a command, and again as a
  sync when the first operand is a path.
- A pull without a trailing slash costs one extra short connection, the
  probe.
- A local path named like a command needs `irsync sync` or `./`. Every
  new command name takes one more word away from the rsync-style form. That is the reason
  `sync` and `list` exist.
- A push of a file to a missing path through an automatic export gives
  the client lasting read-write access to the whole parent directory.
- The trailing-slash rule now needs both sides: the client sends `name`
  and the daemon joins it.

### Risks

- A user expects a followed directory symlink on a pull and gets a link.
  Accepted with the probe ruling.
- An rsync user expects an empty directory at `T/f.iso` to be replaced.
  irsync fails instead; the book says so.
- Several sources with `--delete` can delete what an earlier source
  copied. Documented as a limitation, not fixed.
- A refusal that reveals the server's layout. The uniform "no access"
  answer guards against it; the path review of
  [#126](https://github.com/irsync-dev/irsync/issues/126) found and
  closed such leaks: the answer for a symlink at `T`, and export names
  read without a grant (see "What is true now").

### Open points

- [#485](https://github.com/irsync-dev/irsync/issues/485): `irsync show`
  creates a missing client key. `id list` no longer does (decision 7);
  whether `show` should is to be revisited.
- [#456](https://github.com/irsync-dev/irsync/issues/456): a dry-run
  push with `all_paths` can create a directory on the server, in the
  automatic-export step that runs before the session.
- [#528](https://github.com/irsync-dev/irsync/issues/528): a listing or
  pull can fail every entry under a directory with "not created: its
  parent directory failed". Split off from
  [#520](https://github.com/irsync-dev/irsync/issues/520); not
  reproduced on Linux.
- The two message-quality leftovers of decision 5.
- `[all]` was "named for growth", to carry more than grants one day.
  Nothing grew into it before it was removed.

## Impact

- **Users:** Every management command changed its spelling on
  2026-10-28, with no aliases. `HOST:/abs/path` and `HOST:rel/path`
  work; a single remote operand lists; a single file may be the source;
  the global flags work everywhere; `irsync sync` and `irsync list`
  exist. A sync flag with a command is an error (exit 2). With
  `--passphrase-file`, commands that would generate a key fail instead.
- **Wire protocol:** `Hello` lost `export` and gained `name`
  (`PROTOCOL_VERSION` 2), then `single_file`, `probe`, `PathInfo` and
  `HelloAck.single_name` (version 4). `NO_SUCH_EXPORT` was removed. No
  version talks to another: a mismatch gets the version error.
- **Stored state:** The session key of a single-file session includes
  the file's name. The config tables moved under `[exports.NAME]` and
  `[hosts.ALIAS]`; an old layout is an error, not migrated.
- **Security:** Exports are the access boundary. Every refusal of a path
  the peer may not use reads the same. The path above a single file is
  checked on both sides, and the daemon follows no symlink at the
  destination. No command given `--passphrase-file` writes an
  unencrypted key.
- **Platforms:** The passphrase file's line ending may be LF or CR+LF.
  On Windows `irsync C:` is the drive, so a usage error, not a listing.
  Short names and case-insensitive volumes are handled in
  `crates/irsync-daemon/src/daemon/inner.rs`.
- **Dependencies:** None. The grammar was built on clap, `toml`,
  `toml_edit`, `ssh-key` and `dirs`, all there already.
- **Performance:** One extra short connection per pull without a
  trailing slash.
- **Documentation:** `book/src/reference/command-line.md`,
  `book/src/reference/management.md`,
  `book/src/reference/remote-addresses.md`,
  `book/src/reference/limitations.md` and
  `book/src/reference/protocol.md`.

## Implementation

All the decisions are built. Where to look today:

- Parsing, the global flags, the rewrite of short forms into `sync` and
  `list`, and the sync-flag check: `crates/irsync-cli/src/cli.rs`
  (`Args::try_parse_from`, `sync_reading`, `sync_or_list`,
  `reject_sync_args_with_command`, `list_operand`, `LogArgs`,
  `FilesArgs`).
- Running the commands, and the listing (`run_list`):
  `crates/irsync-cli/src/program.rs`.
- Reading an operand: `crates/irsync-engine/src/location.rs`.
- Resolving `PATH` and choosing the export:
  `crates/irsync-daemon/src/resolve.rs`,
  `crates/irsync-daemon/src/daemon.rs` and
  `crates/irsync-daemon/src/autoexport.rs`.
- Single-file placement: `crates/irsync-engine/src/session/single.rs`.
- The messages: `crates/irsync-proto/proto/irsync/v1/common.proto`.
- The refusal hint: `crates/irsync-engine/src/session/reconnect.rs`.
- Key loading, the passphrase file and the refusal to generate:
  `crates/irsync-engine/src/identity.rs`.
- The editors behind the nouns: `crates/irsync-daemon/src/manage.rs` and
  the folder beside it (clients, exports, grants, config). The shared
  layer that loads and saves the config file, and the server editor, are
  in `crates/irsync-engine/src/manage.rs` and its folder.

### How we know it works

- `crates/irsync/tests/cli.rs`, which holds the parser tests
  (`crates/irsync-cli/src/cli.rs` has two of its own: that every `list`
  has `ls` and every `remove` has `rm`, and that `irsync sync` reads
  every command name as a path): every noun and
  verb, the flags in each
  position, each short form parsing to the same command as its long
  form, filter order included, and `./sync` as a path.
- `crates/irsync/tests/commands_e2e.rs`,
  `crates/irsync/tests/manage_grants.rs`,
  `crates/irsync/tests/manage_exports.rs`,
  `crates/irsync/tests/manage_servers.rs` and
  `crates/irsync/tests/manage_clients.rs`: the management commands.
- `crates/irsync/tests/resolve.rs` and
  `crates/irsync/tests/daemon_auth.rs`: every row of the resolution
  table, nested and same-path exports, and the uniform refusal.
- `crates/irsync/tests/listing_e2e.rs`: both listings, with and without
  `-r`.
- `crates/irsync/tests/single_file.rs`,
  `crates/irsync/tests/single_place.rs` and
  `crates/irsync/tests/single_file_e2e.rs`, which includes the
  comparison with GNU rsync, and
  `single_file_push_resumes_after_blackout` and
  `single_file_pull_resumes_after_blackout` in
  `crates/irsync/tests/netsim.rs`. The pull test failed now and then on
  FreeBSD ([#253](https://github.com/irsync-dev/irsync/issues/253),
  closed).
- `crates/irsync/tests/containment.rs`: a single-file session takes
  only its file.

### When to revisit

- When [#485](https://github.com/irsync-dev/irsync/issues/485) is
  decided: it changes which commands create a key.
- If a new command name collides with a path people really sync by its
  bare name.
- If the probe's extra connection shows up as a cost on slow links.
- If several sources become one session: the `--delete` limitation then
  goes away.

## References

- [#31](https://github.com/irsync-dev/irsync/issues/31),
  [#32](https://github.com/irsync-dev/irsync/issues/32) and
  [#62](https://github.com/irsync-dev/irsync/issues/62): the two study
  findings and the maintainer's proposal behind decisions 4, 5 and 6.
- [#126](https://github.com/irsync-dev/irsync/issues/126): the threat
  model and the review of how remote paths are handled.
- `book/src/reference/command-line.md`: the synopsis, the operands, the
  flags every command takes.
- `book/src/reference/management.md`: the nouns and their verbs.
- `book/src/reference/remote-addresses.md`: the resolution order,
  nested exports, the single-file table and the listing.
- [ADR-0002](ADR-0002-peer-identity-and-grants.md),
  [ADR-0003](ADR-0003-zero-config-single-config-file.md),
  [ADR-0004](ADR-0004-cli-output-and-progress.md),
  [ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md),
  [ADR-0014](ADR-0014-receiver-write-containment.md),
  [ADR-0037](ADR-0037-admin-service.md) and
  [ADR-0038](ADR-0038-one-job-per-crate.md): the neighbours named under
  "Out of scope".

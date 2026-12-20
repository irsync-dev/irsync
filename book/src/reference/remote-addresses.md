# Remote addresses

A remote operand is `HOST:PATH`.

- `HOST` is a name from a `[servers.NAME]` table (see
  [Configuration](configuration.md#servers)) or an `EndpointId`, in hex or
  z-base-32 as iroh prints it. Names match exactly; there are no patterns.
  Only servers count here: a client's name is not looked up.
  The client pins the `EndpointId` it dials: a daemon with another key fails
  the connection.
- A `HOST` that is neither is looked up among the saved servers by their `ssh`
  value: the address a server was first set up by finds that server again. When
  servers with different `EndpointId`s share that `ssh` value, irsync stops
  and names them. A `HOST` that matches nothing is an error: it names
  `irsync pair HOST`, which sets the server up over ssh, and
  `irsync server add`, which adds it by hand. A sync never uses ssh.
- An IPv6 address goes in brackets: `[fe80::1]:PATH`, or
  `mike@[fe80::1]:PATH`.
- `PATH` is sent to the daemon as typed and resolved on the daemon's machine.
  The client does not interpret it, apart from the trailing slash.

An operand is remote when it has a `:` before its first `/`, as in rsync.
`HOST` may not be empty.

<div class="windows">

On Windows a drive path is local: `C:\Photos`, `c:/Photos` and `C:` name
drive `C`, never a host called `C`. `\` separates as `/` does, so
`.\h:x` and `\\nas\share\x` are local too. A host whose name is one
letter needs a path that does not start with a separator, `h:photos`, or a
longer name (`irsync server add`). `irsync h:` and `irsync list h` list
the host `h`. `C:x` is read as host `C` and path `x`: irsync has no
drive-relative paths. A trailing `\` on a local path copies its contents,
as `/` does; on the remote side only `/` does.

</div>

An operand that starts with `[`, or with `USER@[`, is read by its brackets
first:

| Operand | Read as |
|---|---|
| `[fe80::1]:PATH` | remote: the IPv6 address is the host |
| `[myserver]:PATH` | an error: only an IPv6 address goes in brackets |
| `[fe80::1:PATH` | an error: a `:` and no closing `]` |
| `[a:b]/c`, `[a:b]`, `[notes]/a` | a local path, whatever is in the brackets |

Write `./` before a local name that would otherwise be read as remote or
as an error: `./[myserver]:x`.

## Resolution order

The daemon reads `PATH` in this order:

1. **An export name**, then a path inside it. When the first component of a
   relative `PATH` names an export, the rest is resolved under that export's
   directory: `myserver:photos/2024` is `2024` inside the `photos` export.
   A name counts only if the client may use that export: a grant on it, or
   `all_exports` (see [Rights on a client](configuration.md#rights-on-a-client)). Any other
   export's name is read as in step 2, as if the export were not there, also
   when the client may use that export's directory through another export.
2. **A path relative to the home directory** of the account the daemon runs
   as. `myserver:Pictures` is `~/Pictures` on the daemon's machine;
   `myserver:` and `myserver:~` are the home directory itself, and
   `myserver:~/Pictures` is the same as `myserver:Pictures`.
3. **An absolute path**, as is: `myserver:/backup/myclient`.

`.` and empty components are dropped. A `..` component or a NUL byte is
refused.

## On a Windows server

A daemon on Windows reads `PATH` by Windows rules, whatever system the
client runs:

- `/` and `\` both separate. From a Unix shell, write `/`, which needs no
  quotes: `myserver:C:/backup`.
- An absolute path starts with a drive: `myserver:C:/backup/myclient`. A
  path that starts with `/` or `\` alone is on the daemon's current drive,
  the one it was started on; name the drive instead.
- A relative path, and `~`, are under the profile folder of the daemon's
  account (`%USERPROFILE%`): `myserver:Pictures` is
  `%USERPROFILE%\Pictures`.
- A `:` inside a component is refused: on Windows it names a drive or a
  stream, never part of a name.
- An export lies on a local NTFS, ReFS, exFAT or FAT32 drive, never on a
  network share or a device. See
  [Known limitations](limitations.md#windows).

## Exports decide access

Whatever the spelling, the resolved path must lie inside an exported directory
that the client may use, and that export's grants apply. A client may use an
export it has a grant on, and with `all_exports` every export made by hand.
A path outside every export the client may use is refused as "no access",
whether or not it exists, so the answer reveals nothing about the daemon's
file system.

A client with `all_paths` is the exception: it may reach any path the
daemon's account can. When it uses a path that no export covers, the daemon
adds an automatic export for that path, for that client only, and the rules
below then apply to it. See [Rights on a client](configuration.md#rights-on-a-client).

Exports may be nested. A grant reaches everything below its export's
directory, exports nested inside it included. When the path lies inside
several exports the client may use:

- the export with the longest path decides the session's root and access;
- between exports with the same path, the one the operand named wins, then the
  one with the better access (read-write over read-only, `read_only` applied).

Exports the client may not use take no part. A grant on an outer export
is therefore not stopped by an inner export, not even by a `read_only` inner
one, and the answer for a path never depends on where ungranted exports sit.

To let a client reach everything the daemon's account can, give it
`all_paths` on the server:

```sh
irsync client set myclient all_paths=rw
```

`irsync pair` does this for the client it pairs. `/` itself is never
exported automatically, nor is a drive's root (`C:\`) on Windows.

No export, automatic or not, may hold irsync's own files: the folder of
its config file, the folders of its keys and its state directory. So `/`,
a drive's root and the home directory cannot be exported at all, and a
path whose automatic export would be one of them is refused. Use the
folders inside them, such as `myserver:Photos` for `~/Photos`. See
[`export add`](management.md#export).

## Trailing slashes

rsync's trailing-slash rule holds on both sides. A source that ends in `/`
copies the directory's contents; one without copies the directory itself.

| Command | Result on the daemon |
| --- | --- |
| `irsync -a ~/Photos/ myserver:photos/` | The contents of `~/Photos` in the `photos` export. |
| `irsync -a ~/Photos myserver:photos/` | `~/Photos` as `Photos` inside the `photos` export. |
| `irsync -a myserver:photos/ ~/copy/` | The contents of the export in `~/copy`. |
| `irsync -a myserver:photos ~/copy/` | The export as `~/copy/photos`. |

## Copying one file

A source may be a single file, in either direction. It lands where rsync
would put it, which depends on what the destination is before the copy. `T`
is the destination as typed on a push, and `L` the local destination on a
pull:

| Command | If a directory | If missing | If a file |
| --- | --- | --- | --- |
| `irsync f.iso myserver:T` | `T/f.iso` | a file named `T` | `T` is updated |
| `irsync f.iso myserver:T/` | `T/f.iso` | directory `T` is created, then `T/f.iso` | error |
| `irsync myserver:dir/f.iso L` | `L/f.iso` | a file named `L` | `L` is updated |
| `irsync myserver:dir/f.iso L/` | `L/f.iso` | directory `L` is created, then `L/f.iso` | error |

- A trailing slash on the file source (`f.iso/`) is an error. A lone source
  that fails this way exits 1; with other sources, the run exits 23.
- If `T/f.iso` already exists and is a directory, the copy fails and nothing
  is replaced. rsync would replace an empty directory; `irsync` never
  replaces a directory with a file.
- An existing file is updated as it is inside a directory copy: delta
  transfer, `.part` files, `--inplace`, `--append`, `-c`, `-u`, `-n`, `-i`
  and the metadata flags all apply, and a dropped connection resumes.
- Nothing else in the destination directory is touched. `--delete`,
  `--delete-excluded`, `--delete-system-files` and `--max-delete` are accepted
  and do nothing.
- `--include` and `--exclude` are matched against the file's name. An
  excluded file is not copied, and the run exits 0.
- A symlink or special file as the source is treated as it would be inside a
  directory copy: a symlink is copied as a link with `-l` or `-a` and
  skipped otherwise; a device or special file needs `-D` or `-a`. A source
  symlink is not followed.
- Several sources may be files and directories mixed (push only). The
  destination is then always a directory, and each file lands under its own
  name.
- `irsync myserver:dir/f.iso` with no destination lists that one file.
- The missing parent directories of `T` are handled as for a directory
  destination.
- On a push the daemon does not follow a symlink at `T`. It works out where
  the link leads only inside the export. A symlink to a file there, or to a
  name that is not there, is replaced by the file. A symlink to a directory
  there is an error ("is a symlink to a directory"); name the real directory
  instead. A symlink with an absolute target, one that leads out of the
  export, or one that leads through another symlink is an error too ("is a
  symlink the daemon does not follow"), whatever it leads to.

A pull without a trailing slash first asks the daemon whether the path is a
file, a directory or missing. That costs one extra short connection. A
remote symlink as the last component counts as a file and is pulled as a
link, even if it points to a directory. A remote file that does not exist is
an error.

With `all_paths`, a push of a file to a missing `T`
exports `T`'s parent directory, which must already exist, and creates
nothing. The client then has lasting read-write access to that whole
directory. When `T` is a directory, or the destination ends in `/`, the
grant is as for a directory push.

## Listing

A single remote operand lists instead of copying. `irsync list` does the
same, and takes `myserver` for `myserver:`:

- `irsync myserver:` prints the exports this client may reach, one
  `NAME PATH ACCESS` line each, `ACCESS` being `rw` or `ro` with `read_only`
  applied.
- `irsync myserver:photos/` prints what `photos` holds, one path per line,
  a directory with a trailing `/` and a symlink as `link -> target`, and
  writes nothing. A symlink is not followed. As with rsync, it
  lists the top level only; `-r` lists the whole tree:

  ```console
  $ irsync myserver:photos/
  2024/
  cover.jpg
  $ irsync -r myserver:photos/
  2024/
  2024/beach.jpg
  cover.jpg
  ```

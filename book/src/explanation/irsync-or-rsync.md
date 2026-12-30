# irsync or rsync?

rsync has copied files reliably for decades, and it is on almost every server
already. irsync borrows its command line, but works differently underneath. This
page helps you decide which one fits. You can also use both, even on the
same folders.

## In short

**Use irsync when** the network is the problem: the server is behind a router
or firewall you cannot open, the connection drops, or you move between
networks while a copy runs.

**Use rsync when** you can already log in over ssh, the connection is good, and
rsync does the job. Use it too when you need something from
[the list below](#what-irsync-does-not-do).

## What irsync adds

- **No open ports.** rsync needs an ssh login or an open port on the server.
  irsync finds the server by its key and connects through routers and
  firewalls from both ends. See [Connections](connections.md).
- **A dropped connection is a pause.** irsync dials again and carries on by
  itself. If it was stopped altogether, the same command picks up where it
  was, inside a half-sent file too. rsync stops when its connection drops. You
  start it again, and it lists everything again. See
  [Sessions and resume](sessions-and-resume.md).
- **Moved and renamed files are not sent again.** irsync finds their content
  on the other side and copies it there. rsync sends a renamed file again.
- **Limited access.** A client gets only the folders you grant to its key, to
  read or to write, and needs no login on the server. See
  [Identity and trust](identity-and-trust.md).
- **Windows, without extra layers.** irsync runs on Linux, macOS and Windows
  and syncs between them. See what Windows
  [does not do yet](../reference/limitations.md#windows).

irsync comes with `fileset`, which checks that a copy is exact.
[It works for rsync's copies too](../fileset/verify-other-tools.md), so it is
no reason to switch.

## What irsync does not do

irsync stops with an error when you give it an option it does not have. These
are the ones people miss most:

| You need | rsync | irsync |
| --- | --- | --- |
| Extended attributes and ACLs | `-X`, `-A` | Not copied. |
| Snapshots that share unchanged files | `--link-dest` | Not available. |
| Keeping replaced and deleted files | `--backup` | Not available. |
| Staying on one filesystem | `-x` | Not available. |
| A list of files to copy | `--files-from` | Only `--include` and `--exclude`. |
| Copying over ssh | `-e ssh` | Always its own encrypted connection. ssh is used only to set a server up. |
| Copying between two folders on one machine | Yes | One side must be a server. |

[Known limitations](../reference/limitations.md#rsync-options-irsync-does-not-have)
has the full list.

## What to know before you switch

- **Both ends must run irsync,** and on the server its daemon has to be
  running. It cannot talk to an rsync at the other end.
  [`irsync pair`](../how-to/pair.md) sets up a server over ssh.
- **The daemon does not run as root** unless you insist. It can read and write
  only what its account can, so it cannot give files to other owners.
- **A few options mean something else.** For example, `--delete` deletes after
  the transfer, not during it, and `-h` prints the help. See
  [rsync spelling, different meaning](../reference/command-line.md#rsync-spelling-different-meaning).
- **irsync is young.** rsync has had decades of use on every kind of machine.
  irsync's daemon has not had a security audit.
  [How we verify irsync's correctness](correctness.md) says what we test and
  what the tests cannot see.

To try it without risk, sync into a new folder and compare. `-n` shows what a
sync would do and changes nothing.

## What we're looking to improve

- **CPU.** irsync uses much more CPU than rsync for the same copy. You notice
  it most on a fast local network and on small servers. The work is in
  [#384](https://github.com/irsync-dev/irsync/issues/384).
- **Many small files over a long distance.** irsync is held back there by the
  CPU of the receiving side. The work is in
  [#1111](https://github.com/irsync-dev/irsync/issues/1111).

[Performance](../contributing/performance.md) says how irsync is measured
against rsync.

## See also

- [The transfer algorithm](transfer-algorithm.md#compared-with-rsync): the same
  comparison in technical detail, with where each tool is ahead.
- [Your first sync](../tutorial/first-sync.md)

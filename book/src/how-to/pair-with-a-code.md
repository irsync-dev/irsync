# Pair a new device with a code

An invite lets a new device pair with a server without ssh and without
copying keys by hand. Someone who manages the server makes the invite; the
new device pastes its code.

## 1. Make the invite

In the server's web admin panel, choose **Make a code** on **Connect a
device** (see
[Manage a server with the web admin panel](web-admin-panel.md#4-connect-a-device)).
Or, on a machine with `admin = "rw"` on the server (see
[Manage a server from your client](remote-admin.md)), name the exports the
new device may use and how:

```sh
irsync remote myserver invite add photos=rw music=ro
```

It prints the code, one line that starts with `irsync-`, about 90
characters long:

```text
irsync-aeaqcabpd2jy7bdtz4sk4p6vfgjd...
irsync: 1: photos rw, music ro, by mylaptop, until 2026-12-20T11:15:00Z
irsync: on the new device, run: irsync pair --code irsync-aeaqcabpd2jy7bdtz4sk4p6vfgjd...
irsync: the code works once and is shown only now
```

Send the code to the new device any way you like: a chat message, an
email, a note. Anyone who has the code can use it, once, until it ends, so
send it to that person only.

The code works for one hour. `--expires` sets another time, from `1m` to
`7d`:

```sh
irsync remote myserver invite add photos=ro --expires 1d
```

An invite grants exports only, never `all_paths`, `all_exports` or
`admin`. Each export must exist already. Give more later with
`irsync remote myserver client set`.

## 2. Pair with it

On the new device, make a client key once, if it has none:

```sh
irsync setup --client=yes --daemon=no
```

Then paste the code, and the name to save the server under:

```sh
irsync pair --code irsync-aeaqcabpd2jy7bdtz4sk4p6vfgjd... myserver
```

```text
irsync: pairing with 1a38e2fcee by invite code
irsync: paired with myserver, which knows this machine as myclient
irsync:   myserver:photos (rw)
irsync:   myserver:music (ro)
```

The device can sync at once: `irsync -a ~/Photos/ myserver:photos/`.

Without a name, the server is saved under the server's own host name, or
`myserver-2` when that name is taken. A name that is saved already for
another server stops `pair` before it uses the invite.

The server saves the device under its host name, as `myclient`, or
`myclient-2` when another client has that name. A device the server knows
already keeps its name, and gets the invite's exports added to what it has.
An invite never takes away access.

## 3. See and cancel invites

```sh
irsync remote myserver invite list
irsync remote myserver invite cancel 1
```

`list` shows the open invites, with who made each and when it ends. It
never shows a code again. An invite is gone once it is used, cancelled or
past its time.

## When a code is refused

`pair` says only that the code is wrong, used, expired or cancelled; the
server does not say which. Ask for a new code. After a refused code the
server makes the same device and address wait before it tries again: one
second, then two, four and so on, up to an hour.

A code from a server that runs without relays or lookups carries the
server's addresses, so the device can find it. Such a code is longer, and
`pair` saves those addresses with the server.

## How safe is a code

The code holds the server's id and a random secret of 16 bytes. The server
keeps only a hash of the secret, in `invites` in its state directory. A
key the server does not know may say nothing but "here is my invite", and
only while an invite is open: with none open, such a key is turned away as
before. The server's log names who made the invite that let each device
in. See the [threat model](../explanation/threat-model.md).

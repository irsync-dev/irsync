# ADR-0059: Manage a server from a web page served by a separate web admin, built with Dioxus

- **Status:** Proposed
- **Date:** 2026-12-20
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-cli`, `irsync-daemon`, `irsync-client`, `irsync-proto`, `irsync-engine`, new `irsync-web` and `irsync-web-ui`, `area:daemon`, `area:protocol`, `area:security`, `area:packaging`
- **Issues:** [#358](https://github.com/irsync-dev/irsync/issues/358), [#203](https://github.com/irsync-dev/irsync/issues/203), [#300](https://github.com/irsync-dev/irsync/issues/300), [#359](https://github.com/irsync-dev/irsync/issues/359), [#360](https://github.com/irsync-dev/irsync/issues/360), [#362](https://github.com/irsync-dev/irsync/issues/362), [#540](https://github.com/irsync-dev/irsync/issues/540)
- **Pull requests:** none yet
- **Supersedes:** none

## Summary

A new role, web admin, serves a web page for managing an irsync server.
It is a program of its own with its own key, and it manages the daemon
over the admin service like any other admin client. `irsync setup` makes
its key and grants it `admin = "rw"`. The page is a single-page app
written in Rust with Dioxus, so its parts can later be reused by desktop
and mobile apps. A new invite lets a client pair by pasting one code:
`irsync pair --code CODE`. The main reason: someone who installs irsync
on a NAS can set it up and connect a laptop without a shell on the NAS.

## Context

Managing a server today means a terminal. Locally, `irsync export add`,
`irsync client add` and `irsync grant add` edit `irsync.toml`. Remotely,
`irsync remote SERVER COMMAND` does the same through the admin service
([ADR-0037](ADR-0037-admin-service.md)). NAS users expect a web page for
every app they install, and many NAS systems have ssh switched off
([#358](https://github.com/irsync-dev/irsync/issues/358),
[#360](https://github.com/irsync-dev/irsync/issues/360)).

What a new user meets today, after installing irsync and starting the
daemon:

- The daemon has no exports and no clients. It refuses every key before
  it reads a request ([ADR-0002](ADR-0002-peer-identity-and-grants.md)),
  and nothing tells the user what to do next.
- There are two ways forward. `irsync pair HOST` from the laptop needs ssh
  to the server ([ADR-0011](ADR-0011-pairing-and-first-use-over-ssh.md)).
  The setup by hand (`book/src/tutorial/first-sync.md`) takes six steps on
  two machines and copies two 64-character ids between them, which is
  where the one real first-run failure seen so far came from.

What already exists to build on:

- **The admin service** (ADR-0037). A client with `admin = "rw"` on its
  `[clients.NAME]` entry can add, change and remove exports, clients and
  grants, in transactions that apply all or nothing at `COMMIT`. It can
  read the server's view and config, start an indexing run and poll its
  progress. Messages: `crates/irsync-proto/proto/irsync/v1/admin.proto`.
  Daemon side: `crates/irsync-daemon/src/daemon/admin.rs`. Client side:
  `crates/irsync-client/src/admin.rs`. ADR-0037 already named a web
  interface as a reason for the service, as "one more client of the
  daemon".
- **`irsync setup`** ([ADR-0046](ADR-0046-irsync-setup-owns-install.md))
  sets a machine up as a client, a daemon or both, makes only the keys
  asked for, and installs the daemon's systemd or launchd service.
- **The container image** ([ADR-0055](ADR-0055-container-image.md),
  [#359](https://github.com/irsync-dev/irsync/issues/359)) runs
  `irsync daemon` on a distroless base, with its config and key in a
  volume. This is how most NAS systems will run irsync.
- **The site** builds its stylesheet with npm, Tailwind CSS and daisyUI
  from `site/tokens.json` (`site/build.py`); `docs/DESIGN.md` describes the
  look.
- `rustls` and `rcgen` are already in `Cargo.lock` through iroh.

Facts that shape the answer:

- `admin = "ro"` may read the config (`ReadConfig`), and `admin = "rw"`
  may change it. Any secret kept in `irsync.toml` can be read by every
  admin.
- An admin can add an export for any path and grant it to itself
  (ADR-0037). Whoever holds the web admin's key, or its login, can reach
  every file the daemon's account can.
- The client is a command line program. There is no desktop or mobile app
  yet ([#540](https://github.com/irsync-dev/irsync/issues/540)).

### Requirements

From the discussion with the maintainer on 2026-12-20:

- Must: the user's first visit works with no shell on the server. Install
  irsync, open the page, set a password, share a folder, connect a laptop.
- Must: connecting a laptop takes one copied code. The laptop's owner may
  use a terminal (there is no app yet), but no id is copied by hand in
  either direction.
- Must: the page does what the admin service does for exports, clients,
  grants and indexing. It changes nothing by a path the admin service does
  not offer, so every change it makes is checked and logged as a remote
  change is.
- Must: the page is a modern single-page app, written in Rust.
- Should: the page's components can be reused by desktop and mobile apps
  later.
- Must: the design does not depend on how irsync was installed: the
  installer, a package, the container image or a NAS package.

Anti-goals:

- Someone else on the same network must never be able to claim a fresh
  install before its owner does.
- A login or invite secret must never be readable by an admin through the
  admin service, or end up in `irsync.toml`.
- An invite must never give admin rights, and never more than the grants
  it was made with.
- Building irsync from source (`cargo build`, `cargo install`, crates.io)
  must not need Node or npm.

### Out of scope

- Showing what is happening: sessions in progress, the last sync of each
  device, failures. It needs the daemon to keep that history and the news
  stream of [#362](https://github.com/irsync-dev/irsync/issues/362).
  Decided by the maintainer: management first, activity later.
- Remote `config set` for `[daemon]` keys
  ([#300](https://github.com/irsync-dev/irsync/issues/300), part 2). The
  first version does not show or change daemon settings.
- More than one login, or roles inside the page. One password, full
  `rw` admin.
- Pairing a device without any terminal. That waits for a desktop or
  mobile app ([#540](https://github.com/irsync-dev/irsync/issues/540)).
- A web admin that manages several servers, or a server on another
  machine. It manages the daemon on its own machine. The design does not
  rule the rest out, because it speaks the same protocol as
  `irsync remote`.
- Native NAS packages ([#360](https://github.com/irsync-dev/irsync/issues/360)).
  They follow the same design; this ADR does not build them.
- Windows. There is no daemon on Windows yet
  ([#369](https://github.com/irsync-dev/irsync/issues/369)), and the web
  admin manages a daemon on its own machine.

## Options considered

### Where the web page runs

#### Option A: a separate web admin with its own key (chosen)

`irsync web-admin` is a program of its own. It has its own key, granted
`admin = "rw"` on the daemon, and it opens admin sessions to the daemon
over iroh, as `irsync remote` does.

- **Good:** it is the plan of ADR-0037: no new path into the daemon. The
  daemon does not grow a web server. The same program could later manage
  another server, or run on a laptop.
- **Bad:** a second service to install, start and upgrade with the
  daemon, and a second process in the container. Setup must make a key
  and grant it before the first visit.
- **Cost to build:** a new crate, a new role in `irsync setup`, a new
  service unit.
- **Cost to reverse:** moderate. The page talks to the daemon only through
  the admin service, so the same code could later run inside the daemon.

#### Option B: inside the daemon, through an in-process admin session

The daemon serves the page when a web address is set, and the page opens
an admin session inside the process, through the same code.

- **Good:** one process, one service, nothing to bootstrap.
- **Bad:** a web server and a login inside the process that holds every
  grant, and a larger daemon for everyone who does not use the page.
- **Cost to build:** smaller than A.
- **Cost to reverse:** moderate.

#### Option C: inside the daemon, editing the config directly

- **Bad:** skips the admin service's checks and audit log, so the page and
  `irsync remote` behave differently. Dropped.

### How the page is built

#### Option D: server-built HTML forms

- **Good:** no build tools, works without script, smallest.
- **Bad:** not the modern single-page app the maintainer asked for.
  Dropped.

#### Option E: Svelte 5, TypeScript and Vite

- **Good:** the smallest app (tens of KB), few npm packages, quick to edit.
- **Bad:** a second language, npm packages to vet, a JSON format to keep in
  step with the Rust types. No path to native apps.

#### Option F: React, TypeScript and Vite

- **Good:** the most ready-made components, and the most people know it.
- **Bad:** as E, with a larger app and many more packages.

#### Option G: Leptos (Rust, WebAssembly)

Active (0.8.23, 2026-10-31; 0.9 in release candidates on 2026-12-04).

- **Good:** one language; `cargo deny` covers its crates; close to plain
  HTML and CSS; built with `trunk`, a small tool.
- **Bad:** web only. A few hundred KB of WebAssembly.

#### Option H: Dioxus (Rust, WebAssembly) (chosen)

Active (0.7.12, 2026-12-10; 0.8 in alpha). Targets the web, and desktop
(macOS, Linux, Windows) and mobile (iOS, Android) through the system's web
view, with HTML and CSS in all of them.

- **Good:** as G, and the same components can serve desktop and mobile
  apps later. A native app could link `irsync-client` directly. Server
  functions let the page call Rust functions in the web admin with shared
  types, so there is no separate API format to maintain. (The page uses
  plain JSON calls with shared types instead: see "How the page is built
  and shipped".)
- **Bad:** its own build tool, `dx`, which is large to pin. Mobile support
  is its youngest part. A few hundred KB of WebAssembly. Linux desktop
  apps run on WebKitGTK, the weakest of the web views.

Yew (last release 2026-03), Sycamore (small), xilem_web (experimental),
and egui and iced (they draw their own widgets, so no HTML, no daisyUI,
and poor screen-reader support) were looked at and dropped.

### How a laptop pairs without ssh

#### Option I: paste the ids by hand, as today

- **Bad:** two 64-character ids copied between machines, the step where
  new users already go wrong. Fails the "one copied code" requirement.

#### Option J: a short code typed by hand, found through a meeting point

Like magic-wormhole: a few words, a rendezvous, and a password-based key
exchange.

- **Bad:** a rendezvous service and a new cryptographic protocol, for
  little gain when the user can copy and paste.

#### Option K: one pasted code that holds the server's id and a secret (chosen)

- **Good:** the laptop dials the server by its id, so it knows it reached
  the right one, as every sync does. The secret proves the laptop was
  invited. No rendezvous, no new cryptography.
- **Bad:** the code is about 80 characters: it is copied, never typed.

## Decision

We will add a **web admin** role: a separate program, `irsync web-admin`,
with its own key, that serves a Dioxus single-page app over HTTPS and
manages the daemon on its own machine through the admin service. We will
add **invites** to the protocol, so that `irsync pair --code CODE` pairs a
client by one pasted code.

Option A keeps the promise of ADR-0037 that a web page needs no special
path into the daemon, and keeps the web server and its login out of the
process that holds the grants. Dioxus is chosen over Leptos because the
maintainer wants the page's parts to carry over to the desktop and mobile
apps of #540. Option K is the only pairing option that meets "one copied
code" without new cryptography.

### The web admin role

- `irsync setup` gets a third role, next to client and daemon:
  `--web-admin=yes|no`. For now it needs the daemon role on the same
  machine, and is refused on Windows, as the daemon is.
- The role makes the web admin's key (`irsync id add web-admin`; a new
  `IdRole`), adds it to the daemon's config as a client named
  `web-admin` with `admin = "rw"`, and no export grants. It writes the web
  admin's settings and installs `irsync web-admin` as a systemd user
  service or launchd agent, beside the daemon's.
- The web admin finds the daemon by the daemon's id, which setup writes
  into its settings, together with the daemon's loopback address, so it
  reaches its own daemon with discovery off too. It dials it over iroh
  like any client.
- Removing the role (`--web-admin=no`) stops the service, removes its
  `[clients.web-admin]` entry and its key.
- **Amended 2026-12-26, during #1215: the name is "web admin panel".**
  "Web admin" names a person, not a thing you open. Before any release,
  the app became the web admin panel, the panel for short, and every name
  followed: `irsync panel`, `irsync setup --panel=yes|no` and
  `--reset-panel-password`, the `[panel]` section, the files
  `panel_ed25519`, `panel_password` and `panel_cert.pem`, the client
  `panel`, the services `irsync-panel` and `org.irsync.panel`, and the
  `IdRole` `panel`. This record keeps the old names where it describes
  the decision as it was made.

### First visit

1. When the web admin starts and no password is set, it makes a one-time
   setup code (8 characters, from an alphabet without look-alike
   characters) and prints it to its log together with the page's address
   and the fingerprint of its certificate:

   ```text
   Finish setup at https://mynas.local:PORT/
     one-time code: 4F7K-92QD
     certificate:   SHA-256 3A:9C:...:E1
   ```

   `irsync setup` prints the same lines when it starts the service. In a
   container, the NAS shows the log.
2. The page asks for the code, then for a new password. The code works
   until a password is set, and stops working then.
3. The page offers to share a folder (an export), then to connect a device
   (an invite). Both can be skipped.

### Login and the connection

- **HTTPS by default.** Setup makes a self-signed certificate with `rcgen`
  and keeps it with the web admin's key. The browser warns once; the
  fingerprint in the log lets the user check what the warning is about.
  A user can point the settings at a certificate of their own.
- **Plain HTTP only on a loopback address**, for someone who puts their
  own HTTPS proxy in front.
- **One password**, stored as an argon2 hash in a file next to the web
  admin's key, readable only by its account. Never in `irsync.toml`.
- **The session** is a cookie that is `HttpOnly`, `Secure` (except on
  loopback HTTP) and `SameSite=Strict`, held in the web admin's memory. A
  restart logs everyone out.
- **Wrong passwords slow down:** each failure from an address doubles the
  wait before the next try.
- **A lost password:** `irsync setup --reset-web-password` deletes the
  hash, so the next start prints a fresh one-time code. It needs a shell
  or the container's console.

### The page

The first version shows and changes:

- **Folders** (exports): add (with the folder picker), rename, change
  `read_only` and `index_at_start`, remove; who may use each one, and
  whether they can write.
- **Devices** (clients): list, rename, remove; the grants of each.
- **Connect a device:** make an invite, see the open ones, cancel one.
- **Indexing:** start a run for a folder, and its progress, polled as
  `irsync remote SERVER index` does.

Each save on the page is one admin transaction: its changes, then
`COMMIT`. A refused change shows the daemon's reason next to the field it
is about (`Nack.change` says which one).

The look follows `docs/DESIGN.md`: the same tokens (`site/tokens.json`),
Tailwind CSS and daisyUI as the site. The site's accessibility rules hold:
text contrast of at least 4.5:1, touch targets of at least 44px, full
keyboard use. The page itself needs script; it is an app.

### How the page is built and shipped

- `irsync-web-ui` holds the Dioxus components, and gets its data through
  a Rust trait. `irsync-web` holds the web admin: the HTTPS server, the
  login, and the JSON calls the page makes. Each call that reaches the
  daemon opens an admin session through `irsync-client`'s admin code.
  `irsync-web-api` holds the calls' paths and their request and reply
  types, which the server and the page both use, so the two cannot drift
  apart. In the browser, the page implements the trait with those calls.
  A desktop or mobile app later implements the same trait with
  `irsync-client` directly, and reuses the components unchanged.
  (Builder's call, 2026-12-20: the maintainer wants the components reused,
  and moving every component to a trait later would touch all of them.)
- **Amended 2026-12-20, during #961: plain JSON calls, not Dioxus server
  functions.** The spike (#956) found that server functions bring
  Dioxus's server half into the `irsync` binary: about 200 more crates,
  19 of them in a second version, each an exception in `deny.toml`. Its
  router also serves the page from a folder on disk, which the web admin
  would have to work around. The shared types of `irsync-web-api` keep
  what server functions were chosen for (one definition of each call, in
  Rust, on both sides), and the server stays the plain axum one. So Dioxus
  is only in the page's build, never in the binary's dependencies. The
  maintainer chose this on 2026-12-20.
- The page lives in `web/`, a workspace of its own with its own
  `Cargo.lock`, like `fuzz/`. In the main workspace, features and crate
  hashes differed by host system, and the build did not give the same
  bytes everywhere (#956).
- Three more things leaked the build machine into the bytes, and
  `tools/build-web-app.py` works around each. Cargo hashes the path of a
  crate outside the workspace, so `web/irsync-web-api` builds the shared
  types' source from inside it. Cargo also hashes the path of `dx`, which
  wraps rustc for the workspace's crates, so `dx` runs from a fixed folder
  in `/tmp`. And `dx`'s `asset!` writes the source folder into the
  WebAssembly, so the script links the stylesheet itself.
- **Amended 2026-12-21, during #1040: the same bytes on macOS.** Cargo's
  hash of a crate built for the machine (a build script or proc macro)
  holds the machine's system, and every WebAssembly crate that uses one
  inherits it, so a Mac gave other symbol names than Linux. The script now
  stands in as rustc's wrapper (`RUSTC_WRAPPER`) and replaces each
  crate's hash (`-C metadata`) with one made of its name, version,
  source file, crate types, cfgs and the names of the crates it uses, and
  whether it is built for WebAssembly. That also covers the path of `dx`,
  so the fixed folder in `/tmp` is gone. Windows is untried.
- The app is built to WebAssembly with `dx` at a version pinned in
  `tools/dev-setup.py`, like every other tool (ADR-0030). Its stylesheet
  is built with the site's Tailwind and daisyUI, from the site's
  `package-lock.json`.
- The built app (WebAssembly, script and stylesheet) is checked in and
  compiled into the binary. CI rebuilds it and fails when it differs, as
  for the Windows text man pages. So `cargo build` and crates.io need
  neither `dx` nor Node.
- `irsync web-admin` is a command of the `irsync` binary, so the
  installer, the packages and the container image need nothing new to
  ship it.

### The container image

One container runs both. Decided by the maintainer on 2026-12-20, over two
containers sharing the `/config` volume.

- A new command, `irsync serve`, runs the daemon and the web admin as two
  child processes of one process. It restarts either one when it stops,
  and stops both on `SIGTERM`. Their logs go to its stderr, each line
  marked with which one wrote it. (Name and restart policy: builder's
  call.)
- With `--setup`, it first runs `irsync setup --daemon=yes --web-admin=yes
  --yes --no-service`, which does nothing when the roles are set up
  already. The image's default command becomes `serve --setup`. The keys
  are made because the image's command asks for them, which keeps
  ADR-0046's rule that no key is made silently.
- ~~`browse_roots` defaults to `/data` in the image.~~ See the amendment
  below.
- **Amended 2026-12-26, during #1199: in a container, only folders
  mounted from outside.** A folder in the container's own layer is lost
  when the container is replaced, on every upgrade, and `/data` holds
  such folders whenever nothing is mounted there. So the image sets
  `IRSYNC_CONTAINER=1`, and irsync then reads the mount table: a folder
  mounted from outside is a directory on a mount other than `/` whose
  type holds files (not `overlay`, `tmpfs`, `proc` and the like). In
  a container an export must lie on one: `export add`, local or remote,
  and an automatic export refuse any other, and one already in the file
  is not served, as for the own-folders rule below. The folder picker
  starts at those mounts, without irsync's own, unless the file names
  `browse_roots`; with none mounted it says to mount one. The daemon
  warns at start when the config folder or the state directory is not
  mounted, since the keys or the index would be lost. irsync is told
  that it runs in a container rather than guessing from files such as
  `/.dockerenv`, which differ between Docker, Podman and NAS systems.
- The image declares the web admin's port, so a NAS's container screen
  offers to map it.

### Invites and `irsync pair --code`

Protocol changes, with a `PROTOCOL_VERSION` bump:

- **Admin requests outside transactions** (like `StartIndex`), for
  `admin = "rw"` only:
  - `CreateInvite`: the grants it gives (export and `ro` for each) and a
    lifetime. The daemon answers with the code and the invite. Default
    lifetime: one hour.
  - `CancelInvite`: by the invite's number.
- **An admin read**, for `ro` and `rw`: `ReadInvites` lists the open
  invites, with grants, who made each and when it expires. Never the
  secret.
- **The code:** a version, the daemon's id and a 128-bit random secret,
  written in a URL-safe alphabet, about 80 characters. It is printed once,
  when the invite is made. When the daemon runs without relays and
  discovery ([ADR-0009](ADR-0009-discovery-relays-and-isolated-networks.md)),
  dialing by id alone cannot find it, so the code also carries the
  daemon's direct addresses; otherwise it carries none, so a code copied
  out of the house does not show the home network. (Builder's call,
  2026-12-20.)
- **The daemon keeps invites** in its state directory, with a hash of the
  secret, so a restart does not lose them. An invite works once.
- **A new `Hello` request, `pair`,** carries the secret and the name the
  client proposes for itself (its hostname). The daemon accepts it from a
  key it does not know, as the only request it accepts from such a key,
  and only while at least one invite is open. With no open invite, an
  unknown key is refused before any message is read, as ADR-0002
  promises today. For a wrong, used or expired secret it gives the same
  refusal, which says nothing about the server, and each failure from a
  key or an address doubles the wait before its next try. (Builder's
  call, 2026-12-20.)
- **When the secret matches,** the daemon applies in one transaction,
  under the config lock: `client add` for the key under the proposed name
  (with `-2`, `-3` and so on when the name is taken), then the invite's
  grants. It logs the change as made by the invite's creator, and marks
  the invite used. It answers with the client's name, the daemon's own
  name and the exports granted.
- **On the client,** `irsync pair --code CODE [NAME]` reads the code,
  dials the daemon's id and sends `pair`. On success it saves the server
  as `NAME`, or under the name the daemon gave, and prints the exports it
  may use. `irsync pair HOST` over ssh stays as it is. A client without a
  key is told to run `irsync setup --client=yes` (ADR-0046: no key is
  made silently).

### Exports never hold irsync's own files

The web admin's key and password hash live in the daemon account's config
folder. A device with read-only access to a folder that holds them could
copy the key and become a full admin. So the daemon refuses an export
whose folder contains one of its own folders: the folder of
`irsync.toml`, the folders of its keys and the web admin's files, and its
state directory. An export may not lie inside the state directory either,
whose files the daemon reads back as it runs. (Builder's call: an export
inside the config or a key folder exposes none of those files, and a
config file kept beside the user's own folders, such as
`/srv/irsync.toml`, must not stop `/srv/photos` from being shared.) Decided by the maintainer on 2026-12-20, over hiding
those folders inside every export.

- `irsync export add`, and a change of path by any route, local or
  remote, is refused with a message that names the folder in the way and
  suggests a folder inside it.
- An export that breaks the rule because `irsync.toml` was edited by hand
  is not served; the daemon logs why, naming the export, and serves the
  rest. (Builder's call: refusing to start would take every other export
  down with it.)
- The rule compares real paths, after links are resolved, so a link to
  the config folder does not get around it.
- The cost: the whole home folder can no longer be shared, only folders
  inside it.

### The folder picker

A new admin read, for `rw` only: `ReadFolders` with a path, answered with
the names of the folders directly inside it. Only folders, never files,
never the folders an export may not hold (above), and only under the
daemon's browse roots: a new `[daemon]` key,
`browse_roots`, a list of folders, default the daemon account's home. In
the container image the picker starts at the folders mounted from outside
instead (amended during #1199, above). A path outside the roots is
refused like a path that does not exist.

## Consequences

### What gets better

- A NAS user can set irsync up and connect a laptop with no shell on the
  NAS and no id copied by hand.
- `irsync pair --code` works without the web page too: an invite can be
  made with `irsync remote` (a new `invite` command) and handed to someone
  who has no ssh to the server.
- The page's components are a start for the desktop and mobile apps.

### What gets worse, or harder

- A second service beside the daemon, to install, start, upgrade and
  watch. The container runs both under `irsync serve`.
- The home folder can no longer be exported as a whole.
- The `irsync` binary grows: an HTTPS server, the login and a few hundred
  KB of WebAssembly. Every user carries it, whether they run a web admin
  or not.
- A new toolchain to pin and keep current: `dx` and the
  `wasm32-unknown-unknown` target, and the Dioxus crates under
  `cargo deny`.
- A web login is a new way in. Whoever has the password has the daemon
  account's files.

### Risks

- **The built app is not reproducible.** If `dx` does not give the same
  bytes on two machines, the "check in and compare" rule fails. The first
  step of the work is a small spike that proves it. If it fails, the
  release build makes the app instead, and a source build without it
  serves a page that says so.
- **Dioxus changes under us.** It is before 1.0, and 0.8 is in alpha.
  Pin one version and move with its releases on purpose.
- **The self-signed certificate trains users to click through warnings.**
  The fingerprint in the log is the check. A user with a domain can use
  their own certificate.
- **The setup code leaks through the log.** It is good only until the
  first password is set, and on a NAS the log is shown only to its admin.
- **A weak password.** The page refuses passwords shorter than 12
  characters and slows down failed logins.

## Impact

- **Users:** new `irsync web-admin` and `irsync serve` commands; an export
  that holds irsync's own config or state is refused, or no longer served; `irsync setup --web-admin` and
  `--reset-web-password`; `irsync pair --code`; `irsync remote SERVER
  invite`; the `[daemon] browse_roots` key and the web admin's settings;
  the `web-admin` key and client entry.
- **Wire protocol:** `CreateInvite`, `CancelInvite`, `ReadInvites`,
  `ReadFolders` and their replies in `admin.proto`; the `pair` request and
  its reply in `common.proto`; a `PROTOCOL_VERSION` bump. The daemon's
  refuse-unknown-keys gate learns one exception, for `pair`.
- **Stored state:** invites in the daemon's state directory; the web
  admin's key, certificate and password hash next to its config.
- **Security:** a new login and an unauthenticated `pair` request. Both
  get a section in `book/src/explanation/threat-model.md`. Fuzz the new
  messages (ADR-0033).
- **Platforms:** Linux, macOS and FreeBSD. Not Windows, until it has a
  daemon.
- **Dependencies:** Dioxus and its server side (axum, already in the lock
  through iroh), argon2, and `dx` as a pinned tool. All through
  `cargo deny`.
- **Performance:** none on syncs. Binary size grows; measure it in the
  spike.
- **Documentation:** a how-to "Manage a server from a web page", the
  tutorial's first sync gains the code path, the reference for the new
  commands and keys, the threat model, `CHANGELOG.md`.

## Implementation

In this order, each its own sub-issue of #358:

1. **Spike:** a Dioxus app with one server function, built by `dx` on two
   machines; compare the bytes, measure the binary's growth.
2. **Invites and `irsync pair --code`**, with `irsync remote SERVER
   invite`. Useful on its own.
3. **Exports never hold irsync's own files;** then `ReadFolders` and
   `browse_roots`.
4. **The web admin role** in `irsync setup`: key, client entry, service.
5. **`irsync web-admin`:** HTTPS, certificate, setup code, login.
6. **The pages:** folders, devices, invites, indexing.
7. **`irsync serve`,** and the container image runs `serve --setup`.
8. **The book.**

### How we will know it works

- End-to-end test: a daemon and a web admin on loopback; the setup code,
  a password, an export, an invite; `irsync pair --code` from a client;
  a push into the export.
- Protocol tests for invites: a used, expired, cancelled or wrong secret
  is refused the same way; an invite never grants admin; a name clash gets
  a suffix.
- The audit log names the web admin, and the invite's creator for a pair.
- `ReadFolders` refuses everything outside `browse_roots`, symlinks
  included, and never lists irsync's own folders.
- `export add` of the home folder, of the config folder, of a folder
  inside the state directory, and of a link to any of them, is refused,
  locally and remotely.
- A fresh container, started with no command and no shell, prints the
  setup code, and a laptop pairs with it.
- The checked-in app matches a fresh build in CI.

### When to revisit

- Dioxus stalls, or its desktop and mobile support does not mature.
- The binary grows more than the spike measured, or users who never run
  a web admin complain about it.
- The activity view (#362) needs the web admin to keep state of its own.

## References

- [#358](https://github.com/irsync-dev/irsync/issues/358): the web
  interface.
- [ADR-0037](ADR-0037-admin-service.md): the admin service the web admin
  uses.
- [ADR-0046](ADR-0046-irsync-setup-owns-install.md): `irsync setup` and
  its roles.
- [ADR-0011](ADR-0011-pairing-and-first-use-over-ssh.md): `irsync pair`
  over ssh.
- [ADR-0055](ADR-0055-container-image.md): the container image.
- [ADR-0030](ADR-0030-dependencies-and-pinned-tools.md): how dependencies
  and tools are admitted.
- [Dioxus](https://github.com/DioxusLabs/dioxus): supported platforms, in
  its README.

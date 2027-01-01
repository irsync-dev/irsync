# ADR-0079: Package irsync for Synology as two .spk files on dist.irsync.org

- **Status:** Accepted
- **Date:** 2027-01-01
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `packaging/`, `.github/workflows/packages.yml`, `area:packaging`,
  `os:linux`
- **Issues:** [#1321](https://github.com/irsync-dev/irsync/issues/1321),
  part of [#360](https://github.com/irsync-dev/irsync/issues/360)

## Summary

A new script, `packaging/build-spk.py`, will turn the released
`irsync-x86_64-unknown-linux-musl.tar.xz` into two Synology packages: one
for DSM 7 and one for DSM 6, built from the same files. Each package runs
`irsync serve --setup`, the daemon and the web admin panel, as its own
unprivileged `irsync` user, never root. The user gives that user access to
shared folders in DSM, as for any package. `packages.yml` builds both
packages with each stable release and puts them on `dist.irsync.org`, with
one package source file per DSM version, `synology/dsm7.json` and
`synology/dsm6.json`, so Package Center lists irsync and offers updates.
Betas get a source of their own under `synology/beta/`.

## Context

People who own a Synology NAS often keep much of the data they sync on it.
irsync already runs there as a container (ADR-0055, ADR-0059), but many
Synology owners never use Docker, and Package Center is how they install
apps. #360 collects the work for NAS systems; this record covers Synology.

What irsync has today:

- The Linux release archives are static musl builds, so they run on DSM
  without its libraries. Up to beta.12 they abort on kernels older than
  3.17, which some DSM 6.2 models still run (3.10 on a DS1511+):
  [#1420](https://github.com/irsync-dev/irsync/issues/1420).
- `irsync serve` (`crates/irsync-cli/src/program/serve.rs`) runs the daemon
  and the panel as two child processes, restarts either when it stops, and
  stops both on `SIGTERM`. With `--setup` it first sets up both roles,
  which does nothing when they are set up already. It refuses to run as root.
- irsync keeps its config in `$XDG_CONFIG_HOME/irsync` and its state in
  `$XDG_STATE_HOME/irsync`, as the container image uses
  (`packaging/container/Dockerfile`).
- `packages.yml` builds the `.deb` and `.rpm` files from the published
  release archives, adds them to the signed apt and dnf repo in
  `irsync-dev/packages`, which GitHub Pages serves at
  `https://dist.irsync.org`, and attests them. Releases are immutable once
  published, so no package is attached to them (ADR-0031).

What we learned about Synology packages (checked 2026-12-29):

- **One package cannot install on both DSM 6 and DSM 7.** DSM 7 needs
  `os_min_ver` of at least `7.0-40000` in the package's `INFO`
  ([Breaking Changes in 7.0](https://help.synology.com/developer-guide/breaking_changes.html)),
  and DSM 6 refuses a package that needs a newer DSM. Plex and SynoCommunity
  ship separate DSM 6 and DSM 7 packages for this reason.
- DSM 7 needs `conf/privilege` with `run-as: package`; running as root needs
  Synology's signature. A DSM 7 package home moved to
  `/var/packages/NAME/home`, and the control script's log goes to
  `/var/log/packages/NAME.log`.
- **Package Center fetches a source with a plain GET** and reads a JSON list
  of packages, on DSM 6 and DSM 7 alike, with the device's details in the
  query string. So a static file on GitHub Pages can be a package source;
  several projects run one that way. A static file cannot answer DSM 6 and
  DSM 7 differently, nor stable, beta and alpha.
- The answer is `{"packages": [...]}` for DSM 7 and
  `{"packages": [...], "keyrings": []}` for DSM 6. Each entry gives
  `package`, `version`, `dname`, `desc`, `link`, `md5`, `size`,
  `thumbnail` and the `qinst`, `qupgrade` and `qstart` flags. There is no
  official specification; SynoCommunity's server
  ([spkrepo](https://github.com/SynoCommunity/spkrepo)) is the reference.
- Unsigned packages from a third party install on DSM 6 when Package Center's
  trust level is "Any publisher", and on DSM 7 after the user confirms a
  warning that Synology has not checked the package.

### Requirements

- Install from Package Center on x86_64 Synologys with DSM 6.2 and DSM 7.x,
  by hand or from a package source, and update from that source.
- The daemon and the panel start with the package, at boot, and stop with it.
- Never run as root, on DSM 6 either.
- Keys, config and state survive an upgrade of the package.
- Built from the same release archive as every other Linux package, with no
  second build of irsync.

### Out of scope

- ARM and 32-bit Synologys, unless real users on them turn up.
- Signing the packages: DSM 7 dropped package signing for third parties.
- Alpha releases on a package source.
- A listing in SynoCommunity's catalog.
- Choosing shared folders in the install wizard.
- Other NAS systems (#360).

What a throwaway probe package showed on the maintainer's NAS (2027-01-01,
a DS1511+ on DSM 6.2.4-25556 with kernel 3.10.105, and DSM 7.4):

- DSM 6.2 honours `conf/privilege` with `run-as: package`: it creates the
  package user, and `start-stop-status` runs as that user. `ctrl-script`
  entries with `run-as: root` run the install, upgrade and uninstall
  scripts as root.
- DSM 6 has no `SYNOPKG_PKGVAR`. A `var` folder in the package's folder
  (`/volume1/@appstore/NAME/var`), backed up in `preupgrade` to
  `SYNOPKG_TEMP_UPGRADE_FOLDER` and restored in `postupgrade`, kept the
  keys, config and state across two upgrades. `postinst` links
  `/var/packages/NAME/var` to it, so both DSM versions have the data at the
  same path.
- Shares the user granted to the package user in DSM became readable to it
  after a restart of the package.
- On DSM 7.4, install and upgrade worked with `SYNOPKG_PKGVAR`.
- The packages of `build-spk.py`, with irsync from `main` and the fix for
  #1420, passed the hand test on both: install `0.1.0-beta.13`, the menu
  link opens the panel on 8733, the folder picker starts at `/volume1`, a
  granted shared folder exported and synced to, and the upgrade to `0.1.0`
  kept the setup.
- The package sources of `update-spk-source.py`, served over plain HTTP on
  the LAN, worked on both (a DS1511+ on DSM 6.2.4 and a DS1019+ on DSM 7.1):
  Package Center listed irsync with its icon, installed `0.1.0-beta.13` from
  the beta source and offered `0.1.0` as an update. DSM fetches a source
  with a plain GET and its model, DSM version and update channel in the query
  string, which the static files ignore. It keeps what it fetched: reopening
  Package Center does not fetch again, removing and adding the source does.
  New releases arrive when DSM next checks on its own.
- With the fix for #1420, aws-lc reads `/dev/urandom` on kernel 3.10 and
  first waits until the kernel reports 256 bits of entropy: about 2 seconds
  for the daemon and 5 for the panel at each start, with a line in the log
  every quarter second.

## Options considered

### How the packages are built

- **A. Our own script in `packaging/` (chosen).** An `.spk` is a tar archive
  of an `INFO` file, a `package.tgz` with the program, a few scripts and
  icons. A uv script packs it from the release archive, as
  `build-packages.py` does for `.deb` and `.rpm`. It runs and is tested on
  any Linux, and needs no Synology tools.
- **B. SynoCommunity's `spksrc`.** It compiles irsync from source in a Docker
  toolchain per DSM version, with its own Makefiles. It knows the package
  format well, but it would be a second build of irsync, outside the release
  gate, slow and Docker-only. Worth another look only for a listing in
  SynoCommunity's catalog.

### One package or two

- **One `.spk` for both:** impossible, see the context.
- **Two packages from the same files (chosen),** differing only where DSM 6
  and DSM 7 differ.

### Where the packages are published

- **On `dist.irsync.org` (chosen),** beside the apt and dnf repos, with the
  same path, checks and attestations as the `.deb` and `.rpm` files.
- **On the GitHub release:** the release is immutable once published, and
  `packages.yml` runs after that. Building them before would move the `.spk`
  into the release build (dist and `release.yml`), apart from every other
  package.

### The package source

- **One file for both DSM versions:** DSM 6 and DSM 7 would both see two
  packages named `irsync`. What Package Center then shows or installs is not
  documented. Turned down by the maintainer as too uncertain.
- **One file per DSM version (chosen):** `synology/dsm7.json` and
  `synology/dsm6.json`. Static, and each NAS sees only its own package.
- **A small server that answers by DSM version:** one address, but a server
  to run and keep safe, where today `dist.irsync.org` is static files.

### Access to shared folders

- **The user grants it in DSM (chosen):** Control Panel → Shared Folder →
  Edit → Permissions, the `irsync` user. The usual Synology way; nothing to
  build.
- **The install wizard asks for shares** and grants them: friendlier, but it
  works differently on DSM 6 and DSM 7.

## Decision

### 1. The script

`packaging/build-spk.py`, with `build-spk.sh` and `build-spk.cmd` as for
every uv script:

```sh
packaging/build-spk.sh ARCHIVES VERSION OUT
```

ARCHIVES holds `irsync-x86_64-unknown-linux-musl.tar.xz`. OUT gets
`irsync-VERSION-dsm7-x86_64.spk` and `irsync-VERSION-dsm6-x86_64.spk`. The
same input gives the same bytes: fixed times, owners and order in every tar,
and `gzip -n`, as `build-packages.py` does.

The files the two packages share (the program, the start and stop script,
the icons, the panel's port) live once, under `packaging/synology/`. Only
`INFO`, `conf/privilege` and what DSM 6 needs in their place differ.

### 2. What each package holds

- **`INFO`:** `package="irsync"`, `version`, `os_min_ver` (`7.0-40000` for
  DSM 7, `6.2-23739` for DSM 6; the builder checks the exact build),
  `arch="x86_64"` and the other x86_64 platform names where DSM 6 needs
  them, `maintainer`, `description`, and the panel's address for DSM's
  menu (point 5).
- **`package.tgz`:** `bin/irsync` and `bin/fileset` from the archive,
  `LICENSE`, and the panel's menu entry and port (`app/`). Not the
  offline book: DSM has no way to open it, and the book is online.
- **`conf/privilege`:** `run-as: package`, the user `irsync`. DSM 6 honours the same (see the context); its
  `conf/privilege` adds `ctrl-script` entries that run the install,
  upgrade and uninstall scripts as root, which the data folder needs
  (point 3). `start-stop-status` runs as the package user on both.
- **`scripts/start-stop-status`:** `start` runs `irsync serve --setup` in
  the background, with `XDG_CONFIG_HOME` and `XDG_STATE_HOME` pointing into
  the package's own data folder; `stop` sends `SIGTERM` and waits; `status`
  says whether it runs. Its output goes to the package's log.
- **Icons:** made from `site/favicon.svg` in the sizes each DSM wants (64 and
  256 for DSM 7, 72 and 256 for DSM 6).

### 3. Where config and state live

In the package's data folder, which DSM keeps across upgrades and removes
only when the user asks: `/var/packages/irsync/var` (`SYNOPKG_PKGVAR`) on
DSM 7. On DSM 6, where an upgrade replaces the package's folder, the data lives in
`/volume1/@appstore/irsync/var` (`$SYNOPKG_PKGDEST/var`): `postinst`
hands it to the package user and links `/var/packages/irsync/var` to it,
and `preupgrade` and `postupgrade` carry it across the upgrade, as the
probe did (see the context). On DSM 6 the data goes with the package's folder when the package is
uninstalled; whether DSM 7 keeps it was not checked, so the book says to
copy it first to keep it.

### 4. Shared folders

The user grants the `irsync` user read, or read and write, on a shared
folder in DSM. The book says how, for DSM 6 and DSM 7.

The folder picker should start at the shared folders, not in the package's
own folder. The start script sets `browse_roots` to the `/volumeN` folders
that exist when the config has none, so no change to irsync itself is
planned. When an export cannot be read, the daemon's error says so, and
the book's Synology page says to grant access. If the hand test shows that
is not clear enough, a small change to irsync's messages is in scope.

### 5. The panel

It listens on 8733, as everywhere (the default since #1426). On first start, `irsync serve --setup`
prints the address, the one-time code and the certificate's fingerprint, and
they land in the package's log, `/var/packages/irsync/var/irsync.log` on
both DSM versions, which `start-stop-status log` names for DSM 6's Package
Center. The script keeps one older log once it passes 5 MB, checked at
start and whenever DSM asks for the status, since irsync runs for months. The package adds
a link to the panel in DSM's main menu, and on DSM 7 declares the port so
DSM's firewall offers to open it. (How: the builder's call.)

### 6. Versions

The package's version is the release's version with a build number, which
DSM compares as a number: beta N of X.Y.Z is `X.Y.Z-N`, and the release
itself `X.Y.Z-1000`, so betas come before their release. The package's
description names the release version as released, such as
`0.1.0-beta.12`. The `.spk` file names keep the release version. Stable and beta releases are built; `packages.yml`
skips the step for an alpha.

### 7. The package source

A second script, `packaging/update-spk-source.py`, adds the new packages to
the `synology/` folder of the packages repo and writes the source files.
There are two sources, as the apt and dnf repos have channels
(`update-repo.py`), and each serves the releases above it too:

- **stable:** `synology/dsm7.json` and `synology/dsm6.json`, stable
  releases only;
- **beta:** `synology/beta/dsm7.json` and `synology/beta/dsm6.json`, the
  newest of the stable and beta releases.

Each channel keeps its `.spk` files in its own folder, `synology/` and
`synology/beta/`, as apt and dnf keep a pool per channel, so a newer beta
never pushes a stable package out. Each file lists only its own DSM's
package, with `link`, `md5`, `size` and the icons' addresses. Each file lists only the newest
version, one entry, as SynoCommunity's server answers: two entries named
`irsync` would bring back the doubt that ruled out a shared file. Each folder
keeps the newest three versions' `.spk` files, as `update-repo.py` does, for
anyone who installs by hand, and the script is safe to run again. Users add
`https://dist.irsync.org/synology/dsm7.json` or `.../dsm6.json`, or the
`beta/` ones, in Package Center → Settings → Package Sources.

### 8. In the release

`packages.yml` gets two steps after "Build the packages": build the `.spk`
files, and add them to the source. `repo-version.sh` knows them: `has` counts a stable or beta release
as published only with both `.spk` files in each Synology channel that
serves it, so a re-run builds what is missing, and `copy` collects them
with the `.deb` and `.rpm` files, so they are attested the same way.
(`distribute-check.py` only decides which parts of a release run, and
looks at no files.) The page of
`dist.irsync.org` (`repo_page.py`) links to the packages and the source
addresses of the most stable channel that has them, as it does for apt
and dnf.

### Calls left to the builder

- The menu link and port declaration of the panel: `app/config` and
  `app/irsync.sc` in `packaging/synology/`, checked by the hand test.

## Consequences

### What gets better

- Synology owners install irsync like any other app, without Docker, and
  get updates from Package Center.
- The packages come from the same tested archive as every other Linux
  package, with the same attestations.

### What gets worse, or harder

- Two more files per stable release, and one more format whose rules
  Synology documents only in part.
- Every change to the packages needs a test on a real NAS; CI can only check
  their structure.
- On DSM 6, users must set Package Center's trust level to "Any publisher";
  on DSM 7, confirm a warning at every install and upgrade.

### Risks

- A NAS moved from DSM 6 to DSM 7 needs the DSM 7 package, and nothing moves
  the DSM 6 data folder into DSM 7's. Not tried: the maintainer's DSM 6 NAS
  cannot run DSM 7. The book says to copy `/var/packages/irsync/var` first,
  or to pair the devices again.
- DSM's undocumented source format may change in a later DSM 7 release. The
  test after a DSM update catches it.
- DSM 6 models on kernel 3.10 need a release with the fix for #1420. The
  book's Synology page names the first such release, and says that older
  models wait a few seconds at start.

## Impact

- **Users:** a new way to install on Synology, from `dist.irsync.org`.
- **Wire protocol:** None.
- **Stored state:** the daemon's config, keys and state in the package's
  data folder on the NAS.
- **Security:** irsync runs as the package user, never root, with access only
  to the shared folders the user grants. The packages are unsigned, as DSM 7
  allows no other; the release attests them.
- **Platforms:** x86_64 Synology, DSM 6.2 and DSM 7.x.
- **Dependencies:** None: Python's own `tarfile`, `json` and `hashlib`. The
  icons are made from the SVG once and checked in, or with a tool
  `dev-setup.py` installs.
- **Performance:** None.
- **Documentation:** a new how-to, "Run irsync on a Synology NAS", next to
  "Run the daemon in a container": add the source or install by hand, grant
  folders, open the panel. `releasing.md` for the new steps, and
  `CHANGELOG.md`.

## Implementation

Each its own pull request:

1. `build-spk.py` and `packaging/synology/`, with tests, and both packages
   checked by hand on DSM 7.4 and DSM 6.2: install, set up the panel, export
   a shared folder, sync to it, upgrade to a newer build, remove.
2. `update-spk-source.py` with tests, and the two steps in `packages.yml`
   and the checks of `distribute-check.py`; tried once with a dry run.
3. The page of `dist.irsync.org` and the book.

### How we will know it works

- Tests in `packaging/tests` open each built `.spk`: `INFO` has the fields
  and `os_min_ver` of its DSM, `conf/privilege` says `run-as: package`, the
  program runs (`irsync --version`) from `package.tgz`, and two builds give
  the same bytes.
- Tests for the source files: each lists only its own DSM's newest package
  of its channel, with the right `md5` and `size`, and DSM 6's has
  `keyrings`; a beta goes into the beta source only, a stable release into
  both.
- By hand, on the maintainer's DSM 7.4 and DSM 6.2, for the first release,
  whenever the package's files change, and after a DSM update on either
  machine: add the source, install, update. Not a step of every release:
  the packages differ from release to release only in the program.

### When to revisit

- Users ask for ARM or older Synologys.
- Alpha testers on Synology want a source of their own.
- Synology changes the package source format or how DSM trusts packages.

## References

- [#1321](https://github.com/irsync-dev/irsync/issues/1321): the issue;
  [#360](https://github.com/irsync-dev/irsync/issues/360): NAS systems.
- [ADR-0055](ADR-0055-container-image.md), [ADR-0059](ADR-0059-web-admin-with-dioxus.md):
  the container image and `irsync serve`.
- [ADR-0031](ADR-0031-release-gate-and-verifiable-files.md): immutable
  releases and packages on `dist.irsync.org`.
- Synology, [Breaking Changes in 7.0](https://help.synology.com/developer-guide/breaking_changes.html)
  and the [INFO fields](https://help.synology.com/developer-guide/synology_package/INFO_necessary_fields.html).
- SynoCommunity, [spkrepo](https://github.com/SynoCommunity/spkrepo): the
  package source format, in `spkrepo/views/nas.py`.
- [synology-spk-feed protocol notes](https://github.com/SoulInfernoDE/synology-spk-feed/blob/main/docs/protocol.md):
  what DSM 7.4 sends and accepts, measured.

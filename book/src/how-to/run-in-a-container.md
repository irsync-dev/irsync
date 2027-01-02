# Run the daemon in a container

Every release of irsync comes as a container image too, for Docker,
Podman and the NAS systems that install apps as containers, such as
TrueNAS SCALE and Synology's Container Manager. The image runs the irsync
daemon and its web admin panel, so a server needs nothing else installed.
On TrueNAS, follow [Run the daemon on TrueNAS](run-on-truenas.md) instead: it
takes you through the TrueNAS web interface.

The image is `ghcr.io/irsync-dev/irsync`, on the GitHub Container
Registry. It runs on 64-bit Intel and AMD (`linux/amd64`) and 64-bit ARM
(`linux/arm64`), such as a Raspberry Pi 4 or 5 with a 64-bit system.
Docker picks the right one for the machine.

## Tags

| Tag | Moves to |
| --- | --- |
| `latest` | The newest stable release |
| `1.2` | The newest release of the line 1.2: `1.2.0`, then `1.2.1` |
| `1` | The newest stable release of 1.x (from 1.0 on) |
| `1.2.3` | Exactly that release. It never moves. |
| `beta` | The newest beta or stable release, whichever is newer |
| `alpha` | The newest release of any kind |
| `1.2.3-beta.1` | Exactly that pre-release |

`latest` and the line tags only ever hold stable releases. A tag such as
`1.2` follows the fixes of a line without jumping to the next one.

Until irsync 0.1.0 is out, there are only betas: use `beta`, or a
version such as `0.1.0-beta.12`.

## What is in the image

The image holds `irsync` and `fileset`, taken unchanged from the
release's Linux tarballs, and nothing else that runs: no shell and no
package manager. It runs as the user `nonroot`, uid 65532, never as root.
Without a command it starts [`irsync serve --setup -vv`](../reference/command-line.md#irsync-serve):
on the first start it makes the keys of the daemon and of the web admin panel,
then it runs both and logs to the container's output, each line marked
`daemon:` or `panel:`. With a command, it runs that `irsync`
command instead: `docker run --rm ghcr.io/irsync-dev/irsync:beta --version`.

The web admin panel, an app in the browser for managing the daemon, listens
on port 8733, over HTTPS. The image declares that port, so a NAS's container screen offers to
map it.

It uses three folders, which you mount from outside:

| Folder | Holds |
| --- | --- |
| `/config` | `irsync/irsync.toml`, the keys of the daemon and the web admin panel, and the web admin panel's certificate and password |
| `/state` | `irsync/`, the index of every export and the interrupted sessions |
| `/data` | Your files. Export folders under it. |

`/config` and `/state` are the config and state folders of
[Files and state](../reference/files-and-state.md), set with
`XDG_CONFIG_HOME=/config` and `XDG_STATE_HOME=/state`. Keep both: without
`/config` the daemon gets a new key, and every client loses it; without
`/state` an interrupted sync starts again from scratch. The daemon warns
at start when either is not mounted.

Mount each folder you want to sync from the host, under `/data`. A
folder that is not mounted lives in the container's own files, which are
lost when the container is replaced, as on every upgrade. So irsync
exports only folders on a mount: `export add` refuses any other, and the
[web admin panel](web-admin-panel.md)'s folder picker shows only those. The image tells irsync it
runs in a container with `IRSYNC_CONTAINER=1`.

## Set it up

These steps use Docker and named volumes, which take the image's user as
owner. Podman takes the same commands with `podman` in place of `docker`.
Pick the tag in `IMAGE` first:

```sh
IMAGE=ghcr.io/irsync-dev/irsync:beta
```

1. Start it. Put the folders you want to sync under `/data`, here
   `/srv/photos` from the host:

   ```sh
   docker run -d --name irsync --restart unless-stopped --network host \
     -v irsync-config:/config -v irsync-state:/state \
     -v /srv/photos:/data/photos \
     $IMAGE
   ```

2. Read what it printed: `docker logs irsync`. The `daemon` line near the
   top holds the daemon's ID; clients connect to it. The web admin panel's lines
   say where to finish its setup in a browser, with a one-time code:

   ```text
   panel: Finish setup at https://mynas:8733/
   panel:   one-time code: 4F7K-92QD
   ```

   The page is one way to manage the daemon; the commands in the next step
   are the other.

3. Export the folder and grant your client access, with the client's ID
   (the `client` line of `irsync id list` on the client):

   ```sh
   docker exec irsync irsync export add photos:/data/photos
   docker exec irsync irsync client add myclient <client-id>
   docker exec irsync irsync grant add photos myclient
   ```

   The daemon takes the new export and grant from the next connection.

4. On the client, give the server a name and sync, as in
   [Your first sync](../tutorial/first-sync.md):

   ```sh
   irsync server add myserver <server-id>
   irsync -av ~/Photos/ myserver:photos/
   ```

The files the daemon writes belong to uid 65532. To have them belong to
your own account instead, see [Run it as your own user](#run-it-as-your-own-user).

`irsync pair` does not set up a daemon in a container: it installs irsync on
the server over ssh. Use the steps above.

### The network

`--network host` gives the daemon the host's addresses. Clients on the
same network then find it directly, and others connect straight to it more
often, without going through a relay. On a NAS, pick the host network in its
container settings.

Without it, the daemon still works: it reaches clients through a relay
and makes a direct path where the routers allow. It needs no open port in
either case. The web admin panel does: publish it with `-p 8733:8733`. To publish a port anyway, fix it in `irsync.toml`
(`listen = ["0.0.0.0:4433"]` under `[daemon]`, see
[Configuration](../reference/configuration.md#daemon)) and publish it with
`-p 4433:4433/udp`.

When another program already uses port 8733, give the panel a port of its own.
The command then replaces the image's, so name all of it:

```sh
docker run -d --name irsync ... $IMAGE serve --setup -vv --panel-listen 8734
```

## With Docker Compose

The same daemon as a `compose.yaml`:

```yaml
services:
  irsync:
    image: ghcr.io/irsync-dev/irsync:beta
    restart: unless-stopped
    network_mode: host
    volumes:
      - irsync-config:/config
      - irsync-state:/state
      - /srv/photos:/data/photos
volumes:
  irsync-config:
  irsync-state:
```

Start it with `docker compose up -d`; `docker compose logs irsync` shows the
daemon's ID and the web admin panel's code. Run the management commands with
`docker compose exec irsync irsync ...`.

## Run it as your own user

On a NAS the shared folders usually belong to a user of their own, and
the files irsync writes should too. Give the container that user's uid
and gid with `--user` (Compose: `user: "1000:1000"`), and mount folders
that user owns. Named volumes don't work here, since they belong to
uid 65532; use folders on the host:

```sh
mkdir -p /srv/irsync/config /srv/irsync/state
docker run -d --name irsync --restart unless-stopped --network host --user 1000:1000 \
  -v /srv/irsync/config:/config -v /srv/irsync/state:/state \
  -v /srv/photos:/data/photos \
  $IMAGE
```

irsync refuses a config file or a key that belongs to another user or
that other users may read, as everywhere (see
[File permissions](../reference/configuration.md#file-permissions)). Run
every command with the same `--user`.

## Look after it

- **Logs:** `docker logs irsync`. The daemon and the web admin panel log at info
  level. When either one stops, `irsync serve` starts it again.
- **Health:** `docker ps` shows the container as `healthy` while the daemon runs
  and the web admin panel answers. The image runs
  [`irsync health`](../reference/command-line.md#irsync-health) for that every
  30 seconds; `docker exec irsync irsync health` says what is wrong. Docker only
  shows it and restarts nothing. Podman leaves the image's check out: give it
  one with `--health-cmd '["irsync", "health"]'`.
- **Settings:** the [management commands](../reference/management.md) run
  with `docker exec irsync irsync ...`. To apply a change to `[daemon]`,
  send the daemon SIGHUP: `docker kill -s HUP irsync`. See
  [Change exports and settings](change-exports.md).
- **Upgrade:** pull the new image and start a new container with the same
  folders. The key, the exports and the index stay in the volumes:

  ```sh
  docker pull $IMAGE
  docker rm -f irsync
  docker run -d --name irsync ...   # the same command as before
  ```

  With Compose: `docker compose pull && docker compose up -d`.
- **Long-distance links:** the daemon may log that the kernel limits UDP
  buffers. A container cannot raise that limit itself; run the `sysctl`
  command it prints on the host.

## Verify the image

Each image is built by irsync's release workflow from the release's own
files, and carries two proofs of it in the registry. Either check
shows that the image is the one that workflow published.

With the [GitHub CLI](https://cli.github.com/), logged in:

```sh
gh attestation verify oci://ghcr.io/irsync-dev/irsync:0.1.0-beta.14 --repo irsync-dev/irsync
```

With [cosign](https://docs.sigstore.dev/cosign/system_config/installation/), without a GitHub account:

```sh
cosign verify ghcr.io/irsync-dev/irsync:0.1.0-beta.14 \
  --certificate-identity-regexp '^https://github.com/irsync-dev/irsync/\.github/workflows/publish-container\.yml@refs/tags/v' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
```

The image itself is not signed with the offline release key; the
binaries in it are the ones on the release, which are. See
[Verify a download](verify-a-download.md).

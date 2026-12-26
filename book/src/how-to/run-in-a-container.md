# Run the daemon in a container

Every release of irsync comes as a container image too, for Docker,
Podman and the NAS systems that install apps as containers, such as
TrueNAS SCALE and Synology's Container Manager. The image runs the irsync
daemon, so a server needs nothing else installed.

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
Without a command it starts `irsync daemon -vv`, which logs to the
container's output. With one, it runs that `irsync` command:
`docker run --rm ghcr.io/irsync-dev/irsync:beta --version`.

It uses three folders, which you mount from outside:

| Folder | Holds |
| --- | --- |
| `/config` | `irsync/irsync.toml` and the daemon's key, `irsync/daemon_ed25519` |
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
web admin's folder picker shows only those. The image tells irsync it
runs in a container with `IRSYNC_CONTAINER=1`.

## Set it up

These steps use Docker and named volumes, which take the image's user as
owner. Podman takes the same commands with `podman` in place of `docker`.
Pick the tag in `IMAGE` first:

```sh
IMAGE=ghcr.io/irsync-dev/irsync:beta
```

1. Make the daemon's key, once. It goes into the `irsync-config` volume:

   ```sh
   docker run --rm -v irsync-config:/config $IMAGE id add daemon
   ```

   It prints the daemon's ID on the `daemon` line. Clients connect to it.

2. Start the daemon. Put the folders you want to sync under `/data`, here
   `/srv/photos` from the host:

   ```sh
   docker run -d --name irsync --restart unless-stopped --network host \
     -v irsync-config:/config -v irsync-state:/state \
     -v /srv/photos:/data/photos \
     $IMAGE
   ```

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
either case. To publish a port anyway, fix it in `irsync.toml`
(`listen = ["0.0.0.0:4433"]` under `[daemon]`, see
[Configuration](../reference/configuration.md#daemon)) and publish it with
`-p 4433:4433/udp`.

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

Make the key first with `docker compose run --rm irsync id add daemon`,
then `docker compose up -d`. Run the management commands with
`docker compose exec irsync irsync ...`.

## Run it as your own user

On a NAS the shared folders usually belong to a user of their own, and
the files irsync writes should too. Give the container that user's uid
and gid with `--user` (Compose: `user: "1000:1000"`), and mount folders
that user owns. Named volumes don't work here, since they belong to
uid 65532; use folders on the host:

```sh
mkdir -p /srv/irsync/config /srv/irsync/state
docker run --rm --user 1000:1000 -v /srv/irsync/config:/config $IMAGE id add daemon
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

- **Logs:** `docker logs irsync`. The daemon logs at info level.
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
gh attestation verify oci://ghcr.io/irsync-dev/irsync:0.1.0-beta.12 --repo irsync-dev/irsync
```

With [cosign](https://docs.sigstore.dev/cosign/system_config/installation/), without a GitHub account:

```sh
cosign verify ghcr.io/irsync-dev/irsync:0.1.0-beta.12 \
  --certificate-identity-regexp '^https://github.com/irsync-dev/irsync/\.github/workflows/publish-container\.yml@refs/tags/v' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
```

The image itself is not signed with the offline release key; the
binaries in it are the ones on the release, which are. See
[Verify a download](verify-a-download.md).

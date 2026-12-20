# ADR-0055: Publish a container image with each release

- **Status:** Proposed
- **Date:** 2026-12-20
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `area:packaging`, `area:ci`, `area:security`
- **Issues:** [#359](https://github.com/irsync-dev/irsync/issues/359)
- **Pull requests:** [#943](https://github.com/irsync-dev/irsync/pull/943)
- **Supersedes:** none

## Summary

Every release gets a container image for `linux/amd64` and `linux/arm64`,
built from the release's own Linux musl tarballs on a small distroless
base. The distribute run pushes it to the GitHub Container Registry. It
is checked before any tag points at it, then signed with cosign and given
a GitHub build provenance attestation.

## Context

Many servers and NAS systems install apps as containers: TrueNAS SCALE,
Synology's Container Manager, Unraid, and anything run with Docker
Compose. Today irsync reaches them only through the tarballs, the
installer, apt or dnf, none of which those systems use for apps (#359).

How a release is published today
([ADR-0031](ADR-0031-release-gate-and-verifiable-files.md),
[ADR-0045](ADR-0045-release-from-a-prerelease-run.md)):

- The release gate attests every file and leaves a draft release; the
  maintainer signs it offline with minisign and publishes it, which makes
  it immutable.
- `release-distribute.yml` then runs on the new tag and calls one
  workflow per channel (`packages.yml`, `publish-homebrew.yml`,
  `publish-winget.yml`, `publish-crates.yml`). Their secrets live in the
  `release` environment, which opens only on a `v*` tag after an
  approval.
- The Linux release targets are `x86_64-unknown-linux-musl` and
  `aarch64-unknown-linux-musl`: static binaries. `packages.yml` already
  builds the `.deb` and `.rpm` files from those two tarballs rather than
  compile again.

What the daemon needs at run time:

- Its config and key in `$XDG_CONFIG_HOME/irsync`, its state in
  `$XDG_STATE_HOME/irsync` ([Files and state](../../book/src/reference/files-and-state.md)).
  It refuses a config or key that belongs to another user.
- CA certificates: `reqwest`, used by iroh for relays and DNS over
  HTTPS, checks servers against the system's store
  (`rustls-platform-verifier`).
- Nothing else: no shell, no other program.

Constraints not ours to change:

- A new package on ghcr.io starts private, and only the web interface
  makes it public.
- BuildKit adds its own provenance as an extra manifest whose platform is
  `unknown/unknown`; some NAS app stores list that as a platform.

### Requirements

- Must: one image name serves both platforms (a multi-arch index).
- Must: the binaries in the image are the released ones, byte for byte,
  so the image adds no build that the release did not test.
- Must: secrets and pushes only in the `release` environment, as for the
  other channels.
- Must: anyone can check that an image came from irsync's release
  workflow, without trusting the registry.
- Must: no tag points at an image before it was checked.
- Must: the floating tags follow the channels the other installers have
  (#523), and a patch to an older line never moves `latest`.
- Should: rebuilding from the same release gives the same digest, so a
  re-run of the distribute workflow is harmless.
- Should: the image runs as a user other than root.

### Out of scope

- Other platforms (32-bit ARM, Windows containers). The musl targets are
  the only Linux targets the release builds.
- An image for `main` or for nightly builds.
- A Helm chart, or templates for a NAS app catalogue.
- Signing the image with the offline minisign key. That key never comes
  near GitHub, and the image is pushed by a workflow.

## Options considered

### Registry: ghcr.io, Docker Hub, or both

ghcr.io needs no extra secret (the job's token pushes) and sits next to
the repository. Docker Hub is where many NAS app stores and people look
first, but needs an account, a token kept in the `release` environment,
and has pull limits for anonymous users. Copying the same index there
later is a small step on top of ghcr.io (`docker buildx imagetools
create`, then the same signature and attestation), so we start with
ghcr.io alone.

### Build: from the release tarballs, or compile in a Dockerfile

Compiling inside a Dockerfile needs a Rust toolchain image, emulation for
arm64 or a cross toolchain, and gives binaries that no release test ran.
Copying the tarballs' binaries needs nothing but `COPY`, so buildx builds
both platforms on one runner without emulation, and the image holds
exactly the files people can check with minisign.

### Base: scratch, distroless static, or Alpine

`scratch` has no CA certificates, no `/etc/passwd` and no time zone
data, which we would then have to supply and keep up to date. Alpine
adds a shell and a package manager the daemon does not use. Google's
`distroless/static` has exactly the three things and a `nonroot` user
(uid 65532), is rebuilt when Debian updates them, and Dependabot can move
its digest.

### Provenance and signing: BuildKit's, GitHub's attestation, cosign

BuildKit's provenance adds the `unknown/unknown` manifest. GitHub's
attestation (`actions/attest`) is what every other release file has
(`gh attestation verify`), and pushed to the registry it sits beside the
image. A cosign keyless signature is what container tools check
(Kubernetes admission policies, `cosign verify`), and needs no GitHub
account. Both use the run's OIDC identity, so no key is stored.

## Decision

We will build the image in a new reusable workflow,
`publish-container.yml`, which `release-distribute.yml` calls for every
release tag that gets packages, in the `release` environment. It:

1. downloads the two Linux musl tarballs from the release, checks each
   against its attestation and its `.sha256`, and lays out the build
   context (`packaging/container/image.sh context`);
2. builds both platforms from `packaging/container/Dockerfile` with a
   BuildKit of pinned version, with every timestamp set to the tagged
   commit's time, OCI labels on each image and OCI annotations on the
   index, and BuildKit's own provenance and SBOM off;
3. pushes the index to `ghcr.io/irsync-dev/irsync` by digest only, pulls
   it and checks it (`image.sh smoke`: runs as uid 65532, prints the
   version, makes a key, starts the daemon);
4. tags it there with what `.github/scripts/container-tags.sh` prints,
   checking that every tag names the same digest;
5. signs the digest with cosign, keyless, and attests it with
   `actions/attest`, pushed to the registry.

The job needs no secret, but runs in the `release` environment all the
same, so it waits for the same approval as the other channels. Docker Hub
is left out for now.

A dry run of the distribute workflow builds the `linux/amd64` image,
checks it and pushes nothing.

The image is `distroless/static-debian13:nonroot`, pinned by digest, with
`irsync`, `fileset` and `LICENSE` added. It runs as uid 65532, sets
`XDG_CONFIG_HOME=/config` and `XDG_STATE_HOME=/state`, works in `/data`,
and starts `irsync daemon -vv` unless given another `irsync` command.
`/config`, `/state` and `/data` exist and belong to uid 65532, so named
volumes start out writable. It declares no `VOLUME`: an anonymous volume
would hide the key in a place nobody backs up.

The tags: the version (`1.2.3`, `1.2.3-beta.1`) always; for a stable
release `X.Y`, `X` (from 1.0 on) and `latest` when it is the newest of
each; `beta` when it is the newest beta or stable release; `alpha` when
it is the newest release. Versions are ordered as SemVer orders them.

## Consequences

### What gets better

- Docker, Podman, Compose and NAS users install and upgrade irsync with
  the tools they already use, on both 64-bit platforms.
- The image adds no new binaries to trust: they are the release's, and
  the image can be checked with `gh attestation verify` or `cosign verify`.

### What gets worse, or harder

- People who look for images only on Docker Hub won't find it there.
- Two more pins to keep current by hand: the BuildKit image in the
  workflow, and cosign in the install step. Dependabot moves the base
  image.
- The daemon in a container has the host's UDP buffer limits and cannot
  raise them; the book tells people to run the `sysctl` on the host.
- `irsync pair` cannot set up a daemon in a container. People set it up
  with the management commands through `docker exec`.

### Risks

- The smoke test runs the amd64 image only. An arm64 image with a broken
  layout would go out unnoticed. The binaries are the tested release
  files and the layout is the same `COPY` for both, so the risk is small;
  an arm64 runner could run the same check later.
- If a rebuild does not give the same digest (a BuildKit change), a
  re-run moves the tags to a new digest with its own signature and
  attestation. Both images hold the same files.

## Impact

- **Users:** a new way to install. Nothing changes for the other ways.
- **Wire protocol:** None.
- **Stored state:** None. The image keeps the usual layout under
  `/config/irsync` and `/state/irsync`.
- **Security:** the image runs as a user other than root, holds no shell,
  and is signed and attested. A client with `all_paths` reaches what the
  daemon's account reaches inside the container, `/config` included, as
  it reaches `~/.config` on any other server.
- **Platforms:** Linux on amd64 and arm64 only.
- **Dependencies:** no new crates. New in the release workflow:
  `distroless/static`, BuildKit and cosign, each pinned.
- **Performance:** None.
- **Documentation:** a new how-to, [Run the daemon in a container](../../book/src/how-to/run-in-a-container.md);
  [Releasing](../../book/src/contributing/releasing.md) gains the
  container step and its one-time setup.

## Implementation

- `packaging/container/Dockerfile` and `image.py` (context, build, smoke),
  with tests in `packaging/tests/test_container.py`.
- `.github/scripts/container-tags.py`, tested in
  `.github/scripts/tests/test_release_scripts.py`.
- `.github/workflows/publish-container.yml`, called from
  `release-distribute.yml` when `distribute-check.sh` prints
  `container=true` (the same releases as the packages).
- One-time setup: making the ghcr.io package public.

### How we will know it works

- The tests of `container-tags.sh` and `image.sh`, in CI.
- A dry run of the distribute workflow on a release builds and checks the
  image.
- On the first real release: `docker run --rm ghcr.io/irsync-dev/irsync:VERSION --version`
  on both platforms, and the two verify commands of the book chapter.

### When to revisit

- A new Linux release target, such as 32-bit ARM.
- People asking for an image of `main`, or for a NAS app catalogue entry.
- People asking for the image on Docker Hub: add a copy of the same
  index there, signed and attested the same way.

## References

- [#359](https://github.com/irsync-dev/irsync/issues/359): the request.
- [ADR-0031](ADR-0031-release-gate-and-verifiable-files.md): the
  `release` environment and attestations on every release file.
- [ADR-0043](ADR-0043-target-tiers.md): the musl targets are Tier 1.
- [Sigstore cosign](https://docs.sigstore.dev/cosign/signing/signing_with_containers/):
  keyless signing of container images.
- [OCI image annotations](https://github.com/opencontainers/image-spec/blob/main/annotations.md):
  the `org.opencontainers.image.*` keys.

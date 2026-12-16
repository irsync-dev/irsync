# ADR-0048: Sign and notarize the macOS release builds where they are built

- **Status:** Accepted
- **Date:** 2026-12-15
- **Author:** Michael Wildpaner @lambdanature (drafted with Claude)
- **Areas:** `area:packaging`, `area:ci`, `area:security`, `os:macos`
- **Issues:** [#370](https://github.com/irsync-dev/irsync/issues/370)
- **Pull requests:** [#778](https://github.com/irsync-dev/irsync/pull/778), [#789](https://github.com/irsync-dev/irsync/pull/789), [#794](https://github.com/irsync-dev/irsync/pull/794)
- **Supersedes:** nothing

## Summary

The Mac builds of `irsync` and `fileset` get a Developer ID signature with
the hardened runtime and are notarized by Apple, in the prerelease run that
builds them, and only in prerelease runs of a `release-X.Y` branch. The
signing secrets live in a new environment, `macos-signing`, that only
those branches can open. Everything made from the binaries afterwards (the
tarball, its checksum, `sha256.sum`, the installers and the Homebrew
formula) is then made from the signed files, so nothing after the build
changes. The tarball stays the only Mac download; `.pkg`, `.dmg` and the
Mac App Store are left out for now.

## Context

What #370 found, still true:

- The Mac build (`aarch64-apple-darwin`, Tier 1; `x86_64-apple-darwin`,
  Tier 3 in `prerelease-extra.yml`) carries only the linker's ad-hoc
  signature. Gatekeeper blocks a tarball downloaded in a browser, because
  the browser marks it as downloaded. `install.sh` (curl) and Homebrew
  don't mark files, so they work.
- macOS privacy grants (TCC: access to `~/Documents`, `~/Desktop`,
  removable drives) are tied to the code signature. An ad-hoc signature
  is a new identity with every build, so the daemon may lose its grants on
  every upgrade. A Developer ID signature with a fixed identifier keeps the
  same identity across releases.

What the release flow adds to that ([ADR-0045](ADR-0045-release-from-a-prerelease-run.md)):

- **A release builds nothing.** The release gate puts the files of one
  green `prerelease.yml` run of `release-X.Y` on the draft. Those files are
  the ones that were tested.
- **The checksums are baked in.** `sha256.sum`, each `.sha256`,
  `irsync-installer.sh`, `irsync-installer.ps1` and the Homebrew formula
  hold the tarballs' SHA-256, and they are made in the same run
  (`build-global-artifacts`). Signing changes the binaries, so it has to
  happen before the tarball is packed, or all of those have to be made
  again.
- **Secrets.** Every Actions secret lives in an environment
  (`tools/github_settings.py`). `release` opens only for `v*` tags, after
  an approval, so no build job can use it: a prerelease run runs on a
  branch.
- **dist 0.34** can sign Mac binaries in `build-local-artifacts`
  (`CODESIGN_IDENTITY`, `CODESIGN_CERTIFICATE`,
  `CODESIGN_CERTIFICATE_PASSWORD`, optional `CODESIGN_OPTIONS`, in
  `cargo-dist/src/sign/macos.rs`). It does not notarize ("In the future,
  this module will also support notarization").
- **Attestations** are made by the gate at promotion, after the files
  exist, so they cover signed files without any change.

### Requirements

- Must: every Mac binary on a release has a Developer ID Application
  signature with the hardened runtime and a secure timestamp, and was
  accepted by Apple's notary service.
- Must: the signature's identifier stays the same across releases
  (`org.irsync.irsync`, `org.irsync.fileset`), so TCC grants survive
  upgrades.
- Must: the files on a release are still exactly the files of one tested
  prerelease run (ADR-0045).
- Must: a pull request, a fork or `main`'s nightly run can't use the
  signing secrets.
- Must: a release can still be made if Apple's service is down for a day,
  by re-running the prerelease run later.
- Should: nothing changes for Linux, Windows, FreeBSD, or for a
  developer building on their own Mac.

### Out of scope

- A `.pkg`, a `.dmg`, a Homebrew cask, the Mac App Store (see below).
- A universal binary. The Intel build stays Tier 3
  ([ADR-0043](ADR-0043-target-tiers.md)), signed the same way when it is
  built.

## Options considered

### Where the binaries are signed

#### Option A: in the prerelease run that builds them (chosen)

`release.yml`'s `build-local-artifacts` job for `aarch64-apple-darwin`
(and `prerelease-extra.yml`'s Intel job) opens `macos-signing` on a
`release-X.Y` branch, lets dist sign, then notarizes the two binaries
before dist packs them.

- **Good:** the tested files are the released files, signed; every
  checksum, installer and formula is made from them as today; the secrets
  are used only on branches the maintainer controls.
- **Bad:** each nightly prerelease run of a release branch signs and
  notarizes (a few minutes, needs Apple's service); the environment
  has to be wired into `release.yml`, which dist writes
  (`release-yml.sh` post-processes it, as it does for the timeouts and the
  build setup).
- **Cost to reverse:** drop the environment and the steps.

#### Option B: in the release gate, after the files are downloaded

- **Good:** secrets touch only the release, after the gate starts.
- **Bad:** the gate would unpack, sign, notarize and repack the tarball,
  then remake `sha256.sum`, both installers and the formula: a second
  build of everything that holds a checksum, and the released tarball is
  no longer the tested one byte for byte. It breaks ADR-0045's main rule.

#### Option C: on the maintainer's Mac, in `sign-release.sh`

- **Bad:** the draft's files are attested and checksummed already;
  changing them means the same remake as B, on a laptop, outside CI.

### What to ship on the Mac

#### Tarball plus Homebrew formula, as today (chosen)

- A notarized bare binary can't carry its notarization ticket (a "staple"
  needs a bundle, a `.pkg` or a `.dmg`), so Gatekeeper checks it online the
  first time. That is enough for a CLI.
- `install.sh`, `irsync pair` and Homebrew get the signed binaries with no
  change, since they use the same tarball.

#### `.pkg`

- **Good:** stapled ticket, works offline; what admins deploy with MDM;
  could install the launchd file and man pages system-wide.
- **Bad:** needs a second certificate (Developer ID Installer), a
  system-wide install that `irsync setup` (ADR-0046) doesn't expect, and an
  uninstaller story. Worth it when someone asks for MDM.

#### `.dmg`, Homebrew cask, Mac App Store

- `.dmg` suits drag-to-Applications apps, not a CLI plus daemon.
- A cask would only wrap a `.pkg`.
- The App Store requires the App Sandbox, which a daemon that syncs
  arbitrary folders can't live in.

## Decision

We will sign and notarize the Mac binaries in the prerelease run that
builds them, on `release-X.Y` branches only, and keep shipping them in the
tarball.

1. **Environment `macos-signing`**, in `tools/github_settings.py`: deployment
   policy `release-*` branches only, no required reviewer (nightly runs
   must not wait), holding:
   - `CODESIGN_CERTIFICATE` (the Developer ID Application certificate and
     key, as base64 `.p12`), `CODESIGN_CERTIFICATE_PASSWORD`,
     `CODESIGN_IDENTITY` (`Developer ID Application: NAME (TEAMID)`);
   - `NOTARY_KEY` (an App Store Connect API key, `.p8`), `NOTARY_KEY_ID`,
     `NOTARY_ISSUER`. An API key, not an Apple ID password: it can be
     limited and revoked on its own.
2. **Signing.** `release-yml.sh` gives the `aarch64-apple-darwin` build job
   `environment: macos-signing` when the run's ref is a `release-*`
   branch, and passes the secrets as dist's `CODESIGN_*` variables, with
   `CODESIGN_OPTIONS=runtime`. A step after the build runs
   `codesign --verify --strict` and checks the identifier and team.
3. **Notarizing.** A step of our own, `.github/scripts/notarize-macos.py`,
   zips `irsync` and `fileset`, runs `xcrun notarytool submit --wait` with
   the API key, and fails the build unless the result is `Accepted`. The
   key file is written to `RUNNER_TEMP` and removed in an `always()` step.
4. **Without the secrets** (`main`, pull requests, forks, a developer's
   machine) nothing changes: the steps are skipped and the binaries keep
   the ad-hoc signature. The release gate refuses a Mac tarball whose
   binaries are not Developer ID signed, so an unsigned build can't be
   released by accident.
5. **Intel Macs:** `prerelease-extra.yml` does the same for
   `x86_64-apple-darwin`, and `release-extra.yml` adds the signed tarball
   as today.
6. **Book:** `verify-a-download.md` shows `codesign -dv --verbose=2` and
   `spctl -a -vv -t install` for the Apple signature; `run-the-daemon.md`
   says the privacy grants now survive upgrades; `releasing.md` lists the
   new environment and secrets, and how to renew the certificate (it lasts
   five years) and the API key.

## Consequences

- Gatekeeper accepts a tarball downloaded in a browser, after an online
  check on first run. TCC grants survive upgrades from the first signed
  release on (the first upgrade to it still asks once).
- Nightly prerelease runs of release branches depend on Apple's notary
  service; when it is down, they fail and are re-run.
- The secrets are reachable by any workflow run on a `release-*` branch.
  Those branches are protected; only the maintainer can push to them.
- The Developer ID name is what users see in Gatekeeper and System
  Settings. Whose account it is (a person or an organization) is decided
  before the certificate is made.

## As built

What the checks above found, and where the build differs from the plan:

- dist 0.34's signing step does not pass `--timestamp`, and
  `CODESIGN_OPTIONS` becomes the one value of `--options`, so it can't add
  it. dist's signing is not used. `packaging/dist/build.py`, which dist
  runs to build the binaries, signs and notarizes them itself before dist
  packs them, with `packaging/dist/macos_signing.py`: a keychain of its own,
  `--options runtime --timestamp`, the identifier `org.irsync.NAME`, then
  `codesign --verify --strict` and a check of the team, and `xcrun
  notarytool submit --wait`. The Intel job in `prerelease-extra.yml` runs
  the same script, so both builds sign the same way.
- `release-yml.sh` gives dist's `build-local-artifacts` job the
  `macos-signing` environment, and its build step the secrets and
  `IRSYNC_MACOS_SIGNING=required`, only for the Mac build of a `release-*`
  branch. A required build without all six secrets fails before it
  compiles anything.
- The gate's check is `.github/scripts/macos-signature.sh`, not
  `notarize-macos.py`. It reads the signature from the Mach-O files on
  Linux, without `codesign`, and wants the team in
  `packaging/signing/apple-team-id`. It can't see the notarization; the
  build that signs fails unless Apple accepted it.
- `NOTARY_KEY` may hold the `.p8` file as it is or as base64.
- Setting up the account, the certificate and the secrets:
  `docs/APPLE_DEVELOPER_SETUP.md`.

## To check before building it

- That dist's signing step passes `--timestamp` (notarization needs a
  secure timestamp), or add it through `CODESIGN_OPTIONS`.
- That a binary dist signed keeps its signature through dist's packing
  (it should: tar keeps the bytes).
- That `xcrun notarytool` is on the `macos-26` runner image (it is part of
  Xcode).

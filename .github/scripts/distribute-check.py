#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Decides what release-distribute.yml does for the existing release TAG. Prints
"packages=", "container=", "homebrew=", "winget=", "crates=" and "notes="
(true|false),
ready for $GITHUB_OUTPUT. It creates no branch: release-prepare.yml makes release-X.Y.

- The tag must be a release tag, the run must be on that tag (GITHUB_REF),
  and its GitHub Release must exist and be published (not a draft).
- Normal run: packages, the container image, the Homebrew formula, winget
  and crates.io for a
  stable tag whose release is not marked as a pre-release and for every
  pre-release tag, each in its channel (update-repo.sh, formula-channel.sh
  and winget-manifests.py pick it from the tag, #523; container-tags.sh for
  the image); the notes always.
- Dry run: packages and the container image for any release tag (that is
  what the rehearsal on an alpha is for), and the crates, which
  publish-crates.yml only packs; the image is built and checked, not
  pushed; no
  Homebrew, winget or notes, because a dry run changes nothing.

Needs gh, logged in (GH_TOKEN), and GH_REPO.
"""
import os
import sys

import releaselib as rl


def run(argv):
    if len(argv) != 2:
        raise rl.Usage
    tag, dry_run = argv
    prerelease = rl.check_release_tag(tag)

    # The release secrets only open for jobs running on a v* tag, and the
    # programs should be the tagged ones. GitHub sets GITHUB_REF; outside a
    # runner it may be unset.
    ref = os.environ.get("GITHUB_REF", "")
    if ref and ref != f"refs/tags/{tag}":
        rl.fail(f"Run this workflow on the tag: gh workflow run release-distribute.yml --ref {tag} "
                f"-f tag={tag} (this run is on {ref}).")

    info = rl.gh("release", "view", tag, "--json", "isDraft,isPrerelease", "--jq",
                 '(.isDraft | tostring) + " " + (.isPrerelease | tostring)')
    if info is None:
        rl.fail(f"There is no GitHub Release for {tag}. This workflow only finishes a release "
                "that release.yml already published.")
    # Like the shell's ${info% *} and ${info#* }.
    draft, marked_pre = info.rsplit(" ", 1)[0], info.split(" ", 1)[-1]
    if draft != "false":
        rl.fail(f"The GitHub Release for {tag} is still a draft. Publish it or delete it first.")

    if dry_run == "true":
        print(f"Dry run for {tag}: packages are built and signed, the container image built and "
              "checked, crates packed, nothing is published.", file=sys.stderr)
        out = ("true", "true", "false", "false", "true", "false")
    elif prerelease:
        print(f"{tag} is a pre-release: packages, the container image, Homebrew and winget in "
              "its channel, crates.io and the notes.", file=sys.stderr)
        out = ("true", "true", "true", "true", "true", "true")
    elif marked_pre != "false":
        print(f"{tag} is marked as a pre-release: no packages, container image, Homebrew, "
              "winget or crates.io, only the notes.", file=sys.stderr)
        out = ("false", "false", "false", "false", "false", "true")
    else:
        out = ("true", "true", "true", "true", "true", "true")
    for key, value in zip(("packages", "container", "homebrew", "winget", "crates", "notes"), out):
        print(f"{key}={value}")


if __name__ == "__main__":
    rl.main(run, "distribute-check.sh TAG true|false", __doc__)

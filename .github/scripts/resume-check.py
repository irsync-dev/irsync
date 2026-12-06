#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Decides what release-resume.yml does for the existing release TAG. Prints
"packages=", "homebrew=", "winget=" and "notes=" (true|false), ready for
$GITHUB_OUTPUT. It creates no branch: release-prepare.yml makes release-X.Y.

- The tag must be a release tag, the run must be on that tag (GITHUB_REF),
  and its GitHub Release must exist and be published (not a draft).
- Normal run: packages and the Homebrew formula only for a stable tag whose
  release is not marked as a pre-release; winget for those and for every
  pre-release tag (winget-manifests.py picks the packages by channel); the
  notes always.
- Dry run: packages for any release tag (that is what the rehearsal on an
  alpha is for), and no Homebrew, winget or notes, because a dry run changes nothing.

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
        rl.fail(f"Run this workflow on the tag: gh workflow run release-resume.yml --ref {tag} "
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
        print(f"Dry run for {tag}: packages are built and signed, nothing is published.",
              file=sys.stderr)
        out = ("true", "false", "false", "false")
    elif prerelease:
        print(f"{tag} is a pre-release: no packages or Homebrew, only winget and the notes.",
              file=sys.stderr)
        out = ("false", "false", "true", "true")
    elif marked_pre != "false":
        print(f"{tag} is marked as a pre-release: no packages, Homebrew or winget, only the "
              "notes.", file=sys.stderr)
        out = ("false", "false", "false", "true")
    else:
        out = ("true", "true", "true", "true")
    for key, value in zip(("packages", "homebrew", "winget", "notes"), out):
        print(f"{key}={value}")


if __name__ == "__main__":
    rl.main(run, "resume-check.sh TAG true|false", __doc__)

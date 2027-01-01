#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Turns the Homebrew formula that dist builds (irsync.rb, class Irsync) into
the formula of TAG's channel, in the same folder (#523):

    stable  irsync.rb        class Irsync
    beta    irsync-beta.rb   class IrsyncBeta
    alpha   irsync-alpha.rb  class IrsyncAlpha

All three install the same programs, so each gets a conflicts_with line for
each of the other two, right after the license line. For a beta or alpha the
file is renamed. Running it again on the result changes nothing. It fails
(exit 1, nothing changed) if the formula has no `class Irsync < Formula` line
or no single `license` line: dist changed its template, so look at the
formula. Prints the path of the result.

Given dist's manifest (a .json file) instead, it puts the same name into the
command "brew install irsync-dev/tap/irsync" there, which dist writes with one
name for every channel (#1461): in the text of the release page and in the
formula's install hint. It fails, and changes nothing, if either is missing.
"""
import json
import os
import re

import releaselib as rl

TAP = "irsync-dev/tap"
CHANNELS = {"stable": ("irsync", "Irsync"), "beta": ("irsync-beta", "IrsyncBeta"),
            "alpha": ("irsync-alpha", "IrsyncAlpha")}
CLASS_RE = re.compile(r"^class (Irsync|IrsyncBeta|IrsyncAlpha) < Formula$", re.M)


def channel_of(tag):
    if not rl.check_release_tag(tag):
        return "stable"
    return "alpha" if "-alpha." in tag else "beta"


# dist's own section of the page: the release notes above it may name any of
# the formulas.
COMMAND_RE = re.compile(r"^(### Install prebuilt binaries via Homebrew\n\n```sh\n"
                        rf"brew install {TAP}/)irsync(?:-beta|-alpha)?(?=\n```$)", re.M)
HINT_RE = re.compile(rf"(brew install {TAP}/)irsync(?:-beta|-alpha)?")


def name_in_manifest(path, name):
    with open(path, encoding="utf-8") as f:
        manifest = json.load(f)
    body, found = COMMAND_RE.subn(rf"\g<1>{name}", manifest.get("announcement_github_body") or "")
    if found != 1:
        rl.fail(f"{path} has {found} Homebrew commands in the text of the release page, expected 1. "
                "Did dist change its template?")
    formula = manifest.get("artifacts", {}).get("irsync.rb", {})
    hint, found = HINT_RE.subn(rf"\g<1>{name}", formula.get("install_hint") or "")
    if found != 1:
        rl.fail(f"{path} has no install hint for irsync.rb. Did dist change its manifest?")
    manifest["announcement_github_body"] = body
    formula["install_hint"] = hint
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        json.dump(manifest, f, indent=2, ensure_ascii=False)
        f.write("\n")
    print(path)


def run(argv):
    if len(argv) != 2:
        raise rl.Usage
    path, tag = argv
    channel = channel_of(tag)
    name, cls = CHANNELS[channel]
    if path.endswith(".json"):
        name_in_manifest(path, name)
        return
    with open(path, encoding="utf-8", newline="") as f:
        text = f.read()

    if len(CLASS_RE.findall(text)) != 1:
        rl.fail(f"{path} has no single 'class Irsync < Formula' line. "
                "Did dist change its formula template?")
    text = CLASS_RE.sub(f"class {cls} < Formula", text)

    conflicts = [f'  conflicts_with "{TAP}/{other}", because: "both install irsync and fileset"'
                 for other, _ in CHANNELS.values() if other != name]
    lines = text.split("\n")
    # Lines from an earlier run, for any channel, go: the result is the same.
    lines = [l for l in lines if not re.fullmatch(rf'  conflicts_with "{TAP}/irsync[-a-z]*".*', l)]
    licenses = [i for i, l in enumerate(lines) if re.fullmatch(r"  license .*", l)]
    if len(licenses) != 1:
        rl.fail(f"{path} has {len(licenses)} license lines, expected 1. "
                "Did dist change its formula template?")
    lines[licenses[0] + 1:licenses[0] + 1] = conflicts
    text = "\n".join(lines)

    out = os.path.join(os.path.dirname(path), name + ".rb")
    with open(out, "w", encoding="utf-8", newline="") as f:
        f.write(text)
    if os.path.abspath(out) != os.path.abspath(path):
        os.remove(path)
    print(out)


if __name__ == "__main__":
    rl.main(run, "formula-channel.sh FORMULA.rb|MANIFEST.json TAG", __doc__)

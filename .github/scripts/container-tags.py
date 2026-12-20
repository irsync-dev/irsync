#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Prints the tags the container image of the release TAG gets, as
"tags=A B C", ready for $GITHUB_OUTPUT (ADR-0055). RELEASED are the tags of
the GitHub Releases published so far, this one included or not; nothing
else is read.

- Every release: its version without the v, such as 1.2.3 or 1.2.3-beta.1.
- A stable release: X.Y when it is the newest release of that line, X when
  it is the newest of that major version and X is not 0, and latest when it
  is the newest stable release.
- The channels, as Homebrew and apt have them (#523): beta when it is the
  newest stable release or beta, alpha when it is the newest release of
  any kind.

So a patch to an older line moves only its own X.Y, never latest.
"""
import releaselib as rl


def order(tag):
    """Sorts release tags as SemVer does: X.Y.Z-alpha.N, then X.Y.Z-beta.N,
    then X.Y.Z. (releaselib.version_key sorts like `sort -V`, which puts
    X.Y.Z before its betas.)"""
    core, _, pre = tag[1:].partition("-")
    stage, _, n = pre.partition(".")
    rank = {"alpha": 0, "beta": 1, "": 2}[stage]
    return (*map(int, core.split(".")), rank, int(n or 0))


def newest(tag, others):
    """True when no tag in others is newer than tag."""
    return all(order(o) <= order(tag) for o in others)


def tags(tag, released):
    prerelease = rl.check_release_tag(tag)
    known = {t for t in released if rl.TAG_RE.fullmatch(t)} | {tag}
    stable = {t for t in known if rl.STABLE_RE.fullmatch(t)}
    beta = stable | {t for t in known if "-beta." in t}
    version = tag[1:]
    out = [version]
    if not prerelease:
        x, y, _ = version.split(".")
        if newest(tag, {t for t in stable if t.startswith(f"v{x}.{y}.")}):
            out.append(f"{x}.{y}")
        if x != "0" and newest(tag, {t for t in stable if t.startswith(f"v{x}.")}):
            out.append(x)
        if newest(tag, stable):
            out.append("latest")
    if "-alpha." not in tag and newest(tag, beta):
        out.append("beta")
    if newest(tag, known):
        out.append("alpha")
    return out


def run(argv):
    if not argv:
        raise rl.Usage
    tag, *released = argv
    print("tags=" + " ".join(tags(tag, released)))


if __name__ == "__main__":
    rl.main(run, "container-tags.sh TAG [RELEASED...]", __doc__)

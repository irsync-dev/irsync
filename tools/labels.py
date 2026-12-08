#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Checks or applies the labels of irsync's issues, from .github/labels.toml.

usage: tools/labels.sh [check] [--repo R]
       tools/labels.sh apply [--prune] [--repo R]

check   prints each difference between GitHub's labels and the file, and
        each open issue that breaks the rules: no type: label or more than
        one, no area: label, or a label the file doesn't have. An issue with
        area:foundational (#24) needs no type: label. Exit 1 if anything is
        printed. Only reads.
apply   creates and updates GitHub's labels to match the file. With
        --prune it also deletes the labels the file doesn't have. Never
        changes an issue.

Needs `gh`, logged in. The rules for agents are in AGENTS.md, "Labels".
"""
import argparse
import json
import os
import re
import subprocess
import sys
import tomllib

ROOT = os.path.realpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
LABELS = os.path.join(ROOT, ".github", "labels.toml")
REPO = "irsync-dev/irsync"
COLOR = re.compile(r"[0-9a-f]{6}")
MAX_DESCRIPTION = 100  # GitHub refuses a longer one
FOUNDATIONAL = "area:foundational"


def load(path):
    """The labels of the file, each {"name", "color", "description"}.
    Raises ValueError, naming the label, for one GitHub would refuse."""
    with open(path, "rb") as f:
        entries = tomllib.load(f).get("label", [])
    out, seen = [], set()
    for entry in entries:
        name = entry.get("name", "?")
        missing = [k for k in ("name", "color", "description") if not isinstance(entry.get(k), str)]
        if missing:
            raise ValueError(f'label "{name}": missing {", ".join(missing)}')
        if not COLOR.fullmatch(entry["color"]):
            raise ValueError(f'label "{name}": color must be six lower-case hex digits, '
                             f'without #: {entry["color"]!r}')
        if len(entry["description"]) > MAX_DESCRIPTION:
            raise ValueError(f'label "{name}": description longer than {MAX_DESCRIPTION} characters')
        if name in seen:
            raise ValueError(f'label "{name}": named twice')
        seen.add(name)
        out.append({"name": name, "color": entry["color"], "description": entry["description"]})
    return out


def label_changes(want, have, prune):
    """What turns the labels `have` into `want`: ("create"|"update", name,
    label) and, with prune, ("delete", name, {}). GitHub gives a missing
    description as None and colours in lower case."""
    have = {h["name"]: h for h in have}
    changes = []
    for w in want:
        h = have.get(w["name"])
        if h is None:
            changes.append(("create", w["name"], w))
        elif ((h.get("color") or "").lower(), h.get("description") or "") != (w["color"], w["description"]):
            changes.append(("update", w["name"], w))
    if prune:
        names = {w["name"] for w in want}
        changes += [("delete", name, {}) for name in have if name not in names]
    order = {"create": 0, "update": 1, "delete": 2}
    return sorted(changes, key=lambda c: (order[c[0]], c[1]))


def issue_problems(issues, known):
    """One line per rule an issue breaks, as "#N title: problem"."""
    lines = []
    for i in sorted(issues, key=lambda i: i["number"]):
        names = [l["name"] for l in i.get("labels", [])]
        where = f'#{i["number"]} {i.get("title", "")}:'
        types = [n for n in names if n.startswith("type:")]
        if not types and FOUNDATIONAL not in names:
            lines.append(f"{where} no type: label")
        elif len(types) > 1:
            lines.append(f"{where} {len(types)} type: labels")
        if not any(n.startswith("area:") for n in names):
            lines.append(f"{where} no area: label")
        lines += [f'{where} unknown label "{n}"' for n in names if n not in known]
    return lines


# --- GitHub, through gh ----------------------------------------------------

def gh(*args):
    """Runs gh with args (no shell) and returns its output; exits on failure."""
    r = subprocess.run(["gh", *args], capture_output=True, text=True)
    if r.returncode != 0:
        sys.exit(f"gh {' '.join(args)} failed: {r.stderr.strip() or r.stdout.strip()}")
    return r.stdout


def fetch_labels(repo):
    return json.loads(gh("label", "list", "--repo", repo, "--limit", "500",
                         "--json", "name,color,description"))


def fetch_issues(repo):
    """The open issues (not pull requests) with their labels."""
    return json.loads(gh("issue", "list", "--repo", repo, "--state", "open", "--limit", "1000",
                         "--json", "number,title,labels"))


def check(repo):
    """One line per difference from the file and per broken rule."""
    want = load(LABELS)
    lines = []
    for action, name, _ in label_changes(want, fetch_labels(repo), prune=True):
        lines.append({"create": f'missing label "{name}"',
                      "update": f'label "{name}" differs from the file',
                      "delete": f'extra label "{name}"'}[action])
    return lines + issue_problems(fetch_issues(repo), {w["name"] for w in want})


def apply(repo, prune):
    """Makes GitHub's labels match the file; deletes extras only with prune."""
    for action, name, w in label_changes(load(LABELS), fetch_labels(repo), prune):
        print(f"{action} {name}")
        if action == "delete":
            gh("label", "delete", name, "--repo", repo, "--yes")
        else:
            gh("label", "create", name, "--repo", repo, "--color", w["color"],
               "--description", w["description"], "--force")


def main(argv):
    p = argparse.ArgumentParser(prog="tools/labels.sh", description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("command", nargs="?", choices=["check", "apply"], default="check")
    p.add_argument("--prune", action="store_true", help="apply: delete labels the file doesn't have")
    p.add_argument("--repo", default=REPO, help=f"default {REPO}")
    args = p.parse_args(argv)
    if args.command == "apply":
        apply(args.repo, args.prune)
        return 0
    lines = check(args.repo)
    for line in lines:
        print(line)
    if not lines:
        print("All labels and issues match.")
    return 1 if lines else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))

#!/bin/bash
# Usage: release-yml.sh write|check
#
# Keeps .github/workflows/release.yml. dist writes it, with one change: the
# release is made as a draft (`gh release create --draft`), so a maintainer
# can sign the files before anyone sees them.
#
# dist-workspace.toml has allow-dirty = ["ci"], so dist no longer manages
# release.yml, and `dist generate --check` ignores it. This script does that
# job instead. It takes the dist config without the allow-dirty line, runs
# `dist generate --mode=ci`, and adds --draft.
#
#   write  regenerate release.yml
#   check  fail, with a diff, if release.yml is not what write would make
#
# Never edit release.yml by hand. Run this script from anywhere in the repo.
set -euo pipefail

# shellcheck disable=SC2015 # usage only runs when the test is false
[ $# -eq 1 ] && { [ "$1" = write ] || [ "$1" = check ]; } ||
    { echo "usage: $0 write|check" >&2; exit 2; }
mode=$1

cd "$(git rev-parse --show-toplevel)"
config=dist-workspace.toml
workflow=.github/workflows/release.yml

tmp=$(mktemp -d)
# Removed however this script ends, also when a copy below fails.
trap 'rm -rf "$tmp"' EXIT
# dist cannot be pointed at another config, so it works on the real files.
# Put them back however this script ends, once there are copies to put back.
cp "$config" "$tmp/config"
cp "$workflow" "$tmp/workflow"
restore() {
    cp "$tmp/config" "$config"
    cp "$tmp/workflow" "$workflow"
}
trap 'restore; rm -rf "$tmp"' EXIT

grep -v '^allow-dirty = ' "$tmp/config" >"$config"
dist generate --mode=ci >/dev/null

found=$(grep -c 'gh release create' "$workflow" || true)
if [ "$found" -ne 1 ]; then
    echo "release-yml.sh: expected one 'gh release create' line in what dist wrote, found $found; did dist change its template?" >&2
    exit 1
fi
# Not sed -i: BSD and GNU sed take its argument differently.
sed 's/\(gh release create .*\) artifacts\/\*/\1 --draft artifacts\/*/' "$workflow" >"$tmp/draft"
cp "$tmp/draft" "$workflow"
create=$(grep 'gh release create' "$workflow")
if ! grep -q -- ' --draft artifacts/\*' <<<"$create"; then
    echo "release-yml.sh: could not add --draft before artifacts/*; did dist change its template?" >&2
    exit 1
fi

# The host job attaches artifacts/* to the release. dist-manifest.json gets
# there through the artifact list, read seconds after the manifest is
# uploaded, and that list can miss it: the beta.6 drafts had no manifest, so
# sign-release.sh refused them. The host job's own copy, written by
# `dist host` a few steps earlier, goes in directly instead, before the
# attest step.
cleanup='rm -f artifacts/*-dist-manifest.json'
found=$(grep -cxF -- "          $cleanup" "$workflow" || true)
if [ "$found" -ne 1 ]; then
    echo "release-yml.sh: expected one '$cleanup' line in what dist wrote, found $found; did dist change its template?" >&2
    exit 1
fi
awk -v line="          $cleanup" '
    { print }
    $0 == line {
        print "          # Our own copy, not the artifact: the artifact list can miss it."
        print "          cp dist-manifest.json artifacts/dist-manifest.json"
    }' "$workflow" >"$tmp/manifest"
cp "$tmp/manifest" "$workflow"

# uv, for the build scripts (packaging/dist/build.sh and
# packaging/installer/build-installer.sh run their .py under uv, #389).
# dist puts the steps of .github/build-setup.yml (github-build-setup) into
# build-local-artifacts only; build-global-artifacts, which builds the
# installer, gets the same steps here, as dist wrote them.
first=$(sed -n 's/^- name: \(.*\)$/\1/p' .github/build-setup.yml | sed -n 1p)
awk -v first="      - name: \"$first\"" '
    $0 == first { on = 1; print; next }
    on && /^      - / { exit }
    on && /^  [A-Za-z0-9_-]+:$/ { exit }
    on { print }' "$workflow" >"$tmp/setup"
if [ ! -s "$tmp/setup" ]; then
    echo "release-yml.sh: no '$first' step from .github/build-setup.yml in what dist wrote; did dist change its template?" >&2
    exit 1
fi
awk -v setup="$tmp/setup" '
    /^  [A-Za-z0-9_-]+:$/ { job = $1 }
    job == "build-global-artifacts:" && $0 == "      - id: cargo-dist" && !done {
        while ((getline line < setup) > 0) print line
        done = 1
    }
    { print }
    END { if (!done) exit 1 }' "$workflow" >"$tmp/global" || {
    echo "release-yml.sh: no '- id: cargo-dist' step in build-global-artifacts; did dist change its template?" >&2
    exit 1
}
cp "$tmp/global" "$workflow"

cp "$workflow" "$tmp/generated"
restore
if [ "$mode" = write ]; then
    cp "$tmp/generated" "$workflow"
    # The trap restores from these copies; make the new file the one it keeps.
    cp "$tmp/generated" "$tmp/workflow"
    echo "release-yml.sh: wrote $workflow"
elif ! diff -u "$workflow" "$tmp/generated"; then
    echo "release-yml.sh: $workflow is not what dist makes; run $0 write" >&2
    exit 1
fi

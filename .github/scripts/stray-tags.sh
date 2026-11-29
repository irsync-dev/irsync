#!/bin/sh
# Runs .github/scripts/stray-tags.py under uv; the program and its usage are there.
command -v uv >/dev/null 2>&1 || { echo "stray-tags.sh: needs uv: https://docs.astral.sh/uv/ (tools/dev-setup.sh)" >&2; exit 127; }
exec uv run --quiet --script "$(dirname "$0")/stray-tags.py" "$@"

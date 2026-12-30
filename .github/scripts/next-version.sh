#!/bin/sh
# Runs .github/scripts/next-version.py under uv; the program and its usage are there.
command -v uv >/dev/null 2>&1 || { echo "next-version.sh: needs uv: https://docs.astral.sh/uv/ (tools/dev-setup.sh)" >&2; exit 127; }
exec uv run --quiet --script "$(dirname "$0")/next-version.py" "$@"

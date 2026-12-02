#!/bin/sh
# Runs crates/irsync-stress/tools/clean-check.py under uv; the program and its usage are there.
command -v uv >/dev/null 2>&1 || { echo "clean-check.sh: needs uv: https://docs.astral.sh/uv/ (tools/dev-setup.sh)" >&2; exit 127; }
exec uv run --quiet --script "$(dirname "$0")/clean-check.py" "$@"

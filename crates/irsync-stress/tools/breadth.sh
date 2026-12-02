#!/bin/sh
# Runs crates/irsync-stress/tools/breadth.py under uv; the program and its usage are there.
command -v uv >/dev/null 2>&1 || { echo "breadth.sh: needs uv: https://docs.astral.sh/uv/ (tools/dev-setup.sh)" >&2; exit 127; }
exec uv run --quiet --script "$(dirname "$0")/breadth.py" "$@"

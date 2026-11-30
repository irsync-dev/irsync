#!/bin/sh
# Runs tools/build-man.py under uv; the program and its usage are there.
command -v uv >/dev/null 2>&1 || { echo "build-man.sh: needs uv: https://docs.astral.sh/uv/ (tools/dev-setup.sh)" >&2; exit 127; }
exec uv run --quiet --script "$(dirname "$0")/build-man.py" "$@"

#!/bin/sh
# Runs tools/relay-probe-link.py under uv; the program and its usage are there.
command -v uv >/dev/null 2>&1 || { echo "relay-probe-link.sh: needs uv: https://docs.astral.sh/uv/ (tools/dev-setup.sh)" >&2; exit 127; }
exec uv run --quiet --script "$(dirname "$0")/relay-probe-link.py" "$@"

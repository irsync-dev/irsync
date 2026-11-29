#!/bin/sh
# Runs .github/scripts/formula-man-pages.py under uv; the program and its usage are there.
command -v uv >/dev/null 2>&1 || { echo "formula-man-pages.sh: needs uv: https://docs.astral.sh/uv/ (tools/dev-setup.sh)" >&2; exit 127; }
exec uv run --quiet --script "$(dirname "$0")/formula-man-pages.py" "$@"

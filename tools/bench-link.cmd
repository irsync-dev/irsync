@echo off
rem Runs tools\bench-link.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo bench-link.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0bench-link.py" %*
exit /b %ERRORLEVEL%

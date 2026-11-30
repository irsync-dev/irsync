@echo off
rem Runs tools\sync-fuzz-lock.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo sync-fuzz-lock.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0sync-fuzz-lock.py" %*
exit /b %ERRORLEVEL%

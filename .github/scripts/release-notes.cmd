@echo off
rem Runs .github\scripts\release-notes.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo release-notes.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0release-notes.py" %*
exit /b %ERRORLEVEL%

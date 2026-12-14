@echo off
rem Runs .github\scripts\release-extra.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo release-extra.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0release-extra.py" %*
exit /b %ERRORLEVEL%

@echo off
rem Runs .github\scripts\release-start-check.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo release-start-check.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0release-start-check.py" %*
exit /b %ERRORLEVEL%

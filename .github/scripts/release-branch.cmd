@echo off
rem Runs .github\scripts\release-branch.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo release-branch.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0release-branch.py" %*
exit /b %ERRORLEVEL%

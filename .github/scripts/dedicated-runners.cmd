@echo off
rem Runs .github\scripts\dedicated-runners.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo dedicated-runners.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0dedicated-runners.py" %*
exit /b %ERRORLEVEL%

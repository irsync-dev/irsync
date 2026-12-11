@echo off
rem Runs .github\scripts\already-tested.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo already-tested.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0already-tested.py" %*
exit /b %ERRORLEVEL%

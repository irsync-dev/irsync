@echo off
rem Runs tools\bench-sim.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo bench-sim.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0bench-sim.py" %*
exit /b %ERRORLEVEL%

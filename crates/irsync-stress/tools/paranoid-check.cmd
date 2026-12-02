@echo off
rem Runs crates\irsync-stress\tools\paranoid-check.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo paranoid-check.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0paranoid-check.py" %*
exit /b %ERRORLEVEL%

@echo off
rem Runs crates\irsync-stress\tools\matrix.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo matrix.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0matrix.py" %*
exit /b %ERRORLEVEL%

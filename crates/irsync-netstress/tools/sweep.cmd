@echo off
rem Runs crates\irsync-netstress\tools\sweep.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo sweep.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0sweep.py" %*
exit /b %ERRORLEVEL%

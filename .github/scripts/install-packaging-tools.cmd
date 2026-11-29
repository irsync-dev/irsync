@echo off
rem Runs .github\scripts\install-packaging-tools.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo install-packaging-tools.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0install-packaging-tools.py" %*
exit /b %ERRORLEVEL%

@echo off
rem Runs .github\scripts\install-versions.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo install-versions.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0install-versions.py" %*
exit /b %ERRORLEVEL%

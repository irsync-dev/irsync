@echo off
rem Runs .github\scripts\sign-release.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo sign-release.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0sign-release.py" %*
exit /b %ERRORLEVEL%

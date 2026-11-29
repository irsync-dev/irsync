@echo off
rem Runs .github\scripts\bump-version.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo bump-version.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0bump-version.py" %*
exit /b %ERRORLEVEL%

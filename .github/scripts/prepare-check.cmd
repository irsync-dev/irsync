@echo off
rem Runs .github\scripts\prepare-check.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo prepare-check.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0prepare-check.py" %*
exit /b %ERRORLEVEL%

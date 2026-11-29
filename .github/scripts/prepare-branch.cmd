@echo off
rem Runs .github\scripts\prepare-branch.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo prepare-branch.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0prepare-branch.py" %*
exit /b %ERRORLEVEL%

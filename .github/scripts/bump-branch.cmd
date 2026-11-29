@echo off
rem Runs .github\scripts\bump-branch.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo bump-branch.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0bump-branch.py" %*
exit /b %ERRORLEVEL%

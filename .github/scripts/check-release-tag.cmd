@echo off
rem Runs .github\scripts\check-release-tag.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo check-release-tag.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0check-release-tag.py" %*
exit /b %ERRORLEVEL%

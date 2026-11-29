@echo off
rem Runs packaging\repo-version.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo repo-version.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0repo-version.py" %*
exit /b %ERRORLEVEL%

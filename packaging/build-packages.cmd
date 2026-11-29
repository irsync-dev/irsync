@echo off
rem Runs packaging\build-packages.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo build-packages.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0build-packages.py" %*
exit /b %ERRORLEVEL%

@echo off
rem Runs packaging\installer\build-installer.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo build-installer.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0build-installer.py" %*
exit /b %ERRORLEVEL%

@echo off
rem Runs tools\build-web-app.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo build-web-app.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0build-web-app.py" %*
exit /b %ERRORLEVEL%

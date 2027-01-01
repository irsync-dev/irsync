@echo off
rem Runs packaging\build-spk.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo build-spk.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0build-spk.py" %*
exit /b %ERRORLEVEL%

@echo off
rem Runs packaging\update-spk-source.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo update-spk-source.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0update-spk-source.py" %*
exit /b %ERRORLEVEL%

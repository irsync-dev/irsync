@echo off
rem Runs .github\scripts\formula-channel.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo formula-channel.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0formula-channel.py" %*
exit /b %ERRORLEVEL%

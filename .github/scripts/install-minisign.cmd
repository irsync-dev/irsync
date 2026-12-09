@echo off
rem Runs .github\scripts\install-minisign.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo install-minisign.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0install-minisign.py" %*
exit /b %ERRORLEVEL%

@echo off
rem Runs site\tools\fixtures\minisign\regen.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo regen.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0regen.py" %*
exit /b %ERRORLEVEL%

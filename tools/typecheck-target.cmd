@echo off
rem Runs tools\typecheck-target.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo typecheck-target.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0typecheck-target.py" %*
exit /b %ERRORLEVEL%

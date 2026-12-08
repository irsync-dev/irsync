@echo off
rem Runs tools\labels.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo labels.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0labels.py" %*
exit /b %ERRORLEVEL%

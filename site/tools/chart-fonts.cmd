@echo off
rem Runs site\tools\chart-fonts.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo chart-fonts.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0chart-fonts.py" %*
exit /b %ERRORLEVEL%

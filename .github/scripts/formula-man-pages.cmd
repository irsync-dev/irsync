@echo off
rem Runs .github\scripts\formula-man-pages.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo formula-man-pages.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0formula-man-pages.py" %*
exit /b %ERRORLEVEL%

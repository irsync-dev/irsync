@echo off
rem Runs .github\scripts\changelog-section.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo changelog-section.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0changelog-section.py" %*
exit /b %ERRORLEVEL%

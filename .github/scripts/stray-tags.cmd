@echo off
rem Runs .github\scripts\stray-tags.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo stray-tags.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0stray-tags.py" %*
exit /b %ERRORLEVEL%

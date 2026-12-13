@echo off
rem Runs .github\scripts\crates-to-publish.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo crates-to-publish.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0crates-to-publish.py" %*
exit /b %ERRORLEVEL%

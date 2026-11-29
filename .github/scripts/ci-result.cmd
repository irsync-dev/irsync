@echo off
rem Runs .github\scripts\ci-result.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo ci-result.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0ci-result.py" %*
exit /b %ERRORLEVEL%

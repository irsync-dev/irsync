@echo off
rem Runs packaging\container\image.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo image.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0image.py" %*
exit /b %ERRORLEVEL%

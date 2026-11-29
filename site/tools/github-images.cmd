@echo off
rem Runs site\tools\github-images.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo github-images.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0github-images.py" %*
exit /b %ERRORLEVEL%

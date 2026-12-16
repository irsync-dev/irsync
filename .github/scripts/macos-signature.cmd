@echo off
rem Runs .github\scripts\macos-signature.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo macos-signature.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0macos-signature.py" %*
exit /b %ERRORLEVEL%

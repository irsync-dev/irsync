@echo off
rem Runs tools\wireshark\open-capture.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo open-capture.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0open-capture.py" %*
exit /b %ERRORLEVEL%

@echo off
rem Runs packaging\winget\winget-manifests.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo winget-manifests.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0winget-manifests.py" %*
exit /b %ERRORLEVEL%

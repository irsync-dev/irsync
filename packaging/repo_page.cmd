@echo off
rem Runs packaging\repo_page.py under uv; the program and its usage are there.
where uv >nul 2>nul || (echo repo_page.cmd: needs uv: https://docs.astral.sh/uv/ 1>&2 & exit /b 127)
uv run --quiet --script "%~dp0repo_page.py" %*
exit /b %ERRORLEVEL%

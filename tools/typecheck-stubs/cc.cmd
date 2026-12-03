@echo off
rem The stand-in C compiler of cc.sh, for a Windows cargo, which cannot
rem start a .sh file itself. Git Bash's sh runs it.
sh "%~dp0cc.sh" %*
exit /b %ERRORLEVEL%

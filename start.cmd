@echo off
cd /d "%~dp0"
claude --agent coordinator
exit /b %errorlevel%

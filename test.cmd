@echo off
cd /d "%~dp0"
powershell -NoProfile -ExecutionPolicy Bypass -Command ". .\scripts\env.ps1; cargo test --workspace; exit $LASTEXITCODE"
exit /b %errorlevel%

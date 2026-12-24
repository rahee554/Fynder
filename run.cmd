@echo off
cd /d "%~dp0"
powershell -NoProfile -ExecutionPolicy Bypass -Command ". .\scripts\env.ps1; cargo run --release -p swiftfind; exit $LASTEXITCODE"
exit /b %errorlevel%

@echo off
cd /d "%~dp0"
cargo run -p swiftfind
exit /b %errorlevel%

@echo off
cd /d "%~dp0"
cargo test --workspace
exit /b %errorlevel%

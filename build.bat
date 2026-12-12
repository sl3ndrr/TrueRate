@echo off
setlocal EnableExtensions DisableDelayedExpansion
cd /d "%~dp0"
if errorlevel 1 exit /b %errorlevel%
cargo build --release --locked
if errorlevel 1 exit /b %errorlevel%
echo Erstellt "%~dp0target\release\truerate.exe"
exit /b 0

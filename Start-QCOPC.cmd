@echo off
setlocal
cd /d "%~dp0"
set "QCO_OPEN_BROWSER=1"
"%~dp0qcopc.exe"
if errorlevel 1 pause

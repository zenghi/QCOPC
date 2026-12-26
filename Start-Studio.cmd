@echo off
setlocal
cd /d "%~dp0"
where py >nul 2>&1
if errorlevel 1 (
    python "%~dp0node\local_studio.py"
) else (
    py -3 "%~dp0node\local_studio.py"
)
if errorlevel 1 pause

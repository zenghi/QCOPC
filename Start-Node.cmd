@echo off
setlocal
cd /d "%~dp0"
where py >nul 2>&1
if errorlevel 1 (
    python "%~dp0node\qcopc_node.py" --start
) else (
    py -3 "%~dp0node\qcopc_node.py" --start
)
if errorlevel 1 pause

@echo off
setlocal
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0install-windows.ps1"
if errorlevel 1 (
    echo.
    echo Installation failed. See messages above.
    pause
    exit /b 1
)
echo.
pause

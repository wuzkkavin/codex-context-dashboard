@echo off
chcp 65001 >nul
setlocal
cd /d "%~dp0"
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0install.ps1"
if errorlevel 1 (
  echo.
  echo [FAILED] Install did not complete. Please check the messages above.
  if not "%CCD_NO_PAUSE%"=="1" pause
  exit /b 1
)
echo.
if not "%CCD_NO_PAUSE%"=="1" pause
exit /b 0

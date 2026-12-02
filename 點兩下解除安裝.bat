@echo off
chcp 65001 >nul
setlocal
cd /d "%~dp0"
echo ==========================================================
echo  Codex Context Dashboard 解除安裝程式
echo  (c) Copyright WUZK Studio.
echo ==========================================================
echo.
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0uninstall.ps1"
if errorlevel 1 (
  echo.
  echo [失敗] 解除安裝未完成，請查看上方訊息。
  pause
  exit /b 1
)
echo.
echo [完成] 已移除 Codex Context Dashboard。
pause
exit /b 0

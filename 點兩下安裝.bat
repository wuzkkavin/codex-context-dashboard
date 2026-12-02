@echo off
chcp 65001 >nul
setlocal
cd /d "%~dp0"
echo ==========================================================
echo  Codex Context Dashboard v0.2.1 一鍵安裝程式
echo  (c) Copyright WUZK Studio.
echo ==========================================================
echo.
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0install.ps1"
if errorlevel 1 (
  echo.
  echo [失敗] 安裝未完成，請查看上方訊息。
  pause
  exit /b 1
)
echo.
echo [完成] 已安裝並啟動常駐，請切回 Codex 桌面版查看右上角儀表！
pause
exit /b 0

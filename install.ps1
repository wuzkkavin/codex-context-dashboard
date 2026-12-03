[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

Write-Host '==========================================================' -ForegroundColor Cyan
Write-Host ' Codex Context Dashboard v0.3.1 一鍵安裝程式' -ForegroundColor Cyan
Write-Host ' ©Copyright WUZK Studio.' -ForegroundColor DarkGray
Write-Host '==========================================================' -ForegroundColor Cyan
Write-Host ''

$appName = 'CodexTitlebarMeter'
$sourceDirectory = Split-Path -Parent $MyInvocation.MyCommand.Path
$sourceExe = Join-Path $sourceDirectory 'codex-titlebar-meter.exe'
$sourceUninstaller = Join-Path $sourceDirectory 'uninstall.ps1'
$installDirectory = Join-Path $env:LOCALAPPDATA 'Programs\CodexTitlebarMeter'
$targetExe = Join-Path $installDirectory 'CodexTitlebarMeter.exe'
$targetUninstaller = Join-Path $installDirectory 'uninstall.ps1'
$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$uninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\CodexTitlebarMeter'

if (-not (Test-Path -LiteralPath $sourceExe -PathType Leaf)) {
    throw "找不到 codex-titlebar-meter.exe（需與 install.ps1 位於同一資料夾）"
}
if (-not (Test-Path -LiteralPath $sourceUninstaller -PathType Leaf)) {
    throw "找不到 uninstall.ps1（需與 install.ps1 位於同一資料夾）"
}

$runningProcesses = Get-Process -Name 'CodexTitlebarMeter','codex-titlebar-meter' -ErrorAction SilentlyContinue
if ($runningProcesses) {
    $runningProcesses | ForEach-Object { Stop-Process -Id $_.Id -Force -ErrorAction SilentlyContinue }
    Start-Sleep -Milliseconds 300
}

New-Item -ItemType Directory -Path $installDirectory -Force | Out-Null
$copied = $false
for ($attempt = 1; $attempt -le 10; $attempt++) {
    try {
        Copy-Item -LiteralPath $sourceExe -Destination $targetExe -Force
        $copied = $true
        break
    }
    catch {
        if ($attempt -eq 10) { throw }
        Start-Sleep -Milliseconds 200
    }
}
if (-not $copied) {
    throw '無法覆蓋 CodexTitlebarMeter.exe，請先於工作管理員關閉舊版後再重試。'
}
Copy-Item -LiteralPath $sourceUninstaller -Destination $targetUninstaller -Force

if (-not (Test-Path -LiteralPath $runKey)) { New-Item -Path $runKey -Force | Out-Null }
Set-ItemProperty -Path $runKey -Name $appName -Value ('"{0}"' -f $targetExe)

New-Item -Path $uninstallKey -Force | Out-Null
Set-ItemProperty -Path $uninstallKey -Name DisplayName -Value 'Codex Context Dashboard'
Set-ItemProperty -Path $uninstallKey -Name DisplayVersion -Value '0.3.1'
Set-ItemProperty -Path $uninstallKey -Name Publisher -Value 'WUZK Studio'
Set-ItemProperty -Path $uninstallKey -Name InstallLocation -Value $installDirectory
Set-ItemProperty -Path $uninstallKey -Name URLInfoAbout -Value 'https://github.com/wuzkkavin/codex-context-dashboard'
Set-ItemProperty -Path $uninstallKey -Name UninstallString -Value ('powershell.exe -NoProfile -ExecutionPolicy Bypass -File "{0}"' -f $targetUninstaller)
Set-ItemProperty -Path $uninstallKey -Name NoModify -Value 1 -Type DWord
Set-ItemProperty -Path $uninstallKey -Name NoRepair -Value 1 -Type DWord

Start-Process -FilePath $targetExe -WindowStyle Hidden
Write-Host '[完成] Codex Context Dashboard v0.3.1 安裝並啟動完成！' -ForegroundColor Green
Write-Host '       請切回 Codex 桌面版查看右上角儀表（下次開機會自動常駐）。' -ForegroundColor Gray

[CmdletBinding()]
param(
    [switch]$PurgeSettings
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

Write-Host '==========================================================' -ForegroundColor Cyan
Write-Host ' Codex Context Dashboard 解除安裝程式' -ForegroundColor Cyan
Write-Host ' ©Copyright WUZK Studio.' -ForegroundColor DarkGray
Write-Host '==========================================================' -ForegroundColor Cyan
Write-Host ''

$appName = 'CodexTitlebarMeter'
$installDirectory = [IO.Path]::GetFullPath((Join-Path $env:LOCALAPPDATA 'Programs\CodexTitlebarMeter'))
$localRoot = [IO.Path]::GetFullPath($env:LOCALAPPDATA)
$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$uninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\CodexTitlebarMeter'

if (-not $installDirectory.StartsWith($localRoot, [StringComparison]::OrdinalIgnoreCase)) {
    throw 'Refusing to remove a directory outside LOCALAPPDATA.'
}

Get-Process -Name 'CodexTitlebarMeter','codex-titlebar-meter' -ErrorAction SilentlyContinue |
    ForEach-Object { Stop-Process -Id $_.Id -Force -ErrorAction SilentlyContinue }
Start-Sleep -Milliseconds 300

Remove-ItemProperty -Path $runKey -Name $appName -ErrorAction SilentlyContinue
Remove-Item -LiteralPath $uninstallKey -Recurse -Force -ErrorAction SilentlyContinue

if (Test-Path -LiteralPath $installDirectory) {
    Remove-Item -LiteralPath $installDirectory -Recurse -Force
}
if ($PurgeSettings) {
    $dataDirectory = [IO.Path]::GetFullPath((Join-Path $env:LOCALAPPDATA 'ConfigCrate\CodexTitlebarMeter'))
    if ($dataDirectory.StartsWith($localRoot, [StringComparison]::OrdinalIgnoreCase) -and (Test-Path -LiteralPath $dataDirectory)) {
        Remove-Item -LiteralPath $dataDirectory -Recurse -Force
    }
}

Write-Host '[完成] 已移除 Codex Context Dashboard。' -ForegroundColor Green

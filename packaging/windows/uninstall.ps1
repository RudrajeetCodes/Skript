$ErrorActionPreference = "Continue"

$InstallDir = $PSScriptRoot
$StartMenuShortcut = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\Skript.lnk"
$DesktopShortcut = Join-Path ([Environment]::GetFolderPath("Desktop")) "Skript.lnk"
$UninstallKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Skript"

Get-Process -Name "skript" -ErrorAction SilentlyContinue | Stop-Process -Force
Remove-Item -LiteralPath $StartMenuShortcut -Force -ErrorAction SilentlyContinue
Remove-Item -LiteralPath $DesktopShortcut -Force -ErrorAction SilentlyContinue
Remove-Item -Path $UninstallKey -Recurse -Force -ErrorAction SilentlyContinue

$escaped = $InstallDir.Replace("'", "''")
Start-Process powershell.exe -WindowStyle Hidden -ArgumentList @(
    "-NoProfile",
    "-ExecutionPolicy", "Bypass",
    "-Command", "Start-Sleep -Milliseconds 600; Remove-Item -LiteralPath '$escaped' -Recurse -Force"
)

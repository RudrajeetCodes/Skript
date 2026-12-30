$ErrorActionPreference = "Stop"

$Repo = "RudrajeetCodes/Skript"
$InstallDir = Join-Path $env:LOCALAPPDATA "Skript"
$ArchiveName = "skript-windows-x86_64.zip"
$ModelName = "skript-format-model.gguf"

Write-Host "Installing Skript for Windows..." -ForegroundColor Cyan

New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null

$ReleaseUrl = "https://github.com/$Repo/releases/latest/download/$ArchiveName"
$ModelUrl = "https://github.com/$Repo/releases/latest/download/$ModelName"
$ArchivePath = Join-Path $env:TEMP $ArchiveName

Write-Host "Downloading $ArchiveName..."
Invoke-WebRequest -Uri $ReleaseUrl -OutFile $ArchivePath

Write-Host "Extracting to $InstallDir..."
Expand-Archive -Path $ArchivePath -DestinationPath $InstallDir -Force
Remove-Item $ArchivePath -Force

$ModelsDir = Join-Path $InstallDir "models"
New-Item -ItemType Directory -Force -Path $ModelsDir | Out-Null
$ModelPath = Join-Path $ModelsDir $ModelName
if (-not (Test-Path $ModelPath)) {
    Write-Host "Downloading $ModelName (1.1 GB)..."
    Invoke-WebRequest -Uri $ModelUrl -OutFile $ModelPath
}

Write-Host "Setting up Python virtual environment..."
$VenvDir = Join-Path $InstallDir "venv"
if (-not (Test-Path $VenvDir)) {
    python -m venv $VenvDir
}
$Pip = Join-Path $VenvDir "Scripts\pip.exe"
$Req = Join-Path $InstallDir "worker\requirements.txt"
if (Test-Path $Req) {
    & $Pip install --upgrade pip
    & $Pip install -r $Req
}

$ExePath = Join-Path $InstallDir "skript.exe"
$Desktop = [Environment]::GetFolderPath("Desktop")
$WshShell = New-Object -ComObject WScript.Shell
$Shortcut = $WshShell.CreateShortcut((Join-Path $Desktop "Skript.lnk"))
$Shortcut.TargetPath = $ExePath
$Shortcut.WorkingDirectory = $InstallDir
$Shortcut.Save()

Write-Host "Skript installed to $InstallDir!" -ForegroundColor Green
Write-Host "Run $ExePath or use the Desktop shortcut."

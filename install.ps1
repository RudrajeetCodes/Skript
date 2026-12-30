$ErrorActionPreference = "Stop"

$Repo = "RudrajeetCodes/Skript"
$InstallDir = Join-Path $env:LOCALAPPDATA "Skript"
$ArchiveName = "skript-windows-x86_64.zip"
$ModelAsset = "skript-format-model.gguf"
$ModelName = "qwen2.5-1.5b-instruct-q4_k_m.gguf"

function Find-Python {
    $probes = @(
        @{ Command = "py"; Arguments = @("-3") },
        @{ Command = "python"; Arguments = @() },
        @{ Command = "python3"; Arguments = @() }
    )

    foreach ($probe in $probes) {
        $command = Get-Command $probe.Command -ErrorAction SilentlyContinue
        if (-not $command -or -not $command.Source) { continue }
        if ($command.Source -like "*\WindowsApps\*") { continue }

        $arguments = @($probe.Arguments) + @("-c", "import sys; print(sys.executable)")
        $output = & $command.Source @arguments 2>$null
        if ($LASTEXITCODE -eq 0 -and $output) {
            $candidate = ($output | Select-Object -Last 1).ToString().Trim()
            if (Test-Path $candidate) { return $candidate }
        }
    }

    $fallbackPaths = @()
    foreach ($version in @("313", "312", "311", "310")) {
        $fallbackPaths += Join-Path $env:LOCALAPPDATA "Programs\Python\Python$version\python.exe"
        $fallbackPaths += Join-Path $env:ProgramFiles "Python$version\python.exe"
        if (${env:ProgramFiles(x86)}) {
            $fallbackPaths += Join-Path ${env:ProgramFiles(x86)} "Python$version\python.exe"
        }
    }

    foreach ($candidate in $fallbackPaths) {
        if ($candidate -and (Test-Path $candidate)) { return $candidate }
    }

    return $null
}

Write-Host "Installing Skript for Windows..." -ForegroundColor Cyan

$PythonExe = Find-Python
if (-not $PythonExe) {
    throw "Python 3 is required. Install it with 'winget install -e --id Python.Python.3.12', reopen PowerShell, and rerun this installer."
}

Write-Host "Using Python: $PythonExe"
New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null

Get-Process -Name "skript" -ErrorAction SilentlyContinue | ForEach-Object {
    Write-Host "Closing running Skript..."
    Stop-Process -Id $_.Id -Force -ErrorAction SilentlyContinue
}
Get-CimInstance Win32_Process -ErrorAction SilentlyContinue |
    Where-Object { $_.CommandLine -and $_.CommandLine -like "*$InstallDir*worker*main.py*" } |
    ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }

$ReleaseUrl = "https://github.com/$Repo/releases/latest/download/$ArchiveName"
$ModelUrl = "https://github.com/$Repo/releases/latest/download/$ModelAsset"
$ArchivePath = Join-Path $env:TEMP $ArchiveName

Write-Host "Downloading $ArchiveName..."
Invoke-WebRequest -Uri $ReleaseUrl -OutFile $ArchivePath

Write-Host "Extracting to $InstallDir..."
Expand-Archive -Path $ArchivePath -DestinationPath $InstallDir -Force
Remove-Item $ArchivePath -Force

$ModelsDir = Join-Path $InstallDir "models"
$FormatterDir = Join-Path $ModelsDir "formatter"
New-Item -ItemType Directory -Force -Path $FormatterDir | Out-Null
$ModelPath = Join-Path $FormatterDir $ModelName
$LegacyModelPath = Join-Path $ModelsDir $ModelAsset
if (-not (Test-Path $ModelPath)) {
    if (Test-Path $LegacyModelPath) {
        Move-Item -Path $LegacyModelPath -Destination $ModelPath -Force
    } else {
        Write-Host "Downloading $ModelAsset (1.1 GB)..."
        Invoke-WebRequest -Uri $ModelUrl -OutFile $ModelPath
    }
}

Write-Host "Setting up Python virtual environment..."
$VenvDir = Join-Path $InstallDir "venv"
if (-not (Test-Path $VenvDir)) {
    & $PythonExe -m venv $VenvDir
}
$Pip = Join-Path $VenvDir "Scripts\pip.exe"
if (-not (Test-Path $Pip)) {
    throw "Python virtual environment setup failed: $Pip was not created."
}
$Req = Join-Path $InstallDir "worker\requirements-windows.txt"
if (-not (Test-Path $Req)) {
    $Req = Join-Path $InstallDir "worker\requirements.txt"
}
if (Test-Path $Req) {
    & $Pip install --upgrade pip
    if ($LASTEXITCODE -ne 0) { throw "pip upgrade failed." }
    & $Pip install -r $Req
    if ($LASTEXITCODE -ne 0) { throw "Python dependency installation failed." }
}

$ExePath = Join-Path $InstallDir "skript.exe"
$IconPath = Join-Path $InstallDir "assets\icon.ico"
$WshShell = New-Object -ComObject WScript.Shell

function New-SkriptShortcut([string]$Path) {
    $Shortcut = $WshShell.CreateShortcut($Path)
    $Shortcut.TargetPath = $ExePath
    $Shortcut.WorkingDirectory = $InstallDir
    if (Test-Path $IconPath) {
        $Shortcut.IconLocation = $IconPath
    }
    $Shortcut.Save()
}

$Desktop = [Environment]::GetFolderPath("Desktop")
New-SkriptShortcut (Join-Path $Desktop "Skript.lnk")
$StartMenuDir = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs"
New-Item -ItemType Directory -Force -Path $StartMenuDir | Out-Null
New-SkriptShortcut (Join-Path $StartMenuDir "Skript.lnk")

$UninstallScript = Join-Path $InstallDir "uninstall.ps1"
$UninstallKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Skript"
New-Item -Force -Path $UninstallKey | Out-Null
Set-ItemProperty -Path $UninstallKey -Name "DisplayName" -Value "Skript"
Set-ItemProperty -Path $UninstallKey -Name "DisplayVersion" -Value "1.3.0"
Set-ItemProperty -Path $UninstallKey -Name "Publisher" -Value "RudrajeetCodes"
Set-ItemProperty -Path $UninstallKey -Name "InstallLocation" -Value $InstallDir
Set-ItemProperty -Path $UninstallKey -Name "DisplayIcon" -Value $(if (Test-Path $IconPath) { $IconPath } else { $ExePath })
Set-ItemProperty -Path $UninstallKey -Name "UninstallString" -Value "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$UninstallScript`""
Set-ItemProperty -Path $UninstallKey -Name "NoModify" -Value 1 -Type DWord
Set-ItemProperty -Path $UninstallKey -Name "NoRepair" -Value 1 -Type DWord
Set-ItemProperty -Path $UninstallKey -Name "InstallDate" -Value (Get-Date -Format "yyyyMMdd")

Write-Host "Skript installed to $InstallDir!" -ForegroundColor Green
Write-Host "Open Skript from the Start Menu, Desktop shortcut, or $ExePath."

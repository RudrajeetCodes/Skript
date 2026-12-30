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
$Req = Join-Path $InstallDir "worker\requirements.txt"
if (Test-Path $Req) {
    & $Pip install --upgrade pip
    if ($LASTEXITCODE -ne 0) { throw "pip upgrade failed." }
    & $Pip install -r $Req
    if ($LASTEXITCODE -ne 0) { throw "Python dependency installation failed." }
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

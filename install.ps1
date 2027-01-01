$ErrorActionPreference = "Stop"

$Repo = "RudrajeetCodes/Skript"
$InstallDir = Join-Path $env:LOCALAPPDATA "Skript"
$ArchiveName = "skript-windows-x86_64.zip"
$ModelAsset = "skript-format-model.gguf"
$ModelName = "vesper-quill-0.8b-Q4_K_M.gguf"
$ModelSize = 534702880
$PreviousModelName = "qwen2.5-1.5b-instruct-q4_k_m.gguf"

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

function Install-Python {
    $version = "3.12.10"
    $installer = Join-Path $env:TEMP "python-$version-amd64.exe"

    $winget = Get-Command "winget" -ErrorAction SilentlyContinue
    if ($winget -and $winget.Source) {
        Write-Host "Python 3 not found. Installing with winget..."
        & $winget.Source install -e --id Python.Python.3.12 --silent --accept-package-agreements --accept-source-agreements 2>$null | Out-Null
        $found = Find-Python
        if ($found) { return $found }
        Write-Host "winget did not provide Python; downloading from python.org..." -ForegroundColor Yellow
    }

    Write-Host "Python 3 not found. Downloading Python $version from python.org..."
    Invoke-WebRequest -Uri "https://www.python.org/ftp/python/$version/python-$version-amd64.exe" -OutFile $installer

    Write-Host "Installing Python $version..."
    $proc = Start-Process -FilePath $installer -ArgumentList "/quiet", "InstallAllUsers=0", "PrependPath=1", "Include_launcher=0", "Include_pip=1", "Include_test=0" -Wait -PassThru
    Remove-Item $installer -Force -ErrorAction SilentlyContinue

    if ($null -ne $proc.ExitCode -and $proc.ExitCode -ne 0 -and $proc.ExitCode -ne 3010) {
        throw "Python installation failed with exit code $($proc.ExitCode). Install Python 3.12 from https://www.python.org/downloads/ and rerun this installer."
    }

    return Find-Python
}

function Ensure-VcRuntime {
    $required = @("msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll")
    $missing = @()
    foreach ($dll in $required) {
        if (-not (Test-Path (Join-Path $env:SystemRoot "System32\$dll"))) {
            $missing += $dll
        }
    }
    if ($missing.Count -eq 0) { return }

    Write-Host "Installing Microsoft Visual C++ Runtime (missing: $($missing -join ', '))..."
    $vcInstaller = Join-Path $env:TEMP "vc_redist.x64.exe"
    Invoke-WebRequest -Uri "https://aka.ms/vs/17/release/vc_redist.x64.exe" -OutFile $vcInstaller

    $isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
    try {
        if ($isAdmin) {
            $proc = Start-Process -FilePath $vcInstaller -ArgumentList "/install", "/quiet", "/norestart" -Wait -PassThru
        } else {
            $proc = Start-Process -FilePath $vcInstaller -ArgumentList "/install", "/quiet", "/norestart" -Verb RunAs -Wait -PassThru
        }
    } catch {
        throw "Installing Microsoft Visual C++ Runtime needs administrator approval. Approve the UAC prompt, or install https://aka.ms/vs/17/release/vc_redist.x64.exe manually and rerun the installer."
    }
    Remove-Item $vcInstaller -Force -ErrorAction SilentlyContinue

    if ($null -ne $proc.ExitCode -and $proc.ExitCode -eq 3010) {
        Write-Host "Visual C++ Runtime installed. A Windows restart is recommended before using Skript." -ForegroundColor Yellow
    } elseif ($null -ne $proc.ExitCode -and $proc.ExitCode -ne 0) {
        throw "Microsoft Visual C++ Runtime installation failed with exit code $($proc.ExitCode). Install https://aka.ms/vs/17/release/vc_redist.x64.exe manually and rerun."
    }
}

Write-Host "Installing Skript for Windows..." -ForegroundColor Cyan

$PythonExe = Find-Python
if (-not $PythonExe) {
    $PythonExe = Install-Python
}
if (-not $PythonExe) {
    throw "Python 3 could not be installed automatically. Install Python 3.12 from https://www.python.org/downloads/ and rerun this installer."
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
$ModelChecksumUrl = "https://github.com/$Repo/releases/latest/download/$ModelAsset.sha256"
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
$PreviousModelPath = Join-Path $FormatterDir $PreviousModelName
$LegacyModelPath = Join-Path $ModelsDir $ModelAsset
$ModelValid = (Test-Path $ModelPath) -and ((Get-Item $ModelPath).Length -eq $ModelSize)
if (-not $ModelValid) {
    if ((Test-Path $LegacyModelPath) -and ((Get-Item $LegacyModelPath).Length -eq $ModelSize)) {
        Move-Item -Path $LegacyModelPath -Destination $ModelPath -Force
    } else {
        $ModelDownload = "$ModelPath.download"
        $ModelChecksum = Join-Path $env:TEMP "$ModelAsset.sha256"
        Remove-Item $ModelDownload -Force -ErrorAction SilentlyContinue
        Remove-Item $ModelChecksum -Force -ErrorAction SilentlyContinue
        Write-Host "Downloading $ModelAsset (510 MB)..."
        try {
            Invoke-WebRequest -Uri $ModelChecksumUrl -OutFile $ModelChecksum
            $ExpectedModelHash = ((Get-Content -Path $ModelChecksum -TotalCount 1) -split "\s+")[0].ToLowerInvariant()
            if ($ExpectedModelHash -notmatch "^[0-9a-f]{64}$") {
                throw "Formatter model checksum file is invalid."
            }
            Invoke-WebRequest -Uri $ModelUrl -OutFile $ModelDownload
            if ((Get-Item $ModelDownload).Length -ne $ModelSize) {
                throw "Downloaded formatter model has unexpected size $((Get-Item $ModelDownload).Length); expected $ModelSize."
            }
            $ActualModelHash = (Get-FileHash -Path $ModelDownload -Algorithm SHA256).Hash.ToLowerInvariant()
            if ($ActualModelHash -ne $ExpectedModelHash) {
                throw "Downloaded formatter model checksum verification failed."
            }
            Move-Item -Path $ModelDownload -Destination $ModelPath -Force
        } finally {
            Remove-Item $ModelDownload -Force -ErrorAction SilentlyContinue
            Remove-Item $ModelChecksum -Force -ErrorAction SilentlyContinue
        }
    }
}
Write-Host "Setting up Python virtual environment..."
$VenvDir = Join-Path $InstallDir "venv"
$VenvPython = Join-Path $VenvDir "Scripts\python.exe"
$VenvConfig = Join-Path $VenvDir "pyvenv.cfg"
$VenvValid = (Test-Path $VenvPython) -and (Test-Path $VenvConfig)
if ($VenvValid) {
    & $VenvPython -c "import sys" 2>$null | Out-Null
    if ($LASTEXITCODE -ne 0) { $VenvValid = $false }
}
if (-not $VenvValid) {
    if (Test-Path $VenvDir) {
        Write-Host "Recreating incomplete Python virtual environment..."
        Remove-Item -Path $VenvDir -Recurse -Force
    }
    & $PythonExe -m venv $VenvDir
    if ($LASTEXITCODE -ne 0) {
        throw "Python virtual environment setup failed with exit code $LASTEXITCODE."
    }
}
$VenvPython = Join-Path $VenvDir "Scripts\python.exe"
if (-not (Test-Path $VenvPython)) {
    throw "Python virtual environment setup failed: $VenvPython was not created."
}
if (-not (Test-Path $VenvConfig)) {
    throw "Python virtual environment setup failed: $VenvConfig was not created."
}
$Req = Join-Path $InstallDir "worker\requirements-windows.txt"
if (-not (Test-Path $Req)) {
    $Req = Join-Path $InstallDir "worker\requirements.txt"
}
if (Test-Path $Req) {
    & $VenvPython -m pip install --disable-pip-version-check -r $Req
    if ($LASTEXITCODE -ne 0) { throw "Python dependency installation failed." }
}
Ensure-VcRuntime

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
Set-ItemProperty -Path $UninstallKey -Name "DisplayVersion" -Value "1.4.0"
Set-ItemProperty -Path $UninstallKey -Name "Publisher" -Value "RudrajeetCodes"
Set-ItemProperty -Path $UninstallKey -Name "InstallLocation" -Value $InstallDir
Set-ItemProperty -Path $UninstallKey -Name "DisplayIcon" -Value $(if (Test-Path $IconPath) { $IconPath } else { $ExePath })
Set-ItemProperty -Path $UninstallKey -Name "UninstallString" -Value "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$UninstallScript`""
Set-ItemProperty -Path $UninstallKey -Name "NoModify" -Value 1 -Type DWord
Set-ItemProperty -Path $UninstallKey -Name "NoRepair" -Value 1 -Type DWord
Set-ItemProperty -Path $UninstallKey -Name "InstallDate" -Value (Get-Date -Format "yyyyMMdd")

Remove-Item $LegacyModelPath -Force -ErrorAction SilentlyContinue
Remove-Item $PreviousModelPath -Force -ErrorAction SilentlyContinue

Write-Host "Skript installed to $InstallDir!" -ForegroundColor Green
Write-Host "Open Skript from the Start Menu, Desktop shortcut, or $ExePath."

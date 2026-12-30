param(
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA "Programs\TSI-Xview"),
    [switch]$NoDesktopShortcut,
    [switch]$NoStartMenuShortcut
)

$ErrorActionPreference = "Stop"

$ScriptDir = $PSScriptRoot
# Support running from either the unzipped package root or the repo's scripts/ folder
$CandidateExes = @(
    (Join-Path $ScriptDir "tsi-xview.exe"),
    (Join-Path (Split-Path -Parent $ScriptDir) "target\release\tsi-xview.exe")
)
$SourceExe = $CandidateExes | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
if (-not $SourceExe) {
    throw "Could not find tsi-xview.exe next to this installer or in target\release\."
}

$CandidateIcons = @(
    (Join-Path $ScriptDir "assets\tsi-xview.ico"),
    (Join-Path (Split-Path -Parent $ScriptDir) "assets\tsi-xview.ico")
)
$SourceIcon = $CandidateIcons | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1

Write-Host "Installing TSI-Xview to: $InstallDir"
New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null

$DestExe = Join-Path $InstallDir "tsi-xview.exe"
if (Get-Process -Name "tsi-xview" -ErrorAction SilentlyContinue) {
    throw "TSI-Xview is currently running. Please close it and run the installer again."
}
Copy-Item -LiteralPath $SourceExe -Destination $DestExe -Force

# Copy optional 32-bit Schick 33 / TWAIN helper right beside tsi-xview.exe
$CandidateHelpers = @(
    (Join-Path $ScriptDir "tsi-sensor-helper.exe"),
    (Join-Path (Split-Path -Parent $ScriptDir) "target\release\tsi-sensor-helper.exe")
)
$SourceHelper = $CandidateHelpers | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
if ($SourceHelper) {
    Copy-Item -LiteralPath $SourceHelper -Destination (Join-Path $InstallDir "tsi-sensor-helper.exe") -Force
}

$DestIcon = Join-Path $InstallDir "tsi-xview.ico"
if ($SourceIcon) {
    Copy-Item -LiteralPath $SourceIcon -Destination $DestIcon -Force
}

foreach ($docName in @("README.md", "HOW-TO.md", "LICENSE")) {
    $cands = @(
        (Join-Path $ScriptDir $docName),
        (Join-Path (Split-Path -Parent $ScriptDir) $docName)
    )
    $found = $cands | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
    if ($found) {
        Copy-Item -LiteralPath $found -Destination (Join-Path $InstallDir $docName) -Force
    }
}

# Generate uninstaller
$UninstallScript = Join-Path $InstallDir "uninstall-windows.ps1"
$UninstallContent = @'
$ErrorActionPreference = "Stop"
$InstallDir = $PSScriptRoot
if (Get-Process -Name "tsi-xview" -ErrorAction SilentlyContinue) {
    throw "TSI-Xview is currently running. Please close it before uninstalling."
}
$DesktopLnk = Join-Path ([Environment]::GetFolderPath("Desktop")) "TSI-Xview.lnk"
$StartMenuLnk = Join-Path ([Environment]::GetFolderPath("Programs")) "TSI-Xview.lnk"
Remove-Item -LiteralPath $DesktopLnk -Force -ErrorAction SilentlyContinue
Remove-Item -LiteralPath $StartMenuLnk -Force -ErrorAction SilentlyContinue
Remove-Item -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\TSI-Xview" -Recurse -Force -ErrorAction SilentlyContinue
Write-Host "Removed shortcuts and registry entry."
Write-Host "Your local settings/database in %LOCALAPPDATA%\TSI-Xview were kept."
Write-Host "You may now delete folder: $InstallDir"
'@
Set-Content -LiteralPath $UninstallScript -Value $UninstallContent -Encoding UTF8

# Create shortcuts
$WshShell = New-Object -ComObject WScript.Shell
function New-TsiShortcut([string]$Path) {
    $sc = $WshShell.CreateShortcut($Path)
    $sc.TargetPath = $DestExe
    $sc.WorkingDirectory = $InstallDir
    $sc.Description = "TSI-Xview - Dental Radiography and DICOM Workstation"
    if (Test-Path -LiteralPath $DestIcon) {
        $sc.IconLocation = "$DestIcon,0"
    }
    $sc.Save()
    Write-Host "Created shortcut: $Path"
}

if (-not $NoDesktopShortcut) {
    $DesktopDir = [Environment]::GetFolderPath("Desktop")
    if ($DesktopDir) {
        New-TsiShortcut (Join-Path $DesktopDir "TSI-Xview.lnk")
    }
}
if (-not $NoStartMenuShortcut) {
    $ProgramsDir = [Environment]::GetFolderPath("Programs")
    if ($ProgramsDir) {
        New-TsiShortcut (Join-Path $ProgramsDir "TSI-Xview.lnk")
    }
}

# Register per-user Apps & Features entry
$UninstallReg = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\TSI-Xview"
New-Item -Path $UninstallReg -Force | Out-Null
$ExeSizeKb = [Math]::Ceiling((Get-Item -LiteralPath $DestExe).Length / 1024)
Set-ItemProperty -Path $UninstallReg -Name "DisplayName" -Value "TSI-Xview"
Set-ItemProperty -Path $UninstallReg -Name "DisplayVersion" -Value "0.1.2"
Set-ItemProperty -Path $UninstallReg -Name "Publisher" -Value "TSI-Xview"
Set-ItemProperty -Path $UninstallReg -Name "InstallLocation" -Value $InstallDir
if (Test-Path -LiteralPath $DestIcon) {
    Set-ItemProperty -Path $UninstallReg -Name "DisplayIcon" -Value "$DestIcon,0"
}
Set-ItemProperty -Path $UninstallReg -Name "EstimatedSize" -Type DWord -Value $ExeSizeKb
Set-ItemProperty -Path $UninstallReg -Name "NoModify" -Type DWord -Value 1
Set-ItemProperty -Path $UninstallReg -Name "NoRepair" -Type DWord -Value 1
Set-ItemProperty -Path $UninstallReg -Name "UninstallString" -Value "powershell -NoProfile -ExecutionPolicy Bypass -File `"$UninstallScript`""

Write-Host ""
Write-Host "TSI-Xview installed successfully!"
Write-Host "Executable: $DestExe"
Write-Host "You can launch it from the Desktop or Start Menu shortcut."

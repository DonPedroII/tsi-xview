param(
    [switch]$LocalOnly
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
$ReleaseExe = Join-Path $RepoRoot "target\release\tsi-xview.exe"
$DebugExe   = Join-Path $RepoRoot "target\debug\tsi-xview.exe"
$IconPath   = Join-Path $RepoRoot "assets\tsi-xview.ico"

if (Test-Path $ReleaseExe) {
    $TargetExe = $ReleaseExe
} elseif (Test-Path $DebugExe) {
    $TargetExe = $DebugExe
} else {
    throw "No compiled executable found. Run 'cargo build --release --offline --bin tsi-xview' first."
}

$WshShell = New-Object -ComObject WScript.Shell

function New-AppShortcut([string]$ShortcutPath) {
    $sc = $WshShell.CreateShortcut($ShortcutPath)
    $sc.TargetPath = $TargetExe
    $sc.WorkingDirectory = $RepoRoot
    $sc.Description = "TSI-Xview - Digital Radiography and DICOM Workstation"
    if (Test-Path $IconPath) {
        $sc.IconLocation = "$IconPath,0"
    }
    $sc.Save()
    Write-Host "Created shortcut: $ShortcutPath -> $TargetExe"
}

$RepoShortcut = Join-Path $RepoRoot "TSI-Xview.lnk"
New-AppShortcut $RepoShortcut

if (-not $LocalOnly) {
    $DesktopDir = [Environment]::GetFolderPath("Desktop")
    if ($DesktopDir) {
        $DesktopShortcut = Join-Path $DesktopDir "TSI-Xview.lnk"
        New-AppShortcut $DesktopShortcut
    }
}

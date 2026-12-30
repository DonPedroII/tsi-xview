param(
    [switch]$SkipBuild,
    [string]$Version = "0.1.0"
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
$ExePath  = Join-Path $RepoRoot "target\release\tsi-xview.exe"
$DistDir  = Join-Path $RepoRoot "dist"
$StageDir = Join-Path $DistDir "TSI-Xview-Windows-x64"
$ZipPath  = Join-Path $DistDir "TSI-Xview-Windows-x64.zip"

if (-not $SkipBuild) {
    Write-Host "Building release binary..."
    Push-Location $RepoRoot
    try {
        cargo build --release --offline --bin tsi-xview
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build failed with exit code $LASTEXITCODE"
        }
    } finally {
        Pop-Location
    }
}

if (-not (Test-Path -LiteralPath $ExePath)) {
    throw "Release executable not found: $ExePath"
}

if (Test-Path -LiteralPath $StageDir) {
    Remove-Item -LiteralPath $StageDir -Recurse -Force
}
if (Test-Path -LiteralPath $ZipPath) {
    Remove-Item -LiteralPath $ZipPath -Force
}

New-Item -ItemType Directory -Path (Join-Path $StageDir "assets") -Force | Out-Null

Copy-Item -LiteralPath $ExePath -Destination (Join-Path $StageDir "tsi-xview.exe") -Force
$HelperCs = Join-Path $PSScriptRoot "tsi-sensor-helper.cs"
$HelperOut = Join-Path $RepoRoot "target\release\tsi-sensor-helper.exe"
$Csc = "C:\Windows\Microsoft.NET\Framework\v4.0.30319\csc.exe"
if ((Test-Path -LiteralPath $HelperCs) -and (Test-Path -LiteralPath $Csc)) {
    & $Csc /nologo /target:exe /platform:x86 /optimize+ "/out:$HelperOut" /r:System.Windows.Forms.dll /r:System.Drawing.dll $HelperCs
    if ($LASTEXITCODE -ne 0) {
        throw "Failed to compile 32-bit tsi-sensor-helper.exe"
    }
}
if (Test-Path -LiteralPath $HelperOut) {
    Copy-Item -LiteralPath $HelperOut -Destination (Join-Path $StageDir "tsi-sensor-helper.exe") -Force
}
Copy-Item -LiteralPath (Join-Path $RepoRoot "assets\tsi-xview.ico") -Destination (Join-Path $StageDir "assets\tsi-xview.ico") -Force
Copy-Item -LiteralPath (Join-Path $PSScriptRoot "install-windows.ps1") -Destination (Join-Path $StageDir "install-windows.ps1") -Force
Copy-Item -LiteralPath (Join-Path $PSScriptRoot "Install-TSI-Xview.bat") -Destination (Join-Path $StageDir "Install-TSI-Xview.bat") -Force

foreach ($doc in @("README.md", "HOW-TO.md", "LICENSE")) {
    $src = Join-Path $RepoRoot $doc
    if (Test-Path -LiteralPath $src) {
        Copy-Item -LiteralPath $src -Destination (Join-Path $StageDir $doc) -Force
    }
}

$Manifest = @"
TSI-Xview v$Version (Windows x64)
Built: $(Get-Date -Format "yyyy-MM-dd HH:mm:ss")

To install:
1. Extract all files from this zip.
2. Double-click Install-TSI-Xview.bat

This installs TSI-Xview per-user to %LOCALAPPDATA%\Programs\TSI-Xview
with Desktop and Start Menu shortcuts (no admin rights required).
"@
Set-Content -LiteralPath (Join-Path $StageDir "INSTALL.txt") -Value $Manifest -Encoding UTF8

$ProgressPreference = "SilentlyContinue"
Add-Type -AssemblyName System.IO.Compression.FileSystem
[System.IO.Compression.ZipFile]::CreateFromDirectory(
    $StageDir,
    $ZipPath,
    [System.IO.Compression.CompressionLevel]::Optimal,
    $false
)

$ZipInfo = Get-Item -LiteralPath $ZipPath
Write-Host "Packaged: $($ZipInfo.FullName) ($($ZipInfo.Length) bytes)"

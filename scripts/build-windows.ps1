<#
.SYNOPSIS
  One-command Windows x64 release packager for SP500 Native.
.DESCRIPTION
  1. Generates drivers/windows/sp500_winusb.cat (Inf2Cat / makecat / built-in wintrust.dll).
  2. Builds release sp500-probe.exe CLI.
  3. Builds the Tauri 2 NSIS Setup Wizard (SP500 Native_<ver>_x64-setup.exe) with bundled
     WinUSB driver and automatic post-install driver registration.
  4. Assembles dist/SP500-Native-v<ver>-win64-portable.zip + dist/SHA256SUMS-win64.txt.
#>
[CmdletBinding()]
param(
    [switch]$SkipTests,
    [switch]$PortableOnly,
    [switch]$SkipTauriBuild
)

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

$ScriptRoot = if ($PSScriptRoot) { $PSScriptRoot } else { Split-Path -Parent $MyInvocation.MyCommand.Path }
$RepoRoot   = Split-Path -Parent $ScriptRoot
$TauriDir   = Join-Path $RepoRoot "desktop\src-tauri"
$DistDir    = Join-Path $RepoRoot "dist"

$conf = Get-Content (Join-Path $TauriDir "tauri.conf.json") -Raw | ConvertFrom-Json
$Version = $conf.version
$Tag = "v$Version"

Write-Host "=== SP500 Native Windows x64 Release Build ($Tag) ==="

if (-not $SkipTests) {
    Write-Host "`n[1/5] Running sp500-core & sp500-desktop tests..."
    & cargo test --manifest-path (Join-Path $RepoRoot "Cargo.toml") --features "usb,export" --lib --test controller --test protocol
    if ($LASTEXITCODE -ne 0) { throw "sp500-core tests failed" }
    & cargo test --manifest-path (Join-Path $TauriDir "Cargo.toml")
    if ($LASTEXITCODE -ne 0) { throw "sp500-desktop tests failed" }
}

Write-Host "`n[2/5] Generating WinUSB security catalog (drivers/windows/sp500_winusb.cat)..."
& powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $ScriptRoot "build-winusb-cat.ps1")
if ($LASTEXITCODE -ne 0) { throw "build-winusb-cat.ps1 failed" }

Write-Host "`n[3/5] Building release sp500-probe.exe..."
& cargo build --release --manifest-path (Join-Path $RepoRoot "Cargo.toml") --features "usb,export" --bin sp500-probe
if ($LASTEXITCODE -ne 0) { throw "sp500-probe release build failed" }

if (-not $PortableOnly -and -not $SkipTauriBuild) {
    $tauriCli = Get-Command cargo-tauri -ErrorAction SilentlyContinue
    if (-not $tauriCli) {
        throw "cargo-tauri CLI not found. Install it with: cargo install tauri-cli --version `"^2`" --locked"
    }
    Write-Host "`n[4/5] Building Tauri 2 Windows NSIS Setup Wizard (with bundled WinUSB driver)..."
    Push-Location $TauriDir
    try {
        & cargo tauri build
        if ($LASTEXITCODE -ne 0) { throw "cargo tauri build failed" }
    } finally {
        Pop-Location
    }
} elseif ($PortableOnly) {
    Write-Host "`n[4/5] Building release sp500-desktop.exe (portable only)..."
    & cargo build --release --manifest-path (Join-Path $TauriDir "Cargo.toml")
    if ($LASTEXITCODE -ne 0) { throw "sp500-desktop release build failed" }
} else {
    Write-Host "`n[4/5] Skipping cargo tauri build (using existing NSIS bundle)..."
}

Write-Host "`n[5/5] Staging dist/ artifacts & SHA256SUMS-win64.txt..."
New-Item -ItemType Directory -Force -Path $DistDir | Out-Null

$StageDir = Join-Path $DistDir "SP500-Native-$Tag-win64-portable"
if (Test-Path $StageDir) { Remove-Item -Recurse -Force $StageDir }
New-Item -ItemType Directory -Force -Path $StageDir | Out-Null
New-Item -ItemType Directory -Force -Path (Join-Path $StageDir "driver") | Out-Null

$TauriTarget = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $TauriDir "target" }
$DesktopExe = Join-Path $TauriTarget "release\sp500-desktop.exe"
$WebViewDll = Join-Path $TauriTarget "release\WebView2Loader.dll"
$ProbeExe   = if ($env:CARGO_TARGET_DIR -and (Test-Path (Join-Path $env:CARGO_TARGET_DIR "release\sp500-probe.exe"))) {
    Join-Path $env:CARGO_TARGET_DIR "release\sp500-probe.exe"
} else {
    Join-Path $RepoRoot "target\release\sp500-probe.exe"
}

Copy-Item $DesktopExe $StageDir -Force
if (Test-Path $WebViewDll) {
    Copy-Item $WebViewDll $StageDir -Force
}
Copy-Item $ProbeExe $StageDir -Force
Copy-Item (Join-Path $RepoRoot "drivers\windows\*") (Join-Path $StageDir "driver\") -Force
Copy-Item (Join-Path $RepoRoot "README.md") $StageDir -Force
Copy-Item (Join-Path $RepoRoot "CHANGELOG.md") $StageDir -Force
Copy-Item (Join-Path $RepoRoot "LICENSE") $StageDir -Force

$ZipPath = Join-Path $DistDir "SP500-Native-$Tag-win64-portable.zip"
if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }
Add-Type -AssemblyName System.IO.Compression.FileSystem
[System.IO.Compression.ZipFile]::CreateFromDirectory($StageDir, $ZipPath, [System.IO.Compression.CompressionLevel]::Optimal, $false)

# Copy NSIS Setup Wizard alongside the portable ZIP
$BundleDir = Join-Path $TauriTarget "release\bundle"
$SetupCopied = @()
if (Test-Path $BundleDir) {
    Get-ChildItem -Path $BundleDir -Recurse -Include *.exe,*.msi -ErrorAction SilentlyContinue | ForEach-Object {
        $dest = Join-Path $DistDir $_.Name
        Copy-Item $_.FullName $dest -Force
        $SetupCopied += $dest
    }
}

# Generate SHA256SUMS-win64.txt for current version artifacts
$ChecksumFile = Join-Path $DistDir "SHA256SUMS-win64.txt"
$Targets = @($ZipPath) + $SetupCopied
$Lines = foreach ($f in ($Targets | Sort-Object)) {
    $h = (Get-FileHash -Path $f -Algorithm SHA256).Hash.ToLowerInvariant()
    "$h  $(Split-Path -Leaf $f)"
}
$Lines | Set-Content -Path $ChecksumFile -Encoding ASCII

Write-Host "`n=== Windows Release Artifacts Ready ==="
Get-Item ($Targets + @($ChecksumFile)) | Select-Object Name, Length, LastWriteTime | Format-Table -AutoSize

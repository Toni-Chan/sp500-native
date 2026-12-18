<#
.SYNOPSIS
  Generates drivers/windows/sp500_winusb.cat from sp500_winusb.inf at build time on Windows.
.DESCRIPTION
  Prefers Microsoft WDK Inf2Cat.exe if installed; otherwise uses Windows SDK makecat.exe
  (pre-installed on GitHub Actions windows-latest and Visual Studio Build Tools).
#>
[CmdletBinding()]
param(
    [string]$DriverDir = (Join-Path (Split-Path -Parent $PSScriptRoot) "drivers\windows")
)

$ErrorActionPreference = "Stop"

$DriverDir = (Resolve-Path $DriverDir).Path
$InfPath   = Join-Path $DriverDir "sp500_winusb.inf"
$CdfPath   = Join-Path $DriverDir "sp500_winusb.cdf"
$CatPath   = Join-Path $DriverDir "sp500_winusb.cat"

if (-not (Test-Path $InfPath)) {
    throw "Missing INF file: $InfPath"
}

function Find-KitTool {
    param([string]$ToolName, [string[]]$SubPaths)
    $roots = @(
        "${env:ProgramFiles(x86)}\Windows Kits\10",
        "$env:ProgramFiles\Windows Kits\10"
    )
    foreach ($root in $roots) {
        if (-not (Test-Path $root)) { continue }
        foreach ($sub in $SubPaths) {
            $pattern = Join-Path $root $sub
            $found = Get-ChildItem -Path $pattern -Filter $ToolName -ErrorAction SilentlyContinue |
                Sort-Object FullName -Descending |
                Select-Object -First 1
            if ($found) { return $found.FullName }
        }
    }
    $cmd = Get-Command $ToolName -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    return $null
}

$inf2cat = Find-KitTool -ToolName "Inf2Cat.exe" -SubPaths @("bin\*\x86", "bin\*\x64", "bin\x86", "bin\x64")
if ($inf2cat) {
    Write-Host "==> Generating sp500_winusb.cat via Inf2Cat ($inf2cat)..."
    & $inf2cat "/driver:$DriverDir" "/os:10_X64,10_X86,Server10_X64" "/uselocaltime"
    if ($LASTEXITCODE -eq 0 -and (Test-Path $CatPath)) {
        Write-Host "==> Generated $CatPath via Inf2Cat."
        exit 0
    }
    Write-Warning "Inf2Cat returned exit code $LASTEXITCODE; falling back to makecat.exe..."
}

$makecat = Find-KitTool -ToolName "makecat.exe" -SubPaths @("bin\*\x64", "bin\*\x86", "bin\x64", "bin\x86")
if (-not $makecat) {
    throw "Neither Inf2Cat.exe (WDK) nor makecat.exe (Windows 10/11 SDK) was found. Install the Windows 10/11 SDK to build sp500_winusb.cat."
}

if (-not (Test-Path $CdfPath)) {
    throw "Missing CDF file: $CdfPath"
}

Write-Host "==> Generating sp500_winusb.cat via makecat ($makecat)..."
Push-Location $DriverDir
try {
    if (Test-Path $CatPath) { Remove-Item -Force $CatPath }
    & $makecat -v $CdfPath
    if ($LASTEXITCODE -ne 0 -or -not (Test-Path $CatPath)) {
        throw "makecat.exe failed with exit code $LASTEXITCODE"
    }
} finally {
    Pop-Location
}

Write-Host "==> Generated $CatPath via makecat."

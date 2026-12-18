<#
.SYNOPSIS
  Cleanly removes the SP500 Native WinUSB driver package and its local signing certificate.
#>
[CmdletBinding()]
param(
    [switch]$NoElevate
)

$ErrorActionPreference = "Stop"
$CertSubject = "CN=SP500 Native Local WinUSB Driver"

function Test-IsAdmin {
    $id = [Security.Principal.WindowsIdentity]::GetCurrent()
    $p  = New-Object Security.Principal.WindowsPrincipal($id)
    return $p.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

function Get-NativeTool {
    param([string]$RelPath)
    $sysnative = Join-Path $env:WINDIR "Sysnative\$RelPath"
    if (Test-Path $sysnative) { return $sysnative }
    return (Join-Path $env:WINDIR "System32\$RelPath")
}

if (-not (Test-IsAdmin)) {
    if ($NoElevate) {
        Write-Error "Administrator privileges are required."
        exit 5
    }
    $psExe = Get-NativeTool "WindowsPowerShell\v1.0\powershell.exe"
    $proc = Start-Process -FilePath $psExe -ArgumentList "-NoProfile -ExecutionPolicy Bypass -File `"$PSCommandPath`" -NoElevate" -Verb RunAs -Wait -PassThru
    exit $proc.ExitCode
}

$pnputil = Get-NativeTool "pnputil.exe"
$lines = & $pnputil /enum-drivers 2>&1
$currentOem = $null
$removed = 0
foreach ($line in $lines) {
    if ($line -match ":\s*(oem\d+\.inf)\s*$") {
        $currentOem = $Matches[1]
    } elseif ($currentOem -and $line -match "sp500_winusb\.inf") {
        Write-Host "Removing driver package $currentOem (sp500_winusb.inf)..."
        & $pnputil /delete-driver $currentOem /uninstall /force
        $removed++
        $currentOem = $null
    }
}

foreach ($store in @("Cert:\LocalMachine\Root", "Cert:\LocalMachine\TrustedPublisher", "Cert:\LocalMachine\My")) {
    Get-ChildItem -Path $store -ErrorAction SilentlyContinue |
        Where-Object { $_.Subject -eq $CertSubject } |
        ForEach-Object {
            Write-Host "Removing local driver cert $($_.Thumbprint) from $store..."
            Remove-Item -Path $_.PSPath -Force -ErrorAction SilentlyContinue
        }
}

& $pnputil /scan-devices | Out-Null
Write-Host "Removed $removed SP500 Native WinUSB driver package(s)."

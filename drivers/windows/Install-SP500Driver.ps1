<#
.SYNOPSIS
  Automatically installs and binds Microsoft's inbox WinUSB driver to the
  Fujifilm Frontier SP500 (USB VID 04CB / PID 6121) on Windows 10/11.
.DESCRIPTION
  Works both when the SP500 is already connected AND when it is not plugged in yet:
    - Stages and installs drivers\windows\sp500_winusb.inf into the Windows Driver Store
      using an ephemeral per-machine local Code Signing certificate (whose private key is
      destroyed immediately after signing sp500_winusb.cat — the same security model as libwdi/Zadig).
    - References only Microsoft's inbox winusb.sys (zero custom kernel .sys binaries).
    - If a connected SP500 is currently bound to a non-WinUSB driver, forces Windows PnP
      to switch it to WinUSB via UpdateDriverForPlugAndPlayDevicesW.
#>
[CmdletBinding()]
param(
    [switch]$Force,
    [switch]$Quiet,
    [switch]$NoElevate,
    [string]$LogPath = (Join-Path $env:ProgramData "SP500Native\driver-install.log")
)

$ErrorActionPreference = "Stop"

$CertSubject = "CN=SP500 Native Local WinUSB Driver"
$HardwareId  = "USB\VID_04CB&PID_6121"
$DriverDir   = $PSScriptRoot
$InfSource   = Join-Path $DriverDir "sp500_winusb.inf"
$CatSource   = Join-Path $DriverDir "sp500_winusb.cat"
$CdfSource   = Join-Path $DriverDir "sp500_winusb.cdf"

function Write-Log {
    param([string]$Message, [string]$Level = "INFO")
    $stamp = (Get-Date).ToString("yyyy-MM-dd HH:mm:ss")
    $line  = "[$stamp] [$Level] $Message"
    try {
        $dir = Split-Path -Parent $LogPath
        if ($dir -and -not (Test-Path $dir)) {
            New-Item -ItemType Directory -Force -Path $dir | Out-Null
        }
        Add-Content -Path $LogPath -Value $line -Encoding UTF8
    } catch {
        # Best-effort logging
    }
    if (-not $Quiet -or $Level -eq "ERROR") {
        Write-Host $line
    }
}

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

function Get-ConnectedSp500Devices {
    try {
        return @(Get-PnpDevice -PresentOnly -ErrorAction SilentlyContinue |
            Where-Object { $_.InstanceId -like "USB\VID_04CB&PID_6121*" })
    } catch {
        return @()
    }
}

function Test-Sp500InfStaged {
    param([string]$PnpUtil)
    try {
        $out = & $PnpUtil /enum-drivers 2>&1 | Out-String
        return ($out -match "sp500_winusb\.inf")
    } catch {
        return $false
    }
}

function Ensure-CatalogFile {
    param([string]$StageDir)
    $cat = Join-Path $StageDir "sp500_winusb.cat"
    if (Test-Path $cat) { return $cat }

    Write-Log "Prebuilt sp500_winusb.cat not found next to INF; attempting to generate locally..." "WARN"
    $roots = @(
        "${env:ProgramFiles(x86)}\Windows Kits\10",
        "$env:ProgramFiles\Windows Kits\10"
    )
    foreach ($root in $roots) {
        if (-not (Test-Path $root)) { continue }
        $inf2cat = Get-ChildItem -Path (Join-Path $root "bin\*\x86") -Filter "Inf2Cat.exe" -ErrorAction SilentlyContinue |
            Sort-Object FullName -Descending | Select-Object -First 1
        if ($inf2cat) {
            Write-Log "Running Inf2Cat: $($inf2cat.FullName)"
            & $inf2cat.FullName "/driver:$StageDir" "/os:10_X64,10_X86,Server10_X64" "/uselocaltime" | Out-Null
            if ($LASTEXITCODE -eq 0 -and (Test-Path $cat)) { return $cat }
        }
        $makecat = Get-ChildItem -Path (Join-Path $root "bin\*\x64") -Filter "makecat.exe" -ErrorAction SilentlyContinue |
            Sort-Object FullName -Descending | Select-Object -First 1
        if ($makecat -and (Test-Path (Join-Path $StageDir "sp500_winusb.cdf"))) {
            Write-Log "Running makecat: $($makecat.FullName)"
            Push-Location $StageDir
            try {
                & $makecat.FullName -v (Join-Path $StageDir "sp500_winusb.cdf") | Out-Null
            } finally {
                Pop-Location
            }
            if ($LASTEXITCODE -eq 0 -and (Test-Path $cat)) { return $cat }
        }
    }
    # Zero-SDK fallback: use built-in Windows wintrust.dll CryptCATCDF* API (same API makecat.exe uses)
    $cdfFile = Join-Path $StageDir "sp500_winusb.cdf"
    if (Test-Path $cdfFile) {
        $wtCode = @'
using System;
using System.Runtime.InteropServices;

public static class Sp500WinTrustCatInstall {
    [UnmanagedFunctionPointer(CallingConvention.Winapi, CharSet = CharSet.Unicode)]
    public delegate void PfnCdfParseError(uint dwErrorArea, uint dwLocalError, string pwszLine);

    [StructLayout(LayoutKind.Sequential)]
    public struct CRYPTCATCDF {
        public uint cbStruct;
        public IntPtr hFile;
        public uint dwCurFilePos;
        public uint dwLastMemberOffset;
        [MarshalAs(UnmanagedType.Bool)]
        public bool fEOF;
        public IntPtr pwszResultDir;
        public IntPtr hCATStore;
    }

    [DllImport("wintrust.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern IntPtr CryptCATCDFOpen(string pwszFilePath, PfnCdfParseError pfnParseError);

    [DllImport("wintrust.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern IntPtr CryptCATCDFEnumCatAttributes(IntPtr pCDF, IntPtr pPrevAttr, PfnCdfParseError pfnParseError);

    [DllImport("wintrust.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern IntPtr CryptCATCDFEnumMembersByCDFTagEx(
        IntPtr pCDF, IntPtr pwszPrevCDFTag, PfnCdfParseError pfnParseError,
        ref IntPtr ppMember, [MarshalAs(UnmanagedType.Bool)] bool fContinueOnError, IntPtr pvReserved
    );

    [DllImport("wintrust.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern IntPtr CryptCATCDFEnumAttributesWithCDFTag(
        IntPtr pCDF, IntPtr pwszMemberTag, IntPtr pMember, IntPtr pPrevAttr, PfnCdfParseError pfnParseError
    );

    [DllImport("wintrust.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static extern bool CryptCATPersistStore(IntPtr hCatalog);

    [DllImport("wintrust.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static extern bool CryptCATCDFClose(IntPtr pCDF);

    public static void BuildFromCdf(string cdfPath, string workDir) {
        string prevDir = Environment.CurrentDirectory;
        Environment.CurrentDirectory = workDir;
        try {
            IntPtr cdfPtr = CryptCATCDFOpen(cdfPath, null);
            if (cdfPtr == IntPtr.Zero) throw new InvalidOperationException("CryptCATCDFOpen failed: " + Marshal.GetLastWin32Error());
            try {
                IntPtr catAttr = IntPtr.Zero;
                while ((catAttr = CryptCATCDFEnumCatAttributes(cdfPtr, catAttr, null)) != IntPtr.Zero) {}
                IntPtr prevTag = IntPtr.Zero;
                IntPtr member = IntPtr.Zero;
                while (true) {
                    prevTag = CryptCATCDFEnumMembersByCDFTagEx(cdfPtr, prevTag, null, ref member, false, IntPtr.Zero);
                    if (prevTag == IntPtr.Zero) break;
                    IntPtr memAttr = IntPtr.Zero;
                    while ((memAttr = CryptCATCDFEnumAttributesWithCDFTag(cdfPtr, prevTag, member, memAttr, null)) != IntPtr.Zero) {}
                }
                CRYPTCATCDF cdf = Marshal.PtrToStructure<CRYPTCATCDF>(cdfPtr);
                if (!CryptCATPersistStore(cdf.hCATStore)) throw new InvalidOperationException("CryptCATPersistStore failed: " + Marshal.GetLastWin32Error());
            } finally {
                CryptCATCDFClose(cdfPtr);
            }
        } finally {
            Environment.CurrentDirectory = prevDir;
        }
    }
}
'@
        if (-not ("Sp500WinTrustCatInstall" -as [type])) {
            Add-Type -TypeDefinition $wtCode -Language CSharp
        }
        Write-Log "Generating sp500_winusb.cat via built-in Windows wintrust.dll..."
        [Sp500WinTrustCatInstall]::BuildFromCdf($cdfFile, $StageDir)
        if ((Test-Path $cat) -and (Get-Item $cat).Length -gt 256) { return $cat }
    }
    throw "Missing sp500_winusb.cat and failed to generate catalog from sp500_winusb.cdf."
}

function Invoke-ForceBindWinUsb {
    param([string]$InfPath)
    $code = @'
using System;
using System.Runtime.InteropServices;

public static class Sp500NewDev {
    public const uint INSTALLFLAG_FORCE = 0x00000001;

    [DllImport("newdev.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static extern bool UpdateDriverForPlugAndPlayDevicesW(
        IntPtr hwndParent,
        string HardwareId,
        string FullInfPath,
        uint InstallFlags,
        out bool bRebootRequired
    );
}
'@
    if (-not ("Sp500NewDev" -as [type])) {
        Add-Type -TypeDefinition $code -Language CSharp
    }
    $reboot = $false
    $ok = [Sp500NewDev]::UpdateDriverForPlugAndPlayDevicesW(
        [IntPtr]::Zero,
        $HardwareId,
        $InfPath,
        [Sp500NewDev]::INSTALLFLAG_FORCE,
        [ref]$reboot
    )
    if (-not $ok) {
        $err = [Runtime.InteropServices.Marshal]::GetLastWin32Error()
        return @{ Ok = $false; ErrorCode = $err; Reboot = $reboot }
    }
    return @{ Ok = $true; ErrorCode = 0; Reboot = $reboot }
}

# Self-elevate when launched directly without Administrator privileges
if (-not (Test-IsAdmin)) {
    if ($NoElevate) {
        Write-Log "Administrator privileges are required to install the SP500 WinUSB driver." "ERROR"
        exit 5
    }
    $psExe = Get-NativeTool "WindowsPowerShell\v1.0\powershell.exe"
    $argList = @(
        "-NoProfile",
        "-ExecutionPolicy", "Bypass",
        "-File", "`"$PSCommandPath`"",
        "-NoElevate",
        "-LogPath", "`"$LogPath`""
    )
    if ($Force) { $argList += "-Force" }
    if ($Quiet) { $argList += "-Quiet" }
    try {
        $proc = Start-Process -FilePath $psExe -ArgumentList ($argList -join " ") -Verb RunAs -Wait -PassThru
        exit $proc.ExitCode
    } catch {
        Write-Log "UAC elevation was cancelled or failed: $($_.Exception.Message)" "ERROR"
        exit 1223
    }
}

Write-Log "=== SP500 Native WinUSB Driver Setup ==="
Write-Log "Source directory: $DriverDir"

if (-not (Test-Path $InfSource)) {
    Write-Log "Missing driver INF file: $InfSource" "ERROR"
    exit 2
}

$pnputil = Get-NativeTool "pnputil.exe"
Write-Log "Using pnputil: $pnputil"

# Fast-path idempotency check (avoids minting extra certificates on app upgrades)
$alreadyStaged = Test-Sp500InfStaged -PnpUtil $pnputil
$connectedDevs = Get-ConnectedSp500Devices
$allBoundWinUsb = $true
foreach ($d in $connectedDevs) {
    if ($d.Service -ine "WinUSB" -or $d.Status -ine "OK") {
        $allBoundWinUsb = $false
    }
}

if (-not $Force -and $alreadyStaged -and $allBoundWinUsb) {
    if ($connectedDevs.Count -gt 0) {
        Write-Log "SP500 WinUSB driver is already installed and bound to $($connectedDevs.Count) connected scanner(s)."
    } else {
        Write-Log "SP500 WinUSB driver is already pre-staged in Windows Driver Store (ready for plug-in)."
    }
    exit 0
}

$stageDir = Join-Path $env:TEMP ("sp500-winusb-stage-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $stageDir | Out-Null

$ephemeralCert = $null
try {
    Copy-Item -Path $InfSource -Destination (Join-Path $stageDir "sp500_winusb.inf") -Force
    if (Test-Path $CatSource) {
        Copy-Item -Path $CatSource -Destination (Join-Path $stageDir "sp500_winusb.cat") -Force
    }
    if (Test-Path $CdfSource) {
        Copy-Item -Path $CdfSource -Destination (Join-Path $stageDir "sp500_winusb.cdf") -Force
    }

    $stagedInf = Join-Path $stageDir "sp500_winusb.inf"
    $stagedCat = Ensure-CatalogFile -StageDir $stageDir

    # Create a per-machine ephemeral code-signing certificate (private key destroyed immediately after signing)
    Write-Log "Generating per-machine ephemeral certificate for local WinUSB catalog signing..."
    $ephemeralCert = New-SelfSignedCertificate `
        -Type CodeSigningCert `
        -Subject $CertSubject `
        -FriendlyName "SP500 Native Local WinUSB Driver" `
        -KeyAlgorithm RSA `
        -KeyLength 2048 `
        -HashAlgorithm SHA256 `
        -KeyExportPolicy NonExportable `
        -NotAfter (Get-Date).AddYears(10) `
        -CertStoreLocation "Cert:\LocalMachine\My"

    $cerPath = Join-Path $stageDir "sp500_local_driver.cer"
    Export-Certificate -Cert $ephemeralCert -FilePath $cerPath | Out-Null

    Write-Log "Trusting local driver certificate (Thumbprint: $($ephemeralCert.Thumbprint))..."
    Import-Certificate -FilePath $cerPath -CertStoreLocation "Cert:\LocalMachine\Root" | Out-Null
    Import-Certificate -FilePath $cerPath -CertStoreLocation "Cert:\LocalMachine\TrustedPublisher" | Out-Null

    Write-Log "Signing sp500_winusb.cat..."
    $sig = Set-AuthenticodeSignature -FilePath $stagedCat -Certificate $ephemeralCert -HashAlgorithm SHA256
    if ($sig.Status -ne "Valid") {
        throw "Failed to sign sp500_winusb.cat (status=$($sig.Status): $($sig.StatusMessage))"
    }

    # Destroy the ephemeral private key immediately so no signing key remains on disk
    $myCertPath = "Cert:\LocalMachine\My\$($ephemeralCert.Thumbprint)"
    if (Test-Path $myCertPath) {
        Remove-Item -Path $myCertPath -Force -ErrorAction SilentlyContinue
        Write-Log "Destroyed ephemeral private key after signing."
    }
    $ephemeralCert = $null

    Write-Log "Installing sp500_winusb.inf into Windows Driver Store via pnputil..."
    $pnpOut = & $pnputil /add-driver $stagedInf /install 2>&1 | Out-String
    $pnpExit = $LASTEXITCODE
    Write-Log "pnputil exit=$pnpExit`n$($pnpOut.Trim())"

    # Exit codes: 0 = installed, 259 = staged (no device attached yet), 3010 = installed (reboot recommended)
    if ($pnpExit -ne 0 -and $pnpExit -ne 259 -and $pnpExit -ne 3010) {
        throw "pnputil /add-driver failed with exit code $pnpExit."
    }

    # Trigger PnP hardware rescan so any waiting Unknown Device picks up the newly staged WinUSB driver
    & $pnputil /scan-devices 2>&1 | Out-Null

    # If an SP500 is currently plugged in and still bound to a non-WinUSB driver, force-bind it
    $afterDevs = Get-ConnectedSp500Devices
    $needsForce = $false
    foreach ($d in $afterDevs) {
        Write-Log "Connected SP500: $($d.InstanceId) Status=$($d.Status) Service=$($d.Service) FriendlyName=$($d.FriendlyName)"
        if ($d.Service -ine "WinUSB" -or $d.Status -ine "OK") {
            $needsForce = $true
        }
    }

    if ($needsForce) {
        Write-Log "Connected SP500 is bound to another/inactive driver; forcing switch to WinUSB..."
        $res = Invoke-ForceBindWinUsb -InfPath $stagedInf
        if ($res.Ok) {
            Write-Log "Force-bound WinUSB to connected SP500 (rebootRequired=$($res.Reboot))."
        } else {
            Write-Log ("UpdateDriverForPlugAndPlayDevicesW returned Win32 error 0x{0:X8}" -f $res.ErrorCode) "WARN"
        }
    }

    Write-Log "SP500 WinUSB driver setup completed successfully."
    exit 0
} catch {
    Write-Log "Driver installation failed: $($_.Exception.Message)" "ERROR"
    exit 1
} finally {
    if ($ephemeralCert -and $ephemeralCert.Thumbprint) {
        $myCertPath = "Cert:\LocalMachine\My\$($ephemeralCert.Thumbprint)"
        if (Test-Path $myCertPath) {
            Remove-Item -Path $myCertPath -Force -ErrorAction SilentlyContinue
        }
    }
    if (Test-Path $stageDir) {
        Remove-Item -Path $stageDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}

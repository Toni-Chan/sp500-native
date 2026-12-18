<#
.SYNOPSIS
  Generates drivers/windows/sp500_winusb.cat from sp500_winusb.inf at build time on Windows.
.DESCRIPTION
  Prefers Microsoft WDK Inf2Cat.exe if installed; otherwise uses Windows SDK makecat.exe
  (pre-installed on GitHub Actions windows-latest and Visual Studio Build Tools).
#>
[CmdletBinding()]
param(
    [string]$DriverDir = ""
)

$ErrorActionPreference = "Stop"

if (-not $DriverDir) {
    $scriptRoot = if ($PSScriptRoot) { $PSScriptRoot } else { Split-Path -Parent $MyInvocation.MyCommand.Path }
    $DriverDir = Join-Path (Split-Path -Parent $scriptRoot) "drivers\windows"
}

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
if ($makecat) {
    if (-not (Test-Path $CdfPath)) {
        throw "Missing CDF file: $CdfPath"
    }
    Write-Host "==> Generating sp500_winusb.cat via makecat ($makecat)..."
    Push-Location $DriverDir
    try {
        if (Test-Path $CatPath) { Remove-Item -Force $CatPath }
        & $makecat -v $CdfPath
        if ($LASTEXITCODE -eq 0 -and (Test-Path $CatPath)) {
            Write-Host "==> Generated $CatPath via makecat."
            exit 0
        }
        Write-Warning "makecat.exe returned exit code $LASTEXITCODE; falling back to built-in wintrust.dll..."
    } finally {
        Pop-Location
    }
}

# Fallback: invoke Windows' inbox wintrust.dll CryptCATCDF* API directly (the exact API makecat.exe calls).
# Requires zero Windows SDK / WDK installation and works on every Windows 10/11 machine.
if (-not (Test-Path $CdfPath)) {
    throw "Missing CDF file: $CdfPath"
}

$winTrustCode = @'
using System;
using System.IO;
using System.Runtime.InteropServices;

public static class Sp500WinTrustCat {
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
    public static extern IntPtr CryptCATCDFEnumCatAttributes(
        IntPtr pCDF, IntPtr pPrevAttr, PfnCdfParseError pfnParseError
    );

    [DllImport("wintrust.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern IntPtr CryptCATCDFEnumMembersByCDFTagEx(
        IntPtr pCDF,
        IntPtr pwszPrevCDFTag,
        PfnCdfParseError pfnParseError,
        ref IntPtr ppMember,
        [MarshalAs(UnmanagedType.Bool)] bool fContinueOnError,
        IntPtr pvReserved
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
        string lastError = null;
        PfnCdfParseError onErr = (area, code, line) => {
            lastError = string.Format("CDF parse error area=0x{0:X} code=0x{1:X} line={2}", area, code, line);
        };
        try {
            IntPtr cdfPtr = CryptCATCDFOpen(cdfPath, onErr);
            if (cdfPtr == IntPtr.Zero) {
                int err = Marshal.GetLastWin32Error();
                throw new InvalidOperationException("CryptCATCDFOpen failed (Win32=" + err + "): " + (lastError ?? ""));
            }
            try {
                IntPtr catAttr = IntPtr.Zero;
                while ((catAttr = CryptCATCDFEnumCatAttributes(cdfPtr, catAttr, onErr)) != IntPtr.Zero) {}

                IntPtr prevTag = IntPtr.Zero;
                IntPtr member = IntPtr.Zero;
                int memberCount = 0;
                while (true) {
                    prevTag = CryptCATCDFEnumMembersByCDFTagEx(cdfPtr, prevTag, onErr, ref member, false, IntPtr.Zero);
                    if (prevTag == IntPtr.Zero) break;
                    if (member == IntPtr.Zero) {
                        throw new InvalidOperationException("CryptCATCDFEnumMembersByCDFTagEx returned null member: " + (lastError ?? ""));
                    }
                    memberCount++;
                    IntPtr memAttr = IntPtr.Zero;
                    while ((memAttr = CryptCATCDFEnumAttributesWithCDFTag(cdfPtr, prevTag, member, memAttr, onErr)) != IntPtr.Zero) {}
                }
                if (memberCount == 0) {
                    throw new InvalidOperationException("No catalog members hashed from CDF: " + (lastError ?? ""));
                }
                CRYPTCATCDF cdf = Marshal.PtrToStructure<CRYPTCATCDF>(cdfPtr);
                if (!CryptCATPersistStore(cdf.hCATStore)) {
                    int err = Marshal.GetLastWin32Error();
                    throw new InvalidOperationException("CryptCATPersistStore failed (Win32=" + err + ")");
                }
            } finally {
                CryptCATCDFClose(cdfPtr);
            }
        } finally {
            Environment.CurrentDirectory = prevDir;
        }
    }
}
'@

if (-not ("Sp500WinTrustCat" -as [type])) {
    Add-Type -TypeDefinition $winTrustCode -Language CSharp
}

Write-Host "==> Generating sp500_winusb.cat via built-in Windows wintrust.dll..."
if (Test-Path $CatPath) { Remove-Item -Force $CatPath }
[Sp500WinTrustCat]::BuildFromCdf($CdfPath, $DriverDir)
if (-not (Test-Path $CatPath) -or (Get-Item $CatPath).Length -lt 256) {
    throw "wintrust.dll did not produce a valid catalog at $CatPath"
}

Write-Host "==> Generated $CatPath ($((Get-Item $CatPath).Length) bytes) via wintrust.dll."

; SP500 Native — Tauri 2 NSIS Installer Hooks
; Automatically pre-installs and binds Microsoft's inbox WinUSB driver to the
; Fujifilm Frontier SP500 (USB VID 04CB / PID 6121) at the end of installation
; so users can scan immediately after finishing the setup wizard — no Zadig required.

!macro NSIS_HOOK_POSTINSTALL
  IfFileExists "$INSTDIR\driver\Install-SP500Driver.ps1" 0 sp500_skip_driver

  DetailPrint "Installing Fujifilm Frontier SP500 USB driver (WinUSB)..."

  ; Resolve native 64-bit PowerShell even when the NSIS installer runs under WOW64
  StrCpy $0 "$WINDIR\System32\WindowsPowerShell\v1.0\powershell.exe"
  IfFileExists "$WINDIR\Sysnative\WindowsPowerShell\v1.0\powershell.exe" 0 +2
  StrCpy $0 "$WINDIR\Sysnative\WindowsPowerShell\v1.0\powershell.exe"

  nsExec::ExecToLog '"$0" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$INSTDIR\driver\Install-SP500Driver.ps1" -Quiet -NoElevate'
  Pop $1

  IntCmp $1 0 sp500_drv_ok sp500_drv_warn sp500_drv_warn
  sp500_drv_ok:
    DetailPrint "SP500 WinUSB driver installed and ready."
    Goto sp500_skip_driver
  sp500_drv_warn:
    DetailPrint "Note: Automatic SP500 USB driver setup returned exit code $1. You can retry with one click inside SP500 Native."

  sp500_skip_driver:
!macroend

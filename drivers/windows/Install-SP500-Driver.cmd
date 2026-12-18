@echo off
setlocal
set "PS=%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe"
if exist "%SystemRoot%\Sysnative\WindowsPowerShell\v1.0\powershell.exe" (
  set "PS=%SystemRoot%\Sysnative\WindowsPowerShell\v1.0\powershell.exe"
)
echo Installing Fujifilm Frontier SP500 WinUSB driver...
"%PS%" -NoProfile -ExecutionPolicy Bypass -File "%~dp0Install-SP500Driver.ps1" %*
set "ERR=%ERRORLEVEL%"
if "%ERR%"=="0" (
  echo.
  echo SP500 WinUSB driver is ready! You can now launch SP500 Native and connect your scanner.
) else (
  echo.
  echo Driver installation exited with code %ERR%.
  echo See %%ProgramData%%\SP500Native\driver-install.log for details.
)
echo.
pause
exit /b %ERR%

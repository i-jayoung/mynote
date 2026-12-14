@echo off
setlocal
set "MYNOTE_SETUP=%~dp0MyNote-@VERSION@-windows-x64-Setup.exe"
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -Command "$ErrorActionPreference='Stop'; if (-not [Environment]::Is64BitOperatingSystem -or (Get-FileHash -LiteralPath $env:MYNOTE_SETUP -Algorithm SHA256).Hash -ne '@WINDOWS@') { exit 1 }"
if errorlevel 1 (
  echo Installer verification failed. Extract the complete archive on 64-bit Windows.
  pause
  exit /b 1
)
start "" "%MYNOTE_SETUP%"

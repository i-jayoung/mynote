@echo off
setlocal
set "MYNOTE_ARCH=x64"
set "MYNOTE_HASH=@WINDOWS@"
set "MYNOTE_ARM=@WINARM@"
if defined MYNOTE_ARM (
  if /i "%PROCESSOR_ARCHITECTURE%"=="ARM64" set "MYNOTE_ARCH=arm64"
  if /i "%PROCESSOR_ARCHITEW6432%"=="ARM64" set "MYNOTE_ARCH=arm64"
  "%SystemRoot%\System32\reg.exe" query "HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment" /v PROCESSOR_ARCHITECTURE 2>nul | "%SystemRoot%\System32\findstr.exe" /i "ARM64" >nul && set "MYNOTE_ARCH=arm64"
)
if "%MYNOTE_ARCH%"=="arm64" set "MYNOTE_HASH=%MYNOTE_ARM%"
set "MYNOTE_SETUP=%~dp0MyNote-@VERSION@-windows-%MYNOTE_ARCH%-Setup.exe"
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -Command "$ErrorActionPreference='Stop'; if (-not [Environment]::Is64BitOperatingSystem -or (Get-FileHash -LiteralPath $env:MYNOTE_SETUP -Algorithm SHA256).Hash -ne $env:MYNOTE_HASH) { exit 1 }"
if errorlevel 1 (
  echo Installer verification failed. Extract the complete archive on 64-bit Windows.
  pause
  exit /b 1
)
start "" "%MYNOTE_SETUP%"

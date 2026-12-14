@echo off
setlocal
pushd "%~dp0" || exit /b 1
where python.exe >nul 2>&1 || (echo Python 3.11+ is required. & pause & exit /b 1)
where pwsh.exe >nul 2>&1 || set "PATH=%PATH%;%USERPROFILE%\.cache\codex-runtimes\codex-primary-runtime\dependencies\native\powershell"
where pwsh.exe >nul 2>&1 || (echo PowerShell 7.4+ is required. & pause & exit /b 1)
echo PRODUCTION: build, sign the update manifest, upload and publish to all users.
choice /C YN /N /M "Publish the current version to production? [Y/N] "
if not "%errorlevel%"=="1" exit /b 1
python -I -X utf8 -u scripts\build_all.py --publish
set "result=%errorlevel%"
popd
pause
exit /b %result%

@echo off
setlocal
pushd "%~dp0" || exit /b 1
where python.exe >nul 2>&1 || (echo Python 3.11+ is required. See docs\RELEASE.md & pause & exit /b 1)
python -I -X utf8 -u scripts\build_all.py --daily
set "result=%errorlevel%"
if "%result%"=="0" start "" explorer.exe "%CD%\dist\daily"
popd
pause
exit /b %result%

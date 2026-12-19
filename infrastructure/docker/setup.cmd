@echo off
setlocal
echo ==========================================================
echo   Vekko Self-Hosted Server - Windows Setup Launcher
echo ==========================================================

where pwsh >nul 2>nul
if %ERRORLEVEL%==0 (
  pwsh -NoProfile -ExecutionPolicy Bypass -File "%~dp0setup.ps1" %*
) else (
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0setup.ps1" %*
)

set "EXIT_CODE=%ERRORLEVEL%"
if not "%EXIT_CODE%"=="0" (
  echo.
  echo Setup exited with error code %EXIT_CODE%.
  pause
)
exit /b %EXIT_CODE%

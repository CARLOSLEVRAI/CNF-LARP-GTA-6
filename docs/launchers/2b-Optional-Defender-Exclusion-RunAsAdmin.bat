@echo off
setlocal
title Larp - Optional: exclude the pipeline cache from Windows Defender (Run as Administrator)
set "LARP_ROOT=%~dp0"
if "%LARP_ROOT:~-1%"=="\" set "LARP_ROOT=%LARP_ROOT:~0,-1%"
if not defined LARP_GAME_DIR if exist "%LARP_ROOT%\game-dir.txt" set /p "LARP_GAME_DIR="<"%LARP_ROOT%\game-dir.txt"
set "LARP_GAME_DIR=%LARP_GAME_DIR:"=%"
set "CACHE=%LARP_CACHE_DIR%"
if defined CACHE goto :cache_ready
if not defined LARP_GAME_DIR goto :user_cache
if "%LARP_GAME_DIR:~-1%"=="\" set "LARP_GAME_DIR=%LARP_GAME_DIR:~0,-1%"
for %%I in ("%LARP_GAME_DIR%") do set "CACHE=%%~dpI%%~nxI.larp-cache"
if exist "%CACHE%\pipelines" goto :cache_ready
:user_cache
set "CACHE=%LOCALAPPDATA%\larp\cache"
:cache_ready
set "PIPELINES=%CACHE%\pipelines"
if defined LARP_PIPELINE_CACHE_DIR set "PIPELINES=%LARP_PIPELINE_CACHE_DIR%"
if not exist "%PIPELINES%" (
    echo ERROR: Pipeline cache folder not found:
    echo   %PIPELINES%
    echo Launch Larp once normally before adding a Defender exclusion.
    pause
    exit /b 1
)

net session >nul 2>&1
if errorlevel 1 (
    echo ====================================================================
    echo  ERROR: Please right-click this file and choose:
    echo         "Run as administrator"
    echo ====================================================================
    echo.
    pause
    exit /b 1
)

echo ====================================================================
echo  OPTIONAL: Windows Defender exclusion for the compiled pipeline cache
echo ====================================================================
echo.
echo  The first start writes about 75,000 small files (2.5 GB) to:
echo    %PIPELINES%
echo  Defender's real-time protection scans each one. Measured on a
echo  6-core PC it used about 4.5%% of all processor time during that
echo  first compilation, so expect a few percent at most.
echo.
echo  Only this one folder is excluded. It holds compiled shader data,
echo  no programs.
echo.
echo    [1] Add the exclusion
echo    [2] Remove the exclusion
echo    [3] Cancel
echo.
choice /c 123 /n /m "Press 1, 2 or 3: "
if errorlevel 3 exit /b 0
if errorlevel 2 (
    powershell -NoProfile -Command "Remove-MpPreference -ExclusionPath '%PIPELINES%'"
    echo Removed.
) else (
    powershell -NoProfile -Command "Add-MpPreference -ExclusionPath '%PIPELINES%'"
    echo Added.
)
echo.
pause

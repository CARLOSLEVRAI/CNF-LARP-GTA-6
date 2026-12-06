@echo off
setlocal
title GTA VI - Larp Series S (RTX 3060 Laptop 6GB)
set "LARP_ROOT=%~dp0"
if "%LARP_ROOT:~-1%"=="\" set "LARP_ROOT=%LARP_ROOT:~0,-1%"

if not exist "%LARP_ROOT%\game-dir.txt" (
    echo ERROR: game-dir.txt not found. Run configure.cmd first.
    pause
    exit /b 1
)

set /p "LARP_GAME_DIR="<"%LARP_ROOT%\game-dir.txt"
set "LARP_GAME_DIR=%LARP_GAME_DIR:"=%"
if "%LARP_GAME_DIR:~-1%"=="\" set "LARP_GAME_DIR=%LARP_GAME_DIR:~0,-1%"
set "LARP_GAME_EXE=%LARP_GAME_DIR%\game_scarlett_master.exe"
if not exist "%LARP_GAME_EXE%" (
    echo ERROR: game_scarlett_master.exe not found at:
    echo   %LARP_GAME_EXE%
    pause
    exit /b 1
)

if not exist "%LARP_ROOT%\cache" mkdir "%LARP_ROOT%\cache"
if not exist "%LARP_ROOT%\data" mkdir "%LARP_ROOT%\data"
if not exist "%LARP_ROOT%\logs" mkdir "%LARP_ROOT%\logs"

set "LARP_CACHE_DIR=%LARP_ROOT%\cache"
set "LARP_DATA_DIR=%LARP_ROOT%\data"
set "LARP_DLSS_PATH=%LARP_ROOT%\bin\dlss"
set "LARP_FSR_PATH=%LARP_ROOT%\bin\fsr"
set "LARP_SHADER_REPLACE=%LARP_ROOT%\bin\shader-replace"
set "LARP_CONTROLS=mnk"
set "LARP_PROMPTS=keys"
set "LARP_DISPLAY_MODE=borderless"
set "LARP_UPSCALER=dlss"
set "LARP_UPSCALER_SCALE=performance"
set "LARP_FRAME_GENERATION=off"
set "LARP_TEXTURE_DETAIL=2"
set "LARP_PRELOAD_THREADS=medium"
set "LARP_BYTE_VIEWS=0"
set "LARP_D3D12_DRED=1"

echo Starting GTA VI - Larp Series S for RTX 3060 Laptop 6GB...
echo stream_budget should be 1200-1500 in options.ini.
echo Frame Generation is disabled and buffer views use the compatibility path.
echo.

pushd "%LARP_ROOT%"
powershell.exe -NoProfile -ExecutionPolicy Bypass -Command "$log = Join-Path (Join-Path $env:LARP_ROOT 'logs') ('larp-rtx3060-seriess-{0:yyyyMMdd-HHmmss}.log' -f (Get-Date)); Write-Host ('Log: ' + $log); & (Join-Path $env:LARP_ROOT 'bin\larp.exe') run $env:LARP_GAME_EXE --console series-s --stream-budget 1500 --execute 2>&1 | Tee-Object -FilePath $log; exit $LASTEXITCODE"
set "RC=%ERRORLEVEL%"
popd
if not "%RC%"=="0" pause
exit /b %RC%

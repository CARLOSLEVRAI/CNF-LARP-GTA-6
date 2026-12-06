@echo off
setlocal EnableExtensions DisableDelayedExpansion
if not exist "%~dp03-Play-SeriesS-KBM.bat" (
    echo missing 3-Play-SeriesS-KBM.bat 1>&2
    exit /b 1
)
if defined LARP_SKIP_PIPELINES (
    set "LARP_SKIP_PIPELINES=%LARP_SKIP_PIPELINES%,7c90a988167650a1"
) else (
    set "LARP_SKIP_PIPELINES=7c90a988167650a1"
)
call "%~dp03-Play-SeriesS-KBM.bat"
exit /b %errorlevel%

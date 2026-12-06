# Discord Rich Presence for larp CNF

Lightweight, resilient Discord Rich Presence integration for **larp CNF** on both **Windows** and **Linux**.

When the game starts, it connects to Discord Desktop via local IPC, displays the game title, custom cover artwork, elapsed playtime timer, and active console profile (`Series S Profile` or `Series X Profile`).

- **Mid-Session Discord Restarts:** Automatically catches IPC socket drops or Discord Desktop restarts during gameplay, closes the stale socket, and reconnects cleanly while preserving the original session start timestamp.
- **Graceful Shutdown & Cleanup:** Uses a cross-platform stop-flag sentinel (`--stop-file`), POSIX signal handlers (`SIGTERM`, `SIGINT`, `SIGBREAK`), and a parent-PID watchdog (`--parent-pid`) so `rpc.clear()` and `rpc.close()` execute cleanly before exiting, backed by a bounded 3-second force-kill fallback.

## Requirements

* **Discord Desktop** (running locally; web browser tabs do not expose local IPC sockets)
* **Python 3**
* **`pypresence`** (`pip install pypresence` or `sudo pacman -S python-pypresence` on Arch-based distros)

> **Safe Fallback:** If Python or `pypresence` is not installed, `Discord_RPC.py` exits silently and the game launchers continue running normally without errors.

## File Layout

Place `Discord_RPC.py` in the root of your release folder alongside `series-s.cmd`, `series-x.cmd`, and the `linux/` directory:

```text
Larp/
├── bin/
├── linux/
│   └── run.sh
├── Discord_RPC.py
├── series-s.cmd
└── series-x.cmd
```

## Windows Setup (`.cmd` Launchers)

Update `series-s.cmd` and `series-x.cmd` so each launcher resolves the actual `python.exe` executable (avoiding short-lived `py.exe` launcher stub PIDs), passes `--stop-file` and `--parent-pid`, and waits up to 3 seconds for `Discord_RPC.py` to execute `rpc.clear()` / `rpc.close()` before falling back to `Stop-Process -Force`.

### `series-s.cmd`

```bat
@echo off
setlocal
set "RPC_STOP=%TEMP%\larp-rpc-stop-%RANDOM%-%RANDOM%.flag"
if exist "%RPC_STOP%" del /f /q "%RPC_STOP%" >nul 2>&1

for /f "usebackq delims=" %%i in (`powershell -NoProfile -Command "$pyExe = $null; if (Get-Command python -ErrorAction SilentlyContinue) { $pyExe = (Get-Command python).Source } elseif (Get-Command py -ErrorAction SilentlyContinue) { $pyExe = (& py -3 -c 'import sys; print(sys.executable)' 2>$null) }; if ($pyExe -and (Test-Path $pyExe)) { $p = Start-Process -FilePath $pyExe -ArgumentList @('%~dp0Discord_RPC.py', '--profile', 'Series S Profile', '--stop-file', '%RPC_STOP%', '--parent-pid', $PID) -WindowStyle Hidden -PassThru -ErrorAction SilentlyContinue; if ($p) { $p.Id } }"`) do set "RPC_PID=%%i"

powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0bin\launch.ps1" -SeriesS %*

if defined RPC_PID (
    type nul > "%RPC_STOP%" 2>nul
    powershell -NoProfile -Command "$p = Get-Process -Id %RPC_PID% -ErrorAction SilentlyContinue; if ($p -and -not $p.WaitForExit(3000)) { Stop-Process -Id %RPC_PID% -Force -ErrorAction SilentlyContinue }"
)
if exist "%RPC_STOP%" del /f /q "%RPC_STOP%" >nul 2>&1
pause
```

### `series-x.cmd`

```bat
@echo off
setlocal
set "RPC_STOP=%TEMP%\larp-rpc-stop-%RANDOM%-%RANDOM%.flag"
if exist "%RPC_STOP%" del /f /q "%RPC_STOP%" >nul 2>&1

for /f "usebackq delims=" %%i in (`powershell -NoProfile -Command "$pyExe = $null; if (Get-Command python -ErrorAction SilentlyContinue) { $pyExe = (Get-Command python).Source } elseif (Get-Command py -ErrorAction SilentlyContinue) { $pyExe = (& py -3 -c 'import sys; print(sys.executable)' 2>$null) }; if ($pyExe -and (Test-Path $pyExe)) { $p = Start-Process -FilePath $pyExe -ArgumentList @('%~dp0Discord_RPC.py', '--profile', 'Series X Profile', '--stop-file', '%RPC_STOP%', '--parent-pid', $PID) -WindowStyle Hidden -PassThru -ErrorAction SilentlyContinue; if ($p) { $p.Id } }"`) do set "RPC_PID=%%i"

powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0bin\launch.ps1" %*

if defined RPC_PID (
    type nul > "%RPC_STOP%" 2>nul
    powershell -NoProfile -Command "$p = Get-Process -Id %RPC_PID% -ErrorAction SilentlyContinue; if ($p -and -not $p.WaitForExit(3000)) { Stop-Process -Id %RPC_PID% -Force -ErrorAction SilentlyContinue }"
)
if exist "%RPC_STOP%" del /f /q "%RPC_STOP%" >nul 2>&1
pause
```

## Linux Setup (`linux/run.sh`)

Hook `Discord_RPC.py` into the `cleanup()` trap inside `linux/run.sh` so it launches automatically with `./linux/run.sh`, passes `--parent-pid "$$"`, sends `SIGTERM` for graceful `rpc.clear()` / `rpc.close()` cleanup, and enforces a 3-second bounded `SIGKILL` fallback:

```bash
TAIL_PID=""
RPC_PID=""
cleanup() {
  if [[ -n "$RPC_PID" ]] && kill -0 "$RPC_PID" 2>/dev/null; then
    kill -TERM "$RPC_PID" 2>/dev/null || true
    for _ in {1..30}; do
      kill -0 "$RPC_PID" 2>/dev/null || break
      sleep 0.1
    done
    kill -KILL "$RPC_PID" 2>/dev/null || true
    wait "$RPC_PID" 2>/dev/null || true
  fi
  if [[ -n "$TAIL_PID" ]]; then
    kill "$TAIL_PID" 2>/dev/null || true
    wait "$TAIL_PID" 2>/dev/null || true
  fi
  rm -f "$BATCH_FILE"
}
trap cleanup EXIT

RPC_SCRIPT=""
if [[ -f "$REPO_ROOT/Discord_RPC.py" ]]; then
  RPC_SCRIPT="$REPO_ROOT/Discord_RPC.py"
elif [[ -f "$SCRIPT_DIR/Discord_RPC.py" ]]; then
  RPC_SCRIPT="$SCRIPT_DIR/Discord_RPC.py"
fi

if [[ "$DRY_RUN" -eq 0 && -n "$RPC_SCRIPT" ]] && command -v python3 >/dev/null 2>&1; then
  RPC_PROFILE="Series X Profile"
  for arg in "${PASS_ARGS[@]}"; do
    if [[ "$arg" == "-SeriesS" || "$arg" == "--series-s" ]]; then
      RPC_PROFILE="Series S Profile"
    fi
  done
  python3 "$RPC_SCRIPT" --profile "$RPC_PROFILE" --parent-pid "$$" &
  RPC_PID=$!
fi
```

### Usage on Linux

* **Series X Profile (Default):** `./linux/run.sh`
* **Series S Profile:** `./linux/run.sh -- -SeriesS`

## Custom Discord Application ID (Optional)

`Discord_RPC.py` comes preconfigured with a ready-to-use Discord Application ID and cover art asset. If you want to use your own custom title or artwork:

1. Create an application in the [Discord Developer Portal](https://discord.com/developers/applications).
2. Copy the **Application ID** from **General Information** and replace `CLIENT_ID` in `Discord_RPC.py`.
3. Upload an image under **Rich Presence → Art Assets** and set `large_image` to your asset's name.

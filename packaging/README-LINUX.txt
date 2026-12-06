LINUX / PROTON - READ THIS FIRST
================================
This is the Linux package. DO NOT use configure.cmd / series-x.cmd - those
are Windows-only (PowerShell wrappers). On Linux you use the shell scripts:

  1. cd linux
  2. ./setup.sh            (one time: Proton prefix + real d3dcompiler_47)
  3. ./run.sh /path/to/game_scarlett_master.exe
     Add --console series-s for 6-12 GB cards, series-x is the default.

Notes
-----
- The prebuilt bin\larp.exe in this package IS the program - you do not
  need to build anything. linux/build.sh is only for building from a
  git checkout of the repo.
- All .sh files in this zip are LF + executable. If an old zip gave you
  "env: 'bash\r': No such file or directory" or "set: pipefail", that
  packaging bug is fixed here (was: CRLF line endings).
- Black world / black models but UI and mirrors fine? Wine's bundled
  d3dcompiler_47.dll is a small stub that fails the layer's shaders.
  setup.sh installs Microsoft's real one (or: winetricks -q d3dcompiler_47).
  run.sh warns at startup if the native DLL is missing.
- Choose a Proton: copy linux/config.example.env to
  ~/.config/larp/linux.env and set PROTONPATH=/path/to/GE-Proton11-16
  (GE-Proton 11-16 or Proton Experimental are known good).
- FPS/settings: press F10 in game for the settings menu (upscaler,
  frame generation, texture detail). series-s vs series-x is chosen by
  the run.sh --console flag above.
- AMD/RADV faces: v1.1.2 ships the wide-heap facial shaders; make sure
  you used the UPDATE/FULL zip from THIS release so bin/shader-replace
  (incl. heap-2097152) is current. A patched Mesa with
  RADV_VICTORY_CU_MODE=1 is a known community workaround if a jaw still
  hangs on RADV.
- Launching bin/larp.exe directly (not via run.sh)? You must set
  WINEDLLOVERRIDES="dxgi=n,b" yourself or it can die on the first frame.
- Crashes: attach logs/play.log (in this folder after a run) to a
  GitHub issue, with GPU, Proton version and Mesa/driver version.

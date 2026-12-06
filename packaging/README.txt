larp @VERSION@ - Community Enhanced Fork (GPL-3.0-or-later)
=========================================================

COMPLETE PACKAGE - everything needed is in this folder.
No separate base/CNF package download is required.

This package contains NO game files. You need your own copy of the game
(the folder containing game_scarlett_master.exe).

HOW TO RUN (Windows)
--------------------
1. Extract this ZIP anywhere. You get a "Larp" folder.
2. Run  configure.cmd  once and point it at your game folder
   (the one with game_scarlett_master.exe). It writes game-dir.txt.
3. Run  series-x.cmd  (Xbox Series X) or  series-s.cmd  (Series S,
   recommended for 6-12 GB VRAM cards).
4. First launch compiles shaders - loads are slow the first time.
   cache\ is created here automatically.

CONTROLS
--------
- F9  performance panel,  F10  settings menu,  F7  first-person view
- Keyboard + mouse work out of the box (Raw Input). Custom keys:
  copy controls.example.ini to controls.ini and edit it.
- Optional direct 1:1 mouse camera: set LARP_MOUSE_CAMERA=direct
  (see docs/environment-variables.md in the source repo).
- World map supports mouse: click = waypoint, drag = pan, wheel = zoom.

WHATS NEW IN @VERSION@
-------------------
https://github.com/gamingwithhomie/larp/releases/tag/@VERSION@

UPDATING FROM AN OLDER PACKAGE
------------------------------
Extract into a NEW folder, then copy over: data\  cache\  game-dir.txt
(and controls.ini / options.ini values you changed).

SUPPORT
-------
GitHub:   https://github.com/gamingwithhomie/larp
Codeberg: https://codeberg.org/gamingwithhomie/larp  (mirror, same files)
Fluxer:   https://fluxer.gg/AIsq2bg7
Bug report: run  bin\larp.exe zip-logs  and attach the ZIP from logs\.

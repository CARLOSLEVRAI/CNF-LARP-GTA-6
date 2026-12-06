#!/usr/bin/env python3
"""Steam Controller touchpads for larp under Wine / Proton.

Under Proton, winebus hands the Steam Controller (2026) on to Windows as an
XInput pad and keeps the interfaces that carry its touchpads, so SDL3.dll in
larp never sees them. This helper reads them on the Linux side with the
system's SDL3 (libSDL3.so.0) and sends them to larp over UDP on 127.0.0.1
(larp's `gameinput::touchbridge`; the right touchpad turns the camera, the
left one pressed is the d-pad).

It waits for larp's hello (larp says it every second while it runs), opens
the pads then, sends their touchpads whenever they change, and lets the pads
go IDLE seconds after the last hello: the touchpads go back to the desktop's
mouse mode. Only Valve's pads are opened; the others are left to Wine and
only keep their place among larp's slots. linux/run.sh starts it for the
game (LARP_TOUCHPADS=0: not); with another launcher, start it before the
game, or keep it running (it waits idle).

Usage:
  python3 linux/touchpads.py            serve larp (Ctrl+C stops)
  python3 linux/touchpads.py --show     print the pads' touchpads, no larp
Options:
  --port N      UDP port (LARP_TOUCHPADS_PORT, default 27420)
  --verbose     say what larp and the pads do
Environment:
  LARP_SDL3_LIB   the SDL3 library to load (default: libSDL3.so.0)
"""

import argparse
import ctypes
import ctypes.util
import os
import select
import socket
import struct
import sys
import time

DEFAULT_PORT = 27420
HELLO = b"LTPH"
MAGIC = b"LTP1"
# How often the pads are read while larp listens and a pad has two touchpads
# (SDL's Steam Controller reports every ~4 ms); without one, how often SDL is
# asked whether one came.
TICK = 0.004
SLOW_TICK = 0.25
# Unchanged touchpads are sent again this often, so larp knows we are here.
RESEND = 0.25
# The pads are let go this long after larp's last hello.
IDLE = 3.0
# larp's host slots.
PADS = 4

SDL_INIT_GAMEPAD = 0x2000
VALVE = 0x28DE
# The Steam Controller's joystick buttons for a press of its left and right
# touchpads (SDL 3.4's SDL_hidapi_steam_triton.c), which its gamepad mapping
# leaves out.
TRITON_LEFT_PRESS = 16
TRITON_RIGHT_PRESS = 15


def log(*args):
    print(time.strftime("%H:%M:%S"), *args, file=sys.stderr, flush=True)


def load_sdl():
    name = os.environ.get("LARP_SDL3_LIB") or ctypes.util.find_library("SDL3") or "libSDL3.so.0"
    lib = ctypes.CDLL(name)
    c = ctypes
    pad = c.c_void_p
    for fn, res, args in [
        ("SDL_GetVersion", c.c_int, []),
        ("SDL_SetHint", c.c_bool, [c.c_char_p, c.c_char_p]),
        ("SDL_Init", c.c_bool, [c.c_uint32]),
        ("SDL_Quit", None, []),
        ("SDL_GetError", c.c_char_p, []),
        ("SDL_free", None, [c.c_void_p]),
        ("SDL_SetJoystickEventsEnabled", None, [c.c_bool]),
        ("SDL_SetGamepadEventsEnabled", None, [c.c_bool]),
        ("SDL_UpdateGamepads", None, []),
        ("SDL_GetGamepads", c.POINTER(c.c_uint32), [c.POINTER(c.c_int)]),
        ("SDL_GetGamepadVendorForID", c.c_uint16, [c.c_uint32]),
        ("SDL_GetGamepadNameForID", c.c_char_p, [c.c_uint32]),
        ("SDL_OpenGamepad", pad, [c.c_uint32]),
        ("SDL_CloseGamepad", None, [pad]),
        ("SDL_GamepadConnected", c.c_bool, [pad]),
        ("SDL_GetGamepadName", c.c_char_p, [pad]),
        ("SDL_GetGamepadVendor", c.c_uint16, [pad]),
        ("SDL_GetNumGamepadTouchpads", c.c_int, [pad]),
        ("SDL_GetGamepadTouchpadFinger", c.c_bool,
         [pad, c.c_int, c.c_int, c.POINTER(c.c_bool), c.POINTER(c.c_float),
          c.POINTER(c.c_float), c.POINTER(c.c_float)]),
        ("SDL_GetGamepadJoystick", c.c_void_p, [pad]),
        ("SDL_GetNumJoystickButtons", c.c_int, [c.c_void_p]),
        ("SDL_GetJoystickButton", c.c_bool, [c.c_void_p, c.c_int]),
    ]:
        f = getattr(lib, fn)
        f.restype = res
        f.argtypes = args
    return lib


class Pad:
    """A pad SDL opened: its touchpads, and how their presses read."""

    def __init__(self, sdl, id_, gamepad):
        self.sdl, self.id, self.gamepad = sdl, id_, gamepad
        self.name = (sdl.SDL_GetGamepadName(gamepad) or b"?").decode(errors="replace")
        self.touchpads = max(0, sdl.SDL_GetNumGamepadTouchpads(gamepad))
        self.joystick = sdl.SDL_GetGamepadJoystick(gamepad)
        self.presses = (
            self.touchpads == 2
            and self.joystick
            and sdl.SDL_GetGamepadVendor(gamepad) == VALVE
            and sdl.SDL_GetNumJoystickButtons(self.joystick) > max(TRITON_LEFT_PRESS, TRITON_RIGHT_PRESS)
        )

    def finger(self, touchpad):
        down, x, y, pressure = ctypes.c_bool(), ctypes.c_float(0.5), ctypes.c_float(0.5), ctypes.c_float()
        if touchpad < self.touchpads:
            self.sdl.SDL_GetGamepadTouchpadFinger(
                self.gamepad, touchpad, 0, ctypes.byref(down), ctypes.byref(x), ctypes.byref(y), ctypes.byref(pressure))
        return bool(down.value), min(max(x.value, 0.0), 1.0), min(max(y.value, 0.0), 1.0)

    def pressed(self):
        if not self.presses:
            return 0
        left = self.sdl.SDL_GetJoystickButton(self.joystick, TRITON_LEFT_PRESS)
        right = self.sdl.SDL_GetJoystickButton(self.joystick, TRITON_RIGHT_PRESS)
        return int(bool(left)) | int(bool(right)) << 1

    def record(self):
        """The pad as larp reads it: touchpads, presses, two touchpads."""
        out = struct.pack("<BB", min(self.touchpads, 255), self.pressed())
        for touchpad in (0, 1):
            down, x, y = self.finger(touchpad)
            out += struct.pack("<Bff", down, x, y)
        return out


class Other:
    """A pad that is not Valve's: left closed (Wine has it, and opening it
    here could change its lights or modes), it only keeps its place among
    larp's slots."""

    touchpads = 0
    gamepad = None

    def __init__(self, sdl, id_):
        self.id = id_
        self.name = (sdl.SDL_GetGamepadNameForID(id_) or b"?").decode(errors="replace")

    def finger(self, touchpad):
        return False, 0.5, 0.5

    def pressed(self):
        return 0

    def record(self):
        return struct.pack("<BB", 0, 0) + struct.pack("<Bff", 0, 0.5, 0.5) * 2


class Pads:
    """SDL's gamepads while open, in the order SDL lists them (Valve's
    opened, others only listed)."""

    def __init__(self, verbose):
        self.sdl = load_sdl()
        self.verbose = verbose
        self.open = False
        self.pads = []
        self.failed_at = None

    def start(self):
        if self.open:
            return True
        if self.failed_at is not None and time.monotonic() - self.failed_at < 5:
            return False
        sdl = self.sdl
        sdl.SDL_SetHint(b"SDL_NO_SIGNAL_HANDLERS", b"1")
        sdl.SDL_SetHint(b"SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS", b"1")
        if not sdl.SDL_Init(SDL_INIT_GAMEPAD):
            log("SDL's gamepads did not start:", (sdl.SDL_GetError() or b"").decode(errors="replace"))
            sdl.SDL_Quit()
            self.failed_at = time.monotonic()
            return False
        # Nothing reads SDL's events: the state is read from the pads.
        sdl.SDL_SetJoystickEventsEnabled(False)
        sdl.SDL_SetGamepadEventsEnabled(False)
        self.open = True
        self.failed_at = None
        v = sdl.SDL_GetVersion()
        if self.verbose:
            log(f"SDL {v // 1000000}.{v // 1000 % 1000}.{v % 1000} started")
        return True

    def stop(self):
        if not self.open:
            return
        for pad in self.pads:
            if pad.gamepad:
                self.sdl.SDL_CloseGamepad(pad.gamepad)
        self.pads = []
        self.sdl.SDL_Quit()
        self.open = False
        if self.verbose:
            log("pads let go")

    def listed(self):
        count = ctypes.c_int()
        ids = self.sdl.SDL_GetGamepads(ctypes.byref(count))
        if not ids:
            return None
        out = [ids[i] for i in range(count.value)]
        self.sdl.SDL_free(ids)
        return out

    def update(self):
        """Reads SDL; closes the pads that went, opens those that came."""
        sdl = self.sdl
        sdl.SDL_UpdateGamepads()
        listed = self.listed()
        if listed is None:
            return
        gone = [p for p in self.pads if p.id not in listed or (p.gamepad and not sdl.SDL_GamepadConnected(p.gamepad))]
        for pad in gone:
            if pad.gamepad:
                log(f"pad gone: {pad.name}")
                sdl.SDL_CloseGamepad(pad.gamepad)
            self.pads.remove(pad)
        for id_ in listed:
            if any(p.id == id_ for p in self.pads):
                continue
            if sdl.SDL_GetGamepadVendorForID(id_) != VALVE:
                other = Other(sdl, id_)
                if self.verbose:
                    log(f"pad: {other.name}, not Valve's: left to Wine")
                self.pads.append(other)
                continue
            gamepad = sdl.SDL_OpenGamepad(id_)
            if not gamepad:
                continue
            pad = Pad(sdl, id_, gamepad)
            log(f"pad: {pad.name}, {pad.touchpads} touchpad(s)" + (", presses read" if pad.presses else ""))
            self.pads.append(pad)
        self.pads.sort(key=lambda p: listed.index(p.id))

    def touching(self):
        """Whether a pad has two touchpads (worth reading every tick)."""
        return any(p.touchpads == 2 for p in self.pads)

    def packet(self):
        pads = self.pads[:PADS]
        return MAGIC + struct.pack("<B", len(pads)) + b"".join(p.record() for p in pads)


def serve(port, verbose):
    pads = Pads(verbose)
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.bind(("127.0.0.1", port))
    log(f"waiting for larp on 127.0.0.1:{port}")
    larp = None
    heard = 0.0
    sent, sent_at = None, 0.0
    try:
        while True:
            wait = (TICK if pads.touching() else SLOW_TICK) if pads.open else None
            ready, _, _ = select.select([sock], [], [], wait)
            now = time.monotonic()
            if ready:
                while True:
                    try:
                        data, addr = sock.recvfrom(64, socket.MSG_DONTWAIT)
                    except BlockingIOError:
                        break
                    if data == HELLO:
                        # A new larp, or pads just opened: send at once.
                        if larp != addr:
                            log(f"larp is here ({addr[0]}:{addr[1]})")
                            sent = None
                        if not pads.open and pads.start():
                            sent = None
                        larp, heard = addr, now
            if not pads.open:
                continue
            if now - heard > IDLE:
                log("larp is gone")
                pads.stop()
                larp = None
                continue
            pads.update()
            packet = pads.packet()
            if packet != sent or now - sent_at >= RESEND:
                sock.sendto(packet, larp)
                sent, sent_at = packet, now
    except KeyboardInterrupt:
        pass
    finally:
        pads.stop()


def show():
    """Prints the pads' touchpads as they change, until Ctrl+C."""
    pads = Pads(True)
    if not pads.start():
        sys.exit(1)
    last = None
    try:
        while True:
            pads.update()
            lines = []
            for i, pad in enumerate(pads.pads):
                presses = pad.pressed()
                for t in range(min(pad.touchpads, 2)):
                    down, x, y = pad.finger(t)
                    side = ("left", "right")[t] if pad.touchpads == 2 else "touchpad"
                    press = " pressed" if presses >> t & 1 else ""
                    if down or press:
                        lines.append(f"pad {i} {side}: x={x:.2f} y={y:.2f}{press}")
            text = "; ".join(lines) or "(no finger)"
            if text != last:
                log(text)
                last = text
            time.sleep(0.05)
    except KeyboardInterrupt:
        pass
    finally:
        pads.stop()


def main():
    parser = argparse.ArgumentParser(
        description="Steam Controller touchpads for larp under Wine / Proton (see the file's head).")
    parser.add_argument("--port", type=int, default=int(os.environ.get("LARP_TOUCHPADS_PORT") or DEFAULT_PORT))
    parser.add_argument("--show", action="store_true", help="print the pads' touchpads, no larp")
    parser.add_argument("--verbose", action="store_true")
    args = parser.parse_args()
    try:
        if args.show:
            show()
        else:
            serve(args.port, args.verbose)
    except OSError as e:
        # No SDL3 library, or the port is taken (another helper runs).
        log(f"touchpads: {e} (SDL3 is the system's libSDL3.so.0, or LARP_SDL3_LIB; the port LARP_TOUCHPADS_PORT)")
        sys.exit(1)


if __name__ == "__main__":
    main()

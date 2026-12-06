#!/usr/bin/env python3
"""Build the release zips of one larp version.

For every build (windows, linux-proton) it writes two zips into --out:

  larp-vX.Y.Z-<build>-UPDATE.zip  goes over an existing Larp folder: bin/larp.exe,
                                  bin/shader-replace and the launch scripts.
  larp-vX.Y.Z-<build>-FULL.zip    the complete Larp folder: the UPDATE files plus
                                  options.ini and the third-party runtime of --base
                                  (bin/D3D12, bin/dlss, bin/fsr, the MSVC runtime).

Everything but larp.exe, the compiled shaders and --base comes from this
repository: packaging/, docs/ and linux/. The third-party runtime is not in the
repository; --base is a Larp folder that has it, normally the previous release's
FULL zip extracted. Without --base only the UPDATE zips are written.

The Linux zips carry the same larp.exe (it runs under Proton) plus linux/, whose
scripts are written with LF line endings and the executable bit.

Only the standard library is used, so it runs the same on the release workflow's
Windows runner and on a maintainer's machine:

  python tools/release/package.py --version 1.2.0 --exe target/release/larp.exe \\
      --shaders target/shader-replace --base ../Larp-previous/Larp --out dist
"""

from __future__ import annotations

import argparse
import hashlib
import re
import subprocess
import sys
import time
import zipfile
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]

# name -> (label in BUILD.txt, has linux/)
BUILDS = {
    "windows": ("Windows", False),
    "linux-proton": ("Linux / Proton", True),
}

# The third-party runtime taken from --base, relative to the Larp folder.
BASE_DIRS = ("bin/D3D12", "bin/dlss", "bin/fsr")
BASE_FILES = ("bin/msvcp140.dll", "bin/vcruntime140.dll", "bin/vcruntime140_1.dll")

# Extensions of the replacement shaders larp.exe reads from bin/shader-replace.
SHADER_SUFFIXES = (".dxil", ".interface", ".views")

LF_SUFFIXES = (".sh", ".env")
EXECUTABLE_SUFFIXES = (".sh",)


def fail(message: str) -> "NoReturn":
    sys.exit(f"package.py: {message}")


def text(path: Path, version: str) -> bytes:
    """A packaging text file with @VERSION@ filled in."""
    return path.read_bytes().replace(b"@VERSION@", f"v{version}".encode())


def files_under(folder: Path) -> list[Path]:
    return sorted(p for p in folder.rglob("*") if p.is_file())


def common_entries(version: str, exe: Path, shaders: Path, build_txt: bytes) -> dict[str, bytes]:
    """What every zip holds under Larp/, as archive name -> bytes."""
    pkg = REPO / "packaging"
    entries: dict[str, bytes] = {}
    for path in files_under(pkg / "Larp"):
        if path.name == "options.ini":
            continue  # the user's settings: only a FULL zip may write it
        entries["Larp/" + path.relative_to(pkg / "Larp").as_posix()] = path.read_bytes()
    entries["Larp/README.txt"] = text(pkg / "README.txt", version)
    entries["Larp/controls.example.ini"] = (REPO / "docs" / "controls.example.ini").read_bytes()
    entries["Larp/BUILD.txt"] = build_txt
    entries["Larp/bin/larp.exe"] = exe.read_bytes()
    found = [p for p in files_under(shaders) if p.suffix in SHADER_SUFFIXES]
    if not any(p.suffix == ".dxil" for p in found):
        fail(f"no compiled replacement shaders (*.dxil) in {shaders}; build larp first")
    for path in found:
        entries["Larp/bin/shader-replace/" + path.relative_to(shaders).as_posix()] = path.read_bytes()
    return entries


def build_entries(build: str, version: str) -> dict[str, bytes]:
    """What only this build holds under Larp/."""
    pkg = REPO / "packaging"
    entries: dict[str, bytes] = {}
    if BUILDS[build][1]:
        linux = REPO / "linux"
        if not linux.is_dir():
            fail("this checkout has no linux/ folder, so the linux-proton build cannot be packaged")
        entries["Larp/README-LINUX.txt"] = text(pkg / "README-LINUX.txt", version)
        entries["Larp/docs/linux.md"] = (REPO / "docs" / "linux.md").read_bytes()
        for path in files_under(linux):
            entries["Larp/linux/" + path.relative_to(linux).as_posix()] = path.read_bytes()
    else:
        name = "2b-Optional-Defender-Exclusion-RunAsAdmin.bat"
        entries["Larp/" + name] = (REPO / "docs" / "launchers" / name).read_bytes()
    return entries


def base_entries(base: Path) -> dict[str, bytes]:
    """The third-party runtime of a Larp folder."""
    entries: dict[str, bytes] = {}
    for folder in BASE_DIRS:
        found = files_under(base / folder)
        if not found:
            fail(f"--base has no {folder}/ (expected a Larp folder of a FULL zip): {base}")
        for path in found:
            entries["Larp/" + path.relative_to(base).as_posix()] = path.read_bytes()
    for name in BASE_FILES:
        path = base / name
        if not path.is_file():
            fail(f"--base has no {name}: {base}")
        entries["Larp/" + name] = path.read_bytes()
    return entries


def write_zip(path: Path, entries: dict[str, bytes], stamp: tuple[int, ...]) -> None:
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        for name in sorted(entries):
            data = entries[name]
            suffix = Path(name).suffix
            if suffix in LF_SUFFIXES:
                data = data.replace(b"\r\n", b"\n")
            info = zipfile.ZipInfo(name, date_time=stamp)
            info.compress_type = zipfile.ZIP_DEFLATED
            info.create_system = 3  # Unix: the mode below is honoured by unzip on Linux
            mode = 0o755 if suffix in EXECUTABLE_SUFFIXES else 0o644
            info.external_attr = (0o100000 | mode) << 16
            z.writestr(info, data, compresslevel=9)


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--version", required=True,
                    help="MAJOR.MINOR.PATCH, with or without the leading v; a test version adds a suffix (1.2.0-test1)")
    ap.add_argument("--exe", required=True, type=Path, help="the built larp.exe")
    ap.add_argument("--shaders", required=True, type=Path, help="target/shader-replace of the same build")
    ap.add_argument("--base", type=Path, help="a Larp folder with the third-party runtime (for the FULL zips)")
    ap.add_argument("--out", required=True, type=Path, help="folder the zips are written to")
    ap.add_argument("--commit", help="commit the exe was built from (default: git rev-parse HEAD)")
    ap.add_argument("--builds", default=",".join(BUILDS), help="comma-separated builds (default: all)")
    args = ap.parse_args()

    m = re.fullmatch(r"v?(\d+\.\d+\.\d+(?:-[0-9A-Za-z][0-9A-Za-z.]*)?)", args.version)
    if not m:
        fail(f"version '{args.version}' is not MAJOR.MINOR.PATCH or MAJOR.MINOR.PATCH-suffix")
    version = m.group(1)
    builds = [b for b in args.builds.split(",") if b]
    for b in builds:
        if b not in BUILDS:
            fail(f"unknown build '{b}'; known builds: {', '.join(BUILDS)}")
    if not args.exe.is_file():
        fail(f"no larp.exe at {args.exe}")
    if not args.shaders.is_dir():
        fail(f"no shader folder at {args.shaders}")
    if args.base and not args.base.is_dir():
        fail(f"no folder at --base {args.base}")
    commit = args.commit or subprocess.run(
        ["git", "-C", str(REPO), "rev-parse", "HEAD"], capture_output=True, text=True, check=True
    ).stdout.strip()

    exe_sha = hashlib.sha256(args.exe.read_bytes()).hexdigest().upper()
    stamp = time.gmtime()[:6]
    args.out.mkdir(parents=True, exist_ok=True)
    base = base_entries(args.base) if args.base else None
    if base is None:
        print("package.py: no --base, so only the UPDATE zips are written", file=sys.stderr)
    pkg = REPO / "packaging"

    for build in builds:
        label = BUILDS[build][0]
        build_txt = f"larp v{version} [{label}] - {commit[:7]} - bin\\larp.exe SHA-256 {exe_sha}\n".encode()
        larp = common_entries(version, args.exe, args.shaders, build_txt)
        larp.update(build_entries(build, version))

        update = dict(larp)
        update["INSTALL-UPDATE.txt"] = text(pkg / "INSTALL-UPDATE.txt", version)
        targets = [(f"larp-v{version}-{build}-UPDATE.zip", update)]
        if base is not None:
            full = dict(larp)
            full["Larp/options.ini"] = (pkg / "Larp" / "options.ini").read_bytes()
            full.update(base)
            targets.append((f"larp-v{version}-{build}-FULL.zip", full))
        for name, entries in targets:
            path = args.out / name
            write_zip(path, entries, stamp)
            print(f"{name}: {len(entries)} files, {path.stat().st_size:,} bytes")


if __name__ == "__main__":
    main()

#!/usr/bin/env python3
"""Build, validate, and run the layer from a checkout."""

import argparse
import csv
import json
import math
import os
from pathlib import Path
import platform
import shutil
import statistics
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
PORTABLE = ("core", "formats", "game", "pe", "pipeline", "shader", "tracy")
SHADER_OPTIONS = ("LARP_LOOP_REPORT", "LARP_MESH_EDGE_FLAGS", "LARP_SHADER_LOOP_LIMIT", "LARP_SHADER_OPT")


def command(args, *, capture=False, cwd=ROOT, **kwargs):
    print("+", subprocess.list2cmdline([str(arg) for arg in args]), file=sys.stderr)
    return subprocess.run(
        args, cwd=cwd, check=True, capture_output=capture, text=True, **kwargs
    ).stdout


def json_file(path, value):
    # Keep reports from previous runs unless the caller explicitly removes one.
    with path.open("x", encoding="utf-8", newline="\n") as stream:
        json.dump(value, stream, indent=2)
        stream.write("\n")


def external_path(path):
    path = path.resolve()
    if any((parent / ".larp-root").is_file() for parent in (path, *path.parents)):
        raise ValueError("runtime inputs and outputs must be outside the source tree")
    return path


def check(args):
    if args.suite == "tooling":
        command([sys.executable, "-B", "-m", "unittest", "discover", "-s", "scripts"])
    elif args.suite == "portable":
        command(["cargo", "test", "--locked", *[
            flag for name in PORTABLE for flag in ("-p", f"larp-{name}")
        ]])
    elif args.suite == "windows":
        require_windows()
        command(["cargo", "test", "--locked", "--workspace"])
    else:
        if args.suite == "gpu":
            require_windows()
            flags = ["--features", "host"]
            test = "shader_page_boundaries_dispatch"
        else:
            if not shutil.which("dxc"):
                raise ValueError("put dxc on PATH to run the DXIL checks")
            flags = []
            test = "same_page_x4_dxil"
        command([
            "cargo", "test", "--locked", "-p", "larp-shader", *flags,
            "--test", "page_boundaries", test, "--", "--ignored", "--nocapture",
        ])


def require_windows():
    if sys.platform != "win32":
        raise ValueError("this workflow requires native Windows; see docs/agent-workflows.md")


def doctor(_args):
    print(f"{platform.platform()} / Python {platform.python_version()}")
    for tool in ("cargo", "rustc", "cargo-xwin", "clang-cl", "lld-link", "dxc", "wine"):
        print(f"{tool:12} {shutil.which(tool) or 'not found'}")


def build(args):
    cargo = ["cargo"]
    target = []
    if args.xwin:
        if not shutil.which("cargo-xwin"):
            raise ValueError("put cargo-xwin on PATH for --xwin")
        cargo.append("xwin")
        target = ["--target", "x86_64-pc-windows-msvc"]
    else:
        require_windows()
    flags = ["--features", "diagnostics"] if args.profile == "diag" else []
    command([*cargo, "build", "--locked", "-p", "larp", "--profile", args.profile, *target, *flags])


def benchmark(args):
    if args.output.exists():
        raise ValueError(f"report already exists: {args.output}")
    if not args.output.parent.is_dir():
        raise ValueError(f"report directory does not exist: {args.output.parent}")
    result = command([
        "cargo", "run", "--locked", "--quiet", "--release",
        "-p", "larp-shader", "--example", "translate_bench",
    ], capture=True)
    report = json.loads(result)
    report["environment"] = {
        "host": platform.platform(),
        "processor": platform.processor(),
        "rustc": command(["rustc", "--version", "--verbose"], capture=True).strip(),
        "revision": command(["git", "rev-parse", "HEAD"], capture=True).strip(),
        "dirty": bool(command(["git", "status", "--porcelain"], capture=True).strip()),
        "shader_options": {key: os.environ[key] for key in SHADER_OPTIONS if key in os.environ},
    }
    json_file(args.output, report)
    for case in report["cases"]:
        print(f"{case['name']:24} {case['median_ns'] / 1000:9.2f} us median   "
              f"{case['p95_ns'] / 1000:9.2f} us p95   {case['output_bytes']} bytes")
    print(args.output)


def compare_bench(args):
    with args.baseline.open(encoding="utf-8") as stream:
        baseline = json.load(stream)
    with args.candidate.open(encoding="utf-8") as stream:
        candidate = json.load(stream)
    for key in ("schema", "workload", "samples_per_case", "iterations_per_sample", "warmup_batches"):
        if baseline[key] != candidate[key]:
            raise ValueError(f"reports use different {key}")
    previous = {case["name"]: case for case in baseline["cases"]}
    current = {case["name"]: case for case in candidate["cases"]}
    if not previous or {name: case["input_blake3"] for name, case in previous.items()} != {
        name: case["input_blake3"] for name, case in current.items()
    }:
        raise ValueError("reports use different shader inputs")

    for key in ("host", "processor", "rustc", "shader_options"):
        if baseline["environment"][key] != candidate["environment"][key]:
            raise ValueError(f"reports use different {key}")
    print("case                     median change    p95 change  size change  DXIL")
    for name, old in previous.items():
        new = current[name]
        median = 100 * (new["median_ns"] / old["median_ns"] - 1)
        p95 = 100 * (new["p95_ns"] / old["p95_ns"] - 1)
        size = new["output_bytes"] - old["output_bytes"]
        dxil = "same" if old["output_blake3"] == new["output_blake3"] else "changed"
        print(f"{name:24} {median:+12.1f}% {p95:+12.1f}% {size:+10} B  {dxil}")


def windows_path(path, runner):
    # A Wine runner uses the standard Z: mapping for host absolute paths.
    return "Z:" + str(path).replace("/", "\\") if runner and sys.platform != "win32" else str(path)


def runtime(args):
    binary = args.binary.resolve(strict=True)
    runner = args.runner or []
    if not runner:
        require_windows()
    launch = [*runner, str(binary)]
    if args.action == "smoke":
        command([*launch, "--help"])
        if args.title:
            title = windows_path(external_path(args.title).resolve(strict=True), runner)
            command([*launch, "inspect", title, "--imports"])
        return

    title = external_path(args.title).resolve(strict=True)
    if not title.is_file():
        raise ValueError("title must be an executable file")
    state = external_path(args.state)
    state.mkdir(parents=True, exist_ok=True)
    env = os.environ.copy()
    env["LARP_CACHE_DIR"] = windows_path(state / "cache", runner)
    env["LARP_DATA_DIR"] = windows_path(state / "data", runner)
    replacements = ROOT / "target" / "shader-replace"
    if binary.is_relative_to(ROOT / "target") and replacements.is_dir():
        env.setdefault("LARP_SHADER_REPLACE", windows_path(replacements, runner))
    if args.capture_dir:
        capture = external_path(args.capture_dir)
        capture.mkdir(parents=True, exist_ok=False)
        env["LARP_CAPTURE"] = windows_path(capture, runner)
    command([
        *launch, "run", windows_path(title, runner), "--console", args.console, "--execute",
    ], cwd=state, env=env)


def summarize(args):
    if not math.isfinite(args.start) or args.start < 0:
        raise ValueError("--start must be finite and nonnegative")
    if args.duration is not None and (not math.isfinite(args.duration) or args.duration <= 0):
        raise ValueError("--duration must be finite and positive")
    end = args.start + args.duration if args.duration is not None else math.inf
    source = external_path(args.capture)
    output = external_path(args.output)
    with source.open(encoding="utf-8-sig", newline="") as stream:
        for columns in csv.reader(stream):
            if {"elapsed", "frametime"} <= set(columns):
                reader = csv.DictReader(stream, fieldnames=columns)
                break
        else:
            raise ValueError("MangoHud CSV needs elapsed and frametime columns")
        times = []
        last_elapsed = -1
        for row in reader:
            elapsed = int(row["elapsed"])
            ms = float(row["frametime"])
            if elapsed <= last_elapsed or not math.isfinite(ms) or ms <= 0:
                raise ValueError("invalid or unordered frame sample")
            last_elapsed = elapsed
            if args.start <= elapsed / 1e9 < end:
                times.append(ms)

    if not times or (args.duration is not None and last_elapsed / 1e9 < end):
        raise ValueError("capture does not cover the requested measurement window")
    times.sort()
    count = len(times)
    tail = times[-math.ceil(count * 0.01):]
    result = {
        "schema": 1,
        "frames": count,
        "start_s": args.start,
        "requested_duration_s": args.duration,
        "summed_frame_time_s": sum(times) / 1000,
        "average_fps": 1000 / statistics.mean(times),
        "one_percent_low_fps": 1000 / statistics.mean(tail),
        "median_ms": statistics.median(times),
        "p95_ms": times[math.ceil(count * 0.95) - 1],
        "p99_ms": times[math.ceil(count * 0.99) - 1],
        "max_ms": times[-1],
    }
    json_file(output, result)
    print(f"{count} frames, {result['average_fps']:.2f} FPS average, "
          f"{result['one_percent_low_fps']:.2f} FPS 1% low, {result['p99_ms']:.2f} ms p99")


def parser():
    top = argparse.ArgumentParser(description=__doc__)
    sub = top.add_subparsers(dest="action", required=True)

    sub.add_parser("doctor", help="list available build and test tools").set_defaults(handler=doctor)

    checks = sub.add_parser("check", help="run one explicit test suite")
    checks.add_argument("suite", nargs="?", choices=("portable", "windows", "gpu", "dxil", "tooling"),
                        default="portable")
    checks.set_defaults(handler=check)

    build_cmd = sub.add_parser("build", help="build the Windows launcher")
    build_cmd.add_argument("--profile", choices=("release", "diag"), default="release")
    build_cmd.add_argument("--xwin", action="store_true", help="cross-build with cargo-xwin")
    build_cmd.set_defaults(handler=build)

    bench = sub.add_parser("bench", help="measure source-generated shader translation")
    bench.add_argument("output", type=Path)
    bench.set_defaults(handler=benchmark)

    compare = sub.add_parser("compare-bench", help="compare like-for-like timing reports")
    compare.add_argument("baseline", type=Path)
    compare.add_argument("candidate", type=Path)
    compare.set_defaults(handler=compare_bench)

    timing = sub.add_parser("frame-times", help="summarize a per-frame MangoHud CSV")
    timing.add_argument("capture", type=Path)
    timing.add_argument("output", type=Path)
    timing.add_argument("--start", type=float, default=0)
    timing.add_argument("--duration", type=float)
    timing.set_defaults(handler=summarize)

    for name in ("smoke", "run"):
        launches = sub.add_parser(name, help=("check the CLI and optionally inspect a PE"
                                              if name == "smoke" else "launch an explicit local title"))
        launches.add_argument("--binary", type=Path, required=True)
        launches.add_argument("--runner", action="append",
                              help="Wine command or argument (repeat for multiple arguments)")
        launches.add_argument("--title", type=Path, required=name == "run")
        if name == "run":
            launches.add_argument("--state", type=Path, required=True)
            launches.add_argument("--capture-dir", type=Path)
            launches.add_argument("--console", choices=("series-s", "series-x"), default="series-x")
        launches.set_defaults(handler=runtime)
    return top


if __name__ == "__main__":
    options = parser().parse_args()
    try:
        options.handler(options)
    except subprocess.CalledProcessError as error:
        if error.stderr:
            print(error.stderr, end="", file=sys.stderr)
        sys.exit(error.returncode if error.returncode > 0 else 128 - error.returncode)
    except (KeyError, OSError, ValueError) as error:
        sys.exit(f"error: {error}")

"""Replay Gone Fishing from a frozen save and chart, then score complete driving windows."""
import argparse
from datetime import datetime, timezone
import hashlib
import json
import math
import os
from pathlib import Path
import re
import shutil
import statistics
import subprocess

ANSI = re.compile(r"\x1b\[[0-9;]*m")
XY = r"\[(-?[\d.]+), (-?[\d.]+)\]"
FIRST_PICKUP = (-2118, -4700)
ROUTE_STOP = (-3114, -5272)
START = (-1766, -4374)
# Camera-estimated boat positions can swing around a stationary hull.
BOAT_RECOVERY_DISTANCE = 18


def seed(base, destination):
    destination.mkdir(parents=True, exist_ok=False)
    shutil.copytree(base / "ultrawide-test-data", destination / "data")
    shutil.copytree(base.parent / "autopilot", destination / "chart")


def launch(base, baseline, run, budget, executable):
    run.mkdir(parents=True, exist_ok=False)
    for name in ("data", "chart"):
        shutil.copytree(baseline / name, run / name)
    config = json.loads((base / "ultrawide-launch.json").read_text())
    args = config["args"].copy()
    args[0] = str(executable.resolve(strict=True))
    args[args.index("--stream-budget") + 1] = str(budget)
    env = dict(config["env"], LARP_RESOLUTION="5120x2160", LARP_DISPLAY_MODE="fullscreen",
               LARP_UPSCALER_SCALE="performance", LARP_PRELOAD_THREADS="32", LARP_VSYNC="0",
               LARP_LOG="info", LARP_CARD_TIMES="1", LARP_STALL_S="1", LARP_AUTOPILOT="0",
               LARP_DATA_DIR=str(run / "data"), LARP_AUTOPILOT_DIR=str(run / "chart"))
    chart = hashlib.sha256()
    for path in sorted((run / "chart").rglob("*")):
        if path.is_file():
            chart.update(path.relative_to(run / "chart").as_posix().encode() + b"\0")
            chart.update(hashlib.sha256(path.read_bytes()).digest())
    with (run / "game.log").open("wb") as log:
        game = subprocess.Popen(args, cwd=base, env=os.environ | env, stdout=log, stderr=log,
                                creationflags=subprocess.CREATE_NO_WINDOW)
    (run / "run.json").write_text(json.dumps(dict(pid=game.pid, args=args, env=env,
        chart_sha256=chart.hexdigest(), exe_sha256=hashlib.sha256(executable.read_bytes()).hexdigest()), indent=2))
    print(game.pid)


def score(path, handoff, attempt=1):
    # The third pickup area is common to the archived runs. Its route-end
    # message alone cannot establish that the later dock handoff occurred.
    prompt = datetime.fromtimestamp(handoff.stat().st_mtime, timezone.utc) if handoff else None
    start = first_pickup = stop = previous = recovering_at = None
    intervals = []
    frame_medians = []
    recovery_periods = []
    attempts = failures = 0
    interventions = []
    left_start_area = False
    restarted = False
    current_attempt = 1
    saw_start = False
    for raw in path.open(encoding="utf-8", errors="replace"):
        line = ANSI.sub("", raw)
        stamp = re.match(r"(\S+Z) ", line)
        if not stamp:
            continue
        now = datetime.fromisoformat(stamp[1].replace("Z", "+00:00"))
        position = re.search("autopilot pos=" + XY, line)
        if position:
            pos = tuple(map(float, position.groups()))
            distance_from_start = math.dist(START, pos)
            if distance_from_start < 65:
                if left_start_area:
                    if current_attempt == attempt:
                        restarted = True
                        break
                    current_attempt += 1
                    left_start_area = False
                saw_start = True
            elif saw_start and distance_from_start > 200:
                left_start_area = True
        if current_attempt != attempt:
            continue
        if start and not stop and ("autopilot: off" in line or "world map is open" in line):
            interventions.append(now)
        if position:
            if start is None and distance_from_start < 65:
                start = now
            if recovering_at and math.dist(recovering_at[1], pos) >= BOAT_RECOVERY_DISTANCE:
                recovery_periods.append((recovering_at[0], now))
                recovering_at = None
        if start and not stop:
            arrival = re.search("route's end, stopping at=" + XY, line)
            if arrival:
                location = tuple(map(float, arrival.groups()))
                if first_pickup is None and math.dist(FIRST_PICKUP, location) <= 12:
                    first_pickup = now
                if math.dist(ROUTE_STOP, location) <= 12:
                    stop = now
        recovery = re.search("held still, backing off.*?at=" + XY, line)
        if recovery:
            attempts += 1
            recovering_at = recovering_at or (now, tuple(map(float, recovery.groups())))
        if "three recoveries without displacement; controls released" in line:
            failures += 1
            if recovering_at:
                recovery_periods.append((recovering_at[0], now))
                recovering_at = None
        timing = re.search(r"times between presents over [^;]+?longest ([\d.]+)", line)
        if timing:
            if previous is not None:
                intervals.append((previous, now, float(timing[1])))
                median = re.search(r"shortest [\d.]+ ms, median ([\d.]+)", line)
                if median:
                    frame_medians.append((previous, now, float(median[1])))
            previous = now
    if recovering_at and previous:
        recovery_periods.append((recovering_at[0], previous))
    if attempt < 1 or current_attempt < attempt:
        raise ValueError(f"Attempt {attempt} was not found")
    if prompt and not (start and previous and start <= prompt <= previous):
        raise ValueError("Screenshot time is outside the measured run")
    print("Start:", start, "Matched route stop:", stop, "Recovery attempts:", attempts, "Failed:", failures)
    if restarted:
        print(f"Checkpoint restarted; reporting attempt {attempt} only.")
    if interventions:
        print("Manual intervention before matched stop; exclude this run from budget comparisons.")
    print("Binoculars prompt evidence:", str(handoff.resolve(strict=True)) if handoff else "unverified")

    def report(name, frames):
        if frames:
            print(f"{name}: {len(frames)} windows, {sum(t>250 for t in frames)} over 250 ms, "
                  f"{sum(t>1000 for t in frames)} over 1 s, worst {max(frames):.1f} ms, "
                  f"median window maximum {statistics.median(frames):.1f} ms")

    def recovered(left, right):
        return any(left < end and right > begin for begin, end in recovery_periods)

    report("Before driving", [v for l, r, v in intervals if start is None or r <= start])
    if first_pickup:
        report("Start to first pickup area", [v for l, r, v in intervals if start <= l and r <= first_pickup])
    if start:
        label = "Matched route" if stop else "Partial route"
        route = [(l, r, v) for l, r, v in intervals if start <= l and (stop is None or r <= stop)]
        report(label, [v for l, r, v in route])
        report(label + " outside recovery", [v for l, r, v in route if not recovered(l, r)])
        typical = [v for l, r, v in frame_medians if start <= l and (stop is None or r <= stop)]
        if typical:
            print(f"{label} median of window frame-time medians: {statistics.median(typical):.1f} ms")
    if stop:
        report("After matched stop", [v for l, r, v in intervals if l >= stop])
    report("Recovery windows", [v for l, r, v in intervals if recovered(l, r)])
    if prompt:
        report("Start to verified loadout prompt", [v for l, r, v in intervals if start <= l and r <= prompt])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    subs = parser.add_subparsers(dest="action",required=True)
    prepare = subs.add_parser("seed")
    prepare.add_argument("base",type=Path)
    prepare.add_argument("destination",type=Path)
    replay = subs.add_parser("launch")
    for name in ("base","baseline","run","executable"):
        replay.add_argument(name,type=Path)
    replay.add_argument("budget",type=int)
    report = subs.add_parser("score")
    report.add_argument("log",type=Path)
    report.add_argument("--binoculars-screenshot",type=Path)
    report.add_argument("--attempt",type=int,default=1,help="Score a single checkpoint attempt (1-based)")
    args = parser.parse_args()
    if args.action == "seed":
        seed(args.base,args.destination)
    elif args.action == "launch":
        launch(args.base,args.baseline,args.run,args.budget,args.executable)
    else:
        score(args.log,args.binoculars_screenshot,args.attempt)

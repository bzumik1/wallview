import json
import math
import shlex
import subprocess
import sys

PANEL = sys.argv[1]
MODE = sys.argv[2] if len(sys.argv) > 2 else "scroll"
REPEAT = sys.argv[3] if len(sys.argv) > 3 else "4"
ARGS = sys.argv[4:]
EXTRA = " ".join(shlex.quote(a) for a in ARGS)
SETTLE = 0.15
MAX_AFTER_UP = 1.0
VBLANK = 1 / 60
GESTURES = {"tap": (2, 30, 1.5, 1), "hswipe": (2, 200, 1.2, 2), "arc": (4, 250, 1.2, 2), "scroll": (2, 250, 1.2, 2)}


def number(text, default):
    try:
        return int(text)
    except ValueError:
        return default


def touchplay_seconds():
    ms_index, default_ms, pause, strokes = GESTURES.get(MODE, GESTURES["scroll"])
    ms = number(ARGS[ms_index], default_ms) if len(ARGS) > ms_index else default_ms
    repeat = number(REPEAT, 0)
    return 3 + repeat * strokes * (ms / 1000 + pause)


RUN_SECONDS = touchplay_seconds() + 2
FLIPMON_SECONDS = math.ceil(RUN_SECONDS + 5)
REMOTE = (
    "rm -f /tmp/flip.log /tmp/touch.log; "
    f"FLIPMON_TIMES=1 /tmp/flipmon {FLIPMON_SECONDS} > /dev/null 2> /tmp/flip.log & FLIPMON=$!; sleep 0.5; "
    f"nice -n -10 /tmp/touchplay {shlex.quote(MODE)} {shlex.quote(REPEAT)} {EXTRA} 2> /tmp/touch.log; rc=$?; sleep 1.5; "
    "kill $FLIPMON 2> /dev/null || { [ $rc = 0 ] && rc=3; }; wait $FLIPMON 2> /dev/null; "
    "cat /tmp/touch.log; echo ===; cat /tmp/flip.log; exit $rc"
)
SSH = [
    "ssh", "-o", "StrictHostKeyChecking=no", "-o", "UserKnownHostsFile=/dev/null", "-o", "LogLevel=ERROR", "-o", "IPQoS=none",
    "-o", "BatchMode=yes", "-o", "ConnectTimeout=10", "-o", "ServerAliveInterval=5", "-o", "ServerAliveCountMax=3",
]
try:
    out = subprocess.run([*SSH, PANEL, REMOTE], capture_output=True, text=True, check=True, timeout=RUN_SECONDS + 60).stdout
except subprocess.CalledProcessError as e:
    if e.returncode == 3:
        sys.exit(f"touchtest: flipmon stopped before the end of the run\n{e.stdout.split('===')[-1][-2000:]}{e.stderr}")
    sys.exit(f"touchtest: remote run failed with status {e.returncode}\n{e.stdout.split('===')[0]}{e.stderr}")
except subprocess.TimeoutExpired as e:
    sys.exit(f"touchtest: no result from {PANEL} after {e.timeout:.0f} s")
touch, flips = out.split("===")
marks = [(l.split()[0], float(l.split()[1])) for l in touch.strip().splitlines() if l.startswith(("down ", "up "))]
flip_times = [float(l.split()[1]) for l in flips.strip().splitlines() if l.startswith("flip")]
sampling_faults = [float(l.split()[1]) for l in flips.strip().splitlines() if l.startswith(("skip", "late"))]
downs = [i for i, (kind, _) in enumerate(marks) if kind == "down"]
if not downs:
    sys.exit(f"touchtest: touchplay reported no touch-down\n{touch}")
if not flip_times:
    sys.exit(f"touchtest: flipmon recorded no flips\n{flips[-2000:]}")



def window_end(up, limit):
    end = up
    for f in flip_times:
        if f <= up:
            continue
        if f >= limit or f - end > SETTLE:
            break
        end = f
    return end


results = []
for n, i in enumerate(downs):
    t = marks[i][1]
    up = next((u for k, u in marks[i + 1:] if k == "up"), t + 0.1)
    limit = min(marks[downs[n + 1]][1] if n + 1 < len(downs) else float("inf"), up + MAX_AFTER_UP)
    end = window_end(up, limit)
    window = [f for f in flip_times if t <= f <= end]
    first = next((f for f in flip_times if f > t), None)
    first_after_up = next((f for f in flip_times if up < f < limit), None)
    gaps = [(a, b - a) for a, b in zip(window, window[1:])]
    results.append({
        "firstFrameMs": round((first - t) * 1000) if first and first < limit else None,
        "firstAfterUpMs": round((first_after_up - up) * 1000) if first_after_up else None,
        "frames": len(window),
        "windowMs": round((end - t) * 1000),
        "afterUpMs": round((end - up) * 1000),
        "flipsAfterWindow": sum(1 for f in flip_times if end < f < limit),
        "motionFps": round((len(window) - 1) / (window[-1] - window[0]), 1) if len(window) > 2 else None,
        "worstGapMs": round(max(g for _, g in gaps) * 1000) if gaps else None,
        "missed": sum(max(0, round(g / VBLANK) - 1) for _, g in gaps),
        "missedDown": sum(max(0, round(g / VBLANK) - 1) for a, g in gaps if a < up),
        "missedAfterUp": sum(max(0, round(g / VBLANK) - 1) for a, g in gaps if a >= up),
        "samplingFaults": sum(1 for f in sampling_faults if t <= f < limit),
    })


def p95(values):
    values = sorted(v for v in values if v is not None)
    return values[min(len(values) - 1, int(0.95 * len(values)))] if values else None


print(json.dumps(results))
summary = {k: [r[k] for r in results] for k in ("motionFps", "worstGapMs", "firstFrameMs", "firstAfterUpMs", "missed", "missedDown", "missedAfterUp", "samplingFaults")}
summary["gestures"] = len(results)
summary["p95WorstGapMs"] = p95(summary["worstGapMs"])
summary["p95FirstFrameMs"] = p95(summary["firstFrameMs"])
summary["p95FirstAfterUpMs"] = p95(summary["firstAfterUpMs"])
summary["gesturesOverOneMissed"] = sum(1 for m in summary["missed"] if m > 1)
summary["gesturesWithLateFlips"] = sum(1 for r in results if r["flipsAfterWindow"])
print(json.dumps(summary))

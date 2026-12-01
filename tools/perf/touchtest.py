import json
import shlex
import subprocess
import sys

PANEL = sys.argv[1]
MODE = sys.argv[2] if len(sys.argv) > 2 else "scroll"
REPEAT = sys.argv[3] if len(sys.argv) > 3 else "4"
EXTRA = " ".join(shlex.quote(a) for a in sys.argv[4:])
SETTLE = 0.15
MAX_AFTER_UP = 1.0
VBLANK = 1 / 60

REMOTE = (
    "rm -f /tmp/flip.log /tmp/touch.log; "
    "FLIPMON_TIMES=1 /tmp/flipmon 3600 > /dev/null 2> /tmp/flip.log & FLIPMON=$!; sleep 0.5; "
    f"nice -n -10 /tmp/touchplay {shlex.quote(MODE)} {shlex.quote(REPEAT)} {EXTRA} 2> /tmp/touch.log; sleep 1.5; "
    "kill $FLIPMON; wait $FLIPMON 2> /dev/null; cat /tmp/touch.log; echo ===; cat /tmp/flip.log"
)
SSH = ["ssh", "-o", "StrictHostKeyChecking=no", "-o", "UserKnownHostsFile=/dev/null", "-o", "LogLevel=ERROR", "-o", "IPQoS=none"]
out = subprocess.run([*SSH, PANEL, REMOTE], capture_output=True, text=True, check=True).stdout
touch, flips = out.split("===")
marks = [(l.split()[0], float(l.split()[1])) for l in touch.strip().splitlines()]
flip_times = [float(l.split()[1]) for l in flips.strip().splitlines() if l.startswith("flip")]
sampling_faults = [float(l.split()[1]) for l in flips.strip().splitlines() if l.startswith(("skip", "late"))]
downs = [i for i, (kind, _) in enumerate(marks) if kind == "down"]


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
        "samplingFaults": sum(1 for f in sampling_faults if t <= f <= end),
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

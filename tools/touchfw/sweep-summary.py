#!/usr/bin/env python3
import statistics
import sys

path, name = sys.argv[1], sys.argv[2]
lines = [l.split() for l in open(path)]
counter = [(int(p[1]), int(p[2])) for p in lines if p[0] == "C" and p[3] == "1"]
reads = [(int(p[1]), int(p[3]), int(p[4]), int(p[5]), int(p[6])) for p in lines if p[0] == "D"]
rises = [int(p[1]) for p in lines if p[0] == "R"]
if len(counter) < 2:
    print(f"{name}: no counter data")
    sys.exit()
t0 = counter[0][0]
seconds = int((counter[-1][0] - t0) / 1e9)
classes = {"no finger": [], "resting": [], "moving": []}
for s in range(seconds):
    a, b = t0 + s * 10**9, t0 + (s + 1) * 10**9
    c = [x for x in counter if a <= x[0] < b]
    if len(c) < 2:
        continue
    fps = ((c[-1][1] - c[0][1]) % 2**32) / ((c[-1][0] - c[0][0]) / 1e9)
    touched = [r for r in reads if a <= r[0] < b and r[1] > 0 and r[2] == 3]
    if not touched:
        classes["no finger"].append((fps, None))
        continue
    xs = [r[3] for r in touched]
    ys = [r[4] for r in touched]
    spread = (max(xs) - min(xs)) + (max(ys) - min(ys))
    classes["resting" if spread <= 6 else "moving"].append((fps, spread))
parts = []
for label, values in classes.items():
    if values:
        parts.append(f"{label} {statistics.median(v[0] for v in values):.1f} fps ({len(values)} s)")
false_lifts = 0
for i in range(1, len(reads) - 1):
    if reads[i][1] > 0 and reads[i][2] != 3 and reads[i - 1][2] == 3 and reads[i + 1][1] > 0 and reads[i + 1][2] == 3:
        false_lifts += 1
gaps = [(b - a) / 1e6 for a, b in zip(rises, rises[1:]) if (b - a) < 2e8]
print(f"{name}: " + " | ".join(parts) + f" | single unpressed reads {false_lifts} | INT period p50 {statistics.median(gaps) if gaps else float('nan'):.2f} ms")

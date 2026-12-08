#!/bin/bash
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/../.." && pwd)
OUT=${OUT:-$REPO/out/touchfw-stylus-f-test}
rm -rf "$OUT"
mkdir -p "$OUT"
fail=0

cat >"$OUT/gen.py" <<'EOF'
import math
import os
import sys

ROW = 480 / 13
TARGETS = {"T1": (210, 203), "T2": (240, 203), "T3": (210, 222), "T4": (240, 222), "T5": (450, 203)}
T0 = 1000000000


def footprint(xy, amp):
    out = []
    for i in range(104):
        r, c = divmod(i, 8)
        dx, dy = (c + 0.5) * 60 - xy[0], (r + 0.5) * ROW - xy[1]
        out.append(amp * math.exp(-0.5 * (dx / 30) ** 2 - 0.5 * (dy / 25) ** 2))
    return out


def plan(on, off, lead=3.0):
    return [(lead + k * (on + off), lead + k * (on + off) + on, t) for k, t in enumerate(("T1", "T2", "T3", "T4", "T5"))]


def write15(path, amp, on, off, lag, early, dropout=None, drag=None, length=69.0):
    base = [178 + (7 * i) % 19 for i in range(104)]
    holds = [(a + lag, b - early, TARGETS[t], t) for a, b, t in plan(on, off)]
    lines = ["T %d 0 start record 15 60 2000 late" % T0]
    t = 0.05
    while t < length:
        fp = [0.0] * 104
        for a, b, xy, name in holds:
            if a <= t < b and not (dropout and name == dropout[0] and a + dropout[1] <= t < a + dropout[2]):
                fp = footprint(xy, amp)
        if drag and drag[0] <= t < drag[1]:
            fp = footprint((150 + 180 * (t - drag[0]) / (drag[1] - drag[0]), 203), amp)
        v = bytes(max(0, min(255, round(base[i] - fp[i]))) for i in range(104)) + bytes(166)
        lines.append("P 1 %d 0 0 0 270 %s" % (T0 + int(t * 1e9), v.hex()))
        d = [round(x) for x in fp]
        b = bytes(x & 0xFF for x in d) + bytes((x >> 8) & 0xFF for x in d) + bytes(62)
        lines.append("P 5 %d 0 0 0 270 %s" % (T0 + int((t + 0.05) * 1e9), b.hex()))
        t += 0.115
    lines.append("T %d 0 end cap" % (T0 + int((length + 1) * 1e9)))
    with open(path, "w") as fh:
        fh.write("\n".join(lines) + "\n")


def report(t, status, count, x, y):
    b = bytearray(28)
    b[0] = status << 1
    b[1] = x >> 4
    b[2] = y >> 4
    b[3] = ((x & 15) << 4) | (y & 15)
    b[5] = count
    b[6] = 171
    return "D %d %d %s" % (T0 + int(t * 1e9), T0 + int(t * 1e9) + 1000000, b.hex())


def contact(lines, a, b, x, y, step=0.02):
    t = a
    while t < b:
        lines.append(report(t, 3, 1, x, y))
        t += step
    lines.append(report(b, 0, 1, x, y))
    lines.append(report(b + 0.02, 0, 0, 0, 0))


def write0(path, on, off, taps, lag, early, dropout):
    lines = ["T %d 0 start record 0 50 0 none" % T0]
    for i in range(5):
        a = 3.0 + 1.2 * i
        contact(lines, a + 0.1, a + 0.2, 210, 203)
    t = 3.0 + 6.0 + off
    for k, name in enumerate(("T1", "T2", "T3", "T4", "T5")):
        x, y = TARGETS[name]
        a, b = t + lag, t + on - early
        if name == dropout[0]:
            contact(lines, a, a + dropout[1], x, y)
            contact(lines, a + dropout[2], b, x, y)
        else:
            contact(lines, a, b, x, y)
        t += on + off
    t += off
    a, b = t + 0.3, t + 10.0 - 0.3
    u = a
    while u < b:
        lines.append(report(u, 3, 1, round(150 + 180 * (u - a) / (b - a)), 203))
        u += 0.02
    lines.append(report(b, 0, 0, 0, 0))
    lines.append("T %d 0 end cap" % (T0 + int(50e9)))
    with open(path, "w") as fh:
        fh.write("\n".join(lines) + "\n")


out = sys.argv[1]
for run in ("S1-000001", "S2-000002", "F04-000010", "F04-000011"):
    os.makedirs(out + "/runs/" + run + "/out")
write15(out + "/runs/S1-000001/out/1-1.txt", 40, 6.0, 2.0, 0.6, 0.1, ("T2", 2.0, 2.6), (43.5, 54.5), 59.0)
write0(out + "/runs/S2-000002/out/1-1.txt", 4.0, 1.5, 5, 1.0, 0.1, ("T2", 1.0, 1.6))
write15(out + "/runs/F04-000010/out/1-1.txt", 90, 10.0, 3.0, 0.2, 0.2)
write15(out + "/runs/F04-000011/out/1-1.txt", 90, 10.0, 3.0, 0.2, 0.2)
with open(out + "/summary.txt", "w") as fh:
    fh.write("session test\nS1   pass      S1-000001 pass\nS2   pass      S2-000002 pass\nF04  pass      F04-000010 redo, F04-000011 pass\nF09  pass      F09-000020 pass\n")
EOF
python3 "$OUT/gen.py" "$OUT" || exit 1

check() {
	local name=$1 pattern=$2 file=$3
	if grep -qE -- "$pattern" "$file"; then
		echo "ok   $name"
	else
		echo "FAIL $name"
		cat "$file"
		fail=1
	fi
}

python3 "$HERE/stylus_metrics_f.py" "$OUT" >"$OUT/table.out" 2>&1 || { echo "FAIL script run"; cat "$OUT/table.out"; exit 1; }

check "accepted run is the last of a redo" '^F04 +finger light +15 +2 ' "$OUT/table.out"
if grep -q '^F09 ' "$OUT/table.out"; then
	echo "FAIL item without a run directory is listed"
	fail=1
else
	echo "ok   item without a run directory is skipped"
fi
check "centre hold amplitude, detection and raw" '^S1 +1 +T1 +[0-9]+ +40\.0 +40-40 +1\.00 +1\.00 +1\.00 +40\.0 +43 ' "$OUT/table.out"
check "centre hold lags" '^S1 +1 +T1 .* +0 +0 +0\.00 +0\.6[0-9] +-0\.1[0-9] +1\.00' "$OUT/table.out"
check "off-centre peak follows the footprint" '^S1 +3 +T3 +[0-9]+ +31\.0 ' "$OUT/table.out"
check "dropout in T2 is one run of 4 to 6 dumps" '^S1 +2 +T2 .* +1 +[4-6] +0\.[4-7][0-9] ' "$OUT/table.out"
check "no dropout elsewhere" '^S1 +4 +T4 .* +0 +0 +0\.00 ' "$OUT/table.out"
check "mode-5 drag follows the path" '^S1 +A +[0-9]+ +[0-9.]+ +0\.9[0-9] +[0-9.]+ +- +0\.[89][0-9] ' "$OUT/table.out"
check "finger hold raw equals peak" '^F04 +1 +T1 +[0-9]+ +90\.0 +90-90 +1\.00 +1\.00 +1\.00 +90\.0 ' "$OUT/table.out"
check "mode-0 hold lags and coverage" '^S2 +1 +T1 +[0-9]+ +[0-9.]+ +[0-9.]+ +0\.9[0-9] +[0-9.]+ +1 +0 +0\.00 +0 +0\.0 +0\.0 +1\.00 +-0\.1[0-9] ' "$OUT/table.out"
check "mode-0 dropout splits the hold into two episodes" '^S2 +2 +T2 +[0-9]+ +[0-9.]+ +[0-9.]+ +[0-9.]+ +[0-9.]+ +2 +1 +0\.6[0-9] +1 ' "$OUT/table.out"
check "mode-0 drag follows the path" '^S2 +A +[0-9]+ +- +- +- +1\.00 +0\.8[0-9] ' "$OUT/table.out"
check "five taps found" '^S2 +5 +5 *$' "$OUT/table.out"
check "pooled rubber node centre" '^rubber +node centre T1,T5 +2 +40 ' "$OUT/table.out"
check "pooled rubber column boundary" '^rubber +column boundary T2,T4 +2 ' "$OUT/table.out"
check "pooled finger light" '^finger light +node centre T1,T5 +2 +90 ' "$OUT/table.out"
check "pooled mode 0 section" '^== pooled holds, mode 0' "$OUT/table.out"
exit $fail

#!/bin/bash
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/../.." && pwd)
OUT=${OUT:-$REPO/out/touchfw-analyze-f-gaps-test}
rm -rf "$OUT"
mkdir -p "$OUT"
fail=0

cat >"$OUT/gen.py" <<'EOF'
import json
import math
import os
import sys

MS = 1000000
T0 = 1000000000
FRAME = 0.009
ROW = 480 / 13
INFO = ["d1f4 0d 00 08 00", "d1f8 e0 01 e0 01", "d20c 28 8f 09 42"]


def ns(t):
    return T0 + int(round(t * 1e9))


def report(kind, x=0, y=0, points=1):
    b = bytearray(28)
    if kind == "palm":
        b[0], b[6] = 0xAB, 0xAB
        return bytes(b)
    if kind == "c0":
        b[6] = 0xAB
        return bytes(b)
    b[0] = 0x06 if kind == "p" else 0x00
    b[1], b[2], b[3], b[4] = x >> 4, y >> 4, ((x & 15) << 4) | (y & 15), 40
    b[5], b[6], b[10] = points, 0xAB, 46
    return bytes(b)


def mode0(events, cap, idle_ctr=()):
    lines = ["T %d 0 start record 0 %d 0 none" % (T0, cap)]
    rows = []
    for t, kind, x, y in events:
        ctr = int(round(t / FRAME))
        rows.append((t, ["F %d" % ns(t), "D %d %d %s" % (ns(t) + 40000, ns(t) + 3 * MS, report(kind, x, y).hex()),
                         "A %d sent" % (ns(t) + 3 * MS + 500000),
                         "C %d %d %d ok 02 %d" % (ns(t) + 3 * MS + 600000, ns(t) + 4 * MS, ctr, ctr - 1),
                         "R %d" % (ns(t) + (5 if kind == "palm" else 6) * MS)]))
    for t in idle_ctr:
        ctr = int(round(t / FRAME))
        rows.append((t, ["C %d %d %d ok 02 %d" % (ns(t), ns(t) + MS, ctr, ctr - 1)]))
    for _, ls in sorted(rows, key=lambda r: r[0]):
        lines += ls
    lines.append("T %d 0 end cap 0 touch=1 shift1=0 frame4=no" % ns(cap))
    return lines


def contact(t0, t1, xy, step=FRAME):
    out, t = [], t0
    while t < t1:
        x, y = xy(t) if callable(xy) else xy
        out.append((t, "p", int(x), int(y)))
        t += step
    return out


def lift(t, x, y):
    return [(t + 3 * FRAME, "p", x, y), (t + 4 * FRAME, "e0", x, y), (t + 6 * FRAME, "c0", 0, 0)]


def p_line(label, t, payload):
    return "P %s %d 0 0 0 %d %s" % (label, ns(t), len(payload), payload.hex())


def dump5(v):
    d = [int(round(x)) for x in v]
    return bytes(x & 0xFF for x in d) + bytes((x >> 8) & 0xFF for x in d) + bytes(62)


def dump1(v):
    return bytes(max(0, min(255, int(round(x)))) for x in v) + bytes(166)


def snapshot(codes):
    return bytes(codes) + bytes([0xB4, 0x00, 0x40, 0x0A, 0x0C, 0x15, 0x03, 0x05, 0x04, 0x14, 0x06]) + bytes(37)


def footprint(xy, amp, sx=30.0, sy=25.0):
    out = []
    for i in range(104):
        r, c = divmod(i, 8)
        dx, dy = (c + 0.5) * 60 - xy[0], (r + 0.5) * ROW - xy[1]
        out.append(amp * math.exp(-0.5 * (dx / sx) ** 2 - 0.5 * (dy / sy) ** 2))
    return out


def mode15(cap, touch, sched="15", raw_of=None, d5_of=None, gaps=(), snaps=()):
    lines = ["T %d 0 start record %s %d 2000 late" % (T0, sched, cap)]
    if sched == "415":
        lines.append("Z %d reset" % (T0 + 10 * MS))
    for t, codes in snaps:
        if t < 1:
            lines.append(p_line("4", t, snapshot(codes)))
    t, n = 0.5, 0
    while t < cap - 0.3:
        if not any(a <= t < b for a, b in gaps):
            fp = touch(t)
            if n % 2 == 0:
                raw = raw_of(t, fp) if raw_of else [178 - f for f in fp]
                lines.append(p_line("1", t, dump1(raw)))
            else:
                d5 = d5_of(t, fp) if d5_of else fp
                lines.append(p_line("5", t, dump5(d5)))
        t += 0.06
        n += 1
    lines.append("T %d 0 end cap 0 touch=1 shift1=0 frame4=no" % ns(cap))
    for t, codes in snaps:
        if t >= 1:
            lines.append(p_line("4", t, snapshot(codes)))
    return lines


def write_run(root, item, hhmmss, batch, lines, gap=0.0, extra=None):
    d = os.path.join(root, "runs", "%s-%s" % (item, hhmmss))
    os.makedirs(os.path.join(d, "out"))
    with open(os.path.join(d, "batch"), "w") as fh:
        fh.write(batch + "\n")
    with open(os.path.join(d, "check.json"), "w") as fh:
        json.dump({"metrics": {"guide_gap_s": gap}}, fh)
    with open(os.path.join(d, "out", "1-1.txt"), "w") as fh:
        fh.write("\n".join(lines) + "\n")
    for name, text in (extra or {}).items():
        with open(os.path.join(d, "out", name), "w") as fh:
            fh.write(text)
    return "%s-%s" % (item, hhmmss)


def dot(t, t0, a, b, speed=125.0):
    length = math.hypot(b[0] - a[0], b[1] - a[1])
    u = (max(0.0, t - t0) * speed) % (2 * length)
    f = (u if u < length else 2 * length - u) / length
    return a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f


def session(root, end_rows):
    runs = {}
    ident = "after reset:\n" + "\n".join(INFO) + "\n"
    runs["F00"] = write_run(root, "F00", "000001", "reset", [], extra={"2-1.txt": ident})
    runs["F16"] = write_run(root, "F16", "000099", "reset", [], extra={"1-1.txt": end_rows})

    ev = contact(4.0, 4.06, (210, 203)) + lift(4.06, 210, 203) + contact(4.18, 4.24, (210, 203)) + lift(4.24, 210, 203)
    ev += contact(6.0, 6.2, (210, 203)) + lift(6.2, 210, 203)
    runs["F02"] = write_run(root, "F02", "000002", "record 0 20 0 none", mode0(ev, 20))

    path = lambda t: (120 + 4 * (t - 6), 221)
    ev = contact(6.0, 26.0, path) + lift(26.0, 200, 221) + contact(26.8, 29.0, path)
    ev += lift(29.0, 240, 221) + contact(29.0 + 7 * FRAME, 32.0, path) + lift(32.0, 225, 221)
    idle = [26.1 + 0.1 * k for k in range(6)]
    runs["F03"] = write_run(root, "F03", "000003", "record 0 100 0 none", mode0(ev, 100, idle))

    ev = contact(4.0, 9.0, (214, 394)) + [(14.9, "palm", 0, 0), (16.9, "palm", 0, 0), (18.9, "palm", 0, 0)]
    runs["F13"] = write_run(root, "F13", "000013", "record 0 25 0 none", mode0(ev, 25))

    def rest_touch(t):
        if 4.0 <= t < 38.0:
            return footprint((240, 240), 30 if 19.95 <= t < 20.07 else 90)
        return [0.0] * 104
    runs["F14"] = write_run(root, "F14", "000014", "record 15 45 2000 late", mode15(45, rest_touch))

    def drag_touch(t):
        if 3.0 <= t < 18.0:
            return footprint(dot(t - 0.2, 3.0, (150, 203), (330, 203)), 90, sx=35.0)
        return [0.0] * 104
    runs["F09"] = write_run(root, "F09", "000009", "record 15 60 2000 late", mode15(60, drag_touch))

    start = [6] * 104
    start[43], start[35] = 11, 8
    end = [6] * 104
    end[43], end[35] = 7, 7

    def f15_raw(t, fp):
        v = [178.0] * 104
        if t < 3.8:
            v[43] = 150.0
        elif t < 4.2:
            v[43], v[35] = 255.0, 214.0
        else:
            v[35] = 179.0
        return v

    def f15_d5(t, fp):
        v = [0.0] * 104
        if 3.8 <= t < 4.2:
            v[35] = -50.0
        return v
    lines = mode15(25, lambda t: [0.0] * 104, "415", f15_raw, f15_d5, gaps=((4.2, 4.5),),
                   snaps=((0.46, start), (25.4, end)))
    runs["F15"] = write_run(root, "F15", "000015", "at 0 record 415 25 2000 late", lines, gap=0.1)

    with open(os.path.join(root, "summary.txt"), "w") as fh:
        fh.write("session test\n")
        for item, run in runs.items():
            fh.write("%-4s pass      %s pass\n" % (item, run))


root = sys.argv[1]
same = "\n".join(INFO) + "\n"
other = "\n".join(INFO[:2] + ["d20c 29 8f 09 42"]) + "\n"
session(os.path.join(root, "good"), same)
session(os.path.join(root, "changed"), other)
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

python3 "$HERE/analyze_f_gaps.py" --session "$OUT/good" >"$OUT/good.out" 2>&1 || { cat "$OUT/good.out"; exit 1; }
python3 "$HERE/analyze_f_gaps.py" --session "$OUT/changed" >"$OUT/changed.out" 2>&1 || { cat "$OUT/changed.out"; exit 1; }

check "identity equal" '^rows equal at start and end: yes$' "$OUT/good.out"
check "identity changed" '^rows equal at start and end: no$' "$OUT/changed.out"
check "double taps: one resolved, one single" '^bursts 2 \(planned 10\); resolved as two contacts 1; one contact \(merged or single tap\) 1$' "$OUT/good.out"
check "double-tap off-time in frames" '^reported off-time: median 9[0-9] ms, .*frames median 10' "$OUT/good.out"
check "double tap: event-0 and count-0 between" '^1 .* 2 .* 1e0\+1c0 ' "$OUT/good.out"
check "F03 dropout at a corner" '^[0-9.]+ +circles .* corner ' "$OUT/good.out"
check "F03 one dropout per touchmetrics" '^dropouts 1 \(corner 1' "$OUT/good.out"
check "F03 silent gap found with idle frame rate" '^  [0-9.]+ circles [78][0-9][0-9] ms, counter [0-9]+, 11[0-3]\.[0-9] frames/s' "$OUT/good.out"
check "F13 palm reports and counter steps" '^  palm empty reports 3, intervals 2\.00, 2\.00 s, counter steps 222, 222$' "$OUT/good.out"
check "F13 two points absent" '^two-finger window .* point counts \{1: ' "$OUT/good.out"
check "F14 one dump below 37" '^every dump below 37 between 4\.0 and 38\.0 s: (19\.9|20\.0)[0-9]:[0-9]+$' "$OUT/good.out"
check "F14 circles share" '^circles 18\.0-37\.8 s: .* below 12 0\.00 ' "$OUT/good.out"
check "F15 lift and recalibration" 'lift by mode 1 .*: 3\.8[0-9] s; first mode-5 dump with every \|d\| < 12 after it: 4\.[2-5][0-9] s' "$OUT/good.out"
check "F15 code gain" 'node 35 code 8->7 raw 214->179 \(\+35 per code step\)' "$OUT/good.out"
check "F15 saturated node flagged" 'node 43 code 11->7 raw 255->178 \(\+19 per code step, saturated\)' "$OUT/good.out"
check "F15 snapshot codes" 'mode-4 snapshot at 0\.46 s: comp_map T1 node 11' "$OUT/good.out"
check "F09 lag recovered" '^F09  finger  p5   A    0\.(19|20|21) ' "$OUT/good.out"
check "F09 lag recovered, raw estimator" '^F09  finger  p1   A    0\.(19|20|21) ' "$OUT/good.out"

exit $fail

#!/bin/bash
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/../.." && pwd)
OUT=${OUT:-$REPO/out/touchfw-common-mode-test}
rm -rf "$OUT"
mkdir -p "$OUT"
fail=0

cat >"$OUT/gen.py" <<'EOF'
import json
import math
import os
import sys

out = sys.argv[1]
A = [float(i % 7) for i in range(104)]
COMP = [5] * 104
with open(out + "/signal.json", "w") as fh:
    json.dump({"definitions": {"R2 node offsets": {"a": A}, "R2 comp step": {"delta": 36.0},
                               "R2 modal codes": {"comp": COMP}, "R2 common mode": {"tolerance": 3}}}, fh)

BOOT = 1796500000


def record(path, up, cms, mode="1", touch_from=None):
    t0 = up * 10 ** 9
    lines = ["T %d %d start record %s 20 300 late" % (t0, (BOOT + up) * 10 ** 9, mode), "Z %d reset" % (t0 + 10 ** 7)]
    t, n, k = 0.5, 0, 0
    touches = 0
    for k in range(320):
        t = 0.5 + 0.06 * k
        cm = cms(t)
        if mode == "15" and k % 2:
            touched = touch_from is not None and t >= touch_from
            d = [60 if touched and i == 44 else 0 for i in range(104)]
            touches += touched
            b = bytes(x & 0xFF for x in d) + bytes((x >> 8) & 0xFF for x in d) + bytes(62)
            lines.append("P 5 %d 0 0 0 270 %s" % (t0 + int(t * 1e9), b.hex()))
        else:
            v = [round(180 + A[i] + cm) + (1 if (i + n) % 2 else -1) for i in range(104)]
            b = bytes(v) + bytes(150) + bytes([3] * 8) + bytes([7] * 8)
            lines.append("P 1 %d 0 0 0 270 %s" % (t0 + int(t * 1e9), b.hex()))
            n += 1
        lines.append("C %d %d %d ok 02 %d" % (t0 + int(t * 1e9), t0 + int(t * 1e9), 10 + k, 9 + k))
    snap = bytes(COMP) + bytes(48)
    lines.append("P 4 %d 0 0 0 152 %s" % (t0 + int(20e9), snap.hex()))
    lines.append("T %d %d end cap %d touch=%d shift1=0 frame4=no" % (t0 + int(20.1e9), (BOOT + up) * 10 ** 9 + int(20.1e9), k, touches))
    with open(path, "w") as fh:
        fh.write("\n".join(lines) + "\n")


def run(path, items, snaps=None):
    os.makedirs(path + "/out")
    with open(path + "/batch", "w") as fh:
        fh.write("".join("reset\n%s\n" % line for line, _ in items))
    for k, (line, fn) in enumerate(items):
        fn(path + "/out/%d-1.txt" % (2 * k + 2))
    with open(path + "/guard.log", "w") as fh:
        fh.write("100 backlight 833/1666, panel UTC x\n")
    if snaps:
        os.makedirs(path + "/seg")
        with open(path + "/seg/snaps.log", "w") as fh:
            for e, temp in snaps:
                fh.write("snap p epoch=%d utc=x up=1 load=0 bl_power=0 brightness=833/1666 zones: "
                         "thermal_zone0:soc-thermal=%d thermal_zone1:gpu-thermal=%d\n" % (e, temp, temp))


temps = [50, 50, 70, 70, 50]
run(out + "/heat", [("record 1 20 300 late", lambda p, k=k: record(p, 1000 + 300 * k, lambda t, k=k: 2.0 + 0.5 * (temps[k] - 50)))
                    for k in range(5)],
    snaps=[(BOOT + 1000 + 300 * k + d, temps[k] * 1000) for k in range(5) for d in (-3, 80)])
run(out + "/touch", [("record 15 20 300 late", lambda p: record(p, 5000, lambda t: -1.0, "15", touch_from=3.0)),
                     ("record 1 20 300 late", lambda p: record(p, 5100, lambda t: -1.0 + math.floor((t - 0.01) / 5)))])
EOF
python3 "$OUT/gen.py" "$OUT" || exit 1

python3 "$HERE/analyze_common_mode.py" --signal "$OUT/signal.json" H="$OUT/heat" T="$OUT/touch" >"$OUT/result.txt" 2>&1 || {
	cat "$OUT/result.txt"
	exit 1
}

check() {
	local name=$1 pattern=$2
	if grep -qE -- "$pattern" "$OUT/result.txt"; then
		echo "ok   $name"
	else
		echo "FAIL $name"
		fail=1
	fi
}

check "untouched item: c from the frozen definition" '^H heat 2 1 [^ ]+ [^ ]+ B1 [0-9]+ 0 \+2\.00 full \+2\.00 '
check "heated item: c follows the shift" '^H heat 6 1 .* \+12\.00 full '
check "touched item: c from quiet dumps, lead unbiased" '^T touch 2 15 .* -1\.00 quiet -1\.00 '
check "drifting item: within-item slope" '^T touch 4 4 -1\.00 \+2\.00 \+200\.0\(0\.0\) '
check "session table" '^H 5 .* \+2\.00 \+2\.00 '
check "thermal fit finds k at tau 0" '^0 \+0\.500\(0\.000\) '
check "spectrum section" '^# 6\. Per-dump common mode'
check "spatial fingerprint" '^# 9\. Spatial fingerprint'
check "resets counted, lead noise" '^H heat 4 .* 1 300 3\.00 (1\.00|0\.99) yes$'

exit $fail

#!/bin/bash
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/../.." && pwd)
OUT=${OUT:-$REPO/out/touchfw-score-f-test}
mkdir -p "$OUT"
fail=0

cat >"$OUT/signal.json" <<'EOF'
{"entries": [{"id": "P-F1-1b"}, {"id": "P-F1-2b"}]}
EOF

cat >"$OUT/gen.py" <<'EOF'
import math
import sys

ROW = 480 / 13
TARGETS = {"T1": (210, 203), "T2": (240, 203), "T3": (210, 222), "T4": (240, 222), "T5": (450, 203)}


def footprint(xy, amp):
    out = []
    for i in range(104):
        r, c = divmod(i, 8)
        dx, dy = (c + 0.5) * 60 - xy[0], (r + 0.5) * ROW - xy[1]
        out.append(amp * math.exp(-0.5 * (dx / 30) ** 2 - 0.5 * (dy / 25) ** 2))
    return out


def write(path, cm, amp, post, lead_touch=False, gaps_touch=False):
    base = [178 + (7 * i) % 19 for i in range(104)]
    holds = [(3 + 13 * k, 13 + 13 * k, TARGETS[t]) for k, t in enumerate(("T1", "T2", "T3", "T4", "T5"))]
    if lead_touch:
        holds.insert(0, (0.0, 2.6, TARGETS["T5"]))
    if gaps_touch:
        holds += [(13 + 13 * k, 16 + 13 * k, TARGETS["T5"]) for k in range(4)]
    lines = ["T 1000000000 0 start"]
    t, n, seed = 0.05, 0, 1
    while t < 69.5:
        seed = (seed * 1103515245 + 12345) % 2 ** 31
        noise = [((seed >> (i % 24)) & 1) - 0.5 for i in range(104)]
        fp = [0.0] * 104
        for t0, t1, xy in holds:
            if t0 <= t < t1:
                fp = footprint(xy, amp)
        if n % 2 == 0:
            v = [max(0, min(255, round(base[i] + cm - fp[i] + noise[i]))) for i in range(104)]
            b = bytes(v) + bytes(166)
            label = "1"
        else:
            d = [round(fp[i] * post) for i in range(104)]
            b = bytes(x & 0xFF for x in d) + bytes((x >> 8) & 0xFF for x in d) + bytes(62)
            label = "5"
        lines.append("P %s %d 0 0 0 270 %s" % (label, 1000000000 + int(t * 1e9), b.hex()))
        t += 0.115
        n += 1
    lines.append("T %d 0 end cap" % (1000000000 + int(70e9)))
    with open(path, "w") as fh:
        fh.write("\n".join(lines) + "\n")


out = sys.argv[1]
write(out + "/F04.txt", -2.4, 32, 0.72)
write(out + "/F07.txt", 3.0, 45, 1.0)
write(out + "/F07-lead.txt", 3.0, 45, 1.0, lead_touch=True)
write(out + "/F07-none.txt", 3.0, 45, 1.0, lead_touch=True, gaps_touch=True)
write(out + "/F04-bad.txt", 0.0, 60, 0.40)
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

score() {
	python3 "$HERE/score_batch_f.py" --signal "$OUT/signal.json" --light "$OUT/$1" --firm "$OUT/$2" >"$OUT/$3.out" 2>&1
}

score F04.txt F07.txt base
check "F1-1 hit with item-local idle" '^P-F1-1b .*boundary/centre 0\.[56].* \| hit$' "$OUT/base.out"
check "F1-1 classes" 'hold 1 centre .*hold 2 boundary .*hold 5 centre' "$OUT/base.out"
check "F1-1 idle from lead" '^P-F1-1b \| firm idle lead, ' "$OUT/base.out"
check "F1-2 hit both clauses" '^P-F1-2b .*light boundary: post/raw 0\.7.*firm centre: post/raw (0\.9[5-9]|1\.0).* \| hit$' "$OUT/base.out"

score F04.txt F07-lead.txt lead
check "lead touched: idle from off gaps" '^P-F1-1b \| firm idle lead and off gaps, .* \| hit$' "$OUT/lead.out"

score F04.txt F07-none.txt none
check "no quiet idle: not measured" '^P-F1-1b \| firm: no idle reference .* \| not measured$' "$OUT/none.out"
check "no firm idle: F1-2 decided on light" '^P-F1-2b .* \| hit \(one clause not measured\)$' "$OUT/none.out"

score F04-bad.txt F07.txt bad
check "F1-2 light below band: miss" '^P-F1-2b .*light boundary: post/raw 0\.4.* \| miss$' "$OUT/bad.out"

exit $fail

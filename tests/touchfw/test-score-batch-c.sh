#!/bin/bash
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/../.." && pwd)
OUT=${OUT:-$REPO/out/touchfw-score-c-test}
rm -rf "$OUT"
mkdir -p "$OUT"

cat >"$OUT/gen.py" <<'EOF'
import json
import os
import sys

OFF = {"A": [0, 150, 300, 450, 600], "B": [0, 150, 300, 450, 600], "C": [0, 150, 300, 450, 750, 900],
       "D0": [0, 150], "D": [0, 150, 300], "E": [0, 150, 300]}
BASE = {"A": 1000000, "B": 1001000, "C": 1002000, "D0": 1004000, "D": 1004800, "E": 1005600}
A = [180 - 35.9 * 5 if i % 2 == 0 else 160 - 35.9 * 5 for i in range(104)]


def signal(path):
    json.dump({"definitions": {"R2 node offsets": {"a": A}, "R2 modal codes": {"comp": [5] * 104},
                               "R2 comp step": {"delta": 35.9}, "R2 common mode": {"tolerance": 3}}},
              open(path, "w"))


def record(path, t, c, row0, touch):
    values = [A[i] + 35.9 * 5 + c + (row0 if i < 8 else 0) for i in range(104)]
    lines = ["T 1 %d start record 1 60 300 late" % (t * 10 ** 9)]
    for j in range(10):
        b = bytearray(270)
        for i, v in enumerate(values):
            tenths = round(v * 10)
            b[i] = tenths // 10 + (1 if j < tenths % 10 else 0)
        lines.append("P 1 1 2 3 4 270 " + b.hex())
        lines.append("C 1 2 %d ok" % (10 + j))
    lines.append("P 4 1 2 3 4 152 " + (bytes([5] * 104) + bytes(48)).hex())
    lines.append("T 2 %d end count 10 shift1=0 touch=%d" % ((t + 60) * 10 ** 9, touch))
    open(path, "w").write("\n".join(lines) + "\n")


def build(root, spec):
    for seg, cs in spec["c"].items():
        d = os.path.join(root, "C%s-0001" % seg)
        os.makedirs(os.path.join(d, "out"))
        os.makedirs(os.path.join(d, "seg"))
        batch, snaps = [], []
        for k, (off, c) in enumerate(zip(OFF[seg], cs), 1):
            t = BASE[seg] + off
            batch += ["at %d reset" % t, "record 1 60 300 late"]
            key = "%s%d" % (seg, k)
            record(os.path.join(d, "out", "%d-1.txt" % (2 * k)), t + 2, c, spec.get("row0", {}).get(key, 0.0),
                   spec.get("touch", {}).get(key, 0))
            loaded = seg == "C" and k in (2, 3, 4)
            temp = 45000 + (spec.get("rise", 15000) if loaded else 0)
            bl = "4" if seg == "B" and k % 2 == 0 else "0"
            up = spec.get("up", {}).get(seg, 100 if seg in ("D", "E") else 5000) + off
            for x, dt in (("pre", -3), ("post", 80)):
                b = spec.get("bl", {}).get(key + x, bl)
                snaps.append("snap probe%d-%s epoch=%d utc=x up=%d load=1 bl_power=%s brightness=1/2 zones: "
                             "thermal_zone0:soc-thermal=%d thermal_zone1:gpu-thermal=%d"
                             % (k, x, t + dt, up + dt, b, temp, temp - 1000))
        batch.append("reset")
        if seg == "C" and not spec.get("noload"):
            snaps.append("snap load-start epoch=%d utc=x up=1 load=1 bl_power=0 brightness=1/2 zones: none"
                         % (BASE["C"] + 120))
        open(os.path.join(d, "batch"), "w").write("\n".join(batch) + "\n")
        open(os.path.join(d, "seg", "snaps.log"), "w").write("\n".join(snaps) + "\n")
        log = ["%d segment %s start" % (BASE[seg], seg)]
        if seg == "C" and "stop" in spec:
            log.append("%d load stopped: thermal limit" % (BASE["C"] + spec["stop"]))
        open(os.path.join(d, "seg", "seg.log"), "w").write("\n".join(log) + "\n")


FLAT = {"A": [0.0, 0.1, 0.0, 0.1, 0.0], "B": [0.0] * 5, "C": [0.0] * 6, "D0": [0.0, 0.0], "D": [0.0] * 3}


def case(**kw):
    c = dict(FLAT)
    c.update(kw.pop("c", {}))
    return dict(c=c, **kw)


HEAT = [0.0, 1.0, 1.6, 1.8, 0.4, 0.1]
LIGHT = [0.0, 1.0, 0.1, 0.9, 0.0]
CASES = {
    "none": case(),
    "heat": case(c={"C": HEAT}),
    "cold": case(c={"C": HEAT}, rise=3000),
    "hotstop": case(c={"C": HEAT}, stop=200),
    "midstop": case(c={"C": HEAT}, stop=400),
    "p4stop": case(c={"C": HEAT}, stop=480),
    "latestop": case(c={"C": HEAT}, stop=520),
    "noload": case(c={"C": HEAT}, noload=True),
    "noreturn": case(c={"C": [0.0, 1.0, 1.6, 1.8, 1.8, 1.7]}),
    "drift": case(c={"A": [0.0, 0.3, 0.6, 0.9, 1.2], "C": [0.0, 0.3, 0.6, 0.9, 1.5, 1.8]}),
    "light": case(c={"B": LIGHT}),
    "rewrite": case(c={"B": LIGHT}, bl={"B4post": "0"}),
    "boot": case(c={"D": [2.0, 2.0, 2.0]}),
    "bootstep_c4": case(c={"A": [0.0, 0.8, 0.0, 0.1, 0.0], "D": [2.0, 2.0, 2.0]}),
    "noboot": case(c={"D": [2.0, 2.0, 2.0]}, up={"D": 9000}),
    "cut": case(c={"E": [2.0, 2.0, 2.0]}),
    "both": case(c={"C": HEAT, "B": LIGHT}),
    "row0": case(c={"C": [0.0, 1.0, 4.0, 4.1, 0.4, 0.1]}, row0={"C3": 4.0, "C4": 4.0}),
    "touched": case(c={"C": HEAT}, touch={"C3": 1}),
}

root = sys.argv[1]
signal(os.path.join(root, "signal.json"))
for name, spec in CASES.items():
    build(os.path.join(root, name), spec)
EOF

cat >"$OUT/rules.json" <<'EOF'
{"parameters": {"a_range_max": 1.0, "a_step_max": 0.5, "a_slope_min_probes": 4, "row0_c_above": 3.5,
 "row0_excess_above": 1.2, "t_min_rise_c": 5.0, "t_min_delta": 0.8, "t_drift_factor": 3, "t_return_share": 0.5,
 "d_min_diff": 0.5, "b_min_step": 1.0, "b_drift_factor": 2}}
EOF
python3 -I -B "$OUT/gen.py" "$OUT" || exit 1
RULES=${RULES:-$OUT/rules.json}

FAILS=0
expect() {
	local name=$1 id=$2 want=$3 got
	got=$(python3 -I -B "$HERE/score_batch_c.py" "$OUT/$name"/C* --signal "$OUT/signal.json" --rules "$RULES" 2>&1 | grep "^$id |")
	if echo "$got" | grep -q -- "$want"; then
		echo "ok   $name: $id has '$want'"
	else
		echo "FAIL $name: $id wanted '$want'"
		echo "$got"
		FAILS=$((FAILS + 1))
	fi
}

expect none C-1 "21 hit, 0 miss, 0 not measured of 21 expected probes | hit$"
expect none C-2 "| hit$"
expect none C-3 "| hit$"
expect none C-4 "| hit$"
expect none C-6 "| not measured$"
expect none D-T "| not supported$"
expect none D-D "| not supported$"
expect none D-B "| not supported$"
expect none D-none "| supported$"
expect heat D-T "| supported$"
expect heat D-T "rise 15.0 C"
expect heat D-none "| not supported$"
expect cold D-T "rose only 3.0 C | not measured$"
expect cold D-none "| inconclusive$"
expect hotstop D-T "stopped before the S+450 probe ended | not measured$"
expect midstop D-T "stopped before the S+450 probe ended | not measured$"
expect p4stop D-T "stopped before the S+450 probe ended | not measured$"
expect latestop D-T "| supported$"
expect noload D-T "did not start | not measured$"
expect noreturn D-T "| not supported$"
expect drift C-3 "| miss$"
expect drift C-4 "| hit$"
expect drift D-T "| not supported$"
expect light D-D "| supported$"
expect rewrite D-D "probe 4 post snap bl_power 0, want 4"
expect rewrite D-D "| not measured$"
expect rewrite D-none "| inconclusive$"
expect boot D-B "| supported$"
expect bootstep_c4 C-4 "| miss$"
expect bootstep_c4 D-B "| not measured$"
expect noboot D-B "no proof of a boot"
expect noboot D-B "| not measured$"
expect cut D-B "E: step +2.00"
expect cut D-B "| supported$"
expect both D-T "| supported$"
expect both D-D "| supported$"
expect both D-none "supported rules: D-T D-D | not supported$"
expect row0 C-1 "C probe 3: 8 nodes beyond 3, 8 of them in row 0, row-0 only"
expect row0 C-1 "| miss$"
expect row0 C-6 "| hit$"
expect touched C-1 "20 hit, 0 miss, 1 not measured"
expect touched C-1 "hit (decided on 20 of 21 probes)"
expect touched D-T "no c in C probes 3 | not measured$"

if python3 -I -B "$HERE/score_batch_c.py" "$OUT/none/CA-0001" "$OUT/heat/CA-0001" --signal "$OUT/signal.json" \
	--rules "$RULES" 2>&1 | grep -q "more than one run for segment A"; then
	echo "ok   twice: two A runs refused"
else
	echo "FAIL twice: two A runs were not refused"
	FAILS=$((FAILS + 1))
fi

if [ -n "${REC:-}" ]; then
	real=$(python3 -I -B "$HERE/score_batch_c.py" "A=$REC/I5-0148" --signal "${SIGNAL:?}" --rules "$RULES" 2>&1)
	for want in "A probe 1 | c +2.75, .*1d hit" "A probe 2 | c +2.87, .*1d hit" "C-1 | 2 hit, 0 miss"; do
		if echo "$real" | grep -q -- "$want"; then
			echo "ok   in-sample I5-0148: '$want'"
		else
			echo "FAIL in-sample I5-0148: wanted '$want'"
			echo "$real"
			FAILS=$((FAILS + 1))
		fi
	done
else
	echo "skip in-sample records (set REC and SIGNAL)"
fi

echo "$FAILS failures"
[ "$FAILS" = 0 ]

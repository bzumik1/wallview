#!/bin/bash
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/../.." && pwd)
OUT=${OUT:-$REPO/out/touchfw-score-f2-test}
rm -rf "$OUT"
mkdir -p "$OUT"
fail=0

cat >"$OUT/signal.json" <<'EOF'
{"entries": [{"id": "P-F1-1b"}, {"id": "P-F1-2b"}, {"id": "P-F1-3"}, {"id": "P-F3-1"}, {"id": "P-F3-2"},
 {"id": "P-F3-3"}, {"id": "P-F3-4"}, {"id": "P-F3-5"}, {"id": "P-F3-6"}, {"id": "P-F3-7"}, {"id": "P-F3-8"}]}
EOF

cat >"$OUT/sim.json" <<'EOF'
{"entries": [{"id": "SIM-F-1", "tolerance_ms": [0.51, 0.63]}, {"id": "SIM-F-2"},
 {"id": "SIM-F-3", "tolerance_ms": [-0.2, 1.1]},
 {"id": "SIM-F-4", "tolerance_ms": [6.0, 6.6], "tolerance_ms_odd": [6.9, 7.4]}, {"id": "SIM-F-5"}]}
EOF

cat >"$OUT/gen.py" <<'EOF'
import os
import sys

MS = 1000000
TQ = 9080000
BASE_KINDS = ["h2", "h2", "h2", "h2", "h3", "v", "v", "v", "v", "a4"]


def flash():
    b = bytearray(7680)
    for k, v in {0x00: 37, 0x01: 12, 0x05: 8, 0x06: 13, 0x0B: 6, 0x18: 10, 0x19: 30, 0x9B: 1}.items():
        b[0x1604 + k] = v
    return bytes(b)


def rep(status, x, y, amp, points=1, thr=40, b14=None):
    b = bytearray(28)
    b[0] = status << 1
    if b14 is None:
        b[1], b[2], b[3], b[4] = x >> 4, y >> 4, ((x & 15) << 4) | (y & 15), amp
    else:
        b[1:5] = b14
    b[5], b[6], b[10] = points, 0xAB, thr
    return bytes(b)


def post_reset(b14, b5=0):
    b = bytearray(28)
    b[1:5] = b14
    b[5], b[6] = b5, 0xAB
    return bytes(b)


class Run:
    def __init__(self, t0, sched, b14):
        self.t0, self.sched, self.b14, self.lines = t0, sched, b14, []
        self.lines.append("T %d 0 start record %s" % (t0, sched))
        self.reset(t0 + 10 * MS, b14)

    def add(self, *f):
        self.lines.append(" ".join(str(x) for x in f))

    def reset(self, t, b14, b5=0):
        self.add("Z", t, "reset")
        self.add("F", t + 300 * MS)
        self.add("D", t + 300 * MS + 50000, t + 303 * MS, post_reset(b14, b5).hex())
        self.add("A", t + 304 * MS, "sent")
        self.add("R", t + 311 * MS)
        for k in range(3):
            self.add("C", t + (600 + 100 * k) * MS, t + (601 + 100 * k) * MS, 34 + 11 * k, "ok", "02", 33 + 11 * k)

    def end(self, t, restore_b14, b5=0):
        self.add("T", t, 0, "end", "cap", 0, "touch=0", "shift1=0", "frame4=no")
        self.reset(t + 10 * MS, restore_b14, b5)
        self.add("T", t + 800 * MS, 0, "restore", "ok")


class Mode0(Run):
    def __init__(self, t0, b14, rf=0.57):
        super().__init__(t0, "0", b14)
        self.start = t0 + 1000 * MS
        self.rf = rf
        self.last = None

    def read(self, frame, b, fall=True):
        t = self.start + frame * TQ
        self.add("R", t - int(self.rf * MS))
        if fall:
            self.add("F", t)
        self.add("D", t + 50000, t + 3300000, b.hex())
        self.add("A", t + 4000000, "sent")
        self.add("W", t + 4030000, "report", b[5] & 0x7F)
        self.add("C", t + 4050000, t + 5600000, 1000 + frame, "ok", "02", 999 + frame)
        self.last = b

    def stray_fall(self, frame):
        self.add("F", self.start + frame * TQ + 4 * MS)

    def close(self, frame, restore=None, b5=0):
        self.end(self.start + frame * TQ + 500 * MS, restore if restore is not None else self.last[1:5], b5)


def f03(run, mut):
    kinds = list(BASE_KINDS)
    if mut == "f3_4":
        kinds = ["h2", "v", "v", "v", "h3", "v", "v", "v", "v", "a4"]
    if mut == "f3_5":
        kinds[5] = "a5"
    if mut == "f3_6":
        kinds[4] = "h2"
    x, y = 240, 222
    frame = 0
    for n, kind in enumerate(kinds + ["lift"]):
        last_amp = 4 if mut == "f3_7" else 150
        thr = 47 if mut == "f3_8" else 40
        amps = [240, 250] + [4] * 35 + [last_amp] * 3
        skip = mut in ("f3_1", "f3_1x", "f3_1e") and n == 0
        f = frame
        for k, a in enumerate(amps):
            if skip and k == 20:
                f += 4
                if mut == "f3_1x":
                    run.stray_fall(f - 2)
                if mut == "f3_1e":
                    run.add("E", run.start + (f - 2) * TQ, "i2c")
            if mut == "f3_1w" and n == 0 and k == 20:
                f += 2
                run.start += 23 * MS
            if mut == "f3_8a" and k == len(amps) - 2:
                run.read(f, rep(3, x, y, a, thr=47))
                f += 1
                continue
            run.read(f, rep(3, x, y, a, thr=thr))
            f += 1
        f += 2
        run.read(f, rep(3, x, y, last_amp, thr=thr))
        f += 2 if (mut == "f3_2" and n == 0) else 1
        run.read(f, rep(0, x, y, last_amp, thr=thr))
        ev = f
        if kind == "h2":
            frame = ev + 2
        elif kind == "h3":
            frame = ev + 3
        elif kind == "a4":
            frame = ev + 4
        elif kind == "a5":
            frame = ev + 5
        elif kind == "v":
            c0 = ev + (1 if mut == "f3_3" and n == 5 else 2)
            run.read(c0, rep(0, 0, 0, 0, points=0, b14=run.last[1:5]))
            frame = c0 + 3
        else:
            run.read(ev + 2, rep(0, 0, 0, 0, points=0, b14=run.last[1:5]))
            return ev + 2


def holdmap(t, mut):
    v = [0] * 104
    for k in range(5):
        if 3 + 13 * k <= t < 13 + 13 * k:
            if k == 0 or (k == 3 and mut == "f1_3"):
                v[5 * 8 + 3] = 100
            elif k == 3 and mut == "f1_3m":
                for i, d in ((5 * 8 + 3, 100), (5 * 8 + 4, 60), (6 * 8 + 3, 60), (6 * 8 + 4, 60)):
                    v[i] = d
            elif k == 3 and not (mut == "f1_3s" and int(t * 10) % 2):
                for i in (5 * 8 + 3, 5 * 8 + 4, 6 * 8 + 3, 6 * 8 + 4):
                    v[i] = 60
    return v


def dump_hex(mode, t, mut):
    if mode == "1":
        b = bytearray([180] * 104 + [0] * 166)
    else:
        v = holdmap(t, mut)
        b = bytearray([x & 0xFF for x in v] + [(x >> 8) & 0xFF for x in v] + [0] * 62)
    b[211] = 46
    return b.hex()


class Rec15(Run):
    def __init__(self, t0, sched, b14):
        super().__init__(t0, sched, b14)
        self.t = t0 + 1000 * MS
        self.counter = 18

    def dump(self, mode, mut, step=3, late_ms=0.014):
        rs = self.t
        fall = rs + 25 * MS
        self.add("K", rs - 20 * MS, "d10a" if mode == "1" else "d10d", "sent")
        self.add("R", rs)
        self.add("F", fall)
        self.add("P", mode, rs, rs + 400000, fall - int(late_ms * MS), fall, 270,
                 dump_hex(mode, (rs - self.t0) / 1e9, mut))
        self.add("V", fall + 300000, "stopmodel", mode)
        self.add("C", fall + 310000, fall + 1900000, self.counter, "ok", "02", self.counter - 1)
        self.counter += step
        self.t += 57 * MS

    def snapshot(self, rf_ms, counter):
        fall = self.t
        self.add("K", fall - 40 * MS, "d10a", "sent")
        self.add("F", fall)
        self.add("K", fall + 150000, "d10c", "sent")
        r = fall + int(rf_ms * MS)
        self.add("R", r)
        b = bytearray(152)
        b[104:111] = bytes([0xB4, 0, 0x40, 0x0A, 0x0C, 0x15, 3])
        b[112:115] = bytes([4, 0x14, 6])
        self.add("F", r + 14 * MS)
        self.add("P", 4, r, r + 300000, r + 14 * MS - 14000, r + 14 * MS, 152, b.hex())
        self.add("C", r + 15 * MS, r + 16 * MS, counter, "ok", "02", counter - 1)
        self.counter = counter + 3
        self.t = r + 60 * MS


def record15(t0, b14, seconds, mut, item, bad_counter=False, restore=None):
    run = Rec15(t0, "15", b14)
    n = 0
    while (run.t - run.t0) / 1e9 < seconds:
        step = 4 if (bad_counter and n == 7) else 3
        late = 1.3 if (mut == "sim3" and item == "F07" and n == 9) else 0.014
        run.dump("1" if n % 2 == 0 else "5", mut, step, late)
        n += 1
    run.end(run.t + 100 * MS, restore if restore is not None else b14)
    return run


def record415(t0, b14, mut):
    run = Rec15(t0, "415", b14)
    run.snapshot(12.0 if mut == "sim4" else 6.33, 22)
    for n in range(40):
        run.dump("1" if n % 2 == 0 else "5", mut)
    run.snapshot(7.14, 591)
    run.end(run.t + 100 * MS, b14)
    return run


def mode0_hold(t0, b14, frames, rf):
    run = Mode0(t0, b14, rf)
    for f in range(frames):
        run.read(f, rep(3, 210, 203, 90))
    run.read(frames + 3, rep(3, 210, 203, 90))
    run.read(frames + 4, rep(0, 210, 203, 90))
    run.read(frames + 6, rep(0, 0, 0, 0, points=0, b14=run.last[1:5]))
    return run


def save(root, name, batch, run):
    d = os.path.join(root, "runs", name)
    os.makedirs(os.path.join(d, "out"), exist_ok=True)
    with open(os.path.join(d, "batch"), "w") as fh:
        fh.write(batch + "\n")
    with open(os.path.join(d, "out", "1-1.txt"), "w") as fh:
        fh.write("\n".join(run.lines) + "\n")


def session(root, mut):
    os.makedirs(root, exist_ok=True)
    b14 = bytes([0x8F, 0x09, 0x42, 0x23])
    t = 10 ** 12
    f03run = Mode0(t, b14)
    last = f03(f03run, mut)
    f03run.close(last, restore=bytes([1, 2, 3, 4]) if mut == "sim5b" else None)
    save(root, "F03-100000", "record 0 100 0 none", f03run)
    f05 = mode0_hold(t + 200 * 10 ** 9, f03run.last[1:5], 300, 0.57)
    f05.close(306, b5=1 if mut == "sim5a" else 0)
    save(root, "F05-100500", "record 0 70 0 none", f05)
    f06 = mode0_hold(t + 300 * 10 ** 9, f05.last[1:5], 300, 0.70 if mut == "sim1" else 0.57)
    f06.close(306)
    save(root, "F06-101000", "record 0 70 0 none", f06)
    save(root, "F04-101500", "record 15 70 2000 late",
         record15(t + 400 * 10 ** 9, b14, 5, mut, "F04", bad_counter=True))
    save(root, "F04-102000", "record 15 70 2000 late",
         record15(t + 500 * 10 ** 9, b14, 70, mut, "F04",
                  restore=bytes([1, 2, 3, 4]) if mut == "sim5c" else None))
    save(root, "F07-102500", "record 15 70 2000 late",
         record15(t + 600 * 10 ** 9, b14, 70, mut, "F07", bad_counter=mut == "sim2"))
    save(root, "F15-103000", "at 1 record 415 25 2000 late", record415(t + 700 * 10 ** 9, b14, mut))
    with open(os.path.join(root, "summary.txt"), "w") as fh:
        fh.write("session synthetic\nF03  pass      F03-100000 pass\nF04  pass      F04-101500 redo, "
                 "F04-102000 pass\nF05  pass      F05-100500 pass\nF06  pass      F06-101000 pass\n"
                 "F07  pass      F07-102500 pass\nF15  pass      F15-103000 pass\n")


out = sys.argv[1]
with open(os.path.join(out, "flash.bin"), "wb") as fh:
    fh.write(flash())
for mut in sys.argv[2:]:
    session(os.path.join(out, mut), mut)
EOF

MUTANTS="base f1_3 f1_3m f1_3s f3_1 f3_1w f3_1x f3_1e f3_2 f3_3 f3_4 f3_5 f3_6 f3_7 f3_8 f3_8a sim1 sim2 sim3 sim4 sim5a sim5b sim5c"
python3 "$OUT/gen.py" "$OUT" $MUTANTS || exit 1

for m in $MUTANTS; do
	python3 "$HERE/score_batch_f2.py" "$OUT/$m" --signal "$OUT/signal.json" --sim "$OUT/sim.json" \
		--image "$OUT/flash.bin" --json "$OUT/$m.json" >"$OUT/$m.out" 2>&1 || { echo "FAIL $m: scorer error"; cat "$OUT/$m.out"; fail=1; }
done

check() {
	local name=$1 pattern=$2 file=$3
	if grep -qE -- "$pattern" "$OUT/$file.out"; then
		echo "ok   $name"
	else
		echo "FAIL $name"
		cat "$OUT/$file.out"
		fail=1
	fi
}

check "accepted run is the second F04" 'F04=F04-102000' base
check "F1-3 hit: corner hold by measured centroid has no candidate" '^P-F1-3 \| hold 1: centroid 210,203, node centre, 0 of .*hold 4: centroid 240,222, four-node corner, [0-9]+ of [0-9]+ dumps .*T1 class share 0\.000, T4 class share 1\.000, T4 - T1 \+1\.000 \| hit$' base
check "F3-1 hit" '^P-F3-1 \| 11 contacts, 0 excluded.*steps above 3: 0 .* \| hit$' base
check "F3-2 hit" '^P-F3-2 \| 11 event-0 reads; 0 without .*11 match \(3, 1\); violations .*: 0 .* \| hit$' base
check "F3-3 hit" '^P-F3-3 \| 10 dropouts, 4 with a count-0 read .*\[\(2, 4\)\] \| hit$' base
check "F3-4 hit" '^P-F3-4 \| .*share 0\.500; v6 names no fit data.* \| hit$' base
check "F3-5 hit" '^P-F3-5 \| .*share 0\.100; v6 names no fit data.* \| hit$' base
check "F3-6 hit" '^P-F3-6 \| .*n3 / \(n2 \+ n3\) 0\.200;.* \| hit$' base
check "F3-7 hit through the unwrap" '^P-F3-7 \| 10 dropouts, 10 at a four-node corner.*in 10 of 10 \(share 1\.000\).* \| hit$' base
check "F3-8 hit" '^P-F3-8 \| .*before 10 of 10 \(share 1\.000\).* \| hit$' base
check "SIM-F-1 hit" '^SIM-F-1 \| F05 median 0\.570 .* \| F05: hit; F06: hit$' base
check "SIM-F-2 hit on the accepted run" '^SIM-F-2 \| .* \| F04: hit; F07: hit; F15: hit$' base
check "SIM-F-3 hit" '^SIM-F-3 \| every run \(F04-101500 F04-102000 F07-102500 F15-103000\).*outside 0; .* \| S2: hit$' base
check "SIM-F-4 hit" '^SIM-F-4 \| 2 of 2 .*start: 6\.330 ms .*counter 22 even.*end: 7\.140 ms .*counter 591 odd.* \| bytes: hit; start: hit; end: hit$' base
check "SIM-F-5 hit" '^SIM-F-5 \| .* \| \(a\) S2\+RK: hit; \(b\) report buffer: hit; \(c\) RK: hit$' base

check "mutant F1-3: hold aimed at the corner lands on a node centre" '^P-F1-3 \| .*hold 4: centroid 210,203, node centre.*by planned target T4 - T1 \+0\.000.*no T4-class hold by measured centroid \| not measured$' f1_3
check "mutant F1-3: corner hold with a candidate" '^P-F1-3 \| .*hold 4: centroid [0-9]+,[0-9]+, four-node corner, 0 of .*T4 - T1 \+0\.000 \| miss$' f1_3m
check "mutant F1-3: corner centroid in under 70 % of dumps" '^P-F1-3 \| .*hold 4: centroid in [0-9]+ of [0-9]+ dumps, below 70 %, not counted.* \| not measured$' f1_3s
check "mutant F3-1: step 5 inside a contact" '^P-F3-1 \| .*steps above 3: 1 \[\(5, 1\)\].* \| miss$' f3_1
check "mutant F3-1: counter step 3 with dt just outside the window" '^P-F3-1 \| .*steps above 3: 1 \[\(4, 1\)\]; of them with counter difference <= 3 and dt above the step-3 window \(<= 48\.16 ms\): 1 \(dt 50\.24-50\.24 ms\).* \| miss$' f3_1w
check "mutant F3-1 excluded by an E line" '^P-F3-1 \| 11 contacts, 1 excluded .*steps above 3: 0 .* \| hit$' f3_1e
check "mutant F3-1 excluded by a fall without D" '^P-F3-1 \| 11 contacts, 1 excluded .*steps above 3: 0 .* \| hit$' f3_1x
check "mutant F3-2: event-0 two frames late" '^P-F3-2 \| .*10 match \(3, 1\); violations .*: 1 \[\(\(3, 2\), 1\)\] \| miss$' f3_2
check "mutant F3-3: count-0 one frame after" '^P-F3-3 \| .*\(1, 1\).* \| miss$' f3_3
check "mutant F3-4: hidden share 0.2" '^P-F3-4 \| .*share 0\.200; v6 names no fit data.* \| miss$' f3_4
check "mutant F3-5: ambiguous share 0.2" '^P-F3-5 \| .*share 0\.200; v6 names no fit data.* \| miss$' f3_5
check "mutant F3-6: no step 3" '^P-F3-6 \| .*n3 / \(n2 \+ n3\) 0\.000;.* \| miss$' f3_6
check "mutant F3-7: amplitude stays" '^P-F3-7 \| .*in 0 of 10 .* \| miss$' f3_7
check "mutant F3-8: detect_thr 47" '^P-F3-8 \| .*before 0 of 10 .*at least one of 3 in the band 0\.000 \| miss$' f3_8
check "mutant F3-8: one of three at 47" '^P-F3-8 \| .*before 0 of 10 .*\[40, 47, 40\].*at least one of 3 in the band 1\.000 \| miss$' f3_8a
check "mutant SIM-F-1: R to F 0.70 ms in F06" '^SIM-F-1 \| .*F06 median 0\.700 .* \| F05: hit; F06: miss$' sim1
check "mutant SIM-F-2: one step 4 in F07" '^SIM-F-2 \| .* \| F04: hit; F07: miss; F15: hit$' sim2
check "mutant SIM-F-3: one fall 1.3 ms after read_end" '^SIM-F-3 \| .*outside 1; .* \| S2: miss$' sim3
check "mutant SIM-F-4: start snapshot 12 ms" '^SIM-F-4 \| .* \| bytes: hit; start: miss; end: hit$' sim4
check "mutant SIM-F-5a: byte 5 set" '^SIM-F-5 \| .* \| \(a\) S2\+RK: miss; \(b\) report buffer: hit; \(c\) RK: hit$' sim5a
check "mutant SIM-F-5b: restore D differs after F03" '^SIM-F-5 \| .* \| \(a\) S2\+RK: hit; \(b\) report buffer: miss; \(c\) RK: hit$' sim5b
check "mutant SIM-F-5c: restore D differs in F04" '^SIM-F-5 \| .* \| \(a\) S2\+RK: hit; \(b\) report buffer: hit; \(c\) RK: miss$' sim5c

for m in $MUTANTS; do
	[ "$m" = base ] && continue
	n=$(diff <(cut -d'|' -f1,3 "$OUT/base.out") <(cut -d'|' -f1,3 "$OUT/$m.out") | grep -c '^>')
	case $m in f3_1x | f3_1e) want=0 ;; *) want=1 ;; esac
	if [ "$n" -eq "$want" ]; then
		echo "ok   $m changes $n outcome line(s)"
	else
		echo "FAIL $m changes $n outcome lines (want $want)"
		diff <(cut -d'|' -f1,3 "$OUT/base.out") <(cut -d'|' -f1,3 "$OUT/$m.out")
		fail=1
	fi
done

exit $fail

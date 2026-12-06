#!/bin/bash
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/../.." && pwd)
OUT=${OUT:-$REPO/out/touchfw-score-i-test}
FAKE_FLAGS=(-Dioctl=fake_ioctl -Dopen=fake_open -Dclock_gettime=fake_clock_gettime -Dnanosleep=fake_nanosleep
	-Dusleep=fake_usleep -Daccess=fake_access -Dmain=cstfw_main)
CFLAGS=(-O2 -Wall -Wextra -Werror -I"$HERE/fake-include")
mkdir -p "$OUT"
clang "${CFLAGS[@]}" -c "$HERE/fakebus.c" -o "$OUT/fakebus.o" || exit 1
clang "${CFLAGS[@]}" -DCSTFW_RECORD_ONLY "${FAKE_FLAGS[@]}" -c "$REPO/tools/touchfw/cstfw.c" -o "$OUT/cstfw.o" || exit 1
clang -o "$OUT/fake" "$OUT/cstfw.o" "$OUT/fakebus.o" || exit 1

cat >"$OUT/sim.json" <<'EOF'
{"entries": [
 {"id": "SIM-U4-3", "tolerance_ms": [6.6, 8.0]},
 {"id": "SIM-U4-9a", "tolerance_ms": [24.8, 26.2]},
 {"id": "SIM-U4-9b", "tolerance_ms": [30.7, 32.2]},
 {"id": "SIM-U4-9c", "tolerance_ms": [30.7, 32.2]},
 {"id": "SIM-U4-10", "tolerance_ms": [-0.2, 1.1]}]}
EOF
cat >"$OUT/sim5.json" <<'EOF'
{"entries": [
 {"id": "SIM-U5-3", "tolerance_ms": [3.0, 4.0], "tolerance_ms_odd": [40.0, 41.5]},
 {"id": "SIM-U5-9a", "tolerance_ms": [24.8, 26.2]},
 {"id": "SIM-U5-9b", "tolerance_ms": [30.7, 32.2]},
 {"id": "SIM-U5-9c", "tolerance_ms": [30.7, 32.2]},
 {"id": "SIM-U5-10", "tolerance_ms": [-0.2, 1.1]}]}
EOF
cat >"$OUT/sim6.json" <<'EOF'
{"entries": [
 {"id": "SIM-U5-2", "value": "fixed"},
 {"id": "SIM-U5-2b", "value": "equal"},
 {"id": "SIM-U5-3", "tolerance_ms": [3.0, 4.0], "tolerance_ms_odd": [40.0, 41.5]},
 {"id": "SIM-U5-9a", "tolerance_ms": [24.8, 26.2]},
 {"id": "SIM-U5-9b", "tolerance_ms": [30.7, 32.2]},
 {"id": "SIM-U5-9c", "tolerance_ms": [30.7, 32.2]},
 {"id": "SIM-U5-13a", "tolerance_ms": [30.9, 31.1]},
 {"id": "SIM-U5-13b", "tolerance_ms": [31.7, 31.9]},
 {"id": "SIM-U5-13c", "tolerance_ms": [30.9, 31.1]},
 {"id": "SIM-U5-13d", "tolerance_ms": [30.9, 31.1]},
 {"id": "SIM-U5-14", "cut_ms": {"below": 31.4, "from": 31.4}, "min_share": 0.99},
 {"id": "SIM-U5-10", "tolerance_ms": [-0.2, 1.1]}]}
EOF
cat >"$OUT/signal.json" <<'EOF'
{"entries": [{"id": "P-R2-1", "data": "R2 idle"}, {"id": "P-R3-1", "data": "R3 mode-0"}]}
EOF

tool() {
	local cfg=$1 out=$2
	shift 2
	FAKEBUS="$cfg" FAKEBUS_LOG=/dev/null "$OUT/fake" "$@" >"$out" 2>&1
}

batch() {
	local d=$OUT/$1 c1=${2:-div=0} c15=${3:-div=0}
	rm -rf "$d"
	mkdir -p "$d/out"
	printf '%s\n' "reset" "record 1 10 20 late" "record 15 10 12 late" "reset" >"$d/batch"
	tool div=0 "$d/out/1-1.txt" reset
	r1=$?
	tool "$c1" "$d/out/2-1.txt" record 1 10 20 late
	r2=$?
	tool div=0 "$d/out/2-1-restore0.txt" restore
	tool "$c15" "$d/out/3-1.txt" record 15 10 12 late
	r3=$?
	tool div=0 "$d/out/3-1-restore0.txt" restore
	tool div=0 "$d/out/4-1.txt" reset
	r4=$?
	{
		echo "3 item 1 try 1 rc $r1: reset"
		echo "9 item 2 try 1 rc $r2: record 1 10 20 late"
		echo "22 item 3 try 1 rc $r3: record 15 10 12 late"
		echo "25 item 4 try 1 rc $r4: reset"
	} >"$d/guard.log"
}

FAILS=0
score() {
	python3 -I -B "$HERE/score_batch_i.py" "$OUT/$1" --sim "$OUT/${SIM:-sim.json}" --signal "$OUT/signal.json"
}
expect() {
	local name=$1 id=$2 want=$3 got
	got=$(score "$name" 2>&1 | grep "^$id |")
	if echo "$got" | grep -q -- "$want"; then
		echo "ok   $name: $id has '$want'"
	else
		echo "FAIL $name: $id wanted '$want'"
		echo "$got"
		FAILS=$((FAILS + 1))
	fi
}

s2ok() {
	local d=$OUT/$1 k=${2:-2000000} f
	batch "$1"
	for f in "$d/out/2-1.txt" "$d/out/3-1.txt"; do
		awk -v k="$k" '$1 == "F" { $2 = $2 - 33065000 + 20000 }
			$1 == "P" && NF >= 8 { if (prev) $3 = prev + 31000000; prev = $5; $6 = $5 + 20000 }
			$1 == "K" && $3 == "d10c" { $2 = prev + k }
			$1 == "C" { nc++; if (nc > 6) $4 = $4 + 200 }
			{ print }' "$f" >"$f.tmp"
		mv "$f.tmp" "$f"
	done
}

batch base
score base | cut -c1-160
expect base SIM-U4-1 "S2+RK: hit"
expect base SIM-U4-4 "S2+RK: hit"
expect base SIM-U4-5 "S2+RK: hit"
expect base SIM-U4-8 "S2+RK: hit"
expect base SIM-U4-10 "missing 0"
expect base SIM-U4-11 "S2+RK: hit"
expect base SIM-U4-12 "S2+RK: hit"
expect base "SIM-U4 S2" "refuted by SIM-U4-10, SIM-U4-9a I-1"
expect base "P-R3-1" "not measured"

batch shift div=0 div=0,stop=1
expect shift SIM-U4-11 "S2+RK: miss"
expect shift "SIM-U4 S2" "refuted by SIM-U4-11"

batch rc
sed -i '' 's/item 3 try 1 rc 0/item 3 try 1 rc 1/' "$OUT/rc/guard.log"
expect rc SIM-U4-12 "I-15=1"
expect rc SIM-U4-12 "S2+RK: miss"

batch norc
sed -i '' '/item 2 try 1 rc/d' "$OUT/norc/guard.log"
expect norc SIM-U4-12 "I-1=none"
expect norc SIM-U4-12 "S2+RK: miss"

batch nofall
awk '$1 == "P" && $2 == "1" && !done { $6 = 0; done = 1 } { print }' "$OUT/nofall/out/2-1.txt" >"$OUT/nofall.tmp"
mv "$OUT/nofall.tmp" "$OUT/nofall/out/2-1.txt"
expect nofall SIM-U4-10 "missing 1"
expect nofall SIM-U4-10 "S2+RK: miss"
expect nofall "SIM-U4 S2" "refuted by SIM-U4-10"

s2ok s2ok
expect s2ok "SIM-U4 S2" "S2: not refuted"
expect s2ok "SIM-U4 RK" "RK: not refuted"
expect s2ok SIM-U4-3 "I-1: miss; I-15: miss"
expect s2ok SIM-U4-9a "I-1: miss"
expect s2ok SIM-U4-9b "I-1: hit; I-15: hit"
expect s2ok SIM-U4-9c "I-1: hit; I-15: hit"
expect s2ok "SIM-U4 time model" "SIM-U4-3 I-1, SIM-U4-3 I-15, SIM-U4-9a I-1, SIM-U4-9a I-15"

s2ok s2ok_latek 10000000
expect s2ok_latek SIM-U4-3 "I-1: reported, not scored (late K d10c)"
expect s2ok_latek "SIM-U4 time model" "bound: SIM-U4-9a I-1, SIM-U4-9a I-15 |"

s2ok s2ok_nok
sed -i '' '/ d10c sent/d' "$OUT/s2ok_nok/out/2-1.txt"
expect s2ok_nok SIM-U4-3 "I-1: miss (no K d10c)"
expect s2ok_nok "SIM-U4 S2" "S2: not refuted"

s2ok s2ok_noend
sed -i '' '/ end count /,$d' "$OUT/s2ok_noend/out/2-1.txt"
expect s2ok_noend SIM-U4-11 "S2+RK: miss (missing data)"
expect s2ok_noend SIM-U4-12 "I-1=none"
expect s2ok_noend "SIM-U4 S2" "S2: not decided"

s2ok s2ok_norun
rm "$OUT/s2ok_norun/out/3-1.txt"
expect s2ok_norun SIM-U4-11 "S2+RK: miss (missing data)"
expect s2ok_norun "SIM-U4 S2" "I-15 run missing"
expect s2ok_norun "SIM-U4 time model" "bound: SIM-U4-3 I-1, SIM-U4-3 I-15, SIM-U4-9a I-1, SIM-U4-9a I-15, SIM-U4-9b I-15, SIM-U4-9c I-15 |"

s2ok s2ok_empty
: >"$OUT/s2ok_empty/out/2-1.txt"
: >"$OUT/s2ok_empty/out/3-1.txt"
expect s2ok_empty SIM-U4-10 "S2+RK: miss (missing data)"
expect s2ok_empty "SIM-U4 S2" "S2: not decided"

s2ok s2ok_noc
awk '$1 == "C" { nc++; if (nc == 4) next } { print }' "$OUT/s2ok_noc/out/2-1.txt" >"$OUT/noc.tmp"
mv "$OUT/noc.tmp" "$OUT/s2ok_noc/out/2-1.txt"
expect s2ok_noc SIM-U4-8 "pairs without a counter 2"
expect s2ok_noc SIM-U4-9a "I-1: miss (1 gaps without a counter)"
expect s2ok_noc SIM-U4-9c "I-1: hit"
expect s2ok_noc "SIM-U4 S2" "S2: not decided"

s2ok s2ok_retry
cp "$OUT/s2ok_retry/out/3-1.txt" "$OUT/s2ok_retry/out/3-2.txt"
sed -i '' 's/ shift1=0 / shift1=1 /' "$OUT/s2ok_retry/out/3-1.txt"
sed -i '' 's/item 3 try 1 rc 0/item 3 try 1 rc 3/' "$OUT/s2ok_retry/guard.log"
echo "23 item 3 try 2 rc 0: record 15 10 12 late" >>"$OUT/s2ok_retry/guard.log"
expect s2ok_retry SIM-U4-11 "in 3 tries"
expect s2ok_retry "SIM-U4 S2" "refuted by SIM-U4-11"
expect s2ok_retry SIM-U4-12 "earlier tries 1"

SIM=sim5.json expect s2ok SIM-U5-3 "counter 281 odd"
SIM=sim5.json expect s2ok SIM-U5-3 "I-1: hit; I-15: hit"
SIM=sim5.json expect s2ok "SIM-U5 S2" "S2: not refuted"
SIM=sim5.json expect s2ok "SIM-U5 time model" "bound: SIM-U5-9a I-1, SIM-U5-9a I-15 |"

s2ok s2ok_even
s2ok s2ok_p4noc
for f in "$OUT/s2ok_even/out/2-1.txt" "$OUT/s2ok_even/out/3-1.txt"; do
	awk '$1 == "P" && $2 == "4" { p4 = 1 } p4 && $1 == "C" { $4 = $4 + 1; p4 = 0 } { print }' "$f" >"$f.tmp"
	mv "$f.tmp" "$f"
done
awk '$1 == "P" && $2 == "4" { p4 = 1 } p4 && $1 == "C" { p4 = 0; next } { print }' "$OUT/s2ok_p4noc/out/2-1.txt" >"$OUT/s2ok_p4noc/out/2-1.txt.tmp"
mv "$OUT/s2ok_p4noc/out/2-1.txt.tmp" "$OUT/s2ok_p4noc/out/2-1.txt"
SIM=sim5.json expect s2ok_even SIM-U5-3 "counter 282 even"
SIM=sim5.json expect s2ok_even SIM-U5-3 "I-1: miss; I-15: miss"
SIM=sim5.json expect s2ok_p4noc SIM-U5-3 "I-1: miss (no counter after the P 4 line); I-15: hit"
expect s2ok_p4noc SIM-U4-3 "I-1: miss; I-15: miss"
SIM=sim5.json expect s2ok_p4noc "SIM-U5 time model" "bound: SIM-U5-3 I-1,"

s2ok s2par
for f in "$OUT/s2par/out/2-1.txt" "$OUT/s2par/out/3-1.txt"; do
	awk 'NR == FNR { if ($1 == "P") { d = ($2 == "1" || $2 == "5") && NF >= 8; if (d) n++ }
			if ($1 == "C" && d && !(n in odd)) odd[n] = $4 % 2
			next }
		$1 == "P" && ($2 == "1" || $2 == "5") && NF >= 8 { m++; if (m > 1 && odd[m]) $3 = $3 + 800000 }
		{ print }' "$f" "$f" >"$f.tmp"
	mv "$f.tmp" "$f"
done
s2ok s2par_noc
cp "$OUT/s2par/out/2-1.txt" "$OUT/s2par_noc/out/2-1.txt"
cp "$OUT/s2par/out/3-1.txt" "$OUT/s2par_noc/out/3-1.txt"
awk '$1 == "C" && ++n == 4 { next } { print }' "$OUT/s2par_noc/out/2-1.txt" >"$OUT/s2par_noc/out/2-1.txt.tmp"
mv "$OUT/s2par_noc/out/2-1.txt.tmp" "$OUT/s2par_noc/out/2-1.txt"
SIM=sim6.json expect s2par SIM-U5-13a "I-1: hit; I-15: hit"
SIM=sim6.json expect s2par SIM-U5-13b "I-1 median 31.800"
SIM=sim6.json expect s2par SIM-U5-13b "I-1: hit; I-15: hit"
SIM=sim6.json expect s2par SIM-U5-13c "I-1: hit; I-15: hit"
SIM=sim6.json expect s2par SIM-U5-13d "I-1: miss; I-15: miss"
SIM=sim6.json expect s2par SIM-U5-14 "share 1.0000"
SIM=sim6.json expect s2par SIM-U5-14 "I-1: hit; I-15: hit"
SIM=sim6.json expect s2par "SIM-U5 time model" "SIM-U5-13d I-1, SIM-U5-13d I-15 |"
SIM=sim6.json expect s2ok SIM-U5-14 "I-1: miss; I-15: miss"
SIM=sim6.json expect s2ok "SIM-U5 time model" "SIM-U5-14 I-1, SIM-U5-14 I-15 |"
SIM=sim6.json expect s2par_noc SIM-U5-13a "I-1: miss (2 gaps without a counter)"
SIM=sim6.json expect s2par_noc SIM-U5-14 "I-1: miss (2 gaps without a counter); I-15: hit"
SIM=sim6.json expect s2ok SIM-U5-2 "S2+RK: hit"
SIM=sim6.json expect s2ok SIM-U5-2b "0 of 2 snapshots"
if SIM=sim5.json score s2par | grep -q "^SIM-U5-1[34]"; then
	echo "FAIL s2par: SIM-U5-13/14 lines without entries"
	FAILS=$((FAILS + 1))
else
	echo "ok   s2par: no SIM-U5-13/14 lines without entries"
fi

batch twice
printf '%s\n' "reset" "record 1 10 20 late" "record 1 10 20 late" "reset" >"$OUT/twice/batch"
if score twice 2>&1 | grep -q "more than one I-1 item"; then
	echo "ok   twice: two I-1 items refused"
else
	echo "FAIL twice: two I-1 items were not refused"
	FAILS=$((FAILS + 1))
fi

python3 -I -B - "$OUT/signal5.json" <<'EOF'
import json, sys
a = [round((180 if i < 64 else 165) - 35.9 * 5, 1) for i in range(104)]
json.dump({"version": 5, "definitions": {"R2 node offsets": {"a": a}, "R2 modal codes": {"comp": [5] * 104},
                                         "R2 comp step": {"delta": 35.9}},
           "entries": [{"id": i} for i in ("P-R2-1a", "P-R2-1b", "P-R2-1c", "P-R2-2", "P-R3-1")]},
          open(sys.argv[1], "w"))
EOF

v5data() {
	python3 -I -B - "$@" <<'EOF'
import sys
path, low, flip, flipval = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), int(sys.argv[4])
high = int(sys.argv[5]) if len(sys.argv) > 5 else 180
vals = [high if i < 64 else low for i in range(104)]
comp = [5] * 104
if flip >= 0:
    comp[flip], vals[flip] = 6, flipval
out = []
for line in open(path).read().splitlines():
    f = line.split()
    if f and f[0] == "P" and len(f) >= 8 and f[1] in "14":
        b = bytes.fromhex(f[7])
        f[7] = (bytes(vals if f[1] == "1" else comp) + b[104:]).hex()
        line = " ".join(f)
    out.append(line)
open(path, "w").write("\n".join(out) + "\n")
EOF
}

v5batch() {
	local name=$1
	shift
	batch "$name"
	v5data "$OUT/$name/out/2-1.txt" "$@"
	v5data "$OUT/$name/out/3-1.txt" 165 -1 0
}

score5() {
	python3 -I -B "$HERE/score_batch_i.py" "$OUT/$1" --sim "$OUT/sim.json" --signal "$OUT/signal5.json"
}
expect5() {
	local name=$1 id=$2 want=$3 got
	got=$(score5 "$name" 2>&1 | grep "^$id |")
	if echo "$got" | grep -q -- "$want"; then
		echo "ok   $name: $id has '$want'"
	else
		echo "FAIL $name: $id wanted '$want'"
		echo "$got"
		FAILS=$((FAILS + 1))
	fi
}

v5batch v5ok 165 -1 0
expect5 v5ok P-R2-1a "share 156..201 1.000 (means 165.0..180.0): hit; I-15 .*: hit | hit$"
expect5 v5ok P-R2-1b "I-1 share |r|<=4 1.000, max |r| 0.00; 0 nodes off the modal code (clause not measured): hit"
expect5 v5ok P-R2-1b "| hit$"
expect5 v5ok P-R2-1c "share 175..205 0.615: hit; I-15 .*| hit$"
expect5 v5ok "P-R3-1" "not measured"
if score5 v5ok | grep -q "^P-R2-1 |"; then
	echo "FAIL v5ok: v4 P-R2-1 scored with a v5 signal file"
	FAILS=$((FAILS + 1))
else
	echo "ok   v5ok: no v4 P-R2-1 line with a v5 signal file"
fi
if score v5ok | grep -q "^P-R2-1[abc] |"; then
	echo "FAIL v5ok: v5 entries scored with a v4 signal file"
	FAILS=$((FAILS + 1))
else
	echo "ok   v5ok: no v5 lines with a v4 signal file"
fi

v5batch v5flip 165 64 201
expect5 v5flip P-R2-1b "I-1 share |r|<=4 1.000, max |r| 0.10; 1 nodes off the modal code, max |r| 0.10: hit"
expect5 v5flip P-R2-1b "| hit$"

v5batch v5stuck 165 64 165
expect5 v5stuck P-R2-1b "I-1 share |r|<=4 0.990, max |r| 35.90; 1 nodes off the modal code, max |r| 35.90: miss"
expect5 v5stuck P-R2-1b "| miss$"
expect5 v5stuck P-R2-1a "| hit$"

v5batch v5low 150 -1 0
expect5 v5low P-R2-1a "I-1 .*share 156..201 0.615 (means 150.0..180.0): miss"
expect5 v5low P-R2-1a "| miss$"
expect5 v5low P-R2-1b "I-1 share |r|<=4 0.615, max |r| 15.00"

v5batch v5flat 180 -1 0
expect5 v5flat P-R2-1c "I-1 [0-9]* dumps, share 175..205 1.000: miss"

v5batch v5nosnap 165 -1 0
awk '!($1 == "P" && $2 == "4")' "$OUT/v5nosnap/out/3-1.txt" >"$OUT/v5nosnap.tmp"
mv "$OUT/v5nosnap.tmp" "$OUT/v5nosnap/out/3-1.txt"
expect5 v5nosnap P-R2-1b "I-15 no end snapshot: not measured | hit (decided on I-1; I-15 not measured)$"

v5batch v5late 165 -1 0
awk '$1 == "P" && $2 == "4" { held = $0; next } { print } / end count / { print held }' "$OUT/v5late/out/2-1.txt" >"$OUT/v5late.tmp"
mv "$OUT/v5late.tmp" "$OUT/v5late/out/2-1.txt"
expect5 v5late P-R2-1b "I-1 no end snapshot: not measured"

v5batch v5norun 165 -1 0
rm "$OUT/v5norun/out/3-1.txt"
expect5 v5norun P-R2-1a "I-15 no item: not measured | hit (decided on I-1; I-15 not measured)$"

v5batch v5none 165 -1 0
rm "$OUT/v5none/out/2-1.txt" "$OUT/v5none/out/3-1.txt"
expect5 v5none P-R2-1b "| not measured$"

python3 -I -B - "$OUT/signal5.json" "$OUT/signal6.json" <<'EOF'
import json, sys
d = json.load(open(sys.argv[1]))
d["version"] = 6
d["definitions"]["R2 common mode"] = {"tolerance": 3}
d["entries"] = [{"id": i} for i in ("P-R2-1a", "P-R2-1d", "P-R2-1c", "P-R2-2", "P-R3-1")]
json.dump(d, open(sys.argv[2], "w"))
EOF

expect6() {
	local name=$1 id=$2 want=$3 got
	got=$(python3 -I -B "$HERE/score_batch_i.py" "$OUT/$name" --sim "$OUT/sim.json" --signal "$OUT/signal6.json" 2>&1 | grep "^$id |")
	if echo "$got" | grep -q -- "$want"; then
		echo "ok   $name: v6 $id has '$want'"
	else
		echo "FAIL $name: v6 $id wanted '$want'"
		echo "$got"
		FAILS=$((FAILS + 1))
	fi
}

v5batch v6shift 171 -1 0 186
expect5 v6shift P-R2-1b "I-1 share |r|<=4 0.000, max |r| 6.00"
expect6 v6shift P-R2-1d "I-1 c +6.00; share |r|<=3 1.000, max |r| 0.00; 0 nodes off the modal code (clause not measured): hit"
expect6 v6shift P-R2-1d "| hit$"
expect6 v5ok P-R2-1d "I-15 c +0.00; share |r|<=3 1.000"
expect6 v5stuck P-R2-1d "I-1 c +0.00; share |r|<=3 0.990, max |r| 35.90; 1 nodes off the modal code, max |r| 35.90: miss"
expect6 v5nosnap P-R2-1d "I-15 no end snapshot: not measured | hit (decided on I-1; I-15 not measured)$"
if score5 v6shift | grep -q "^P-R2-1d |"; then
	echo "FAIL v6shift: P-R2-1d scored with a v5 signal file"
	FAILS=$((FAILS + 1))
else
	echo "ok   v6shift: no P-R2-1d line with a v5 signal file"
fi

echo "failures: $FAILS"
[ "$FAILS" = 0 ]

#!/bin/bash
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/../.." && pwd)
SRC=${CSTFW_SRC:-$REPO/tools/touchfw/cstfw.c}
OUT=${OUT:-$REPO/out/touchfw-test}
SEEDS=${SEEDS:-2000}
JOBS=${JOBS:-8}
TWIN=${TWIN_DIR:-$REPO/out/touchfw-sim/twin}
PY="python3 -I -B"
FAKE_FLAGS=(-Dioctl=fake_ioctl -Dopen=fake_open -Dclock_gettime=fake_clock_gettime -Dnanosleep=fake_nanosleep
	-Dusleep=fake_usleep -Daccess=fake_access -Dmain=cstfw_main)
CFLAGS=(-O2 -Wall -Wextra -Werror -I"$HERE/fake-include")

SCENARIOS='idle1|div=0|0|P1>=30 P4=1 shift1=0 reason=cap|record 1 3 1000 late
count|div=0|0|P1=20 P4=1 reason=count|record 1 30 20 late
capstop|div=0|0|reason=cap P4=1|record 1 2 5000 late
mode5|div=0|0|P5>=30 P1=0 P4=1|record 5 3 1000 late
alt|div=0|0|P1>=15 P5>=15 P4=1|record 15 3 1000 late
alt415|div=0|0|first=4 P4=2 P1>=15 P5>=15|record 415 3 1000 late
stop|div=0,stop=1|0|P1>=20 P5>=20 shift1>0 noframing|record 15 3 1000 late
snap_early|div=0|0|P4=1 P1=0|record 4 10 1 early
snap_late|div=0|0|P4=1 P1=0|record 4 10 1 late
snap_stop|div=0,stop=1|0|P4=1 shift1=1|record 4 10 1 late
frame4|div=2|0|frame4=yes|record 1 10 300 early
frame6|div=0|0|frame4=no|record 1 10 300 early
idle0|div=0|0|D>=2 touch=0|record 0 3 0 none
idle0t|div=0|0|D>=2 touch=0|record 0t 3 0 none
touch0|div=0,touch=1200:2000|0|touch>0|record 0 3 0 none
touch15|div=0,touch=1500:2500|0|touch>0|record 15 4 1000 late
touch1|div=0,touch=2500:3500|0|touch>0|record 1 4 1000 late
eat15|div=0,eat=3|0|eaten P1>=15 P5>=15|record 15 3 1000 late
eat4|div=0,eat=1|0|eaten P4=1|record 4 10 1 late
chipreset_boot|div=0,ureset_c=8|8|exposures=1|record 0 3 0 none
chipreset_dump|div=0,ureset_ms=1500|8|reason=chipreset|record 15 3 1000 late
stuck|div=0,stuck=1|6|reason=stuck|record 1 3 1000 late
nack|div=0,nack=20,seed=5|any|none|record 15 3 1000 late
spike|div=0,spike=30,seed=3|0|P1>=10|record 1 3 1000 late
garble|div=0,garble=1000|5|reason=framing|record 1 3 1000 late
bound|bound=1|2|untouched|record 1 3 1000 late
busy|busy=1|2|nobus|record 1 3 1000 late
restore|div=0|0|D=1|restore
reset|div=0|0|none|reset
rm_flash|div=0|2|untouched|flash x --current-checksum 0x1 --erase-and-program
rm_recover|div=0|2|untouched|flash x --recover --erase-and-program
rm_bootcheck|div=0|2|untouched|boot-check
rm_bootsum|div=0|2|untouched|boot-checksum
rm_probe|div=0|2|untouched|boot-probe 10
rm_poll|div=0|2|untouched|boot-probe poll
rm_peek|div=0|2|untouched|peek 0xd000 4
rm_watch|div=0|2|untouched|watch 20 3
rm_watchcmd|div=0|2|untouched|watch 20 3 0xd10e
rm_info|div=0|2|untouched|info
rm_word|div=0|2|untouched|foo
bad_max0|div=0|2|untouched|record 1 3 0 late
bad_max4|div=0|2|untouched|record 4 10 2 late
bad_entry0|div=0|2|untouched|record 0 3 0 early
bad_none1|div=0|2|untouched|record 1 3 10 none
bad_sched|div=0|2|untouched|record 7 3 10 late
bad_cap0|div=0|2|untouched|record 1 0 10 late
bad_cap|div=0|2|untouched|record 1 601 10 late
bad_argc|div=0|2|untouched|record 1 3 10
noreset_restore|div=0,noreset=1|4|restore=FAIL|restore
noreset_record|div=0,noreset=2|4|restore=FAIL P1>=20|record 1 8 1000 late
noreset_short|div=0,noreset=2|4|restore=FAIL|record 1 1 1000 late
noreset_stuck|div=0,noreset=2,stuck=1|4|restore=FAIL restoreC=0|record 1 3 1000 late
hang_restore|div=0,hang=1|4|restore=FAIL|restore
hang_record|div=0,hang=2|4|restore=FAIL P1>=10|record 1 3 1000 late
hang_start|div=0,hang=1|4|restore=FAIL|record 15 3 1000 late
noapp_start|div=0,noapp=1|3|reason=notapp restore=ok|record 1 3 1000 late
noapp_restore|div=0,noapp=2|4|restore=FAIL P1>=10|record 1 3 1000 late
noapp_alone|div=0,noapp=1|4|restore=FAIL|restore
nack_entry|div=0,nackmode=1|0|U=1 P1>=10|record 1 3 1000 late
nack_alt|div=0,nackmode=2|0|U=1 P1>=10 P5>=10|record 15 3 1000 late
nack_req|div=0,nackreq=2|0|U=1 P1>=10|record 1 3 1000 late
nack_ack|div=0,nackack=1|0|U=1 D>=2|record 0 3 0 none
nack_restore_ack|div=0,nackack=1|0|U=1 restore=ok|restore
start_nack|div=0,nackaddr=1|0|X=1 P1>=10|record 1 3 1000 late
start_reset|div=0,ureset_c=1|0|exposures=1 P1>=10|record 1 3 1000 late
restore_nack|div=0,nackaddr=2|4|restore=FAIL X=1 restoreC=0|restore
early_reset0|div=0,ureset_c=2|8|reason=chipreset U=1|record 0 3 0 none
early_reset15|div=0,ureset_c=2|0|U=1 P5>=10|record 15 3 1000 late
gpio_low|div=0,gpiofail=1|0|P1>=10|record 1 3 1000 late
gpio_high|div=0,gpiofail=2|0|P1>=10|record 1 3 1000 late
gpio_restore|div=0,gpiofail=4|0|restore=ok|record 1 3 1000 late
int_ack_retry|div=3,ram=1,spike=1,nackack=1,seed=293|0|U=1 P1>=10 P5>=10|record 415 3 34 late
int_spike|div=0,spike=3,touch=1220:2123,seed=313|0|P1>=5 P5>=5|record 15 2 54 early
restart_quiet|stop=1,div=1,nack=24,garble=119,ureset_ms=706,ureset_c=5,intpull=1,seed=17|4|restore=FAIL|record 4 4 1 early
sigterm|div=0,sig=15,sigat=1500|0|P1>=10 signal|record 1 3 1000 late
sighup|div=0,sig=1,sigat=1500|0|P1>=5 P5>=5 signal|record 15 3 1000 late
sigkill|div=0,sig=9,sigat=1500|137|killed|record 1 3 1000 late
sigkill_next|div=0,load=1|0|loaded D=1 restore=ok|restore'

count_lines() { grep -c "$1" "$2" || true; }

end_field() {
	local key=$1 out=$2
	grep "^T .* end " "$out" | tail -1 | tr ' ' '\n' | sed -n "s/^$key=//p"
}

check_one() {
	local name=$1 rc_want=$2 checks=$3 rc=$4 out=$5 log=$6
	local fail=""
	[ "$rc_want" = any ] || [ "$rc" = "$rc_want" ] || fail="$fail rc=$rc(want $rc_want)"
	grep -q VIOLATION "$log" 2>/dev/null && fail="$fail $(grep VIOLATION "$log" | head -2 | cut -d' ' -f2- | tr '\n' ';')"
	local labels served devs
	labels=$(grep -o '^P [0-9]' "$out" | cut -c3 | tr -d '\n')
	served=$(sed -n 's/.*modes=//p' "$log" 2>/dev/null)
	served=${served//[gu]/}
	if grep -q 'signal 9' "$log" 2>/dev/null && [ "${labels//0/}" = "${served%?}" ]; then
		served=${served%?}
	fi
	[ "${labels//0/}" = "$served" ] || fail="$fail labels=$labels/served=$served"
	for c in $checks; do
		local key op val have
		case $c in
		none) continue ;;
		eaten) grep -q '^V .* eaten' "$out" || fail="$fail no-eaten"; continue ;;
		noframing) ! grep -q '^V .* framing' "$out" || fail="$fail framing"; continue ;;
		untouched) grep -q ' bus=0 gpio=0 ' "$log" || fail="$fail touched"; continue ;;
		nobus) grep -q ' bus=0 ' "$log" || fail="$fail bus-used"; continue ;;
		signal) grep -q 'signal [0-9]* ignored' "$log" || fail="$fail signal-not-delivered"; continue ;;
		killed) grep -q 'signal 9 in mode [1-5]' "$log" || fail="$fail not-killed-in-a-dump-mode"; continue ;;
		loaded) grep -q 'state loaded: mode [1-5]' "$log" || fail="$fail no-dump-mode-state"; continue ;;
		esac
		key=${c%%[<>=]*}
		op=$(printf '%s' "$c" | sed -E 's/^[A-Za-z0-9]+([<>=]+).*/\1/')
		val=${c#*"$op"}
		case $key in
		P1) have=$(count_lines '^P 1 ' "$out") ;;
		P4) have=$(count_lines '^P 4 ' "$out") ;;
		P5) have=$(count_lines '^P 5 ' "$out") ;;
		D) have=$(count_lines '^D ' "$out") ;;
		U) have=$(count_lines '^U ' "$out") ;;
		X) have=$(count_lines '^X ' "$out") ;;
		restoreC) have=$(awk '/^Z /{n=0} /^C /{n++} END{print n+0}' "$out") ;;
		restore) have=$(grep '^T .* restore ' "$out" | tail -1 | cut -d' ' -f5) ;;
		first) have=$(grep -m1 '^P ' "$out" | cut -d' ' -f2) ;;
		reason) have=$(grep "^T .* end " "$out" | tail -1 | cut -d' ' -f5) ;;
		exposures) have=$(sed -n 's/.*exposures=\([0-9]*\).*/\1/p' "$log") ;;
		*) have=$(end_field "$key" "$out") ;;
		esac
		case $op in
		=) [ "$have" = "$val" ] || fail="$fail $key=$have(want $val)" ;;
		'>=') [ "${have:-0}" -ge "$val" ] 2>/dev/null || fail="$fail $key=$have(want >=$val)" ;;
		'>') [ "${have:-0}" -gt "$val" ] 2>/dev/null || fail="$fail $key=$have(want >$val)" ;;
		*) fail="$fail bad-check:$c" ;;
		esac
	done
	if [ -n "$fail" ]; then
		echo "FAIL $name:$fail"
		return 1
	fi
	return 0
}

build() {
	local src=$1 bin=$2
	clang "${CFLAGS[@]}" -DCSTFW_RECORD_ONLY "${FAKE_FLAGS[@]}" -c "$src" -o "$bin.o" 2>"$bin.err" &&
		clang -o "$bin" "$bin.o" "$OUT/fakebus.o" 2>>"$bin.err"
}

run_scenarios() {
	local bin=$1 dir=$2 quiet=${3:-} failed=0
	mkdir -p "$dir"
	while IFS='|' read -r name env rc checks args; do
		local out=$dir/$name.out log=$dir/$name.log got
		(FAKEBUS="$env" FAKEBUS_LOG="$log" FAKEBUS_STATE="$dir/fakebus.state" "$bin" $args >"$out" 2>"$dir/$name.err"; exit $?) 2>/dev/null
		got=$?
		if ! check_one "$name" "$rc" "$checks" "$got" "$out" "$log" >"$dir/$name.result"; then
			failed=$((failed + 1))
			[ -n "$quiet" ] || cat "$dir/$name.result"
		fi
	done <<<"$SCENARIOS"
	return "$failed"
}

random_one() {
	local bin=$1 dir=$2 seed=$3
	local scheds=(0 0t 1 4 5 15 415) entries=(early late)
	local s=${scheds[$((seed % 7))]} cap=$((1 + seed % 3)) entry=${entries[$(((seed / 7) % 2))]} max
	case $s in
	0 | 0t) max=0; entry=none ;;
	4) max=1; cap=$((cap + 1)) ;;
	*) max=$((5 + (seed * 13) % 60)) ;;
	esac
	local out=$dir/r$seed.out log=$dir/r$seed.log got
	FAKEBUS="random=1,seed=$seed" FAKEBUS_LOG="$log" "$bin" record "$s" "$cap" "$max" "$entry" >"$out" 2>/dev/null
	got=$?
	case $got in
	0 | 1 | 3 | 4 | 5 | 6 | 7 | 8) ;;
	*) echo "FAIL r$seed: rc=$got (record $s $cap $max $entry)"; return 1 ;;
	esac
	if ! check_one "r$seed" any none "$got" "$out" "$log" >/dev/null; then
		echo "FAIL r$seed: $(check_one "r$seed" any none "$got" "$out" "$log" | cut -d: -f2-) (record $s $cap $max $entry)"
		return 1
	fi
	rm -f "$out" "$log"
	return 0
	return 0
}

run_random() {
	local bin=$1 dir=$2 n=$3
	mkdir -p "$dir"
	export -f random_one check_one count_lines end_field
	seq 1 "$n" | xargs -P "$JOBS" -I{} bash -c 'random_one "$0" "$1" {}' "$bin" "$dir" >"$dir/random.txt" 2>&1
	local fails
	fails=$(grep -c '^FAIL' "$dir/random.txt" || true)
	return "$fails"
}

mkdir -p "$OUT"
clang "${CFLAGS[@]}" -c "$HERE/fakebus.c" -o "$OUT/fakebus.o" || { echo "fakebus does not build"; exit 1; }
build "$SRC" "$OUT/cstfw-fake" || { cat "$OUT/cstfw-fake.err"; echo "cstfw does not build for the fake bus"; exit 1; }
total=0
nscen=$(printf '%s\n' "$SCENARIOS" | grep -c .)
run_scenarios "$OUT/cstfw-fake" "$OUT/scenarios"
sf=$?
echo "scenarios: $((nscen - sf))/$nscen pass"
total=$((total + sf))

run_random "$OUT/cstfw-fake" "$OUT/random" "$SEEDS"
rf=$?
grep '^FAIL' "$OUT/random/random.txt" | head -5
echo "random: $((SEEDS - rf))/$SEEDS sequences pass (seeds 1-$SEEDS)"
total=$((total + rf))

killed=0
nmut=0
for m in $($PY "$HERE/mutants.py" list); do
	nmut=$((nmut + 1))
	msrc=$OUT/mutants/$m.c
	mkdir -p "$OUT/mutants"
	if ! $PY "$HERE/mutants.py" "$m" "$SRC" "$msrc"; then
		echo "mutant $m: could not be applied"
		total=$((total + 1))
		continue
	fi
	if ! build "$msrc" "$OUT/mutants/$m"; then
		echo "mutant $m: does not build (counted as survivor)"
		total=$((total + 1))
		continue
	fi
	run_scenarios "$OUT/mutants/$m" "$OUT/mutants/$m.d" quiet
	mf=$?
	if [ "$mf" -eq 0 ]; then
		run_random "$OUT/mutants/$m" "$OUT/mutants/$m.r" 200
		mf=$?
	fi
	if [ "$mf" -gt 0 ]; then
		killed=$((killed + 1))
		echo "mutant $m: killed ($(cat "$OUT/mutants/$m.d"/*.result 2>/dev/null | head -1 | cut -c1-120))"
	else
		echo "mutant $m: SURVIVED"
		total=$((total + 1))
	fi
done
echo "mutants: $killed/$nmut killed"

twin_manifest() {
	$PY - "$TWIN" <<'PYEOF'
import hashlib, json, os, sys
d = sys.argv[1]
m = json.load(open(os.path.join(d, "manifest.json")))
bad = [t["file"] for t in m["traces"]
       if hashlib.sha256(open(os.path.join(d, t["file"]), "rb").read()).hexdigest() != t["sha256"]]
print("twin traces: %d files, simulator source %s, manifest sha256 %s" % (
    len(m["traces"]), m["source_sha256"][:16],
    hashlib.sha256(open(os.path.join(d, "manifest.json"), "rb").read()).hexdigest()[:16]))
for f in bad:
    print("twin trace %s does not match its manifest" % f)
sys.exit(1 if bad or not m["traces"] else 0)
PYEOF
}

if [ ! -s "$TWIN/manifest.json" ]; then
	echo "twin replay: FAIL, no trace set in $TWIN (write it with: python3 tools/touchfw/sim/cstsim.py twin --out $TWIN)"
	total=$((total + 1))
elif ! twin_manifest; then
	echo "twin replay: FAIL, trace files differ from the manifest"
	total=$((total + 1))
else
	$PY "$HERE/twin_replay.py" --fake "$OUT/cstfw-fake" --twin "$TWIN" --pattern "${TWIN_PATTERN:-p*-*.json}" >"$OUT/twin.txt"
	tf=$?
	grep -E 'FAIL|disagreements|closed loop' "$OUT/twin.txt"
	total=$((total + tf))
	for fault in edgeoffer stopflip; do
		$PY "$HERE/twin_replay.py" --fake "$OUT/cstfw-fake" --twin "$TWIN" --pattern "${TWIN_PATTERN:-p*-*.json}" --fault "$fault" >"$OUT/twin-$fault.txt"
		if [ $? -eq 0 ]; then
			echo "twin replay with planted fault $fault: NOT detected"
			total=$((total + 1))
		else
			echo "twin replay with planted fault $fault: detected ($(tail -1 "$OUT/twin-$fault.txt" | sed 's/.*runs, //'))"
		fi
	done
fi

if [ "$total" -gt 0 ]; then
	echo "RESULT: FAIL ($total)"
	exit 1
fi
echo "RESULT: PASS"

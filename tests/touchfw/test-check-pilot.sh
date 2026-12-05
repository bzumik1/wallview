#!/bin/bash
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/../.." && pwd)
OUT=${OUT:-$REPO/out/touchfw-pilot-test}
FAKE_FLAGS=(-Dioctl=fake_ioctl -Dopen=fake_open -Dclock_gettime=fake_clock_gettime -Dnanosleep=fake_nanosleep
	-Dusleep=fake_usleep -Daccess=fake_access -Dmain=cstfw_main)
CFLAGS=(-O2 -Wall -Wextra -Werror -I"$HERE/fake-include")
mkdir -p "$OUT"
clang "${CFLAGS[@]}" -c "$HERE/fakebus.c" -o "$OUT/fakebus.o" || exit 1
clang "${CFLAGS[@]}" -DCSTFW_RECORD_ONLY "${FAKE_FLAGS[@]}" -c "$REPO/tools/touchfw/cstfw.c" -o "$OUT/cstfw.o" || exit 1
clang -o "$OUT/fake" "$OUT/cstfw.o" "$OUT/fakebus.o" || exit 1

tool() {
	local cfg=$1 out=$2
	shift 2
	FAKEBUS="$cfg" FAKEBUS_LOG=/dev/null "$OUT/fake" "$@" >"$out" 2>&1
}

pilot() {
	local d=$OUT/$1 c0=${2:-div=0} c1=${3:-div=0} cr=${4:-div=0} rec1=${5:-record 1 10 5 late}
	rm -rf "$d"
	mkdir -p "$d/out"
	printf '%s\n' "reset" "record 0 5 0 none" "record 1 10 5 late" >"$d/batch"
	tool div=0 "$d/out/1-1.txt" reset
	r1=$?
	tool "$c0" "$d/out/2-1.txt" record 0 5 0 none
	r2=$?
	tool "$cr" "$d/out/2-1-restore0.txt" restore
	tool "$c1" "$d/out/3-1.txt" $rec1
	r3=$?
	tool "$cr" "$d/out/3-1-restore0.txt" restore
	tool div=0 "$d/out/end-restore.txt" restore
	{
		echo "0 guard 4242 start, owner t3-mac · touch raw recording #67 · unattended, read-only, no flash · P-test, kind notouch, root /"
		echo "1 lock taken"
		echo "2 driver unbound"
		echo "3 item 1 try 1 rc $r1: reset"
		echo "9 item 2 try 1 rc $r2: record 0 5 0 none"
		echo "22 item 3 try 1 rc $r3: record 1 10 5 late"
		echo "30 end sequence"
		echo "31 result: ok; driver bound, input device yes, wallview-touch yes"
		echo "31 lock released"
	} >"$d/guard.log"
	echo "ok; driver bound, input device yes, wallview-touch yes" >"$d/guard.result"
	echo P-test >"$d/done"
}

FAILS=0
expect() {
	local name=$1 want=$2 dmesg=${3:-clean} got
	got=$(python3 -I -B "$HERE/check_pilot.py" "$OUT/$name" --dmesg "$dmesg")
	rc=$?
	if [ "$want" = pass ]; then
		[ "$rc" = 0 ] && echo "ok   $name: pass" || { echo "FAIL $name: wanted pass"; echo "$got"; FAILS=$((FAILS + 1)); }
	else
		if [ "$rc" = 1 ] && echo "$got" | grep -q "^criterion $want: STOP"; then
			echo "ok   $name: stop on criterion $want ($(echo "$got" | grep "^criterion $want:" | cut -c19-110))"
		else
			echo "FAIL $name: wanted a stop on criterion $want"
			echo "$got"
			FAILS=$((FAILS + 1))
		fi
	fi
}

pilot base
expect base pass
python3 -I -B "$HERE/check_pilot.py" "$OUT/base" --dmesg clean | grep '^result'
pilot base_stop div=0 div=0,stop=1
expect base_stop pass

pilot c1_result
echo "fail driver bound but no input device; wallview-touch yes" >"$OUT/c1_result/guard.result"
expect c1_result 1
pilot c1_root
sed -i '' '1s#root /$#root /tmp/trtest#' "$OUT/c1_root/guard.log"
expect c1_root 1
pilot c1_lock
sed -i '' '/lock released/d' "$OUT/c1_lock/guard.log"
expect c1_lock 1
pilot c1_dmesg
expect c1_dmesg 1 errors

pilot c2_rc div=0 div=0,hang=2
expect c2_rc 2
pilot c2_guard_restore div=0 div=0 div=0,hang=1
expect c2_guard_restore 2
pilot c2_counter
sed -i '' '/^C /{s/ \([0-9][0-9]*\) ok 02 / 61 ok 02 /;}' "$OUT/c2_counter/out/end-restore.txt"
expect c2_counter 2

pilot c3_nack div=0 div=0,nackreq=2
expect c3_nack 3
pilot c3_framing div=0 div=0,garble=1000
expect c3_framing 3

fast_falls() {
	local f=$1 fall=$2 keep=${3:-0}
	awk -v fall="$fall" -v keep="$keep" '
		$1 == "P" { n++ }
		$1 == "P" && n != keep { $6 = sprintf("%d", $5 + fall); print; printf "V %d stopmodel %s\n", $6 + 1000, $2; next }
		{ print }' "$f" >"$f.new" && mv "$f.new" "$f"
}

pilot s2
fast_falls "$OUT/s2/out/3-1.txt" 20000
expect s2 pass
pilot c3_s2_mixed
fast_falls "$OUT/c3_s2_mixed/out/3-1.txt" 20000 3
expect c3_s2_mixed 3
pilot c3_s2_late
fast_falls "$OUT/c3_s2_late/out/3-1.txt" 1500000
expect c3_s2_late 3
pilot c3_s2_nofall
fast_falls "$OUT/c3_s2_nofall/out/3-1.txt" 20000
awk '$1 == "P" && !done { $6 = 0; done = 1 } { print }' "$OUT/c3_s2_nofall/out/3-1.txt" >"$OUT/c3_s2_nofall/out/x" &&
	mv "$OUT/c3_s2_nofall/out/x" "$OUT/c3_s2_nofall/out/3-1.txt"
expect c3_s2_nofall 3
pilot c3_shift_stopmodel
sed -i '' 's/ shift1=0 / shift1=6 /' "$OUT/c3_shift_stopmodel/out/3-1.txt"
awk '{ print } $1 == "P" { printf "V %d stopmodel %s\n", $6 + 1000, $2 }' "$OUT/c3_shift_stopmodel/out/3-1.txt" >"$OUT/c3_shift_stopmodel/out/x" &&
	mv "$OUT/c3_shift_stopmodel/out/x" "$OUT/c3_shift_stopmodel/out/3-1.txt"
expect c3_shift_stopmodel 3

pilot c3_stopmodel_noend
echo "V 1 stopmodel 1" >>"$OUT/c3_stopmodel_noend/out/end-restore.txt"
expect c3_stopmodel_noend 3

pilot c4_touch div=0,touch=1200:2000
expect c4_touch 4
pilot c4_norelease
sed -i '' '/^D /d' "$OUT/c4_norelease/out/2-1.txt"
expect c4_norelease 4

pilot c5_count div=0 div=0 div=0 "record 1 10 4 late"
expect c5_count 5
pilot c5_shift
sed -i '' 's/ shift1=0 / shift1=3 /' "$OUT/c5_shift/out/3-1.txt"
expect c5_shift 5
pilot c5_reason
sed -i '' 's/ end count / end cap /' "$OUT/c5_reason/out/3-1.txt"
expect c5_reason 5

echo "pilot checker tests: $FAILS failures"
[ "$FAILS" = 0 ]

#!/bin/sh
set -eu

repo=$(cd "$(dirname "$0")/../.." && pwd)
script=$repo/tools/obc/dram-fallback-gate.sh
sh_bin=${TEST_SH:-sh}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
n=0
r=$tmp/root
regs=$tmp/regs
gpu=$r/sys/class/devfreq/ff400000.gpu

cat >"$tmp/devmem" <<'EOS'
#!/bin/sh
f=$TEST_REGS/$1
if [ $# -eq 3 ]; then
	echo "$1 $3 tries=$(cat "$TEST_REGS/tries")" >>"$TEST_REGS/log"
	[ -e "$f.stuck" ] || printf '0x%08X\n' "$3" >"$f"
elif [ -e "$f" ]; then
	cat "$f"
else
	echo 0x00000000
fi
EOS
cat >"$tmp/pidof" <<'EOS'
#!/bin/sh
cat "$TEST_REGS/guard"
EOS
cat >"$tmp/state" <<'EOS'
#!/bin/sh
case "$*" in
status)
	[ ! -s "$TEST_REGS/state" ] || { cat "$TEST_REGS/state"; echo "tries=$(cat "$TEST_REGS/tries")"; }
	;;
tries) cat "$TEST_REGS/tries" ;;
"tries --admin 0" | "tries --admin 1")
	echo "tries $3" >>"$TEST_REGS/log"
	[ -e "$TEST_REGS/tries.stuck" ] || echo "$3" >"$TEST_REGS/tries"
	;;
*) exit 2 ;;
esac
EOS
cat >"$tmp/dd" <<'EOS'
#!/bin/sh
f=
for a in "$@"; do
	case "$a" in
	if=*) f=${a#if=} ;;
	skip=* | count=*) part="${part:-}.${a#*=}" ;;
	bs=512 | iflag=direct) ;;
	*) exit 2 ;;
	esac
done
cat "$f$part"
EOS
chmod +x "$tmp/devmem" "$tmp/pidof" "$tmp/state" "$tmp/dd"
PATH=$tmp:$PATH
command -v sha256sum >/dev/null || {
	printf '#!/bin/sh\nshasum -a 256 "$@"\n' >"$tmp/sha256sum"
	chmod +x "$tmp/sha256sum"
}
idb_pin=$(printf 'idb' | sha256sum | cut -d' ' -f1)
itb_pin=$(printf 'itb' | sha256sum | cut -d' ' -f1)

rate() {
	echo "       dpll                          0       0        0        $1  0          0     50000      Y" >"$r/sys/kernel/debug/clk/clk_summary"
}

setup() {
	rm -rf "$regs" "$r"
	mkdir -p "$regs" "$r/proc/sys/kernel/random" "$r/sys/kernel/debug/clk" "$r/sys/kernel/debug/regmap/0-0020" \
		"$r/sys/class/regulator/regulator.3" "$gpu" "$r/sys/class/thermal/thermal_zone0" "$r/run/wallview" "$r/data/wallview/log"
	printf 'idb' >"$tmp/disk.64.204"
	printf 'itb' >"$tmp/disk.5850112.1260"
	printf '\000\000\000\000\000\000' >"$tmp/disk.5882879.1"
	echo "300.10 900.00" >"$r/proc/uptime"
	rate 664000000
	printf 'ba: 00\nbb: 32\nbc: 00\n' >"$r/sys/kernel/debug/regmap/0-0020/registers"
	echo vdd_log >"$r/sys/class/regulator/regulator.3/name"
	echo 1125000 >"$r/sys/class/regulator/regulator.3/microvolts"
	for f in available_frequencies min_freq max_freq cur_freq; do
		echo 480000000 >"$gpu/$f"
	done
	echo 48000 >"$r/sys/class/thermal/thermal_zone0/temp"
	printf 'booted=A\nslot_a_status=good\nslot_b_status=bad\n' >"$regs/state"
	echo 0 >"$regs/tries"
}

armable() {
	setup
	sleep 60 &
	guard=$!
	echo "$guard" >"$regs/guard"
}

run() {
	TEST_REGS=$regs OBC_DEVMEM=$tmp/devmem OBC_PIDOF=$tmp/pidof OBC_STATE=$tmp/state OBC_ROOT=$r OBC_DD=$tmp/dd OBC_DISK=$tmp/disk \
		OBC_IDB_PIN=$idb_pin OBC_ITB_PIN=$itb_pin OBC_LIMIT=1 \
		"$sh_bin" "$script" "$@" >"$tmp/out" 2>&1
}

ok() {
	n=$((n + 1))
	"$@" || {
		echo "FAIL $n: $*" >&2
		cat "$tmp/out" >&2
		exit 1
	}
}

not() { ! "$@"; }
alive() { kill -0 "$guard" 2>/dev/null; }
reap() {
	kill -KILL "$guard" 2>/dev/null || true
	wait "$guard" 2>/dev/null || true
}
reg() { [ "$(cat "$regs/$1" 2>/dev/null || echo 0x00000000)" = "$2" ]; }
tries() { [ "$(cat "$regs/tries")" = "$1" ]; }
said() { grep -q -- "$1" "$tmp/out"; }
unwritten() { [ ! -e "$regs/log" ]; }

armable
echo 0x00330008 >"$regs/0xff2b00b4"
ok run check
ok said '^checks: slot a good, uptime 300 s'
ok unwritten
ok alive
for a in 0xff010214 0xff010218 0xff010220 0xff010224; do
	echo 0x574B13FD >"$regs/$a"
done
ok not run run
ok said '^armed: tries 1, 0xff010210 0x57563636'
ok said "^STOP: no reset within 1 s of the kill: reboot"
ok said '^taken back: 0xff010210 is 0, tries is 0'
cat >"$tmp/want" <<'EOS'
0xff010214 0x00000000 tries=0
0xff010218 0x00000000 tries=0
0xff010220 0x00000000 tries=0
0xff010224 0x00000000 tries=0
tries 1
0xff010210 0x57563636 tries=1
0xff010210 0x00000000 tries=1
tries 0
EOS
ok cmp "$regs/log" "$tmp/want"
wait "$guard" 2>/dev/null || true
ok not alive

refuse() {
	ok not run check
	ok said "^STOP: $1"
	ok not run run
	ok said "^STOP: $1"
	ok alive
	ok unwritten
	reap
}

armable; echo 0x57565401 >"$regs/0xff01021c"; refuse "the start is not confirmed"
armable; echo 0x57563636 >"$regs/0xff010210"; refuse "0xff010210 is not 0"
for v in 0x00330001 0x00330009 0x00330010; do
	armable; echo "$v" >"$regs/0xff2b00b4"; refuse "0xff2b00b4 is $v, a soft reset is still recorded"
done
armable; rate 1332000000; refuse "dpll is not 664 MHz"
armable; echo other >"$tmp/disk.64.204"; refuse "copy 1 is not"
armable; echo other >"$tmp/disk.5850112.1260"; refuse "smatek is not"
armable; printf 'TRIL' >"$tmp/disk.5882879.1"; refuse "the marker is not zero but '5452494c'"
armable; printf 'WTRY' >"$tmp/disk.5882879.1"; refuse "the marker is not zero"
armable; rm "$tmp/disk.5882879.1"; refuse "the marker is not zero but ''"
armable; echo "119.99 1" >"$r/proc/uptime"; refuse "uptime 119"
armable; printf 'booted=B\nslot_a_status=good\nslot_b_status=bad\n' >"$regs/state"; refuse "slot b is not good"
armable; echo 1 >"$regs/tries"; refuse "tries is not 0"
armable; : >"$regs/state"; refuse "no booted slot"
armable; echo "$guard 4242" >"$regs/guard"; refuse "not exactly one wallview-guard"
armable; : >"$regs/guard"; refuse "not exactly one wallview-guard"
armable; echo 70000 >"$r/sys/class/thermal/thermal_zone0/temp"; refuse "the SoC is at 70000"
armable; rm "$r/sys/class/thermal/thermal_zone0/temp"; refuse "no temperature"
armable; rm -r "$gpu"; refuse "no GPU devfreq"
armable; echo "300000000 480000000" >"$gpu/available_frequencies"; refuse "2 GPU rates"
for k in min_freq max_freq cur_freq; do
	armable; echo 300000000 >"$gpu/$k"; refuse "the GPU's $k is not its only rate"
done
armable; echo 1087500 >"$r/sys/class/regulator/regulator.3/microvolts"; refuse "vdd_log is 1087500"
armable; echo other >"$r/sys/class/regulator/regulator.3/name"; refuse "no vdd_log"
armable; echo "bb: 2f" >"$r/sys/kernel/debug/regmap/0-0020/registers"; refuse "RK809 0xbb is 0x2f"
armable; echo "bc: 32" >"$r/sys/kernel/debug/regmap/0-0020/registers"; refuse "cannot read RK809"

armable
echo 0x57444D02 >"$regs/0xff010214"
: >"$regs/0xff010214.stuck"
ok not run run
ok said "^STOP: 0xff010214 did not clear"
ok alive
ok tries 0
reap

armable
: >"$regs/tries.stuck"
ok not run run
ok said "^STOP: tries did not read back 1"
ok alive
ok not grep -q 0x57563636 "$regs/log"
reap

armable
: >"$regs/0xff010210.stuck"
ok not run run
ok said "^STOP: 0xff010210 did not read back"
ok alive
ok tries 0
reap

for sig in HUP INT TERM PIPE; do
	armable
	TEST_REGS=$regs OBC_DEVMEM=$tmp/devmem OBC_PIDOF=$tmp/pidof OBC_STATE=$tmp/state OBC_ROOT=$r OBC_DD=$tmp/dd OBC_DISK=$tmp/disk \
		OBC_IDB_PIN=$idb_pin OBC_ITB_PIN=$itb_pin OBC_LIMIT=30 \
		perl -e '$SIG{$_} = "DEFAULT" for qw(HUP INT TERM PIPE); exec @ARGV' "$sh_bin" "$script" run >"$tmp/out" 2>&1 &
	job=$!
	for _ in 1 2 3 4 5 6 7 8 9 10; do
		! said "^armed" || break
		sleep 1
	done
	ok reg 0xff010210 0x57563636
	ok tries 1
	kill -"$sig" "$job"
	ok not wait "$job"
	ok reg 0xff010210 0x00000000
	ok tries 0
	ok said "^STOP: the gate ended before a reset"
	reap
done

armable
TEST_REGS=$regs OBC_DEVMEM=$tmp/devmem OBC_PIDOF=$tmp/pidof OBC_STATE=$tmp/state OBC_ROOT=$r OBC_DD=$tmp/dd OBC_DISK=$tmp/disk \
	OBC_IDB_PIN=$idb_pin OBC_ITB_PIN=$itb_pin OBC_LIMIT=1 \
	perl -e '$SIG{PIPE} = "DEFAULT"; exec @ARGV' "$sh_bin" "$script" run 2>"$tmp/out" | head -1 >"$tmp/first"
ok said "^STOP: "
ok tries 0
ok reg 0xff010210 0x00000000
ok grep -q '^0xff010210 0x57563636' "$regs/log"
reap

back() {
	setup
	echo 0x57444D02 >"$regs/0xff010214"
	echo 0x34343433 >"$regs/0xff010218"
	echo 0x00330008 >"$regs/0xff2b00b4"
	echo 0000abcd-1111-2222-3333-444444444444 >"$r/proc/sys/kernel/random/boot_id"
	printf 'boot=99990000 seq=7 prev=- reason=reboot by=- ending=- tries=1 health=0\nboot=- seq=- prev=- reason=unrecorded by=- ending=- tries=- health=-\nboot=0000abcd seq=8 prev=99990000 reason=watchdog by=- ending=- tries=2 health=0 slots=- detail=none\n' >"$r/data/wallview/log/boots"
	echo "61 boot chain confirmed: OS_REG7 was 0x57565402, now 0" >"$r/run/wallview/health.log"
}

back
for s in 1 40 55; do
	ok run judge "$s"
	ok said '^PASS: U-Boot proper ended the 666 MHz start$'
	ok not said BAD
done
ok unwritten
sed 's/ detail=none$/ detail=last line wallview-alive: id=99990000 seq=7 tries=0 up=300 utc=-/' "$r/data/wallview/log/boots" >"$tmp/boots"
cp "$tmp/boots" "$r/data/wallview/log/boots"
ok run judge 45

wrong() {
	ok not run judge 45
	ok said "^BAD  $1"
	ok not said PASS
	ok [ "$(grep -c '^BAD' "$tmp/out")" -eq "${2:-1}" ]
}

for s in 0 56 70; do
	back
	ok not run judge "$s"
	ok said "^BAD  kernel start: $s s"
	ok not said PASS
done
for v in 0x00000000 0x57444D01 0x57444D05 0x57444D06 0x57444D12; do
	back; echo "$v" >"$regs/0xff010214"; wrong "result"
done
back; echo 0x57563636 >"$regs/0xff010210"; wrong "request"
back; echo 0x34343438 >"$regs/0xff010218"; wrong "gates 0x34343438"
back; rm "$regs/0xff010218"; wrong "gates 0x00000000"
for v in 0x00330000 0x00330001 0x00330009 0x00330018 0x00080000; do
	back; echo "$v" >"$regs/0xff2b00b4"; wrong "reset causes in $v"
done
back; echo 0x57565402 >"$regs/0xff01021c"; wrong "try counter"
for v in 0x57565401 0x57565403 0x57564702; do
	back; echo "61 boot chain confirmed: OS_REG7 was $v, now 0" >"$r/run/wallview/health.log"; wrong "confirmed start"
done
back; : >"$r/run/wallview/health.log"; wrong "confirmed start"
back; rate 1332000000; wrong dpll
for v in 1 3 -; do
	back; sed "s/ tries=2 / tries=$v /" "$r/data/wallview/log/boots" >"$tmp/boots"; cp "$tmp/boots" "$r/data/wallview/log/boots"; wrong "tries in the record of boot 0000abcd"
done
back; sed '$d' "$r/data/wallview/log/boots" >"$tmp/boots"; cp "$tmp/boots" "$r/data/wallview/log/boots"; wrong "tries in the record"
back; echo 2 >"$regs/tries"; wrong "tries now"
back; printf 'booted=B\nslot_a_status=good\nslot_b_status=bad\n' >"$regs/state"; wrong "slot b: bad"
back; echo other >"$tmp/disk.64.204"; wrong "copy 1"
back; echo other >"$tmp/disk.5850112.1260"; wrong smatek
back; printf 'WTRY' >"$tmp/disk.5882879.1"; wrong marker

for c in check run "judge 45"; do
	for v in OBC_DEVMEM="$tmp/devmem" OBC_PIDOF=x OBC_STATE=x OBC_ROOT= OBC_LIMIT=1 OBC_DD=x OBC_IDB_PIN="$idb_pin" OBC_ITB_PIN="$itb_pin" OBC_DISK=/dev/mmcblk0; do
		ok not env "$v" "$sh_bin" "$script" $c >"$tmp/out" 2>&1
		ok said "^STOP: an OBC_ variable is set with the eMMC"
	done
done
for c in "" "run full" judge "judge x" "judge -3" "judge 45 1" "check 1" arm; do
	ok not run $c
	ok said "^usage: "
done
echo "$n checks passed"

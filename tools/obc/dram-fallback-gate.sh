#!/bin/sh
set -u

disk=${OBC_DISK:-/dev/mmcblk0}
if [ "$disk" = /dev/mmcblk0 ] && [ -n "${OBC_DISK+x}${OBC_DEVMEM+x}${OBC_PIDOF+x}${OBC_STATE+x}${OBC_ROOT+x}${OBC_LIMIT+x}${OBC_DD+x}${OBC_IDB_PIN+x}${OBC_ITB_PIN+x}" ]; then
	echo "STOP: an OBC_ variable is set with the eMMC: they are for tests only" >&2
	exit 1
fi
devmem=${OBC_DEVMEM:-devmem}
pidof=${OBC_PIDOF:-pidof}
state=${OBC_STATE:-wallview-state}
root=${OBC_ROOT:-}
limit=${OBC_LIMIT:-150}
dd=${OBC_DD:-dd}
idb_pin=${OBC_IDB_PIN:-7952d03aeec66387d2a93462e2d7e02d06c01278b6b7a36ad7fc43863984954b}
itb_pin=${OBC_ITB_PIN:-cbc9332a75665ce3411e6841dfdeb1bf11648b356a1b5c0e7f17421a998f9b32}

request=0xff010210
result=0xff010214
gates=0xff010218
counter=0xff01021c
key=0xff010220
key_time=0xff010224
reset_status=0xff2b00b4
start_limit=55
vendor_gates="0x33 0x34 0x34 0x34"
gate_tolerance=4

usage() {
	echo "usage: $0 check | run | judge SECONDS" >&2
	exit 2
}

fail() {
	echo "STOP: $*" >&2
	exit 1
}

get() {
	"$devmem" "$1" 32
}

put() {
	"$devmem" "$1" 32 "$2"
	[ "$(get "$1")" = "$2" ]
}

sectors() {
	"$dd" if="$disk" bs=512 skip="$1" count="$2" iflag=direct 2>/dev/null
}

hash_of() {
	sectors "$1" "$2" | sha256sum | cut -d' ' -f1
}

marker() {
	sectors 5882879 1 | od -An -v -tx1 -N4 | tr -d ' \n'
}

vdd_log() {
	for d in "$root"/sys/class/regulator/regulator.*; do
		[ "$(cat "$d/name" 2>/dev/null)" = vdd_log ] && cat "$d/microvolts" && return 0
	done
	return 1
}

checks() {
	[ "$(get "$counter")" = 0x00000000 ] || fail "the start is not confirmed: $counter is not 0"
	[ "$(get "$request")" = 0x00000000 ] || fail "$request is not 0 before the trigger"
	causes=$(get "$reset_status")
	[ $((causes & 0x37)) -eq 0 ] || fail "$reset_status is $causes, a soft reset is still recorded: one planned reboot first"
	grep -q 'dpll .* 664000000 ' "$root/sys/kernel/debug/clk/clk_summary" ||
		fail "dpll is not 664 MHz: not the open chain at 333 MHz"

	[ "$(hash_of 64 204)" = "$idb_pin" ] || fail "copy 1 is not the idbloader.img with the trial request"
	[ "$(hash_of 5850112 1260)" = "$itb_pin" ] || fail "smatek is not the u-boot.itb with the fallback"
	mark=$(marker)
	[ "$mark" = 00000000 ] || fail "the marker is not zero but '$mark': run disarm"

	st=$("$state" status 2>/dev/null)
	booted=$(printf '%s\n' "$st" | sed -n 's/^booted=//p' | tr AB ab)
	[ -n "$booted" ] || fail "no booted slot"
	printf '%s\n' "$st" | grep -qx 'tries=0' || fail "tries is not 0"
	printf '%s\n' "$st" | grep -qx "slot_${booted}_status=good" || fail "slot $booted is not good"

	up=$(cut -d. -f1 "$root/proc/uptime")
	[ "$up" -ge 120 ] || fail "uptime $up s is under 120 s"

	guard=$("$pidof" wallview-guard)
	case "$guard" in
	'' | *[!0-9]*) fail "not exactly one wallview-guard: '$guard'" ;;
	esac

	hot=0
	for t in "$root"/sys/class/thermal/thermal_zone*/temp; do
		v=$(cat "$t" 2>/dev/null) || continue
		[ "$v" -le "$hot" ] || hot=$v
	done
	[ "$hot" -gt 0 ] || fail "no temperature"
	[ "$hot" -lt 70000 ] || fail "the SoC is at $hot m°C, not under 70000"

	gpu=
	for g in "$root"/sys/class/devfreq/*gpu*; do
		[ -e "$g/cur_freq" ] || continue
		[ -z "$gpu" ] || fail "more than one GPU devfreq"
		gpu=$g
	done
	[ -n "$gpu" ] || fail "no GPU devfreq"
	rates=$(cat "$gpu/available_frequencies")
	set -- $rates
	[ $# -eq 1 ] || fail "$# GPU rates, not one"
	for f in min_freq max_freq cur_freq; do
		[ "$(cat "$gpu/$f")" = "$1" ] || fail "the GPU's $f is not its only rate $1"
	done

	uv=$(vdd_log) || fail "no vdd_log regulator"
	[ "$uv" -ge 1100000 ] || fail "vdd_log is $uv uV, under 1100000"
	sel=$(sed -n 's/^ *bb: *\([0-9a-f][0-9a-f]\)$/\1/p' "$root/sys/kernel/debug/regmap/0-0020/registers")
	[ -n "$sel" ] || fail "cannot read RK809 0xbb"
	[ $((0x$sel & 0x7f)) -ge $((0x30)) ] || fail "RK809 0xbb is 0x$sel, under 0x30"

	echo "checks: slot $booted good, uptime $up s, vdd_log $uv uV, RK809 0xbb 0x$sel, $hot m°C"
}

take_back() {
	left=0
	put "$request" 0x00000000 || {
		echo "STOP: $request is not 0: only a power cycle clears it" >&2
		left=1
	}
	"$state" tries --admin 0
	[ "$("$state" tries)" = 0 ] || {
		echo "STOP: tries is not 0" >&2
		left=1
	}
	[ "$left" -eq 0 ] && echo "taken back: $request is 0, tries is 0"
}

interrupted() {
	trap - EXIT INT TERM HUP
	trap '' PIPE
	take_back
	echo "STOP: the gate ended before a reset; the guard may be gone: reboot" >&2
	exit 1
}

run() {
	checks
	for r in "$result" "$gates" "$key" "$key_time"; do
		put "$r" 0x00000000 || fail "$r did not clear"
	done

	trap interrupted EXIT INT TERM HUP PIPE
	"$state" tries --admin 1
	[ "$("$state" tries)" = 1 ] || fail "tries did not read back 1"
	sync
	put "$request" 0x57563636 || fail "$request did not read back"
	echo "armed: tries 1, $request 0x57563636; killing the guard, pid $guard"
	kill -KILL "$guard" || fail "cannot kill the guard"

	waited=0
	while [ "$waited" -lt "$limit" ]; do
		sleep 1
		waited=$((waited + 1))
	done
	trap - EXIT INT TERM HUP
	trap '' PIPE
	take_back
	fail "no reset within $limit s of the kill: reboot"
}

gate_verdict() {
	i=0
	for want in $vendor_gates; do
		d=$((($1 >> (8 * i) & 0xff) - want))
		[ "$d" -le "$gate_tolerance" ] && [ "$d" -ge "-$gate_tolerance" ] || { echo no; return; }
		i=$((i + 1))
	done
	echo yes
}

bad=0

want() {
	if [ "$2" = "$3" ]; then
		echo "ok   $1: $2"
	else
		echo "BAD  $1: $2, want $3"
		bad=1
	fi
}

judge() {
	if [ "$1" -ge 1 ] && [ "$1" -le "$start_limit" ]; then
		echo "ok   kernel start: $1 s after the kill"
	else
		echo "BAD  kernel start: $1 s after the kill, want 1 to $start_limit"
		bad=1
	fi

	want "result (OS_REG5)" "$(get "$result")" 0x57444D02
	want "request (OS_REG4)" "$(get "$request")" 0x00000000
	trained=$(get "$gates")
	want "gates $trained within $gate_tolerance of the vendor" "$(gate_verdict "$trained")" yes
	causes=$(get "$reset_status")
	want "reset causes in $causes" "$((causes & 0x3f))" 8
	want "try counter (OS_REG7)" "$(get "$counter")" 0x00000000
	want "confirmed start" "$(sed -n 's/.*boot chain confirmed: OS_REG7 was \(0x[0-9A-Fa-f]*\), now 0.*/\1/p' "$root/run/wallview/health.log" | tr '\n' ' ')" "0x57565402 "
	want dpll "$(awk '$1 == "dpll" { print $5 }' "$root/sys/kernel/debug/clk/clk_summary")" 664000000

	id=$(cut -d- -f1 "$root/proc/sys/kernel/random/boot_id")
	want "tries in the record of boot $id" "$(awk -v id="boot=$id" '$1 == id { for (i = 2; i <= NF; i++) if ($i ~ /^tries=/) { print substr($i, 7); next } }' "$root/data/wallview/log/boots")" 2

	st=$("$state" status 2>/dev/null)
	booted=$(printf '%s\n' "$st" | sed -n 's/^booted=//p' | tr AB ab)
	want "tries now" "$(printf '%s\n' "$st" | sed -n 's/^tries=//p')" 0
	want "slot ${booted:-none}" "$(printf '%s\n' "$st" | sed -n "s/^slot_${booted:-none}_status=//p")" good
	want "copy 1" "$(hash_of 64 204)" "$idb_pin"
	want smatek "$(hash_of 5850112 1260)" "$itb_pin"
	want marker "$(marker)" 00000000

	echo "note OS_REG8 $(get "$key"), OS_REG9 $(get "$key_time"): 0 means that no start took a key sample"
	[ "$bad" -eq 0 ] || exit 1
	echo "PASS: U-Boot proper ended the 666 MHz start"
}

[ $# -ge 1 ] || usage
case "$#:$1" in
1:check) checks ;;
1:run) run ;;
2:judge)
	case "$2" in
	'' | *[!0-9]*) usage ;;
	esac
	judge "$2"
	;;
*) usage ;;
esac

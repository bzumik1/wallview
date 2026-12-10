#!/bin/sh
set -u

devmem=${OBC_DEVMEM:-devmem}
pidof=${OBC_PIDOF:-pidof}
state=${OBC_STATE:-wallview-state}
root=${OBC_ROOT:-}
limit=${OBC_LIMIT:-150}
dd=${OBC_DD:-dd}
disk=${OBC_DISK:-/dev/mmcblk0}
idb_pin=${OBC_IDB_PIN:-7952d03aeec66387d2a93462e2d7e02d06c01278b6b7a36ad7fc43863984954b}
idb_start=64
idb_sectors=204
marker_sector=5882879

request=0xff010210
result=0xff010214
gates=0xff010218
counter=0xff01021c
reset_status=0xff2b00b4

pctl="0 4 10 14 18 20 24 30 34 38 50 54 60 64 d0 d4 d8 dc e0 e4 e8 ec f0 f4 100 104 108 10c
110 114 118 11c 120 124 128 12c 130 134 138 13c 180 184 188 18c 190 194 198 19c 1a0 1a4
1a8 1b0 1b4 1b8 1bc 200 204 208 20c 210 214 218 21c 220 224 240 244 250 254 25c 264 26c
300 304 308 30c 310 320 324 3fc 400 404 408 490"
extra="cru:0xff2b0000:20 cru:0xff2b0000:24 cru:0xff2b0000:28 cru:0xff2b0000:2c cru:0xff2b0000:30 cru:0xff2b0000:a0 cru:0xff2b0000:108
ddrgrf:0xff630000:0 ddrgrf:0xff630000:4 ddrgrf:0xff630000:20 grf:0xff140000:534"
vendor_gates="0x33 0x34 0x34 0x34"
gate_tolerance=4
msch="0 4 8 c 10 14 18 1c 110 114 1000 1040 1044 1048 104c"

usage() {
	echo "usage: $0 arm train|full" >&2
	echo "       $0 disarm | read | dump | extra" >&2
	exit 2
}

gpu=
governor=

restore_governor() {
	[ -n "$governor" ] || return 0
	echo "$governor" >"$gpu/governor"
	governor=
}

fail() {
	restore_governor
	echo "STOP: $*" >&2
	exit 1
}

get() {
	"$devmem" "$1" 32
}

put() {
	"$devmem" "$1" 32 "$2"
	[ "$(get "$1")" = "$2" ] || return 1
}

disarm() {
	put "$request" 0x00000000 || {
		echo "STOP: $request is not 0: power-cycle the panel, which clears it" >&2
		return 1
	}
	echo "disarmed: $request is 0"
}

interrupted() {
	trap - EXIT INT TERM HUP
	restore_governor
	disarm
	echo "STOP: the trial ended before a reset; the guard may be gone: reboot" >&2
	exit 1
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

	grep -q 'dpll .* 664000000 ' "$root/sys/kernel/debug/clk/clk_summary" ||
		fail "dpll is not 664 MHz: not the open chain at 333 MHz"

	sum=$("$dd" if="$disk" bs=512 skip="$idb_start" count="$idb_sectors" iflag=direct 2>/dev/null | sha256sum | cut -d' ' -f1)
	[ "$sum" = "$idb_pin" ] || fail "copy 1 is not the image of this trial"
	mark=$("$dd" if="$disk" bs=512 skip="$marker_sector" count=1 iflag=direct 2>/dev/null | head -c 4 | tr -d '\000')
	[ "$mark" = TRIL ] || fail "the marker is not TRIL: run rearm"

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
	[ "$hot" -lt 70000 ] || fail "the SoC is at $hot m°C: the GPU rate may be throttled"

	for g in "$root"/sys/class/devfreq/*gpu*; do
		[ -e "$g/governor" ] || continue
		[ -z "$gpu" ] || fail "more than one GPU devfreq"
		gpu=$g
	done
	[ -n "$gpu" ] || fail "no GPU devfreq"
	offered=$(cat "$gpu/available_governors")
	[ -n "$offered" ] || fail "cannot read the GPU governors"
	case " $offered " in
	*" performance "*)
		governor=$(cat "$gpu/governor")
		[ -n "$governor" ] || fail "cannot read the GPU governor"
		echo performance >"$gpu/governor"
		sleep 1
		[ "$(cat "$gpu/governor")" = performance ] || fail "the GPU governor is not performance"
		;;
	*)
		rates=$(cat "$gpu/available_frequencies")
		set -- $rates
		[ $# -eq 1 ] || fail "no performance governor and $# GPU rates"
		for f in min_freq max_freq cur_freq; do
			[ "$(cat "$gpu/$f")" = "$1" ] || fail "no performance governor and the GPU's $f is not its only rate $1"
		done
		;;
	esac
	[ "$(cat "$gpu/cur_freq")" = "$(tr ' ' '\n' <"$gpu/available_frequencies" | sort -n | tail -1)" ] ||
		fail "the GPU is not at its highest rate"

	uv=$(vdd_log) || fail "no vdd_log regulator"
	[ "$uv" -ge 1100000 ] || fail "vdd_log is $uv uV, under 1100000"
	sel=$(sed -n 's/^ *bb: *\([0-9a-f][0-9a-f]\)$/\1/p' "$root/sys/kernel/debug/regmap/0-0020/registers")
	[ -n "$sel" ] || fail "cannot read RK809 0xbb"
	[ $((0x$sel & 0x7f)) -ge $((0x30)) ] || fail "RK809 0xbb is 0x$sel, under 0x30"

	echo "checks: slot $booted good, uptime $up s, vdd_log $uv uV, RK809 0xbb 0x$sel, $hot m°C"
}

arm() {
	case "$1" in
	train) value=0x57563654 ;;
	full) value=0x57563636 ;;
	*) usage ;;
	esac
	checks
	put "$result" 0x00000000 || fail "$result did not clear"
	put "$gates" 0x00000000 || fail "$gates did not clear"
	sync

	trap interrupted EXIT INT TERM HUP
	put "$request" "$value" || fail "$request did not read back"
	echo "armed $1: $request is $value; killing the guard, pid $guard"
	kill -KILL "$guard" || fail "cannot kill the guard"

	waited=0
	while [ "$waited" -lt "$limit" ]; do
		sleep 1
		waited=$((waited + 1))
	done
	trap - EXIT INT TERM HUP
	disarm
	fail "no reset within $limit s of the kill: reboot"
}

explain() {
	case "$1" in
	0x00000000) echo "no trial ran" ;;
	0x57444D01) echo "full: the start stopped during training or the data test" ;;
	0x57444D02) echo "full: trained, geometry and data test passed, booted on" ;;
	0x57444D03) echo "sdram_init failed" ;;
	0x57444D04) echo "another geometry" ;;
	0x57444D05) echo "the data test failed" ;;
	0x57444D06) echo "train: trained, geometry and data test passed" ;;
	0x57444D07) echo "train: the start stopped during training or the data test" ;;
	0x57444D11) echo "refused: unknown request" ;;
	0x57444D12) echo "refused: counter not 1" ;;
	0x57444D13) echo "refused: not a warm reset" ;;
	*) echo "unknown" ;;
	esac
}

gate_verdict() {
	[ "$1" != 0x00000000 ] || { echo "none"; return; }
	verdict="within $gate_tolerance of the vendor"
	i=0
	for want in $vendor_gates; do
		d=$((($1 >> (8 * i) & 0xff) - want))
		[ "$d" -le "$gate_tolerance" ] && [ "$d" -ge "-$gate_tolerance" ] || verdict="NOT within $gate_tolerance of the vendor"
		i=$((i + 1))
	done
	echo "$verdict"
}

show() {
	for a in 0xff010208 0xff01020c "$request" "$result" "$gates" "$counter" "$reset_status"; do
		echo "$a $(get "$a")"
	done
	echo "result: $(explain "$(get "$result")")"
	echo "gates: $(gate_verdict "$(get "$gates")")"
	grep 'dpll ' "$root/sys/kernel/debug/clk/clk_summary"
	echo "vdd_log $(vdd_log)"
	echo "uptime $(cut -d' ' -f1 "$root/proc/uptime")"
}

dump_one() {
	value=$(get "$(printf '0x%x' $(($2 + $3)))") || fail "cannot read $1 $3"
	echo "$1 $3 $value"
}

dump() {
	for o in $pctl; do dump_one pctl 0xff600000 "0x$o" || exit 1; done
	for o in $msch; do dump_one msch 0xff530000 "0x$o" || exit 1; done
	o=0
	while [ "$o" -lt 1024 ]; do
		dump_one phy 0xff2a0000 "$(printf '0x%x' "$o")" || exit 1
		o=$((o + 4))
	done
}

extra() {
	for e in $extra; do
		rest=${e#*:}
		dump_one "${e%%:*}" "${rest%:*}" "0x${rest#*:}" || exit 1
	done
}

[ $# -ge 1 ] || usage
cmd=$1
shift
case "$cmd" in
arm) [ $# -eq 1 ] || usage ;;
disarm | read | dump | extra) [ $# -eq 0 ] || usage ;;
*) usage ;;
esac
if [ -n "${OBC_IDB_PIN+x}" ] && [ "$disk" = /dev/mmcblk0 ]; then
	fail "OBC_IDB_PIN is set with the eMMC: it is for tests only"
fi
case "$cmd" in
arm) arm "$1" ;;
disarm) disarm ;;
read) show ;;
dump) dump ;;
extra) extra ;;
esac

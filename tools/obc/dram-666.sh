#!/bin/sh
set -u

devmem=${OBC_DEVMEM:-devmem}
root=${OBC_ROOT:-}

vdd_before_after=0xff010210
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
	echo "usage: $0 read [333|666] | dump | extra" >&2
	exit 2
}

fail() {
	echo "STOP: $*" >&2
	exit 1
}

get() {
	"$devmem" "$1" 32
}

vdd_log() {
	for d in "$root"/sys/class/regulator/regulator.*; do
		[ "$(cat "$d/name" 2>/dev/null)" = vdd_log ] && cat "$d/microvolts" && return 0
	done
	return 1
}

explain() {
	case "$1" in
	0x00000000) echo "no 666 MHz start since power-on" ;;
	0x57444D01) echo "the 666 MHz start stopped during training or the data test" ;;
	0x57444D02) echo "trained at 666 MHz, geometry and data test passed, booted on" ;;
	0x57444D03) echo "sdram_init failed at 666 MHz" ;;
	0x57444D04) echo "another geometry at 666 MHz" ;;
	0x57444D05) echo "the data test failed at 666 MHz" ;;
	0x57444D14) echo "vdd_log not read or not raised: trained at 333 MHz" ;;
	*) echo "unknown" ;;
	esac
}

microvolts() {
	[ "$1" -ne 255 ] || { echo "not read"; return; }
	echo "$((500000 + 12500 * $1)) uV"
}

explain_vdd_log() {
	case "$1" in
	0x00000000) echo "none" ;;
	0x5742????) echo "before $(microvolts $(($1 >> 8 & 0xff))), after $(microvolts $(($1 & 0xff)))" ;;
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

bad=0

want() {
	[ "$2" = "$3" ] || {
		echo "BAD  $1: $2, want $3"
		bad=1
	}
}

show() {
	for a in 0xff010208 0xff01020c "$vdd_before_after" "$result" "$gates" "$counter" "$reset_status"; do
		echo "$a $(get "$a")"
	done
	status=$(get "$result")
	volts=$(get "$vdd_before_after")
	verdict=$(gate_verdict "$(get "$gates")")
	causes=$(($(get "$reset_status") & 0x3f))
	dpll=$(awk '$1 == "dpll" { print $5 }' "$root/sys/kernel/debug/clk/clk_summary")
	uv=$(vdd_log)
	echo "start: $([ "$causes" -eq 0 ] && echo "power-on class" || echo "SoC reset $causes")"
	echo "result: $(explain "$status")"
	echo "vdd_log in the TPL: $(explain_vdd_log "$volts")"
	echo "gates: $verdict"
	echo "dpll ${dpll:-none}"
	echo "vdd_log now ${uv:-none} uV"
	echo "uptime $(cut -d' ' -f1 "$root/proc/uptime")"
	[ -n "$1" ] || return 0

	want geometry "$(get 0xff010208) $(get 0xff01020c)" "0x10006AA1 0x20000001"
	want "try counter" "$(get "$counter")" 0x00000000
	if [ "$1" = 666 ]; then
		want "reset causes" "$causes" 0
		want result "$status" 0x57444D02
		want gates "$verdict" "within $gate_tolerance of the vendor"
		want dpll "$dpll" 1332000000
		case "$volts" in
		0x5742????) after=$((volts & 0xff)) ;;
		*) after=0 ;;
		esac
		[ "$after" -ge 50 ] && [ "$after" -le 68 ] || {
			echo "BAD  vdd_log in the TPL: $volts"
			bad=1
		}
	else
		[ "$causes" -ne 0 ] || {
			echo "BAD  a power-on start at 333 MHz"
			bad=1
		}
		want dpll "$dpll" 664000000
	fi
	[ "$bad" -eq 0 ] || exit 1
	echo "PASS: a $1 MHz start"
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
read)
	case "$#:${1:-}" in
	0: | 1:333 | 1:666) show "${1:-}" ;;
	*) usage ;;
	esac
	;;
dump | extra)
	[ $# -eq 0 ] || usage
	"$cmd"
	;;
*) usage ;;
esac

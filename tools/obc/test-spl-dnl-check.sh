#!/bin/sh
set -eu

[ $# -eq 1 ] || {
	echo "usage: test-spl-dnl-check.sh DISASSEMBLY (objdump -d --no-show-raw-insn of u-boot-spl)" >&2
	exit 2
}
dis=$1
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/spl-dnl-test.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
pass=0
fail=0

check() {
	python3 -I "$here/spl-dnl-check.py" "$1" >"$tmp/out" 2>&1
}

line_of() {
	awk -v fn="$1" -v re="$2" -v pick="$3" '
		/^[0-9a-f]+ <[^>]+>:$/ { inside = ($2 == "<" fn ">:"); next }
		inside && $0 ~ re { n = NR; if (pick == "first") { print n; exit } }
		END { if (pick == "last" && n) print n }
	' "$dis"
}

mutate() {
	name=$1 fn=$2 re=$3 pick=$4 action=$5
	n=$(line_of "$fn" "$re" "$pick")
	if [ -z "$n" ]; then
		fail=$((fail + 1))
		echo "FAIL $name: no line matches in $fn"
		return
	fi
	awk -v n="$n" -v action="$action" '
		NR != n { print; next }
		action == "delete" { next }
		action ~ /^insn:/ { sub(/:[ \t]+.*/, ":\t" substr(action, 6)); print; next }
		action ~ /^sub:/ { split(substr(action, 5), p, "|"); sub(p[1], p[2]); print; next }
	' "$dis" >"$tmp/mutant"
	if check "$tmp/mutant"; then
		fail=$((fail + 1))
		echo "FAIL $name: not caught"
	else
		pass=$((pass + 1))
		echo "ok   $name: $(head -1 "$tmp/out")"
	fi
}

if check "$dis"; then
	pass=$((pass + 1))
	echo "ok   the build passes: $(cat "$tmp/out")"
else
	fail=$((fail + 1))
	cat "$tmp/out"
	echo "FAIL the build does not pass"
fi

mutate "0008 without spl_board_prepare_for_boot" wv_guard_failed '<spl_board_prepare_for_boot>' first delete
mutate "0002 without spl_board_prepare_for_boot" board_init_r '<spl_board_prepare_for_boot>' last delete
mutate "0010 without the restart in wv_guard_failed" wv_guard_failed '[ \t]str[ \t]+w' first delete
mutate "0010 without the last restart in board_spl_boot_failed" board_spl_boot_failed '[ \t]str[ \t]+w' last delete
mutate "a call after the last restart in board_spl_boot_failed" board_spl_boot_failed '[ \t]ldp[ \t]' last 'insn:bl	1df8 <wv_emmc>'
mutate "0002 without board_spl_boot_failed" board_init_r '<board_spl_boot_failed>' first delete
mutate "0008 passes 1" wv_guard_failed 'mov[ \t]+w0, #0x2' last 'sub:#0x2|#0x1'
mutate "0002 with a call between prepare and download mode" board_init_r 'mov[ \t]+w0, #0x2' last 'insn:bl	1df8 <wv_emmc>'
mutate "0002 download mode dropped" board_init_r '<back_to_bootrom>' first delete
mutate "0010 restarts another register" wv_guard_failed '#0xff1e' first 'sub:#0xff1e|#0xff1f'
mutate "spl_board_prepare_for_boot without cleanup_before_linux" spl_board_prepare_for_boot '<cleanup_before_linux>' first delete
mutate "board_init_f download mode after enable_caches" board_init_f '<timer_init>' first 'insn:bl	1528 <enable_caches>'
mutate "a conditional branch to back_to_bootrom" board_init_r '<printf>' last 'insn:b.eq	4ac <back_to_bootrom>'
mutate "back_to_bootrom by address" board_init_r '<printf>' last 'insn:adr	x1, 4ac <back_to_bootrom>'
mutate "longjmp from another function" board_init_r '<printf>' last 'insn:bl	1c40 <longjmp>'
mutate "0010 writes 0x77" wv_guard_failed 'mov[ \t]+w1, #0x76' first 'sub:#0x76|#0x77'
mutate "cleanup_before_linux without dcache_disable" cleanup_before_linux '<dcache_disable>' first delete
mutate "a conditional branch in cleanup_before_linux" cleanup_before_linux '<invalidate_icache_all>' first 'insn:cbz	w0, c64 <cleanup_before_linux+0x20>'
mutate "board_init_f back into download mode after enable_caches" board_init_f '<enable_caches>' first 'insn:b	738 <board_init_f+0x48>'
call=$(line_of board_init_r '<back_to_bootrom>' last)
call_addr=$(sed -n "${call}p" "$dis" | awk -F: '{ gsub(/ /, "", $1); print $1 }')
mutate "a branch into the gap before download mode" board_init_r '<printf>' first "insn:b.ne	$call_addr <board_init_r>"
sed 's/^\([0-9a-f]*\) <board_init_f>:$/\1 <board_init_g>:/' "$dis" >"$tmp/mutant"
if ! grep -q '<board_init_g>:$' "$tmp/mutant"; then
	fail=$((fail + 1))
	echo "FAIL download mode in another function: no board_init_f"
elif check "$tmp/mutant"; then
	fail=$((fail + 1))
	echo "FAIL download mode in another function: not caught"
else
	pass=$((pass + 1))
	echo "ok   download mode in another function: $(head -1 "$tmp/out")"
fi

echo "$pass passed, $fail failed"
[ "$fail" = 0 ]

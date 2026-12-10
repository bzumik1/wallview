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
	name=$1 fn=$2 re=$3 pick=$4 action=$5 want=$6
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
		action ~ /^before:/ { line = $0; sub(/:[ \t]+.*/, ":\t" substr(action, 8), line); print line; print; next }
		action ~ /^after:/ { line = $0; sub(/:[ \t]+.*/, ":\t" substr(action, 7), line); print; print line; next }
		action ~ /^sub:/ { split(substr(action, 5), p, "|"); sub(p[1], p[2]); print; next }
	' "$dis" >"$tmp/mutant"
	caught "$name" "$want"
}

caught() {
	if check "$tmp/mutant"; then
		fail=$((fail + 1))
		echo "FAIL $1: not caught"
	elif grep -qE "$2" "$tmp/out"; then
		pass=$((pass + 1))
		echo "ok   $1: $(grep -E "$2" "$tmp/out" | head -1)"
	else
		fail=$((fail + 1))
		echo "FAIL $1: caught for another reason: $(head -1 "$tmp/out")"
	fi
}

rename() {
	sed "s/^\([0-9a-f]*\) <$2>:\$/\1 <$3>:/" "$dis" >"$tmp/mutant"
	if grep -q "<$3>:\$" "$tmp/mutant"; then
		caught "$1" "$4"
	else
		fail=$((fail + 1))
		echo "FAIL $1: no $2"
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

inside() {
	entry=$(awk -v fn="$1" '/^[0-9a-f]+ <[^>]+>:$/ && $2 == "<" fn ">:" { print $1; exit }' "$dis")
	printf '%x <%s+0x%x>' $((0x${entry:-0} + $2)) "$1" "$2"
}

nodirect="back_to_bootrom not directly after spl_board_prepare_for_boot"
norestart="no watchdog restart before spl_board_prepare_for_boot"
noend="board_spl_boot_failed: no watchdog restart after its last call"
mutate "0008 without spl_board_prepare_for_boot" wv_guard_failed '<spl_board_prepare_for_boot>' first delete "wv_guard_failed\+0x[0-9a-f]+: $nodirect"
mutate "0002 without spl_board_prepare_for_boot" board_init_r '<spl_board_prepare_for_boot>' last delete "board_init_r\+0x[0-9a-f]+: $nodirect"
mutate "0010 without the restart in wv_guard_failed" wv_guard_failed '[ \t]str[ \t]+w' first delete "wv_guard_failed\+0x[0-9a-f]+: $norestart"
mutate "0010 without the last restart in board_spl_boot_failed" board_spl_boot_failed '[ \t]str[ \t]+w' last delete "$noend"
mutate "a call after the last restart in board_spl_boot_failed" board_spl_boot_failed '[ \t]ldp[ \t]' last 'insn:bl	1df8 <wv_emmc>' "$noend"
mutate "a second ret in board_spl_boot_failed" board_spl_boot_failed '[ \t]dmb[ \t]' last 'insn:ret' "board_spl_boot_failed: expected one ret, as its last instruction"
mutate "an instruction after the ret of board_spl_boot_failed" board_spl_boot_failed '[ \t]ret' last 'after:nop' "board_spl_boot_failed: expected one ret, as its last instruction"
mutate "a conditional exit from board_spl_boot_failed before its last restart" board_spl_boot_failed '[ \t]dmb[ \t]' last 'insn:b.ne	2004 <wv_guard+0x90>' "board_spl_boot_failed: leaves by a branch"
mutate "0002 without board_spl_boot_failed" board_init_r '<board_spl_boot_failed>' first delete "board_init_r\+0x[0-9a-f]+: $norestart"
mutate "0008 passes 1" wv_guard_failed 'mov[ \t]+w0, #0x2' last 'sub:#0x2|#0x1' "wv_guard_failed\+0x[0-9a-f]+: back_to_bootrom without w0 = 2"
mutate "0002 with a call between prepare and download mode" board_init_r 'mov[ \t]+w0, #0x2' last 'before:bl	1df8 <wv_emmc>' "board_init_r\+0x[0-9a-f]+: $nodirect"
mutate "0002 download mode dropped" board_init_r '<back_to_bootrom>' first delete "board_init_r: no download mode call"
mutate "0010 restarts another register" wv_guard_failed '#0xff1e' first 'sub:#0xff1e|#0xff1f' "wv_guard_failed\+0x[0-9a-f]+: $norestart"
mutate "0010 value overwritten by ldpsw" wv_guard_failed '[ \t]str[ \t]+w' first 'before:ldpsw	x2, x1, [sp]' "wv_guard_failed\+0x[0-9a-f]+: $norestart"
mutate "0010 value overwritten by swp" wv_guard_failed '[ \t]str[ \t]+w' first 'before:swp	w2, w1, [x3]' "wv_guard_failed\+0x[0-9a-f]+: $norestart"
mutate "0010 writes 0x77" wv_guard_failed 'mov[ \t]+w1, #0x76' first 'sub:#0x76|#0x77' "wv_guard_failed\+0x[0-9a-f]+: $norestart"
mutate "spl_board_prepare_for_boot without cleanup_before_linux" spl_board_prepare_for_boot '<cleanup_before_linux>' first delete "spl_board_prepare_for_boot does not call cleanup_before_linux"
mutate "cleanup_before_linux without dcache_disable" cleanup_before_linux '<dcache_disable>' first delete "cleanup_before_linux does not call dcache_disable"
mutate "a conditional branch in cleanup_before_linux" cleanup_before_linux '<invalidate_icache_all>' first 'insn:cbz	w0, c64 <cleanup_before_linux+0x20>' "cleanup_before_linux: a branch or return before it calls dcache_disable"
mutate "cleanup_before_linux returns before icache_disable" cleanup_before_linux '<icache_disable>' first 'before:ret' "cleanup_before_linux: a branch or return before it calls icache_disable, dcache_disable"
mutate "spl_board_prepare_for_boot returns before cleanup_before_linux" spl_board_prepare_for_boot '<cleanup_before_linux>' first 'before:ret' "spl_board_prepare_for_boot: a branch or return before it calls cleanup_before_linux"
mutate "board_init_f without enable_caches" board_init_f '<enable_caches>' first delete "board_init_f does not call enable_caches"
mutate "board_init_f download mode after enable_caches" board_init_f '<timer_init>' first 'insn:bl	1528 <enable_caches>' "board_init_f: back_to_bootrom reachable after enable_caches"
dnl_f=$(sed -n "$(line_of board_init_f '<back_to_bootrom>' first)p" "$dis" | awk -F: '{ gsub(/ /, "", $1); print $1 }')
mutate "board_init_f back into download mode after enable_caches" board_init_f '<preloader_console_init>' first "insn:b	$dnl_f <board_init_f>" "board_init_f: back_to_bootrom reachable after enable_caches"
dram_f=$(sed -n "$(line_of board_init_f '<dram_init>' first)p" "$dis" | awk -F: '{ gsub(/ /, "", $1); print $1 }')
mutate "board_init_f back to dram_init after enable_caches" board_init_f '<preloader_console_init>' first "insn:b	$dram_f <board_init_f>" "board_init_f: back_to_bootrom reachable after enable_caches"
mutate "an indirect branch after enable_caches" board_init_f '<preloader_console_init>' first 'insn:br	x1' "board_init_f: an indirect branch after enable_caches"
mutate "a call into the middle of enable_caches before download mode" board_init_f '<timer_init>' first "insn:bl	$(inside enable_caches 8)" "board_init_f: back_to_bootrom reachable after enable_caches"
mutate "spl_board_prepare_for_boot into the middle of cleanup_before_linux" spl_board_prepare_for_boot '<cleanup_before_linux>' first "insn:b	$(inside cleanup_before_linux 32)" "spl_board_prepare_for_boot does not call cleanup_before_linux"
mutate "cleanup_before_linux into the middle of dcache_disable" cleanup_before_linux '<dcache_disable>' first "insn:bl	$(inside dcache_disable 128)" "cleanup_before_linux does not call dcache_disable"
mutate "0002 into board_spl_boot_failed past its last restart" board_init_r '<board_spl_boot_failed>' first "insn:bl	$(inside board_spl_boot_failed 52)" "board_init_r\+0x[0-9a-f]+: $norestart"
mutate "0002 into board_spl_boot_failed past its prologue" board_init_r '<board_spl_boot_failed>' first "insn:bl	$(inside board_spl_boot_failed 12)" "board_init_r\+0x[0-9a-f]+: $norestart"
mutate "0008 into the middle of spl_board_prepare_for_boot" wv_guard_failed '<spl_board_prepare_for_boot>' first "insn:bl	$(inside spl_board_prepare_for_boot 4)" "wv_guard_failed\+0x[0-9a-f]+: $nodirect"
mutate "0002 into the middle of back_to_bootrom" board_init_r '<back_to_bootrom>' first "insn:bl	$(inside back_to_bootrom 12)" "board_init_r\+0x[0-9a-f]+: refers to back_to_bootrom other than by b or bl to its entry"
mutate "a conditional branch to back_to_bootrom" board_init_r '<printf>' last 'insn:b.eq	4ac <back_to_bootrom>' "refers to back_to_bootrom other than by b or bl"
mutate "back_to_bootrom by address" board_init_r '<printf>' last 'insn:adr	x1, 4ac <back_to_bootrom>' "refers to back_to_bootrom other than by b or bl"
mutate "longjmp from another function" board_init_r '<printf>' last 'insn:bl	1c40 <longjmp>' "board_init_r: refers to longjmp"
addr_before() {
	awk -v fn="$1" -v re="$2" '
		/^[0-9a-f]+ <[^>]+>:$/ { inside = ($2 == "<" fn ">:"); next }
		inside { split($0, f, ":"); gsub(/ /, "", f[1]); if ($0 ~ re) { print prev; exit } prev = f[1] }
	' "$dis"
}
mov_addr=$(addr_before board_init_r '<back_to_bootrom>')
prep_addr=$(sed -n "$(line_of board_init_r '<spl_board_prepare_for_boot>' last)p" "$dis" | awk -F: '{ gsub(/ /, "", $1); print $1 }')
mutate "a branch into the gap between prepare and download mode" board_init_r '<printf>' first "insn:b.ne	$mov_addr <board_init_r>" "board_init_r\+0x[0-9a-f]+: a branch target between spl_board_prepare_for_boot and back_to_bootrom"
mutate "a branch into the gap between the restart and prepare" board_init_r '<printf>' first "insn:b.ne	$prep_addr <board_init_r>" "board_init_r\+0x[0-9a-f]+: a branch target between the watchdog restart and spl_board_prepare_for_boot"
rename "download mode in another function" board_init_f board_init_g "board_init_g\+0x[0-9a-f]+: $nodirect"
rename "a second wv_guard_failed" wv_guard wv_guard_failed "wv_guard_failed is defined more than once"

echo "$pass passed, $fail failed"
[ "$fail" = 0 ]

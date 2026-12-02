#!/bin/bash
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/../.." && pwd)
SRC=${CSTFW_SRC:-$REPO/tools/touchfw/cstfw.c}
OUT=${OUT:-$REPO/out/touchfw-proof}
VM=${LIMA_VM:-wallview}
CC='~/build/br/host/bin/aarch64-none-linux-gnu-gcc'
CFLAGS='-O2 -Wall -Wextra -Werror'
NAMES='enter_boot boot_check image_checksum load_image flash_once flash boot_probe boot_poll peek watch w3 w3r wr5'
MESSAGES='attempt |page .* written|programmed and verified|chip before:|recover:|boot mode|boot-probe|--erase-and-program|image %s'

limactl list "$VM" 2>/dev/null | grep -q Running || { echo "Lima VM $VM is not running: stop and report (never start it)"; exit 3; }
mkdir -p "$OUT"
vm_cc() {
	limactl shell "$VM" -- bash -c 'd=$(mktemp -d); trap "rm -rf $d" EXIT; cat > $d/cstfw.c; '"$CC"' '"$1"' -o $d/out $d/cstfw.c >&2 && cat $d/out' <"$SRC"
}
shasum -a 256 "$SRC"
vm_cc "$CFLAGS" >"$OUT/cstfw" || { echo "normal build failed"; exit 1; }
vm_cc "$CFLAGS -DCSTFW_RECORD_ONLY" >"$OUT/cstfw-rec" || { echo "record-only build failed"; exit 1; }
vm_cc "-E" >"$OUT/cstfw.i" || exit 1
vm_cc "-E -DCSTFW_RECORD_ONLY" >"$OUT/cstfw-rec.i" || exit 1
chmod +x "$OUT/cstfw" "$OUT/cstfw-rec"
NM=$(xcrun -f llvm-nm 2>/dev/null || command -v llvm-nm)
OBJDUMP=$(xcrun -f llvm-objdump 2>/dev/null || command -v llvm-objdump)

hits_tu() {
	awk '/^# [0-9]+ "/ { own = ($3 ~ /cstfw\.c"$/); next } own' "$1" >"$1.own"
	{
		grep -o -i -w '0xa0' "$1.own"
		for n in $NAMES; do grep -o -E "\<$n[[:space:]]*\(" "$1.own" | head -1; done
	} | sort | uniq -c | tr -s ' ' | tr '\n' ';'
}

hits_nm() {
	"$NM" "$1" | awk '{ print $NF }' | grep -x -E "$(echo "$NAMES" | tr ' ' '|')" | tr '\n' ' '
}

hits_strings() {
	strings -a "$1" | grep -E "$MESSAGES" | head -5 | tr '\n' ';'
}

usage_line() {
	strings -a "$1" | grep -E '^usage: ' | head -1
}

hits_objdump() {
	"$OBJDUMP" -d --no-show-raw-insn "$1" | grep -E '\bmov[zk]?[[:space:]]+[wx][0-9]+, #0x([0-9a-f]*)a0\b' | head -5 | tr -s ' \t' ' ' | tr '\n' ';'
}

fail=0
report() {
	local name=$1 rec=$2 normal=$3
	if [ -z "$rec" ] && [ -n "$normal" ]; then
		echo "proof $name: record-only build clean; normal build hits ($normal) as required"
	else
		echo "proof $name: FAIL (record-only: '${rec:-none}', normal: '${normal:-none}')"
		fail=1
	fi
}

report "1 translation unit" "$(hits_tu "$OUT/cstfw-rec.i")" "$(hits_tu "$OUT/cstfw.i")"
report "2a symbols" "$(hits_nm "$OUT/cstfw-rec")" "$(hits_nm "$OUT/cstfw")"
report "2b own messages" "$(hits_strings "$OUT/cstfw-rec")" "$(hits_strings "$OUT/cstfw")"
report "2c 0xa0 immediates" "$(hits_objdump "$OUT/cstfw-rec")" "$(hits_objdump "$OUT/cstfw")"
u=$(usage_line "$OUT/cstfw-rec")
if [ "$u" = "usage: cstfw-rec reset|restore" ]; then
	echo "proof 2d usage text: '$u'"
else
	echo "proof 2d usage text: FAIL ('$u')"
	fail=1
fi
shasum -a 256 "$OUT/cstfw" "$OUT/cstfw-rec"
[ "$fail" = 0 ] && echo "RESULT: PASS" || echo "RESULT: FAIL"
exit "$fail"

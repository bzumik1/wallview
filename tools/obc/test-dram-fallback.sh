#!/bin/sh
set -eu

[ $# -eq 2 ] || {
	echo "usage: $0 UBOOT_TREE SANDBOX_UBOOT" >&2
	exit 2
}
tree=$1
sandbox=$(cd "$(dirname "$2")" && pwd)/$(basename "$2")
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
failures=0
checks=0

sed -n 's/^#define CONFIG_EXTRA_ENV_TEXT "\(.*\)"$/\1/p' "$tree/include/generated/environment.h" |
	sed 's/\\0/\n/g' | grep '^wv_' >"$tmp/built"
for line in wv_osreg=0xff0102 wv_wdt=0xff1e00; do
	grep -qxF "$line" "$tmp/built" || {
		echo "FAIL $line is not in the built environment" >&2
		exit 1
	}
done
grep -q '^wv_boot= *mw.l 0xff2b00c0 1; *run wv_dram; *if run wv_load; then' "$tmp/built" || {
	echo "FAIL wv_boot does not judge the start before it loads the loader" >&2
	exit 1
}
grep -q '^wv_fallback=.*sleep 60 *$' "$tmp/built"
grep '^wv_boot=.*fdt move .*run wv_pmic &&.*bootm' -q "$tmp/built"
sed -e '/^wv_fallback=/s/sleep 60/sleep 0/' -e 's/^wv_iface=.*/wv_iface=host/' -e 's/^wv_img=.*/wv_img=0x2000000/' \
	-e 's/^wv_osreg=.*/wv_osreg=0x10002/' -e 's/^wv_wdt=.*/wv_wdt=0x10010/' "$tmp/built" >"$tmp/env"

check() {
	checks=$((checks + 1))
	if [ "$2" != "$3" ]; then
		failures=$((failures + 1))
		echo "FAIL $1: $2, expected $3"
	fi
}

sandbox_run() {
	(cd "$tmp" && timeout 60 "$sandbox" -c "$1" </dev/null 2>&1) | tr -d '\r' >"$tmp/log"
}

disk() {
	truncate -s 4M "$tmp/disk"
	sgdisk -o -n "1:2048:6143" -c "1:$2" "$tmp/disk" >/dev/null 2>&1
	printf "$1" | dd of="$tmp/disk" bs=512 seek=$((2048 + 2046)) conv=sync,notrunc 2>/dev/null
}

start() {
	sandbox_run "host bind 0 disk; host load hostfs - 100000 env; env import -t 100000 \$filesize; \
mw.l 1000214 $1; mw.l 100021c $2; mw.l 1001004 ffffffff; mw.l 100100c ffffffff; \
run wv_dram; echo WDT; md.l 1001004 1; md.l 100100c 1; echo DONE"
	grep -qx DONE "$tmp/log" || {
		echo "FAIL the sandbox did not finish" >&2
		cat "$tmp/log" >&2
		exit 1
	}
	torr=$(sed -n 's/^01001004: \([0-9a-f]*\).*/\1/p' "$tmp/log")
	crr=$(sed -n 's/^0100100c: \([0-9a-f]*\).*/\1/p' "$tmp/log")
	case "$torr $crr" in
	"00000000 00000076") result=reset ;;
	"ffffffff ffffffff") result=boot ;;
	*) result="torr=$torr crr=$crr" ;;
	esac
}

while read -r want tries; do
	disk "$tries" misc
	start 57444d02 57565401
	check "666 MHz, sector '$tries'" "$result" "$want"
	start 57444d02 57565402
	check "second start after a SoC reset, sector '$tries'" "$result" boot
	start 0 57565401
	check "never 666 MHz, sector '$tries'" "$result" boot
done <<'E2'
boot WALLVIEW-TRIES=0
reset WALLVIEW-TRIES=1
reset WALLVIEW-TRIES=2
reset WALLVIEW-TRIES=9
reset WALLVIEW-TRIES=00
reset WALLVIEW-TRIES=01
reset WALLVIEW-TRIES=10
reset WALLVIEW-TRIES=90
reset WALLVIEW-TRIES=9999
reset WALLVIEW-TRIES=
reset \\000
E2

disk WALLVIEW-TRIES=1 misc
for status in 57444d01 57444d03 57444d04 57444d05 57444d14; do
	start "$status" 57565401
	check "OS_REG5 $status" "$result" boot
done
start 57444d02 0
check "no try counter" "$result" boot
disk WALLVIEW-TRIES=0 other
start 57444d02 57565401
check "no misc partition" "$result" reset

for property in "rockchip,system-power-controller;" ""; do
	cat >"$tmp/dts" <<E3
/dts-v1/;
/ {
	i2c@ff180000 {
		pmic@20 {
			compatible = "rockchip,rk809";
			$property
			wakeup-source;
		};
	};
};
E3
	dtc -q -I dts -O dtb -o "$tmp/dtb" "$tmp/dts"
	sandbox_run "host load hostfs - 100000 env; env import -t 100000 \$filesize; host load hostfs - 3000000 dtb; \
fdt addr 3000000; run wv_pmic && echo GOES-ON; fdt print /i2c@ff180000/pmic@20; echo DONE"
	check "the boot goes on (${property:-no property})" "$(grep -cx GOES-ON "$tmp/log")" 1
	check "no PMIC restart left (${property:-no property})" "$(grep -c power-controller "$tmp/log")" 0
	check "the rest stays (${property:-no property})" "$(grep -c -e rk809 -e wakeup-source "$tmp/log")" 2
done

echo "test-dram-fallback: $checks checks, $failures failures"
[ "$failures" -eq 0 ]

#!/bin/sh
set -u

usage() {
	echo "usage: $0 root@PANEL U_BOOT_BIN SHA256 'LOCK OWNER TEXT'" >&2
	exit 2
}

[ $# -eq 4 ] || usage

panel=$1
bin=$2
want_sum=$3
owner=$4
repo=$(cd "$(dirname "$0")/../.." && pwd)

fail() {
	echo "STOP: $*" >&2
	exit 1
}

on_panel() {
	ssh -o BatchMode=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR \
		-o ConnectTimeout=10 -o ServerAliveInterval=5 -o ServerAliveCountMax=3 -o IPQoS=none "$panel" "$1"
}

rst_bits() {
	v=$(on_panel 'devmem 0xff2b00b4 32') || return 1
	echo $((v & 0x3f))
}

cmin_bits() {
	v=$(on_panel 'sed -n "s/^c6: //p" /sys/kernel/debug/regmap/0-0020/registers') || return 1
	[ -n "$v" ] || return 1
	echo $((0x$v & 0x60))
}

check_lock() {
	status=$("$repo/tools/panel-lock.sh" "$panel" status) || fail "cannot read the panel lock"
	case "$status" in
	*"held by: $owner since"*) ;;
	*) fail "panel lock is not held by \"$owner\": $status" ;;
	esac
}

healthy() {
	state=$(on_panel 'wallview-state status 2>/dev/null' 2>/dev/null)
	booted=$(printf '%s\n' "$state" | sed -n 's/^booted=//p' | tr AB ab)
	printf '%s\n' "$state" | grep -qx 'tries=0' &&
		[ -n "$booted" ] && printf '%s\n' "$state" | grep -qx "slot_${booted}_status=good"
}

wait_healthy() {
	seconds=$1
	while [ "$seconds" -gt 0 ]; do
		healthy && return 0
		sleep 20
		seconds=$((seconds - 20))
	done
	return 1
}

have_sum=$(shasum -a 256 "$bin" | cut -d' ' -f1)
[ "$have_sum" = "$want_sum" ] || fail "$bin has sha256 $have_sum, expected $want_sum"
[ "$(dd if="$bin" bs=1 skip=56 count=4 2>/dev/null)" = "ARMd" ] || fail "$bin has no arm64 Image header"

check_lock
healthy || fail "the panel is not healthy (tries=0 and booted slot good)"
[ "$(rst_bits)" = 0 ] || fail "CRU_GLB_RST_ST bits 5:0 are not 0; run reboot first"
[ "$(cmin_bits)" = 0 ] || fail "BUCK4_CMIN bits 0x60 are not 0; run reboot first"
echo "before: lock held, healthy, CRU_GLB_RST_ST bits 5:0 and BUCK4_CMIN bits 0x60 are 0"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
python3 -I -c '
import struct
import sys

data = bytearray(open(sys.argv[1], "rb").read())
size = struct.unpack_from("<Q", data, 16)[0]
padded = max(size, (len(data) + 0xfff) & ~0xfff)
struct.pack_into("<Q", data, 16, padded)
open(sys.argv[2], "wb").write(data)
print(f"Image header image_size {size:#x} -> {padded:#x}, file {len(data):#x}")
' "$bin" "$work/wv-uboot.bin" || fail "cannot pad the Image header"
kexec_sum=$(shasum -a 256 "$work/wv-uboot.bin" | cut -d' ' -f1)

boot_id=$(on_panel 'cat /proc/sys/kernel/random/boot_id') || fail "cannot read boot_id"
echo "RK809 BUCK4_CMIN before: $(on_panel 'grep ^c6: /sys/kernel/debug/regmap/0-0020/registers')"
echo "CRU_GLB_RST_CON before: $(on_panel 'devmem 0xff2b00c0 32'), CRU_GLB_RST_ST before: $(on_panel 'devmem 0xff2b00b4 32')"
on_panel 'cat > /tmp/wv-uboot.bin' <"$work/wv-uboot.bin" || fail "copy to the panel failed"
on_panel "sha256sum /tmp/wv-uboot.bin | grep -q '^$kexec_sum '" || fail "copy on the panel does not match"
on_panel 'kexec -c -l /tmp/wv-uboot.bin' || fail "kexec load failed; nothing changed"
echo "loaded; starting kexec at $(date -u +%H:%M:%S) UTC"
on_panel 'sync; (end=$(($(date +%s) + 7)); last=$(devmem 0xff1e0008); while [ "$(date +%s)" -lt "$end" ]; do now=$(devmem 0xff1e0008); [ $((now)) -gt $((last)) ] && break; last=$now; done; kexec -e) </dev/null >/dev/null 2>&1 &'

sleep 60
seconds=300
until on_panel true 2>/dev/null; do
	seconds=$((seconds - 10))
	[ "$seconds" -gt 0 ] || fail "Linux not back on SSH within 6 minutes; power-cycle switch.zasuvka"
	sleep 10
done
echo "Linux back at $(date -u +%H:%M:%S) UTC"
[ "$(on_panel 'cat /proc/sys/kernel/random/boot_id')" != "$boot_id" ] ||
	fail "same boot_id: kexec -e did not run; unload it with kexec -u"
"$repo/tools/panel-lock.sh" "$panel" acquire "$owner" >/dev/null || echo "WARNING: could not retake the lock"
echo "RK809 BUCK4_CMIN after: $(on_panel 'grep ^c6: /sys/kernel/debug/regmap/0-0020/registers')"
echo "CRU_GLB_RST_CON after: $(on_panel 'devmem 0xff2b00c0 32'), CRU_GLB_RST_ST after: $(on_panel 'devmem 0xff2b00b4 32')"

rst=$(rst_bits)
cmin=$(cmin_bits)
echo "CRU_GLB_RST_ST bits 5:0: $rst, BUCK4_CMIN bits 0x60: $cmin"
wait_healthy 900 || fail "not healthy within 15 minutes"
echo "after: healthy (tries=0, booted slot good)"
case "$rst:$cmin" in
0:96) echo "PASS: U-Boot proper ran and the loader started without a reset" ;;
8:96) echo "FAIL: U-Boot proper ran, then the watchdog reset through the vendor chain" ;;
8:0) echo "FAIL: the watchdog reset before U-Boot proper probed the RK809" ;;
0:0) echo "UNKNOWN: a PMIC restart cleared the evidence" ;;
*) echo "UNKNOWN: other reset bits; a reset while CRU_GLB_RST_CON was 0x3" ;;
esac

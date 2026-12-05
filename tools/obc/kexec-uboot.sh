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

chain_probe='
part() {
	for u in /sys/class/block/*/uevent; do
		grep -qx "PARTNAME=$1" "$u" && sed -n "s/^DEVNAME=//p" "$u"
	done | head -n 1
}
misc=$(part misc)
rec=$(part recovery)
[ -n "$misc" ] && [ -n "$rec" ] || { echo unknown; exit 0; }
log=$(dd if=/dev/$misc bs=512 skip=2048 count=2048 2>/dev/null | tr -d "\0")
case "$(printf "%s\n" "$log" | head -n 1)" in
"WALLVIEW-LOG stage=loader label=loader-tries-"*) ;;
*) echo unknown; exit 0 ;;
esac
got=$(printf "%s\n" "$log" | sed -n "/^--- cmdline\$/{n;p;q;}" | sed "s/ *\$//")
want=$(dd if=/dev/$rec bs=1 skip=64 count=512 2>/dev/null | tr -d "\0" | sed "s/ *\$//")
case "$got" in
*androidboot.* | *smatekroserialno*) echo vendor; exit 0 ;;
esac
[ -n "$want" ] && [ "$got" = "$want" ] && echo open || echo unknown
'

loader_lines='
for u in /sys/class/block/*/uevent; do
	grep -qx "PARTNAME=misc" "$u" && misc=$(sed -n "s/^DEVNAME=//p" "$u")
done
dd if=/dev/$misc bs=512 skip=2048 count=2048 2>/dev/null | tr -d "\0" |
	grep -E "Machine model|reserved mem|dw_wdt|watchdog|Memory:" | head -n 12
'

boot_chain() {
	on_panel "$chain_probe" 2>/dev/null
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
[ "$(boot_chain)" = vendor ] || fail "the current boot is not reported as vendor"
echo "before: lock held, healthy, boot chain vendor"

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

chain=$(boot_chain)
echo "boot chain: $chain"
echo "loader log lines:"
on_panel "$loader_lines" 2>/dev/null | sed 's/^/  /'
wait_healthy 900 || fail "not healthy within 15 minutes"
echo "after: healthy (tries=0, booted slot good)"
case "$chain" in
open) echo "PASS: U-Boot proper booted the loader" ;;
vendor) echo "FAIL: the watchdog or a reset returned through the vendor chain" ;;
*) echo "UNKNOWN: boot chain $chain" ;;
esac

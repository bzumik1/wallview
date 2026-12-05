#!/bin/sh
set -u

usage() {
	echo "usage: $0 root@PANEL U_BOOT_BIN SHA256 CNTVCT_BIN CNTVCT_SHA256 'LOCK OWNER TEXT'" >&2
	exit 2
}

[ $# -eq 6 ] || usage

panel=$1
bin=$2
want_sum=$3
cntvct_bin=$4
cntvct_sum=$5
owner=$6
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

counter_s() {
	out=$(on_panel 'cat > /tmp/wv-cntvct && chmod 755 /tmp/wv-cntvct && /tmp/wv-cntvct; rm -f /tmp/wv-cntvct' <"$cntvct_bin") || return 1
	echo "cntvct: $out" >&2
	printf '%s\n' "$out" | sed -n 's/^counter_s=\([0-9]*\)\..*/\1/p'
}

progress() {
	v=$(on_panel 'devmem 0xff01021c 32') || { echo "OS_REG7: cannot read"; return; }
	echo "OS_REG7: $v tag $(((v >> 28) & 15)) code $(((v >> 16) & 0xfff)) counter_16 $((v & 0xffff))"
	[ -z "${c0:-}" ] || [ $((v)) = 0 ] || [ $(((v >> 28) & 15)) = 12 ] || echo "OS_REG7: written about $(((((v & 0xffff) / 16) - c0 % 4096 + 4096) % 4096)) s (mod 4096) after the counter read before kexec -e"
}

retake_lock() {
	"$repo/tools/panel-lock.sh" "$panel" acquire "$owner" >/dev/null || echo "WARNING: could not retake the lock"
}

wait_new_boot() {
	seconds=$2
	while [ "$seconds" -gt 0 ]; do
		id=$(on_panel 'cat /proc/sys/kernel/random/boot_id' 2>/dev/null)
		[ -n "$id" ] && [ "$id" != "$1" ] && return 0
		sleep 10
		seconds=$((seconds - 10))
	done
	return 1
}

wait_ssh() {
	seconds=$1
	until on_panel true 2>/dev/null; do
		seconds=$((seconds - 10))
		[ "$seconds" -gt 0 ] || return 1
		sleep 10
	done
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
have_sum=$(shasum -a 256 "$cntvct_bin" | cut -d' ' -f1)
[ "$have_sum" = "$cntvct_sum" ] || fail "$cntvct_bin has sha256 $have_sum, expected $cntvct_sum"

check_lock
healthy || fail "the panel is not healthy (tries=0 and booted slot good)"
[ "$(rst_bits)" = 0 ] || fail "CRU_GLB_RST_ST bits 5:0 are not 0; run reboot first"
[ "$(cmin_bits)" = 0 ] || fail "BUCK4_CMIN bits 0x60 are not 0; run reboot first"
echo "before: lock held, healthy, CRU_GLB_RST_ST bits 5:0 and BUCK4_CMIN bits 0x60 are 0"
regs=$(on_panel 'cat /sys/kernel/debug/regmap/0-0020/registers') || fail "cannot read the RK809 registers"
for want in c4:5f cc:10 ce:30 d0:10 d2:60 d8:6c da:30 dc:60; do
	have=$(printf '%s\n' "$regs" | sed -n "s/^${want%:*}: //p")
	case "$have" in [0-9a-f][0-9a-f]) ;; *) fail "RK809 ${want%:*} is ${have:-unreadable}; stop" ;; esac
	[ $((0x$have & 0x7f)) = $((0x${want#*:})) ] || fail "RK809 ${want%:*} is ${have:-unreadable}, U-Boot would set ${want#*:} (low 7 bits); stop"
done
have=$(printf '%s\n' "$regs" | sed -n "s/^de: //p")
case "$have" in [0-9a-f][0-9a-f]) ;; *) fail "RK809 de is ${have:-unreadable}; stop" ;; esac
[ $((0x$have & 7)) = 6 ] || fail "RK809 de is ${have:-unreadable}, U-Boot would set 6 (low 3 bits); stop"
echo "RK809 voltage registers equal what the U-Boot autoset writes"
progress
on_panel 'devmem 0xff01021c 32 0'
[ "$(on_panel 'devmem 0xff01021c 32')" = 0x00000000 ] || fail "OS_REG7 did not clear"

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
t0_start=$(date +%s)
c0=$(counter_s)
t0_end=$(date +%s)
[ -n "$c0" ] || { on_panel 'kexec -u'; fail "cannot read the system counter; kexec unloaded"; }
[ "$c0" -ge 60 ] || { on_panel 'kexec -u'; fail "system counter $c0 s is below 60 s; kexec unloaded"; }
emmc=/sys/bus/platform/devices/ff390000.mmc/power
on_panel "echo on > $emmc/control && [ \"\$(cat $emmc/runtime_status)\" = active ]" || { on_panel "echo auto > $emmc/control; kexec -u"; fail "the eMMC host did not stay runtime active; kexec unloaded"; }
echo "eMMC host held runtime active (clocks and PD_MMC_NAND on); if kexec -e does not run, reboot or write auto to $emmc/control"
echo "loaded; starting kexec at $(date -u +%H:%M:%S) UTC"
on_panel 'sync; (end=$(($(date +%s) + 7)); last=$(devmem 0xff1e0008); while [ "$(date +%s)" -lt "$end" ]; do now=$(devmem 0xff1e0008); [ $((now)) -gt $((last)) ] && break; last=$now; done; kexec -e) </dev/null >/dev/null 2>&1 &'

sleep 60
wait_ssh 300 || fail "Linux not back on SSH within 6 minutes; power-cycle switch.zasuvka"
echo "Linux back at $(date -u +%H:%M:%S) UTC"
new_id=$(on_panel 'cat /proc/sys/kernel/random/boot_id') && [ -n "$new_id" ] || fail "cannot read boot_id after the trial"
[ "$new_id" != "$boot_id" ] || fail "same boot_id: kexec -e did not run; unload it with kexec -u"
retake_lock
t1_start=$(date +%s)
c1=$(counter_s)
t1_end=$(date +%s)
counter=no
if [ -n "$c1" ]; then
	delta=$((c1 - c0))
	low=$((t1_start - t0_end - 10))
	high=$((t1_end - t0_start + 10))
	echo "system counter advanced $delta s, wall clock $((low + 10))..$((high - 10)) s"
	[ "$delta" -ge "$low" ] && [ "$delta" -le "$high" ] && [ $((t1_end - t1_start)) -le 30 ] && counter=yes
else
	echo "cannot read the system counter after the trial"
fi
echo "system counter kept running through the trial: $counter"
echo "RK809 BUCK4_CMIN after: $(on_panel 'grep ^c6: /sys/kernel/debug/regmap/0-0020/registers')"
echo "CRU_GLB_RST_CON after: $(on_panel 'devmem 0xff2b00c0 32'), CRU_GLB_RST_ST after: $(on_panel 'devmem 0xff2b00b4 32')"
progress
on_panel 'devmem 0xff01021c 32 0'

rst=$(rst_bits)
cmin=$(cmin_bits)
echo "CRU_GLB_RST_ST bits 5:0: $rst, BUCK4_CMIN bits 0x60: $cmin"
wait_healthy 900 || fail "not healthy within 15 minutes"
echo "after: healthy (tries=0, booted slot good)"
result=
case "$rst:$cmin:$counter" in
0:96:yes) result=pass ;;
0:96:no) echo "UNKNOWN: BUCK4_CMIN 0x60 set and no reset bit, but the system counter restarted or could not be read" ;;
8:96:*) echo "FAIL: U-Boot proper ran, then the watchdog reset through the vendor chain" ;;
8:0:*) echo "FAIL: the watchdog reset before U-Boot proper probed the RK809" ;;
0:0:no) echo "UNKNOWN: no reset bit, BUCK4_CMIN 0x60 clear, the system counter restarted or could not be read (a PMIC restart?)" ;;
*) echo "UNKNOWN: CRU_GLB_RST_ST bits 5:0 $rst, BUCK4_CMIN bits 0x60 $cmin" ;;
esac
if [ "$result" != pass ]; then
	[ "$cmin" != 96 ] || echo "BUCK4_CMIN bits 0x60 are set: reboot and check they cleared, otherwise power-cycle switch.zasuvka"
	exit 1
fi

echo "PASS: U-Boot proper ran, the loader and the slot started without a reset; reboot to clear BUCK4_CMIN"
boot_id=$(on_panel 'cat /proc/sys/kernel/random/boot_id') || fail "cannot read boot_id; reboot and check BUCK4_CMIN by hand"
check_lock
on_panel 'reboot' </dev/null >/dev/null 2>&1
sleep 60
wait_new_boot "$boot_id" 300 || fail "no new boot on SSH within 6 minutes after reboot; power-cycle switch.zasuvka"
retake_lock
[ "$(cmin_bits)" = 0 ] || fail "BUCK4_CMIN bits 0x60 still set after reboot; power-cycle switch.zasuvka"
wait_healthy 900 || fail "not healthy within 15 minutes after reboot"
echo "after reboot: BUCK4_CMIN bits 0x60 cleared, healthy"

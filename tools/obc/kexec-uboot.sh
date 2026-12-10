#!/bin/sh
set -u

usage() {
	echo "usage: $0 [--dry-run] root@PANEL U_BOOT_BIN SHA256 CNTVCT_BIN CNTVCT_SHA256 'LOCK OWNER TEXT'" >&2
	echo "       $0 [--dry-run] --production root@PANEL U_BOOT_BIN SHA256 CNTVCT_BIN CNTVCT_SHA256 SHIM_BIN SHIM_SHA256 'LOCK OWNER TEXT'" >&2
	echo "       $0 after-power-cycle root@PANEL 'LOCK OWNER TEXT'" >&2
	exit 2
}

dry_run=no
production=no
while :; do
	case "${1:-}" in
	--dry-run) dry_run=yes ;;
	--production) production=yes ;;
	*) break ;;
	esac
	shift
done

mode=trial
if [ "${1:-}" = after-power-cycle ]; then
	[ $# -eq 3 ] || usage
	[ "$dry_run$production" = nono ] || usage
	mode=after-power-cycle
	shift
	set -- "$1" - - - - "$2"
fi
if [ "$production" = yes ]; then
	[ $# -eq 8 ] || usage
	shim_bin=$6
	shim_sum=$7
	set -- "$1" "$2" "$3" "$4" "$5" "$8"
fi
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
	tag=$(((v >> 28) & 15))
	code=$(((v >> 16) & 0xfff))
	echo "OS_REG7: $v tag $tag code $code ($(printf '0x%x' "$code")) counter_16 $((v & 0xffff))"
	case $tag in
	12) if [ $((code & 0x800)) = 0 ]; then echo "OS_REG7: command $((code & 0x3ff)) started, did not return"; elif [ $((code & 0x400)) = 0 ]; then echo "OS_REG7: command $((code & 0x3ff)) returned 0"; else echo "OS_REG7: command $((code & 0x3ff)) failed"; fi ;;
	13) if [ $((code & 0x800)) = 0 ]; then echo "OS_REG7: bootm step $(printf '0x%x' "$code") reached"; else echo "OS_REG7: bootm failed after step $(printf '0x%x' $((code & 0x7ff))) (0x7ff: unknown)"; fi ;;
	esac
	[ -z "${ck16:-}" ] || [ $((v)) = 0 ] || awk -v w=$((v & 0xffff)) -v k="$ck16" -v n="$ck_note" 'BEGIN { d = (w - k % 65536 + 65536) % 65536; printf "OS_REG7: written %.2f s (mod 4096) after the watchdog ping before kexec -e%s\n", d / 16, n }'
}

retake_lock() {
	"$repo/tools/panel-lock.sh" "$panel" acquire "$owner" >/dev/null || echo "WARNING: could not retake the lock"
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

if [ "$mode" = trial ]; then
	have_sum=$(shasum -a 256 "$bin" | cut -d' ' -f1)
	[ "$have_sum" = "$want_sum" ] || fail "$bin has sha256 $have_sum, expected $want_sum"
	[ "$production" = no ] || [ "$have_sum" = b5538cbed802e4b36fb23b6b1ab1564f7314764c43a23ac6d0350ca088b047cf ] || fail "--production runs only the pinned production u-boot.bin b5538cbe...47cf, not $have_sum"
	[ "$(dd if="$bin" bs=1 skip=56 count=4 2>/dev/null)" = "ARMd" ] || fail "$bin has no arm64 Image header"
	have_sum=$(shasum -a 256 "$cntvct_bin" | cut -d' ' -f1)
	[ "$have_sum" = "$cntvct_sum" ] || fail "$cntvct_bin has sha256 $have_sum, expected $cntvct_sum"

	work=$(mktemp -d)
	trap 'rm -rf "$work"' EXIT
	if [ "$production" = yes ]; then
		have_sum=$(shasum -a 256 "$shim_bin" | cut -d' ' -f1)
		[ "$have_sum" = "$shim_sum" ] || fail "$shim_bin has sha256 $have_sum, expected $shim_sum"
		[ "$(dd if="$shim_bin" bs=1 skip=56 count=4 2>/dev/null)" = "ARMd" ] || fail "$shim_bin has no arm64 Image header"
		cp "$bin" "$work/wv-uboot.bin"
		echo "u-boot.bin goes unchanged as the initrd segment at 0x00800000 ($(wc -c <"$bin" | tr -d ' ') bytes); the shim is the kernel segment at 0x00600000"
	else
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
	fi
	kexec_sum=$(shasum -a 256 "$work/wv-uboot.bin" | cut -d' ' -f1)

	if [ "$production" = yes ]; then
		load_cmd='kexec -d -c -l --mem-min=0x00600000 --mem-max=0x009fffff --initrd=/tmp/wv-uboot.bin /tmp/wv-shim.bin 2>/tmp/wv-kexec-d.log'
		exec_cmd='kexec -e'
	else
		load_cmd='kexec -c -l /tmp/wv-uboot.bin'
		exec_cmd='kexec -e'
	fi
	usize=$(printf '%x' "$(wc -c <"$bin")")
	segment_cmd='grep -E "kernel_segment|^initrd: |^dtb: |^segment\[[0-9]+\]\.(mem|memsz|bufsz) " /tmp/wv-kexec-d.log; grep -q "kernel_segment: 0000000000600000$" /tmp/wv-kexec-d.log && grep -q "^initrd: base 800000, size '"$usize"'h " /tmp/wv-kexec-d.log && grep -q "^segment\[0\]\.mem   = 0x600000$" /tmp/wv-kexec-d.log && grep -q "^segment\[1\]\.mem   = 0x800000$" /tmp/wv-kexec-d.log && grep -q "^segment\[1\]\.bufsz = 0x'"$usize"'$" /tmp/wv-kexec-d.log'
	precheck_cmd='grep -E "^ *(clk_i2c0|pclk_i2c0) " /sys/kernel/debug/clk/clk_summary; echo "CRU_CLKGATE_CON12 $(devmem 0xff2b0230 32) CRU_CLKGATE_CON14 $(devmem 0xff2b0238 32)"; for p in /sys/devices/system/cpu/cpufreq/policy*; do echo "$p $(cat $p/scaling_governor) cur $(cat $p/scaling_cur_freq) min $(cat $p/scaling_min_freq) max $(cat $p/scaling_max_freq)"; done; for d in /sys/class/devfreq/*; do [ -e "$d/cur_freq" ] && echo "$d $(cat $d/governor) cur $(cat $d/cur_freq) min $(cat $d/min_freq) max $(cat $d/max_freq)"; done; true'
	pin_cmd='r=/tmp/wv-freq-restore; : > $r; for p in /sys/devices/system/cpu/cpufreq/policy*; do f=$(cat $p/scaling_cur_freq) && echo "echo $(cat $p/scaling_max_freq) > $p/scaling_max_freq; echo $(cat $p/scaling_min_freq) > $p/scaling_min_freq" >> $r && echo $f > $p/scaling_min_freq && echo $f > $p/scaling_max_freq && echo "$p pinned at $f" || exit 1; done; for d in /sys/class/devfreq/*; do [ -e "$d/cur_freq" ] || continue; f=$(cat $d/cur_freq) && echo "echo $(cat $d/max_freq) > $d/max_freq; echo $(cat $d/min_freq) > $d/min_freq" >> $r && echo $f > $d/min_freq && echo $f > $d/max_freq && echo "$d pinned at $f" || exit 1; done'
	kick_cmd="sync; end=\$((\$(date +%s) + 7)); last=\$(devmem 0xff1e0008); while [ \"\$(date +%s)\" -lt \"\$end\" ]; do now=\$(devmem 0xff1e0008); [ \$((now)) -gt \$((last)) ] && break; last=\$now; done; /tmp/wv-cntvct-k; (sleep 1; $exec_cmd) </dev/null >/dev/null 2>&1 &"

	if [ "$dry_run" = yes ]; then
		echo "DRY RUN: nothing is sent to $panel; the trial runs these commands on the panel, in this order, after the lock, health, reset bit, BUCK4_CMIN, RK809 and watchdog checks:"
		[ "$production" = no ] || echo "  sha256sum /tmp/wv-uboot.bin /tmp/wv-shim.bin   (must be $want_sum and $shim_sum)"
		echo "  $load_cmd"
		[ "$production" = no ] || echo "  $segment_cmd   (otherwise kexec -u and stop)"
		[ "$production" = no ] || echo "  $precheck_cmd   (read-only)"
		echo "  echo on > /sys/bus/platform/devices/ff390000.mmc/power/control   (otherwise echo auto > /sys/bus/platform/devices/ff390000.mmc/power/control, kexec -u and stop)"
		[ "$production" = no ] || echo "  $pin_cmd   (otherwise sh /tmp/wv-freq-restore, echo auto > /sys/bus/platform/devices/ff390000.mmc/power/control, kexec -u and stop)"
		echo "  $kick_cmd"
		exit 0
	fi
fi

check_lock
if [ "$mode" = trial ]; then
	healthy || fail "the panel is not healthy (tries=0 and booted slot good)"
else
	wait_healthy 900 || fail "not healthy within 15 minutes after the power cycle"
fi
[ "$(rst_bits)" = 0 ] || fail "CRU_GLB_RST_ST bits 5:0 are not 0; run reboot first"
[ "$(cmin_bits)" = 0 ] || fail "BUCK4_CMIN bits 0x60 are not 0; power-cycle switch.zasuvka first (a reboot does not clear them)"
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
if [ "$mode" = after-power-cycle ]; then
	echo "after power cycle: lock held, healthy, reset bits and BUCK4_CMIN 0x60 clear, RK809 voltage registers as before the trial, OS_REG7 0"
	exit 0
fi
wdt_torr=$(on_panel 'devmem 0xff1e0004 32') || fail "cannot read WDT_TORR"
wdt_cr=$(on_panel 'devmem 0xff1e0000 32') || fail "cannot read WDT_CR"
echo "watchdog: timeout $(on_panel 'cat /sys/class/watchdog/watchdog0/timeout') s, timeleft $(on_panel 'cat /sys/class/watchdog/watchdog0/timeleft 2>/dev/null || echo unknown') s, WDT_TORR $wdt_torr, WDT_CR $wdt_cr"
[ $((wdt_cr & 3)) = 1 ] || fail "WDT_CR $wdt_cr: the watchdog is not enabled in reset mode (EN=1, RMOD=0); stop"
[ $((wdt_torr & 15)) = 15 ] || fail "WDT_TORR $wdt_torr: the timeout is not the maximum (TOP 15); stop"

boot_id=$(on_panel 'cat /proc/sys/kernel/random/boot_id') || fail "cannot read boot_id"
echo "RK809 BUCK4_CMIN before: $(on_panel 'grep ^c6: /sys/kernel/debug/regmap/0-0020/registers')"
echo "CRU_GLB_RST_CON before: $(on_panel 'devmem 0xff2b00c0 32'), CRU_GLB_RST_ST before: $(on_panel 'devmem 0xff2b00b4 32')"
on_panel 'cat > /tmp/wv-uboot.bin' <"$work/wv-uboot.bin" || fail "copy to the panel failed"
on_panel "sha256sum /tmp/wv-uboot.bin | grep -q '^$kexec_sum '" || fail "copy on the panel does not match"
if [ "$production" = yes ]; then
	[ "$kexec_sum" = "$want_sum" ] || fail "the copy for the panel is not the pinned u-boot.bin"
	on_panel 'cat > /tmp/wv-shim.bin' <"$shim_bin" || fail "shim copy to the panel failed"
	on_panel "sha256sum /tmp/wv-shim.bin | grep -q '^$shim_sum '" || fail "shim copy on the panel does not match"
	echo "on the panel: u-boot.bin $want_sum, shim $shim_sum"
fi
on_panel "$load_cmd" || { [ "$production" = no ] || on_panel 'tail -20 /tmp/wv-kexec-d.log'; fail "kexec load failed; nothing changed"; }
if [ "$production" = yes ]; then
	on_panel "$segment_cmd" || { on_panel 'kexec -u'; fail "the segment layout is not shim at 0x00600000 and u-boot.bin at 0x00800000; kexec unloaded"; }
	echo "segments: shim (kernel) at 0x00600000, u-boot.bin (initrd, $usize bytes hex) at 0x00800000; purgatory checks both by sha256, then enters the shim"
	on_panel "$precheck_cmd" | sed 's/^/before kexec: /'
	f4=$(printf '%s\n' "$regs" | sed -n "s/^f4: //p")
	case "$f4" in
	[0-9a-f][0-9a-f]) if [ $((0x$f4 & 0x18)) = 16 ]; then echo "RK809 f4 $f4: SLPPIN already power-down; the kexec -e shutdown still reads f4 over I2C0 and closes the I2C0 gates, which the shim opens again after Linux"; else echo "WARNING: RK809 f4 $f4: the kexec -e shutdown also writes f4 (SLPPIN power-down) over I2C0"; fi ;;
	*) echo "WARNING: RK809 f4 unreadable" ;;
	esac
fi
t0_start=$(date +%s)
c0=$(counter_s)
t0_end=$(date +%s)
[ -n "$c0" ] || { on_panel 'kexec -u'; fail "cannot read the system counter; kexec unloaded"; }
[ "$c0" -ge 60 ] || { on_panel 'kexec -u'; fail "system counter $c0 s is below 60 s; kexec unloaded"; }
emmc=/sys/bus/platform/devices/ff390000.mmc/power
on_panel "echo on > $emmc/control && [ \"\$(cat $emmc/runtime_status)\" = active ]" || { on_panel "echo auto > $emmc/control; kexec -u"; fail "the eMMC host did not stay runtime active; kexec unloaded"; }
echo "eMMC host held runtime active (clocks and PD_MMC_NAND on); if kexec -e does not run, reboot or write auto to $emmc/control"
echo "loaded; starting kexec at $(date -u +%H:%M:%S) UTC"
on_panel 'cat > /tmp/wv-cntvct-k && chmod 755 /tmp/wv-cntvct-k' <"$cntvct_bin" || { on_panel "echo auto > $emmc/control; kexec -u"; fail "cannot copy cntvct for the kexec moment; kexec unloaded"; }
if [ "$production" = yes ]; then
	on_panel "$pin_cmd" || { on_panel "sh /tmp/wv-freq-restore; echo auto > $emmc/control; kexec -u"; fail "cannot pin cpufreq and devfreq; limits restored, kexec unloaded"; }
	echo "cpufreq and devfreq pinned at their current frequencies; if kexec -e does not run: sh /tmp/wv-freq-restore (or reboot)"
fi
ck=$(on_panel "$kick_cmd")
if [ "$production" = yes ]; then
	echo "cntvct at the watchdog ping: ${ck:-none}; kexec -e about 1 s later; after Linux and purgatory the shim writes the 20 gates and branches to 0x00800000"
else
	echo "cntvct at the watchdog ping, kexec -e about 1 s later: ${ck:-none}"
fi
ck16=$(printf '%s\n' "$ck" | sed -n 's/^counter_s=\([0-9.]*\) .*/\1/p' | awk '{ printf "%d", $1 * 16 }')
ck_note=
if [ -z "$ck16" ]; then
	ck16=$((c0 * 16))
	ck_note=" (APPROXIMATE: no counter at the ping, measured from the read after kexec -l, which came about 2-9 s earlier, so these times are too long by that)"
fi

sleep 60
wait_ssh 540 || fail "Linux not back on SSH within 10 minutes; power-cycle switch.zasuvka (off 15 s, then on again), then run $0 after-power-cycle"
echo "Linux back at $(date -u +%H:%M:%S) UTC"
new_id=$(on_panel 'cat /proc/sys/kernel/random/boot_id') && [ -n "$new_id" ] || fail "cannot read boot_id after the trial"
[ "$new_id" != "$boot_id" ] || fail "same boot_id: kexec -e did not run; unload it with kexec -u, write auto to $emmc/control (with --production also sh /tmp/wv-freq-restore)"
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
8:0:*) echo "FAIL: the watchdog reset before U-Boot proper probed the RK809"; [ "$production" = no ] || echo "FAIL 8:0 with --production: U-Boot proper did not reach the RK809 probe, or the shim or the segment layout is wrong (see the segment lines above); goes to Jakub and a re-review" ;;
0:0:no) echo "UNKNOWN: no reset bit, BUCK4_CMIN 0x60 clear, the system counter restarted or could not be read (a PMIC restart?)" ;;
*) echo "UNKNOWN: CRU_GLB_RST_ST bits 5:0 $rst, BUCK4_CMIN bits 0x60 $cmin" ;;
esac
if [ "$result" != pass ]; then
	echo "RK809 POWER_EN_SAVE after: $(on_panel 'grep -E "^(99|a4):" /sys/kernel/debug/regmap/0-0020/registers' | tr '\n' ' ')"
	on_panel dmesg | sed 's/^/dmesg: /'
	[ "$cmin" != 96 ] || echo "BUCK4_CMIN bits 0x60 are set: power-cycle switch.zasuvka (off 15 s, then on again), then run $0 after-power-cycle"
	exit 1
fi

echo "PASS: U-Boot proper ran, the loader and the slot started without a reset"
echo "BUCK4_CMIN bits 0x60 stay set until a power cycle: power-cycle switch.zasuvka (off 15 s, then on again), then run $0 after-power-cycle"

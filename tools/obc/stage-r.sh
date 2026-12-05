#!/bin/sh
set -u

usage() {
	echo "usage: $0 root@PANEL OUT_DIR BACKUP_0_16383 TEST_OUT_DIR" >&2
	exit 2
}

[ $# -eq 4 ] || usage

panel=$1
out=$2
backup=$3
test_out=$4
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
idb_check="python3 -I $here/idb-check.py"
smatek_sectors=32768
smatek_start=5850112
marker_skip=$((smatek_sectors - 1))
owner=

fail() {
	echo "STOP: $*" >&2
	exit 1
}

result() {
	echo "$1 $2: $3"
	[ "$1" = PASS ] || fail "$2 failed"
}

ask() {
	printf '%s [y/N] ' "$1"
	read -r answer
	[ "$answer" = y ] || fail "stopped at: $1"
}

wait_enter() {
	printf '%s, then press Enter ' "$1"
	read -r answer
}

on_panel() {
	ssh -o BatchMode=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR \
		-o ConnectTimeout=10 -o ServerAliveInterval=5 -o ServerAliveCountMax=3 -o IPQoS=none "$panel" "$1"
}

check_sums() {
	(cd "$1" && shasum -a 256 -c SHA256SUMS >/dev/null) || fail "SHA256SUMS mismatch in $1"
	for f in wallview-ramboot.bin px30-rescue-loader.bin u-boot-rockchip-usb471.bin u-boot-rockchip-usb472.bin; do
		grep -q " $f\$" "$1/SHA256SUMS" || fail "$f is not listed in $1/SHA256SUMS"
	done
	$idb_check loader "$1/wallview-ramboot.bin" --471 "$1/u-boot-rockchip-usb471.bin" --472 "$1/u-boot-rockchip-usb472.bin" \
		--loader "$1/u-boot-rockchip-usb471.bin" --loader "$1/u-boot-rockchip-usb472.bin" >/dev/null ||
		fail "$1/wallview-ramboot.bin does not hold exactly usb471 and usb472"
	$idb_check loader "$1/px30-rescue-loader.bin" >/dev/null || fail "$1/px30-rescue-loader.bin is damaged"
	echo "$1: SHA256SUMS and loaders ok"
}

device_mode() {
	rkdeveloptool ld 2>/dev/null | grep -oE 'Maskrom|Loader|MSC' | head -1
}

wait_mode() {
	mode=$1
	seconds=$2
	while [ "$seconds" -gt 0 ]; do
		[ "$(device_mode)" = "$mode" ] && return 0
		sleep 1
		seconds=$((seconds - 1))
	done
	return 1
}

usb_session() {
	ioreg -p IOUSB -l -w0 2>/dev/null | awk '/"idVendor" = 8711$/ { found = 1 } found && /"sessionID" = / { print $NF; exit }'
}

load_code() {
	before=$(usb_session)
	rkdeveloptool db "$1"
	db_status=$?
	echo "$2: rkdeveloptool db exit code $db_status"
	[ "$db_status" -eq 0 ] || [ "$3" = db-may-fail ] || fail "$2: rkdeveloptool db failed"
	absent_since=
	samples=50
	while [ "$samples" -gt 0 ]; do
		now=$(date +%s)
		if [ "$(device_mode)" = Maskrom ]; then
			absent_since=
		elif [ -z "$absent_since" ]; then
			absent_since=$now
		elif [ $((now - absent_since)) -ge 1 ]; then
			return 0
		fi
		after=$(usb_session)
		[ -n "$before" ] && [ -n "$after" ] && [ "$before" != "$after" ] && return 0
		sleep 0.2
		samples=$((samples - 1))
	done
	result FAIL "$2" "the device never left Maskrom, so the loaded code may not have run"
}

wait_ssh() {
	seconds=$1
	while [ "$seconds" -gt 0 ]; do
		on_panel true 2>/dev/null && return 0
		sleep 10
		seconds=$((seconds - 10))
	done
	return 1
}

check_lock() {
	if [ -z "$owner" ]; then
		printf 'Panel lock owner text: '
		read -r owner
		[ -n "$owner" ] || fail "no lock owner text"
	fi
	echo "Take the lock if it is not held (it lives in /tmp on the panel and is gone after every reboot):"
	echo "  tools/panel-lock.sh $panel acquire \"$owner\""
	wait_enter "Lock taken"
	status=$("$repo/tools/panel-lock.sh" "$panel" status) || fail "cannot read the panel lock"
	case "$status" in
	*"held by: $owner since"*) echo "panel lock held by: $owner" ;;
	*) fail "panel lock is not held by \"$owner\": $status" ;;
	esac
}

check_panel_disk() {
	part=$(on_panel 'cat /sys/class/block/mmcblk0p16/start /sys/class/block/mmcblk0p16/size; sed -n "s/^PARTNAME=//p" /sys/class/block/mmcblk0p16/uevent' | tr '\n' ' ')
	[ "$part" = "$smatek_start $smatek_sectors smatek " ] || fail "mmcblk0p16 is not smatek at $smatek_start: $part"
	marker=$(on_panel "dd if=/dev/mmcblk0p16 bs=512 skip=$marker_skip count=1 2>/dev/null | od -An -v -tx1 | tr -d ' \\n'")
	[ ${#marker} -eq 1024 ] || fail "cannot read the marker sector"
	[ -z "$(printf '%s' "$marker" | tr -d 0)" ] || fail "the marker sector at the end of smatek is not zero; U-Boot would write"
	echo "marker sector: zero"
	head=$(on_panel 'dd if=/dev/mmcblk0p16 bs=4 count=1 2>/dev/null | od -An -tx1 | tr -d " \n"')
	[ "$head" != d00dfeed ] || fail "smatek holds a FIT; R3 needs it without one"
	echo "smatek: no FIT"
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

boot_chain() {
	on_panel "$chain_probe" 2>/dev/null
}

panel_health() {
	on_panel 'wallview-state status 2>/dev/null | grep -E "^(booted|tries|slot_[ab]_status)="' | tr '\n' ' '
	echo
}

wait_healthy() {
	seconds=900
	while [ "$seconds" -gt 0 ]; do
		state=$(on_panel 'wallview-state status 2>/dev/null' 2>/dev/null)
		booted=$(printf '%s\n' "$state" | sed -n 's/^booted=//p' | tr AB ab)
		if printf '%s\n' "$state" | grep -qx 'tries=0' &&
			[ -n "$booted" ] && printf '%s\n' "$state" | grep -qx "slot_${booted}_status=good"; then
			return 0
		fi
		sleep 20
		seconds=$((seconds - 20))
	done
	return 1
}

enter_maskrom() {
	check_lock
	ask "Enter Maskrom now (devmem flag and sysrq reboot; never plain reboot)?"
	on_panel 'devmem 0xff010200 32 0xEF08A53C && sync && echo b > /proc/sysrq-trigger' >/dev/null 2>&1
	wait_mode Maskrom 120 || fail "no Maskrom device within 120 s"
	echo "Maskrom"
}

boot_check() {
	wait_ssh 300 || fail "Linux not back on SSH within 5 minutes"
	echo "Linux is back"
	chain=$(boot_chain)
	[ "$chain" = "$1" ] || fail "this boot came through the $chain chain, expected $1"
	echo "boot chain: $chain"
	on_panel 'dmesg | grep -iE "psci|smccc|tf-a|bl31|u-boot|dram|ddr|dmc" | grep -viE "command line|serial" | tail -20'
	if on_panel 'ip -4 addr show wlan0 | grep -q inet'; then echo "Wi-Fi up"; else echo "Wi-Fi down"; fi
	wait_healthy || fail "the health supervisor did not mark the slot good with tries 0 within 15 minutes"
	panel_health
}

command -v rkdeveloptool >/dev/null || fail "rkdeveloptool not found"
command -v python3 >/dev/null || fail "python3 not found"
check_sums "$out"
check_sums "$test_out"
[ "$(wc -c <"$backup" | tr -d ' ')" -eq 8388608 ] || fail "$backup is not 16384 sectors"
$idb_check idb "$backup" || fail "the backup does not hold all five ID block copies"
backup_sha=$(shasum -a 256 "$backup" | cut -d' ' -f1)

check_panel_disk
echo "WallView state before:"
panel_health
[ "$(boot_chain)" = vendor ] || fail "the boot chain check does not report this vendor boot as vendor"
echo "boot chain: vendor"

check_lock
saradc_loaded=no
if ! on_panel 'ls /sys/bus/iio/devices/iio:device*/in_voltage2_raw' >/dev/null 2>&1; then
	on_panel '[ ! -d /sys/module/rockchip_saradc ] && modprobe rockchip_saradc && [ -e /sys/module/rockchip_saradc/refcnt ]' &&
		saradc_loaded=yes
	on_panel 'ls /sys/bus/iio/devices/iio:device*/in_voltage2_raw' >/dev/null 2>&1 || fail "SARADC channel 2 cannot be read"
fi
read_key() {
	on_panel 'cat /sys/bus/iio/devices/iio:device*/in_voltage2_raw' | head -n 1
}
released=$(read_key)
wait_enter "Hold BOOT"
pressed=$(read_key)
wait_enter "Release BOOT"
[ "$saradc_loaded" = no ] || on_panel 'modprobe -r rockchip_saradc' || echo "warning: cannot unload rockchip_saradc, which this script loaded"
echo "BOOT released: $released, pressed: $pressed"
[ -n "$released" ] && [ -n "$pressed" ] && [ "$released" -ge 500 ] && [ "$pressed" -le 100 ] ||
	fail "the BOOT key does not read at most 100 pressed and at least 500 released"

echo "Post the #7 Start with the way back (power cycle; the eMMC is not written) before going on."
wait_enter "#7 Start posted, micro-USB connected to the Mac"
enter_maskrom

for n in 1 2 3; do
	wait_enter "R1.$n: hold BOOT and keep holding it"
	load_code "$out/wallview-ramboot.bin" "R1.$n" db-may-fail
	if wait_mode Maskrom 15; then result PASS "R1.$n" "Maskrom again with BOOT held"; else result FAIL "R1.$n" "no Maskrom within 15 s"; fi
	wait_enter "Release BOOT"
done

wait_enter "R3: BOOT not held"
load_code "$test_out/wallview-ramboot.bin" R3
if wait_mode Maskrom 30; then result PASS R3 "the SPL found no FIT in smatek and returned to Maskrom"; else result FAIL R3 "no Maskrom within 30 s"; fi

ask "R2: load the rkbin rescue loader and read sectors 0-16383?"
rkdeveloptool db "$out/px30-rescue-loader.bin" || fail "R2 db failed"
wait_mode Loader 30 || fail "no Loader device within 30 s"
readback=$(mktemp "${TMPDIR:-/tmp}/stage-r-readback.XXXXXX")
rkdeveloptool rl 0 16384 "$readback" || fail "R2 rl failed"
if [ "$(shasum -a 256 "$readback" | cut -d' ' -f1)" = "$backup_sha" ]; then
	result PASS R2 "sectors 0-16383 equal the backup"
else
	result FAIL R2 "sectors 0-16383 differ from the backup, readback kept in $readback"
fi
rm -f "$readback"
echo "The rescue loader leaves the panel in Loader mode; only a cold start clears it."
wait_enter "Unplug micro-USB and mains, wait 10 s, plug mains, hold nothing; plug micro-USB back once the screen is on"
boot_check vendor

for n in 1 2; do
	enter_maskrom
	wait_enter "R4.$n: BOOT not held"
	rkdeveloptool db "$out/wallview-ramboot.bin" || fail "R4.$n: rkdeveloptool db failed"
	boot_check open
	check_panel_disk
	result PASS "R4.$n" "Linux booted through the open chain and is healthy"
done

echo "Stage R passed. The last reboot cleared the panel lock; check it and post the #7 Done:"
echo "  tools/panel-lock.sh $panel status"

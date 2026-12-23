#!/bin/bash
set -euo pipefail
[ "$(id -u)" = 0 ] || exec sudo -E bash "$0" "$@"

WALLVIEW=$(cd "$(dirname "$0")/.." && pwd)
INIT=$(realpath "${INIT:-$WALLVIEW/initramfs/init}")
AB=$WALLVIEW/initramfs/ab.sh
IMAGE=${1:+$(realpath "$1")}
BUSYBOX=$(command -v busybox)
DISK_SECTORS=15269888
LAYOUT="uboot 16384 8192
trust 24576 8192
misc 32768 8192
resource 40960 32768
kernel 73728 65536
boot 139264 65536
recovery 204800 131072
backup 335872 229376
security 565248 8192
cache 573440 786432
system 1359872 3145728
metadata 4505600 32768
vendor 4538368 786432
oem 5324800 524288
frp 5849088 1024
smatek 5850112 32768
keypart 5882880 512
STSN 5883392 512
stback 5883904 2097152
userdata 7981056 7288799"
IMG_CMDLINE="console=ttyS2,1500000n8 rdinit=/init panic=5 watchdog.open_timeout=60"

work=$(mktemp -d -p /var/tmp)
loop=""
cleanup() {
	set +e
	[ -z "$loop" ] || losetup -d "$loop"
	rm -rf "$work"
}
trap cleanup EXIT

passed=0
failed=0
failures=()
ok() {
	passed=$((passed + 1))
	echo "ok   $1"
}
not_ok() {
	failed=$((failed + 1))
	failures+=("$1")
	echo "FAIL $1"
	shift
	for line in "$@"; do echo "     $line"; done
}

for name in misc recovery cache backup; do
	if grep -qsx "PARTNAME=$name" /sys/class/block/*/uevent; then
		echo "a block device with PARTNAME=$name already exists here, the test needs the names to itself" >&2
		exit 1
	fi
done

truncate -s $((DISK_SECTORS * 512)) "$work/disk.img"
{
	echo "label: gpt"
	echo "first-lba: 64"
	while read -r name start size; do
		echo "start=$start, size=$size, name=$name"
	done <<< "$LAYOUT"
} | sfdisk -q "$work/disk.img"
loop=$(losetup -f --show -P "$work/disk.img")
udevadm settle -t 10 2>/dev/null || true
part() { grep -lx "PARTNAME=$1" /sys/class/block/"$(basename "$loop")"p*/uevent | xargs dirname | xargs basename; }
P_MISC=/dev/$(part misc)
P_RECOVERY=/dev/$(part recovery)
P_CACHE=/dev/$(part cache)
P_BACKUP=/dev/$(part backup)
for dev in "$P_MISC" "$P_RECOVERY" "$P_CACHE" "$P_BACKUP"; do
	[ -b "$dev" ] && continue
	IFS=: read -r major minor < "/sys/class/block/$(basename "$dev")/dev"
	mknod "$dev" b "$major" "$minor"
done
ok "stock partition table on $loop: misc $P_MISC, recovery $P_RECOVERY, cache $P_CACHE, backup $P_BACKUP"

mkdir -p "$work/rd/boot"
if [ -n "$IMAGE" ]; then
	python3 -I - "$IMAGE" "$work" <<'PY'
import struct
import sys

source, work = sys.argv[1], sys.argv[2]
image = open(source, "rb")
header = image.read(2048)
assert header[:8] == b"ANDROID!"
kernel_size, _, ramdisk_size, _, second_size, _, _, page_size = struct.unpack("<8I", header[8:40])


def pad(size):
    return (size + page_size - 1) // page_size * page_size


image.seek(page_size)
open(f"{work}/kernel", "wb").write(image.read(kernel_size))
image.seek(page_size + pad(kernel_size))
open(f"{work}/ramdisk", "wb").write(image.read(ramdisk_size))
image.seek(0)
open(f"{work}/wallview.img", "wb").write(image.read(page_size + pad(kernel_size) + pad(ramdisk_size) + pad(second_size)))
open(f"{work}/cmdline", "w").write(header[64:576].split(b"\0")[0].decode())
PY
	IMG_CMDLINE=$(cat "$work/cmdline")
	(cd "$work/rd" && zcat "$work/ramdisk" | "$BUSYBOX" cpio -i -d boot/wallview.dtb 2>/dev/null)
	model=$(fdtget "$work/rd/boot/wallview.dtb" / model)
	if [ "$model" = "Sonoff NSPanel Pro" ]; then
		ok "$(basename "$IMAGE"): the slot DTB has the model '$model', so the started kernel runs as stage normal"
	else
		not_ok "$(basename "$IMAGE"): the slot DTB model" "found: $model"
	fi
else
	head -c 300000 /dev/urandom > "$work/kernel"
	head -c 4000 /dev/urandom > "$work/vendor.dtb"
	head -c 50000 /dev/urandom > "$work/rd/boot/wallview.dtb"
	(cd "$work/rd" && find . | "$BUSYBOX" cpio -o -H newc 2>/dev/null | gzip -9) > "$work/ramdisk"
	python3 -I "$WALLVIEW/tools/mkbootimg.py" --kernel "$work/kernel" --ramdisk "$work/ramdisk" --dtb "$work/vendor.dtb" \
		--cmdline "$IMG_CMDLINE" --output "$work/wallview.img"
fi
[ "$(stat -c %s "$work/wallview.img")" -le $((131072 * 512)) ] || { echo "the boot image does not fit recovery" >&2; exit 1; }
ok "boot image for recovery: $(stat -c %s "$work/wallview.img") bytes"

sed -n '1,/^find_partition() {/{/^[A-Za-z_]*=[^($]*$/p;}' "$INIT" > "$work/functions.sh"
grep -q '^LOG_SLOT_SECTORS=' "$work/functions.sh" || { echo "the constants were not found in $INIT" >&2; exit 1; }
sed -n '/^find_partition() {/,/^}/p; /^wait_partitions() {/,/^}/p' "$INIT" >> "$work/functions.sh"
sed -n '/^TRIES_SECTOR=/,$p' "$INIT" | sed '/^if \[ "\$stage" = loader \]; then$/,$d' > "$work/body.sh"
sed -n '/^if \[ "\$stage" = loader \]; then$/,/^fi$/p' "$INIT" >> "$work/body.sh"
grep -q 'loader-no-slot-android' "$work/body.sh" || { echo "the loader block was not found in $INIT" >&2; exit 1; }
mkdir "$work/bin"
"$BUSYBOX" --install -s "$work/bin"
cat > "$work/case.sh" <<'EOF'
kexec() {
	if [ "$1" = -e ]; then
		echo kexec-exec >> "$CASE/events"
		exit 0
	fi
	echo kexec-load >> "$CASE/events"
	cp /tmp/Image /tmp/initrd "$CASE/"
	[ ! -f /tmp/slot/boot/wallview.dtb ] || cp /tmp/slot/boot/wallview.dtb "$CASE/slot.dtb"
	printf '%s\n' "$@" > "$CASE/kexec.args"
}
reboot() {
	echo "reboot $*" >> "$CASE/events"
	exit 0
}
devmem() { echo 0x00000000; }
. "$AB"
. "$WORK/functions.sh"
misc="" primary="" golden=""
wait_partitions
. "$WORK/body.sh"
echo "fell through" >> "$CASE/events"
EOF

run_case() {
	CASE=$work/case-$1
	mkdir -p "$CASE"
	: > "$CASE/events"
	printf '%s\n' "$IMG_CMDLINE" > "$CASE/cmdline"
	dd if="$P_MISC" of="$CASE/misc.before" bs=512 count=8192 status=none
	unshare -m sh -c '
		mount --bind "$1" /proc/cmdline || exit 125
		mount -t tmpfs tmpfs /tmp || exit 125
		[ ! -e /proc/device-tree ] || mount -t tmpfs tmpfs /proc/device-tree || exit 125
		shift
		exec "$@"
	' sh "$CASE/cmdline" env -i PATH="$work/bin" WORK="$work" CASE="$CASE" AB="$AB" "$BUSYBOX" sh "$work/case.sh" \
		> "$CASE/output" 2>&1 || echo "exit $?" >> "$CASE/events"
	dd if="$P_MISC" of="$CASE/misc.after" bs=512 count=8192 status=none
}
events() { tr '\n' '|' < "$CASE/events"; }
changed_sectors() { { cmp -l "$CASE/misc.before" "$CASE/misc.after" || true; } | awk '{print int(($1 - 1) / 512)}' | sort -un | tr '\n' ' '; }
misc_log() { tr -d '\0' < "$CASE/misc.after" | { grep -a -o 'label=[a-z0-9-]*' || true; } | tr '\n' ' '; }
bcb_clear() { [ -z "$(head -c 32768 "$CASE/misc.after" | tr -d '\0' | head -c 1)" ]; }
reset_disk() {
	dd if=/dev/zero of="$P_MISC" bs=512 count=8192 conv=fsync status=none
	for dev in "$P_RECOVERY" "$P_CACHE" "$P_BACKUP"; do dd if=/dev/zero of="$dev" bs=1M count=64 conv=fsync status=none; done
}
put_bcb() { printf 'boot-recovery' | dd of="$P_MISC" bs=512 count=1 conv=sync,fsync status=none; }
put_image() { dd if="$work/wallview.img" of="$1" bs=1M conv=fsync status=none; }
put_garbage() { head -c 1048576 /dev/urandom | dd of="$1" bs=1M conv=fsync status=none; }

echo "== cases on $INIT"

reset_disk
put_image "$P_RECOVERY"
run_case bcb-clear
want_args=$(printf '%s\n' -c -l /tmp/Image --initrd=/tmp/initrd --dtb=/tmp/slot/boot/wallview.dtb "--command-line=$IMG_CMDLINE wallview.slot=recovery")
got_args=$(cat "$CASE/kexec.args" 2>/dev/null || true)
if [ "$(events)" = "kexec-load|kexec-exec|" ] && [ "$got_args" = "$want_args" ] &&
	cmp -s "$CASE/Image" "$work/kernel" && cmp -s "$CASE/initrd" "$work/ramdisk" && cmp -s "$CASE/slot.dtb" "$work/rd/boot/wallview.dtb"; then
	ok "no slot, BCB clear (#251): kexec of the recovery image's kernel, ramdisk and slot DTB with wallview.slot=recovery"
else
	not_ok "no slot, BCB clear (#251): starts its own image" "events: $(events)" "kexec: $(echo "$got_args" | tr '\n' ' ')" "output: $(head -c 400 "$CASE/output")"
fi
sectors=$(changed_sectors)
outside=$(for sector in $sectors; do { [ "$sector" = 2046 ] || { [ "$sector" -ge 2048 ] && [ "$sector" -lt 4096 ]; }; } || echo "$sector"; done | tr '\n' ' ')
if [ -z "$outside" ] && cmp -s <(head -c 32768 "$CASE/misc.before") <(head -c 32768 "$CASE/misc.after"); then
	ok "misc: the BCB is untouched, only the counter (sector 2046) and log slot 1 (2048-4095) are written"
else
	not_ok "misc: writes only to the counter and log slot 1" "changed: $sectors" "outside: $outside"
fi
tries=$(dd if="$P_MISC" bs=512 skip=2046 count=1 status=none | tr -d '\0')
if [ "$tries" = WALLVIEW-TRIES=1 ]; then ok "misc: the counter reads 1"; else not_ok "misc: the counter reads 1" "found: $tries"; fi
case " $(misc_log) " in
*label=loader-no-slot-self*) ok "misc: log slot 1 says loader-no-slot-self" ;;
*) not_ok "misc: log slot 1 says loader-no-slot-self" "found: $(misc_log)" ;;
esac
for dev in "$P_CACHE" "$P_BACKUP"; do
	if [ -z "$(head -c 67108864 "$dev" | tr -d '\0' | head -c 1)" ]; then ok "$(basename "$dev") is not written"; else not_ok "$(basename "$dev") is not written"; fi
done

reset_disk
put_image "$P_RECOVERY"
put_bcb
run_case bcb-set
if [ "$(events)" = "reboot -f|" ] && bcb_clear && [ ! -e "$CASE/kexec.args" ]; then
	ok "no slot, BCB set: BCB cleared and reboot, no start of its own image"
else
	not_ok "no slot, BCB set: BCB cleared and reboot" "events: $(events)"
fi

reset_disk
put_garbage "$P_RECOVERY"
run_case recovery-unloadable
if [ "$(events)" = "reboot -f|" ] && bcb_clear && [[ " $(misc_log) " == *label=loader-no-slot-android* ]]; then
	ok "no slot, BCB clear, recovery not loadable: BCB cleared and reboot"
else
	not_ok "no slot, BCB clear, recovery not loadable: BCB cleared and reboot" "events: $(events)" "log: $(misc_log)"
fi

reset_disk
put_image "$P_CACHE"
put_garbage "$P_RECOVERY"
run_case primary
if [ "$(events)" = "kexec-load|kexec-exec|" ] && grep -qsx -- "--command-line=$IMG_CMDLINE wallview.slot=primary" "$CASE/kexec.args"; then
	ok "primary loadable: primary starts"
else
	not_ok "primary loadable: primary starts" "events: $(events)" "kexec: $(tr '\n' ' ' < "$CASE/kexec.args" 2>/dev/null)"
fi

echo
echo "$passed passed, $failed failed"
if [ "$failed" -gt 0 ]; then
	printf 'failed: %s\n' "${failures[@]}"
	exit 1
fi

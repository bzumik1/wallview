#!/bin/bash
set -euo pipefail

USAGE="usage: test-loader-abi.sh <boot image> <slot dtb> <cmdline file>"
IMAGE=$(realpath "${1:?$USAGE}")
SLOT_DTB=$(realpath "${2:?$USAGE}")
CMDLINE=$(cat "${3:?$USAGE}")
LOADER_COMMIT=402160a2c3bcef488cae00e50ee26ca9b9680865
BOOT_AREA=$((64 * 1048576))
WALLVIEW=$(cd "$(dirname "$0")/.." && pwd)
BUSYBOX=${BUSYBOX:-$(command -v busybox)}

work=$(mktemp -d -p /var/tmp)
loop=""
cleanup() {
	[ -z "$loop" ] || sudo losetup -d "$loop" || true
	sudo rm -rf "$work"
}
trap cleanup EXIT

fail() {
	echo "FAIL: $1" >&2
	exit 1
}

git -C "$WALLVIEW" show "$LOADER_COMMIT:initramfs/init" |
	sed -n '/^partition_u32() {/,/^slot_partition() {/p' | sed '$d' > "$work/loader.sh"
grep -q '^load_image() {' "$work/loader.sh" || fail "load_image not found in $LOADER_COMMIT:initramfs/init"

mkdir "$work/bin"
"$BUSYBOX" --install -s "$work/bin"
printf '#!%s sh\nprintf "%%s\\n" "$@" > %s/kexec.args\n' "$BUSYBOX" "$work" > "$work/bin/kexec"
chmod 0755 "$work/bin/kexec"

loop=$(sudo losetup -f --show -r "$IMAGE")
partition=$(basename "$loop")

[ "$(stat -c %s "$IMAGE")" -le "$BOOT_AREA" ] || fail "boot image is larger than the 64 MiB boot area of a slot"

cat > "$work/run.sh" <<EOF
mount -t tmpfs tmpfs /tmp || exit 2
. $work/loader.sh
load_image $partition primary || exit 1
set -e
cp /tmp/Image $work/Image
cp /tmp/loader.log $work/loader.log
cp /tmp/initrd $work/initrd
[ ! -f /tmp/slot/boot/wallview.dtb ] || cp /tmp/slot/boot/wallview.dtb $work/slot.dtb
EOF
status=0
sudo unshare -m env PATH="$work/bin" "$BUSYBOX" sh "$work/run.sh" || status=$?
case $status in
0) ;;
1) fail "load_image rejected the image" ;;
2) fail "could not mount a private /tmp for the loader" ;;
*) fail "the loader run failed with status $status" ;;
esac

expected_args=$(printf '%s\n' -c -l /tmp/Image --initrd=/tmp/initrd --dtb=/tmp/slot/boot/wallview.dtb "--command-line=$CMDLINE wallview.slot=primary")
[ "$(cat "$work/kexec.args")" = "$expected_args" ] || {
	echo "kexec was called with:" >&2
	cat "$work/kexec.args" >&2
	fail "kexec arguments differ from the expected loader call"
}
[ -f "$work/slot.dtb" ] || fail "the loader did not find boot/wallview.dtb in the ramdisk"
cmp -s "$work/slot.dtb" "$SLOT_DTB" || fail "boot/wallview.dtb in the ramdisk differs from $SLOT_DTB"
model=$(fdtget -t s "$work/slot.dtb" / model) || fail "cannot read the model of the slot's device tree"
[ "$model" = "Sonoff NSPanel Pro" ] || fail "the slot's device tree model is '$model', the slot stage and the guard need exactly 'Sonoff NSPanel Pro'"
zcat "$work/initrd" | cpio -t --quiet 2>/dev/null | sed 's|^\./||' > "$work/ramdisk.list"
for path in init lib/wallview/ab.sh bin/busybox bin/wallview-state bin/wallview-guard; do
	grep -qx "$path" "$work/ramdisk.list" || fail "the ramdisk has no $path"
done
mkdir "$work/ramdisk"
(cd "$work/ramdisk" && zcat "$work/initrd" | cpio -i -d --quiet '*bin/busybox' 2>/dev/null)
ramdisk_busybox=$work/ramdisk/bin/busybox
if "$ramdisk_busybox" true 2>/dev/null; then
	applets_of=$ramdisk_busybox
else
	applets_of=$BUSYBOX
fi
"$applets_of" --list > "$work/applets.list"
for applet in awk chmod cut dd dmesg grep head kill losetup mkdir mount mv od reboot rm sed sleep sync tr umount wc; do
	grep -qx "$applet" "$work/applets.list" || fail "$applets_of has no $applet applet, which initramfs/ab.sh needs"
done
[ "$(dd if="$work/Image" bs=1 skip=56 count=4 2>/dev/null)" = "ARMd" ] || fail "the kernel is not an uncompressed arm64 Image"
[ "${#CMDLINE}" -lt 512 ] || fail "command line is ${#CMDLINE} bytes, the header holds 511"
case " $CMDLINE " in
*" watchdog.open_timeout="*) ;;
*) fail "command line has no watchdog.open_timeout" ;;
esac
case " $CMDLINE " in
*" dw_wdt.start_at_boot=1 "*) ;;
*) fail "command line does not start the watchdog at boot (dw_wdt.start_at_boot=1)" ;;
esac
case "$CMDLINE" in
*"wallview.deadman=1"* | *"wallview.test=1"*) fail "command line contains wallview.deadman=1 or wallview.test=1, which only kexec tests may pass" ;;
esac

echo "loader $LOADER_COMMIT accepts $(basename "$IMAGE"): $(cat "$work/loader.log"); the ramdisk has ab.sh, wallview-state and wallview-guard, applets checked in $applets_of"

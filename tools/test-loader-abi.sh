#!/bin/bash
set -euo pipefail

USAGE="usage: test-loader-abi.sh <boot image> <slot dtb> <cmdline file>"
IMAGE=$(realpath "${1:?$USAGE}")
SLOT_DTB=$(realpath "${2:?$USAGE}")
CMDLINE=$(cat "${3:?$USAGE}")
LOADER_COMMIT=402160a
WALLVIEW=$(cd "$(dirname "$0")/.." && pwd)
BUSYBOX=$(command -v busybox)

work=$(mktemp -d -p /var/tmp)
loop=""
cleanup() {
	[ -z "$loop" ] || sudo losetup -d "$loop"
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

cat > "$work/run.sh" <<EOF
mount -t tmpfs tmpfs /tmp
. $work/loader.sh
load_image $partition primary || exit 1
cp /tmp/Image $work/Image
cp /tmp/loader.log $work/loader.log
[ ! -f /tmp/slot/boot/wallview.dtb ] || cp /tmp/slot/boot/wallview.dtb $work/slot.dtb
EOF
sudo unshare -m env PATH="$work/bin" "$BUSYBOX" sh "$work/run.sh" || fail "load_image rejected the image"

expected_args=$(printf '%s\n' -c -l /tmp/Image --initrd=/tmp/initrd --dtb=/tmp/slot/boot/wallview.dtb "--command-line=$CMDLINE wallview.slot=primary")
[ "$(cat "$work/kexec.args")" = "$expected_args" ] || {
	echo "kexec was called with:" >&2
	cat "$work/kexec.args" >&2
	fail "kexec arguments differ from the expected loader call"
}
[ -f "$work/slot.dtb" ] || fail "the loader did not find boot/wallview.dtb in the ramdisk"
cmp -s "$work/slot.dtb" "$SLOT_DTB" || fail "boot/wallview.dtb in the ramdisk differs from $SLOT_DTB"
[ "$(dd if="$work/Image" bs=1 skip=56 count=4 2>/dev/null)" = "ARMd" ] || fail "the kernel is not an uncompressed arm64 Image"
[ "${#CMDLINE}" -lt 512 ] || fail "command line is ${#CMDLINE} bytes, the header holds 511"
case " $CMDLINE " in
*" watchdog.open_timeout="*) ;;
*) fail "command line has no watchdog.open_timeout" ;;
esac

echo "loader $LOADER_COMMIT accepts $(basename "$IMAGE"): $(cat "$work/loader.log")"

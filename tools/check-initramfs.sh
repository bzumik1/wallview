#!/bin/bash
set -euo pipefail

INITRAMFS=$(realpath "${1:?usage: check-initramfs.sh <initramfs.cpio.gz>}")
FILES=(
	init
	bin/busybox
	bin/wallview-boot
	bin/wallview-splash
	boot/wallview.dtb
	lib/firmware/rtw88/rtw8723d_fw.bin
	usr/bin/aplay
	usr/bin/amixer
	usr/bin/arecord
	usr/share/alsa/alsa.conf
	usr/sbin/wpa_supplicant
	usr/sbin/wpa_cli
	usr/sbin/dropbear
	usr/sbin/kexec
)
APPLETS=(
	sh ash cat cp cpio cut dd devmem dmesg echo getty grep head hostname ifconfig ip ln losetup ls mkdir
	mount od printf reboot rm sed seq setsid sha256sum sleep switch_root sync telnetd test tr true udhcpc
	umount watchdog wc yes zcat
)

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
(cd "$work" && gzip -dc "$INITRAMFS" | cpio -i -d --quiet --no-absolute-filenames 2>/dev/null)

missing=0
for file in "${FILES[@]}"; do
	[ -e "$work/$file" ] || { echo "missing: $file" >&2; missing=1; }
done
file -L "$work/bin/busybox" | grep -q "statically linked" || { echo "bin/busybox is not statically linked" >&2; missing=1; }
applets=$("$work/bin/busybox" --list)
for applet in "${APPLETS[@]}"; do
	grep -qx "$applet" <<<"$applets" || { echo "missing busybox applet: $applet" >&2; missing=1; }
done
[ "$missing" = 0 ] || exit 1
echo "$(basename "$INITRAMFS"): ${#FILES[@]} files and ${#APPLETS[@]} busybox applets present"

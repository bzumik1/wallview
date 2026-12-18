#!/bin/bash
set -euo pipefail

INITRAMFS=$(realpath "${1:?usage: check-initramfs.sh <initramfs.cpio.gz>}")
FILES=(
	init
	bin/busybox
	bin/wallview-boot
	bin/wallview-splash
	boot/wallview.dtb
	etc/udhcpc.script
	lib/firmware/rtw88/rtw8723d_fw.bin
	lib/firmware/rtl_bt/rtl8723ds_fw.bin
	lib/firmware/rtl_bt/rtl8723ds_config.bin
	lib/firmware/LICENCE.rtlwifi-firmware.txt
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
	sh ash cat chmod cp cpio cut dd devmem dmesg echo getty grep head hostname ifconfig ip ln losetup ls mkdir
	mount mv od printf reboot rm route sed seq setsid sha256sum sleep switch_root sync tar telnetd test tr true
	udhcpc umount watchdog wc yes zcat
)

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
(cd "$work" && gzip -dc "$INITRAMFS" | cpio -i -d --quiet --no-absolute-filenames 2>/dev/null)

missing=0
for file in "${FILES[@]}"; do
	[ -e "$work/$file" ] || { echo "missing: $file" >&2; missing=1; }
done
file -L "$work/bin/busybox" | grep -q "statically linked" || { echo "bin/busybox is not statically linked" >&2; missing=1; }
if [ -L "$work/etc/dropbear" ] || [ ! -d "$work/etc/dropbear" ]; then
	echo "etc/dropbear must be a directory for the host keys of dropbear -R" >&2
	missing=1
fi
if [ -e "$work/etc/wpa_supplicant.conf" ] && ! grep -qx "ctrl_interface=/run/wpa_supplicant" "$work/etc/wpa_supplicant.conf"; then
	echo "etc/wpa_supplicant.conf is not a WallView configuration; without one, init must not start Wi-Fi" >&2
	missing=1
fi
if ! grep -q '^root:[^:]*:0:0:[^:]*:/root:' "$work/etc/passwd" 2>/dev/null; then
	echo "etc/passwd has no root with the home /root, where golden puts the SSH keys from /data for dropbear" >&2
	missing=1
fi
while read -r link; do
	target=$(readlink "$work/$link")
	case $target in
	/*) resolved=$work$target ;;
	*) resolved=$(dirname "$work/$link")/$target ;;
	esac
	case $link in
	etc/mtab | etc/resolv.conf) continue ;;
	esac
	[ -e "$resolved" ] || { echo "dangling symlink: $link -> $target" >&2; missing=1; }
done < <(cd "$work" && find . -type l ! -path './dev/*' | sed 's|^\./||')
applets=$("$work/bin/busybox" --list)
for applet in "${APPLETS[@]}"; do
	grep -qx "$applet" <<<"$applets" || { echo "missing busybox applet: $applet" >&2; missing=1; }
done
[ "$missing" = 0 ] || exit 1
echo "$(basename "$INITRAMFS"): ${#FILES[@]} files and ${#APPLETS[@]} busybox applets present"

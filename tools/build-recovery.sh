#!/bin/bash
set -euo pipefail

WALLVIEW=${WALLVIEW:-$(cd "$(dirname "$0")/.." && pwd)}
LINUX=${LINUX:-$HOME/src/linux}
RTW88_FIRMWARE_REQUIRED=${RTW88_FIRMWARE:+1}
RTW88_FIRMWARE=${RTW88_FIRMWARE:-$HOME/src/firmware/rtw88/rtw8723d_fw.bin}
INITRAMFS_BASE=${INITRAMFS_BASE:-}
OUT=${OUT:-$WALLVIEW/out}
WALLVIEW_BOARD=${WALLVIEW_BOARD:-nspanel-pro-86}
case "$WALLVIEW_BOARD" in
nspanel-pro-86)
	VENDOR_DTS=${VENDOR_DTS:-$WALLVIEW/reference/vendor/px30-evb-ddr3-v10-nspanel-pro-86-vendor.dts}
	;;
nspanel-pro-120)
	VENDOR_DTS=${VENDOR_DTS:-$WALLVIEW/reference/vendor/px30-evb-ddr3-v10-nspanel-pro-120-vendor.dts}
	;;
*)
	echo "unknown WALLVIEW_BOARD $WALLVIEW_BOARD (nspanel-pro-86 or nspanel-pro-120)" >&2
	exit 1
	;;
esac
if [ ! -f "$VENDOR_DTS" ]; then
	echo "vendor device tree $VENDOR_DTS not found (see docs/board-nspanel-pro-120.md)" >&2
	exit 1
fi
ROCKCHIP_DTS=$LINUX/arch/arm64/boot/dts/rockchip
CMDLINE="console=ttyS2,1500000n8 console=tty0 earlycon=uart8250,mmio32,0xff160000 rdinit=/init loglevel=7 ignore_loglevel panic=5 watchdog.open_timeout=60 dw_wdt.start_at_boot=1 fbcon=logo-count:1 fbcon=logo-pos:center vt.global_cursor_default=0 px30_dram_rate.boot_mhz=666 ${WALLVIEW_EXTRA_CMDLINE:-}"

mkdir -p "$OUT"

PATCHES=("$WALLVIEW"/kernel/patches/*.patch)
for ((i = ${#PATCHES[@]} - 1; i >= 0; i--)); do
	if git -C "$LINUX" apply --reverse --check "${PATCHES[i]}" 2>/dev/null; then
		git -C "$LINUX" apply --reverse "${PATCHES[i]}"
	fi
done
for patch in "${PATCHES[@]}"; do
	git -C "$LINUX" apply "$patch"
done

DTS_NAMES=(px30-itead-nspanel-pro px30-itead-nspanel-pro-120)
for name in "${DTS_NAMES[@]}"; do
	cp "$WALLVIEW/kernel/dts/$name.dts" "$ROCKCHIP_DTS/$name.dts"
	grep -q "$name.dtb" "$ROCKCHIP_DTS/Makefile" ||
		echo "dtb-\$(CONFIG_ARCH_ROCKCHIP) += $name.dtb" >> "$ROCKCHIP_DTS/Makefile"
done
cmp -s "$WALLVIEW/kernel/logo/logo_wallview_clut224.ppm" "$LINUX/drivers/video/logo/logo_linux_clut224.ppm" ||
	cp "$WALLVIEW/kernel/logo/logo_wallview_clut224.ppm" "$LINUX/drivers/video/logo/logo_linux_clut224.ppm"

[ -f "$LINUX/.config" ] || make -C "$LINUX" -s defconfig
(cd "$LINUX" && scripts/kconfig/merge_config.sh -m -Q .config "$WALLVIEW"/kernel/config/*.config >/dev/null)
make -C "$LINUX" -s olddefconfig

DTB_TARGETS=()
for name in "${DTS_NAMES[@]}"; do
	DTB_TARGETS+=("rockchip/$name.dtb")
done
make -C "$LINUX" -j"$(nproc)" -s Image "${DTB_TARGETS[@]}"
cp "$LINUX/arch/arm64/boot/Image" "$OUT/Image"
for name in "${DTS_NAMES[@]}"; do
	cp "$ROCKCHIP_DTS/$name.dtb" "$OUT/$name.dtb"
done
dtc -q -I dts -O dtb -o "$OUT/vendor.dtb" "$VENDOR_DTS"

rootfs=$(mktemp -d)
trap 'rm -rf "$rootfs"' EXIT
if [ -n "$INITRAMFS_BASE" ]; then
	tar -xf "$INITRAMFS_BASE" -C "$rootfs" --exclude='./dev/*'
else
	mkdir -p "$rootfs/bin"
	cp /bin/busybox "$rootfs/bin/busybox"
fi
install -m 0755 "$WALLVIEW/initramfs/init" "$rootfs/init"
install -D -m 0644 "$WALLVIEW/initramfs/ab.sh" "$rootfs/lib/wallview/ab.sh"
install -m 0755 "$WALLVIEW/initramfs/wallview-boot" "$rootfs/bin/wallview-boot"
install -D -m 0755 "$WALLVIEW/initramfs/udhcpc.script" "$rootfs/etc/udhcpc.script"
install -D -m 0644 "$OUT/px30-itead-nspanel-pro.dtb" "$rootfs/boot/wallview.dtb"
install -D -m 0644 "$OUT/px30-itead-nspanel-pro-120.dtb" "$rootfs/boot/wallview-nspanel-pro-120.dtb"
cc -O2 -s -static -Wall -Wextra -Werror -o "$rootfs/bin/wallview-splash" "$WALLVIEW/initramfs/splash/wallview-splash.c" -lm
cc -O2 -s -static -Wall -Wextra -Werror -o "$rootfs/bin/wallview-state" "$WALLVIEW/initramfs/state/wallview-state.c"
ln -s wallview-state "$rootfs/bin/wallview-guard"

copy_with_libs() {
	install -D -m 0755 "$1" "$rootfs$1"
	ldd "$1" | grep -oE '/[^ ]+' | while read -r library; do
		install -D -m 0755 "$(readlink -f "$library")" "$rootfs$library"
	done
}

if [ -z "$INITRAMFS_BASE" ]; then
	for binary in /usr/bin/aplay /usr/bin/amixer; do
		copy_with_libs "$binary"
	done
	ln -s aplay "$rootfs/usr/bin/arecord"
	mkdir -p "$rootfs/usr/share/alsa"
	(cd /usr/share/alsa && tar -cf - --exclude=ucm2 --exclude=ucm .) | tar -xf - -C "$rootfs/usr/share/alsa"
fi

included=""
if [ -d "$WALLVIEW/local/firmware" ]; then
	mkdir -p "$rootfs/lib/firmware"
	cp -r "$WALLVIEW/local/firmware/." "$rootfs/lib/firmware/"
	included="$included firmware"
fi

WIFI_DIR=$WALLVIEW/local/wifi
if [ -f "$RTW88_FIRMWARE" ]; then
	install -D -m 0644 "$RTW88_FIRMWARE" "$rootfs/lib/firmware/rtw88/rtw8723d_fw.bin"
elif [ -n "$RTW88_FIRMWARE_REQUIRED" ] || [ -d "$WIFI_DIR" ]; then
	echo "Wi-Fi firmware $RTW88_FIRMWARE not found" >&2
	exit 1
fi

if [ -d "$WIFI_DIR" ]; then
	included="$included wifi ssh"
	if [ -z "$INITRAMFS_BASE" ]; then
		for binary in /usr/sbin/wpa_supplicant /usr/sbin/wpa_cli /usr/sbin/dropbear /usr/sbin/kexec; do
			copy_with_libs "$binary"
		done
	fi
	ssid=$(tr -d '\r\n' < "$WIFI_DIR/ssid")
	{
		echo "ctrl_interface=/run/wpa_supplicant"
		tr -d '\r\n' < "$WIFI_DIR/psk" | wpa_passphrase "$ssid" | grep -v '^[[:space:]]*#psk='
	} > "$rootfs/etc/wpa_supplicant.conf"
	chmod 0600 "$rootfs/etc/wpa_supplicant.conf"
	echo "root::0:0:root:/root:/bin/sh" > "$rootfs/etc/passwd"
	echo "root:x:0:" > "$rootfs/etc/group"
	install -d -m 0700 "$rootfs/root" "$rootfs/root/.ssh"
	install -m 0600 "$WALLVIEW/local/ssh/authorized_keys" "$rootfs/root/.ssh/authorized_keys"
fi
(cd "$rootfs" && find . | cpio -o -H newc --owner=0:0 --quiet | gzip -9) > "$OUT/initramfs.cpio.gz"

python3 -I "$WALLVIEW/tools/mkbootimg.py" \
	--kernel "$OUT/Image" \
	--ramdisk "$OUT/initramfs.cpio.gz" \
	--dtb "$OUT/vendor.dtb" \
	${UBOOT_LOGO:+--logo "$UBOOT_LOGO"} \
	--cmdline "$CMDLINE" \
	--output "$OUT/recovery-wallview.img"
printf '%s' "$CMDLINE" > "$OUT/cmdline"

ls -lh "$OUT"
echo "board: $WALLVIEW_BOARD, vendor device tree: $VENDOR_DTS"
echo "initramfs base: ${INITRAMFS_BASE:-binaries of the build host}"
echo "from $WALLVIEW/local:${included:- nothing (no Wi-Fi credentials, no SSH key, no vendor firmware)}"

#!/bin/sh
set -eu

usage() {
	echo "usage: [UBOOT_FRAGMENT=file] $0 OUT_DIR [UBOOT_GIT] [TFA_GIT]" >&2
	exit 2
}

[ $# -ge 1 ] || usage

UBOOT_TAG=v2026.10
TFA_TAG=v2.15.0

repo=$(cd "$(dirname "$0")/.." && pwd)
out=$1
uboot_git=${2:-https://source.denx.de/u-boot/u-boot.git}
tfa_git=${3:-https://github.com/TrustedFirmware-A/trusted-firmware-a.git}
jobs=${OMP_NUM_THREADS:-3}

mkdir -p "$out"
out=$(cd "$out" && pwd)
work=$out/work
rm -rf "$work"
mkdir -p "$work"

git clone -q --depth 1 --branch "$UBOOT_TAG" "$uboot_git" "$work/u-boot"
git clone -q --depth 1 --branch "$TFA_TAG" "$tfa_git" "$work/tf-a"

make -C "$work/tf-a" -j"$jobs" PLAT=px30 bl31 >"$out/tf-a.log" 2>&1 || {
	tail -40 "$out/tf-a.log" >&2
	exit 1
}
bl31=$work/tf-a/build/px30/release/bl31/bl31.elf

ub=$work/u-boot
for p in "$repo"/bootloader/u-boot/patches/*.patch; do
	[ -e "$p" ] || continue
	git -C "$ub" apply --whitespace=nowarn "$p"
done
cp "$repo/kernel/dts/px30-itead-nspanel-pro.dts" "$ub/arch/arm/dts/"
cp "$repo/bootloader/u-boot/dts/px30-itead-nspanel-pro-u-boot.dtsi" "$ub/arch/arm/dts/"
cp "$repo/bootloader/u-boot/configs/nspanel-pro-86_defconfig" "$ub/configs/"

make -C "$ub" nspanel-pro-86_defconfig >"$out/u-boot.log" 2>&1
if [ -n "${UBOOT_FRAGMENT:-}" ]; then
	cat "$UBOOT_FRAGMENT" >>"$ub/.config"
	make -C "$ub" olddefconfig >>"$out/u-boot.log" 2>&1
fi
make -C "$ub" -j"$jobs" BL31="$bl31" </dev/null >>"$out/u-boot.log" 2>&1 || {
	tail -60 "$out/u-boot.log" >&2
	exit 1
}

for f in idbloader.img u-boot.itb u-boot.bin u-boot-rockchip-usb471.bin u-boot-rockchip-usb472.bin; do
	cp "$ub/$f" "$out/"
done
cp "$ub/.config" "$out/u-boot.config"
(cd "$out" && sha256sum idbloader.img u-boot.itb u-boot.bin u-boot-rockchip-usb471.bin u-boot-rockchip-usb472.bin >SHA256SUMS)
cat "$out/SHA256SUMS"

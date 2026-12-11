#!/bin/sh
set -eu

if [ $# -ne 2 ]; then
	echo "usage: $0 PATCHED_UBOOT_TREE OUT_DIR" >&2
	exit 2
fi

here=$(cd "$(dirname "$0")" && pwd)
tree=$(cd "$1" && pwd)
mkdir -p "$2"
out=$(cd "$2" && pwd)
cc=${CC:-cc}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

arch=arch/arm/include/asm/arch-rockchip
mkdir -p "$tmp/inc/asm/arch-rockchip" "$tmp/inc/linux" "$tmp/src"
cp "$tree/$arch/cru_px30.h" "$tree/$arch/grf_px30.h" "$tree/$arch"/sdram*.h "$tmp/inc/asm/arch-rockchip/"
cp "$tree"/drivers/ram/rockchip/sdram_px30.c "$tree"/drivers/ram/rockchip/sdram_pctl_px30.c \
	"$tree"/drivers/ram/rockchip/sdram_phy_px30.c "$tree"/drivers/ram/rockchip/sdram_common.c \
	"$tree"/drivers/ram/rockchip/sdram-px30-*.inc "$tmp/src/"
for h in config.h debug_uart.h dm.h init.h log.h ram.h syscon.h time.h asm/io.h linux/delay.h \
	linux/bitops.h linux/errno.h linux/types.h asm/arch-rockchip/clock.h asm/arch-rockchip/hardware.h; do
	echo '#include "model.h"' >"$tmp/inc/$h"
done

"$cc" -std=gnu11 -O1 -w -DCONFIG_TPL_BUILD -DCONFIG_ROCKCHIP_PX30 -I"$tmp/inc" -I"$here/dram-model" \
	-include "$here/dram-model/model.h" -o "$tmp/model" "$tmp"/src/*.c "$here/dram-model/model.c"
for rate in 333 666; do
	"$tmp/model" "$rate" >"$out/model-$rate.txt" 2>"$out/model-$rate.log"
done
grep -qx 'pmugrf 0x208 0x10006AA1 0xFFFFFFFF' "$out/model-333.txt"
grep -qx 'pmugrf 0x20c 0x20000001 0xFFFFFFFF' "$out/model-333.txt"

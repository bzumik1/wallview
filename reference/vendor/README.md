# Vendor device tree

`px30-evb-ddr3-v10-nspanel-pro-86-vendor.dts` is the device tree of the original NSPanel Pro 86 firmware (Android 8.1, `NSPanel86P_1.6.5`, display id 4.9.5), decompiled with `dtc` from the `resource` partition of a development unit.

## Where it is used

1. **Hardware reference** for writing the mainline board DTS (pin assignments, regulator voltages, panel init sequence and timing).
2. **Built into every boot image.** `tools/build-recovery.sh` compiles it with `dtc` into `vendor.dtb` and puts it into the `RSCE` resource of `recovery-wallview.img`, so it is part of the loader image, every slot image and every OTA bundle built from it. The vendor U-Boot hangs on a mainline DTB and reads the DTB of the image it boots, so the image it boots must carry this one ([phase 0 findings](../../docs/phase0-findings.md), [bring-up guide](../../docs/bring-up-guide.md#two-stage-boot)). Our kernel starts on it only far enough to run the loader, which then starts the slot with the mainline DTB from `kernel/dts/`.

## Source and licence

The device tree matches the sources that ITEAD publishes in [itead/NSPro_Kernel](https://github.com/itead/NSPro_Kernel), and we treat it as built from them: `arch/arm64/boot/dts/rockchip/px30-evb-ddr3-v10.dts` with `px30.dtsi`, `px30-android.dtsi` and `px30-dram-default-timing.dtsi` (the `ddr_timing` node), with the same model string `Rockchip PX30 evb ddr3 board`, the same ST7701S `panel-init-sequence` and the same compatible strings as the decompiled file. The firmware may have been built from a tree that differs in details from the published one. The headers of these sources say (`px30-dram-default-timing.dtsi`: 2018 instead of 2017):

```
Copyright (c) 2017 Fuzhou Rockchip Electronics Co., Ltd
SPDX-License-Identifier: (GPL-2.0+ OR MIT)
```

The decompiled file is distributed under the terms of those sources, `GPL-2.0-or-later OR MIT`; the copyright stays with Fuzhou Rockchip Electronics Co., Ltd and any other contributors. The `dt-bindings` headers these sources include are not all dual-licensed (some are GPL-2.0 only), but they contribute only numeric constants to the compiled tree. The `dtc` output carries no comments, so the notice is here rather than in the file.

No other part of the original firmware is distributed in this repository.

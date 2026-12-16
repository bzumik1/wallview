# Upstream register

Every change WallView carries against an upstream project, and every upstream bug we found. State of 2026-12-05. A PR that adds, changes or drops a patch against an upstream project, or finds an upstream bug, updates this file.

Status values:

- **not sent**: a candidate; the repository has no record of a submission.
- **sent**: with a link.
- **merged**: with a link or commit.
- **not for upstream**: with the reason.

Only the Home Assistant intents bug report and the Assist waiting phrases (closed, see [below](#home-assistant-waiting-phrases-how-to-try-again)) have been sent upstream, as far as the repository records. Whether newer upstream versions already contain an equivalent change has not been checked for any entry (unknown). Sending anything upstream needs Jakub.

## Closest to submittable

| Change | Why it is close | Main gap |
|---|---|---|
| Linux `0003` (btrtl quirk) | 5 lines, failure and cause in the commit message of 4301020 | mail-format patch with Signed-off-by |
| Linux `0006` (TSADC auto mode before reset) | 2 lines, root cause and before/after counts on the panel | mail-format patch with Signed-off-by, `Fixes:` tag |
| Linux `0004` (hynitron acknowledge failed reads) | 1 line | evidence of the effect on hardware |
| WebKit `0001`, `0003` | self-contained, with commit messages and measurements | rebase on WebKit main, tests in the WebKit tree |

## Common gaps

- Linux patches: plain diffs without a mail header, commit message or `Signed-off-by` inside the file; written against 6.18 stable (6.18.63); no recorded `checkpatch.pl` or `dtbs_check` run; not rebased on the subsystem trees.
- WebKit patches: written against WPE WebKit 2.50.5; headers say `From: WallView`, `Upstream: not submitted yet` (Buildroot's trailer), no `Signed-off-by`; not rebased on WebKit main.
- U-Boot patches: plain diffs without a mail header or `Signed-off-by`.

## Linux kernel

All in `kernel/patches/` on `main` unless a PR is named.

| Patch | What it does | Status | Missing before submission |
|---|---|---|---|
| `0001-drm-panel-add-itead-nspanel-pro.patch` | New DRM panel driver for the 480×480 ST7701S DSI panel (`itead,nspanel-pro-panel`). | not sent | DT binding (the patch has none); whether it belongs in the existing ST7701 driver instead is unknown; common gaps |
| `0002-input-hynitron-cstxxx-add-cst226se.patch` | Adds `hynitron,cst226se` to `hynitron_cstxxx` and the binding; skips the bootloader check the chip does not answer ([test log](test-log.md)). | not sent | split binding and driver; commit message; common gaps |
| `0003-bluetooth-btrtl-rtl8723ds-broken-ext-features-page-2.patch` | Marks extended features page 2 as broken on the RTL8723DS; without it `hci0` never powered on. | not sent | common gaps |
| `0004-input-hynitron-cstxxx-ack-failed-reads.patch` | Acknowledges a touch read whose check bytes fail, as the vendor driver does. | not sent | observed effect on hardware (unknown); common gaps |
| `0005-soc-rockchip-px30-dram-rate.patch` | Switches the PX30 DRAM to 666 MHz at boot through the vendor BL31 calls; module parameters as interface. Tested on the panel ([DRAM rate](wallview-os.md#dram-rate)). | not sent | depends on closed vendor firmware and a timing table from the vendor DT; no standard kernel interface; switch is not synchronized with the display; common gaps |
| `0006-thermal-rockchip-stop-auto-mode-before-reset.patch` | Stops TSADC auto mode before the controller reset in probe, so the ADC does not freeze after a boot through the vendor loader ([thermal protection](wallview-os.md#thermal-protection), [test log](test-log.md)). | not sent | reproducer on another board (unknown); common gaps |
| `0007-thermal-rockchip-detect-and-restart-stuck-adc.patch` | Checks the TSADC every second, restarts a stuck one, limits the CPU and fails temperature reads meanwhile. Tested with injected faults. | not sent | depends on `0006`; split; `safe_khz` module parameter and the CPU limit are our policy; per-SoC `adc_status` support beyond the PX30 unknown; common gaps |
| `0008-drm-panel-itead-nspanel-pro-add-90-hz-mode.patch` | Second panel mode, 90 Hz, preferred with `refresh_hz=90`. Trial in [display refresh](display-refresh.md). | not sent | depends on `0001`; the module parameter; image retention check not run |
| `0009-watchdog-dw-wdt-start-at-boot.patch` | `dw_wdt.start_at_boot=1` starts the watchdog at probe. Used on the panel. | not sent | documentation of the parameter; whether a module parameter is the right interface is unknown; common gaps |
| `0010-asoc-rk817-mic-boost-control.patch` (#164) | Replaces the DAPM supplies that forced the microphone boost (`AMIC_CFG0` bits 3:2 to maximum whenever capture ran; the right-channel supplies wrongly used bit 3, the left field) by a "Mic Boost Capture Volume" control over both boost fields; probe sets the left boost to maximum, so capture runs with the same boost as before (bits 3:2 now set from probe, idle 0xfc instead of 0xf0). On this board the codec ADC carries the speaker loopback, which the forced boost clipped; the boot scripts set the boost to 0. Panel check passed (#168): `AMIC_CFG0` 0x80 during capture, the loopback no longer clips. Mainline has no support for the BSP's `pdmdata-out-enable` and `adc-for-loopback`. | not sent | a TLV: measured steps +12.2, +8.1 and +8.7 dB (0 / 12 / 20 / 29 dB, one level, one panel, #168), to confirm with the RK817 datasheet; move the `RK817_MIC_BOOST_*` defines to `include/linux/mfd/rk808.h`; a `Fixes:` tag, maybe a separate patch, for the R1/R2 switches writing bit 3; a source for "bits 1:0 = right boost"; the boost is now written once at probe instead of on every capture, and the driver has no resume handler, so a board whose codec loses its registers in suspend loses the boost; common gaps |
| `0011-mfd-rk8xx-no-pmic-restart-for-a-warm-reboot.patch` | The RK809/RK817 restart handler does nothing when `reboot_mode` is `warm`, so PSCI resets the SoC and the PMIC keeps running. The open boot chain needs it to tell a failed start from a power-on. Not run on the panel. | not sent | whether `reboot=warm` is the accepted way to choose between PMIC and SoC reset; Signed-off-by |
| `0012-dt-bindings-display-panel-jd9365da-h3-add-itead-nspanel-pro-120.patch` | Binding for the NSPanel Pro 120 panel in `jadard,jd9365da-h3.yaml`: compatible `itead,nspanel-pro-120-panel`. | not sent | `dt_binding_check` not run; the panel module's real maker is unknown, so the compatible names the product; common gaps |
| `0013-drm-panel-jadard-jd9365da-h3-add-itead-nspanel-pro-120.patch` | NSPanel Pro 120 panel (750×1334, Jadard JD9365) as a new description in the mainline `panel-jadard-jd9365da-h3` driver: the vendor's `panel-init-sequence` (the second vendor sequence is in the driver, unused), per-panel DSI mode flags (VIDEO, BURST, LPM as in the vendor tree; other panels keep the driver's flags), and a per-panel flag `reset_while_dsi_off` that moves the reset pulse to probe and `unprepare`: this JD9365 ignores every command after a reset unless the DSI lanes enter LP-11 after the reset ends, and mainline starts the PHY before `prepare`. Tested on the panel ([display bring-up](board-nspanel-pro-120.md#display-bring-up)). | not sent | depends on `0012`; whether other JD9365 panels need the flag, and whether the host should instead restart LP-11 after `prepare`, is unknown; physical size unset (to measure); split the mode flag change from the panel addition; common gaps |
| `0014-input-touchscreen-add-chipsemi-chsc5xxx.patch` | Skeleton input driver for the Chipsemi CHSC5xxx touch controller of the NSPanel Pro 120 (`chipsemi,chsc5xxx`): reset, boot header logged at probe, threaded IRQ, read of the point buffer through the controller's 32-bit address space, multi-touch slots. Read path only, no firmware update. Report layout from public CHSC5448 and CHSC5816 sources; works on the 120 (positions, swipe, two contacts; [board notes](board-nspanel-pro-120.md#touch-controller)). | not sent | the boot header signature differs from the public sources (`signature unknown` in the log); the controller's exact model is unknown; no binding (`chipsemi` vendor prefix and schema needed); common gaps |
| `0015-phy-rockchip-inno-dsidphy-add-px30s.patch` | `rockchip,px30s-dsi-dphy`: the PX30S uses the 2.5 GHz Innosilicon PHY variant (timing table of the RK3568) and needs `INVERT_TXCLKESC` cleared, as the Rockchip BSP and U-Boot do. Needed for a picture on the 120 (black without it, tested). Only the 120's tree uses the compatible, so the 86 is unchanged. | not sent | binding entry; the BSP detects the PX30S at run time (`DDR_GRF_CON1` bits 15:14), mainline would need either that or the compatible in board DTs; common gaps |
| `0016-drm-rockchip-dsi-px30s-phy-power-on-before-dphy-enable.patch` | `dw_mipi_dsi_plat_data.phy_power_on_first`: powers an external PHY on before `dw_mipi_dsi_dphy_enable()` instead of at the end of `mode_set`, the order of the Rockchip BSP and U-Boot; set only in a new `rockchip,px30s-mipi-dsi` chip data, which only the 120's tree uses, so the 86 is unchanged. Needed for a picture on the 120 (black without it, tested; the PX30S-only form tested on the 120 on 2026-12-16). | not sent | binding entry; whether every SoC with an external PHY wants this order (then no flag and no new compatible); common gaps |
| `0017-thermal-rockchip-add-px30s.patch` | TSADC support for the PX30S (RK3326-S), after the Rockchip BSP: linear code conversion (`k_num`, `b_num` in the table), `rockchip,px30s-tsadc` data (v2 setup plus `GRF_SOC_CON0` TDC mode and trim, v2 enable, 4 MHz clock, 2.1 ms first conversion), and a run-time switch to it for `rockchip,px30-tsadc` when `DDR_GRF_CON1` bits 15:14 read 3. Without it the 120 reads a false critical temperature and powers off. Tested on the 120 with our tree ([board notes](board-nspanel-pro-120.md#thermal-sensor)). | not for upstream as is: the run-time check maps a fixed `DDR_GRF` address, which exists only for the vendor tree's sake | the compatible and table part could go upstream with a binding entry; the run-time check would need a SoC-identification interface mainline lacks; whether the stuck-ADC check of `0007` applies to the PX30S is unknown |
| `0018-watchdog-dw-wdt-dump-cpus-before-the-reset.patch` (#430) | `dw_wdt.pretimeout_dump=1` (off by default, and not in our command line) splits the timeout into two half periods and, from an interrupt kept off CPU0, logs what each CPU runs and a backtrace of every CPU, without changing the time to the reset ([backtraces before a watchdog reset](wallview-os.md#backtraces-before-a-watchdog-reset)). Also returns a watchdog found in interrupt mode at probe to one full period. Not run on the panel. | not sent | depends on `0009`; split: the takeover at probe, the interrupt affinity and the dump are separate changes; upstream would probably want the dump as a pretimeout governor and the affinity left to user space; `idle_task()` and `task_curr()` are not exported, so the driver only links built in (`CONFIG_DW_WATCHDOG=y`, as we have it); common gaps |
| `0006-input-hynitron-cstxxx-keep-contact-across-unpressed-reports.patch` (draft PR #22) | Keeps a contact over up to two unpressed reads (110 ms limit) against the controller's false lifts ([PR #22](https://github.com/bzumik1/wallview/pull/22)). | not sent | not on `main`; number clashes with `0006` on `main`; depends on `0004`; panel trial of this patch unknown; whether other firmware versions need it is unknown; common gaps |

### Kernel changes without a patch file

Applied by `tools/build-recovery.sh` to the kernel tree.

| Source | What it does | Status | Missing |
|---|---|---|---|
| `kernel/dts/px30-itead-nspanel-pro.dts` (copied in, with a `Makefile` line) | Board device tree for the NSPanel Pro. | not sent | a patch with the board binding entry; bindings for `0001` and `0002` first; `dtbs_check`; Signed-off-by |
| `kernel/dts/px30-itead-nspanel-pro-120.dts` (copied in, with a `Makefile` line, and built with the 86's) | Board device tree for the NSPanel Pro 120, derived from the 86 tree; `&dsi_dphy` uses `rockchip,px30s-dsi-dphy` (`0015`) and `&dsi` `rockchip,px30s-mipi-dsi` (`0016`); `&tsadc` `rockchip,px30s-tsadc` (`0017`); CPU clocks through the vendor BL31's SCMI and the PX30S OPP table, as the vendor U-Boot sets them up; the Zigbee radio's power switch GPIO3_A4 held low by a `gpio-hog`. Tested on one unit: display, touch, cpufreq, thermal, Wi-Fi, Bluetooth receive, light sensor, audio and the Zigbee radio ([board notes](board-nspanel-pro-120.md)). | not sent | hardware tests; as for the 86 tree; the SCMI node depends on the vendor BL31 (`arm,smc-id`), and a PX30S `.dtsi` would be the upstream place for it and the OPP table; `aosong,aht20` has no binding (the I2C id table matches it) |
| `pdm@ff0a0000` node in `kernel/dts/px30-itead-nspanel-pro.dts` (#164) | The PX30 PDM controller, missing from mainline `px30.dtsi` although `rockchip_pdm.c` supports `rockchip,px30-pdm`; clocks, reset and DMA request as in the Rockchip BSP `px30.dtsi`. | not sent | belongs in `px30.dtsi` as a disabled node; the binding requires `interrupts`, and the PDM interrupt number is not in the BSP or vendor DT (from the PX30 TRM); `dtbs_check` |
| `kernel/logo/logo_wallview_clut224.ppm` (replaces `logo_linux_clut224.ppm`) | WallView boot logo. | not for upstream: our branding | |
| `kernel/config/*.config` (merged over `defconfig`) | Our kernel configuration. | not for upstream: product configuration | |

## U-Boot (PR #135)

Against U-Boot v2026.10, applied by `tools/build-bootloader.sh`. The build with `0001` to `0010` ran on the dev panel on 2026-12-08: DRAM init at 333 MHz, the watchdog and try counter, the SPL guard by marker and by count, TF-A and U-Boot proper ([results](open-boot-chain-write.md#5-staged-first-write)). The failure paths of `0002`, `0006`, `0008`, `0009` and `0010` have not run on hardware. Host tests (`tools/obc/test-spl-guard.sh`) cover the guard paths of `0008` and `0010`; `0006` and `0009` have none.

| Path in `bootloader/u-boot/` | What it does | Status | Missing |
|---|---|---|---|
| `patches/0001-board-itead-nspanel-pro-86.patch` | NSPanel Pro 86 board: Kconfig target, board code (OP-TEE memory hole), environment whose `wv_boot` reads the loader image from `recovery` and runs it with the vendor DTB by `bootm` (the sequence of kexec trial 5); keeps the Linux image header out of TPL/SPL (`start.S`). | not sent | split the `start.S` fix from the board; replace the WallView-specific environment; Signed-off-by |
| `patches/0002-rockchip-failures-enter-download-mode.patch` | TPL and SPL failures enter BootROM download mode instead of hanging; a weak `board_spl_boot_failed()` runs first, so a board can act on an SPL load failure (`0004` uses it). | not sent | hardware test of the failure path; changes generic `common/spl` for every board with the BootROM helper, so it likely needs an option; Signed-off-by |
| `patches/0003-board-itead-nspanel-pro-86-tpl-watchdog-and-tries.patch` | Weak `tpl_board_init()` at the start of the PX30 TPL; the board sets `CRU_GLB_RST_CON` to `0x1`, counts boot tries in PMU GRF OS_REG7 (`0x575654nn`) and starts `dw_wdt` at its longest timeout before DRAM init ([open boot chain](open-boot-chain-write.md)). | not sent | the try counter in OS_REG7 is WallView policy; raw register access instead of the watchdog driver; split generic hook and board code; Signed-off-by |
| `patches/0004-board-itead-nspanel-pro-86-spl-boot-guard.patch` | SPL boot guard: after more than 3 tries, with the `WTRY` marker set, or on an SPL load failure it zeroes eMMC sector 64, writes the marker, sets OS_REG7 `0x575647rr` and waits for the watchdog, so the next start boots the second loader copy ([open boot chain](open-boot-chain-write.md)). | not for upstream: WallView recovery policy that writes the boot area | |
| `patches/0005-rockchip-px30-watchdog-second-global-reset.patch` | Option `ROCKCHIP_PX30_WDT_FIRST_GLOBAL_RESET` (default y, as before); with it off, `arch_cpu_init` sets `CRU_GLB_RST_CON` to `0x1`, so the watchdog keeps the second global reset that the vendor chain uses and that keeps OS_REG7 on this panel ([open boot chain](open-boot-chain-no-usb.md)). | not sent | whether a first global reset clears the PMU GRF (not measured); whether upstream wants an option or a board hook; Signed-off-by |
| `patches/0006-rockchip-sdram-px30-bound-gate-training-and-dfi-wait.patch` | The PX30 TPL's gate training gives up after 1000 retries per rank and the wait for `dfi_init_done` after 100 ms, so `sdram_init()` returns an error (which `0002` turns into download mode) instead of looping forever. | not sent | hardware test of the limits (a normal init passes); whether upstream wants other limits; the same loops in other Rockchip SDRAM drivers not checked; Signed-off-by |
| `patches/0007-board-itead-nspanel-pro-86-tpl-watchdog-after-dram.patch` | Weak `tpl_board_dram_done()` after `sdram_init()` in the PX30 TPL; the board arms `dw_wdt` before DRAM init only while the try counter is at most 3, and always after a successful DRAM init, so a DRAM init that keeps failing ends in download mode without a watchdog ([open boot chain](open-boot-chain-write.md)). | not sent | WallView policy on top of `0003`; split generic hook and board code; Signed-off-by |
| `patches/0008-board-itead-nspanel-pro-86-guard-write-failure-by-count.patch` | When the SPL guard decided by count (more than 3 tries) and cannot zero sector 64, or has no eMMC, the SPL turns the MMU and caches off and enters BootROM download mode instead of booting on (option (d), [open boot chain](open-boot-chain-write.md)). | not for upstream: WallView recovery policy on top of `0004` | |
| `patches/0009-ram-rockchip-px30-bound-mode-register-waits.patch` | The PX30 DRAM controller's mode register read and write waits give up after 100 ms and fail the DRAM init, instead of waiting forever; `pctl_read_mr` returns an error. | not sent | hardware test (the DDR3 path of this panel sends no mode register command through them); other Rockchip SDRAM drivers not checked; Signed-off-by |
| `patches/0010-board-itead-nspanel-pro-86-watchdog-before-download-mode.patch` | The SPL restarts `dw_wdt` right before it enters download mode and around the guard of `board_spl_boot_failed`, so download mode gets a whole watchdog window ([rescue](open-boot-chain-rescue.md)). | not for upstream: WallView recovery policy on top of `0004` and `0008` | |
| `patches/0011-ram-rockchip-px30-build-only-the-selected-dram-type.patch` (draft PR for #133, [DRAM at 666 MHz](dram-666-open.md)) | The PX30 TPL compiles out the code of the DRAM types it is not built for (DDR4, LPDDR2, LPDDR3 branches of `sdram_px30.c`), since the TPL holds one type per build; behaviour for the built type is unchanged. Frees 1293 bytes of the 10240-byte TPL limit for this board. | not sent | hardware test (DDR3 path of this panel, stage E1); Signed-off-by |
| `patches/0012-ram-rockchip-px30-ddr3-666-mhz-parameters.patch` | Option `TPL_RAM_PX30_DDR3_666`: a second DDR3 parameter set at 666 MHz (the vendor's runtime controller, NoC and PHY values read on this panel, `INIT0` recomputed for 500 µs and `INIT1` for 200 µs, the rest as the 333 MHz set), no automatic self-refresh above 400 MHz, the scheduler's aging registers as a constant and the vendor de-skew table; a weak `px30_sdram_use_666()` chooses it. | not sent | hardware test (stages E2-E4); the timing values come from one board's vendor read-out, not from a JEDEC calculation per speed bin; upstream likely wants a build-time choice instead of the weak hook; Signed-off-by |
| `patches/0013-board-itead-nspanel-pro-86-dram-666.patch` | Weak `tpl_board_dram_check()` after `sdram_init()` in the PX30 TPL. The board trains at 666 MHz when no SoC reset caused the start and the try counter is 1, and raises `vdd_log` (RK809 BUCK1) to 1.125 V over I2C0 first; it checks the detected geometry, runs a data test, and records the voltage, the result and the gate results in PMU GRF OS_REG4 to OS_REG6 ([design](dram-666-every-start.md)). | not for upstream: WallView boot policy; the weak hook could go with `0012` | |
| `patches/0015-debug-uart-no-output-in-a-tpl-without-serial.patch` | `debug_uart.h` declares empty functions in a TPL built without `TPL_SERIAL`; before, such a build with `DEBUG_UART` failed to link (`undefined reference to printascii`). | not sent | whether upstream prefers a Kconfig dependency; SPL without `SPL_SERIAL` not checked; Signed-off-by |
| `patches/0016-board-itead-nspanel-pro-86-dram-fallback-unconfirmed-start.patch` | Board environment: a 666 MHz start whose predecessor never reset the try counter in `misc` ends in a watchdog reset, and the loader kernel gets no RK809 restart handler. | not sent | board policy, not for upstream |
| `configs/nspanel-pro-86_defconfig`, `dts/px30-itead-nspanel-pro-u-boot.dtsi`, our kernel DTS | Board configuration and device tree. | not sent | goes with the board patch; DTS upstream in Linux first |
| `patches/0014-board-itead-nspanel-pro-86-boot-key-download-gesture.patch` (#294) | Board override of `rockchip_dnl_key_pressed` in U-Boot proper: SARADC channel 2, read only on a first start from power-on or `reboot`, enters BootROM download mode on a hold-release-press-release gesture; a stuck key boots on after 8 s ([BOOT key](open-boot-chain-boot-key.md)). | not sent | board policy of the open boot chain; goes with the board patch, if at all |
| `fragments/*.config` | Trial builds (kexec, SPL eMMC test). | not for upstream: test configuration | |
| `trial-patches/0101-kexec-trial-progress-codes.patch` | Trial builds only (`UBOOT_TRIAL_PATCH`): progress codes in PMU GRF OS_REG7 (since trial 4 also at every command and inside `bootm`), all clock gates open, for the kexec trial ([open boot chain](open-boot-chain-no-usb.md#second-trial-build-progress-codes-in-os_reg7)). | not for upstream: debugging aid | |
| `trial-patches/0103-kexec-trial-open-clock-gates.patch` | Trial 6 only, without `0101`: opens all clock gates in U-Boot proper's `arch_cpu_init`, as a cold reset leaves them, so the production U-Boot proper runs by `kexec` ([open boot chain](open-boot-chain-no-usb.md#sixth-trial-build-the-production-u-boot-proper)). | not for upstream: debugging aid | |
| `trial-patches/0102-kexec-trial-watchdog-feeds.patch` | Trial builds only, on top of `0101`: at most 5 restarts of the running `dw_wdt` at one-shot progress points, so the kexec trial is not cut by the watchdog budget ([open boot chain](open-boot-chain-no-usb.md#fourth-trial-build-counters-in-every-command-and-in-bootm)). | not for upstream: debugging aid | |

Dropped: the former `0002-board-itead-nspanel-pro-86-boot-key-escape.patch` (a weak `board_brom_dnl_key_pressed()` hook and a raw SARADC read of the BOOT key in the TPL and SPL) is not carried; the key read ran before the watchdog without its clock and reset set up, and a misread meant download mode without a way back ([open boot chain](open-boot-chain-write.md#4a-no-write-evidence-required-before-s1)). The later patches moved up one number.
TF-A v2.15.0 is built for `PLAT=px30` without changes.

## WebKit (WPE)

`0001`–`0003` are in `buildroot/patches/wpewebkit/` on `main`.

| Patch | Where | What it does | Status | Missing |
|---|---|---|---|---|
| `0001-style-compare-custom-property-pointers-first` | `main` | Compares custom property values by pointer before the deep comparison. | not sent | measurement after the change (unknown); common gaps |
| `0002-eventhandler-no-hit-test-for-captured-touch-moves` | `main` | No hit test on touch moves of a captured pointer, under `PLATFORM(WPE)`. | not sent | behaviour tests against the pointer events specification; measurement after the change (unknown); common gaps |
| `0003-jsc-clone-cacheable-dictionary-objects` | `main` | `objectCloneFast` also clones cacheable dictionaries; 2.15 → 0.59 ms ([performance](performance.md)). | not sent | the differential test is not in the repository; common gaps |
| `0004-scrolling-commit-layer-positions-on-every-refresh` | closed PR #9 | Scrolling thread commits layer positions on every refresh. | not sent | not carried (see below); worse without `0005` |
| `0005-realtime-compositor-painting-and-vblank-threads` | closed PR #9 | Compositor, painting and vblank threads real-time. | not sent | not carried; scheduling policy fit for upstream unknown |
| `0006-compositor-do-not-wait-for-unfinished-tiles` | closed PR #9 | Compositor does not wait for unfinished tiles. | not sent | not carried; tests |
| `0007-displaylink-full-speed-clients-without-observer` | closed PR #9 | Display link serves full-speed clients without observers. | not sent | not carried; needs `0004` |
| `0008-svg-stroke-dash-change-repaints-circles-without-layout` | draft PR #11 | A dash change repaints SVG circles and ellipses without layout (#10). Measured in a container: about −14 % spinner main-thread time. | not sent | measurement on the panel; WebKit tests; common gaps |
| `0009-eventdispatcher-touch-drags-scroll-on-scrolling-thread` | closed PR #9 | Touch drags scroll on the scrolling thread even in synchronous wheel regions. | not sent | not carried; changes event semantics, needs discussion and tests |
| `0010-webpageproxy-coalesce-touch-moves` | closed PR #9 | Coalesces touch moves while the page has not answered. | not sent | not carried; did not help frames, effect on page latency not measured |

PR #9 was closed because WebKit became the conservative fallback engine; its patches stay on branch `t3-mac/webkit-scroll-frames` with the method and numbers in that branch's `docs/performance.md`.

## cage

`buildroot/patches/cage/`, against cage 0.2.1.

| Patch | What it does | Status |
|---|---|---|
| `0001-Stack-the-panel-UI-above-every-other-client` | The client with uid `CAGE_UI_UID` is stacked above all others, placed at 0,0 without a size, skipped on a layout change and never given the keyboard focus (after a `view_destroy` the first view that is not the UI's gets it, or nothing). Also forwards libinput's touch cancel, once per client, and no longer dereferences a missing focus in `press_cursor_button`. | not for upstream: `Upstream: N/A WallView specific` in the patch; the touch cancel forwarding alone would fit upstream as its own patch, not split yet |
| `0002-Offer-other-clients-only-the-globals-the-browser-needs` | Other clients see only an allowlist of Wayland globals. | not for upstream: same header |

[Panel UI](panel-ui.md) plans a further cage change for the display hand-over; it has no patch yet.

## Buildroot

| Source | What it does | Status | Missing |
|---|---|---|---|
| `buildroot/external.mk`: `ENABLE_WPE_PLATFORM*` options and `WPEWEBKIT_TARGET_CONFIGURE` dependencies | Builds WPE WebKit with the WPEPlatform DRM backend. | not sent | a Buildroot option and patch; dependencies include `xkeyboard-config`, without which the browser crashed at start ([performance](performance.md)), today selected in our defconfig; Signed-off-by |
| `buildroot/package/ot-br-posix` | Buildroot has no OpenThread Border Router package; ours builds `otbr-agent` and `ot-ctl` from a pinned commit with its submodules. | not sent | a generic package with options for the features instead of our fixed set, `DEVELOPERS` entry, `check-package`, test in `support/testing`; with `OTBR_REST` the pin links a system `libcjson` when `pkg-config` finds one in staging and its bundled cJSON otherwise (nothing selects `libcjson` today, so the bundled one is used; if a package ever selects it, the link changes without notice), so upstream needs `libcjson` as a dependency; Signed-off-by |
| `buildroot/external.mk`: `-mno-outline-atomics` | Faster atomics on the Cortex-A35. | not for upstream: tuning for our CPU | |
| `buildroot/board/wallview/*.fragment`, `post-build.sh`, `inittab-arm.sh` | BusyBox options and root file system changes. | not for upstream: product configuration | |

## Other upstream projects

| Project | Source | What it is | Status | Missing |
|---|---|---|---|---|
| Nabu Casa `silabs-firmware-builder` (pinned in `.github/workflows/radio-firmware.yml`) | `radio-firmware/manifests/*.yaml` | Board manifests for the panel's EFR32MG21: Zigbee coordinator, router, OpenThread RCP. The SDK patches they list are the builder's, not files of ours. | not sent | whether the builder takes third-party boards is unknown; test evidence for the router image unknown |
| OpenThread Border Router (`ot-br-posix`, pinned in `buildroot/package/ot-br-posix`) | `buildroot/package/ot-br-posix/0001-do-not-treat-warnings-as-errors.patch` | Drops `-Werror` from the top-level compile options, which also cover the bundled OpenThread and mbedtls: with Buildroot's `-O2`, `_FORTIFY_SOURCE` and GCC 14, `mbedtls_xor()` inlined into `ctr_drbg_update_internal()` gives a false `-Warray-bounds` warning. | not for upstream: a distribution build setting; the false warning itself belongs to mbedtls and GCC | |

Debian packages in the Chromium tree (`tools/build-chromium-root.sh`) are assembled without patches.

## Upstream bugs and gaps without a patch

| Project | Finding | Status | Missing |
|---|---|---|---|
| Mesa (25.0.7, Debian) with Chromium's GPU sandbox | The `disk$` shader cache queue starts threads before the sandbox, which is fatal with `--gpu-sandbox-failures-fatal=yes`; with the cache disabled, `disk_cache_set_callbacks()` still starts the queue and its `sched_setscheduler(SCHED_BATCH)` is killed by Chromium's GPU seccomp policy. [Diagnosis](https://github.com/bzumik1/wallview/issues/60#issuecomment-7434581416). | not sent. Worked around in our code since PR #148: `MESA_SHADER_CACHE_DISABLE=true` and the preload shim `buildroot/board/wallview/kiosk/wallview-kiosk-preload.c`, which ignores `pthread_setschedparam(SCHED_BATCH, 0)`; not a patch against Mesa or Chromium. Panel trial passed 2026-12-05 ([Chromium](chromium.md)) | check current Mesa and Chromium; whether Mesa or Chromium should change; minimal reproducer; upstream patch |
| U-Boot v2026.10 `bootm` of an Android boot image (kexec trial 4, [open boot chain](open-boot-chain-no-usb.md)) | With `CMD_ABOOTIMG`, `boot_get_kernel`, `bootm_find_os` and `select_ramdisk` read the Android header from `get_abootimg_addr()` (`loadaddr` unless `abootimg addr` ran), not from the address given to `bootm`, so `bootm <img> <img> <fdt>` fails when the image is not at `loadaddr`. Worked around with `abootimg addr ${wv_img}` before `bootm` in `0001` and the trial `bootcmd`, confirmed on the panel (trial 5, 2026-12-06). | not sent | whether the explicit `bootm` argument should win upstream |
| U-Boot, PX30 SDRAM (source reading, [DRAM at 666 MHz](dram-666-open.md)) | `sdram_px30.c` retries gate training without limit and waits for `dfi_init_done` without limit; `tpl.c` calls `hang()` on an error. | not sent | `0006` of PR #135 caps both and `0009` the mode register busy waits in `sdram_pctl_px30.c` (U-Boot table above) |
| Linux `rtw88_8723ds` | Once, a `kexec`ed kernel had no Wi-Fi: `failed to dump efuse logical map`. Worked around in the initramfs with an SDIO power cycle ([test log](test-log.md)). | not sent | root cause unknown; reproducer; check a current kernel |
| Home Assistant ESPHome integration (2026.11.3) | `media_player.py` maps only the media player states idle, playing and paused; a device that reports `MediaPlayerState.ANNOUNCING` (4, in the ESPHome API) raises `KeyError` in the state update (seen on the panel 2026-12-05, #41). Worked around in our agent since PR #154: announcements are reported as `playing`. | not sent | check current Home Assistant; whether the API state should be mapped or never sent |
| Home Assistant intents (`cs`, Home Assistant 2026.11.3, unchanged in 2026.12.0) | `HassBroadcast` sentence `<oznam> [<vsude>] [že] {message}` with `oznam: (oznam\|řekni)` matches any sentence that starts with „řekni“: „řekni mi kdy přijde úterní dodávka“ became a broadcast of „mi kdy přijde úterní dodávka“ (checked with the `conversation/agent/homeassistant/debug` WebSocket command). With "Prefer handling commands locally" on, such questions never reach the LLM agent; Home Assistant answers „Hotovo“ and broadcasts the text to the other satellites. | sent: [OHF-Voice/intents#4420](https://github.com/OHF-Voice/intents/issues/4420) | upstream fix |
| Home Assistant Assist pipeline | When a command falls through to an LLM conversation agent, a satellite stays silent until the answer: no short spoken acknowledgement ("Moment.") from Home Assistant, which knows the hand-off and has the pipeline's TTS. WallView does it on the panel instead (thinking sound #371, filler words synthesized by the integration through the pipeline TTS and played by the agent, #367, #372, #373). Proposal: the pipeline streams a cached, universal filler phrase in the pipeline's own voice when the agent is slow, then the answer in the same stream. An open feature request asks for the same: [home-assistant discussion #5137](https://github.com/orgs/home-assistant/discussions/5137) (2026-10-11); no other request found on 2026-12-13. | sent 2026-12-15, closed unmerged the same day: [core#198398](https://github.com/home-assistant/core/pull/198398) | [how to try again](#home-assistant-waiting-phrases-how-to-try-again) |
| Linux `stk3310` | Chip id `0x5f` is unknown to the driver (register map works); the default gain and integration time read 0 indoors. Its light integration times are about 25.7 ms × 2ⁿ with n capped at 6, not the driver's table (the 0.189440 s entry integrates 1.64 s), and proximity refreshes once per light integration ([sensor timing](home-assistant.md#sensor-timing), 2026-12-12). | not sent | patch for the id and its own time table; part identification |
| Cog | The DRM `modeset` renderer crashed (SIGSEGV) loading Home Assistant on 2026-11-26; we use `gles`. | not sent | backtrace, version, check a current release; cause unknown |
| Home Assistant frontend | The loading spinner animates an SVG stroke dash forever, costing a frame's layout (#10). We fix the engine instead (WebKit `0008`). | not sent | whether the frontend should change is not decided |
| Linux `dw-mipi-dsi` | No interrupt handler, so link errors are never reported ([display refresh](display-refresh.md)). A gap, not a confirmed bug. | not sent | patch |
| Linux `dw_wdt` (6.18.63, source reading) | `dw_wdt_set_pretimeout()` programs the timeout again from the rounded `wdd->timeout` and rounds each half up. With whole-second rounding (100 MHz clock) `WDIOC_SETTIMEOUT` 20 followed by `WDIOC_SETPRETIMEOUT` resets after 42.9 s instead of 21.5 s; the reverse order ends right. Our patch `0018` does not use that call. | not sent | a test on hardware; a fix that keeps the requested timeout |
| Linux and TF-A, PX30 DRAM frequency scaling | Neither has it ([DRAM at 666 MHz](dram-666-open.md)). A missing feature. | not sent | open implementation; a 666 MHz table for the U-Boot TPL is `0012` (U-Boot table above) |

## Home Assistant waiting phrases: how to try again

What we proposed: a pipeline setting `waiting_phrases`. When an LLM agent has not started to answer within one second, the pipeline speaks a short phrase as the first text of the streamed answer. The panel does not depend on it, it has its own filler words.

A Home Assistant maintainer closed [core#198398](https://github.com/home-assistant/core/pull/198398) on 2026-12-15: pipelines move into the Voice Support application, the pipeline integration should not get more complicated, and "when voice support supports pipelines, this can be considered there". The reason was direction, not the code; all checks passed. It is an opening, not a promise. No date is known. Our question where to follow the plans is [in the same PR](https://github.com/home-assistant/core/pull/198398#issuecomment-7740197300).

**Do not reopen or extend the core PR.** The way in is the app:

1. Wait until Voice Support runs whole pipelines. On 2026-12-15 (version 0.3.1) it only verifies wake words and finds the start and end of a command. Source: [OHF-Voice/app-voice-support](https://github.com/OHF-Voice/app-voice-support) (Python, Apache-2.0); watch its `voice_support/CHANGELOG.md` and `PROTOCOL.md`. The Home Assistant side is the `voice_support` integration in core.
2. Get a clear yes first: ask in an issue there, or where the maintainers point us, with the user problem, the behaviour below and a link to [feature request #5137](https://github.com/orgs/home-assistant/discussions/5137). No code before that.
3. Write it new for the app. Reusable are the behaviour, the test cases and the texts, probably not the core code.
4. Open a draft PR from a fork with the repository's template, one change per PR, and the frontend and documentation parts linked. Jakub reads and understands every change, confirms the checkboxes and answers maintainers personally ([AI policy](https://developers.home-assistant.io/docs/ai_policy)).

Behaviour that reviews and tests settled:

- The agent keeps working while the phrase is spoken. The phrase comes first, the answer follows in the same audio stream, and the phrase is not in the chat log.
- No phrase for commands the built-in agent handles, for agents that answer within a second, or for a text-to-speech engine without streaming input.
- Whitespace is not the start of an answer, also before a tool call.
- An error after a phrase or after a partial answer is spoken once.
- When the phrase cannot start, the run behaves as if there were no phrase.
- Open: Google Chirp 3 HD voices end a call after 5 seconds without text, so a later answer is lost. A separate fix for the `google_cloud` integration exists on a local branch only (`google-cloud-tts-stream-limits`) and never ran against the real service.

Where the work is:

| Part | Place |
|---|---|
| Core code and tests | branch `assist-pipeline-waiting-phrases` in the fork `bzumik1/core` (a7eaccd3) |
| Frontend field | [frontend#56946](https://github.com/home-assistant/frontend/pull/56946) (draft), branch `voice-assistant-waiting-phrases` |
| User documentation | [home-assistant.io#51962](https://github.com/home-assistant/home-assistant.io/pull/51962) (draft) |
| Developer documentation | [contributors.home-assistant.io#326](https://github.com/home-assistant/contributors.home-assistant.io/pull/326) (draft) |
| Design, review decisions, test kit | `~/ha-upstream/notes` and `~/ha-upstream/test-kit` on Jakub's Mac only |

## Not upstream projects

- Touch controller firmware changes and `tools/touchfw/snapfix/` (draft PR #24): they change the vendor's closed firmware and our own `wallview-touch`.
- `reference/vendor/`: decompiled vendor device tree; a hardware reference, and compiled unchanged into the `RSCE` resource of our boot images for the vendor U-Boot (`reference/vendor/README.md`).

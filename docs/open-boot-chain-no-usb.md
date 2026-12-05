# Open boot chain without USB

Status 2026-12-05: study done, nothing written; the kexec trial (section 4) is built. Jakub's constraint: the wall panel is never taken down or opened for a test, so stage R of [the write procedure](open-boot-chain-write.md) (RAM boot over micro-USB) is not available. Question: can the new chain reach this panel without opening it, and how safely.

Labels: **[P]** proven on this panel, **[S]** stated by source code we have, **[A]** assumed.

## 1. What is known

- There is no BootROM dump. `local/uboot-analysis-20261201` holds only the vendor U-Boot, trust, headers and a disassembly helper, and no public PX30 or RK3326 BootROM dump or analysis was found. Every BootROM claim below is therefore [A] or [S] from U-Boot's side of the interface.
- BootROM interface [S] (`arch/arm/mach-rockchip/bootrom.c`, v2026.10): a first stage returns to the BootROM from `save_boot_params` with `0` (continue: load the next stage of the same ID block) or `1` (enter download mode). Nothing in U-Boot, TF-A or rkbin says what the BootROM does with other values, with an ID block whose header is invalid, or with a stage that hangs.
- ID block copies: the vendor wrote five copies (sectors 64, 1088, 2112, 3136, 4160) [P, dump]. That the BootROM tries copy 2 when copy 1's header is invalid is [A]. Every guard in the write procedure depends on it.
- Watchdog: `dw_wdt` runs while a slot runs (`WDT_CR` = `0x9`, longest `TORR`, about 21 s) [P]. A watchdog reset under the vendor chain is calibrated: SSH again after 62 s, `CRU_GLB_RST_ST` bit 3 [P, [logging](logging.md#calibration)]. The vendor leaves `CRU_GLB_RST_CON` = `0x1` [P]; mainline U-Boot's `px30.c` sets `0x3` (watchdog as first global reset) [S].
- The vendor DTB in `recovery` has the watchdog `disabled` [P], so the loader kernel does not feed a running watchdog, and the loader takes longer than 21 s ([bring-up guide](bring-up-guide.md)).
- PMU GRF OS registers (read 2026-12-05): `0x200` (boot mode) 0, `0x208`/`0x20c` DDR information, `0x210`–`0x21c` and `0x234`–`0x23c` 0, `0x220`–`0x22c` look like power-on noise, `0x230` = `0x3456789A`. Whether any survives a watchdog reset is N0.3 of [mainline U-Boot](mainline-uboot.md), still unmeasured.
- Memory map seen by Linux: `0x0`–`0x1fffff` (vendor BL31, `ramoops@110000`) and `0x08400000`–`0x0a1fffff` (vendor OP-TEE) are not System RAM [P]. The env's scratch addresses (`0x500000`, `0x0c000000`, `0x20000000`) lie outside both.
- The guard marker (last sector of `smatek`) reads zero [P].
- The BOOT key cannot be read from Linux until PR #147 (`ROCKCHIP_SARADC=y`) is installed.

## 2. Can a first stage protect itself without USB

Only partly. Any fallback to the vendor chain needs the BootROM to boot copy 2, and only code that already runs can invalidate copy 1:

| Failure | Protection without USB | Basis |
|---|---|---|
| mainline TPL fails DRAM init or hangs | none: patch 0003 enters download mode (a brick without USB); a hang loops or stays | the TPL has no eMMC driver and the BootROM has no known "try next copy" return |
| SPL hangs before it arms the watchdog | none | — |
| SPL, TF-A, U-Boot or kernel hangs after the SPL armed the watchdog and set a try marker | the next start's SPL sees the marker, zeroes sector 64, resets; copy 2 boots | [A] BootROM fallback; [A] the marker survives the reset (N0.3); the loader would need a watchdog-enabled DTB |
| U-Boot proper runs, a later stage fails | today's `wv_guard`, but only after a power cycle (no watchdog) | [A] BootROM fallback |

Two changes would shrink the unprotected part, both untested:
- keep the vendor DDR blob of copy 1 as TPL (the code that runs today) with a mainline SPL, which removes the riskiest new code (DRAM init) at the cost of the open DRAM init;
- for this panel, SPL load failures should take the guard path (zero sector 64, reset) instead of download mode.

## 3. Testable without risk

- N0.3: write an unused OS register (for example `0x234`), SIGKILL the watchdog feeder, read it after the reset. Worst case the calibrated watchdog reset. Needs the lock and Jakub's yes (not in the approved list).
- U-Boot proper by `kexec` (approved, item 3): proves U-Boot's DT, eMMC read, the `wv_load` parse of `recovery` and the hand-off to the loader on this board, under the vendor BL31. It cannot test the TPL, SPL, TF-A v2.15 or the BootROM.
- Not testable on this panel without risk: the BootROM fallback to copy 2, the TPL, the SPL, TF-A v2.15. A second NSPanel Pro 86, or any RK3326 device with USB Maskrom access, could test the BootROM behaviour.

## 4. The kexec trial

Built 2026-12-05 from v2026.10 with `bootloader/u-boot/fragments/kexec-trial.config`, `tools/obc/kexec-uboot.sh` runs it. Under `risk-reviewer` before it runs.

- No eMMC write code: `# CONFIG_MMC_WRITE is not set`, and the write paths that need it or write outside the block interface are off as well (fastboot, `rockusb`, `ums`, RPMB, hardware partitioning, FAT write). Checked in the linked `u-boot`: no `mmc_bwrite`, `mmc_berase`, `mmc_hwpart_config`, `mmc_set_part_conf`, `mmc_set_boot_bus_width`, `mmc_set_rst_n_function` or RPMB symbol. What remains of the write side is generic (`blk_dwrite` with no MMC write operation behind it), `mmc_switch` (bus width, speed, `mmc_switch_part` to the user area, as Linux does on every boot) and `mmc wp` (power-on write protection of the boot partitions), which nothing in the env calls; the serial console is closed in the wall.
- `bootcmd` does not run `wv_guard`. It first writes the vendor value `0x1` back to `CRU_GLB_RST_CON` (see below), then reads `recovery` (`wv_load`), copies the vendor DTB to `0x0b000000`, enables `/watchdog@ff1e0000`, adds `/reserved-memory/optee@8400000` (`no-map`, `0x08400000`–`0x0a1fffff`; probably redundant, since the board's `rockchip_dram_init_banksize_fixup` already splits the banks around it) and runs `bootm`. For this header version `bootm` runs the kernel in place and ignores `ramdisk_addr_r`: it copies the ramdisk and the DTB below `initrd_high`, at the top of RAM. An arm64 `Image` must start on a 2 MiB boundary, so `wv_img` is `0x201ff800` (patch 0001, also for the real chain): the kernel starts at `0x20200000` and its `image_size` `0x1d90000` ends at `0x21f90000`. `BOOTDELAY` 0, `LINUX_KERNEL_IMAGE_HEADER` for `kexec`.
- U-Boot proper also changes state [S]: `arch_cpu_init` sets `CRU_GLB_RST_CON` to `0x3` (watchdog as first global reset), which `bootcmd` sets back to `0x1`; a hang in that sub-second window resets through a watchdog-triggered first global reset, which has never run on this panel (every mainline `reboot` goes through the RK809, [logging](logging.md)); the plug is behind it. The clock driver sets APLL to 600 MHz (the lowest Linux OPP) and NPLL and the bus clocks to their defaults. The RK809 driver writes `POWER_EN_SAVE0/1` and sets `BUCK4_CMIN` (`0xc6`) bits `0x60`, the under-voltage protection that shuts down LDO3 and resets the PMIC (`rk8xx.c`); under the vendor chain the register reads `0x04` and both save registers 0 [P], so this is new state that lasts until the PMIC resets. Its worst case is a PMIC reset, a full restart. The script prints the register before and after. The eMMC supplies are `regulator-always-on`, so `mmc_power_cycle` cannot switch them off.
- `kexec` copies only the header's `image_size`, which for U-Boot ends at `__bss_end` and leaves out the end of `.rela.dyn` and the appended DTB; the script pads `image_size` to the file size in a copy before loading.
- Way back: the slot's running watchdog (`wallview-guard` pings every 5 s, about 20 s timeout); U-Boot does not feed it, so a hang or a failed `bootm` resets through the unchanged vendor chain within about 15–20 s. The path from `kexec -e` to the loader kernel's `dw_wdt` probe (U-Boot start, reading 40 MB of `recovery`, the kernel start) is unmeasured and must fit into the 15–20 s left after the last ping (the script fires `kexec -e` just after a ping, seen as a reload of `WDT_CCVR`); if it does not, the result is a false `vendor`, which is safe. The loader kernel picks up the running watchdog from the enabled node and its command line has `watchdog.open_timeout=180`. Second way back: the power plug `switch.zasuvka`.
- Writes: none by U-Boot; the loader and the slot write what every boot writes (`WALLVIEW-TRIES`, log slot 1).
- Evidence: the loader's log in `misc` slot 1 holds its command line from this boot: `open` (the `recovery` header's command line, no vendor arguments) or `vendor` (the watchdog or a reset went through the vendor chain). The script also compares `boot_id` (unchanged: `kexec -e` never ran) and prints `CRU_GLB_RST_CON` and `CRU_GLB_RST_ST` before and after. A watchdog reset under the vendor value `0x1` is calibrated (`CRU_GLB_RST_ST` bit 3 [P]); another reset bit after a `vendor` result points to a hang while U-Boot's `0x3` was in force, between its `arch_cpu_init` and `bootcmd`. Otherwise a `vendor` result does not locate the fault: a failed `fdt` step or `bootm`, a kernel hang and a loader too slow for the watchdog all look the same without a write.
- Not covered: TPL, SPL, TF-A v2.15 and the BootROM; the cold state after the vendor U-Boot (Linux has already set clocks and power domains).

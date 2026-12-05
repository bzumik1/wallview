# Open boot chain without USB

Status 2026-12-05: study in progress, nothing written. Jakub's constraint: the wall panel is never taken down or opened for a test, so stage R of [the write procedure](open-boot-chain-write.md) (RAM boot over micro-USB) is not available. Question: can the new chain reach this panel without opening it, and how safely.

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

## 4. The kexec trial (draft, not reviewed)

- Build: `bootloader/u-boot/fragments/kexec-trial.config` plus `CONFIG_LINUX_KERNEL_IMAGE_HEADER=y` and `# CONFIG_MMC_WRITE is not set`, so U-Boot cannot write the eMMC at all; check the `.config` and that no MMC write symbol is linked. `wv_guard` then reads the (zero) marker and writes nothing.
- The slot's running watchdog is the way back: U-Boot does not feed it (`WDT` off), so any hang resets into the vendor chain within about 21 s; the power plug `switch.zasuvka` is the second way back.
- So that a successful trial is not cut by the watchdog in the loader, the trial env enables `/watchdog@ff1e0000` in the vendor DTB copy in RAM (`fdt set ... status okay`), as in N0.4; the loader kernel then feeds the running watchdog until its `kexec` into the slot.
- Evidence: the loader's log in `misc` slot 1 holds its command line from this boot (no other loader runs after it): boot chain `open`.
- Open: how `bootargs` combine with the header's command line in `bootm` of an Android image; the trial counts one `WALLVIEW-TRIES`; `risk-reviewer` before it runs.

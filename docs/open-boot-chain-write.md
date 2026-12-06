# Writing the open boot chain to the dev panel

Status 2026-12-06: prepared, nothing written. The chain has never run on any PX30 of this board, and there has been no desk unit since 2026-11-11 ([incident](incident-2026-11-11-recovery-boot.md)). The panel stays closed, so micro-USB, Maskrom and the UART are not available: opening it is a last-resort rescue that is never planned ([no USB](open-boot-chain-no-usb.md)). The earlier stage R (RAM boot over USB) is therefore dropped, and this document is the procedure without USB. Background: [mainline U-Boot](mainline-uboot.md), [DRAM at 666 MHz](dram-666-open.md).

The items of the 2026-12-06 Fable review (NO-GO on 383a044) are addressed in this document, pending re-review. Its TF-A finding (`px30_soc_reset_config` sets bits 6/7 and `rst_out`) does not apply: `grep -rn` finds no caller in TF-A v2.15.

Labels as in [no USB](open-boot-chain-no-usb.md): **[P]** proven on this panel, **[S]** stated by source code, **[A]** assumed.

## 1. What gets written

| Where | What | Size |
|---|---|---|
| `smatek` (`mmcblk0p16`, raw sector 5850112 = 0x594400 = `CONFIG_SYS_MMCSD_RAW_MODE_U_BOOT_SECTOR`) | `u-boot.itb`: TF-A v2.15 BL31 plus U-Boot proper | about 1 MB |
| last sector of `smatek` (raw 0x59C3FF) | the guard marker, `WTRY` or `TRIL` | 1 sector |
| ID block copy 1, sectors 64-267 | `idbloader.img`: TPL (DRAM at 333 MHz) plus SPL, header sector last | 204 sectors (104448 bytes) |

The sector counts come from the file size, derived by `tools/obc/obc-stage.sh`, which also checks header0 (magic `0x0FF0AA55`, `init_offset` 4, `init_offset` + `init_boot_size` = the file's sectors; header0 has no payload checksum). For the production `idbloader.img`: header0 in sector 0, sectors 1-3 zero, payload from sector 4, body sectors 1-203 go to 65-267, header to 64.

Nothing else is written: ID block copies 2-5 (sectors 1088, 2112, 3136, 4160), vendor storage, `uboot`, `trust`, `misc`, the U-Boot env, the BCB, golden and `recovery` stay. `u-boot-rockchip.bin` is never used, because it overwrites copies 2-5 and vendor storage. U-Boot proper boots `recovery` (the loader) through `wv_boot`, as the vendor U-Boot does today, so slots, OTA and golden are unchanged.

## 2. The protection design

The chain protects itself with the watchdog, a try counter in a register that survives a watchdog reset, and the BootROM's fallback to vendor copy 2 when copy 1 is invalid.

- **TPL**, first code of the chain, before DRAM init: writes `CRU_GLB_RST_CON` = `0x1` (the vendor value, under which a watchdog reset is calibrated [P]), increments the try counter in OS_REG7 (`0xff01021c`, value `0x575654nn`, `nn` = starts since the last confirmation) and arms `dw_wdt` with the longest timeout (`WDT_CR` `0x9`, `TORR` TOP 15, as Linux leaves it).
- **SPL and U-Boot proper** keep `CRU_GLB_RST_CON` at `0x1` in `arch_cpu_init` (patch 0006). Upstream writes `0x3` there, which makes a watchdog reset a first global reset: never run on this panel, and not known to keep OS_REG7. Without 0006 the guard's own wait for the watchdog would be such a reset.
- **SPL**: restarts the watchdog and decides. If there have been more than 3 starts without confirmation, or the marker reads `WTRY`, it runs the **guard**: it zeroes sector 64 (the header of copy 1), then the marker, writes `0x575647rr` to OS_REG7 (`rr` = reason: 1 tries, 2 marker, 3 SPL load failure) and waits for the watchdog. The guard decides by count first. If the marker reads `TRIL`, the SPL writes `WTRY` and boots on. An SPL that cannot load the FIT also takes the guard (reason 3) instead of download mode. If the write of sector 64 fails, the SPL writes nothing more and boots on. If the SPL's eMMC init fails (`wv_emmc` returns NULL) or a write fails (`blk_dwrite`), the guard cannot write, the SPL cannot load the FIT either, and `board_spl_boot_failed` cannot write: see R4.
- **U-Boot proper**: has no eMMC write code and no watchdog driver, so it can neither write the eMMC nor stop the watchdog. `wv_boot` reads `recovery`, enables the watchdog node in the loader's DTB and runs `bootm`, the sequence that passed kexec trial 5 [P].
- **Loader and slot**: the loader kernel takes over the running watchdog (`watchdog.open_timeout=180`) [P, trial 5], and the slot's `wallview-guard` feeds it [P]. The **confirmation** is `confirm_chain` in `wallview-health` (after `wallview-state mark-good` succeeds, and after `userspace-up` succeeds on a good slot): it clears OS_REG7 only when it reads `0x575654nn` and logs the old value (`boot chain confirmed: OS_REG7 was …, now 0`). Any other nonzero value, such as guard evidence `0x575647rr`, is only logged and survives until a reboot or power cycle. Under the vendor chain OS_REG7 is always 0 [P], so the change is harmless there.
- **BootROM**: with the header of copy 1 invalid it boots copy 2 **[A]**. Every protection above ends in this fallback, so S1 tests it first with vendor code only.

A power cycle clears OS_REG7 [P], and so does the RK809 restart path of `reboot` and panic (M1, 2026-12-06: `0x5756A5C3` read 0 after `reboot`, `CRU_GLB_RST_ST` bits 5:0 clear) [P]. The counter therefore counts only watchdog resets [P, N0.3]. A boot loop through PMIC restarts is caught only by the marker, which persists across all resets, so the marker stays armed (`TRIL`) until S5, its restore and one more confirmed open start have passed.

## 3. Preconditions (all required)

1. Jakub's explicit sentence in his own thread that the panel may be lost for good, after reading section 7.
2. A `risk-reviewer` (Fable) GO on this document and on the patches of the commit named in PR #135.
3. Images from two identical builds of that commit (`SHA256SUMS` equal for `idbloader.img`, `u-boot.itb`, `u-boot.bin`), the host test of the guard decision and the host test `tools/obc/test-obc-stage.sh` passed, and the ELF checks: no eMMC write or watchdog symbol in U-Boot proper, and the OS_REG7 and watchdog writes in the TPL.
4. M1 done (2026-12-06, OS_REG7 cleared by `reboot`), and trial 6 (the production U-Boot proper by `kexec`, [no USB](open-boot-chain-no-usb.md#sixth-trial-build-the-production-u-boot-proper)) PASS, and M3 (OS_REG7 across a CRU first global soft reset) measured.
5. The OS_REG7 confirmation (`confirm_chain` in `wallview-health`) installed in the running slot and in golden, through the normal OTA install by the coordinator.
6. The panel lock, a #7 `Start` with the way back, retaken and checked after every reboot (the lock lives in `/tmp`), and agent context below 100 k.

## 4. Backup (read-only, before anything)

On the panel, each copied to the Mac under `local/` (git-ignored), with `sha256sum` on both sides: `dd if=/dev/mmcblk0 bs=512 count=16384` (GPT, all five ID block copies, vendor storage) and the partitions `uboot`, `trust`, `misc`, `smatek`. Check that copies 1-5 are identical except for their position, that `mmcblk0p16` is `smatek` at 5850112, and that its last sector reads zero and it holds no FIT. Also run `obc-stage.sh state` and keep its output.

## 4a. No-write evidence to gather before S2

All read-only; each needs a panel slot under the lock.

- **BootROM**: try to read the PX30 BootROM from Linux (address from the TRM, a single read of a known size, read-only) to confirm the copy-2 fallback in code.
- **SARADC channel 2**: read its idle raw value from Linux. The BOOT-key download path of patch 0002 must not see a false press, which would be a brick until a power cycle, or permanent if it reads as stuck.
- **Variant to shrink R2**: the vendor DDR blob as TPL plus our SPL (watchdog and counter moved into the SPL). Presented next to the mainline TPL in section 7.

## 5. Staged first write

Each stage starts as little new code as possible, and its result is read from Linux. Between stages wait for `tries=0` and the slot `good` (`wallview-state status`). Every stage ends in a known chain: `vendor` (copy 1 or 2) or `open`. All writes go through `tools/obc/obc-stage.sh`, which runs on the panel. A dry run (the same command without `--write`) runs first and its output is kept; every `--write` needs `--lock 'OWNER'` with the panel lock owner text.

Chain detection: `obc-stage.sh state` before and after each start. Sector 64 zero means the next or last start was `vendor` (copy 2). For `open`: the marker went `TRIL`→`WTRY` across the start and RK809 `BUCK4_CMIN` (`0xc6`) has bits `0x60` set (mainline U-Boot proper probed the RK809; only a power cycle clears it). The misc log is not used, the slot overwrites it. Starts use `reboot` unless a stage says otherwise. The plug `switch.zasuvka` is the way out of a hang that keeps Linux away.

Rule: sector 64 is zeroed (`conv=fsync`, direct read-back) before any write to sectors 65 and up, in S2 and in the way back. S1 leaves sector 64 zero and S2 starts from that state without restoring copy 1; `s2` refuses unless sector 64 is zero.

| Stage | Command (`obc-stage.sh --write --lock …`) | Start | Pass | New code that runs |
|---|---|---|---|---|
| S1 fallback | `s1`: zero sector 64, read back | `reboot` | Linux back, chain `vendor`, sector 64 still zero: copy 2 booted. Sector 64 stays zero | none (vendor code, BootROM fallback) |
| S2 guard-first | `s2 IDB SHA ITB SHA`: `u-boot.itb` to `smatek`, marker `WTRY`, idbloader body 1-203 to 65-267, header to 64; each read back with `iflag=direct` after `drop_caches` | `reboot` | Linux back, chain `vendor`, sector 64 zero, marker zero, OS_REG7 `0x57564702`, `CRU_GLB_RST_ST` watchdog bit | TPL (DRAM init), SPL to the guard, SPL eMMC write |
| S3 open start | `arm IDB SHA`: checks the body on disk, marker `TRIL`, then the header | `reboot` | Linux back within 5 min, chain `open`, `recovery` booted, slot `good`, OS_REG7 0, marker `WTRY`; then `rearm` (a left `WTRY` makes the next start take the guard) | TF-A v2.15, U-Boot proper, loader and slot under the open chain |
| S4 soak | `rearm` after each confirmed start; the marker stays `TRIL` | 5 `reboot`s, 1 plug power cycle, 1 watchdog reset (SIGKILL `wallview-guard`) | chain `open` each time, OS_REG7 0 after each confirmation | the same, repeated |
| S5 tries guard | `tries4`: OS_REG7 `0x57565404` (volatile), marker still `TRIL` | watchdog reset (SIGKILL `wallview-guard`) | chain `vendor`, sector 64 zero, OS_REG7 `0x57564701` (the guard decides by count first). Then `arm IDB SHA` to restore, and one more confirmed open start; only then `disarm` | the SPL guard by count |

S2 runs before S3 on purpose: it is the only start that proves the guard path, the SPL eMMC write and the BootROM fallback after our TPL, without running TF-A, U-Boot or the kernel.

After S3, before any OTA install or `wallview-boot promote` under the open chain: run `memtester` from the slot (64 MB for 30 min) to catch marginal DRAM at 333 MHz under the mainline TPL. A failure means the way back.

Actions:
- S2 ends `open` (sector 64 intact, marker zero or `WTRY`, so the guard did not run): stop, run the way back, report.
- S2 boots `vendor` but sector 64 is intact: the BootROM rejected our copy 1 (bad header or TPL/SPL return to the BootROM). Stop, run the way back.
- Any stage with no SSH back within 10 min: power-cycle `switch.zasuvka` once (always back on) and wait 10 min. Still nothing: stop, the panel is presumed in R1, R2 or R4, tell Jakub.

Way back from any stage (`obc-stage.sh --write --lock … way-back BACKUP SHA`): marker zero, sector 64 zero, sectors 65-1087 from the backup, then sector 64 from the backup, each read back; then `reboot`. The marker goes first (a `WTRY` left by a guard cut off between its two writes would guard again). `smatek` can stay, nothing reads it.

## 6. Failure modes

| Failure | What happens | Survives | Recovery |
|---|---|---|---|
| power lost during any `dd` | sector 64 is zero before any later sector is written, so copy 1 is either zero (vendor copy 2 boots) or complete; the only windows are the single-sector header writes | everything else | from Linux after the next boot |
| S1: the BootROM does not fall back to copy 2 | no ID block, Maskrom waiting for USB | eMMC content | **none without opening** (R1) |
| TPL DRAM init fails | patch 0003 enters download mode; the TPL's watchdog resets; the loop repeats | eMMC content | **none without opening** (R2): the TPL has no eMMC driver, the guard is in the SPL |
| TPL or SPL hangs before the guard decision | watchdog reset, loop | eMMC content | **none without opening** (R2) |
| the TPL watchdog runs at an unknown clock | timeout longer than 21.5 s if `pclk` is below its Linux rate; the reset only comes later | — | none needed, if the timeout is shorter the budget below applies |
| SPL guard writes sector 64 and fails to reset | the watchdog resets anyway; copy 2 boots | — | automatic |
| SPL guard write fails | the SPL boots on; next failure repeats | — | see the next row |
| SPL eMMC init or write fails (`wv_emmc` returns NULL, `blk_dwrite` fails) | the guard cannot write, the SPL cannot load the FIT either, `board_spl_boot_failed`'s guard cannot write; the SPL hangs, watchdog loop with copy 1 intact | eMMC content | **none without opening** (R4) |
| SPL cannot load the FIT | guard reason 3, copy 2 | — | automatic, then restore from Linux |
| TF-A v2.15, U-Boot proper, the loader kernel hang | watchdog reset, counter +1; after 3 the SPL guard; the marker catches the first start even across power cycles | — | automatic (R3, needs R1) |
| slot kernel fails under TF-A v2.15 (kernel patch 0005 calls vendor SiP services TF-A v2.15 lacks) | a panic restart: the loader's `WALLVIEW-TRIES` take golden after 3. A hang: the watchdog resets count, and the SPL guard (fourth start) runs before the loader would take golden, so copy 2 and the vendor chain boot; golden is not tried under the open chain | — | automatic for watchdog resets; for panic restarts only while the marker is armed (M1) |
| panic or `reboot` loop through RK809 restarts after the marker is zeroed | the counter is cleared each time (M1) | — | **not covered** after the marker is zeroed; it stays armed until S4 has passed, and later loops are the loader's golden fallback, as under the vendor chain |
| `wv_load` or `bootm` fails every time (damaged `recovery`, a loader image `wv_layout` rejects) | `wv_boot` returns without `reset`; U-Boot waits at its prompt and the watchdog resets, counter +1, guard after 3 | — | automatic |
| U-Boot `panic` or a `bootm` error that resets | CRU first global soft reset (`0xfdb9` to `CRU_GLB_SRST_FST`) | — | automatic while the marker is armed; the counter only if OS_REG7 survives that reset (M3 in [no USB](open-boot-chain-no-usb.md#m3-os_reg7-across-a-cru-first-global-soft-reset)) |
| BOOT key pressed or stuck, or OS_REG0 left at BootROM download after a watchdog reset | patch 0002 enters download mode in the TPL's `save_boot_params`, before `tpl_board_init` arms the watchdog; the panel waits for USB | eMMC content | a plug power cycle (`switch.zasuvka`) clears OS_REG0; a key that reads as stuck needs opening |
| watchdog budget: SPL kick to the loader kernel's `dw_wdt` probe longer than the timeout | watchdog reset, counter +1, guard after 3 | — | automatic; trial 5 measured U-Boot proper start to the kernel jump at 4.0 s [P] |
| the guard zeroes copy 1 after a transient fault | the vendor chain runs, as today | — | rewrite sector 64 from Linux |

Rescue after opening (never planned): Maskrom over micro-USB and `rkdeveloptool` writing the backup sectors 0-16383.

Not recoverable without opening the panel: R1 (no BootROM fallback), R4 (the SPL cannot initialise or write the eMMC, so neither the guard nor the FIT load works) and R2 (anything that stops the chain before the SPL's guard decision, mainly the first run of the mainline TPL's DRAM init on this board, which no test without USB can prove first). These are the residual risks Jakub decides on. Two ways to shrink R2, neither built:
- the vendor DDR blob of copy 1 as TPL with our SPL (proven code, not open, and it brings the vendor 666 MHz init);
- a minimal guard in the TPL itself that writes sector 64 through the eMMC controller as the BootROM left it (no proof of that state).

## 7. Decision for Jakub

One sentence decides it: "I accept that the panel may be lost if the BootROM does not fall back to copy 2 the mainline TPL fails on this board, or the SPL cannot use the eMMC (R1, R2, R4); run S1-S5." S1 alone (vendor code only) can be decided separately: it proves R1 and changes nothing else.

R2 can be shrunk by the vendor-DDR-blob TPL variant (section 4a), presented here next to the mainline TPL; it is not built. Marginal DRAM at 333 MHz under the mainline TPL is checked by the `memtester` run after S3.

DRAM stays at 333 MHz in this chain. 666 MHz needs the open DRAM work of [DRAM at 666 MHz](dram-666-open.md) (option A) and its own test plan, after S4.

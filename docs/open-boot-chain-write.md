# Writing the open boot chain to the dev panel

Status 2026-12-06: prepared, nothing written. The chain has never run on any PX30 of this board, and there has been no desk unit since 2026-11-11 ([incident](incident-2026-11-11-recovery-boot.md)). The panel stays closed, so micro-USB, Maskrom and the UART are not available: opening it is a last-resort rescue that is never planned ([no USB](open-boot-chain-no-usb.md)). The earlier stage R (RAM boot over USB) is therefore dropped, and this document is the procedure without USB. Background: [mainline U-Boot](mainline-uboot.md), [DRAM at 666 MHz](dram-666-open.md).

The items of the 2026-12-06 Fable review (NO-GO on 383a044) are addressed in this document, pending re-review. Its TF-A finding (`px30_soc_reset_config` sets bits 6/7 and `rst_out`) does not apply: `grep -rn` finds no caller in TF-A v2.15. The findings of the review of 6ac484d (copy 2 checks in the tool, the way-back order, §4a as a precondition, the M3 decision rule) are addressed as well, pending re-review. So are those of the review of 3b61e98: a stop procedure and the `copy2` command for a bad copy 2, `arm` with the backup and copy 2 checks and `verify` before it in S5, `--write` to `/dev/mmcblk0` refusing the test hooks, and the exit status of a detached run in its log. And those of the review of cf72794: `copy2 --write` refuses unless the marker is zero, the test hooks are refused on the eMMC by any path (its name, 179:0, a symlink) and also without `--write`, `verify` before `copy2`, and the detached run as an SSH-safe command. And those of the review of af28b36: the BOOT key read in the TPL and SPL (a required change to patch 0002 and its evidence in section 4a, R5 widened), `tries4` with the backup and copy 2 checks and `verify` before it, R2 in Jakub's sentence, the copy 2 caveats, and U-Boot proper's download key check (not built).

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
- **Loader and slot**: the loader kernel takes over the running watchdog (`watchdog.open_timeout=180`) [P, trial 5], and the slot's `wallview-guard` feeds it [P]. The **confirmation** is `confirm_chain` in `wallview-health` (after `wallview-state mark-good` succeeds, and after `userspace-up` succeeds on a good slot): it clears OS_REG7 only when it reads `0x575654nn` and logs the old value (`boot chain confirmed: OS_REG7 was …, now 0`). Any other nonzero value, such as guard evidence `0x575647rr`, is only logged and survives until a reboot or power cycle. Under the vendor chain OS_REG7 is always 0 [P], so the change is harmless there. `confirm_chain` does not run while the slot waits for a manual `mark-good` (`manual_good=1`) or while `wallview-health` is off: the counter is then not cleared, and the next watchdog resets reach the guard sooner. That is the safe direction (vendor chain from copy 2), but S3-S5 need the health supervisor on and manual mode off.
- **BootROM**: with the header of copy 1 invalid it boots copy 2 **[A]**. Every protection above ends in this fallback, so S1 tests it first with vendor code only.

A power cycle clears OS_REG7 [P], and so does the RK809 restart path of `reboot` and panic (M1, 2026-12-06: `0x5756A5C3` read 0 after `reboot`, `CRU_GLB_RST_ST` bits 5:0 clear) [P]. The counter therefore counts only watchdog resets [P, N0.3]. A boot loop through PMIC restarts is caught only by the marker, which persists across all resets, so the marker stays armed (`TRIL`) until S5, its restore and one more confirmed open start have passed, and after that only as section 5a decides.

## 3. Preconditions (all required)

1. Jakub's explicit sentence in his own thread that the panel may be lost for good, after reading section 7.
2. A `risk-reviewer` (Fable) GO on this document and on the patches of the commit named in PR #135.
3. Images from two identical builds of that commit (`SHA256SUMS` equal for `idbloader.img`, `u-boot.itb`, `u-boot.bin`), the host test of the guard decision and the host test `tools/obc/test-obc-stage.sh` passed, and the ELF checks: no eMMC write or watchdog symbol in U-Boot proper, and the OS_REG7 and watchdog writes in the TPL.
4. M1 done (2026-12-06, OS_REG7 cleared by `reboot`), and trial 6 (the production U-Boot proper by `kexec`, [no USB](open-boot-chain-no-usb.md#sixth-trial-build-the-production-u-boot-proper)) PASS, and M3 (OS_REG7 across a CRU first global soft reset) measured, with the consequence of section 5a written into #135.
5. The OS_REG7 confirmation (`confirm_chain` in `wallview-health`) installed in the running slot and in golden, through the normal OTA install by the coordinator.
6. The panel lock, a #7 `Start` with the way back, retaken and checked after every reboot (the lock lives in `/tmp`), and agent context below 100 k.
7. The backup of section 4 and its checks passed, and the evidence of section 4a meets its pass criteria.

## 4. Backup (read-only, before anything)

On the panel, each copied to the Mac under `local/` (git-ignored), with `sha256sum` on both sides: `dd if=/dev/mmcblk0 bs=512 count=16384` (GPT, all five ID block copies, vendor storage) and the partitions `uboot`, `trust`, `misc`, `smatek`. Check that copies 1-5 are identical except for their position, that `mmcblk0p16` is `smatek` at 5850112, and that its last sector reads zero and it holds no FIT. Also run `obc-stage.sh state` and keep its output.

Pass, all required before S1:
- `state` reports `header (sector 64): other-valid` and `copy 2 header (sector 1088): valid`.
- On the Mac, `sudo sh tools/obc/test-obc-stage.sh IDB ITB BACKUP` passes in the VM against the local copy of the backup: it builds a sparse loop disk from it, so the vendor header0 goes through `header_valid` and the copy 2 check, and every command runs on the copy, never on the panel.
- On the panel, the dry run `obc-stage.sh way-back BACKUP SHA` (no `--write`) prints its four planned writes and no `STOP`. `s1`, `s2`, `arm`, `tries4` and `way-back` stop before any write unless the header of ID block copy 2 is valid and sectors 1088-2111 equal copy 1 of the backup (sectors 64-1087), and the backup's copies 1 and 2 are equal.

Local check 2026-12-06 against the copy of the dev panel's eMMC of 2026-11-25 under `backup/` (not committed): copies 1-5 identical, the vendor header0 valid (`init_offset` 4, `init_size` 20, `init_boot_size` 292), `smatek` all zero, `test-obc-stage.sh` with that copy 29 of 29 passed (af28b36 plus the review fixes), including the `way-back` dry run. The backup taken under section 4 replaces it.

## 4a. No-write evidence (required before S1)

Read-only except the last BOOT key item, which writes CRU and SARADC registers (no eMMC write); each needs a panel slot under the lock.

- **BootROM**: read the PX30 BootROM from Linux (address and size from the TRM, read-only, into a file copied to `local/`; a bus fault crashes Linux and restarts the vendor chain, nothing is written). Pass: the dump is read and its ID block search is found: reads at sector 64 plus multiples of 1024, a header check, and on a bad header the next copy. If the BootROM cannot be read, the result is recorded as not obtained; S1 then remains the only proof of the fallback, and Jakub's sentence (section 7) names R1 as unproven by code.
- **SARADC channel 2**: needs #147 (`ROCKCHIP_SARADC=y`) installed in the running slot. Read `in_voltage2_raw` 20 times over at least a minute, the key untouched, and once more after a `reboot`. Pass: every value is at least 800 (10-bit, the key-up level is near the 1.8 V reference), far above the press threshold of patch 0002 (`BOOT_KEY_PRESSED_MAX` 100, three samples). Any value at or below 100, or a read error, stops the procedure: patch 0002 would enter download mode in the TPL before the watchdog is armed (R5). This proves the key line, not the TPL's read of it: see the next item.
- **BOOT key read in the TPL and SPL** (required change to patch 0002 first). `brom_key.c` writes only SARADC registers and reads with the clock, gate, divider and reset the CRU holds at that point; it sets none of them. After a reset that is the reset value **[A]**, not the 1 MHz the Linux and U-Boot drivers set. The CRU registers involved (CRU base `0xff2b0000`): `CRU_CLKSEL_CON55` (`0xff2b01dc`, bits 10:0, `clk_saradc` divider from the 24 MHz oscillator), `CRU_CLKGATE_CON12` (`0xff2b0230`, bit 10, `clk_saradc`), `CRU_CLKGATE_CON15` (`0xff2b023c`, bit 3, `pclk_saradc`) and `CRU_SOFTRST_CON10` (`0xff2b0328`, bits 5 and 6, `SRST_SARADC_P` and `SRST_SARADC`). A gated clock or a held reset ends in the poll limit, which the patch already counts as not pressed. A clock that runs out of spec (divider 0 is 24 MHz) can convert to any value, 100 or below included, on every start: download mode before the watchdog, R5 without a stuck key.
  - Required change, with its own `risk-reviewer` review, a rebuild and the ELF checks before precondition 3: `boot_key_sample` first ungates both clocks, releases both resets and sets the divider to 23 (1 MHz), each with a hiword-mask write of its own bits only, then samples as now. A poll timeout or any read error stays "not pressed". The alternative for Jakub: drop the key read from the production build, since download mode needs USB and USB needs the panel opened, where Maskrom is available anyway.
  - Evidence, read-only: the reset values of the four CRU registers from the PX30 TRM (part 1, CRU chapter), recorded with the page; and `devmem` reads of them from Linux, recorded as the state after the vendor chain, not the reset state.
  - Evidence under the lock (writes the four CRU registers and the SARADC, no eMMC write): a script in `tools/obc`, written and reviewed together with the patch 0002 change and running the same register sequence as the changed `boot_key_sample`; it is not written yet, and this item does not run until it is. Nothing of it is typed by hand. The script unbinds the Linux SARADC driver and adc-keys, then for each run first forces the reset state: `CRU_CLKSEL_CON55` divider at its TRM reset value, `SRST_SARADC_P` and `SRST_SARADC` asserted, both gates at their TRM reset values, and reads the four CRU registers back. Run 1, 20 times with the key untouched: from that forced reset state, the CRU writes of the changed `boot_key_sample`, a read-back of all four CRU registers (divider 23, both clocks ungated, both resets released), then the SARADC writes, poll and data. Run 2, 20 times, information only: from the same forced reset state, without the CRU writes (the unchanged patch), the SARADC writes, poll and data. Pass: every forced reset state and every run 1 read-back as stated, every run 1 value at least 800, and no poll timeout in run 1. Way back: `reboot`, the only sure one (the clock core may skip the divider write for a rate it has cached, and a force-unbound adc-keys is not bound again); any later `in_voltage2_raw` evidence is taken only after that reboot.
- **Variant to shrink R2** (information, not a pass criterion): the vendor DDR blob as TPL plus our SPL (watchdog and counter moved into the SPL). Presented next to the mainline TPL in section 7.

## 5. Staged first write

Each stage starts as little new code as possible, and its result is read from Linux. Between stages wait for `tries=0` and the slot `good` (`wallview-state status`). Every stage ends in a known chain: `vendor` (copy 1 or 2) or `open`. All writes go through `tools/obc/obc-stage.sh`, which runs on the panel. A dry run (the same command without `--write`) runs first and its output is kept; every `--write` needs `--lock 'OWNER'` with the panel lock owner text. Every `--write` runs detached from the SSH session, so a dropped connection cannot cut a sequence between its writes, and its log ends with the exit status. From the Mac, with a quoted heredoc so that `$$` and `$?` expand on the panel, not on the Mac:

```sh
ssh root@PANEL sh -s <<'EOF'
rm -f /tmp/obc-STAGE.pid
setsid sh -c 'echo $$ > /tmp/obc-STAGE.pid; sh obc-stage.sh --write --lock "OWNER" …; echo "EXIT $?"' > /tmp/obc-STAGE.log 2>&1 < /dev/null &
EOF
```

The run has ended when `ssh root@PANEL 'test -s /tmp/obc-STAGE.pid && ! kill -0 "$(cat /tmp/obc-STAGE.pid)"'` succeeds; it passed only if the last line of the log is `EXIT 0` (a log without an `EXIT` line was cut off: read the state before anything else). Copy the log to the Mac before the start.

Chain detection: `obc-stage.sh state` before and after each start. Sector 64 zero means the next or last start was `vendor` (copy 2). For `open`: the marker went `TRIL`→`WTRY` across the start. RK809 `BUCK4_CMIN` (`0xc6`) bits `0x60` (set when mainline U-Boot proper probes the RK809) are cleared only by a power cycle, so they stay set from the first open start on and prove `open` only for a start that follows a power cycle (the S4 plug cycle); otherwise the marker decides. The misc log is not used, the slot overwrites it. Starts use `reboot` unless a stage says otherwise. The plug `switch.zasuvka` is the way out of a hang that keeps Linux away.

Rule: sector 64 is zeroed (`conv=fsync`, direct read-back) before any write to sectors 65 and up, in S2 and in the way back. S1 leaves sector 64 zero and S2 starts from that state without restoring copy 1; `s2` refuses unless sector 64 is zero. `s1`, `s2`, `arm`, `tries4` and `way-back` take the backup and refuse before any write unless ID block copy 2 on the disk is intact (section 4); for that refusal see "Copy 2 is bad" below.

| Stage | Command (`obc-stage.sh --write --lock …`) | Start | Pass | New code that runs |
|---|---|---|---|---|
| S1 fallback | `s1 BACKUP SHA`: zero sector 64, read back | `reboot` | Linux back, chain `vendor`, sector 64 still zero: copy 2 booted. Sector 64 stays zero | none (vendor code, BootROM fallback) |
| S2 guard-first | `s2 BACKUP SHA IDB SHA ITB SHA`: `u-boot.itb` to `smatek`, marker `WTRY`, idbloader body 1-203 to 65-267, header to 64; each read back with `iflag=direct` after `drop_caches` | `reboot` | Linux back, chain `vendor`, OS_REG7 `0x57564702`, `CRU_GLB_RST_ST` watchdog bit, and `verify BACKUP SHA IDB SHA ITB SHA` prints sector 64 `zero`, sectors 65-267 `idbloader`, the rest of sectors 0-16383 `backup`, `smatek: u-boot.itb` and the marker `zero` | TPL (BOOT key read, DRAM init), SPL (BOOT key read) to the guard, SPL eMMC write |
| S3 open start | `arm BACKUP SHA IDB SHA ITB SHA`: checks the backup and copy 2, the body and `u-boot.itb` on disk, marker `TRIL`, then the header | `reboot` | Linux back within 10 min, chain `open`, `recovery` booted, slot `good`, OS_REG7 0, marker `WTRY`; then `rearm` (a left `WTRY` makes the next start take the guard) | TF-A v2.15, U-Boot proper, loader and slot under the open chain |
| S4 soak | `rearm` after each confirmed start; the marker stays `TRIL` | 5 `reboot`s, 1 plug power cycle, 1 watchdog reset (SIGKILL `wallview-guard`) | chain `open` each time, OS_REG7 0 after each confirmation | the same, repeated |
| S5 tries guard | `verify BACKUP SHA IDB SHA ITB SHA` (read-only, sector 64 `idbloader`, the rest as after S3), then `tries4 BACKUP SHA`: checks the backup and copy 2, then OS_REG7 `0x57565404` (volatile), marker still `TRIL` | watchdog reset (SIGKILL `wallview-guard`) | chain `vendor`, sector 64 zero, OS_REG7 `0x57564701` (the guard decides by count first), and `verify BACKUP SHA IDB SHA ITB SHA` prints sector 64 `zero`, sectors 65-267 `idbloader`, the rest of sectors 0-16383 `backup`, `smatek: u-boot.itb` and the marker `zero`. Then `arm BACKUP SHA IDB SHA ITB SHA` to restore, and one more confirmed open start; then `disarm` only if section 5a allows it | the SPL guard by count |

S2 runs before S3 on purpose: it is the only start that proves the guard path, the SPL eMMC write and the BootROM fallback after our TPL, without running TF-A, U-Boot or the kernel.

After S3, before any OTA install or `wallview-boot promote` under the open chain: run `memtester` from the slot (64 MB for 30 min) to catch marginal DRAM at 333 MHz under the mainline TPL. A failure means the way back.

Actions:
- S2 ends `open` (sector 64 intact, marker zero or `WTRY`, so the guard did not run): stop, run the way back, report.
- S2 boots `vendor` but sector 64 is intact: the BootROM rejected our copy 1 (bad header or TPL/SPL return to the BootROM). Stop, run the way back.
- Any stage with no SSH back within 10 min: power-cycle `switch.zasuvka` once (always back on) and wait 10 min. Still nothing: stop, the panel is presumed in R1, R2 or R4, tell Jakub.

Way back from any stage (`obc-stage.sh --write --lock … way-back BACKUP SHA`, detached as above): sector 64 zero, marker zero, sectors 65-1087 from the backup, then sector 64 from the backup, each read back; then `reboot`. Sector 64 goes first: from that write on, the next start is the vendor chain from copy 2 (S1), whatever the marker holds, because only our SPL reads the marker. Zeroing the marker first would leave a window in which an armed open chain boots without the marker. A way back cut off at any point leaves either sector 64 zero (vendor from copy 2) or the restored copy 1, and runs again from there. `smatek` can stay, nothing reads it. The way back has run only on loop disks (`test-obc-stage.sh`), never on the panel.

Copy 2 is bad (any command stops with `ID block copy 2 on disk has no valid header` or `differs from copy 1 of the backup`): the fallback every protection ends in is gone, and the guard would zero copy 1 with nothing behind it. Nothing was written. Stop the stage and:
1. Do not reboot, do not power-cycle, do not kill `wallview-guard`.
2. `obc-stage.sh state`. If the marker is not `zero`, `obc-stage.sh --write --lock … disarm`, so the marker cannot make the next start take the guard (the try counter still can, after 3 watchdog resets, which is why there is no reboot). `copy2 --write` refuses while the marker is not `zero`: a guard run during the copy 2 write would leave a half-written copy 2 as the only ID block. With sector 64 `idbloader` the zero marker does not stop a guard run by count (a fourth start without confirmation) or by reason 3 (`board_spl_boot_failed` ignores the marker); only no start at all does, which is why step 1 forbids every reset. A power loss during the `copy2` write followed by a failed open start remains (section 6).
3. If `state` reports sector 64 `idbloader` or `other-valid`, copy 1 has its header (always written last). Before any write, `obc-stage.sh verify BACKUP SHA IDB SHA ITB SHA` (read-only) checks its body. Copy 1 is whole only if sector 64 and sectors 65-267 name the same image (both `backup` or both `idbloader`) and `sectors 0-63 and 268-1087` reads `backup`; `sectors 1088-16383` reads `DIFFERS` because of the bad copy 2. Anything else means copy 1 is damaged as well: do not run `copy2`, do not reboot, post `Note` in #7 and tell Jakub with the `state` and `verify` output. If copy 1 is whole: `obc-stage.sh copy2 BACKUP SHA` as a dry run, then with `--write`, detached as above. It writes sectors 1088-2111 from copy 1 of the backup, reads them back and runs the copy 2 check again. Copy 1 stays the boot copy throughout, so a cut write changes nothing that starts. Then `verify` again (`sectors 1088-16383` now `backup`), and continue with the way back or the stage.
4. If sector 64 is `zero` or `invalid`, `copy2` refuses: there is no good ID block left to boot. Leave the panel running, post `Note` in #7 and tell Jakub with the `state` and `verify` output; whether to rewrite copy 1 or copy 2 first is his decision.

In every case report it to Jakub: a copy 2 that changed after the backup was taken means something else writes the boot area.

## 5a. Decision rule for the M3 result

M3 ([no USB](open-boot-chain-no-usb.md#m3-os_reg7-across-a-cru-first-global-soft-reset)) runs before S2. It decides whether the try counter covers a U-Boot `panic` or a `bootm` error that resets (the CRU first global soft reset, failure table). After `disarm` the marker is zero, so the counter is then the only protection against such a loop, and a loop that never reaches Linux is R2-like: the plug clears OS_REG7 as well and does not help.

| M3 result | Meaning | What we do |
|---|---|---|
| OS_REG7 kept (`0x5756A5C3` read back after the reset) | the counter counts these resets; after 3 the SPL guard | the procedure as written: `disarm` after S5, its restore and one more confirmed open start |
| OS_REG7 cleared (0 after the reset) | such a loop keeps the counter at 1; only the marker catches it | no `disarm`: the marker stays `TRIL` and is rearmed after every confirmed open start, so the open chain runs only with an agent rearming it. Before unattended use, a U-Boot change that turns these resets into a hang the watchdog ends (`CONFIG_PANIC_HANG` and no `do_reset` on a `bootm` error), with its own review and a repeat of S3-S5; or the way back |
| inconclusive (no SSH within 6 min, the plug was needed, or another value) | unknown | treated as cleared; S2 may run, S3 only after Jakub has seen the result |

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
| SPL eMMC init or write fails (`wv_emmc` returns NULL, `blk_dwrite` fails) | the guard cannot write, the SPL cannot load the FIT either, `board_spl_boot_failed`'s guard cannot write and returns; with `CONFIG_ROCKCHIP_BROM_HELPER=y` (set in the production build) patch 0003 then calls `back_to_bootrom(BROM_BOOT_ENTER_DNL)`, so the SPL ends in BootROM download mode waiting for USB, not in `hang()`; whether the TPL's watchdog still resets it there is **[A]**, and if it does, the loop repeats with copy 1 intact | eMMC content | **none without opening** (R4) |
| SPL cannot load the FIT | guard reason 3, copy 2 | — | automatic, then restore from Linux |
| TF-A v2.15, U-Boot proper, the loader kernel hang | watchdog reset, counter +1; after 3 the SPL guard; the marker catches the first start even across power cycles | — | automatic (needs R1) |
| slot kernel fails under TF-A v2.15 (kernel patch 0005 calls vendor SiP services TF-A v2.15 lacks) | a panic restart: the loader's `WALLVIEW-TRIES` take golden after 3. A hang: the watchdog resets count, and the SPL guard (fourth start) runs before the loader would take golden, so copy 2 and the vendor chain boot; golden is not tried under the open chain | — | automatic for watchdog resets; for panic restarts only while the marker is armed (M1) |
| panic or `reboot` loop through RK809 restarts after the marker is zeroed | the counter is cleared each time (M1) | — | **not covered** after the marker is zeroed; it stays armed until S5, its restore and one more confirmed open start have passed (section 5a), and later loops that reach Linux are the loader's golden fallback, as under the vendor chain |
| `wv_load` or `bootm` fails every time (damaged `recovery`, a loader image `wv_layout` rejects) | `wv_boot` returns without `reset`; U-Boot waits at its prompt and the watchdog resets, counter +1, guard after 3 | — | automatic |
| U-Boot `panic` or a `bootm` error that resets | CRU first global soft reset (`0xfdb9` to `CRU_GLB_SRST_FST`) | — | automatic while the marker is armed; the counter only if OS_REG7 survives that reset (M3); after `disarm` **not covered** if it does not, see section 5a |
| BOOT key pressed or OS_REG0 left at BootROM download after a watchdog reset | patch 0002 enters download mode in the TPL's `save_boot_params`, before `tpl_board_init` arms the watchdog; the panel waits for USB | eMMC content | a plug power cycle (`switch.zasuvka`) clears OS_REG0. U-Boot proper's upstream download key check (`rockchip_dnl_key_pressed`, ADC channel 1, values 0-30, which sets OS_REG0 to download and resets) does not run: it is called only from `board_late_init`, `CONFIG_BOARD_LATE_INIT` is not set in the production build, and its `u-boot` ELF has no `setup_boot_mode` or `rockchip_dnl_key_pressed` symbol (v2026.10, checked 2026-12-06) |
| BOOT key that reads as pressed on every start: a stuck key, or the TPL's raw read misreading the key (patch 0002, before the watchdog), for example at the SARADC clock the reset leaves | the same download mode on every start, power cycles included; the same read in the SPL ends in download mode with the watchdog armed, whether it resets there is **[A]** | eMMC content | **none without opening** (R5); section 4a checks the idle value, the TPL-time read and the required change to patch 0002 first |
| ID block copy 2 bad, power lost during the `copy2` write, and then failing open starts | the guard (by count or reason 3) zeroes copy 1, the BootROM finds no whole ID block | eMMC content | **none without opening** (a triple fault; `copy2` refuses unless the marker is zero and no start is allowed during it, section 5) |
| watchdog budget: SPL kick to the loader kernel's `dw_wdt` probe longer than the timeout | watchdog reset, counter +1, guard after 3 | — | automatic; trial 5 measured U-Boot proper start to the kernel jump at 4.0 s [P] |
| the guard zeroes copy 1 after a transient fault | the vendor chain runs, as today | — | rewrite sector 64 from Linux |

Rescue after opening (never planned): Maskrom over micro-USB and `rkdeveloptool` writing the backup sectors 0-16383.

Not recoverable without opening the panel: R1 (no BootROM fallback), R4 (the SPL cannot initialise or write the eMMC, so neither the guard nor the FIT load works, and it ends in BootROM download mode), R5 (a BOOT key that reads as pressed, stuck or misread: patch 0002 enters download mode in the TPL before the watchdog is armed) and R2 (anything that stops the chain before the SPL's guard decision, mainly the first run of the mainline TPL's DRAM init on this board, which no test without USB can prove first). These are the residual risks Jakub decides on. Two ways to shrink R2, neither built:
- the vendor DDR blob of copy 1 as TPL with our SPL (proven code, not open, and it brings the vendor 666 MHz init);
- a minimal guard in the TPL itself that writes sector 64 through the eMMC controller as the BootROM left it (no proof of that state).

## 7. Decision for Jakub

One sentence decides it: "I accept that the panel may be lost if the BootROM does not fall back to copy 2, the mainline TPL or SPL stops on this board before the guard decision, the SPL cannot use the eMMC, or the BOOT key reads as pressed before the watchdog (R1, R2, R4, R5); run S1-S5." If the BootROM evidence of section 4a was not obtained, the sentence adds "R1 is not proven by code". S1 alone (vendor code only) can be decided separately: it proves R1 and changes nothing else.

R2 can be shrunk by the vendor-DDR-blob TPL variant (section 4a), presented here next to the mainline TPL; it is not built. Marginal DRAM at 333 MHz under the mainline TPL is checked by the `memtester` run after S3.

DRAM stays at 333 MHz in this chain. 666 MHz needs the open DRAM work of [DRAM at 666 MHz](dram-666-open.md) (option A) and its own test plan, after S4.

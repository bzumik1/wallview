# Rescue of the dev panel after a failed open boot chain write

This is the procedure for the case that [writing the open boot chain](open-boot-chain-write.md) leaves the dev panel unable to boot. It is never planned: the panel is opened only if a write has already failed, and only Jakub opens it. No step here runs before that. The vendor loader and the backups stay in git-ignored folders on the Mac; their paths and hashes are in `local/obc-rescue/README.md`, never in this repository.

Labels as in the write procedure: **[P]** proven on this panel or this Mac, **[S]** stated by source code, **[A]** assumed.

## What the rescue can and cannot do

The rescue works only when the panel is in BootROM download mode (Maskrom), because only then does `rkdeveloptool` reach the eMMC over micro-USB. The panel ends there in these cases:

| Case | How it gets there | Watchdog | Rescue mode |
|---|---|---|---|
| R1 after S1: the BootROM does not fall back to copy 2 | the BootROM itself, after S1 zeroed sector 64 | not running (S1 restarts by `reboot`, a power-on reset) [S] | `copy1` |
| R2: the mainline TPL's DRAM init fails (S2 or later) | patch 0002, `back_to_bootrom(BROM_BOOT_ENTER_DNL)` in the TPL **[A]** | armed on starts 1-3 after a power-up, not from start 4 (patch 0007) [S] | `zero64` |
| R4: the SPL cannot initialise the eMMC, or a FIT that does not load and the reason 3 guard write of sector 64 also fails | `board_spl_boot_failed`, then download mode in `spl.c` (patch 0002) **[A]** | always armed: the TPL arms it after every successful DRAM init [S] | `zero64` |
| Option (d): the guard by count cannot zero sector 64 | `wv_guard_failed` (patch 0008) **[A]** | always armed [S] | `zero64` |

Download mode entered by the TPL or the SPL is **[A]**. Both SPL paths turn the MMU and caches off first (`spl_board_prepare_for_boot()`), since the BootROM is mapped execute-never while the SPL's MMU is on [S]. Not restored, by either stage: `SCR_EL3`, the SError mask, `CPTR_EL3` and `CNTFRQ_EL0` as `start.S` set them, and in the SPL the PLLs and bus dividers of its clock driver (which may also change the watchdog window); `db` then runs the rkbin DDR init on DRAM already set up by the mainline TPL. None of this is shown to stop the BootROM's USB download, and none is shown not to, until a panel shows a Maskrom device from it. A FIT that does not load while the guard write works zeroes sector 64 and stops; the watchdog then restarts into vendor copy 2, so no rescue is needed.

It cannot help when the chain hangs or loops without reaching download mode: a TPL hang before the watchdog, an SPL hang before the guard decision, a guard or marker write that fails while reads work (except option (d) above), and RK809 restart loops after `disarm`. The BOOT key is not read at any stage of the open chain, so nothing forces download mode. These need work under a shield and are out of scope (section 6 of the write procedure).

`zero64` writes one zero sector at 64, the header of ID block copy 1. It is the guard's own action: the BootROM then boots vendor copy 2, which S1 has proven by then, and copy 1 is restored from Linux with `obc-stage.sh way-back`. It is short enough for one watchdog window. `copy1` writes the vendor copy 1 (sectors 64-1087) from the backup and needs a panel that stays in download mode. `head` writes sectors 0-16383 (GPT, all five ID block copies, vendor storage) and is only for a backup check that shows the GPT, copy 2 or vendor storage damaged; nothing in the procedure writes those.

## Kit

- `rkdeveloptool` 1.32, built from source on this Mac in 2026-11 ([phase 0](phase0-findings.md#tools)); it read the full eMMC of both panels in Loader mode [P]. It is not packaged in Homebrew.
- The MaskROM loader `px30_loader_v2.12.135.bin`, made from rkbin `PX30MINIALL.ini` with the official `boot_merger` (DDR init `px30_ddr_333MHz_v2.12`, `px30_usbplug_v1.42`). `idb-check.py loader` parses it, checks its CRC and matches every entry with the rkbin parts [P, 2026-12-07]. It is a vendor binary: it stays outside the repository. It has never been downloaded to a panel in Maskrom: both backups were read in Loader mode (BOOT + PC) **[A]**.
- The backup of section 4 of the write procedure, taken right before S1. Until then the dev panel's full image of 2026-11-25 is the fallback; its sha256 matched its recorded value on 2026-12-07 [P].
- `tools/obc/obc-rescue.sh` and `tools/obc/idb-check.py` from the pinned commit.
- A micro-USB data cable to the Mac. The board runs from micro-USB power [P, board notes].

`tools/obc/obc-rescue.sh [--run] zero64|copy1|head LOADER LOADER_SHA BACKUP BACKUP_SHA`, before touching any device: checks both sha256 values, that the loader parses with a good CRC, that the first 16384 sectors of the backup hold all five ID block copies and that copies 1 and 2 are equal; then prints the plan. Without `--run` it stops there and only runs `rkdeveloptool ld`. With `--run` it polls `rkdeveloptool ld` every 0.2 s for a `Maskrom` device (up to `OBC_WAIT`, default 900 s), then at once `db LOADER`, then `wl` of the planned sectors, retried every 0.5 s for up to 10 s while usbplug starts (`rkdeveloptool` labels a device `Maskrom` or `Loader` by bit 0 of `bcdUSB` only, so the label after `db` proves nothing), `rl` of the same sectors and a sha256 compare, and `rd` only after a matching read-back. Any failure stops with the elapsed time and nothing more is sent. A failure after a successful `wl` says so: with `zero64` the next start may already boot vendor copy 2, so the message says to wait 15 minutes for SSH before running again; with the other modes running again is harmless. It prints the time from the Maskrom device to the matching read-back.

`tools/obc/test-obc-rescue.sh` runs the script against a simulated `rkdeveloptool` and a synthetic backup (no vendor bytes): every mode writes exactly its sectors and nothing else, a wrong hash or a bad backup stops before any device command, a bad read-back stops without `rd`, a failed `db` stops before any write, a device still labelled `Maskrom` after `db` is written, `wl` is retried while usbplug starts and stops after 10 s without `rl` or `rd`, and a failed `rl` after `wl` gives the message of its mode. 17 of 17 on 2026-12-07; CI runs it.

Rehearsed on 2026-12-07 without a panel [P]: the dry run of all three modes with the real loader and the 2026-11-25 backup (hashes ok, five copies, copy 1 = copy 2, `ld` finds no device); not rehearsed: `db`, `wl` and `rl` against a panel in Maskrom, and how long they take.

## Procedure

Only after a failed write, with Jakub, under the panel lock (the lock text names the rescue). Each step says what to see; anything else stops the rescue and goes to Jakub and a `risk-reviewer`.

1. **Before opening.** Power-cycle once through `switch.zasuvka` (off 15 s, on again), wait 15 minutes for SSH. A start that reaches Linux needs no opening: then run `obc-stage.sh state` and the way back of the write procedure (section 5). Only if SSH does not come back does Jakub decide to open the panel.
2. **Dry run on the Mac.** `sh tools/obc/obc-rescue.sh MODE LOADER LOADER_SHA BACKUP BACKUP_SHA` with the paths and hashes from `local/obc-rescue/README.md`, MODE from the table above. See: `loader sha256 ok`, `backup sha256 ok`, `backup: five ID block copies, copy 1 = copy 2`, the plan, `dry run: no device touched`. The backup hash takes about a minute for the full image; it runs before the panel is connected.
3. **Open and connect.** Jakub switches `switch.zasuvka` off, takes the panel off the wall and opens it. Mains stays disconnected the whole time; the board runs from the micro-USB cable to the Mac. Plugging it in is a power-up: OS_REG7 is clear and the try counter starts at 1.
4. **Start the script before or right at plugging in**, so it catches the first Maskrom window: `sh tools/obc/obc-rescue.sh --run MODE …`. A panel that boots on instead (the counter now 1, so the SPL may take the marker path and reach Linux) is left to boot: then continue as in step 1.
5. **The watchdog window** (`zero64`): with the watchdog armed, download mode lasts one watchdog window, about 21.5 s at Linux's clock and longer if the TPL's `pclk` is lower **[A]**; then the chain restarts and comes back to download mode if the fault is persistent. The script needs `db` (DDR init and usbplug), one sector written and one read back inside it; the time is not measured on this panel **[A]**. If a window ends during the run, the script stops; if it stopped before `wl done`, run it again for the next window. If it stopped after `wl done` with `zero64`, sector 64 may already be zero and the next start may boot vendor copy 2: wait 15 minutes for SSH (step 1) before running it again. Sector 64 is a single sector, so an interrupted `wl` leaves either the old or the zero header, never a torn copy.
6. **`copy1` without a watchdog** (R1 after S1): the BootROM stays in Maskrom; one run writes 1024 sectors and reads them back.
7. **After `PASS`** the script sends `rd`. With `zero64` the BootROM boots copy 2, the vendor chain; with `copy1` it boots the restored copy 1. See: the panel comes back on SSH within 15 minutes (the micro-USB supply is enough to boot [P]).
8. **Verify from Linux, read-only first.** `obc-stage.sh state`: after `zero64` it reports sector 64 zero and copy 2 valid; after `copy1` sector 64 `other-valid`. Sectors 0-63 (GPT) and 1088-7167 (copies 2-5) read with `dd` must hash as the same sectors of the backup; vendor storage (from 7168) may have changed since the backup and is only compared for information.
9. **Way back.** After `zero64`, restore copy 1, the marker and `smatek` with the dry run and then the `--write` of `obc-stage.sh way-back BACKUP SHA` (write procedure, section 5), still under the lock, then `state` again: `header (sector 64): other-valid`.
10. Disconnect micro-USB, close the panel, mains on, back on the wall; `switch.zasuvka` on. #7 `Done` with what was written and the read-back hashes.

## Not covered

- A panel that never shows a `Maskrom` device within `OBC_WAIT`: a hang loop; work under a shield (Jakub).
- A `db` that fails in every window: the loader's DDR init or usbplug does not run on this panel in this state; stop.
- The reference panel: never part of this.

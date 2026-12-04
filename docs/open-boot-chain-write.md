# Writing the open boot chain to the dev panel

Status 2026-12-05: prepared, nothing written. The chain has never run on any PX30 of this board: there has been no desk unit since 2026-11-11 ([incident](incident-2026-11-11-recovery-boot.md)). Background: [mainline U-Boot](mainline-uboot.md#9-with-a-desk-unit-and-usb-the-full-chain), [DRAM at 666 MHz](dram-666-open.md).

## 1. What gets written

- `idbloader.img` (TPL at 333 MHz plus SPL, 102400 B) to ID block copy 1 at sector 64, header sector last.
- `u-boot.itb` (TF-A v2.15 BL31 plus U-Boot proper) to partition `smatek` (`mmcblk0p16`, start sector 5850112 = 0x594400 = `CONFIG_SYS_MMCSD_RAW_MODE_U_BOOT_SECTOR`).
- Never `u-boot-rockchip.bin`: it overwrites ID block copies 2-5 and vendor storage.
- Nothing else changes: `uboot`, `trust`, `misc`, golden and `recovery` stay. U-Boot proper then boots `recovery` (env `wv_boot`, patch 0001).
- DRAM runs at 333 MHz. The 666 MHz variant is not built (option A of the DRAM document, 3-5 days plus desk-unit validation). Kernel patch 0005 calls vendor BL31 SiP services that TF-A v2.15 lacks. Whether it fails cleanly is unverified; the RAM boot of stage R shows it.

## 2. Preconditions (all required)

1. Jakub's explicit acknowledgement in his own thread that the panel may be lost for good.
2. A `risk-reviewer` verdict on this document (link in PR #135).
3. Images from two identical builds (`SHA256SUMS` match) of the commit named in the PR.
4. The panel lock: `tools/panel-lock.sh root@PANEL acquire "<agent> · open boot chain write"`, a #7 `Start` with the way back, and the slot agreed with the Chromium thread (#60).
5. Agent context below 120 k.

## 3. Backup (read-only, before anything)

On the panel, each copied to the Mac under `local/` (git-ignored), with `sha256sum` on both sides:
- `dd if=/dev/mmcblk0 bs=512 count=16384` (GPT, all ID block copies, vendor storage);
- partitions `uboot`, `trust`, `misc`, `smatek`.

## 4. Stage R: RAM boot on this panel

Strongly recommended. It needs the micro-USB port, so the panel is off the wall and opened.

1. On the panel: `devmem 0xff010200 32 0xEF08A53C; reboot`. The vendor DDR blob returns to the BootROM in download mode (proven on panel 1).
2. On the Mac: `rkdeveloptool ld` shows Maskrom.
3. Load a RAM-boot loader built with rkbin `boot_merger` from `u-boot-rockchip-usb471.bin` and `-usb472.bin`. Exact ini and command: unverified; prepare and dry-run on the Mac first.
4. Success: Linux comes up from `recovery` through the open chain; `dmesg` shows the TF-A and U-Boot versions, Wi-Fi is up, the DRAM frequency is logged.

Way back: power cycle by the smart plug; the eMMC is unchanged. If stage R fails, stop: nothing is written.

## 5. Write

Only after stage R passed, or with Jakub's explicit decision to skip it. Under the lock, on the panel:
1. `dd` `u-boot.itb` to `/dev/mmcblk0p16`, `sync`, read back and compare `sha256`.
2. `idbloader.img` sectors 65..264 first: `dd ... bs=512 skip=1 seek=65 conv=fsync`.
3. Then sector 64: `dd ... bs=512 count=1 seek=64 conv=fsync`.
4. `echo 3 > /proc/sys/vm/drop_caches`, read back 200 sectors from 64 and compare.
5. Cold start by the smart plug: `switch.zasuvka` off 10 s, on.

Until the reboot the way back is `dd` of the backup. Success: the panel is back on Wi-Fi and SSH within 5 minutes, `recovery` booted, the health supervisor good.

## 6. Rescue tree

| Symptom | Cause | Action |
|---|---|---|
| nothing from the open chain, vendor chain boots | BootROM rejects copy 1 (bad header) and tries ID block copies 2-5, which are the vendor's | restore sector 64.. from the backup from Linux |
| TPL, SPL or U-Boot hangs after the escape point | bad image or board difference | open the panel, micro-USB to the Mac, hold BOOT while powering; the escape (`save_boot_params`, SARADC channel 2) returns to the BootROM; `rkdeveloptool ld` shows Maskrom; `rkdeveloptool db` the vendor loader (rkbin px30 loader built with `boot_merger`, or the panel's own from the backup); `rkdeveloptool wl 0 <backup of sectors 0-16383>`; `rkdeveloptool rd` |
| the escape does not work and the TPL hangs | SARADC behaviour at cold reset is unverified (clock and divider defaults) | no software path; the eMMC clock short is behind the shield, which cannot be removed (incident 2026-11-11); the panel is lost. This is the residual risk Jakub acknowledges |
| U-Boot proper runs, the kernel fails (e.g. patch 0005 SiP) | TF-A v2.15 lacks the vendor SiP services | `wv_boot` keyed autoboot: type `wv` on the UART if connected; otherwise BOOT key at power-up, MaskROM, restore as above |
| boot loop | the production defconfig has `CONFIG_WDT` and `CONFIG_WDT_DESIGNWARE` and `CONFIG_CMD_WDT`, but no autostart option, so U-Boot does not start the watchdog | no reset loop from U-Boot itself; a loop comes from a hang or reset in TPL, SPL or the kernel, handled by the rows above |

The escape runs only in the TPL and SPL (`CONFIG_XPL_BUILD`), reads the BOOT key with three samples of at most 100 of 1023, and counts a conversion that never finishes as released. USB power is not a condition: the OTG PHY reports VBUS on mains with nothing plugged in.

## 7. Way back after a successful write

From Linux, `dd` the backup of sectors 64.. (ID block copy 1) and `smatek` back, `sync`, cold start by the smart plug.

## 8. Open points before the write

- SARADC default state at cold reset (clock, divider): the escape is unproven on hardware.
- The RAM-boot loader: ini and `boot_merger` command.
- Kernel patch 0005 under TF-A v2.15 (SiP calls missing).
- 666 MHz is not prepared; the 333 MHz TPL has never run on this board.
- The TPL has never run on this board at all.

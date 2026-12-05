# Writing the open boot chain to the dev panel

Status 2026-12-05: prepared, nothing written. The chain has never run on any PX30 of this board: there has been no desk unit since 2026-11-11 ([incident](incident-2026-11-11-recovery-boot.md)). Background: [mainline U-Boot](mainline-uboot.md#9-with-a-desk-unit-and-usb-the-full-chain), [DRAM at 666 MHz](dram-666-open.md).

## 1. What gets written

- `idbloader.img` (TPL at 333 MHz plus SPL, 102400 B) to ID block copy 1 at sector 64, header sector last.
- `u-boot.itb` (TF-A v2.15 BL31 plus U-Boot proper) to partition `smatek` (`mmcblk0p16`, start sector 5850112 = 0x594400 = `CONFIG_SYS_MMCSD_RAW_MODE_U_BOOT_SECTOR`).
- Never `u-boot-rockchip.bin`: it overwrites ID block copies 2-5 and vendor storage.
- The guard marker `TRIL` to the last sector of `smatek` ([section 5](#5-the-guard)).
- Nothing else changes: `uboot`, `trust`, `misc`, golden and `recovery` stay. U-Boot proper then boots `recovery` (env `wv_boot`, patch 0001).
- DRAM runs at 333 MHz. The 666 MHz variant is not built (option A of the DRAM document, 3-5 days plus desk-unit validation). Kernel patch 0005 calls vendor BL31 SiP services that TF-A v2.15 lacks. Whether it fails cleanly is unverified; the RAM boot of stage R shows it.

## 2. Preconditions (all required)

1. Jakub's explicit acknowledgement in his own thread that the panel may be lost for good.
2. A `risk-reviewer` verdict on this document (link in PR #135).
3. Images from two identical builds (`SHA256SUMS` match except the two `boot_merger` loaders) of the commit named in the PR.
4. The panel lock: `tools/panel-lock.sh root@PANEL acquire "<agent> · open boot chain write"`, a #7 `Start` with the way back, and the slot agreed with the Chromium thread (#60). The lock lives in `/tmp` on the panel: retake and check it after every reboot.
5. Agent context below 120 k.

## 3. Backup (read-only, before anything)

On the panel, each copied to the Mac under `local/` (git-ignored), with `sha256sum` on both sides:
- `dd if=/dev/mmcblk0 bs=512 count=16384` (GPT, all ID block copies, vendor storage);
- partitions `uboot`, `trust`, `misc`, `smatek`.

## 4. Stage R: RAM boot on this panel

Strongly recommended. It needs the micro-USB port, so the panel is off the wall and opened. It writes nothing to the eMMC.

Build both variants with `RKBIN=<rkbin checkout>` (`tools/build-bootloader.sh`; the test variant with `UBOOT_FRAGMENT=bootloader/u-boot/fragments/spl-emmc-test.config`). Each out directory then holds `wallview-ramboot.bin` (`boot_merger` loader of `u-boot-rockchip-usb471.bin` and `-usb472.bin`) and `px30-rescue-loader.bin` (rkbin `PX30MINIALL.ini`), with the rkbin commit in `rkbin.commit`. `boot_merger` stores the packing time in the loader, so the two loaders differ between builds; only the images are compared between builds, and `tools/obc/idb-check.py loader` proves each loader holds exactly the built `usb471` and `usb472`. The test variant has no RAM boot in the SPL (`SPL_RAM_DEVICE` and the binman maskrom image off; its `usb471`/`usb472` are the plain TPL and SPL), so its SPL reads the FIT from eMMC sector 0x594400.

Run on the Mac: `tools/obc/stage-r.sh root@PANEL <out> <backup of sectors 0-16383> <test out>`. It is interactive and stops at the first mismatch. Before any state change it checks `SHA256SUMS`, both loaders, the backup (all five ID block copies), that `mmcblk0p16` is `smatek` at 5850112, that its last sector (the guard marker) is zero and that it holds no FIT, and prints `wallview-state status`. Under the lock it then reads the BOOT key live (SARADC channel 2, `in_voltage2_raw`, loading `rockchip_saradc` only if the channel is missing and the driver is not built in, and unloading only what it loaded): pressed at most 100, released at least 500. Every Maskrom entry needs the panel lock, which lives in `/tmp` on the panel and is gone after each reboot, so the script asks for it again each time.

Maskrom entry: `devmem 0xff010200 32 0xEF08A53C; sync; echo b > /proc/sysrq-trigger`. A plain `reboot` must not be used: it writes mode-normal into the same register through `syscon-reboot-mode` and the flag is lost.

| Test | Action | Pass |
|---|---|---|
| R1 (3x) | BOOT held, `rkdeveloptool db wallview-ramboot.bin` | the device leaves Maskrom, Maskrom again within 15 s (the escape); `db` may fail, since the TPL returns to the BootROM before 472 is sent, and its exit code is printed |
| R3 | BOOT not held, `db` the test variant's loader, `smatek` without a FIT | `db` succeeds, the device leaves Maskrom, Maskrom again within 30 s (patch 0003: SPL load failure enters download mode) |
| R2 | `db px30-rescue-loader.bin`, `rkdeveloptool rl 0 16384` | readback equal to the backup |
| R4 (2x) | BOOT not held, `db wallview-ramboot.bin` | Linux on SSH within 5 minutes, boot chain `open`, Wi-Fi up, then `tries=0` and the booted slot `good`; the marker still zero |

"Leaves Maskrom" means `rkdeveloptool ld` shows no Maskrom device in samples at least 1 s apart, or macOS reports a new USB session for the device; R3 and R4 also require `db` to succeed; without either the test fails, so R1 and R3 cannot pass when nothing ran. If the BootROM re-enters download mode without re-enumerating, R1 fails too and stage R stops. R1 and R4 together are the control: the same loader, only the key differs.

Boot chain check: the loader in `recovery` writes its own command line into its log (`misc` log slot 1, rewritten on every boot). The vendor U-Boot adds `androidboot.serialno` and `smatekroserialno`; ours passes the `recovery` header's command line unchanged (no `bootargs` in its env). The script reports `vendor`, `open` (equal to the header's command line, no vendor arguments) or `unknown`, without printing the command line; it requires `vendor` before the tests and after the cold start, and `open` after each R4.

R2 runs after R3 because the rescue loader leaves the panel in Loader mode, which only a cold start (micro-USB and mains unplugged) clears. Each R4 boot goes BootROM, open chain, `recovery` (the loader), slot, so it counts `WALLVIEW-TRIES`; from try 3 the loader takes golden. The script therefore waits for `tries=0` before the next boot. R4 also shows whether kernel patch 0005 works under TF-A v2.15.

Way back: cold start; the eMMC is unchanged. If stage R fails, stop: nothing is written.

## 5. The guard

U-Boot proper runs `wv_guard` first in `wv_boot` (patch 0001). The marker is the last sector of `smatek` (raw sector 0x59C3FF), its first word ASCII:
- `TRIL`: U-Boot writes `WTRY` and boots.
- `WTRY` (the previous open start never confirmed): U-Boot zeroes sector 64 (ID block copy 1 header) and then the marker, and resets. The BootROM then rejects copy 1 and boots the vendor chain from copy 2 at sector 1088. If the write of sector 64 fails, U-Boot writes nothing more, does not reset and boots on.
- anything else, or a failed read: nothing is written.

W writes `TRIL` before the first start. After the checks over SSH, the marker is zeroed (`dd if=/dev/zero of=/dev/mmcblk0p16 bs=512 seek=32767 count=1 conv=fsync`), which ends the guard. It covers kernel and userspace failures and U-Boot failing to load `recovery`, as long as something resets the panel (a power cycle is enough). It does not cover a hang in the TPL, SPL or TF-A: U-Boot never runs, and only the escape and USB help.

## 6. Write

Only after stage R passed, or with Jakub's explicit decision to skip it. Every step under the lock, retaken and checked after every reboot. Between two boots through the open chain, wait for `tries=0` and the booted slot `good` (`wallview-state status`), as in stage R. On the panel:
1. `dd` `u-boot.itb` to `/dev/mmcblk0p16`, `sync`, read back and compare `sha256`; the marker stays zero. Then RAM-boot the test variant's loader over USB with BOOT not held: Linux must come up with boot chain `open`, which proves the SPL reads the FIT from 0x594400 before the ID block is touched.
2. Guard test (required): write `WTRY` to the marker and RAM-boot `wallview-ramboot.bin`. U-Boot must zero sector 64 (vendor copy 1) and the marker and reset; the BootROM must boot vendor copy 2 to Linux (boot chain `vendor`). Then `dd` sector 64 from the backup and compare it with the backup.
3. Arm the guard: `printf TRIL | dd of=/dev/mmcblk0p16 bs=512 seek=32767 conv=sync,fsync`.
4. Zero sector 64: `dd if=/dev/zero of=/dev/mmcblk0 bs=512 count=1 seek=64 conv=fsync`. Copy 1 is now invalid and the vendor copy 2 boots.
5. `idbloader.img` sectors 65-263: `dd ... bs=512 skip=1 seek=65 conv=fsync`.
6. Sector 64: `dd ... bs=512 count=1 seek=64 conv=fsync`.
7. `echo 3 > /proc/sys/vm/drop_caches`, read back 200 sectors from 64 and the marker, and compare.
8. First start on the desk, with micro-USB attached and BOOT ready, not by the smart plug.

Until that start the way back is `dd` of the backup. Success: the panel is back on Wi-Fi and SSH within 5 minutes, boot chain `open`, `recovery` booted, the health supervisor good; then zero the marker.

## 7. Rescue tree

| Symptom | Cause | Action |
|---|---|---|
| nothing from the open chain, vendor chain boots | BootROM rejects copy 1 (bad header), or the guard zeroed it | check the marker first: zero it, or write `TRIL` to arm the guard again (a left-over `WTRY` would zero copy 1 again at once); then restore sector 64 from `idbloader.img`, or the backup, from Linux |
| panel in Maskrom by itself | the TPL failed DRAM init, or the SPL failed early init, DRAM init or loading the FIT (patch 0003) | `rkdeveloptool db px30-rescue-loader.bin`; `rkdeveloptool wl 0 <backup of sectors 0-16383>`; cold start |
| TPL, SPL or TF-A hangs after the escape point | bad image or board difference | micro-USB to the Mac, hold BOOT while powering; the escape (`save_boot_params`, SARADC channel 2) returns to the BootROM; `rkdeveloptool ld` shows Maskrom; restore as above |
| the escape does not work and the TPL hangs | SARADC behaviour at cold reset is unverified (clock and divider defaults) | no software path; the eMMC clock short is behind the shield, which cannot be removed (incident 2026-11-11); the panel is lost. This is the residual risk Jakub acknowledges |
| U-Boot proper runs, the kernel or userspace fails (e.g. patch 0005 SiP) | TF-A v2.15 lacks the vendor SiP services | power cycle: the guard (marker `WTRY`) falls back to vendor copy 2; else type `wv` on the UART if connected; else BOOT key at power-up, Maskrom, restore as above |
| boot loop | the watchdog is not started by U-Boot (`CONFIG_WATCHDOG_AUTOSTART` off; the loader kernel in `recovery` would not feed it); a loop comes from a reset in TPL, SPL or the kernel | handled by the rows above |

The escape runs only in the TPL and SPL (`CONFIG_XPL_BUILD`), reads the BOOT key with three samples of at most 100 of 1023, and counts a conversion that never finishes as released. USB power is not a condition: the OTG PHY reports VBUS on mains with nothing plugged in.

## 8. Way back after a successful write

From Linux, `dd` the backup of sectors 64.. (ID block copy 1) and `smatek` back, `sync`, cold start.

## 9. Open points before the write

- SARADC default state at cold reset (clock, divider): the escape is unproven on hardware until R1.
- Whether the BootROM enters download mode cleanly when TPL or SPL code returns `BROM_BOOT_ENTER_DNL` during a USB download (R1, R3).
- Kernel patch 0005 under TF-A v2.15 (SiP calls missing; R4).
- 666 MHz is not prepared; the 333 MHz TPL has never run on this board.

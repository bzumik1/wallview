# NSPanel Pro 120 – board notes and port status

The NSPanel Pro 120 (`NSPanel120PW`, 750×1334 portrait) uses the same PX30 (RK3326) platform as the 86: RK809 PMIC, RTL8723DS Wi-Fi and Bluetooth, EFR32MG21 radio, 2 GiB DRAM. This page records what was read from one stock unit, what the port changes against the 86, and what has run on that unit. Since 2026-12-13 the 120 image boots on it from `recovery` through the golden slot and shows its console on the display ([display bring-up](#display-bring-up)); the rest of the hardware is still to test.

Markers: **[P]** tested on the unit with the WallView image; **[R]** read from the stock Android system of the unit (ADB as the `shell` user, read-only: `getprop`, the live device tree under `/sys/firmware/devicetree`, `/proc/bus/input/devices`, `getevent -p`, sysfs); **[S]** read offline from the unit's full eMMC backup; **[B]** built and checked offline; **[A]** assumption, to be confirmed on the panel.

## Unit

| Item | Value |
|---|---|
| Firmware | Sonoff 4.0.12, Android 8.1, `ro.board.platform=rk3326` [R] |
| ADB | network ADB open on port 5555 as `shell`, `ro.debuggable=1`; `adb root` restarts `adbd` as root (the full backup was read that way) [R] |
| eMMC | 7 818 182 656 bytes; Android names it `mmcblk1` (partitions under `/dev/block/by-name/`); mainline names it `mmcblk0` through the `mmc0 = &emmc` alias [R] |
| Partition table | GPT, same names and offsets as the [86](phase0-findings.md#partition-table-gpt) up to `stback`; `userdata` is 7 288 768 sectors (86: 7 288 799) [S] |
| U-Boot | `U-Boot 2017.09 (Sep 08 2025 - 17:01:07 +0800)`, Rockchip `LOADER` image (load address `0x200000`), so a third build next to the two seen on 86 units [S] |
| `misc`, `backup` | all zeros: no BCB command, no backup image [S] |
| Loader mode | rockusb reads nothing beyond about 32 to 36 MiB of the eMMC on this unit, so `recovery` (LBA 204800, 100 MiB) can be neither read nor written over USB; `uboot`, `trust`, `misc` and `resource` are below that limit [R] |
| Vendor device tree model | "Rockchip PX30 evb ddr3 board", `rockchip,px30-evb-ddr3-v10` (as on the 86) [R] |
| Memory | `0x00200000`+`0x08200000` and `0x0a200000`+`0x75e00000`, identical to the 86 [R] |
| Wi-Fi | SDIO `0x024c:0xd723`, RTL8723DS, Realtek vendor driver in the log [R]. The vendor `wireless-wlan` node says `wifi_chip_type = "AIC8800"`, which does not match the chip fitted; the 120 board may also be built with an AIC8800 module [A] |
| Display | MIPI DSI, 4 lanes, 750×1334, Jadard JD9365 command set [R] |
| Touch | Chipsemi CHSC5xxx at I2C1 `0x2e`, vendor driver `semi_touch`, 5 contacts, X 0–750, Y 0–1334, axes not swapped [R] |
| Light/proximity | Sensortek STK3A5x at I2C2 `0x46` (the 86: `0x47`), polled by the vendor HAL, no interrupt line in the device tree [R] |
| Temperature/humidity | AHT20 at `0x38` on a bit-banged I2C bus (`i2c-gpio`, SDA GPIO1_D7, SCL GPIO1_D6, 2 µs delay) in the vendor tree; on this unit nothing answers there under Android or Linux ([details](#temperature-and-humidity-sensor)) [R, P] |
| Radio | EFR32MG21 on UART5 (TX GPIO3_A2, RX GPIO3_A1, CTS GPIO3_A3, RTS GPIO3_A5, function 4), as on the 86; ITEAD's `zgateway` runs as root [R] |

## Vendor device tree: 120 against 86

Compared node by node with phandles resolved, against `reference/vendor/px30-evb-ddr3-v10-nspanel-pro-86-vendor.dts`.

| Block | 120 | Against the 86 |
|---|---|---|
| Panel reset | GPIO3_A0, active low | same |
| Panel id | two init sequences (`panel-init-sequence`, `panel-init-sequence-new`) and `id-gpios` GPIO3_B3. The vendor U-Boot requests the id GPIO but does not use it to choose: after reset it reads one byte of DCS register `0xDA` (Read ID1), sends `panel-init-sequence` if it is `0x93` and `panel-init-sequence-new` otherwise, and passes the value as `mipi_id=0x%x` [S, disassembled]. This unit reads `0x93` (`mipi_id=0x93`, `/sys/class/panel_id` `value=93`), so it runs the first sequence [R] | new |
| Panel supply | `vcc3v3_lcd` = RK809 `SWITCH_REG1` | **different**: the 86 has it on `SWITCH_REG2`; `vcc5v0_host` swaps with it |
| Panel timing | 67 MHz, HFP 20, HSYNC 20, HBP 40, VFP 12, VSYNC 2, VBP 8, sync active low, `dsi,flags` video + burst + LPM (no non-continuous clock), RGB888 | different panel |
| Panel delays | prepare, reset, init, enable, disable, unprepare 120 ms | 86: 20–40 ms |
| Backlight | `pwm1`, 25 µs period | same |
| Touch | CHSC5xxx `0x2e`, IRQ GPIO0_B5, reset GPIO0_B4 | same pins as the 86's CST226SE |
| `smatek,tp` at I2C1 `0x3c` | bound to the vendor driver `smatek_dridev` | also in the 86 vendor tree (there on I2C2); a vendor platform node, not a chip specific to the 120 [R]. Whether anything answers at `0x3c` is not known (no I2C scan without root) |
| STK3A5x | I2C2 `0x46`, polled | 86: `0x47`, IRQ GPIO3_C0 |
| AHT20 | `i2c-gpio` GPIO1_D7/D6 | new; GPIO1_D6/D7 are UART4 CTS/RTS in mainline `px30.dtsi` |
| UART4 | disabled | 86 vendor and WallView: enabled |
| UART5 (radio) | enabled, xfer + CTS + RTS | same |
| Radio GPIO | Android exports gpio100 = **GPIO3_A4**, output, low: the radio's power switch, active low ([Zigbee radio](#zigbee-radio)) [S, P] | 86: the vendor host drives gpio58 (GPIO1_D2) |
| Bluetooth | UART1, reset GPIO0_C1, wake GPIO0_A1, host wake GPIO0_B2 | same |
| Wi-Fi power | `mmc-pwrseq-simple` reset GPIO0_A2; extra `wifi_en-gpios` GPIO3_B2 that the simple power sequence ignores; the `wifi_enable_h` pinctrl group points at GPIO3_B2 | the 86 group points at GPIO0_A2 |
| SDIO | no `sd-uhs-sdr104`, no `cap-sdio-irq`, `max-frequency` 50 MHz | 86: SDR104, 150 MHz |
| io-domains | `vccio1`, `vccio2`, `vccio3`, `vccio5` from `vcc_3v0`; `vccio4` from `vcc3v0_pmu` | **different**: the 86 has `vccio1` on `vcc1v8_soc` and `vccio2` on `vccio_sd` |
| RK809 | `vdd_logic`/`vdd_arm` min 0.85 V; `LDO_REG9` 1.5 V | 86 vendor: 1.1 V/0.95 V; `LDO_REG9` 3.0 V |
| ADC keys | SARADC channel 2, "volume up" press below 17 mV, key-up 1.8 V | same |
| GPIO keys | enabled: GPIO3_B0, A6, A7 as F2, F3, F4 | 86: disabled, other pins |
| Relays | `st-relay-timer` with relay1–4 on GPIO3_C2–C5 and `/sys/class/st_relay` | new; whether this hardware is fitted is not known |
| U-Boot prerequisites | `saradc@ff288000` (`rockchip,rk3399-saradc`), `usb2-phy@100` with `rockchip,rk3328-usb2phy`, `snps,dwc2` with `dr_mode = "otg"` | same, see [phase 0](phase0-findings.md#vendor-u-boot-behaviour) |

## What the port changes

| Item | State |
|---|---|
| `kernel/dts/px30-itead-nspanel-pro-120.dts` | [B] derived from the 86 tree: compatible `itead,nspanel-pro-120`, model kept as `Sonoff NSPanel Pro` (the loader, the slots, the guard and `tools/test-loader-abi.sh` tell the vendor tree from ours by that exact string), panel node without `id-gpios`, `vcc3v3_lcd`/`vcc5v0_host` swapped, `LDO_REG9` 1.5 V, io-domains as above, I2C1 at 400 kHz with the CHSC5xxx node (IRQ GPIO0_B5 falling edge, reset GPIO0_B4 active low as on the 86, 750×1334), STK at `0x46` without IRQ, AHT20 on `i2c-gpio`, UART4 off, SDIO limited to 50 MHz without SDR104, `wifi_enable_h` on GPIO3_B2. `dtc` with `W=1`: no warnings. |
| `kernel/patches/0012-dt-bindings-…`, `0013-drm-panel-jadard-jd9365da-h3-…` | [P] New panel description `itead,nspanel-pro-120-panel` in the mainline driver `panel-jadard-jd9365da-h3` (`DRM_PANEL_JADARD_JD9365DA_H3`), plus its binding. Both vendor init sequences, converted by script from the vendor tree, unchanged (DCS short writes and one 3-byte long write), written in the driver's style (`jd9365da_switch_page`, `jadard_enable_standard_cmds`); `panel-init-sequence` is sent, `panel-init-sequence-new` stays in the driver unused. No DCS read: it times out with this host ([display bring-up](#display-bring-up)). DSI flags VIDEO, BURST and LPM as the vendor's `dsi,flags = 0x803` (the driver's other panels keep VIDEO, BURST, NO_EOT). New per-panel flag `reset_while_dsi_off`: the reset pulse (120 ms low, 120 ms wait, as the vendor's delays) runs at probe and in `unprepare` instead of in `prepare`, so the DSI PHY always starts after the panel leaves reset. 120 ms after power on before the sequence, 120 ms after sleep in. `checkpatch.pl`: two warnings on the driver's own `msleep(5)`/`msleep(10)`, only re-indented. |
| `kernel/patches/0014-input-touchscreen-add-chipsemi-chsc5xxx.patch` | [B] Skeleton driver `chipsemi,chsc5xxx`, see [touch controller](#touch-controller). |
| `kernel/config/wallview.config` | [B] `DRM_PANEL_JADARD_JD9365DA_H3`, `I2C_GPIO`, `SENSORS_AHT10`, `TOUCHSCREEN_CHIPSEMI_CHSC5XXX`. One kernel `Image` serves both boards; only the DTB differs. |
| `tools/build-recovery.sh` | [B] Builds the 86's and the 120's trees every time and puts both in the image ([one boot image](#one-boot-image-for-the-86-and-the-120)); `WALLVIEW_BOARD=nspanel-pro-86` (default) or `nspanel-pro-120` picks only the vendor tree of the loader's `RSCE` resource, `VENDOR_DTS` overrides it. |
| `tools/adb-recovery.sh` | Writes `recovery`, the golden slot in `backup` and the BCB in `misc` through `adb root` and `dd`, each read back, see [writing `recovery`](#writing-recovery-phase-f). `check`, `write` and `restore` used on the unit; `bcb`, `boot`, `clear`, `golden` and `golden-clear` tested against a simulated device only. |
| `tools/build-recovery.sh` | `px30_dram_rate.boot_mhz=666` for both boards; the 120 ignores it, see [DRAM rate](#dram-rate). |
| `kernel/patches/0015-…`, `0016-…` | [P] DSI PHY and host changes for the PX30S, selected by `rockchip,px30s-dsi-dphy` and `rockchip,px30s-mipi-dsi`, see [display bring-up](#display-bring-up). |
| `kernel/dts/px30-itead-nspanel-pro-120.dts`, `&dsi_dphy` | [P] `compatible = "rockchip,px30s-dsi-dphy", "rockchip,px30-dsi-dphy"`. |
| `tools/mkbootimg.py`, `tools/build-recovery.sh` | [P] Optional `UBOOT_LOGO=<file>`: adds a `logo.bmp` entry after the DTB in the `RSCE` resource, so the vendor U-Boot shows it and initialises the panel. Default: none (no vendor bitmap in the repository); the image does not need it. |

The physical size of the display (`width_mm`, `height_mm`) is left unset: the vendor tree carries the 86's values (72×70 mm). Measure it when the panel is opened.

## Building the test image

```
WALLVIEW_BOARD=nspanel-pro-120 OUT=out-120 tools/build-recovery.sh
```

The image is the shared one; `WALLVIEW_BOARD=nspanel-pro-120` only gives it the 120's vendor tree, so it can also serve as the 120's loader in `recovery`.

`VENDOR_DTS` defaults to `reference/vendor/px30-evb-ddr3-v10-nspanel-pro-120-vendor.dts`. It must be the `rk-kernel.dtb` from this unit's own `boot` or `recovery` partition, decompiled, as the 86 reference was: the vendor U-Boot runs on it. The full backup has three copies [S]:

| Copy | Content |
|---|---|
| `boot`, `recovery` (`RSCE` entry `rk-kernel.dtb` at block 13, 103 705 bytes) | identical to each other and to the live tree (apart from what U-Boot adds at boot); this is the copy U-Boot loads the kernel FDT from |
| `resource` partition (`rk-kernel.dtb` at block 13, 102 960 bytes) | an older tree: `panel-init-sequence` identical, `panel-init-sequence-new` a different panel's sequence (Novatek `F0 55 AA 52 08` page commands), `rockchip,use-v2-tuning` on the eMMC |

None of them holds a serial number or anything else specific to the unit; `/chosen` has the vendor's static `bootargs` only. It is in `reference/vendor/` next to the 86's; the backup stays in `local/`. Decompiling the `recovery` copy and compiling it again gives the same bytes, and the `RSCE` of the built image carries exactly those bytes.

To iterate with `kexec`, pass `DTB=out-120/px30-itead-nspanel-pro-120.dtb` to `tools/kexec-panel.sh`.

The image has Wi-Fi and SSH only if `local/wifi/ssid`, `local/wifi/psk` and `local/ssh/authorized_keys` exist at build time ([bring-up guide](bring-up-guide.md#step-2-build-the-test-image)). Without them the panel can only show the console.

## Touch controller

The vendor kernel has the Chipsemi reference driver (`semi_touch_*`, `chsc_*` symbols in `/proc/kallsyms`): register access through a 32-bit memory address space (`semi_touch_memory_read`, `semi_touch_core_read`), firmware burning (`semi_touch_burn_*`, `semi_touch_run_ram_code`) and an update check at boot (`semi_touch_bootup_update_check`). Mainline 6.18 has no Chipsemi driver.

`0014` is in the 120 image and works on the unit [P]. Its protocol follows two public sources, not the vendor driver: the [CHSC5448 driver by murdoa](https://github.com/murdoa/touchscreen-chipsemi-chsc5448) and the CHSC5816 entry of the [Tasmota uTouch page](https://tasmota.github.io/docs/Universal-Display-Driver/), which agree on the layout:

- 32-bit register addresses sent big-endian; one read per IRQ from `0x2000002c`, no acknowledgement write;
- byte 0: `0xfc`, `0xfd`, `0xfe` are proximity, heartbeat and gesture packets (skipped); low nibble of byte 1: number of contacts;
- 5-byte records from byte 2: X low, Y low, touch major, X high in the **low** nibble and Y high in the high nibble, then contact id in the low nibble (`0xf` = unused) and event in the high nibble (`0` or `8` = touching, `4` = lift);
- after reset (30 ms pulse), a 12-byte boot header at `0x20000014`: firmware version (LE16), signature `0x43534843` at offset 4, id at offset 8. The driver logs it at probe, which identifies the protocol on the first boot without writing to the controller.

Tested on the unit on 2026-12-13 [P]: the boot header reads firmware `8065` and not the signature `0x43534843` (the driver logs `signature unknown` and goes on); the reset polarity is right (the controller answers and raises its IRQ). Touches, recorded from `/dev/input/event0`: top left gave (93, 72) and (23, 81), bottom right (682, 1280) and (703, 1253), a slow swipe down the middle Y rising smoothly from 61 to 752 with a report every 10 ms or so, and two fingers two slots with their own tracking ids at once. So the layout above holds on this controller, axes are neither swapped nor inverted, and the ranges match 750×1334; the edges (Y up to 1334) were not reached on purpose. The 120's exact model is still not known. The driver dumps every report with `dev_dbg` (`echo 'file chipsemi-chsc5xxx.c +p' > /sys/kernel/debug/dynamic_debug/control`). It writes nothing to the controller except the 4 address bytes of each read; no boot-status clear, no firmware code. The reset is active low as on the 86; if that is wrong, the controller stays in reset and the boot header read fails. No binding yet: an upstream submission needs the `chipsemi` vendor prefix and a schema, with a maintainer name.

`/proc/semi_touch_debug` (mode 0777) was not read: a read can start I2C transfers to the controller.

`wallview-touch` takes any direct multitouch screen since 2026-12-15, so on the 120 it grabs the CHSC5xxx and the browser reads the 120 Hz "WallView touchscreen" as on the 86. Tested on the unit on 2026-12-15 [P], run from `/tmp`: the browser opened the uinput device by hot plug, and taps on light and blind tiles, the "⋯" button and swipes between pages all worked.

## Writing `recovery` (phase F)

On the 86, `recovery` is written in Loader mode with `rkdeveloptool`. On the 120 that does not work: rockusb serves nothing beyond about 32 to 36 MiB of the eMMC, and `recovery` starts at 100 MiB. The 120 path uses Android instead: `adb root`, then `dd` with an explicit block size in bytes (4096) and a separate `sync`; the `dd` of this Android (toolbox, not toybox) rejects every `conv=` option. `tools/adb-recovery.sh` does it, verifies every write by reading it back, and refuses to write over anything it does not recognise. Without `--yes` it only prints what it would do.

Other 120 work cross-checked on 2026-12-12: [nspanel-linux](https://github.com/bolkonskiy/nspanel-linux/blob/main/docs/HARDWARE-120P.md) saw the same Loader limit (repeated `0xCC` bytes past 32 MiB in its first backup), uses the `GND`–`RST`, `GND`–`UBOOT` pad sequence for Loader mode, and lists an AIC8800 Wi-Fi module on its unit where ours has an RTL8723DS, so 120 boards differ. [panel-assistant](https://panel-assistant.io/hardware/panels/sonoff/) confirms the userdebug build (`adb root` without a password) and reports restart loops with firmware 4.5.1 and 4.5.2; this unit stays on 4.0.12 and is never updated.

### How U-Boot is made to start `recovery`

- **`adb reboot recovery` does not work** (tried 2026-12-12): the kernel log of that boot (`pstore`) ends with `Restarting system with command 'recovery'`, yet U-Boot started Android with `androidboot.mode=normal`. Most likely the vendor kernel restarts through the RK809, which cuts power and loses the reboot-mode register (inferred; the same behaviour is why WallView carries `0011`). Android then ran `flash_recovery` and rewrote the stock recovery over the first 32 389 120 bytes of the partition; the rest still held our image.
- **The BCB in `misc` works on this U-Boot** [S, disassembled]: it reads the bootloader message at 16 KiB when the Android version is 9 or older (0 otherwise; Rockchip's U-Boot takes this offset from `android_bcb_msg_sector_offset()`, as in [this fork's `boot_mode.c`](https://github.com/TinkerBoard2-Android/u-boot/blob/android10-rk3399/arch/arm/mach-rockchip/boot_mode.c)) and boots `recovery` on `boot-recovery`, as on the 86. `tools/adb-recovery.sh bcb` writes `boot-recovery` at 0 and at 16 KiB, the layout WallView's `wallview-boot linux` uses. The command stays until cleared: **every power-up starts `recovery`** until `misc` is zeroed.
- U-Boot keeps the vendor DTB in that case, because our image carries the stock `rk-kernel.dtb` byte for byte (same `RSCE` block 13, same SHA-256): the `UBOOT` pad and Loader mode keep working, unlike in the [86 incident](incident-2026-11-11-recovery-boot.md).

### What the image does on a 120 without slots

1. U-Boot boots our kernel with the vendor DTB (loader stage). The vendor DTB describes the eMMC exactly as the 86's does; its watchdog is disabled, so a hang stays a hang (no reboot loop).
2. The loader counts a try in `misc` (sector 2046), writes a log at 1 MiB of `misc`, and looks for slots: `primary` = `cache`, `golden` = `backup`. On the stock 120 neither holds an Android boot image (`cache` is Android's ext4, `backup` is zeros).
3. Without a slot it zeros the first 32 KiB of `misc` and restarts: back to Android, which restores its `recovery`. This is a complete round trip by itself.
4. With our image in `backup` (`tools/adb-recovery.sh golden`), the loader starts it with the 120 DTB (`wallview.slot=golden`): display console, Wi-Fi, SSH. Its repair step (`wallview-state golden-repair`) finds no WallView record in `metadata`, so it writes nothing and does not restart; the panel stays in that rescue system. Its logs go to `misc` at 2 and 3 MiB.

<a id="dram-rate"></a>The 120 keeps the DRAM rate U-Boot left: the DRAM rate driver binds only on `itead,nspanel-pro`, so `px30_dram_rate.boot_mhz=666` on the shared command line does nothing on the 120 (`rate_mhz` answers `ENODEV`, checked on 2026-12-16) [P]. Android on this unit runs the DRAM at 328, 666 or 786 MHz (`dmc_ondemand`), but our driver's 666 MHz has not been checked against the 120's voltages; binding the driver on the 120 needs that check first.

### Procedure

The panel runs Android with ADB (USB or network). Keep the way into Loader mode at hand (`GND`–`RST`, then `GND`–`UBOOT` with a PC): it is the way back if our kernel hangs while `misc` holds the command.

1. Check (read-only), then bring `recovery` to the stock state if it is not, and write the image:
   ```
   tools/adb-recovery.sh check local/120/backup-extract/recovery.img out-120/recovery-wallview.img
   tools/adb-recovery.sh restore local/120/backup-extract/recovery.img --yes
   tools/adb-recovery.sh write local/120/backup-extract/recovery.img out-120/recovery-wallview.img --yes
   ```
2. Optional round trip first (no golden slot): steps 4 and 5 only. Expected: a few seconds after the vendor logo the panel restarts into Android by itself, `misc` is empty again, and the loader's log is at 1 MiB of `misc`:
   ```
   adb exec-out 'dd if=/dev/block/by-name/misc bs=512 skip=2048 count=8 2>/dev/null' | tr -d '\0'
   ```
   Android has then restored its `recovery`; start again at step 1.
3. Golden slot:
   ```
   tools/adb-recovery.sh golden out-120/recovery-wallview.img --yes
   ```
4. Boot command:
   ```
   tools/adb-recovery.sh bcb local/120/backup-extract/recovery.img out-120/recovery-wallview.img --yes
   ```
5. Restart (plain `adb reboot`, only once `misc` holds the command):
   ```
   tools/adb-recovery.sh boot --yes
   ```

### Going back

1. **From WallView over SSH or the USB telnet shell:** clear `misc` (confirm the name first: `grep PARTNAME /sys/class/block/mmcblk0p3/uevent` must say `misc`), then power-cycle:
   ```
   dd if=/dev/zero of=/dev/mmcblk0p3 bs=512 count=64 conv=fsync
   ```
   Android starts and restores its `recovery`. From Android: `tools/adb-recovery.sh check local/120/backup-extract/recovery.img` must say `stock` (else `restore --yes`), and `tools/adb-recovery.sh golden-clear out-120/recovery-wallview.img --yes` zeros `backup` again.
2. **If our kernel hangs** (no Wi-Fi, no USB) while `misc` holds the command: Loader mode with the pads, then write 64 sectors of zeros at LBA 32768 (`misc` is below the rockusb limit):
   ```
   head -c 32768 /dev/zero > misc-zero.img
   rkdeveloptool wl 32768 misc-zero.img
   ```
   Power-cycle: Android.
3. **From Android**, if `misc` still holds the command: `tools/adb-recovery.sh clear --yes`.

### Recovery boot without Android

The 86 boots `recovery` once when BOOT is held while the panel is plugged into a phone charger. **[A]** The 120 equivalent is bridging `GND`–`UBOOT` while plugging the panel into a charger: the vendor tree meets every condition (table above) and the Loader sequence (`GND`–`RST`, then `GND`–`UBOOT` with a PC, from nspanel-linux's `HARDWARE-120P.md`) matches U-Boot reading the `adc-keys` line after a reset. Check first that the pad idles near 1.8 V. Phase F uses the BCB written from Android instead; the pad stays the way back into WallView once Android no longer runs.

## WallView OS on the 120

Installed on 2026-12-13 into the legacy layout's `primary` slot (`cache`), which the loader starts without `rauc.slot=` [P]:
- Slot image from `tools/build-slot.sh`: this branch's 120 boot image (kernel with `0013`–`0017`, the 120 tree with the radio hog, `keep_bootcon` in the command line) and the root file system of the "WallView OS bundle" CI run `49087935607` on `main` (`5f09dc14`; the root file system has no board-specific part), with `DEV_FILES=1` for Wi-Fi and SSH. Written by `tools/install-panel.sh <panel> primary` from the golden rescue system and read back; then `wallview-boot reset` (the counter stood at 39 after the many golden boots of the bring-up) and a reboot.
- The system starts from the EROFS at 64 MiB of `cache`: health supervisor, agent, kiosk (`wallview-browser`, WPE WebKit). The agent found the Home Assistant URL by itself. Since `launcher.html` is still in this image, the kiosk was signed in by hand on the launcher's sign-in form with a non-admin Home Assistant user; touch works in the browser, and the agent logs `engine: page loaded, dashboard`.
- Not done yet: the panel as an ESPHome device and the WallView integration (pairing, panel entities, the `/wallview` panel), the A/B layout and updates ([OTA](ota.md)), a new golden from this image. The kiosk's look is the 86's, made for 480×480; at 750×1334 Home Assistant's own pages lay themselves out.
- Android's `cache` is overwritten by the slot; Android, if started again, formats it.

## One boot image for the 86 and the 120

The slot image is the same for both boards. Its initramfs carries `boot/wallview.dtb` (the 86's tree, so loaders older than this change still boot an 86) and `boot/wallview-nspanel-pro-120.dtb`. The loader in `recovery` tells the boards apart by the vendor tree it was started with: a `chipsemi,…` compatible anywhere in `/proc/device-tree` means the 120. It then takes `boot/wallview-<board>.dtb` from the slot when there is one, else `boot/wallview.dtb`. The kernel command line is the same too: `px30_dram_rate.boot_mhz=666` is ignored on the 120, because the DRAM rate driver binds only on `itead,nspanel-pro`, so the 120 keeps the loader's DRAM rate.

Only the loader stays per board, because the vendor U-Boot starts it with the vendor tree in the image's resource: `WALLVIEW_BOARD=nspanel-pro-120` builds it with `reference/vendor/px30-evb-ddr3-v10-nspanel-pro-120-vendor.dts`. The loader is never written by an update.

Order on a 120: write the new loader to `recovery` before a slot gets this image. An older 120 loader would take the slot's `boot/wallview.dtb`, the 86's tree, and the display would stay black (the golden slot would still start after the failed tries).

Tested on the unit on 2026-12-16 [P]: the new loader in `recovery` started the old primary slot (one tree, the 120's, as `boot/wallview.dtb`) through the fallback; then the shared image with the CI root file system of `main` `b51cd8b8` in `primary` started with `itead,nspanel-pro-120` and `px30_dram_rate.boot_mhz=666` on the command line, the DRAM rate driver stayed unbound, `wallview-touch` took the CHSC5xxx, and the kiosk scale came out at 2.34 from the 750 px mode without `/data/wallview/scale`.

## Display bring-up

Tested on the unit on 2026-12-12 and 2026-12-13 with `kexec` into RAM, the golden slot and the [UART2 console](#serial-console). Result: picture after a cold power-up (twice, without the vendor logo), after `kexec`, and after blanking and unblanking the console [P].

### PX30S

The SoC is an RK3326-S: `DDR_GRF_CON1` (`0xff630004`) bits 15:14 read 3, the test the Rockchip BSP uses for `ROCKCHIP_SOC_PX30S` (`rockchip-cpuinfo.c`, [Rockchip kernel](https://github.com/rockchip-linux/kernel/blob/develop-5.10/drivers/soc/rockchip/rockchip-cpuinfo.c)). The BSP and the vendor U-Boot treat it apart in several places that matter here:

- **DSI PHY**: the PX30S video PHY is the 2.5 GHz Innosilicon variant (the timing table mainline uses for the RK3568) and needs `INVERT_TXCLKESC` cleared (`phy-rockchip-inno-dsidphy.c` in the BSP, `inno_video_combo_phy.c` in [Rockchip U-Boot](https://github.com/rockchip-linux/u-boot/blob/next-dev/drivers/video/drm/inno_video_combo_phy.c)). Patch `0016` adds `rockchip,px30s-dsi-dphy` with both.
- **CPU, GPU, DMC**: the U-Boot replaces the OPP tables with `px30s-*-opp-table` nodes and moves the CPU and GPU clocks to SCMI before it starts the kernel (`rk_board_fdt_fixup()` in `arch/arm/mach-rockchip/px30/px30.c`); the live tree under Android has `clocks = <&scmi_clk 0>` on the CPUs [R]. With the PX30 CRU clock (`ARMCLK`), `cpufreq-dt` oopsed while waiting for the APLL to lock. The 120 tree therefore has the vendor's SCMI node (`arm,scmi-smc`, function id `0x82000010`, shared memory at `0x10f000` reserved as on the RK356x in mainline), `clocks = <&scmi_clk 0>` on the four CPUs, and the vendor's PX30S OPP table: 408 to 1296 MHz at 850 to 1025 mV, 1416 and 1512 MHz as `turbo-mode` (off unless boost is enabled). `vdd_arm` may go down to 850 mV as in the vendor tree. Tested with `kexec` [P]: the BL31 answers SCMI 2.0 (vendor `rockchip`), `cpufreq-dt` with `schedutil` moves between the OPPs, the same busy loop takes 11.64 s at 408 MHz and 3.53 s at 1296 MHz, `vdd_arm` follows (850 and 1025 mV), and 30 s on four cores at 1296 MHz ran without error (before the thermal driver was fixed, so without a temperature reading). The GPU keeps its CRU clock and the PX30 table; panfrost drops the 200, 300 and 400 MHz OPPs because `vdd_log` has a 1.1 V floor (taken from the 86, where 950 mV was unstable), so it runs at 480 MHz. Mainline has no PX30 DMC driver.
- **GPU power domain**: the BSP never powers it off on the PX30S (`pm_domains.c`). Some of our boots log `failed to get ack on domain 'gpu'` once, others do not [P]. With the mainline driver, ten unbind/bind cycles of panfrost powered the domain off (`PMU_PWRDN_ST` bit 15 set) and on again without an error, so a patch that keeps the domain on, as the BSP does, was tried, not needed, and dropped [P].
- **GPU as the vendor runs it**: the vendor tree has the GPU on `scmi_clk 1` with a PX30S table of 200 to 520 MHz, all at 1.0 V, and the vendor's DMC table needs only 1.0 V on `vdd_logic` at every DRAM rate. Tried with `kexec` on 2026-12-13, and dropped [P]:
  - `scmi_clk 1` alone, the PX30S table and a 1.0 V floor on `vdd_log`: panic in `panfrost_gpu_soft_reset` (SError) at probe, right after `failed to get ack on domain 'gpu'`.
  - Adding `SCLK_GPU` as panfrost's `bus` clock (`clock-names = "core", "bus"`), so the CRU gate stays on: one boot probed panfrost at 2.6 s and ran 200 and 300 MHz, then reset the board within seconds when set to 400 MHz (nothing in pstore, so most likely a hardware reset); with 400 and 520 MHz raised to 1.05 and 1.15 V, the next boot probed panfrost only at 12.4 s and panicked in the same place.
  - Adding the BSP's rule of never powering the GPU domain off on the PX30S: the same panic at a probe at 12.5 s.
  The CRU clocks the GPU from `clk_gpu_np5` (480 MHz) while the SCMI clock reads like `clk_gpu_div` (200 MHz), so the vendor BL31 changes the GPU clock path behind the kernel's clock tree; every failure came with panfrost probing after the late clean-up of unused clocks and domains, every success before it. Without the vendor BL31's SCMI clock code this is not worth more trials for a small saving at idle. The DTS of the attempts is kept in `local/`.

### What was wrong

With the mainline host the panel stayed black although the VOP, the DSI host and the PHY ran with the vendor's register values (compared with a register dump taken under Android) and the backlight was on. Tests that separated the causes [P]:

| Test | Picture |
|---|---|
| Vendor U-Boot initialises the panel (image built with `UBOOT_LOGO`), our kernel skips reset and init | yes: video path works |
| Same, then our kernel sends `0x21` (invert) in LP mode | inverted: our LP commands reach the panel |
| Same, then our kernel sends the whole `panel-init-sequence`, no reset | yes: the sequence is right |
| Reset (vendor timing) in `prepare`, then the sequence (first or second) | no |
| Reset with the DSI powered off, then the PHY and host start, then the sequence | yes |

The JD9365 here takes no command after a reset unless the lanes enter LP-11 after the reset has ended. Mainline starts the host and the PHY in the bridge's `mode_set`, before the panel's `prepare`, so the lanes sat in LP-11 through the whole reset. The vendor U-Boot (same order) gets away with it because it reads `0xDA` right after the reset: the bus turnaround takes the lanes out of LP-11 and back. With our host that read times out (`Timeout during read operation`), the PHY stays in receive direction and the command FIFO stops; that is why `0013` no longer reads it.

### The changes, and which are needed

Each variant was started with `kexec` and checked on a camera picture; the full set was the control [P].

| Patch | Change | Needed |
|---|---|---|
| `0013` | `reset_while_dsi_off` for this panel | yes (black without it) |
| `0015` | PX30S PHY variant | yes (black without it) |
| `0016` | `dw-mipi-dsi`: power the PHY on before `dw_mipi_dsi_dphy_enable()`, as the BSP and the vendor U-Boot do; selected by the 120's DSI compatible `rockchip,px30s-mipi-dsi` (`phy_power_on_first` in its own chip data) | yes (black without it) |
| dropped | PX30: lane rate margin 10/9 rounded to 12 MHz steps (444 Mbps) and the BSP's fixed D-PHY timings, once kept for margin under the JD9365's stated 500 Mbps per lane | no: the display runs at 502 Mbps without it (tested on 2026-12-16 through `kexec`); dropped so the 86 is unchanged |

None of these change the 86: the PHY and DSI changes are selected by PX30S compatibles that only the 120's tree uses.

### Serial console

UART2 at 1 500 000 baud on the test pads `GND`, `RX2`, `TX2` next to USB (3.0 V idle). The vendor U-Boot rewrites `console=ttyS2` to `ttyFIQ0`; the 120 command line therefore carries `keep_bootcon` during bring-up.

### Wi-Fi

Mainline `rtw88_8723ds` with firmware 48.0.0 on SDIO at 50 MHz, 4 bits, SD high-speed timing (the tree's limit; no SDR104). Measured on the unit on 2026-12-13, about a metre from a 2.4 GHz access point [P]: signal −30 dBm, MCS 7 both ways (72.2 Mbit/s TX with short GI, 65 Mbit/s RX), no TX retries, failures or beacon losses after five minutes, no RX or TX errors. Throughput through SSH: 16.4 Mbit/s to the panel, 23.4 Mbit/s from it, with the CPU 79 % idle, so the link, not the CPU, sets it; plenty for a dashboard. Ping: no loss, 1.7 ms minimum, 47 ms average, 115 ms maximum, most likely from power save, which is on (`iw` reports it); not changed. `iw` and `iperf3` are not in the image; they were built from the image's Buildroot tree and copied to `/tmp` for the measurement only. Not measured: range, 5 GHz (the RTL8723DS has none), long runs, reconnection after an access point restart.

### Bluetooth

RTL8723DS Bluetooth on UART1 through `hci_uart` (H5) and `btrtl`, with Realtek's `rtl_bt/rtl8723ds_fw.bin` and `rtl8723ds_config.bin` from `local/` (not in the repository). Tested on the unit on 2026-12-13 with a small raw-HCI test program run from `/tmp` (the image has no BlueZ tools) [P]: the patch loads (`fw version 0xaa897e1b`), the controller reports HCI/LMP version 8 (Bluetooth 4.2), manufacturer 93 (Realtek), and `0003`'s `broken local ext features page 2` is in effect; a 10 s LE scan received 127 advertising reports from 10 devices, −40 to −70 dBm; a classic inquiry was accepted but found no device, as expected with nothing discoverable nearby. Not tested: transmitting (advertising seen by another device), pairing, connections, coexistence with Wi-Fi under load.

### Light and proximity sensor

Sensortek STK3A5x at I2C2 `0x46`, product id `0x51` (as under Android). Mainline `stk3310` knows `0x51` as the STK3335, binds without a warning and gives `iio:device1` with illuminance and proximity. Tested on the unit on 2026-12-13, one reading a second [P]: at rest raw illuminance about 13 400 (scale 1.6) and proximity 9 to 10; a hand over the top of the front dropped illuminance to 258 and sent proximity to 65 535; a phone torch saturated illuminance at 65 535; both came back afterwards, and the data registers (`0x11`, `0x13`) moved with them. The absolute scale is not right for this part: the reading at rest corresponds to about 21 000 lux indoors, so `in_illuminance_scale` should be treated as relative until it is calibrated against a lux meter. At the driver's default scale (0.1) the illuminance channel saturates in daylight. No interrupt line in the vendor tree, so the driver is polled.

### Temperature and humidity sensor

The vendor tree has an AHT20 (`px30-aht20`) at `0x38` on a bit-banged bus (SDA GPIO1_D7, SCL GPIO1_D6, 2 µs). On this unit nothing answers there, under either system [P, R]: the vendor kernel logs `aht20 check fail` at boot; with our tree `aht10` gets `ENXIO` on a manual bind and a scan of the whole bus (`i2cdetect -r`) finds no device, although both lines idle high and are muxed as GPIOs (`GPIO1DH_IOMUX` 0 for D6 and D7). Most likely the part is not fitted on this board and the vendor tree serves several variants. The node stays in our tree: the failed probe is silent, and another 120 may have the chip. (`sht21-polled` in the Android I2C listing is a compiled-in driver name, not a device.)

### Audio

Same layout as the 86 ([voice assistant](voice-assistant.md#measured-facts-pdm-card-164)): the RK809 codec drives the speaker from its class-D output `SPKO` (no external amplifier, as in the vendor tree), and the two MEMS microphones are on the PX30 PDM controller. Tested on the unit on 2026-12-13 [P]:
- Playback: `aplay -D hw:0,0` of a 1 kHz tone at −20 dBFS with `Master` 220 and `Playback Mux` SPK was heard clearly.
- Microphones: `arecord -D hw:CARD=PDM,DEV=0 -c 8 -f S32_LE -r 16000`, 25 s with claps and speech: channels 2 and 3 carry the microphones (floor about −72 dBFS per half second, claps up to −56 dBFS, speech up to −35 dBFS, the two within 1 dB of each other); channels 0, 1 and 4–7 are zero, as on the 86. A two-channel capture of the PDM card therefore records only zeros.
- Codec card capture: a constant −45 dBFS in a silent room on both channels, no microphone, consistent with the 86, where channel 0 is the electrical loopback of the speaker.

Not measured: speaker frequency response and distortion, microphone sensitivity, the echo reference while playing.

### Zigbee radio

EFR32MG21 on UART5 (`ttyS5`, `ff178000`, function 4 on GPIO3_A1/A2/A3/A5, checked in `GPIO3A*_IOMUX`). Probed on the unit on 2026-12-13 with ASH frames written from the shell, nothing that writes the radio [P]:
- At 115200 baud without hardware flow control the radio answers an ASH `RST` with `11 1a c1 02 0b 0a 52 7e`: XON, CANCEL, `RSTACK` ASH version 2, reset reason `0x0b` (software), valid CRC. The leading XON suggests the factory NCP uses software (XON/XOFF) flow control. With `crtscts`, and at 460800 or 57600, nothing comes back.
- EZSP `version` (desired protocol 4) answers protocol 8, stack type 2, stack version `0x6a10`: the factory EmberZNet 6.10.1 NCP, as the 86 left the factory with.
- **GPIO3_A4 switches the radio's power, active low.** Android's init script (`#add zigbee en`, read from the eMMC backup) exports `gpio100`, makes it an output, writes 0 and then starts the Silicon Labs host; nothing else in the backup touches the line, and `zgateway` then opens `/dev/ttyS5` [S]. With our tree the pin is an input reading 0 (no internal pull), and the radio runs. Driven on the unit [P]: output 0, the radio answers; 1, it answers nothing; back to 0, an ASH `RST` gets `RSTACK` with reset reason `0x02` (power-on), where our software resets gave `0x0b` and a pin reset would give `0x01`. So 1 cuts the radio's supply and the panel can power-cycle the radio from software, for example out of a hung application. It does not enter the bootloader, so the [way back](zigbee-radio-firmware.md#way-back) after a failed flash still needs the panel opened. The 120 tree holds it with a `gpio-hog` (`zigbee-power-off`, output low), as Android does; checked on the unit: `out lo` in `/sys/kernel/debug/gpio`, and the radio answers [P]. While the hog holds the line, user space cannot power-cycle the radio; a later recovery feature would replace the hog.

The radio was reset twice by the probe (ASH `RST`), which leaves its NVM3 and any network untouched.

**Router flashed (2026-12-13), with the owner's written approval and knowing that RFMCUEN was not proven and the factory image cannot come back** [P]. The image was built locally from `radio-firmware/manifests/nspanel_pro_zigbee_router.yaml` with the workflow's pinned builder (`NabuCasa/silabs-firmware-builder` at `3bde94c2`, Simplicity SDK 2026.6.1), not by CI and not published; that build had not been reviewed itself (builds are not reproducible), only the manifest. GBL checked before the flash: `ERASEPROG` from 0x4000, ends below NVM3, CRC valid, metadata `zigbee_router` at 115200. `universal-silabs-flasher` 1.3.0 over a temporary TCP bridge to `ttyS5` (115200, no hardware flow control), without `--bootloader-reset`: EZSP `launchStandaloneBootloader` from the factory NCP, XMODEM upload of 314 kB in 54 s. Results:
- The router starts: `probe` detects `ROUTER` 9.1.1.0, and the CLI answers over the same bridge without hardware flow control. **So RFMCUEN is set on this chip.**
- Joined the owner's existing ZHA network with permit join open: `network-steering` found it on channel 11, network state joined, node type router, parent the coordinator at −43 dBm; ZHA shows a new device (named "Manufacturer Model": the router announces no names). A first steering run with permit join closed heard no joinable beacon and failed with `0x18`, as expected (`router_beacon_filter`).
- The bridge was stopped afterwards; nothing in the image talks to the radio, which keeps routing on its own.
Not done: proving bootloader re-entry from the router (`bootloader reboot`) and back, as `radio-modes.md` asks after every flash; a long run; behaviour after a power cut (the router keeps its network in NVM3).


### Thermal sensor

With the PX30 data, mainline's TSADC driver read a false critical temperature on this unit and powered it off about 1.1 s into the loader stage (serial log); the 120 then ran with `initcall_blacklist=rockchip_thermal_driver_init`. The Rockchip BSP gives the PX30S its own TSADC data (`px30s_tsadc_data` in `drivers/thermal/rockchip_thermal.c`): a linear code conversion (`k = 2699`, `b = 2796`) instead of the RK3328 table, `GRF_SOC_CON0` set to TDC mode and trim 7 after the common setup, the plain v2 enable without `Q_SEL`, a 4 MHz TSADC clock and 2.1 ms before the first reading, and it picks that data at run time on a PX30S even for `rockchip,px30-tsadc`. Patch `0017` does the same; the run-time check matters because the loader stage runs on the vendor tree, which says `rockchip,px30-tsadc`. The 120 tree says `rockchip,px30s-tsadc` first.

Tested with `kexec` and our tree, without any blacklist [P]: `GRF_SOC_CON0` reads `0x17`, the CPU and GPU sensors read 36.3 and 36.6 °C at rest, 45.5 °C after 40 s on four cores at 1296 MHz, 37.4 °C 40 s later; no critical event. Then from the eMMC (image with display, cpufreq and thermal fixes, no blacklist, in `recovery` and `backup`): after a cold power-up the loader stage, which runs the thermal driver on the vendor tree, went on to the golden slot and the panel was on the network after about 22 s, with picture and 38.9 °C on both sensors [P]. The loader stage's own log was not read, so its readings are known only from the absence of the shutdown. The stuck-ADC check of `0007` stays off on the PX30S (`has_adc_status` unset): whether its status register exists there is unknown.

### Vendor U-Boot boot counter

The vendor U-Boot keeps a counter in vendor storage item 15 (`user_reboot_count`); [nspanel-linux](https://github.com/bolkonskiy/nspanel-linux/blob/main/kernel/86p/apply_kernel_patches.py) reports that at 5 it sets `smatekrepair=1` and boots a repair that reflashes the firmware, and clears the item from its kernel on every boot. On every boot this U-Boot does [S, disassembled, the function that prints `user_reboot_count = 0x%x`, at `0x202b28` with the image loaded at `0x200000`]:

```
count = vendor_storage_read(15)
if ((count & 0xffff) == 5)  set smatekrepair=1, add 1 to bits 23:16, write
else if (count & 0x80000000)  nothing
else  count = (count + 1) | 0x80000000, write
```

Bit 31 is a latch: the U-Boot counts a boot only if the system that ran before cleared it. Android writes 0 (the serial logs show `user_reboot_count = 0x0` on the first boot after Android, then `vendor storage write 0x80000001 to 15`); WallView never touches the item, so it stays at `0x80000001` and is not counted again, over several boots through `recovery` in a row [P]. It cannot reach 5, so WallView needs no change here and does not write vendor storage. Anything that one day writes the item must write 0, never only clear bit 31: then every power-up would count, and the fifth would start the vendor repair.

## Zigbee router: RFMCUEN

The router image stops at boot if `DEVINFO SWCAPA1.RFMCUEN` is clear ([radio modes](radio-modes.md)). Ways to read it, by risk:
- SWD on the radio module, memory read of DEVINFO without halting or erasing (any CMSIS-DAP or J-Link probe with pyOCD, OpenOCD or Simplicity Commander): no write to the chip; needs the panel open and the module's SWD pads identified.
- Over the running NCP: standard EZSP and the Nabu Casa xncp extensions have no memory read; a custom NCP build with such a command would itself be a new, unproven image.
- The part number (`EFR32MG21A020F768IM32`, a Mighty Gecko part sold for SoC use) makes a set bit likely, but that is not proof.

Recommendation: read it over SWD when the panel is opened for the backup, before any router flash.

## Still to test on the panel

Refresh rate and long runs of the display, the GPU OPPs and clock on the PX30S, backlight levels, touch at the very edges and long runs, Wi-Fi range and long runs, Bluetooth transmit, pairing and coexistence with Wi-Fi, the STK3A5x lux calibration, speaker and microphone response, the io-domain settings, bootloader re-entry from the router, the `UBOOT` pad, the DRAM at 666 MHz. The loader stage on the vendor DTB and the golden slot work [P].

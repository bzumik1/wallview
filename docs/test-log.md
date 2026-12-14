# Test log

Chronological record of hardware tests. "Panel 1" is the first development unit (stuck since 2026-11-11, see the [incident report](incident-2026-11-11-recovery-boot.md)), "panel 2" the second unit bought afterwards.

## 2026-11-11 – panel 1: first mainline boot via BCB

- `recovery` = test image, `misc` = BCB `boot-recovery`.
- No sign of life on USB; the BOOT button stopped working. Panel stuck.

## 2026-11-25 – panel 2: backup and comparison

- Full backup, re-read of the first 100 MiB verified.
- Same eMMC, identical GPT. Firmware `NSPanel86P_1.4.1` (vendor build 2024-12-09), U-Boot 2017.09 built 2024-12-09.
- `resource` (vendor DTB) and `trust` are byte-identical to panel 1; `uboot` is a different build with the same features.

## 2026-11-25 – review of the BCB plan (no hardware change)

An independent review against the vendor U-Boot disassembly found that the BCB approach would have stuck panel 2 as well, even with `adc-keys` in the DTB:

- The vendor U-Boot `rockchip_usb2phy` driver only matches `rockchip,rk3328-usb2phy`; mainline describes PX30 as `rockchip,px30-usb2phy` only. Without the PHY, VBUS detection returns 0 and BOOT + PC means "recovery key" instead of Loader mode.
- The vendor `board_usb_init()` only accepts a `snps,dwc2` node with `dr_mode = "otg"`.

Both were fixed in our DTS (`rockchip,rk3328-usb2phy` added as fallback compatible, `dr_mode = "otg"`).

## 2026-11-25 – panel 2: one-shot boot via charger + BOOT

- Stock recovery test first: holding BOOT on a phone charger shows the stock Android Recovery. No write needed to prove the path.
- `recovery` = test image (DTB at `RSCE` block 13), `misc` untouched.
- Result: **kernel boots**, 2 GB RAM, eMMC HS200, `init` runs, log saved to `misc`. Backlight blinks.
- USB gadget: `dwc2_core_reset: HANG! Soft Reset timeout` because the PHY's charger detection saw a DCP and powered the PHY down. Expected on a charger.

## 2026-11-25 – panel 2: vendor U-Boot on our DTB (one-shot reboot test)

Goal: find out whether the BCB path (U-Boot running on our DTB) is safe, without writing anything persistent.

- Our `init` wrote `0x5242C303` (recovery) into the PMU GRF reboot-mode register `0xff010200` and restarted with `sysrq b`. The register survives a warm reset but not a power cycle, and U-Boot clears it after reading it.
- First attempt: no log at all. The init collected diagnostics (dwc2 debugfs register dumps) before the reboot; it either hung there or the panel was unplugged too early. The init was reordered to save a basic log and reboot first.
- Second attempt: the first boot saved its log and rebooted. **The second boot (vendor U-Boot on our DTB) never reached `init`**, no backlight, no log. Power cycle → Android, BOOT + PC → Loader mode as usual.
- Conclusion: the vendor U-Boot (or our kernel right after it) hangs when U-Boot runs on the mainline DTB. This is very likely what happened to panel 1. **The BCB path is not used.**

## 2026-11-25 – panel 2: Wi-Fi and SSH

- First try: `sdio-pwrseq: deferred probe pending: pwrseq_simple: reset control not ready`. Since Linux 6.x `mmc-pwrseq-simple` with a single `reset-gpios` uses the `reset-gpio` reset controller, which was a module. Fixed with `CONFIG_RESET_GPIO=y`.
- Second try: RTL8723DS (`rtw88_8723ds`) up, WPA2 connected on 2.4 GHz, DHCP address, SSH login with key works.

## 2026-11-25 – panel 2: kexec loop

- `kexec` from our running kernel into a freshly built kernel and initramfs works; the panel is back on Wi-Fi after about 15 seconds.
- Development no longer needs the Loader mode or any eMMC write per iteration.

## 2026-11-25 – panel 2: kexec with a new DTB

- `kexec-tools` 2.0.28 on arm64 tries `kexec_file_load` first. That syscall ignores `--dtb` and reuses the running device tree, so DTB changes had no effect.
- Forcing `kexec_load` (`-c`) with our DTB hung the panel three times (three power cycles needed): our DTB has no `/memory` node, which the vendor U-Boot normally adds. `/proc/kcore` (`CONFIG_PROC_KCORE`) is also needed by `kexec_load` on arm64.
- Fix: `tools/kexec-dtb.sh` copies `/memory` and `/memreserve/` from the running `/sys/firmware/fdt` into the new DTB; `tools/kexec-panel.sh` uses `kexec_load` when the running kernel has `/proc/kcore`, otherwise `kexec_file_load` (keeps the old DTB; run it twice).

## 2026-11-25 – panel 2: display

- New panel driver `panel-itead-nspanel-pro` (kernel patch) sends the vendor ST7701S init sequence unchanged; mainline `panel-sitronix-st7701` computes its registers from parameters that do not reproduce the vendor values.
- First try: DRM up, `card0-DSI-1` connected, panel answers DCS reads (power mode `0x9c`: sleep out, display on), DSI PHY locked and streaming, but the screen stayed black. "All pixels on" (`0x23`) showed white, so the panel itself worked.
- Fix: `MIPI_DSI_CLOCK_NON_CONTINUOUS`, as all mainline ST7701 panels use. With a continuous HS clock the panel ignores the video stream.
- Result: Linux text console on the panel, RGB test pattern with correct colour order.

## 2026-11-25 – panel 2: two-stage boot with the vendor DTB

- Image layout: vendor DTB in the `RSCE` resource (compiled from `reference/vendor/…-vendor.dts`; identical to the original after decompilation, same size), our DTB in the initramfs.
- Test 1, no eMMC write: `kexec` into our kernel with the vendor DTB. The kernel booted, `init` detected the vendor model, loaded the image from `recovery` and started it with `kexec -c` and our DTB. Back on Wi-Fi after 11 s. Using our full kernel with the vendor DTB works, no separate loader kernel needed.
- Test 2, the path an assembled panel uses: new image written to `recovery` over SSH (`wallview-boot install`, readback verified). Reboot-mode register set to recovery (`0xff010200 = 0x5242C303`) and `sysrq b` from a kernel without `system-power-controller` (a PMIC restart would clear the register). **U-Boot selected `recovery` by itself, ran on the vendor DTB, the loader started the `primary` slot**; display and Wi-Fi up 41 s after the reboot. Boot counter 1, reset to 0 after 60 s.
- Test 3: same image written to `backup` (`golden`). Counter set to 2, same reboot: the loader counted 3 and **started the `golden` slot**. Counter reset afterwards.
- Not tested yet: the Android fallback after 5 tries, a watchdog-triggered reset, and a cold power-up with the BCB in `misc` (planned with the panel still open).

## 2026-11-25 – panel 2: I2C devices, Zigbee UART, light sensor, touch controller

- I2C scan with I2C1 and I2C2 enabled: `1-005a` (touch controller CST226SE, on the main board, answers even with the touch panel cable unplugged), `2-0047` (light/proximity sensor), `2-003c` and `2-003d` (probably the `smatek` device).
- **Zigbee**: the SM-044 module (EFR32MG21) is on **UART5** (`ttyS1`). An ASH reset frame (`1a c0 38 bc 7e`) at 115200 baud without RTS/CTS was answered with `11 1a c1 02 0b 0a 52 7e` (XON + `RSTACK`): EZSP NCP firmware, software flow control. No answer on UART4.
- **Light/proximity sensor**: chip id `0x5f`, unknown to mainline `stk3310` but the register map works (driver only logs "new unknown chip id"). The driver default (gain scale 6.4, integration time 0.74 ms) always reads 0 indoors; with scale 0.1 and 189 ms: 0–10 in the dark, 183 with the dining room light at 1 % (switched through Home Assistant), then back down. Proximity reads 3 with nothing in front.
- **Touch controller**: answers the CST3xx protocol of the mainline `hynitron_cstxxx` driver (check code `0xcaca`, firmware `0x03000001`, resolution 480×480 from register `0xd1f8`, touch frames end with `0xab`). It does not enter the CST3xx bootloader (`0xa002` reads 0; the reset line GPIO0_B4 itself works), so the patch adds a `hynitron,cst226se` entry that skips the bootloader presence check. Probe succeeds, `input0` "Hynitron cst3xx Touchscreen", IRQ on GPIO0_B5. Touch events still to be tested with the touch panel connected.

## 2026-11-25 – panel 2: audio

- DTS following the RK3326 Odroid Go layout: RK809 codec (`rk817` driver, `rockchip,mic-in-differential`) on I2S1 with `simple-audio-card` "NSPanel Pro", MCLK from `SCLK_I2S1_OUT`, routing Mic → MICL, SPKO → Speaker. No external amplifier GPIO in the vendor DTS.
- Result: card 0 "NSPanel Pro" (`ff070000.i2s-rk817-hifi`), mixer controls `Master`, `Mic Capture Gain`, `Playback Mux` (HP/SPK, default HP).
- Capture (16 kHz stereo): after about 0.5 s of ADC settling, channel 0 (taken then for the microphone; #164 showed it is the speaker loopback) has DC 2075 and 14 LSB RMS noise in a quiet room, channel 1 7.8 LSB.
- Speaker (`Playback Mux` = SPK): a 1 kHz tone at −26 dBFS with `Master` 200 (−20.5 dB) was heard, and recording at the same time showed the 1 kHz component exactly during the tone (0.01 → 155). The level was suspiciously constant, so part of it may be an internal codec loopback rather than the acoustic path. A chime (440/660/880 Hz) at −14 dBFS with `Master` 240 (−5.6 dB) sounded clean. `init` now selects SPK and sets `Master` to 220.
- `alsa-utils` (`aplay`, `arecord`, `amixer`) and the ALSA configuration (without UCM) are in the initramfs; the image is 59.3 MiB of the 64 MiB `recovery` partition.

## 2026-11-26 – panel 2: autoboot redesign after review, autoboot enabled

An independent review of the first autoboot version found:

- the loader could not start the watchdog (the vendor DTB has no enabled watchdog node), so the documented protection did not exist;
- the boot counter led to Android after a few slow-router power cuts or a corrupted counter value could make `init` (PID 1) fail;
- `golden` was not sticky;
- the `primary` slot was also the loader, so an interrupted update could break the loader.

Changes: separate `loader` (`recovery`), `primary` (`cache`) and `golden` (`backup`) slots; robust counter; `golden` sticky, Android only when no slot can be loaded; watchdog daemon from the start of the WallView stage; waiting for Wi-Fi without limit and resetting the counter only after an address; `wallview-boot promote`.

Tests:

- `kexec` into the loader (vendor DTB) from a WallView with the watchdog running: the panel was reset by the watchdog. Not a real-boot problem, but this test path is no longer used.
- A `kexec`ed kernel came up without Wi-Fi: `rtw88_8723ds: failed to dump efuse logical map`. Added an SDIO unbind/bind power cycle and a reboot after 10 minutes without an address (when autoboot is on). Four following `kexec` rounds were fine (about 65 s each).
- Cold boot through charger + BOOT with the new loader: `primary` loaded from `cache`.
- **BCB `boot-recovery` written in Loader mode (2026-11-26).** Cold power-up on the charger without BOOT: autoboot into `primary`. BOOT + PC with the BCB set: Loader mode.
- Recovery tests with autoboot on: watchdog daemon stopped (hardware reset, back after 67 s), `reboot -f` through the PMIC (41 s), kernel panic (61 s). All came back to `primary`.
- Slot update over Wi-Fi: new `primary` installed, `reboot -f`, booted, counter reset, `wallview-boot promote` to `golden`.

## 2026-11-26 – panel 2: smaller kernel, GPU, thermal, loader update

- Kernel limited to `ARCH_ROCKCHIP` (`kernel/config/platforms.config`): `Image` 30 MB instead of 52.6 MB, boot image 38 MiB instead of 59 MiB. All hardware still works (display, touch controller, audio, light sensor, Wi-Fi, watchdog, UARTs); `kexec` round trip 44 s instead of 65 s.
- cpufreq already worked: `cpufreq-dt`, `schedutil`, 600–1296 MHz.
- Thermal: `ROCKCHIP_THERMAL` built in, zones `soc-thermal` and `gpu-thermal` (about 40 °C idle), hardware shutdown at 120 °C via CRU reset (vendor value, mainline default).
- GPU: Panfrost finds Mali-G31 (`0x7093`), `/dev/dri/renderD128`. Only the 480 MHz OPP is usable because `vdd_log` has the vendor minimum of 1.1 V.
- After installing the new `primary`, the GPU was missing: the loader passed its own (older) DTB. The loader now extracts `boot/wallview.dtb` from the slot's ramdisk. Tested first without writing anything by `kexec` into the new kernel with a vendor DTB whose watchdog node was enabled (so that the loader stage feeds the running watchdog), then installed as `loader` and `primary`: reboot through the new loader in 36 s, GPU present. The previous loader is saved locally in `out-saved/`.

## 2026-11-26 – panel 2: Bluetooth, stable serial port numbers

- `realtek,rtl8723ds-bt` on UART1 with RTS/CTS; RK809 now exposes two clock outputs and `clkout2` (32 kHz) is enabled through `sdio-pwrseq` (`ext_clock`), as in the vendor DTS. Wi-Fi unaffected.
- `BT_HCIUART` stayed a module until `POWER_SEQUENCING` was built in (`depends on POWER_SEQUENCING || !POWER_SEQUENCING`).
- linux-firmware has no `rtl8723ds_fw`/`rtl8723ds_config`; the files from the vendor partition (`/etc/firmware`) work: `hci0`, RTL8723D ROM v2, firmware `0xaa897e1b`. `Opcode 0x0c77 failed: -56` is a harmless unsupported optional command.
- Serial aliases fix the numbering: `ttyS1` Bluetooth, `ttyS2` console, `ttyS4` UART4, `ttyS5` Zigbee (EZSP `RSTACK` confirmed again).

## 2026-11-26 – panel 2: first WPE/Cog test (Debian packages)

While the Buildroot WebKit build was still running (it needs about 3 GB per compiler process and crawls on a 16 GB Mac), a throwaway Debian trixie root file system (`debootstrap`, Cog 0.18.4, WPE WebKit 2.48.3, Mesa 25 with Panfrost, 596 MB after trimming) was copied into the panel's RAM and started with `chroot` from the rescue system. Nothing was written to the eMMC.

- `udev` in a chroot needs `SYSTEMD_IGNORE_CHROOT=1` for `udevadm trigger`; the touch controller is then tagged `ID_INPUT_TOUCHSCREEN=1`.
- Debian's WebKit sandbox (bubblewrap) fails in an initramfs root (`Failed to make / slave`); `WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS=1` for the test. The Buildroot build has no sandbox.
- The start page (`launcher.html`) loads in about 1.3 s and switches to Home Assistant once it answers.
- Cog's default DRM renderer `modeset` crashed (SIGSEGV) while loading Home Assistant. With `--platform-params=renderer=gles` Home Assistant loads and shows its login page; Panfrost handles the GPU jobs. Cog with two web processes uses about 340 MB of RAM.
- The kiosk script now uses the `gles` renderer.

## 2026-11-26 – panel 2 assembled: autoboot on mains, touch

- Panel assembled and powered from mains: autoboot into WallView (primary slot) without any button. Reboot to SSH takes 34 s: about 19 s vendor U-Boot plus loader, 15 s WallView kernel (Wi-Fi associated at 10.9 s). The loader stage is the main target for boot time optimisation.
- Touch works with the mainline `hynitron_cstxxx` driver and our CST226SE patch: 2135 interrupts and 56 touch-downs in 30 s, multi-touch events on `event0`. Corner taps: top left X≈8 Y≈36, bottom right X≈469 Y≈472, so no axis swap or inversion is needed. *Correction (same evening, commit 36525e1): these two diagonal corners cannot reveal a swap; top right 9,455 and bottom left 472,37 showed X and Y swapped, so the device tree now has `touchscreen-swapped-x-y`. Nothing else in the input path (wallview-touch, WPE, libinput) swaps again.* (Earlier "no touch" results were simply captures while nobody touched the screen.)

## 2026-11-27 to 2026-11-30 – panel 2: touch controller firmware

- Flashing tools, configuration series 1-7, images A to S, the ROM read and every measurement are recorded in [touch-controller.md](touch-controller.md), "Experiment history". The controller runs image S (checksum `0x42098f28`) since 2026-11-29.

## 2026-11-30 – panel 2: Zigbee radio upgraded to EmberZNet 8.0.2

ITEAD's `ncp-uart-hw_nspanelpro86-120_v8.0.2.0.gbl` (from the owner's own Android backup, not in the repository), `universal-silabs-flasher` 1.3.0 on the Mac over the agent's TCP bridge, installed agent (without PR #19), under the panel lock, no reboot. Procedure: `docs/zigbee-radio-firmware.md`.

- Before: EmberZNet 6.10.1.0 build 216, EZSP 8, no network; UART5 TX, RX, CTS and RTS muxed to the serial device.
- Flash: `launchStandaloneBootloader` SUCCESS, Gecko Bootloader v1.12.00, XMODEM upload 100 %, `Serial upload complete`, run; about 60 s. Only note: the image has no metadata tag.
- After: **EmberZNet 8.0.2.0 build 397, EZSP 14**, no network, same EUI64, answers at 115200 without host flow control. Modem lines RTS, CTS and DTR asserted while the bridge was open.
- Restored: Radio mode Off, mode file removed, same agent PID. Hardware flow control (`radio-flow-control`) still to be tested once PR #19 is installed.

## 2026-11-30 – panel 2: Zigbee radio on the Nabu Casa-built EmberZNet 9.1.1.2 NCP

- Image: `radio-firmware/manifests/nspanel_pro_zigbee_ncp.yaml`, built in GitHub Actions, reviewed offline (emulated pins, NVM3 layout, bootloader entry) before the flash.
- Before: EmberZNet 8.0.2.0 build 397, EZSP 14, NO_NETWORK.
- Flash: `universal-silabs-flasher` 1.3.0 over the agent's TCP bridge, one run, upload 48 s, "Serial upload complete". The new application answered at 115200 without host flow control.
- After: EmberZNet 9.1.1.2, EZSP 19, board name "WallView", manufacturer "NSPanel Pro 86", EUI64 unchanged, NO_NETWORK.
- Bootloader re-entry from the new application: `launchStandaloneBootloader` → Gecko Bootloader v1.12.00 menu → run → 9.1.1.2 again.
- Radio mode back to Off. Host flow control (`radio-flow-control`) waits for an agent built from main.

## 2026-11-30 – panel 2: OpenThread RCP flashed and back to the NCP

- Image: `radio-firmware/manifests/nspanel_pro_openthread_rcp.yaml` at 115200 with 32 KiB NVM3, built in GitHub Actions.
- From the 9.1.1.2 NCP: `universal-silabs-flasher` 1.3.0 over the agent's TCP bridge, upload 21 s, "Serial upload complete". The RCP (`SL-OPENTHREAD/3.1.1.0`) answered Spinel at 115200 on two probes.
- Bootloader entry from the RCP: Spinel reset with reason bootloader, Gecko Bootloader v1.12.00 menu after 3.5 s. Leaving Thread for Zigbee needs no physical access.
- Back to the 9.1.1.2 NCP: upload 48 s, EZSP 19, NO_NETWORK, EUI64 unchanged. No UART overrun or framing errors. Radio mode Off afterwards.

## 2026-11-30 – panel 2: TSADC freeze, thermal protection (issue #31)

- The CPU temperature stayed constant after every direct boot (Home Assistant history since 2026-11-27). Root cause found with an instrumented `rockchip_thermal` installed in the primary slot (a `kexec` never reproduced it): the loader leaves TSADC channel 1 in its fast sampling mode, and the slot's probe stopped the auto mode during a conversion, so `adc_status` latched. See [Thermal protection](wallview-os.md#thermal-protection).
- Kernel with only the liveness check (`0007`): 5 of 5 direct boots froze, each was detected and restarted at 2.2 s. With `0006`: 10 reboots, 5 watchdog resets and 5 slot-to-slot `kexec` without a freeze.
- TSADC clock gated while running (stuck injection): detected within 1 s, temperature reads fail with `EIO`, CPU limited to 816 MHz, zones disabled after about 4 min, everything restored after the clock was enabled again. The first run found a second signature (`auto_status` clear, stale data) that the check missed; fixed and re-run.
- `power_allocator`, 4 cores at full load for 25 min in the wall box: at most 83.1 °C, 79.9 °C mean over the last 15 min, 1008–1296 MHz. The previous step_wise policy crept to 95 °C. 816 MHz at full load: at most 68.5 °C, 63 °C steady.
- Critical trip through `kexec` device trees with `ramoops`: at 72 °C on a running system an orderly reboot in 2.9 s; at 62 °C during boot the orderly reboot hung and the kernel forced a restart after 10 s.
- Hardware tshut at 70 °C through a `kexec` device tree: the SoC reset at 69.2 °C (last `ramoops` line), then the panel stayed off until its power was cut. With `CRU_GLB_RST_CON` bit 0 set (first global reset for the TSADC) it came back by itself within a minute, twice, the second time with the bit set only by the new initramfs.
- `schedutil` vs `performance`, tap to first new frame on the sign-in screen: median about 31 ms for both.

## 2026-12-06 – panel 2: first PDM microphone measurements (issue #164, 2026.12.1.dev43 in slot A; #168 on dev45, slot not recorded)

- The codec card `Pro` has no microphone: capture channel 0 is the electrical loopback of the speaker output (the echo reference), channel 1 is empty, and the mic bias register 0x28 changes nothing.
- The PDM card has the microphones on channels 2 and 3, about 2 cm apart, 24-bit data in 32-bit samples, controller high-pass on. Noise is about −92 dBFS (300 Hz–4 kHz).
- Every PDM stream starts with garbage: about 45–90 ms at 48 kHz, up to 0.36 s raw at 16 kHz with 4 channels (including a DC ramp); after a 100 Hz Butterworth high-pass it is gone by 180 ms.
- A −20 dBFS sweep at `Master` 220 peaks at −27 dBFS on the microphone.
- The microphone lags the loopback by 9.2 and 10.9 ms in the probe and 4.0–17.5 ms in the speaker run (two `arecord` processes, start skew). The PDM and codec cards share a clock: drift ≤ 0.11 ppm (sync pips, 7 runs).
- #168 (dev45): `AMIC_CFG0` reads 0x80 during capture with `Mic Boost` 0; at `Master` 240 and a −14 dBFS source the loopback peaks at −21.5 dBFS with THD 0.13 % (no clipping). `Mic Boost` 0–3 gives +12.2, +8.1 and +8.7 dB per step (1 kHz tone). The loopback is the source plus `Master` in dB minus about 2 dB (−2.1 dB at 200, −2.0 dB at 240), cause unknown.
- The microphone spectrum has a hump at 19.6 kHz.
- Speaker THD measured through the microphone: 13–37 % at 500–1000 Hz (#162) (not input-referred; see [voice assistant](voice-assistant.md)).
- Aliasing at 16 kHz (`hw`, 4 channels): no folded hump (2–5 kHz matches the 48 kHz recording within 0.5 dB); a 12 kHz tone at −70 dBFS on the microphone gives no 4 kHz alias above the −115 dBFS floor (rejection more than 45 dB). With `-c 4` channels 0–1 are digital zero, 2–3 are the microphones (−92 dBFS, within 0.5 dB of each other).

## 2026-12-12 – panel 2: Bluetooth firmware from its own `vendor` partition (#305, PR #306, 2026.12.1.dev81)

`S10wallview-bluetooth-firmware` from PR #306 (head `1325c9b9`) copied to `/tmp` and run with `sh` under the panel lock; nothing installed, no reboot. Only `/data` and the RAM changed.

- **Baseline:** no `/lib/firmware/rtl_bt` (tmpfs from the initramfs), no `/data/wallview/bluetooth`, no `/run/wallview/bluetooth-firmware`; last probe `RTL: firmware file rtl_bt/rtl8723ds_fw not found`; `bluetoothctl list` empty; `busybox fsync`, `timeout`, `losetup` and `mountpoint` present; `vendor` is the only `PARTNAME=vendor` (`mmcblk0p13`, 384 MiB, SHA-256 of the whole device in 17.5 s); two loop devices already attached (`/data` and one other).
- **First boot path:** exit 0. `vendor` attached read-only and mounted `ro,noload`; the patch (53468 bytes, `e4d89148…`, known) and the config (25 bytes, `6ddeb15f…`, known) passed the checks, `patch fw_version 0xaa897e1b`, `copied from the vendor partition to /data/wallview/bluetooth`, `installed from /data/wallview/bluetooth`, `serial0-0 probed again`. btrtl: `cfg_sz 25, total sz 34605`, `RTL: fw version 0xaa897e1b`, `MGMT ver 1.23`; `bluetoothctl list` shows the controller (BlueZ 5.79). `SHA256SUMS` in `/data` matches. Afterwards the same two loop devices only, no `/run/wallview/vendor`, no vendor mount, and the `vendor` device hash unchanged.
- **Later boot path:** state file and `rtl_bt` removed, `serial0-0` unbound and bound (`not found`, no controller). With `WALLVIEW_BTFW_VENDOR_DEVICE=/dev/nonexistent`: exit 0, `installed from /data/wallview/bluetooth`, `RTL: fw version 0xaa897e1b`, controller back.
- **No firmware path:** same reset, then `WALLVIEW_BTFW_STORE=/tmp/none` and `WALLVIEW_BTFW_VENDOR_DEVICE=/dev/nonexistent`: exit 0, `the vendor partition /dev/nonexistent cannot be read`, `no Bluetooth firmware: Bluetooth stays off`, state `none`, no `rtl_bt`, no controller.
- **Way back:** `rtl_bt`, `/data/wallview/bluetooth`, the state file and the script removed, `serial0-0` unbound and bound: `not found` again, no controller, two loop devices, `vendor` hash unchanged. Voice `off` and the Bluetooth proxy switch `on` as before.
- **Re-run after the review fixes** (script at `b9409034`: the job runs in the background behind `pending`, `vendor` found next to `cache`), same conditions and baseline:
  - **First boot path:** `start` returned after 0.02 s with state `pending`; the job ended about 1 s later with state `/data/wallview/bluetooth`. Found `vendor` by name on the `cache` disk, both files known, `fw_version 0xaa897e1b`, copied and installed, `RTL: fw version 0xaa897e1b`, controller up, `sha256sum -c` in `/data` OK. No vendor mount, no staging directory, the same two loop devices, `vendor` hash unchanged.
  - **Second start in the same boot:** exit 0, no new log line.
  - **Later boot path:** `installed from /data/wallview/bluetooth`, `RTL: fw version 0xaa897e1b`, controller back.
  - **No firmware path:** state `none`, `cannot be read`, `Bluetooth stays off`, no controller.
  - **Way back:** `not found`, no controller, two loop devices, `vendor` hash unchanged, voice `off`, Bluetooth proxy switch `on`, dev81.

## 2026-12-12 – panel 2: Zigbee host flow control on the EmberZNet 9.1.1.2 NCP (#323, PR #324)

Agent from PR #324 (head `3ebb2d35`, release, Lima VM) copied to `/tmp` and run under the panel lock with the stock agent stopped; nothing installed, no reboot, no flash, no bootloader, no network formed. Only `/data/wallview/radio-mode`, `/data/wallview/radio-flow-control` and the RAM changed, and both files were restored.

- **Pins:** UART5 TX, RX, CTS and RTS (gpio3-1, 3-2, 3-3, 3-5) belong to `ff178000.serial` in `pinmux-pins`.
- **`wallview-agent radio-check`** (Radio mode Off): modem lines RTS CTS DTR; EmberZNet 9.1.1.0 (EZSP 19), XNCP flow control hardware. The EZSP `version` reply carries 9.1.1.0; 9.1.1.2 comes from `VERSION_INFO` (#329).
  - ASH reset with RTS deasserted: no byte from the NCP in 1.5 s; CTS deasserted in 45 of 1356 samples, 2 changes, consistent with the restarting NCP. RTS asserted: reset acknowledged after 1 ms. Host RTS reaches radio CTS.
  - 200 EZSP `echo` round trips of 100 bytes without CRTSCTS: 200 answered, none wrong or lost, 7.6 s, no overrun, framing, parity or break errors. With CRTSCTS: the same, 7.9 s, 1 CTS change.
- **Test agent in Zigbee coordinator mode**, then from the Mac with bellows 1.3.0 and zigpy 2.5.2 over the bridge, 3 rounds each of an EZSP connect (ASH reset, `version`, XNCP features, flow control type, board info, `networkState`, `getEui64`; no `networkInit`) and `ControllerApplication.probe` (the call ZHA's setup makes):
  - No `radio-flow-control` file: the agent logged `flow control hardware`. All rounds passed: EZSP 19, XNCP features 383 including `FLOW_CONTROL_TYPE`, `FlowControlType.HARDWARE`, board "WallView" "NSPanel Pro 86", stack 9.1.1.2, NO_NETWORK; connect 3.2 s, probe 3.6 s.
  - `none`: logged `flow control none`, the same results.
  - `hardware`: logged `flow control hardware`, the same results.
  - The agent's `radio:` lines in the panel's syslog: the CTS guard never released hardware flow control, and the three test agents logged no warning or error.
- **Way back:** Radio mode `off`, `radio-flow-control` removed, stock agent started, `/tmp/radio` deleted.
- Not tested: a Zigbee network on the panel's radio (forming writes NVM3), Home Assistant's own ZHA against the panel, and backpressure (one EZSP frame is in flight at a time).

## 2026-12-12 – panel 2: screensaver brightness and fades (#327, PR #328, 2026.12.1.dev85)

From RAM: the agent and the UI built from `40b744b0` were bind-mounted over `/usr/bin/wallview-agent` and `/usr/bin/wallview-ui` and restarted. Then the stock binaries again. A sampler read `actual_brightness` every 0.5 ms (about 1420 reads a second) and logged each change. The room was lit (illuminance about 550 lx), with Auto brightness on (minimum 1 %, maximum 100 %) and Screensaver Clock after 120 s. The clock came from the idle timer; a plain `light.turn_on` of the Display light from Home Assistant woke it. Presence sensitivity was lowered from 100 to 50 for the run, then set back: at 100 the sensor's drift of about 20 counts above its baseline keeps presence on, so the panel never idles.
- **Before (stock):** entering the clock wrote the backlight from 1666 to 17 (1 %) between two samples, and the wake wrote 17 to 1666 the same way: one jump each, and by day the clock at about 0.1 % luminance. The UI mapped the clock opaque in one frame; the hide took 9 steps over 50 + 150 ms, the longest step 7 ms.
- **After:** by day the backlight stayed at 1666 through the clock and the wake (the clock keeps the brightness it wakes to), so there was no step to fade. The clock faded in over 22 steps, the longest 10 ms, with 21 frames presented and the longest gap between them 16 ms (no frame missed). The hide took 22 steps over 50 + 350 ms, the longest 11 ms, with 22 presented and the longest gap 33 ms: one missed frame while the browser below draws its first frames. Both results held over two cycles. Right after a wake the load average was 1.5, with 78 % idle.
- **Premultiplying** a 480×480 frame (one fade step) took 1.27 ms median and 1.5 ms p95 at the running CPU frequency. A 256-entry table variant was slower (2.4 ms), so the arithmetic stays.
- **Not measured on the panel:** the backlight's 400 ms fade itself. It only runs when the clock's level differs from the level before: in a dark room, or by day when entering the clock ends an Auto adjustment. The room was lit and there was no adjustment. Its shape (smoothstep in perceived brightness, a write every 16.7 ms, about 24 writes) is covered by the agent's unit tests and the screensaver e2e.
- **Way back:** lazy unmount of both bind mounts, both processes restarted. The running binaries' checksums matched `/usr/bin` again, `/tmp` was cleaned, Presence sensitivity was back at 100, and the brightness settings were unchanged.

## 2026-12-13 – panel 2: screensaver backlight fade cost and the clock's own light (#327, PR #328, 2026.12.1.dev85)

From RAM, two unattended runs of about 2 min under the panel lock, in gaps of the presence night traces: the agent and the UI built from `200d4eaa` (the patch of PR #328's head `941bb5e6` before its rebase; by day the clock at 70 % of the duty to wake to) were bind-mounted over the stock ones and restarted, with Auto brightness off at 100 % (duty 1666) and a temporary screensaver file (Clock after 30 s, Wake on presence off, so presence could not hold the timer; Presence sensitivity was not touched). A tool on the panel read `actual_brightness` every 0.5 ms, the light sensor once a second, the UI state on `ui.sock` (where it also sent the `wake` lines), and the CPU ticks of `udevd`, the agent and the UI from `/proc` every 100 ms (100 ticks a second per core, 4 cores); `udevadm monitor --kernel --subsystem-match=backlight` counted the uevents. The agent's restart makes the dark-room fact false for its first minute, so the clock came first by day.
- **Fades on the panel:** entering the clock by day faded 1666 → 1166 (70 %) in 22 steps over 400 ms; every wake from the clock faded back to 1666 in 22 steps; a clock entered in a dark room faded 1666 → 17 (the Auto minimum, 1 %) in 22 steps. When the room became dark during the clock, the Auto ramp took 1166 → 17 in 105 writes (104 steps of 11 and one of 5) over 1.9 s. Each write gave one `change` uevent (44 in run 1, 193 in run 2).
- **Cost of the uevents:** `udevd` used 30 ticks for 193 uevents, about 1.5 ms per write: 2–3 ticks per 400 ms fade (5–8 % of one core while it runs, under 2 % of the system) and 14 ticks for the 1.9 s ramp at 60 writes a second (about 7 % of one core), none in quiet windows. The agent ran at about 10 % of one core with the panel's wake word on and at about 16 % during the ramp; during a 400 ms fade its rise was within the noise. The whole system was 17–22 % busy when quiet and 24–27 % in the windows around a fade.
- **Frames during the fades:** all three clock fade-ins missed no frame (23–24 steps, the longest 8–9 ms, the longest gap 16 ms), with the backlight fading at the same time. The three hides with a backlight fade had the longest gaps 49, 33 and 49 ms (one or two missed frames while the browser draws its first frames); the two hides of 2026-12-12 without a backlight fade had 33 ms. Too few to tell whether `udevd` adds to the hide, so the backlight still writes once a frame.
- **The clock's own light at night:** in run 1 (01:53) the room read 6.3–6.7 lx, and the reading did not change between the dashboard at 100 %, the clock at 70 % and the wake (within 0.2 lx). In run 2 (02:59) the room was dark: the sensor read 0 counts (below 0.1 lx) with the dashboard at 100 % and with the clock at 70 % alike, the dark-room fact came after its minute, and the clock went to the Auto minimum. So with Auto off at 100 % the clock still dims at night: within its 0.1 lx resolution the sensor does not see the panel's own backlight.
- **Not done:** a Display off from `ui.sock` during the clock is ignored (the clock holds the screen), so the sensor with the backlight off was not read; at 0 counts in the dark it was not needed.
- **Way back:** each run restored itself and checked it: bind mounts removed, the test processes killed, the stock agent and UI restarted (checksums of `/proc/<pid>/exe`), `/data/wallview/brightness` copied back (Auto on, minimum 1, maximum 100), the screensaver file and `/tmp/ss2` removed. Two earlier attempts at 00:46 and 00:48 aborted before the clock (the copied UI was mode 700, so the kiosk could not start it as its user, then the kiosk's restart back-off) and restored the same way.

## 2026-12-12 – panel 2: Presence latency and false triggers (#319, PR #320, 2026.12.1.dev85)

Test agents from PR #320 bind-mounted over `/usr/bin/wallview-agent` from `/tmp` under the panel lock; nothing installed, no reboot. Numbers and method in [home-assistant.md](home-assistant.md#sensor-timing) (Sensor timing, Presence latency, False triggers).

- **Sensor cycle:** a 1 ms sampler over `in_proximity_raw` and `in_illuminance_raw` for each `in_illuminance_integration_time`: the cycle is 13.3 ms + 25.7 ms × 2ⁿ, capped at n = 6; 0.189440 gave 1656 ms, 0.001480 gives 219 ms.
- **Latency without a person:** a file bind-mounted over `in_proximity_raw`, a tool writing a high value and timing the backlight, the `ui.sock` push and Home Assistant's `last_changed`, Screensaver Clock with a 30 s delay; for the image's agent, for the agent without confirmation and for the final agent (500 ms confirmation).
- **Rest traces:** three 10-minute traces of the real sensor with nobody in front, replayed offline through the detector at sensitivities 50–100 %. The first trace showed Presence stuck on for 10 minutes after a single low reading (fixed by the 0.5 s baseline drop); switching from the fake file back to the real sensor, 77 counts higher, also kept Presence on for 624 s (the hold while near, then the 10-minute release), an artefact of the method.
- **Way back:** mounts removed, stock agent restarted by the S60 loop (same SHA-256 as the image's), `in_illuminance_integration_time` back to 0.189440, Screensaver delay back to 120 s and `/data/wallview/screensaver` removed (it was absent before), `/tmp/presence` removed. During the integration-time sweep auto brightness read wrong lux for a few minutes and dimmed the screen.
- **Night rest traces (2026-12-12 23:46 to 2026-12-13 06:19):** six blocks of 50 min at 0.001480 s plus 10 min at 0.000741 s with nobody in front, test agent from PR head f4a45788 bind-mounted from `/tmp` under the panel lock; four blocks were skipped while other threads held the lock. About 1 glitch per hour, at most +12 counts, no link to Wi-Fi; baseline 939 to 946; calibration noise 7, 3, 5, 4, 3, 3. Replay at 50 %: no false detection in 6.5 h with confirmation of at least 460 ms; 75 %: 4; 100 %: 5, all in the evening. The confirmation became 480 ms and the calibration 50 readings with a trimmed spread. Numbers in [home-assistant.md](home-assistant.md#false-triggers).
- **Way back (night traces):** each block restored itself: stock agent, `in_illuminance_integration_time` 0.189440, `in_proximity_integration_time` 0.011840, lock released.

## 2026-12-13 – panel 2: voice in a room with a calibrated talker (#334)

An empty home, the development panel under the lock, Voice assistant Off, Sound sensor Off, Echo cancellation off, the stock agent running. A Mac next to the panel played "Okay Nabu" phrases at calibrated levels; the panel's PDM microphones (4 channels, `S32_LE`, 16 kHz) and, with the panel's own music, the codec loopback (`Pro`, channel 0) were recorded and scored offline with `wake-replay` and `aec-replay` built from `main` cfcb1d80. Method and scripts: [voice-calibration.md](voice-calibration.md).

- **Calibration:** the Mac at volume 90 gave `gain_db` −28.4 dB (microphone level minus digital level); talker at the microphone 0.3 m −48, 1 m −58, 3 m −68, 5 m −74 dBFS active RMS. The Mac is a dull talker: 7 / 10 / 16 dB under the source clips at 1–2 / 2–4 / 4–6 kHz (relative to 200–500 Hz) and only about 6 dB above the microphone's floor at 4–6 kHz, which makes the rates below pessimistic. A level-only talker next to the panel has no reverberation and no off-axis speech, which makes the far distances optimistic (3 m fell from 27 to 13 of 46 in the reverberant room of voice-assistant.md). The numbers only compare builds and settings.
- **Quiet room, hits of 46 phrases (0.3 / 1 / 3 / 5 m):** cutoff 0.69 with the wake chain at +24 dB 43 / 34 / 23 / 14; at +12 dB 40 / 32 / 20 / 12; cutoff 0.56 at +24 dB 44 / 40 / 29 / 19. No false wake in any block.
- **Over the panel's music** (`Master` 220 and 240, hits of 46 at 0.3 / 1 / 3 m): the microphone as today at 0.69: 1 / 0 / 0 and 0 / 0 / 0; at cutoff 0.10: 9 / 1 / 0 and 1 / 0 / 0. The canceller's linear output at 0.69: 18 / 6 / 1 and 8 / 3 / 0; at 0.50: 25 / 9 / 1 and 14 / 7 / 0; at 0.30: 29 / 16 / 4 and 21 / 11 / 0. The canceller's full output (after the residual suppressor) at 0.69: 15 / 8 / 0 and 3 / 2 / 0; at 0.50: 20 / 11 / 1 and 12 / 3 / 0. No false wake in any row, including cutoff 0.10 on the linear output over about 14 min of loud music.
- **Music against speech:** at the microphone in 200–4000 Hz −51 dBFS at 220 and −43.6 dBFS at 240, against speech at 1 m −57 dBFS, so the detector saw −6 and −13 dB; the canceller took off 8.8 and 11.4 dB (BALANCED, the same with STRONG).
- **Coherence loopback–microphone** in 4 s windows: 0.84–0.87 over 300–4000 Hz. That caps a linear canceller at about 8–10 dB (300–1000 Hz), 5–6 dB (1–2 kHz), 12 dB (2–4 kHz) and 24 dB (4–7 kHz). The loopback leads the microphone by about 50 ms through the speaker's path, which the replay start values include.
- **Sound level (#326), 1.024 s windows, mean of both microphones, 100 Hz high-pass:** room between clips p50 −67.0, max −65.2 dBFS; TV-like sound from the Mac p50 −50.5, max −49.8; babble (4 voices) p50 −52.7, max −51.5. Loudest window per phrase, median: 0.3 m −49.2, 1 m −55.4, 3 m −62.8, 5 m −65.4 dBFS, so at the threshold of −60 dBFS 100 % of the phrases at 0.3 and 1 m, 4 % at 3 m and none at 5 m count. Night floor (`night.py`, 44 s of four silence captures of the nights of 2026-12-07 and 12-12 around 02:00, people asleep, 48 kHz decimated to 16 kHz, sliding windows): p50 −69.3, p95 −68.6, max −68.2, 2.3 dB under the daytime −67.0. The same day, in a capture of 11:23:10–11:43:40 (washer only until 11:33:27, then washer and vacuum), the loudest window was −60.2 dBFS (washer only; the agent rounds to whole dB, so it reached −60 once in 602 windows) and −61.6 with the vacuum. The TV-like level of −50.5 dBFS is the level the Mac's audio was set to for a normal TV, not a measured TV (the one recording with the real TV read −68 dBFS). Decision: a TV on in an empty home counts as presence with the defaults (a running TV is a strong sign someone is home, and sound alone cannot tell it from people); excluding it through the media player state would be an optional switch, not implemented.
- **Wake word over TV-like sound and babble** (`b4`, `b5`, about 5 dB over the speech at 1 m): 0 of 46 at 1, 3 and 5 m at cutoff 0.69 for +12 and +24 dB; down to cutoff 0.40 the best was 1 of 46 at 1 m; no false wake. Offline mixes of that noise into the clean phrases (hits at 0.69, 0.3 / 1 / 3 / 5 m): TV-like at −10 dB 30 / 14 / 0 / 0, at −20 dB 42 / 25 / 9 / 1, at −30 dB 42 / 33 / 18 / 7; babble at −10 dB 33 / 3 / 0 / 0, at −20 dB 40 / 25 / 3 / 0, at −30 dB 42 / 33 / 15 / 6; the quiet room 43 / 34 / 23 / 14.
- **End of speech** (Home Assistant 2026.12.2 segmenter with pymicro-vad 1.0.1, Finished speaking Default, 8 Czech commands at 1 m, seconds from the end of the words): quiet 1.11–1.37 (median 1.32); with the TV-like audio about 5 dB over the speech at 1 m (200–4000 Hz −52.5 against −56.9 dBFS) 0.80–2.15, one stop 0.01 s early and one command that did not end within 8 s.
- **Latency of a short local command** (RAM-only agent of #339, Button only, Finished speaking Default, a Czech command from `input.raw` with the 0.448 s cue lead subtracted), end of speech to first audio: 2892, 2097, 2070 ms, and 1550 ms with the answer cached. End of speech to the panel's `speech_end` 1.18–1.32 s (offline segmenter 1.26–1.32 s); STT 350–434 ms; intent 3–59 ms; TTS 332–1103 ms uncached, 2 ms cached.
- **Ultrasound** (recording at 48 kHz, 6 s silence, a 16–24 kHz sweep and a 20 kHz tone at `Master` 220, washer running): the speaker-to-microphone path passes 16–24 kHz within about 6 dB on channel 2 (channel 3 5–11 dB lower); the tone read −46.8 dBFS on channel 2 with 30–43 dB of narrowband headroom, 17 dB against the worst bursts of the room (narrow tones near 18.3, 19.8 and 21.5 kHz, source unknown). Not tested: motion or Doppler, ambient ultrasound without the washer, a 48 kHz capture in the agent, the effect on the wake word and the media path, CPU, audibility for children and pets.
- **Way back:** the panel's music stopped, Voice assistant, the panel's volume and media as before, the stock agent running again (the latency run used the RAM-only bind mount of #339, removed afterwards), the lock released; the Mac's volume and the HTTP server's process are restored by the steps in [voice-calibration.md](voice-calibration.md#7-way-back).
- **Not done:** a real voice, a real TV (Home Assistant could not stream to the TVs, so the Mac played TV-like audio), a robot vacuum passing the panel, a quiet floor over a night, the 24 h wake count (#340) and the canceller's CPU on the panel; the linear scoring used an `aec-replay` with a local `--linear` patch that is not in the repository.

## 2026-12-14 – panel 2: radio images flashed by the agent: Thread RCP, router guard report, Zigbee router and back (2026.12.1.dev118)

A test agent built from main `10eb701d` (release, `radio-test-pins`, the two router images pinned) and one image directory per step, bind-mounted from `/tmp` over `/usr/bin/wallview-agent` and `/usr/share/wallview/radio` under the panel lock; nothing installed, no reboot, power not switched. `radio-thread-preview` and `radio-router-preview` were created for the run. Every flash was done by the agent, started with the Radio mode select and Apply radio mode in Home Assistant; these are the first flashes by the agent itself on a panel. Images: NCP 9.1.1.2 (`fabb71d0…`) and RCP (`4d45f7de…`) from the OS, router guard report (`0d74e377…`) and router (`673ebfa3…`) from radio-firmware run 49267120054 on the same commit.

- **NCP to RCP (Thread):** 21 s. `otbr-agent` ran as a child of the agent, its REST API only on `/run/wallview/otbr-rest/rest.sock` (directory 0700), node state `disabled` (no Thread network was formed). It had no TCP listener; the agent's proxy on port 8081 closed a connection from the Mac at once. Through `S40wallview-network restart` the `otbr-agent` process, the interface indexes of `wlan0` and `wpan0` and the link-local address of `wlan0` stayed. No Wi-Fi reset was run.
- **Router guard report, from the running RCP:** 40 s to the guard line `wallview-guard family=80 swcapa0=00111112 swcapa1=00000007 boots=0`, so RFMCUEN (`swcapa1` bit 0) and the Zigbee level bit (`swcapa0` bit 1) are set. The image entered the bootloader, and the agent did not retry it but installed the RCP again by itself in 15 s.
- **Router:** 42 s for upload and start; `Zigbee router 9.1.1 GA build 0`, Zigbee network `Not joined`, running with no restart. One guard line was logged, `boots=1`. By the rule of the run this means that `router_nvram_reset` erased NVM3 and restarted the router once, and that the counter survived that reset; no line of the first boot was logged and the erase was not read back. The agent sent no CLI `reset`, and no EUI64 appeared in its log.
- **One CLI `reset` by hand** (Radio mode Off, no process holding `/dev/ttyS5`, more than 70 s after the guard line): exactly one guard line, `boots=1`, with the same values, then `Reset info: 0x06 ( SW)`, and no bootloader banner. The counter survives the Gecko bootloader and a CLI reset counts. A second `boots=1` also implies that the counter was cleared after 60 s of the earlier run.
- **Join without Permit join:** `Join failed: 0x18`.
- **Router to NCP:** 38 s, through the CLI's `bootloader reboot`; EmberZNet 9.1.1.2 (EZSP 19), bridge on 6638.
- **Found:** Last error after the guard fallback was longer than the 255 characters of a Home Assistant state, so Home Assistant showed `unknown` (fix: #402). The router CLI reports `9.1.1 GA build 0`, while the agent's simulator and e2e test use `9.1.1.2 GA`.
- **Way back:** Radio mode Off, preview files removed, bind mounts removed (the agent's mount was busy while it ran: `umount -l`, then a restart), stock agent running again with the SHA-256 recorded before the run, `/tmp/radio` deleted. The radio ends on the NCP it started with.
- **Not tested:** watchdog, lockup and fault resets; a check of its own that the guard's counter clears 60 s after start; the data erase of `router_nvram_reset` in a run whose stored data is known to hold a network; a join, leave or any traffic in a Zigbee network; a Thread network. `ROUTER_PROVEN` and `THREAD_PROVEN` stay false.

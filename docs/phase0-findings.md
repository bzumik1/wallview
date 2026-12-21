# Phase 0 findings – NSPanel Pro 86 (Gen1)

Collected on 2026-11-11 from the development unit. Most of the survey was done offline from a full eMMC backup instead of the running Android, because ADB could not be enabled on this firmware.

## Unit identification

| Item | Value |
|---|---|
| Board | `NSPanel Pro 86 Main V1.0`, dated 2022-09-30 |
| Internal USB | micro-USB OTG port on the board (answers the plan's open question about the connector type) |
| USB IDs | Android: `2207:0001` "px30_evb"; Loader (rockusb): `2207:330d` "USB download gadget" |
| SoC | Rockchip PX30 (chip info `PX30`, `ro.board.platform=rk3326`) |
| eMMC | Samsung KLM8G1GETF, 7456 MB, 15 269 888 sectors |
| Zigbee/Thread module | `SM-044 V1.1` (EFR32MG21) |
| Touch controller | Hynitron `CST226SE` (on the back side of the main board) |
| PMIC | Rockchip RK809 (back side) |

## Original firmware

| Property | Value |
|---|---|
| Android | 8.1.0, SDK 27 |
| Build type | **userdebug, test-keys** (`adb root` works once ADB is enabled) |
| `ro.build.display.id` | 4.9.5 (same number the eWeLink app shows as "V4.9") |
| `ro.product.version` | `NSPanel86P_1.6.5` |
| Build date | 2026-10-10 |
| Fingerprint | `rockchip/px30_evb/px30_evb:8.1.0/OPM8.190605.003/140237:userdebug/test-keys` |
| U-Boot | Rockchip next-dev 2017.09, built 2026-10-10 |

ADB is disabled. The eWeLink "tap Device ID 8×" developer mode trick does not work on this firmware. The power-cycle recovery trick was not caught in time by hand.

A second unit (bought 2026-11-25) had older firmware:

| Property | Unit 1 | Unit 2 |
|---|---|---|
| `ro.product.version` | `NSPanel86P_1.6.5` | `NSPanel86P_1.4.1` |
| Vendor build date | 2026-10-10 | 2024-12-09 |
| U-Boot build | 2026-10-10 | 2024-12-09 (different binary, same features) |
| `resource` (vendor DTB), `trust` | – | byte-identical to unit 1 |
| eMMC, GPT | Samsung 8 GB | identical |

## Partition table (GPT)

| Partition | Start LBA | Sectors | Size |
|---|---|---|---|
| uboot | 16384 | 8192 | 4 MB |
| trust | 24576 | 8192 | 4 MB |
| misc | 32768 | 8192 | 4 MB |
| resource | 40960 | 32768 | 16 MB |
| kernel | 73728 | 65536 | 32 MB |
| boot | 139264 | 65536 | 32 MB |
| recovery | 204800 | 131072 | 64 MB |
| backup | 335872 | 229376 | 112 MB |
| security | 565248 | 8192 | 4 MB |
| cache | 573440 | 786432 | 384 MB |
| system | 1359872 | 3145728 | 1536 MB |
| metadata | 4505600 | 32768 | 16 MB |
| vendor | 4538368 | 786432 | 384 MB |
| oem | 5324800 | 524288 | 256 MB |
| frp | 5849088 | 1024 | 0.5 MB |
| smatek | 5850112 | 32768 | 16 MB |
| keypart | 5882880 | 512 | 0.25 MB |
| STSN | 5883392 | 512 | 0.25 MB |
| stback | 5883904 | 2097152 | 1024 MB |
| userdata | 7981056 | 7288799 | 3559 MB |

On this unit `smatek`, `STSN` and `misc` were all zeros at the time of the backup.

## eMMC backup

- Taken in Loader mode (hold the BOOT button while plugging in USB) with `rkdeveloptool rl 0 15269888`.
- 7 818 182 656 bytes, valid GPT header.
- SHA-256 `a936aafac642aab3e205769ac7d6762e386f8f516fb8d9d4581393470a418405`.
- Two verified copies (local disk and NAS). The image itself is never committed to this repository.

## Vendor device tree

Extracted from the `resource` partition (also embedded in `boot`) and decompiled: [reference/vendor/px30-evb-ddr3-v10-nspanel-pro-86-vendor.dts](../reference/vendor/px30-evb-ddr3-v10-nspanel-pro-86-vendor.dts).

- Model `Rockchip PX30 evb ddr3 board`, compatible `rockchip,px30-evb-ddr3-v10`.
- Touch: both `cst226se@5a` (`HYN,CST226SE`) and `cst226@1a` (`HYN,CST226`) are declared, 480×480, with IRQ and wake GPIO.
- Light/proximity: `ls_stk3x3x` / `ps_stk3x3x` (plus `stk3a5x` variants).
- `smatek@3C` (`smatek,tp`): only `compatible`, `reg` and `status`, no IRQ and no GPIO → passive I2C device, not critical for a basic kiosk.
- Wi-Fi: `wifi_chip_type = "RTL8723DS"`.
- Debug console: `fiq-debugger` on UART2 (`uart2m0` pins GPIO1_D2/D3), 1 500 000 baud.
- BOOT button: `adc-keys` on SARADC channel 2. The "volume up" key (press threshold 17 000 µV, key-up 1 800 000 µV) is what U-Boot treats as the download key.
- Wi-Fi power: `mmc-pwrseq-simple` with `reset-gpios = GPIO0_A2` active low (same as mainline `px30-evb`), SDIO controller `ff380000`, host wake GPIO0_A5. RK809 clkout2 is assigned to Bluetooth.

### Buses and peripherals (verified on the running mainline kernel)

| Bus | Address / port | Device | Mainline |
|---|---|---|---|
| I2C0 | 0x20 | RK809 PMIC + codec | `rk808`, `rk817` codec |
| I2C1 | 0x5a | Hynitron CST226SE touch controller (IRQ GPIO0_B5, reset GPIO0_B4 active low) | `hynitron_cstxxx` + our patch |
| I2C2 | 0x47 | Sensortek light/proximity, chip id 0x5f (IRQ GPIO3_C0) | `stk3310` |
| I2C2 | 0x3c, 0x3d | `smatek` device (vendor node `smatek,tp`), unknown | – |
| UART1 (`ttyS1`) | H5, RTS/CTS | RTL8723DS Bluetooth (enable GPIO0_C1, device wake GPIO0_A1, host wake GPIO0_B2, 32 kHz from RK809 clkout2) | `hci_uart` H5 + `btrtl`, firmware from linux-firmware (the vendor partition holds the vendor's own files) |
| UART5 (`ttyS5`) | 115200, no RTS/CTS | Zigbee SM-044 (EFR32MG21), EZSP NCP | – |
| UART2 | 1500000 | debug console | – |
| SDIO | – | RTL8723DS Wi-Fi | `rtw88_8723ds` |
| I2S1 + PDM | – | RK809 codec: speaker, ADC as speaker loopback; PDM: two MEMS microphones (#164) | `rk817` codec, `rockchip_pdm` |

### Display (ST7701S over DSI)

- `simple-panel-dsi`, 2 lanes, `dsi,format = 0` (RGB888), `dsi,flags = 0x803`.
- Pixel clock 16 MHz, 480×480, h: front porch 12 / sync 10 / back porch 15, v: front porch 12 / sync 8 / back porch 15.
- Physical size 72 × 70 mm.
- The full `panel-init-sequence` (ST7701 command 2 `ff 77 01 …`) is in the vendor DTS. It is sent unchanged by our driver `panel-itead-nspanel-pro` (`kernel/patches/`); the parametric `panel-sitronix-st7701` driver cannot reproduce several of its values.
- Power: `vcc3v3_lcd` (RK809 SWITCH_REG2). Reset: GPIO3_A0, active low. Delays: prepare 20 ms, reset 20 ms, init 20 ms, enable 40 ms.
- Mainline needs `MIPI_DSI_CLOCK_NON_CONTINUOUS` (flags `0x803` in the vendor DTS would mean continuous clock); with a continuous HS clock the panel stays black.

### RK809 regulators vs mainline `px30-evb.dts`

| Regulator | Vendor (this panel) | Mainline px30-evb |
|---|---|---|
| DCDC1 vdd_logic | 1.10–1.35 V | 0.95–1.35 V |
| DCDC2 vdd_arm | 0.95–1.35 V | same |
| DCDC4 vcc_3v0 | 3.0 V | same |
| DCDC5 vcc3v3_sys | 3.3 V | same |
| LDO1 vcc_1v0 | 1.0 V | same |
| LDO2 vcc1v8_soc | 1.8 V | same |
| LDO3 vcc1v0_soc | 1.0 V | same |
| LDO4 vcc3v0_pmu | 3.0 V | same |
| LDO5 vccio_sd | 1.8–3.3 V | same |
| LDO6 vcc_sd | 3.3 V | same |
| **LDO7 vcc2v8_dvp** | **3.3 V** | 2.8 V |
| LDO8 vcc1v8_dvp | 1.8 V | same |
| **LDO9 vdd1v5_dvp** | **3.0 V** | 1.5 V |

Using `px30-evb.dts` unchanged would reprogram LDO7 and LDO9. Our board DTS uses the vendor values.

IO domains (vendor): vccio1 = vcc1v8_soc, vccio2 = vccio_sd, vccio3 = vcc_3v0, vccio4 = vcc3v0_pmu, vccio5 = vcc_3v0, pmuio1/2 = vcc3v0_pmu. vccio6 is not set.

## Vendor U-Boot behaviour

Important for anything we boot through the vendor bootloader:

The binary corresponds roughly to Rockchip `next-dev` from mid-2018. Findings below were checked against the disassembly of the unit 2 binary and the matching sources.

- **"Using kernel dtb":** in `board_init` U-Boot loads the device tree from the image selected by the boot mode known at that point (`misc` BCB or the reboot-mode register): `boot` normally, `recovery` when the BCB or register says so. It then probes its own drivers from that DTB. U-Boot's built-in DTB has no keys and no USB PHY.
- **BOOT button** (`setup_download_mode` in `board_late_init`, i.e. after the DTB was chosen): `key_read(KEY_VOLUMEUP)` via `adc-keys` on SARADC channel 2. If pressed, `rockchip_u2phy_vbus_detect()` decides:
  - PC (SDP or CDP) → `download` command → rockusb (Loader mode),
  - no PC (charger/DCP, floating data lines) → `reboot_mode=recovery` for this boot only.
- The `rockchip_usb2phy` driver only matches `rockchip,rk3128/rk3308/rk3328/rv1108-usb2phy`. A DTB with only `rockchip,px30-usb2phy` makes VBUS detection fail, so BOOT always means recovery. `board_usb_init()` needs a `snps,dwc2` node with `dr_mode = "otg"`.
- The SARADC device is looked up by name prefix `saradc`, so the node must be called `saradc@…` with compatible `rockchip,rk3399-saradc` (as in mainline). Key thresholds are converted with a fixed 1.8 V reference.
- **Boot mode sources**, highest priority first: reboot-mode register in PMU GRF `0xff010200` (`0x5242C303` = recovery; cleared by U-Boot after reading, lost on power cycle), BOOT key, `misc` BCB (offset 0 or 16 KiB; `boot-recovery` → `recovery`, `bootonce-bootloader` → rockusb). U-Boot never clears the BCB itself.
- **Vendor reboot counter:** U-Boot reads vendor storage item 15 (`user_reboot_count`); if its low 16 bits equal 5 it forces recovery and sets `smatekrepair=1` on every boot. Android maintains this counter.
- **Resource offsets are cached:** the `RSCE` file list is read once (from `boot` or `recovery`, whichever was chosen in `board_init`). The kernel FDT is then taken from the image being booted at the block offset of `rk-kernel.dtb` from that list. Stock `boot` and `recovery` both have `rk-kernel.dtb` at block 13, so our images use block 13 too.
- **U-Boot on a mainline DTB hangs** (tested 2026-11-25, see the [test log](test-log.md)). The image U-Boot selects (BCB in `misc` or reboot-mode register) must therefore carry the vendor DTB in its `RSCE` resource. Our images do, and load the mainline DTB themselves in a second stage (see the [bring-up guide](bring-up-guide.md#two-stage-boot)); with that layout U-Boot selecting `recovery` by itself was tested successfully.
- Android's `install-recovery.sh` restores the stock `recovery` from `boot` at every Android boot if it does not match.
- No Android Verified Boot (no `avb`/`vbmeta`); boot images are not signature-checked. The boot image `id` hash is not verified either.
- `bootdelay=0`, but the "Hit any key to stop autoboot" path exists → a key on the UART console should stop it.
- Boot image layout: header v0, page 2048, raw arm64 `Image`, gzip ramdisk, second stage = `RSCE` resource image with `rk-kernel.dtb` and BMP logos. Resource entry format: tag `ENTR`, name (256 bytes), then block offset and size (both u32) at byte 260.

## Tools

- `adb` from Android platform-tools (Homebrew cask).
- `rkdeveloptool` 1.32 built from source (not packaged in Homebrew).
- MaskROM loader `px30_loader_v2.12.135.bin` built from `rkbin` (`PX30MINIALL.ini`) with the official `boot_merger` (x86-64, run under `qemu-x86_64-static` in the arm64 VM). `rkdeveloptool pack` is not usable for PX30: it does not support `RC4_OFF` and numbers loaders from 0.

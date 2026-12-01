# Mainline U-Boot: analysis and safe test plan

Status 2026-12-01: analysis only. Nothing in this document has been run on a panel; every statement about the panel's firmware comes from the panel 2 eMMC backup, read offline. Sources: U-Boot v2026.10, TF-A v2.15 and rkbin (2026-06-26) in the build VM, the vendor `idbloader`, `uboot` and `trust` areas of panel 2, and the documents linked below.

Read first: [phase 0 findings](phase0-findings.md#vendor-u-boot-behaviour), [incident 2026-11-11](incident-2026-11-11-recovery-boot.md), [bring-up guide](bring-up-guide.md), [WallView OS](wallview-os.md), [test log](test-log.md), [board notes](board-nspanel-pro-86.md).

## Summary

- **Feasible.** Mainline U-Boot supports the PX30 (TPL, SPL, binman, rockusb, fastboot, bootcount, Android A/B, FIT, EROFS). The target chain is BootROM → TPL (DRAM init) → SPL → BL31 → U-Boot proper → slot kernel with our device tree. The loader stage, `kexec` and the vendor device tree disappear.
- **MaskROM is reachable by software, today.** The boot mode register (PMU GRF `0xff010200`) value `BOOT_BROM_DOWNLOAD` (`0xEF08A53C`) makes the vendor DDR blob on the panel, the current rkbin DDR blob and the mainline TPL return to the BootROM in download mode. The vendor U-Boot writes this value in Loader mode on `rkdeveloptool rd 3`. Not tested on the panel yet; it is step 1 of the plan and writes nothing.
- **With MaskROM, the whole mainline chain can be booted from RAM over USB** (`rkdeveloptool db`), without writing the eMMC. Only the final install writes the bootloader area.
- **DRAM at 666 MHz needs a Rockchip BL31.** rkbin has only a 333 MHz DDR blob for the PX30 and its frequency cannot be patched; upstream TF-A has no DRAM frequency calls. The rkbin BL31 v1.37 has them, but whether it matches kernel patch `0005` is unknown until tested.
- **No boot logo from U-Boot at first.** U-Boot lacks a PX30 VOP, PX30 DSI host glue and an ST7701 panel driver. The kernel splash stays; a U-Boot logo is a separate job of one to two weeks.
- **Recommendation:** steps 1 to 4 (no eMMC write) now; decide on the bootloader write after the RAM boot results. Buy the USB-UART adapter: it makes the bring-up much safer and is the only chance to rescue panel 1, which would then be the first unit to get a mainline bootloader written.

## How the panel boots today

`BootROM → idbloader (vendor DDR blob + miniloader) → vendor U-Boot 2017.09 (uboot) + vendor BL31 (trust) → BCB boot-recovery → recovery = loader (our kernel, initramfs, vendor DTB) → WALLVIEW-TRIES → kexec into primary or golden with our DTB`.

Boot area of the eMMC (panel 2 backup):

| Sectors | Content |
|---|---|
| 0–6 | protective MBR and GPT |
| 64–358 | ID block copy 1: header (RC4), DDR blob "DDR Version 1.10 20181114", miniloader built 6 Mar 2019 |
| 1088, 2112, 3136, 4160 (+294 each) | ID block copies 2–5, identical |
| 4455–7167 | empty |
| 7168–7679 | Rockchip vendor storage (four 64 KiB copies; per-device data, the vendor reboot counter) |
| 7680–16383 | empty |
| 16384 (`uboot`, 4 MiB) | vendor U-Boot 2017.09 in Rockchip `LOADER` format, four 1 MiB copies |
| 24576 (`trust`, 4 MiB) | `BL3X` trust image: BL31 "v1.3(debug):1b8f3f9" built 6 Jul 2018, BL32 (OP-TEE, load address `0x08400000`, the hole in our `/memory` node) |

Consequences of the vendor chain that a mainline chain changes: reboot to SSH takes about 34 s, of which about 19 s are vendor U-Boot plus loader (the split between the two was never measured); the loader running our kernel on the vendor DT froze the TSADC (issue #31, patches `0006`/`0007`); the vendor BL31 leaves `CRU_GLB_RST_CON` at 0 (fixed by `initramfs/init`); DRAM starts at 333 MHz and patch `0005` switches it to 666 MHz through vendor BL31 calls; `vdd_logic` reaches 1.1 V because the loader applies the vendor DT minimum.

## 1. Upstream support

### U-Boot v2026.10

- SoC `ROCKCHIP_PX30` (selects SPL and TPL). Boards: `evb-px30`, `firefly-px30`, `odroid-go2` (RK3326: Go2, Go2 v1.1, Go3), Engicam PX30.Core (three configurations), Theobroma `ringneck-px30`.
- **TPL:** open source DRAM init `drivers/ram/rockchip/sdram_px30.c`, parameter sets for 333 MHz only (DDR3 by default, DDR4, LPDDR2 or LPDDR3 by config, one type per build). The generic `ROCKCHIP_EXTERNAL_TPL` with `ROCKCHIP_TPL=<rkbin DDR blob>` puts a Rockchip DDR blob in its place; it is not implied for the PX30 and must be tried.
- **binman** builds `idbloader.img`, `u-boot.itb` (SPL FIT: BL31 segments, U-Boot, DTB) and `u-boot-rockchip.bin`. Default raw layout: ID block at sector 64, `u-boot.itb` at sector 16384 (`SYS_MMCSD_RAW_MODE_U_BOOT_SECTOR` 0x4000, the start of the vendor `uboot` partition), environment at byte 0x3f8000 (sector 8128, in the empty gap). With `board/rockchip/rockchip-ramboot.config` it also builds `u-boot-rockchip-usb471.bin` (TPL or the external DDR blob) and `u-boot-rockchip-usb472.bin` (SPL + FIT) for a MaskROM USB boot; the SPL then loads the FIT from RAM when the BootROM boot source is USB (`spl-boot-order.c`).
- **Present:** rockusb (`CMD_ROCKUSB`, used by `odroid-go2`), fastboot (with `oem run`), USB mass storage, a CDC ACM gadget console (`USB_FUNCTION_ACM`, a U-Boot console over the micro-USB cable), `BOOTCOUNT_LIMIT` with `altbootcmd` (generic, syscon, environment and file backends), Android A/B (`ab_select`), Android boot images, FIT with signatures, bootstd (extlinux, EFI), EROFS, the DesignWare watchdog, RK8xx PMIC and regulators (including `regulator-init-microvolt`), SARADC (`rockchip,rk3399-saradc`, the PX30 fallback compatible), `adc-keys` buttons, DWC2 gadget.
- **USB PHY:** the U-Boot `phy-rockchip-inno-usb2` driver has no `rockchip,px30-usb2phy`, but our device tree already lists `rockchip,rk3328-usb2phy` as fallback (Linux drives the PX30 PHY with the RK3328 configuration too).
- **Display:** the PX30 DSI D-PHY (`rockchip,px30-dsi-dphy`) is supported; the VOP driver knows RK3288/RK3328/RK3399 only, the DW MIPI DSI Rockchip glue RK3399/RK3568 only, and there is no ST7701 panel driver.
- **Device trees** come from Linux (`OF_UPSTREAM`); an upstream U-Boot board needs the board DTS in Linux first. Locally we can build with our own DTS and a `-u-boot.dtsi`.
- **Download key:** `rockchip_dnl_key_pressed()` is weak and by default reads SARADC channel 1; our BOOT key is channel 2, so the board overrides it (as `evb_rk3308` does). The mainline rockusb `K_FW_RESET` handler resets without looking at the subcode, so `rkdeveloptool rd 3` does not enter MaskROM from mainline U-Boot without a small change.

### TF-A v2.15 (`plat/rockchip/px30`)

PSCI (CPU on/off, system suspend), secure configuration and `CRU_GLB_RST_CON` set so that the TSADC and the watchdog trigger the first global reset (what `initramfs/init` now does by hand). `RK_PLAT_SIP_NUM_CALLS` is 0: **no DRAM frequency calls**.

### rkbin (PX30)

| File | Note |
|---|---|
| `px30_ddr_333MHz_v2.12.bin` | the only PX30 DDR blob (DDR3, DDR4, LPDDR2, LPDDR3 detected at run time). `ddrbin_tool` can change UART and 2T for the PX30, not the frequency |
| `px30_bl31_v1.37.elf` | built 2026-06-24 from Rockchip's TF-A v2.3 fork; DDR frequency handlers (`ddr_dfs_init`, `ddr_set_rate_handler`); release note: "Fix DDR frequency scaling issues … occasionally causes kernel panic"; boots without OP-TEE ("No OPTEE provided by BL2") |
| `px30_bl32_v2.21.bin` | OP-TEE; not needed by WallView |
| `px30_miniloader_v1.35.bin`, `px30_usbplug_v1.42.bin` | vendor second stage and the Loader mode helper for `rkdeveloptool db` |

The panel's own blobs are much older: DDR blob 1.10 (2018), BL31 v1.3 (2018).

## 2. DRAM at 666 MHz

The vendor firmware trains the DRAM at 333 MHz and switches later through BL31; rkbin offers nothing else for the PX30. Options:

| BL31 | DRAM | Patch `0005` | Note |
|---|---|---|---|
| upstream TF-A | 333 MHz | `DRAM_GET_VERSION` fails, the driver logs "firmware without DRAM rate support" and does nothing | open source; half the bandwidth (2.1/2.3 GB/s read/write instead of 4.9/4.5, see [performance](performance.md#dram-at-666-mhz-2026-11-27)) |
| rkbin v1.37 | 666 MHz if compatible | unknown | closed; the SIP numbers exist, but the `share_params` layout was taken from the vendor v1.3 (DRAM firmware version 0x105) and may differ; `SIP_SHARE_MEM` must return memory outside System RAM in the new memory map (the patch refuses an overlap); the DFS code may expect state left by the rkbin DDR blob, so use the rkbin blob as TPL with it |
| vendor v1.3 (kept) | 666 MHz, as today | works | only with the "miniloader packaging" (vendor ID block and `trust` kept, mainline U-Boot proper in `uboot`, see section 4) |
| any, open TPL trained at 666 MHz | 666 MHz | not needed | research: `sdram_px30.c` with DDR3-666 timings and the vendor de-skew table (the `ddr_timing` values in patch `0005`); needs a memory stress test; later |

All BL31 variants can be tried in a RAM boot (step 4) without a write.

`vdd_logic`: the vendor table wants at least 1.05 V at 666 MHz and our DT sets 1.1–1.35 V (1.125 V on the running panel). Today the loader stage applies it before the slot kernel runs. When U-Boot boots the slot kernel directly, patch `0005` switches in a `subsys_initcall`, before the RK809 driver probes; **U-Boot must set `vdd_logic` to 1.1 V** (`regulator-init-microvolt` in the U-Boot DT, SPL or proper), and the RAM boot must check it (`regulator status`, and no "vdd_log: Bringing" line in `dmesg`).

`CRU_GLB_RST_CON`: set by upstream TF-A; unknown for rkbin v1.37. The write in `initramfs/init` stays either way.

## 3. Safety net

### Findings from the vendor binaries

- **BootROM contract:** the first stage ("init", TPL or DDR blob) is called by the BootROM; a non-zero return makes the BootROM enter download (MaskROM) mode (`arch/arm/mach-rockchip/bootrom.c`). The BootROM boot source is stored at `0xff0e0010`, 10 meaning USB.
- **Vendor DDR blob 1.10** (panel 2, offset 0x2c of the blob): `if (readl(0xff010200) == 0xEF08A53C && readl(0xff0e0010) != 10) return -1;` → MaskROM. It does not clear the register.
- **rkbin DDR blob v2.12:** the same check (AArch32 code at offset 0x210, constants in the literal pool at 0x308).
- **Mainline TPL:** `save_boot_params()` → `check_back_to_brom_dnl_flag()` clears the register and returns to the BootROM in download mode, before anything else runs.
- **Vendor U-Boot:** the rockusb reset handler writes `0xEF08A53C` for subcode 3 and `BOOT_NORMAL` (`0x5242C300`) otherwise, then resets; this is `rkdeveloptool rd 3`. The `rbrom` command (UART console) does the same.
- **Vendor miniloader:** when loading U-Boot or trust fails it writes `BOOT_NORMAL`, then `0xEF08A53C`, and resets, which should end in MaskROM (from the disassembly; the exact failure conditions are not verified). It also knows `uboot_a/_b` and `trust_a/_b` partition names.
- **The register** survives a warm reset (PSCI through the CRU, watchdog) but not a power cycle or a restart through the RK809 (test log 2026-11-25). Our kernels restart through the RK809 (`system-power-controller`), so a plain `reboot` from Linux clears it.
- **ID block header (PX30, `RK_HEADER_V1`):** magic, RC4 flag, offsets and sizes, no hash of the code. The BootROM cannot detect damaged code behind a valid header.
- Panel 1 runs a different vendor U-Boot build (2026-10-10, "same features"); these offsets were checked on panel 2 only.

### Ways into MaskROM

| Way | Needs | Writes |
|---|---|---|
| BOOT + PC → Loader mode → `rkdeveloptool rd 3` | vendor U-Boot reaches Loader mode (works today) | nothing |
| Linux: `devmem 0xff010200 32 0xEF08A53C`, then a reset that keeps the PMU GRF: let the watchdog expire (kill the watchdog daemon by PID) or `sysrq b` from a `kexec`ed kernel without `system-power-controller` | a running WallView, panel lock | nothing |
| UART: vendor U-Boot prompt → `rbrom` | UART adapter, U-Boot reaching its autoboot check | nothing |
| mainline TPL/SPL: BOOT held at power-on (to be added, see below) | our TPL or SPL intact | nothing |
| BootROM: no valid ID block on the eMMC | nothing (the panel has no SD card or SPI flash in front of the eMMC) | — |

Way out of MaskROM: a power cycle (the register is lost, normal vendor boot), or `rkdeveloptool db <loader>` and `rd`. Until the power cycle every warm reset returns to MaskROM, because the vendor DDR blob does not clear the register.

### Design rules for our own bootloader

1. **The escape comes first.** Mainline TPL already checks the register. If we use the open TPL, it also reads the BOOT key (SARADC channel 2, a few register accesses, before DRAM init) and returns to the BootROM in download mode. With the rkbin DDR blob as TPL the register check is in the blob and the key check goes to the start of the SPL, before any eMMC access. Whether the SPL can return to the BootROM directly is not known; writing the register and resetting works in any case, because the next TPL run sees it.
2. **U-Boot proper:** BOOT key (board `rockchip_dnl_key_pressed()` on channel 2) → MaskROM or rockusb, `rd 3` → MaskROM, rockusb and fastboot for development, ACM console over USB.
3. **Linux:** a `wallview-boot maskrom` that writes the register and resets without the PMIC, for a panel on the desk.
4. **Test the exact binaries first.** The TPL and SPL that get written are byte for byte the ones that were booted from RAM.
5. **Keep the vendor chain behind it during the transition.** Leave `uboot`, `trust` and ID block copies 2–5 untouched and put `u-boot.itb` outside the vendor chain (the empty 4.25 MiB gap at sectors 7680–16383, or the `smatek` partition, 16 MiB, empty on both units). If the BootROM falls back to copy 2 when the header at sector 64 is invalid (to be verified), a broken first copy boots the complete vendor chain and today's WallView.
6. **Transactional first-stage write:** zero the header sector 64, write the body, write the header last. At every moment the BootROM finds either the complete new first stage or an invalid header (fallback to copy 2, or MaskROM).

Remaining hole: a TPL or SPL that passes the BootROM's checks but hangs before its escape check. Rule 4 makes it unlikely; if it happens, only the eMMC clock under the shield remains.

### Invalid or damaged ID block

Rockchip tools write five ID block copies 512 KiB apart because the BootROM tries them in turn; when no valid copy is found on any medium it enters MaskROM (the eMMC test point trick relies on that). An invalid header therefore costs nothing as long as copy 2 or MaskROM is reachable; a valid header with broken code hangs. The fallback order is standard Rockchip behaviour but has not been observed on this panel; step 7 tests it.

### UART

- UART2 m0 (GPIO1_D2 TX, GPIO1_D3 RX), 1 500 000 baud 8N1. These are the SDMMC D0/D1 pins, so the level follows `vccio_sd` (VCCIO2, RK809 LDO5, 1.8–3.3 V in our DT, left where the bootloader put it): 3.0 V on the running panel today, and the pads measured 2.6–2.9 V. Our U-Boot DT must keep `vccio_sd` at 3.0 V so that the console level does not change between stages. A 3.3 V adapter that does 1.5 Mbaud (CH343, FT232R or FT232H, CP2102N; not the original CP2102), with about 1 kΩ in series with the adapter TX, or one with an I/O voltage pin set to 3.0 V. Candidates are pads U6–U9; measure them, then connect GND and the adapter RX first and only listen.
- **What it gives:** the log of every stage (DDR blob, miniloader, BL31, U-Boot, kernel); the vendor U-Boot prompt (`bootdelay=0`, but a key already received still stops autoboot): `rbrom`, `rockusb 0 mmc 0`, `loady` + `go`; mainline TPL/SPL debugging (`DEBUG_UART`), which is otherwise blind; it also shows how the 19 s of vendor U-Boot plus loader split.
- **Panel 1:** BCB `boot-recovery`, `recovery` = the first test image with a minimal mainline DT; the vendor U-Boot hangs on it. The UART shows where. If the vendor U-Boot reaches its autoboot check before it hangs, keys sent during power-up give the prompt: `rbrom` (MaskROM) or `rockusb 0 mmc 0`, then restore `misc` (zeros) and `recovery` from the panel 1 backup. If it hangs earlier, in `board_init` on the mainline DT, nothing on the panel can set the boot mode register and the UART alone does not help. A rescued panel 1 becomes the test unit for every bootloader write.
- For a test station, an adapter control line can drive the BOOT line through a transistor (hands-free Loader mode and MaskROM).

## 4. Testing without writing the bootloader area

| Variant | Tests | Written | Risk | Way back |
|---|---|---|---|---|
| **A. `kexec` into U-Boot proper** from a running WallView (U-Boot built with `LINUX_KERNEL_IMAGE_HEADER` and `POSITION_INDEPENDENT`; a local one-line Kconfig select, Rockchip does not offer it) | U-Boot proper drivers (eMMC, USB gadget, ADC key, regulators, watchdog), boot script, booting a slot kernel directly; runs on the vendor BL31 | nothing | low; the running watchdog (about 21 s) resets the panel if U-Boot does not serve it | watchdog reset or power cycle; panel lock |
| **B. MaskROM RAM boot** of the whole chain: `usb471` + `usb472` packed with `boot_merger` (`CODE471`, `CODE472`, `RC4_OFF`), `rkdeveloptool db` | DRAM init, SPL, BL31 (rkbin or upstream), U-Boot proper, kernel with our DT, DRAM rate, `vdd_logic` | nothing (U-Boot with `ENV_IS_NOWHERE`, no counter writes) | low | power cycle |
| **C. SPL eMMC path:** as B, but `usb472` holds the SPL only and the SPL loads `u-boot.itb` from the eMMC | the SPL's eMMC read (FIFO mode) of BL31 and U-Boot | `u-boot.itb` into the empty gap or `smatek`, which the vendor chain never reads | low | zero the area |
| D. vendor U-Boot chainload: Android boot image with U-Boot proper as kernel | as A | `recovery` (replaces the loader) or `boot` | medium, autoboot breaks | restore the partition |
| E. UART: `loady` + `go` in the vendor U-Boot | as A | nothing | low | power cycle |

A runs on the assembled panel in the wall (result: the slot kernel comes back on Wi-Fi). B and C need the panel on the desk with USB to the Mac. Without UART a RAM boot is observed through the USB device U-Boot presents (rockusb, fastboot, ACM console), the backlight and the kernel coming up on Wi-Fi. D brings nothing over A and is not recommended.

## 5. Boot logo

U-Boot needs three new pieces for the ST7701S over MIPI-DSI: PX30 support in `rk_vop.c` (register layout of the PX30 VOP), a PX30 entry in `dw_mipi_dsi_rockchip.c` (GRF bits), and a panel driver that sends the vendor init sequence (a port of kernel patch `0001`), plus the PWM backlight. One to two weeks with a UART, impractical without one. The gain is small once U-Boot hands over to the kernel within a few seconds: the kernel splash (`wallview-splash`) starts shortly after. Recommendation: fallback first, U-Boot keeps the backlight off (no white flash, no stale image); revisit the U-Boot logo after the chain is installed.

## 6. Installer and OTA

### Installer (phase 9)

- Today the installer writes `recovery`, the slots and `misc` in Loader mode; the bootloader is untouched, and going back to Android is clearing `misc` (Android restores the stock `recovery`).
- With mainline U-Boot the installer writes the bootloader area of every panel, with the transactional order and a read-back. Going back to Android means writing the ID blocks, `uboot`, `trust` and `misc` back from the user's own backup, in MaskROM or Loader mode. Never write another unit's sectors 7168–7679 (vendor storage, per device).
- Units in the field may carry other DRAM: the rkbin DDR blob detects the type, the open TPL is built for one type. One more reason to start with the rkbin blob.
- MaskROM through BOOT at power-on would make the plan's promise "the panel can always be rescued thanks to MaskROM" true for the 86 board, which today it is not.
- Recommendation: the first installer release keeps the vendor chain; mainline U-Boot becomes an optional step after weeks on the development panel (and on panel 1, if rescued).

### OTA and A/B

- Short term nothing changes: the A/B design of the OTA thread runs on top of the loader.
- With mainline U-Boot, slot selection moves from the loader into U-Boot (the boot counter, `wallview.slot=`, the DT); `recovery` and `kexec` disappear. The slot state should therefore be in a form a U-Boot script or board code can read: a fixed `misc` sector as today, or U-Boot's Android A/B (`bootloader_control` at byte 2048 of `misc`). **Not the Android A/B metadata while the vendor U-Boot is in the chain**: it contains A/B code (`androidboot.slot_suffix=`, `slot-successful`) whose reaction to such a block is unknown.
- Signed images fit U-Boot's FIT signature check (verified boot). Slot images could become FIT images (kernel, DTB, initramfs, hashes, signature) instead of an Android boot image with the DT inside the ramdisk.
- U-Boot proper and BL31 can be updated with two `u-boot.itb` copies chosen by the SPL (hash checked); TPL and SPL (about 150 KiB) only over USB.
- `misc` sectors in use: 0–63 BCB, 2044 proven slot and 2045 supervisor counter (issue #50), 2046 `WALLVIEW-TRIES`, 2047 reboot test marker, 2048–8191 logs.

## 7. Effort, benefit, upstream

| Work | Estimate |
|---|---|
| MaskROM checks (steps 1–2) | about an hour of Jakub's time with the panel on the desk |
| Board port: DTS and `-u-boot.dtsi`, defconfig, board file (BOOT key, escape, slot selection), builds | 2–4 days; the build VM needs about 1.5–2 GB free (715 MB now) |
| RAM boot bring-up | 2–5 days without UART, 1–2 with |
| DRAM rate with the rkbin BL31, patch `0005` adapted if needed | 1–3 days |
| SPL eMMC path, install procedure, reviews, install | about a week |
| Soak before the installer uses it | 2 weeks or more |
| U-Boot logo (optional) | 1–2 weeks |

**Benefit:** reboot to SSH from about 34 s to an estimated 18–20 s (TPL, SPL and U-Boot take a few seconds instead of about 19 s for vendor U-Boot plus loader); no loader, `kexec` or vendor DT (no repeat of the issue #31 class, no `/memory` copying, U-Boot works on our DT); TSADC and watchdog first global reset from upstream TF-A; `vdd_logic`, BOOT key and USB defined by our DT; a real MaskROM escape; fastboot, UMS and a USB console for development; the standard path for upstream and distributions.

**Costs:** a closed BL31 if 666 MHz is kept, a one-time bootloader write per panel, U-Boot maintenance.

**Upstream:** a U-Boot board is `configs/<board>_defconfig`, `arch/arm/dts/px30-itead-nspanel-pro-u-boot.dtsi`, a board directory or the generic `evb_px30` board, and a line in `doc/board/rockchip/rockchip.rst`. The DTS comes from Linux, so the Linux board DTS goes first (as the plan says). A TPL/SPL BOOT key escape and the rockusb `rd 3` subcode are generic Rockchip improvements worth sending on their own. Expect months.

**Without any bootloader change**, the loader itself could be made smaller (a kernel and initramfs only for slot selection and `kexec`). That shortens boot by an unmeasured part of the 19 s, keeps the vendor DT path and adds no recoverability.

## 8. Plan

Every step that touches the panel runs under the panel lock with `Start`/`Done` in issue #7. Steps that write the eMMC need Jakub's approval and an independent review before they run.

| Step | What | Writes | Risk | Way back |
|---|---|---|---|---|
| 0 | Build: board config, `rockchip-ramboot.config` images, `boot_merger` package, upstream TF-A and rkbin BL31 variants (VM, needs disk space) | nothing on the panel | none | — |
| 1 | Panel on the desk: BOOT + PC → Loader mode → `rkdeveloptool rd 3` → `rkdeveloptool ld` shows MaskROM | nothing | low: the panel stays in MaskROM until a power cycle | power cycle |
| 2 | In MaskROM: `rkdeveloptool db px30_loader_v2.12.135.bin` (already built), Loader mode through the rkbin usbplug, `rfi`, read sectors 0–16383 and compare with the backup | nothing | low | power cycle |
| 3 | MaskROM RAM boot of mainline (variant B): TPL or rkbin DDR blob, SPL, BL31, U-Boot proper, then the slot kernel with our DT | nothing | low | power cycle |
| 4 | In the RAM boot: DRAM rate with rkbin BL31 v1.37, `vdd_logic`, BOOT key escape in TPL/SPL and U-Boot, `rd 3`; decide the BL31 | nothing | low | power cycle |
| 5 | Optional, on the assembled panel: `kexec` into U-Boot proper (variant A) for driver and boot script work | nothing | low | watchdog reset |
| 6 | SPL eMMC path (variant C) | `u-boot.itb` into the empty gap or `smatek` | low | zero the area |
| 7 | Recovery drill and BootROM fallback: write and read back a test pattern from usbplug Loader mode (outside the boot chain); then zero only the header sector 64 (saved first) and power up: expected boot through ID block copy 2 (vendor chain, WallView) or MaskROM; restore sector 64 | sector 64 (one sector), restored | medium; recoverable only if steps 1–2 worked | MaskROM → `db` → write sector 64 back |
| 8 | UART adapter: find the pads, log a vendor boot, try panel 1 (in parallel, whenever the adapter arrives) | panel 1: `misc`, `recovery` only if the prompt is reached | low | — |
| 9 | Install, on panel 1 first if it was rescued: transactional first-stage write at sector 64 (TPL and SPL from steps 3–4), `u-boot.itb` at the location tested in step 6; vendor `uboot`, `trust` and ID block copies 2–5 kept; slots, loader and `misc` unchanged | ID block copy 1, `u-boot.itb` area | high, mitigated by steps 1–7 | BOOT at power-on → MaskROM → write the saved sectors back; or zero the header at 64 → the vendor chain boots from copy 2 |
| 10 | Soak; then, with the OTA thread, retire the loader, free `recovery`, decide the slot format and the counter location | — | — | — |

What U-Boot must do to replace the loader (step 9): increment `WALLVIEW-TRIES` in `misc` sector 2046 with the same rules (primary for counter 1–2, golden from 3), load kernel, ramdisk and our DT from the chosen slot, pass `wallview.slot=<slot>` and the slot's command line, set `vdd_logic`, never write its environment, and keep the BOOT key escape. Until slots carry the DT in a form U-Boot can read, U-Boot passes its own copy of our DT.

## Open questions

- Does the BootROM fall back to ID block copy 2 on an invalid header at sector 64 (step 7)?
- Is rkbin BL31 v1.37 compatible with patch `0005` and with the mainline SPL hand-over (steps 3–4)?
- Does the SPL return to the BootROM in download mode directly, or only through the register and a reset?
- Where exactly does the vendor U-Boot hang on panel 1 (UART)?
- Does the open TPL (`sdram_px30.c`, DDR3 333 MHz) train this panel's DRAM as reliably as the rkbin blob?

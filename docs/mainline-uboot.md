# Mainline U-Boot: analysis and safe test plan

Status 2026-12-01: analysis only. Nothing in this document has been run on a panel; every statement about the panel's firmware comes from the panel 2 eMMC backup, read offline. Sources: U-Boot v2026.10, TF-A v2.15 and rkbin (2026-06-26) in the build VM, the vendor `idbloader`, `uboot` and `trust` areas of panel 2, and the documents linked below.

Read first: [phase 0 findings](phase0-findings.md#vendor-u-boot-behaviour), [incident 2026-11-11](incident-2026-11-11-recovery-boot.md), [bring-up guide](bring-up-guide.md), [WallView OS](wallview-os.md), [test log](test-log.md), [board notes](board-nspanel-pro-86.md).

## Summary

- **Feasible.** Mainline U-Boot supports the PX30 (TPL, SPL, binman, rockusb, fastboot, bootcount, Android A/B, FIT, EROFS). The target chain is BootROM → TPL (DRAM init) → SPL → BL31 → U-Boot proper → slot kernel with our device tree. The loader stage, `kexec` and the vendor device tree disappear.
- **MaskROM is reachable by software, today.** The boot mode register (PMU GRF `0xff010200`) value `BOOT_BROM_DOWNLOAD` (`0xEF08A53C`) makes the vendor DDR blob on the panel and the current rkbin DDR blob return to the BootROM in download mode (the mainline TPL too, but without the Rockchip blobs' exemption for a USB boot, see section 3). The vendor U-Boot writes this value in Loader mode on `rkdeveloptool rd 3`. Not tested on the panel yet; it is step 1 of the plan and writes nothing.
- **With MaskROM, the whole mainline chain can be booted from RAM over USB** (`rkdeveloptool db`), without writing the bootloader area (the booted WallView still writes its `misc` counters and logs as usual). Only the final install writes the bootloader area.
- **DRAM at 666 MHz needs a Rockchip BL31.** rkbin has only a 333 MHz DDR blob for the PX30 and its frequency cannot be patched; upstream TF-A has no DRAM frequency calls. The rkbin BL31 v1.37 has them, but whether it matches kernel patch `0005` is unknown until tested.
- **No boot logo from U-Boot at first.** U-Boot lacks a PX30 VOP, PX30 DSI host glue and an ST7701 panel driver. The kernel splash stays; a U-Boot logo is a separate job of one to two weeks.
- **Recommendation:** steps 0 to 5 of the plan now (nothing written to the bootloader area; step 3 only writes and clears an empty area); decide on the bootloader write after the RAM boot results and the BootROM dump. Buy the USB-UART adapter: it makes the bring-up much safer and is the only chance to rescue panel 1, which would then be the first unit to get a mainline bootloader written.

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

Consequences of the vendor chain that a mainline chain changes: reboot to SSH takes about 34 s, of which about 19 s are vendor U-Boot plus loader (the split between the two was never measured); the loader running our kernel on the vendor DT froze the TSADC (issue #31, patches `0006`/`0007`); the vendor BL31 leaves `CRU_GLB_RST_CON` at 0 (fixed by `initramfs/init`); DRAM starts at 333 MHz and patch `0005` switches it to 666 MHz through vendor BL31 calls; `vdd_log` reaches 1.1 V because the loader applies the vendor DT minimum.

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

The rkbin and upstream BL31 can be tried in a RAM boot (steps 4–5) without a write; the vendor v1.3 only through the miniloader packaging, which is itself a write to the boot chain.

`vdd_log` (RK809 DCDC1, called `vdd_logic` in the vendor DT): the vendor table wants at least 1.05 V at 666 MHz and our DT sets 1.1–1.35 V (1.125 V on the running panel). Today the loader stage applies it before the slot kernel runs. When U-Boot boots the slot kernel directly, patch `0005` switches in a `subsys_initcall`, before the RK809 driver probes; **U-Boot must set `vdd_log` to 1.1 V**. Mainline applies `regulator-init-microvolt` only when the regulator is probed in U-Boot proper, so the board code must probe it before `booti`; the RAM boot checks it (`regulator status`, and no "vdd_log: Bringing" line in `dmesg`).

Memory map: U-Boot rewrites `/memory` from its own view (BL31 at the bottom, no OP-TEE hole when there is no BL32). The overlap test of `SIP_SHARE_MEM` in patch `0005` must be re-checked against that map, not against our DTS.

`CRU_GLB_RST_CON`: set by upstream TF-A; unknown for rkbin v1.37. The write in `initramfs/init` stays either way.

## 3. Safety net

### Findings from the vendor binaries

- **BootROM contract (inferred, not observed):** the first stage ("init", TPL or DDR blob) is called by the BootROM; according to U-Boot's `arch/arm/mach-rockchip/bootrom.c` a non-zero return makes the BootROM enter download (MaskROM) mode. The BootROM boot source is stored at `0xff0e0010`, 10 meaning USB. There is no dump of the PX30 BootROM; everything this document says about the BootROM itself comes from U-Boot comments and Rockchip tool behaviour.
- **Vendor DDR blob 1.10** (byte 0x82c of ID block copy 1, i.e. 0x2c into the DDR blob, after a `0xdeadbeaf` self-check): `if (readl(0xff010200) == 0xEF08A53C && readl(0xff0e0010) != 10) return -1;` → MaskROM. It does not clear the register, and it ignores the flag when it was loaded over USB.
- **rkbin DDR blob v2.12:** the same check (AArch32 Thumb code at offset 0x20e–0x224, constants in the literal pool at 0x304–0x30c).
- **Mainline TPL:** `save_boot_params()` → `check_back_to_brom_dnl_flag()` clears the register and returns to the BootROM in download mode, before anything else runs. Unlike the Rockchip blobs it does not look at the boot source, and on a DRAM init failure `px30-board-tpl.c` prints "sdram_init failed" and still returns `BROM_BOOT_NEXTSTAGE`. The mainline SPL calls `hang()` when no boot device yields an image (`common/spl/spl.c`).
- **Vendor U-Boot** (panel 2 build of 2024-12-09): the rockusb reset handler writes `0xEF08A53C` when the saved reset subcode is 3 and `BOOT_NORMAL` (`0x5242C300`) otherwise, then calls PSCI `SYSTEM_RESET`; this is `rkdeveloptool rd 3`. The `rbrom` command (UART console) does the same.
- **Vendor miniloader:** when loading U-Boot or trust fails it writes `BOOT_NORMAL`, then `0xEF08A53C`, and resets, which should end in MaskROM (from the disassembly; the exact failure conditions are not verified). It also knows `uboot_a/_b` and `trust_a/_b` partition names.
- **The register** survives a warm reset but not a power cycle or a restart through the RK809 (test log 2026-11-25, reboot-mode test with `sysrq b`; that the vendor U-Boot's PSCI reset preserves it as well is inferred from that test). Our kernels restart through the RK809 (`system-power-controller`), so a plain `reboot` from Linux clears it.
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

Way out of MaskROM: a power cycle (the register is lost, normal vendor boot), or `rkdeveloptool db <loader>` and `rd`. On the desk the panel is powered from the same micro-USB cable, so a power cycle means unplugging it for at least 10 s. Until then every warm reset returns to MaskROM, because the vendor DDR blob does not clear the register.

Consequence for RAM boots: after `rd 3` the register still holds the flag. A mainline TPL sent as 471 would clear it and return to download mode without initialising the DRAM, and the 472 stage would then run into dead DRAM. Either the RAM boot uses the rkbin DDR blob as 471 (it ignores the flag over USB), or our TPL gets the same boot source exemption.

### Design rules for our own bootloader

1. **The escape comes first.** The first stage checks the register, except when loaded over USB, as the Rockchip blobs do (mainline TPL needs that exemption added). If we use the open TPL, it also reads the BOOT key (SARADC channel 2, a few register accesses, before DRAM init) and returns to the BootROM in download mode; this key check is skipped over USB as well, so that a held key or a low ADC line cannot break a RAM boot. With the rkbin DDR blob as TPL the register check is in the blob and the key check goes to the start of the SPL, before any eMMC access. Whether the SPL can return to the BootROM directly is not known; writing the register and resetting works in any case, because the next first-stage run sees it.
2. **Failures escape instead of hanging.** TPL returns `BROM_BOOT_ENTER_DNL` when DRAM init fails; SPL retries the load once, then writes `BOOT_BROM_DOWNLOAD` and resets when it cannot load or verify `u-boot.itb`, instead of `hang()`. Both are tested in the RAM boot with a deliberately corrupt FIT. In the wall this means a panel that sits silently in MaskROM after a persistent eMMC read error until its power is cut, which retries; better than a hang, and reachable over USB.
3. **U-Boot proper:** BOOT key → MaskROM or rockusb (mainline `rockchip_dnl_mode_check()` already sets the flag and resets; only the SARADC channel needs the board override), `rd 3` → MaskROM (small rockusb change), rockusb and fastboot for development, ACM console over USB.
4. **Linux:** a `wallview-boot maskrom` that writes the register and resets without the PMIC, for a panel on the desk.
5. **Test the exact binaries first.** The TPL and SPL that get written are byte for byte the ones that were booted from RAM in step 5 and used for the eMMC path in step 7 (the BootROM dump of step 4 uses a separate SPL build and is not installed). The BootROM loading them from the eMMC (`rksd` header) is still exercised for the first time at the install.
6. **Write only `idbloader.img`, never `u-boot-rockchip.bin`.** The latter spans from sector 64 to the FIT; written at sector 64 it destroys ID block copies 2–5 and the per-device vendor storage at 7168–7679. `idbloader.img` must end before sector 1088 (at most 1024 sectors), and sectors 1088–16383 are compared after the write with the baseline taken in step 2 (see below).
7. **Keep the vendor chain behind it during the transition.** Leave `uboot`, `trust` and ID block copies 2–5 untouched and put `u-boot.itb` outside the vendor chain (the empty 4.25 MiB gap at sectors 7680–16383, or the `smatek` partition, 16 MiB, empty on both units), with `SYS_MMCSD_RAW_MODE_U_BOOT_SECTOR` changed accordingly (the default 0x4000 points at the vendor `LOADER` image). If the BootROM falls back to copy 2 when the header at sector 64 is invalid (to be verified), a broken first copy boots the complete vendor chain and today's WallView.
8. **Transactional first-stage write:** zero the header sector 64, write the body, write the header last. At every moment the BootROM finds either the complete new first stage or an invalid header (fallback to copy 2, or MaskROM).

Remaining holes:
- A TPL or SPL that passes the BootROM's checks but hangs before its escape check. Rules 1, 2 and 5 make it unlikely; if it happens, only the eMMC clock under the shield remains.
- With a mainline TPL in copy 1 and the vendor blob in copies 2–5: if the BootROM tried the next copy after a non-zero return, the mainline TPL would already have cleared the flag and copy 2 would boot the vendor chain instead of MaskROM. Not a brick, but "BOOT at power-on → MaskROM" would then not hold; the BootROM dump or a test right after the install settles it.

### Invalid or damaged ID block

Rockchip tools write five ID block copies 512 KiB apart (on this panel they are identical), because the BootROM is expected to try them in turn; when no valid copy is found on any medium it should enter MaskROM (the eMMC test point trick relies on that). If so, an invalid header costs nothing as long as copy 2 or MaskROM is reachable, while a valid header with broken code hangs. None of this has been observed on the PX30. A third outcome, neither fallback nor MaskROM, would be a dead panel; therefore the BootROM is dumped and read first (step 4) and the fallback is tested (step 8) only if the dump predicts it.

The BootROM dump: reading it from Linux (non-secure) may raise an external abort and reset the panel, so it is done in the RAM boot instead, with a separate SPL build: the SPL runs at EL3 before BL31, copies the ROM into DRAM (above 0x200000, outside the FIT load addresses and below U-Boot's relocation target at the top of RAM), and U-Boot proper hands it over through fastboot. If the EL3 read faults, the RAM boot just dies; unplug. The ROM address and size come from the PX30 TRM (to be confirmed before the build).

Baseline for every later compare: the old backups predate months of vendor boots, and sectors 7168–7679 (vendor storage with the vendor reboot counter) legitimately change at every vendor boot. Step 2 therefore reads sectors 0–16383 afresh and records how they differ from the backup (expected: vendor storage only). Later compares go against that baseline, leave out the `u-boot.itb` area once step 7 has written it, and check vendor storage against a read taken in the same session.

### UART

- UART2 m0 (GPIO1_D2 TX, GPIO1_D3 RX), 1 500 000 baud 8N1. These are the SDMMC D0/D1 pins, so the level follows `vccio_sd` (VCCIO2, RK809 LDO5, 1.8–3.3 V in our DT, left where the bootloader put it): 3.0 V on the running panel today, and the pads measured 2.6–2.9 V. Our U-Boot DT must keep `vccio_sd` at 3.0 V so that the console level does not change between stages. A 3.3 V adapter that does 1.5 Mbaud (CH343, FT232R or FT232H, CP2102N; not the original CP2102), with about 1 kΩ in series with the adapter TX, or one with an I/O voltage pin set to 3.0 V. Candidates are pads U6–U9; measure them, then connect GND and the adapter RX first and only listen.
- **What it gives:** the log of every stage (DDR blob, miniloader, BL31, U-Boot, kernel); the vendor U-Boot prompt (`bootdelay=0`, but a key already received still stops autoboot): `rbrom`, `rockusb 0 mmc 0`, `loady` + `go`; mainline TPL/SPL debugging (`DEBUG_UART`), which is otherwise blind; it also shows how the 19 s of vendor U-Boot plus loader split.
- **Panel 1:** BCB `boot-recovery`, `recovery` = the first test image with a minimal mainline DT; the vendor U-Boot hangs on it. The UART shows where. If the vendor U-Boot reaches its autoboot check before it hangs, keys sent during power-up give the prompt: `rbrom` (MaskROM) or `rockusb 0 mmc 0`, then restore `misc` (zeros) and `recovery` from the panel 1 backup. If it hangs earlier, in `board_init` on the mainline DT, nothing on the panel can set the boot mode register and the UART alone does not help. A rescued panel 1 becomes the test unit for every bootloader write.
- For a test station, an adapter control line can drive the BOOT line through a transistor (hands-free Loader mode and MaskROM).

## 4. Testing without writing the bootloader area

| Variant | Tests | Written | Risk | Way back |
|---|---|---|---|---|
| **A. `kexec` into U-Boot proper** from a running WallView (U-Boot built with `LINUX_KERNEL_IMAGE_HEADER` and `POSITION_INDEPENDENT`; a local one-line Kconfig select, Rockchip does not offer it) | the boot script and booting a slot kernel directly; runs on the vendor BL31. Linux gates clocks and power domains before `kexec` and U-Boot has no PX30 power domain driver, so a failing driver here may be an artefact: this variant validates nothing on its own | nothing | low; the running watchdog (about 21 s) resets the panel if U-Boot does not serve it | watchdog reset or power cycle; panel lock |
| **B. MaskROM RAM boot** of the whole chain: `usb471` (rkbin DDR blob first, see section 3) + `usb472` packed with `boot_merger` (`CODE471`, `CODE472`, `RC4_OFF`), `rkdeveloptool db` | DRAM init, SPL, BL31 (rkbin or upstream), U-Boot proper, kernel with our DT, DRAM rate, `vdd_log`, escapes, BootROM dump | nothing in the bootloader area: U-Boot built without `MMC_WRITE`, with `ENV_IS_NOWHERE`, no bootcount and no `ab_select`; the booted WallView writes its `misc` counters and logs as usual | low; RK809 rails set wrongly in U-Boot would persist until power-off, so the U-Boot DT regulators are checked against the [phase 0 table](phase0-findings.md#rk809-regulators-vs-mainline-px30-evbdts) first (LDO7 3.3 V, LDO9 3.0 V, `vdd_log` from 1.1 V) | power cycle |
| **C. SPL eMMC path:** as B, but `usb472` holds the SPL only and the SPL loads `u-boot.itb` from the eMMC | the SPL's eMMC read (FIFO mode) of BL31 and U-Boot | `u-boot.itb` into the empty gap or `smatek`, which the vendor chain never reads | low | zero the area |
| D. vendor U-Boot chainload: Android boot image with U-Boot proper as kernel | as A | `recovery` (replaces the loader) or `boot` | medium, autoboot breaks | restore the partition |
| E. UART: `loady` + `go` in the vendor U-Boot | as A | nothing | low | power cycle |

A runs on the assembled panel in the wall (result: the slot kernel comes back on Wi-Fi). B and C need the panel on the desk with USB to the Mac. Without UART a RAM boot is observed through the USB device U-Boot presents (rockusb, fastboot, ACM console), the backlight and the kernel coming up on Wi-Fi. D brings nothing over A and is not recommended. The PX30 MaskROM image plumbing exists in U-Boot (`ROCKCHIP_MASKROM_IMAGE`, `SPL_RAM_DEVICE`), but whether the BootROM accepts a 472 stage of about 1 MB has not been tried on a PX30.

**Alternative end state, the miniloader packaging:** keep the vendor ID block (DDR blob 1.10 and miniloader) and `trust` (BL31 v1.3, OP-TEE), and replace only `uboot` with mainline U-Boot proper in the Rockchip `LOADER` format (rkbin `loaderimage`, an x86 tool run under qemu like `boot_merger`). DRAM switching stays exactly as today and the ID block is not touched; the miniloader probably enters MaskROM when `uboot` is invalid (section 3). But nothing before U-Boot proper reads the BOOT key, so a U-Boot proper that hangs has no escape; only variant A previews it, on a different entry state; and the chain stays on closed firmware from 2018. It is the fallback if rkbin BL31 v1.37 cannot drive patch `0005` and 666 MHz is a must.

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
| MaskROM checks and write drill (steps 1–3) | about an hour of Jakub's time with the panel on the desk |
| Board port: DTS and `-u-boot.dtsi`, defconfig, board file (BOOT key, escape, slot selection), builds | 2–4 days; the build VM needs about 1.5–2 GB free (715 MB now) |
| RAM boot bring-up | 2–5 days without UART, 1–2 with |
| DRAM rate with the rkbin BL31, patch `0005` adapted if needed | 1–3 days |
| SPL eMMC path, install procedure, reviews, install | about a week |
| Soak before the installer uses it | 2 weeks or more |
| U-Boot logo (optional) | 1–2 weeks |

**Benefit:** reboot to SSH from about 34 s to an estimated 18–20 s (unverified: it assumes TPL, SPL and U-Boot take a few seconds instead of about 19 s for vendor U-Boot plus loader, whose split was never measured; the RAM boot gives the first real numbers); no loader, `kexec` or vendor DT (no repeat of the issue #31 class, no `/memory` copying, U-Boot works on our DT); TSADC and watchdog first global reset from upstream TF-A; `vdd_log`, BOOT key and USB defined by our DT; a real MaskROM escape; fastboot, UMS and a USB console for development; the standard path for upstream and distributions.

**Costs:** a closed BL31 if 666 MHz is kept, a one-time bootloader write per panel, U-Boot maintenance.

**Upstream:** a U-Boot board is `configs/<board>_defconfig`, `arch/arm/dts/px30-itead-nspanel-pro-u-boot.dtsi`, a board directory or the generic `evb_px30` board, and a line in `doc/board/rockchip/rockchip.rst`. The DTS comes from Linux, so the Linux board DTS goes first (as the plan says). A TPL/SPL BOOT key escape and the rockusb `rd 3` subcode are generic Rockchip improvements worth sending on their own. Expect months.

**Without any bootloader change**, the loader itself could be made smaller (a kernel and initramfs only for slot selection and `kexec`). That shortens boot by an unmeasured part of the 19 s, keeps the vendor DT path and adds no recoverability.

## 8. Plan

Every step that touches the panel runs under the panel lock with `Start`/`Done` in issue #7. Steps that write the eMMC need Jakub's explicit approval and an independent review before they run; the install (step 10) names the exact sectors written and the saved copies in that approval.

| Step | What | Writes | Risk | Way back |
|---|---|---|---|---|
| 0 | Build: board config with our DT, `rockchip-ramboot.config` images, `boot_merger` package, rkbin and upstream BL31 variants, failure-path and BootROM-dump builds (VM, needs disk space) | nothing on the panel | none | — |
| 1 | Panel on the desk: BOOT + PC → Loader mode → `rkdeveloptool rd 3` → `rkdeveloptool ld` shows MaskROM | nothing | low: the panel stays in MaskROM until the USB cable is unplugged | unplug for at least 10 s |
| 2 | In MaskROM: `rkdeveloptool db px30_loader_v2.12.135.bin` (already built), Loader mode through the rkbin usbplug, `rfi`, read sectors 0–16383 as the baseline and compare it with the backup (expected difference: vendor storage only) | nothing | low | unplug |
| 3 | Write drill from usbplug Loader mode: write a test pattern into the empty gap (sectors 7680–16383), read it back, zero it again | the empty gap, restored | low | zero the area |
| 4 | MaskROM RAM boot of mainline (variant B), rkbin DDR blob as 471: SPL, BL31, U-Boot proper, then the slot kernel with our DT; BootROM dump from the SPL | nothing in the bootloader area | low | unplug |
| 5 | In the RAM boot: DRAM rate with rkbin BL31 v1.37, `vdd_log`, rails, BOOT key escapes, `rd 3`, the failure paths (corrupt FIT, SPL load failure, TPL DRAM failure where it can be forced), boot timings; then the open TPL with the USB exemption, including the DRAM rate with the open TPL and rkbin BL31 (section 2: that pair may not work); decide TPL and BL31 | nothing in the bootloader area | low | unplug |
| 6 | Optional, on the assembled panel: `kexec` into U-Boot proper (variant A) for boot script work only | nothing | low | watchdog reset |
| 7 | SPL eMMC path (variant C) | `u-boot.itb` into the empty gap or `smatek` | low | zero the area |
| 8 | BootROM fallback, only if the dump predicts the outcome and an independent review has checked that prediction: save sector 64, zero it, read back sectors 0–16383 (against the baseline only sector 64 may differ, apart from the `u-boot.itb` area and vendor storage) before power is removed, then power up. Expected: boot through ID block copy 2 (vendor chain, WallView) or MaskROM; the third outcome, neither, is a dead panel. Without a dump that predicts it this step is dropped and rule 7 is a bonus, not a safety net | sector 64, restored | medium with the dump, not acceptable without | MaskROM → `db` usbplug → write sector 64 back; from the vendor chain: BOOT + PC → `rd 3` → `db` → `wl` |
| 9 | UART adapter: find the pads, log a vendor boot (how the 19 s split), try panel 1; before step 10 if at all possible | panel 1: `misc`, `recovery` only if the prompt is reached | low | — |
| 10 | Install, on panel 1 first if it was rescued: transactional write of `idbloader.img` only (TPL and SPL from steps 4–5, at most 1024 sectors) at sector 64, `u-boot.itb` at the location tested in step 7; vendor `uboot`, `trust`, ID block copies 2–5 and vendor storage kept and compared with the baseline afterwards; slots, loader and `misc` unchanged. First time the BootROM loads our TPL and SPL from the eMMC | ID block copy 1, `u-boot.itb` area | high, mitigated by steps 1–8 | BOOT at power-on → MaskROM → `db` usbplug → write the saved sectors back; or, the same way, zero the header at 64 → the vendor chain boots from copy 2 (if step 8 showed the fallback) |
| 11 | Right after the install: check that BOOT at power-on and `rd 3` give MaskROM (section 3, remaining holes); soak; then, with the OTA thread, retire the loader, free `recovery`, decide the slot format and the counter location | — | — | — |

What U-Boot must do to replace the loader (step 10): increment `WALLVIEW-TRIES` in `misc` sector 2046 with the same rules (primary for counter 1–2, golden from 3), load kernel, ramdisk and our DT from the chosen slot, pass `wallview.slot=<slot>` and the slot's command line, set `vdd_log`, never write its environment, and keep the BOOT key escape. Until slots carry the DT in a form U-Boot can read, U-Boot passes its own copy of our DT.

## Open questions

- What does the PX30 BootROM do on a non-zero return of the first stage, on an invalid header at sector 64, and how large a 472 stage does it accept (BootROM dump, step 4; fallback test, step 8)?
- Is rkbin BL31 v1.37 compatible with patch `0005` and with the mainline SPL hand-over (steps 4–5)?
- Does the SPL return to the BootROM in download mode directly, or only through the register and a reset?
- Where exactly does the vendor U-Boot hang on panel 1 (UART)?
- Does the open TPL (`sdram_px30.c`, DDR3 333 MHz) train this panel's DRAM as reliably as the rkbin blob?

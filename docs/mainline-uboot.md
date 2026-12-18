# Mainline U-Boot: analysis and plan without USB

Status 2026-12-01: analysis; nothing in this document had been run on a panel then. Since then an open chain has started on the dev panel (2026-12-08, [open boot chain](open-boot-chain-write.md#5-staged-first-write)).

Sources:
- Facts about the vendor firmware come from disassembling panel 2's vendor U-Boot (`uboot` copy 1, build of 2024-12-09). Addresses below are its load addresses.
- The panel 2 eMMC backup.
- Read-only looks at panel 2 on 2026-12-01: partition headers, BCB, vendor storage, boot mode register.
- U-Boot v2026.10, TF-A v2.15 and rkbin (2026-06-26) in the build VM.

Two independent reviews of the disassembly claims have been folded in. Earlier notes are in the [phase 0 findings](phase0-findings.md#vendor-u-boot-behaviour). Where they differ, this document corrects them: the BCB is checked before the register, not after.

Read first: [OTA design](ota.md), [incident 2026-11-11](incident-2026-11-11-recovery-boot.md), [bring-up guide](bring-up-guide.md#two-stage-boot), [test log](test-log.md).

## Summary

The development panel hangs on the wall. It has no USB, no BOOT button and no UART, so there is no Loader mode and no MaskROM.

A step is acceptable only if every failure ends in a running system:
- **automatically**: a watchdog, a boot counter, or a choice the vendor U-Boot makes by itself;
- or, at worst, **after Jakub cuts the power at the breaker**, as accepted in the [OTA design](ota.md#migration-of-the-development-panel).

No step may end where only Loader mode helps.

- **The full mainline chain (replacing TPL/SPL): no safe way without USB.**
  - The BootROM runs the first stage straight from the eMMC. Nothing runs before it that could choose between old and new code.
  - After a reset the watchdog is off, so a hang stays a hang, and a reset runs the same code again.
  - A new first stage can be tried without writing it only through MaskROM over USB. A bad one can be repaired only that way too.
- **Replacing the vendor U-Boot binary in `uboot`, or BL31 in `trust`: no safe way either**, for the same reason. The vendor miniloader always loads them.
- **Chainloading mainline U-Boot proper from our loader: possible, but pointless.** It adds a stage instead of removing one, so it is only a test harness (`kexec`).
- **A new image started by the vendor U-Boot from `boot`: possible.** The image is mainline U-Boot proper, or a faster loader of our own. This is the layout "S3":
  - the BCB is cleared;
  - the new image sits in `boot`, wrapped like our loader;
  - the frozen loader stays untouched in `recovery`.

  Two safety nets send the start after a failure to the frozen loader (section 4):
  - **The register net.** The new image's first code writes "recovery" into the boot mode register. After any watchdog or warm reset, the vendor U-Boot then picks `recovery`, even before it parses `boot`.
  - **The counter net.** A vendor repair counter in vendor storage, re-armed by Linux after every healthy boot, forces `recovery` after a power cut.

  What remains:
  - The vendor U-Boot always parses the header and RSCE of `boot` on a normal start and after a power cut. This is a single point of failure, as `recovery` is today. `boot` is therefore written only while the BCB protects it, checked offline before the BCB is cleared, and hashed by Linux on every healthy boot. The first such parse (N1.3) is the one step whose failure would need USB.
  - Apart from that single point, the worst case of every step is a breaker cut, and a dead panel needs two independent failures at the same time.
- **Gain and cost.**
  - Healthy boots skip the loader stage: a full kernel boot on the vendor DT, reading the slot, and `kexec`. That stage was never measured.
  - On the other side: a wall panel reboots rarely. S3 makes OTA trials and the breaker procedure longer, adds a vendor storage write on every boot, and doubles the boot paths to test.
- **Recommendation:**
  1. Measure first. Steps N0.1–N0.3 run without Jakub and leave nothing behind (N0.2 is a small slot change that only reads); the worst case is an automatic reset.
  2. Park mainline U-Boot unless the loader stage turns out to be about 10 s or more. In that case choose between a faster loader in `boot` (if only speed matters) and mainline U-Boot proper in `boot` (if U-Boot's features are wanted). Either goes after OTA step M6, and every write needs Jakub's yes.
  3. The full open chain only on a second unit on a desk with USB. Panel 1 cannot be that unit (section 9).

## 1. How the panel boots today

`BootROM → ID block (vendor DDR blob + miniloader) → vendor U-Boot 2017.09 (uboot) + vendor BL31 (trust) → BCB boot-recovery → recovery = loader (our kernel, initramfs, vendor DTB) → WALLVIEW-TRIES → kexec into the boot copy in cache, or golden in backup, with our DTB`.

| Where | Content (panel 2) |
|---|---|
| sectors 64–358; copies at 1088, 2112, 3136, 4160 | ID block: RC4 header, DDR blob "DDR Version 1.10 20181114", miniloader built 6 Mar 2019 |
| 4455–7167, 7680–16383 | empty |
| 7168–7679 | Rockchip vendor storage: four 64 KiB copies holding per-device items 1, 3, 7, 8 and 14, and the repair counter (item 15) |
| `uboot` 16384 (4 MiB) | vendor U-Boot 2017.09 in Rockchip `LOADER` format, four 1 MiB copies |
| `trust` 24576 (4 MiB) | BL31 "v1.3(debug):1b8f3f9" (6 Jul 2018); OP-TEE at `0x08400000` (the hole in our `/memory` node) |
| `misc` (4 MiB) | BCB `boot-recovery` at offsets 0 and 16 KiB; 2044 proven slot, 2045 supervisor counter, 2046 `WALLVIEW-TRIES`, 2047 reboot test marker; 2048–8191 logs |
| `resource`, `kernel` | stock Rockchip-format resource and kernel; used only by the `bootrkp` fall-through |
| `boot` (32 MiB) | stock Android boot image: kernel 19.7 MB (uncompressed arm64 `Image`), ramdisk 1.4 MB, RSCE 1.0 MiB with `rk-kernel.dtb`, `logo.bmp`, `logo1–3.bmp` and battery images |
| `recovery` (64 MiB) | loader `402160a` (39,837,696 bytes): kernel 30.3 MB, ramdisk 9.5 MB, RSCE 80 KiB with only `rk-kernel.dtb` at sector 13. The DTB is byte-identical (SHA-256, 74,770 bytes) to the stock one in `boot` |
| `smatek` (16 MiB) | empty on both units |

The [OTA design](ota.md#boot-chain) freezes this loader. It never writes `recovery`, `uboot`, `trust` or the partition table, and it keeps `boot`, `kernel` and `resource` untouched.

## 2. What the vendor U-Boot decides

### 2.1 Boot target

In `android_bootloader_boot_flow` (0x21d81c) the first matching rule wins:

1. The string `reboot-bootloader` at RAM `0x800800` → fastboot.
2. BCB command `bootonce-bootloader` → fastboot. Never use it.
3. BCB command `boot-recovery` → `recovery`. Both readers use the BCB at `misc` offset 16 KiB; the copy at offset 0 is read only by our `init`.
4. `rockchip_get_boot_mode` (0x220580), which checks in this order:
   1. environment `reboot_mode` = `recovery` → `recovery`;
   2. the cached result;
   3. the BCB again;
   4. the boot mode register `0xff010200`. It is read and **overwritten with `BOOT_NORMAL` (`0x5242C300`)**:
      - `…C303` → `recovery`;
      - `…C301` → Loader mode, `…C309` → fastboot, `…C30B` → charging, `…C30C` → UMS;
      - anything else, including 0 after a power-up → `boot`.

   If the BCB selects `recovery`, the register is neither read nor cleared. The environment value `reboot_mode=recovery` is set by the repair counter (2.3), by the BOOT key without a USB host, and by mode `recovery` itself. The cached result cannot defeat it, because the environment check comes first.

A register value of `0x5242C303` plus a reset that keeps the PMU GRF selected `recovery` once with an empty BCB on 2026-11-25 ([test log](test-log.md)). Our kernels restart through the RK809, which clears the register.

### 2.2 The DTB and the RSCE are fixed early

`board_init` (0x202808) → `init_kernel_dtb` → `init_resource_list` (0x2030dc) runs long before `board_late_init`. It chooses `boot` or `recovery` from the BCB and the register only; the repair counter has not run yet.

The vendor U-Boot reads the RSCE file list of that image once, loads `rk-kernel.dtb` from it as its own device tree and binds its drivers from it. This is why it hung on panel 1's mainline DTB ([incident 2026-11-11](incident-2026-11-11-recovery-boot.md)).

When it finally boots, it takes the kernel's FDT from the booted image's second stage at the `rk-kernel.dtb` offset of that cached list (0x21cfe8, 0x203450). Consequences:
- **A normal start** with the BCB cleared parses the header and RSCE of `boot`.
- **A start forced by the repair counter** runs the vendor U-Boot on `boot`'s DTB, then passes `recovery`'s FDT at `boot`'s offset. Both RSCEs must keep `rk-kernel.dtb` at sector 13 with the same size.
- **A start selected by the register** parses only `recovery`.
- **A valid `ANDROID!` header with a bad RSCE magic** leaves the list empty, and the FDT lookup then dereferences NULL. A bad DTB in `boot` hangs the vendor U-Boot.

### 2.3 The repair counter

The repair counter is vendor storage item 15, checked in `board_late_init` (around 0x202338) on every start:

| Value | Action |
|---|---|
| low 16 bits = 5 | append `smatekrepair=1` to the command line, set `reboot_mode=recovery`, add 1 to bits 16–23 (carrying into bit 24 after 256 forced starts), write |
| otherwise, bit 31 clear | value + 1 with bit 31 set, write |
| otherwise | nothing, no write |

The return value of the write is ignored.

"Armed" (value 4) therefore gives exactly one normal start, after which the value is `0x80000005`. Every following start is forced into `recovery` until someone writes the item again. The partition chosen does not matter to the count: bits 16–23 increment whenever the forced branch runs.

Panel 2 holds `0x80000001` (in the copy with version 44), so under WallView the counter never changes. Android presumably clears bit 31 after a good boot, and the forced start after five failed ones is Smatek's repair mode.

### 2.4 Vendor storage

The reader (0x202b4c) uses the copy whose u32 tag is `0x524B5644` (on disk `DVKR`), whose header version equals the trailer at offset `0xFFFC`, and whose version is the strict maximum. There is no CRC or hash.

The writer (0x202e14) writes to the copy named by the header's `next_index` (offset 8), with version + 1 in both places and `next_index` + 1 modulo 4. With no valid copy, the read of item 15 fails (−22) and the counter logic is skipped. If a block read fails, init returns −5, but the device type is already stored, so later calls in the same start (for example item 1) skip init and parse the unvalidated buffer; the counter is skipped on that start.

### 2.5 How it starts a kernel

The Android path uses `bootm`, not `booti`. There is no `Image` magic, text offset or size check, and no relocation.

With the header `kernel_addr` `0x10008000` (stock and loader), the kernel runs in place at `0x02080000` at EL2, with the MMU off and `x0` = the FDT. `second_size` must be non-zero with a valid FDT, or `bootm` fails.

### 2.6 Other behaviour

- **What the mode changes.** The mode does not otherwise change the command line: `androidboot.serialno`, `androidboot.oem_unlocked`, an empty slot suffix and `smatekroserialno` are added in both modes.
- **Charge logic.** It runs only in the modes "charging" and "none". With `rockchip,uboot-charge-on = <0>` it exits; `android-charge-on` may append `androidboot.mode=charger`, which is harmless.
- **What is absent.** No `skip_initramfs`, no AVB verification.
- **Fall-through.** If `boot_android` fails, `bootcmd` runs `bootrkp` (stock `KRNL` kernel from `kernel`), then `distro_bootcmd`. The result is undefined.
- **`misc` sector 8064** is read on every start and parsed if it begins with `CA\0`. It lies inside WallView log slot 3, whose text never starts that way.
- **Size.** `boot` is 32 MiB; the installed loader image does not fit.

## 3. What can be replaced without USB

| Part | Started by | Safe without USB | Why |
|---|---|---|---|
| TPL/SPL (ID block) | BootROM, every start | no | nothing before it chooses or watches; cannot be tried without MaskROM; the fallback to ID block copy 2 (unverified) covers only an invalid header, not a hang |
| U-Boot in `uboot`, BL31 in `trust` | miniloader, every start | no | the same; nothing before them reads a key or a counter |
| mainline U-Boot proper `kexec`ed from Linux | Linux | yes | a test harness; adds a stage |
| a new image in `boot` (S3) | vendor U-Boot | yes, with the conditions of section 4 | register and counter nets end in the frozen loader |

Considered and rejected for `uboot`: a shim that starts the watchdog and falls back to an embedded vendor U-Boot through a PMU GRF marker. Its miniloader/BL31 entry cannot be rehearsed, and the miniloader's copy fallback is unverified. eMMC boot partitions were not examined, since the BootROM is not known to read them.

## 4. S3: a new image in `boot`

### Layout and invariants

- **BCB** cleared (both copies).
- **`recovery`:** the frozen loader, unchanged.
- **`boot`:** an Android boot image v0 (page size 2048, `kernel_addr` `0x10008000`) holding the new image as kernel, a small dummy ramdisk, and as second stage a byte copy of the loader's RSCE (vendor DTB at sector 13).
- **`boot` is written only while the BCB is set**, so that the vendor U-Boot does not read it during the write. It is checked offline before the BCB is cleared: read it back and replay the vendor parse (header, page size, `second_size`, RSCE magic, `rk-kernel.dtb` entry at sector 13, DTB bytes equal to `recovery`'s). Its header differs from that of the image the vendor U-Boot already parses in `recovery` only in the fields the payload needs (`kernel_size`, `ramdisk_size`, `id`, command line); the diff is part of each review.
- **`boot` is checked on every healthy boot**: Linux hashes its header and RSCE (for payload U the whole image, about 1 MiB) against a stored reference and sets the BCB instead of arming if they differ. Bit rot in `boot` would otherwise show only at the next power cut, as a dead panel.
- **Which BCB copies:** S3 clears both (offsets 0 and 16 KiB). Our `init` reads the copy at offset 0 as "autoboot on", so slots for S3 need their own test for the no-Wi-Fi reboot (the OTA guard).
- **Repair counter:** 4 (armed) while the system is healthy.

### The two nets

- **Register net.** The new image's first code writes `0x5242C303` into `0xff010200`, then starts `dw_wdt` (longest timeout, never fed). Any later watchdog or warm reset brings the vendor U-Boot back with that value. It then picks `recovery` already in `board_init` and does not touch `boot`. This net does not depend on vendor storage. It depends on the PMU GRF surviving a watchdog reset with the `CRU_GLB_RST_CON` value the new image sets, and on the stages before the vendor U-Boot (DDR blob, miniloader, BL31) leaving the register alone; both are empirical (the test of 2026-11-25 and step N0.3), not visible in the disassembly. A deliberate reset by the new image uses a reset that keeps the PMU GRF (CRU global soft reset or PSCI, as on 2026-11-25), never the RK809. A power cut or an RK809 restart clears the register. If N0.3 shows that a watchdog reset clears it, S3 stops: the counter alone does not close the reset loop.
- **Counter net.** The vendor U-Boot moves the armed counter to `0x80000005` at the start. Linux re-arms it only after a healthy boot, so every start after a failed one, including one after a power cut, is forced into `recovery` (with `boot`'s RSCE in `board_init`, see 2.2).

### Normal start

The vendor U-Boot moves the counter to `0x80000005`, finds no BCB and a power-up 0 (or `BOOT_NORMAL`) in the register, and boots `boot`. Then:
1. The new image sets the register and starts the watchdog.
2. It boots the boot copy in `cache` with our DTB.
3. Once WallView is healthy, Linux writes `WALLVIEW-TRIES` = 0 and then re-arms the counter.

Every unhealthy state goes through the frozen loader at the next start. The loader counts and runs the existing rollback to golden.

### Failure table

| Failure | Result | Way back |
|---|---|---|
| the vendor U-Boot hangs on `boot`'s header or RSCE (a wrong write, or later corruption) | repeats after every power cut | none (residual single point, like `recovery` today); reduced by the offline check before the BCB is cleared and the hash on every healthy boot |
| the new image hangs before its first code | nothing resets | breaker → counter → `recovery` |
| the new image fails after its first code, or resets on purpose | watchdog or warm reset | automatic → register → `recovery` |
| the slot kernel hangs before the `dw_wdt` probe | the watchdog started by the new image resets | automatic → register |
| the slot fails later | watchdog reset → register; guard reboot or `panic=5` (RK809 restart) → counter | automatic |
| power cut | register lost | counter, if not re-armed since this start |
| the vendor U-Boot's counter write fails on an armed start | the value stays 4 | register covers failures after the first code; an early hang plus a failed write: none (double failure) |
| all vendor storage copies invalid | counter skipped | register net; Linux sets the BCB again when fewer than three copies are valid |
| the slot works through the loader but fails through the new image | starts alternate | the new image marks its path on the command line; Linux counts a strike for every armed start that arrives through the loader, clears the count after a healthy start through the new image, and stops arming after N strikes (a power cut before the re-arm gives a false strike, which only costs the gain) |
| `boot_android` fails (invalid `boot`) | `bootrkp` and `distro_bootcmd`, undefined | as the first row |

### Payload U: mainline U-Boot proper

**Build:**
- `TEXT_BASE` `0x02080000` plus `POSITION_INDEPENDENT`, and `LINUX_KERNEL_IMAGE_HEADER`, which the `kexec` trial needs and the vendor `bootm` ignores, so that N0.5 and N1.5 run the same binary.
- No `MMC_WRITE`, `ENV_IS_NOWHERE`, no watchdog driver.
- `ROCKCHIP_BOOT_MODE_REG` 0, so no download-key check.
- No fastboot or rockusb.
- Our DT with a `-u-boot.dtsi`.
- `ARCH_FIXUP_FDT_MEMORY` off, so the kernel keeps our `/memory` with the OP-TEE hole. Relocation and malloc stay clear of OP-TEE and the vendor BL31.

Built in the VM on 2026-12-01 (`evb-px30`, v2026.10, `make u-boot.bin`): 659 KB with an arm64 `Image` header. TPL and SPL do not link with the header selected, because `start.S` uses a plain `#if defined`; S3 does not need them.

**First code:**
- set the register;
- start the watchdog;
- set the TSADC bit in `CRU_GLB_RST_CON`.

The watchdog's real timeout under the vendor clock tree is measured, because the 21 s figure assumes Linux's pclk. The `CRU_GLB_RST_CON` value the new image writes is the one N0.3 was measured with, or N0.3 is repeated with it.

**Boot only the healthy case:**
- Read `WALLVIEW-TRIES` (never write it); anything but 0 → `reset`.
- Load the boot copy at `cache` offset 0: kernel, ramdisk, command line (header bytes 64–575 plus ` wallview.slot=primary wallview.boot=uboot` and the `vdd_log` it found), and our DTB. The DTB comes from the header `second` field or a boot image v2 `dtb` section. The frozen loader ignores both; the choice is the OTA thread's.
- `vdd_log` (RK809 DCDC1) must be at least 1.1 V before `bootm`. Patch `0005` raises DRAM to 666 MHz in a `subsys_initcall`, before the RK809 driver probes. The vendor DT asks for at least 1.1 V, but whether the vendor U-Boot applies that is unknown. If U-Boot cannot set or confirm the value, it resets.
- The vendor BL31 stays, so patch `0005` works as today.

### Payload L: a faster loader

- The installed loader's `init` and loader stage, with a kernel trimmed to what that stage needs.
- Its first code sets the register and starts the watchdog, in an early initcall (a small kernel patch), not in `init`; otherwise the whole kernel boot on the vendor DT is uncovered. Its kernel must not feed the watchdog forever: `watchdog.open_timeout` on its command line.
- It keeps `kexec` and runs on the vendor DT, as today.
- It needs no `vdd_log`, `/memory` or image format work. It probably captures most of payload U's gain, but does not bring U-Boot's features.

### Linux side

- **Order of writes.** Only the OTA state tool re-arms the counter, right after it has written `WALLVIEW-TRIES` = 0. The tries are written first: the reverse order plus a crash would burn a try.
- **Strike count.** It counts "armed, but started through the loader" per slot and stops arming after N.
- **The vendor storage writer:**
  - clones the newest valid copy and patches only item 15's value, the version, the trailer and `next_index`;
  - writes to the copy named by `next_index`;
  - compares the result byte for byte with the source before and after the write;
  - has the LBA window 7168–7679 hard-coded, writes with `O_DIRECT|O_DSYNC`, and has a dry run;
  - CI replays the vendor parser on the four backup copies.

  A malformed copy that passes the tag and version check would be parsed by the vendor U-Boot on every start.
- **Health check.** On every healthy boot Linux validates all four copies.

## 5. Plan

Every step that changes the panel runs under the panel lock with `Start`/`Done` in issue #7.

N0 needs no one. Its way back is automatic, and it writes nothing beyond what every boot writes (the loader's tries and log in `misc`). Every N1 step needs Jakub's explicit yes and an independent review first.

| Step | What | Writes | Risk | Way back |
|---|---|---|---|---|
| N0.1 | A static program in `/tmp` reads the arm64 system counter and `/proc/uptime` in the running WallView. The difference is the time from counter start to the WallView kernel start (vendor stages, loader and `kexec`); the counter's start point is to be confirmed | none | none | — |
| N0.2 | Slots keep the loader's own log (`misc` log slot 1: its command line, `uptime` and `dmesg`, written just before it loads the slot) by reading it into tmpfs at `init` start, before they overwrite it, and log the counter value of N0.1. From a real boot this gives a lower bound for the loader stage (reading the slot, unpacking its DTB and `kexec` come after the log) and, by difference, an upper bound for the vendor stages; if the range straddles the threshold, N0.4 measures that tail. It also shows which loader ran (needed by N1.3 and N1.4). The change goes into main and onto the panel with the coordinator's shared install of main, whose way back is golden and the saved previous primary | slot image (no new eMMC writes) | as every shared install | golden |
| N0.3 | Measured 2026-12-05 on OS_REG7 `0x21c` instead of `0x200`: kept, under `CRU_GLB_RST_CON` `0x1` ([open boot chain](open-boot-chain-no-usb.md#3-testable-without-risk)). Does a watchdog reset keep the PMU GRF? Log `CRU_GLB_RST_CON`, set the register to `0x5242C300` (the value the vendor U-Boot writes itself; not read while the BCB is set), SIGKILL the watchdog feeder (never SIGTERM), read the register after the reset (0 = cleared: S3 stops) | none | low | automatic |
| N0.4 | Cross-check of N0.2, needed only if its range straddles the threshold: `kexec` the installed loader image, read from `recovery`, with a watchdog-enabled copy of its vendor DTB (the method of 2026-11-26, `/memory` from `tools/kexec-dtb.sh`) and `watchdog.open_timeout` on its command line, so that a stuck `init` still resets. It inherits WallView's DRAM rate (666 MHz) and CPU clock, so it is a lower bound unless DRAM is first set to 328 MHz through `rate_mhz` and the CPU clock pinned | tries, log slot 1 | low | automatic: watchdog |
| — | **Decision by Jakub**, with the numbers from N0.1–N0.3 (and N0.4 if it was needed) | | | |
| N0.5 | Build the payload and the slim loader. The slim loader is the installed loader's kernel, RSCE and `init`, with only the files the loader stage uses; it must fit in 32 MiB, which leaves 3 MiB for the ramdisk | VM | none | — |
| N0.6 | `kexec` the payload binary that N1.5 will write, from WallView with the watchdog running (`watchdog.open_timeout` for payload L). U: it boots the boot copy; check `vdd_log`, `/memory`, the command line, the time. Linux gates clocks and power domains first, so a failure may be an artefact, and the cold state after the vendor U-Boot is not covered | as N0.4 | low | automatic |
| N0.7 | `kexec` the slim loader as in N0.4 | as N0.4 | low | automatic |
| N1.1 | Repair counter in today's layout (BCB set): item 15 = 4 → reboot → expect `0x80000005` → reboot → expect `0x80010005` → set `0x80000001` | vendor storage | low: the vendor U-Boot parses vendor storage on every start; byte-compared clone | write `0x80000001` |
| N1.2 | Save the stock `boot` to the Mac, write the slim loader to `boot` with its header command line marked, run the offline check and list the header diff against `recovery` | `boot` | none for booting (BCB set) | write the stock image back |
| N1.3 | Forced start with the BCB cleared: item 15 = `0x80000005`, clear both BCB copies, reboot. Expected: the frozen loader (its log, kept by N0.2: `recovery`'s command line plus `smatekrepair=1`). If the slim loader ran instead, the counter does not force: stop and set the BCB | vendor storage, BCB | **single point:** the first parse of our `boot` header and RSCE by `board_init` (the register is 0 after the RK809 restart); a hang there needs USB, covered only by the offline check and by the same builder's image being parsed in `recovery` every day. Beyond it, a dead panel needs both the forced branch and the slim loader in normal mode to fail | BCB back, then `0x80000001` |
| N1.4 | Armed normal start: item 15 = 4, BCB cleared, reboot. Expected: the slim loader from `boot` (its log shows the marker) | vendor storage, BCB | as N1.3 for the parse; otherwise breaker | counter → `recovery` |
| N1.5 | With the BCB set, write the payload to `boot` and run the offline check. Then arm, clear the BCB and reboot; then soak, including a deliberate watchdog reset (register net) | `boot`, vendor storage, BCB | the same single point for the new header; automatic after the first code, breaker before | register or counter → `recovery` |
| N1.6 | S3 in daily use: slot images with the re-arm, the strike count and the `boot` hash (OTA release) | slots | section 4 | BCB `boot-recovery` = today's layout |

## 6. Relation to the OTA design

S3 keeps what [ota.md](ota.md) freezes: the loader in `recovery` and its interface, the partition table, `uboot` and `trust`. It changes these things, all to be agreed with the OTA thread:

1. **Writes outside the OTA design.** S3 writes `boot` and the BCB, and writes vendor storage on every boot. That last one is raw whole-disk access 1.3 MiB above the last ID block copy, outside the OTA tooling's `PARTNAME` guard. It is bootloader-area access and needs Jakub's yes for S3 as a whole.
2. **A trial takes three starts:** the new image, then the loader twice, so about 33 min instead of 22 for a slot that never becomes healthy.
3. **The breaker procedure takes three cuts**, with golden on the fourth start. M1's timing has to be measured again.
4. **The release gate and the CI loader interface test need a twin for the new path.** Issue #31 showed that the two paths behave differently.
5. **The DTB has to sit outside the ramdisk too** (payload U only).
6. **Who arms:**
   - whether `set-primary` arms is open;
   - golden (M6) and slots from before S3 never arm, which is safe;
   - with the BCB cleared, `wallview-boot android` and the loader's Android fallback no longer lead to Android, which on the development panel they have not since PR #18 (2026-11-27);
   - the M0 backup should include `boot`.
7. **Sequencing:** S3 comes after M6, and after at least one real update and one real rollback.

New panels could get S3 from the installer, because they still have USB at install time.

## 7. Boot logo

The vendor U-Boot presumably draws `logo.bmp` from the RSCE of the image it boots, as it does for stock Android. Our loader's RSCE has none.

A WallView logo in the RSCE of the `boot` image would break the invariant of section 4: the RSCE would no longer be a byte copy of `recovery`'s. It would need the DTB entry kept at sector 13 with the same size, and its own review. It is untested.

A logo from mainline U-Boot itself would need a PX30 VOP, PX30 DSI glue and an ST7701 driver: one to two weeks, impractical without a console.

## 8. Effort, gain, honest balance

| Work | Estimate |
|---|---|
| N0.1–N0.3 | about an hour of panel time plus a small slot change, no one needed |
| Payload U: board port (DT, first code, boot of the boot copy, `vdd_log`, wrapper image) | 4–6 days |
| Payload L | 2–3 days |
| Slim loader, counter tool, re-arm and strikes (with the OTA thread), CI twin | about a week |
| Trials N0.4–N1.5 with reviews | about a week |

**Gain:**
- Healthy boots skip the loader stage (size known after N0.1–N0.2).
- With payload U, our kernel no longer runs on the vendor DT except after a failure.
- With payload U, FIT checks guard against corrupt images. There is no root of trust behind them, because the vendor chain verifies nothing.

**Costs:**
- A write next to the ID block area on every boot, forever.
- Two boot paths to test.
- Longer trials and breaker procedure.
- New state in OTA.
- About three weeks of work.

**What stays closed:** the 2018 DDR blob, miniloader and BL31, and the vendor U-Boot.

A panel on the wall reboots for updates and power cuts, not daily. The gain therefore has to be large to pay for this.

## 9. With a desk unit and USB: the full chain

The full chain (TPL → SPL → BL31 → U-Boot) is safe only where MaskROM over USB is at hand. Panel 1 cannot be that unit:
- Its vendor U-Boot hangs on the mainline DTB in its `recovery`, in or after `board_init`. That is before the BOOT key check and before the repair counter (2.2).
- No eMMC test point is known outside the shields. A contributor removed the clip-on SoC shield on another 86 and confirmed the [UART console](board-nspanel-pro-86.md#debug-console). This does not establish a MaskROM recovery path.
- A UART would show where the hang happens, but it helps only if U-Boot reaches its autoboot prompt first.

A second NSPanel Pro 86 on the desk would be the test unit. Even then, writing the result onto the wall panel stays a first-stage write without a way back.

For that case, in short:
- **U-Boot v2026.10** has the PX30: TPL with open DRAM init (333 MHz, one DRAM type per build), SPL, binman, rockusb, fastboot, UMS, bootcount, Android A/B, FIT signatures, RK8xx and SARADC. It has no PX30 VOP or DSI glue, and the inno USB2 PHY driver has no PX30 entry (our DT carries the RK3328 fallback).
- **TF-A v2.15** has PSCI and sets `CRU_GLB_RST_CON`, but has no DRAM frequency calls. 666 MHz therefore needs rkbin's `px30_bl31_v1.37.elf` (its compatibility with patch `0005` is unknown) or an open TPL trained at 666 MHz ([DRAM at 666 MHz with an open boot chain](dram-666-open.md)). rkbin's only DDR blob is `px30_ddr_333MHz_v2.12.bin`.
- **MaskROM by software:** the vendor and rkbin DDR blobs return to the BootROM in download mode when the register holds `0xEF08A53C` and the boot source is not USB. The mainline TPL does too, without the USB exemption. The vendor U-Boot writes that value on `rkdeveloptool rd 3` in Loader mode. A desk unit can thus boot the whole chain from RAM (`rockchip-ramboot.config`, `rkdeveloptool db`) before anything is written.
- **Rules for an own first stage:**
  - the escape (boot mode register, skipped over USB) runs first; the production chain does not read the BOOT key in the TPL or SPL ([write procedure](open-boot-chain-write.md#4a-no-write-evidence-required-before-s1));
  - failures end in download mode instead of `hang()`;
  - only `idbloader.img` is written, never `u-boot-rockchip.bin`, which overwrites ID block copies 2–5 and vendor storage;
  - the header sector is written last;
  - the binaries written are exactly those booted from RAM.

## Open questions

- How long is the loader stage on a real boot (N0.1, N0.2), and when does the system counter start?
- Does a watchdog reset keep the PMU GRF (N0.3)?
- Does the forced branch work with the BCB cleared as read from the disassembly (N1.1, N1.3)?
- What `vdd_log` and watchdog clock does the vendor U-Boot leave after a power-up (N1.5)?
- Which payload, which DTB location, and which re-arm and strike rules does the OTA thread prefer?

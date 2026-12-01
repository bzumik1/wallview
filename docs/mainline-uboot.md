# Mainline U-Boot: analysis and plan without USB

Status 2026-12-02: analysis. Nothing in this document has been run on a panel. Facts about the vendor firmware come from disassembling panel 2's vendor U-Boot (`uboot` copy 1, build of 2024-12-09, offsets below are its load addresses), from the panel 2 eMMC backup, and from read-only looks at panel 2 on 2026-12-01 (partition headers, BCB, vendor storage, boot mode register). Other sources: U-Boot v2026.10, TF-A v2.15 and rkbin (2026-06-26) in the build VM.

Read first: [OTA design](ota.md), [incident 2026-11-11](incident-2026-11-11-recovery-boot.md), [bring-up guide](bring-up-guide.md#two-stage-boot), [phase 0 findings](phase0-findings.md#vendor-u-boot-behaviour), [test log](test-log.md).

## Summary

The development panel hangs on the wall: no USB, no BOOT button, so neither Loader mode nor MaskROM. A step is acceptable only if each failure ends in a running system **automatically** (watchdog, boot counter, a choice the vendor U-Boot makes by itself) or, at worst, after **Jakub cuts the power at the breaker**, as accepted in the [OTA design](ota.md#migration-of-the-development-panel). No step may end where only Loader mode helps.

- **Replacing TPL/SPL, i.e. the full mainline chain: no safe way without USB.** The BootROM runs the first stage straight from the eMMC. Nothing runs before it that could choose between old and new code, and after a reset the watchdog is off, so a hang stays a hang and a reset runs the same code again. A new first stage can only be tried without writing it through MaskROM over USB, and a bad one can only be repaired through MaskROM over USB.
- **Replacing the vendor U-Boot binary in `uboot` (or BL31 in `trust`): no safe way either**, for the same reason: the vendor miniloader always loads it, and nothing before it reads a key or a counter.
- **Chainloading mainline U-Boot proper from our loader: possible but pointless.** It adds a stage instead of removing one. It is useful only as a test harness (`kexec`, step N0.3).
- **Chainloading mainline U-Boot proper from the vendor U-Boot: possible, with a safety net that does not depend on the new image.** Besides the BCB, the vendor U-Boot has two selectors of its own (section 2): the boot mode register, read once and cleared, and a vendor repair counter in vendor storage that forces `recovery` while its low 16 bits are 5.
  - The layout "S3": BCB cleared, `boot` holds mainline U-Boot proper wrapped like our loader (vendor DTB in RSCE), and `recovery` keeps the frozen loader unchanged.
  - Linux arms the repair counter after every healthy boot. So the start after any failed boot goes to the frozen loader.
  - S3 writes `boot`, the BCB and vendor storage, and does not touch the partition table, `uboot`, `trust` or `recovery`.
  - In every step the worst case is a breaker cut. The panel can only end up dead if two independent mechanisms fail at the same time.
- **Gain of S3:**
  - Healthy boots skip the loader stage, which is a full kernel boot on the vendor DT plus `kexec`. Its share of the 34 s reboot was never measured.
  - Our kernel no longer runs on the vendor DT except after a failure.
  - U-Boot can verify signed images later.

  The vendor DDR blob, miniloader, BL31 v1.3 and the vendor U-Boot stay. DRAM switching to 666 MHz therefore works as today, and the vendor U-Boot's own boot time stays too.
- **Recommendation:**
  1. Measure first how long the loader stage takes. This writes nothing (step N0.2).
  2. If S3 saves several seconds per boot (5 s or more), port U-Boot and run the trials that write nothing (N0) now. Run the writes of S3 (N1) after step M6 of the OTA migration, each one with Jakub's yes. If it saves less, park mainline U-Boot.
  3. Do the full open chain only on a second unit on a desk with USB. Panel 1 cannot be that unit (section 9).

## 1. How the panel boots today

`BootROM → ID block (vendor DDR blob + miniloader) → vendor U-Boot 2017.09 (uboot) + vendor BL31 (trust) → BCB boot-recovery → recovery = loader (our kernel, initramfs, vendor DTB) → WALLVIEW-TRIES → kexec into the boot copy in cache, or golden in backup, with our DTB`.

| Where | Content (panel 2) |
|---|---|
| sectors 64–358, copies at 1088, 2112, 3136, 4160 | ID block: RC4 header, DDR blob "DDR Version 1.10 20181114", miniloader built 6 Mar 2019 |
| 4455–7167, 7680–16383 | empty |
| 7168–7679 | Rockchip vendor storage: four 64 KiB copies, per-device items 1, 3, 7, 8, 14 and the repair counter (item 15) |
| `uboot` 16384 (4 MiB) | vendor U-Boot 2017.09, Rockchip `LOADER` format, four 1 MiB copies |
| `trust` 24576 (4 MiB) | BL31 "v1.3(debug):1b8f3f9" (6 Jul 2018), OP-TEE at `0x08400000` (the hole in our `/memory` node) |
| `misc` (4 MiB) | BCB `boot-recovery` at offsets 0 and 16 KiB; 2044 proven slot, 2045 supervisor counter, 2046 `WALLVIEW-TRIES`, 2047 reboot test marker; 2048–8191 logs |
| `resource`, `kernel` | stock Rockchip-format resource and kernel; not used by the Android boot path |
| `boot` (32 MiB) | stock Android boot image: kernel 19.7 MB (uncompressed arm64 `Image`), ramdisk 1.4 MB, RSCE 1.0 MiB with `rk-kernel.dtb`, `logo.bmp`, `logo1–3.bmp` and battery images |
| `recovery` (64 MiB) | loader `402160a`: kernel 30.3 MB, ramdisk 9.5 MB, RSCE 80 KiB with `rk-kernel.dtb` only (byte-identical, SHA-256, to the stock one in `boot`) |
| `smatek` (16 MiB) | empty on both units |

The [OTA design](ota.md#boot-chain) freezes this loader: it never writes `recovery`, `uboot`, `trust` or the partition table, and keeps `boot`, `kernel` and `resource` untouched.

## 2. What the vendor U-Boot decides

From the disassembly of `android_bootloader_boot_flow` (0x21d81c), `rockchip_get_boot_mode` (0x220580) and the vendor part of `board_late_init` (around 0x202338):

**Which partition.** The first matching rule wins:
1. Environment `reboot_mode` = `recovery` (set only by the repair counter below) → `recovery`.
2. BCB command `boot-recovery` at `misc` offset 16 KiB (both functions read there; the copy at offset 0 is read only by our `init`) → `recovery`. The boot mode register is neither read nor cleared.
3. Otherwise the boot mode register `0xff010200` is read and **overwritten with `BOOT_NORMAL` (`0x5242C300`)**:
   - `0x5242C303` → `recovery`;
   - `…C301` → Loader mode, `…C309` → fastboot, `…C30C` → UMS, `…C30B` → charging (all of them need USB on the wall);
   - anything else, including 0 after a power-up → `boot`.

`bootonce-bootloader` in the BCB means fastboot and must never be used.

Rule 3 is the one-shot that the reboot-mode test of 2026-11-25 used: register `0x5242C303` plus a reset that keeps the PMU GRF selected `recovery` once (see the [test log](test-log.md)). Our kernels restart through the RK809, which clears the register.

**What the mode changes.** In `android_bootloader_boot_flow` the mode only picks the partition name, also for the RSCE that supplies the DTB. The command line additions are the same in both modes: `androidboot.serialno`, `androidboot.oem_unlocked`, the slot suffix (empty) and, in `rockchip_get_boot_mode`, `smatekroserialno` from the `keypart`/`STSN` partitions. The binary contains no `skip_initramfs` and no AVB verification (no `vbmeta` or libavb strings). Two other differences:
- The charge logic runs only in the modes "charging" and "none" (register 0 after a power-up). The vendor DTB has `rockchip,uboot-charge-on = <0>`, the same as stock, which goes through this path after every power cut.
- In rule 3 the vendor U-Boot itself boots `boot`, which is what stock Android does on every start.

**The repair counter** is vendor storage item 15. It is checked on every start, in every mode, before the partition is chosen:
- **Low 16 bits = 5:** append `smatekrepair=1` to the command line, set `reboot_mode=recovery` (rule 1, which overrides the BCB and the register), add 1 to bits 16–23, write.
- **Otherwise, bit 31 clear:** value + 1 with bit 31 set, write.
- **Otherwise:** nothing, no write.

So "armed" (value 4) gives exactly one normal start (the value becomes `0x80000005`), and every following start is forced into `recovery` until someone writes the item again. Panel 2 holds `0x80000001` (version 44), so under WallView the counter never changes. The earlier statement that vendor storage changes on every boot was wrong. Android presumably clears bit 31 after a good boot, and the forced start after five failed ones is Smatek's repair mode.

Vendor storage itself (init at 0x202b4c): of the four copies, the one with tag `RKVD` and the highest version whose trailer repeats that version is used. A write goes to the next copy. If no copy is valid, the item read fails and the counter is skipped.

**The DTB** comes from the RSCE of the image being booted, and the vendor U-Boot binds its own drivers from it. It hangs on a mainline DTB (panel 1, [incident 2026-11-11](incident-2026-11-11-recovery-boot.md)). Every image the vendor U-Boot boots must carry the vendor DTB.

**Size:** `boot` is 32 MiB, and the installed loader image (39.8 MB) does not fit.

## 3. What can be replaced without USB

| Part | Started by | Safe without USB | Why |
|---|---|---|---|
| TPL/SPL (ID block) | BootROM, every start | no | nothing before it chooses or watches; it cannot be tried without MaskROM; the fallback to ID block copy 2 (unverified) covers only an invalid header, not a hang |
| U-Boot in `uboot`, BL31 in `trust` | miniloader, every start | no | the same; nothing before them reads a key or a counter that could pick another image |
| mainline U-Boot proper, `kexec`ed by our loader or from WallView | Linux | yes | a test harness; adds a stage |
| mainline U-Boot proper in `boot` (S3) | vendor U-Boot | yes | the repair counter sends the start after a failed one to the frozen loader |
| a faster loader | vendor U-Boot | in the S3 layout | `recovery` is frozen; a new loader would go into `boot` the same way |

## 4. S3: mainline U-Boot proper after the vendor U-Boot

**Layout:**
- BCB cleared (both copies);
- `boot` = Android boot image v0 (page size 2048) holding `u-boot.bin` as kernel, a small dummy ramdisk, and the loader's RSCE (vendor DTB) as second stage;
- `recovery` = the frozen loader, unchanged;
- repair counter = 4 (armed) while the system is healthy.

**A normal start:** the vendor U-Boot moves the counter to `0x80000005`, finds no BCB, finds a power-up 0 or `BOOT_NORMAL` in the register, and boots `boot` with the vendor DTB → mainline U-Boot proper → the boot copy in `cache` with our DTB → WallView. Once WallView is healthy, Linux sets `WALLVIEW-TRIES` to 0 and re-arms the counter to 4.

**After a failed start:** the counter still reads 5 → `recovery` → the frozen loader, which counts, picks the boot copy or golden, and runs the existing rollback logic. Mainline U-Boot only ever handles the healthy case.

| Failure | Result | Way back |
|---|---|---|
| vendor U-Boot or mainline U-Boot hangs before the watchdog is started | nothing resets | breaker cut → forced `recovery` |
| mainline U-Boot hangs or fails after starting the watchdog, or finds anything unexpected and resets | reset | automatic → forced `recovery` |
| slot kernel or userspace fails | watchdog, guard or panic reset; a hang before the `dw_wdt` probe needs the breaker, as today | → forced `recovery` → loader counts |
| Linux cannot re-arm the counter (write or read-back fails) | it writes the BCB `boot-recovery` | today's layout |
| power lost while the vendor U-Boot writes the counter | the previous copy (armed, 4) wins | the same start repeats |
| all four vendor storage copies invalid **and** mainline U-Boot hangs before the watchdog | no forced `recovery`, `boot` on every start | none without USB (residual) |

**What mainline U-Boot proper must do:**
- **Build.**
  - `POSITION_INDEPENDENT`, `LINUX_KERNEL_IMAGE_HEADER` (a hidden symbol: a local `select`, for U-Boot proper only).
  - No `MMC_WRITE`, `ENV_IS_NOWHERE`, no watchdog driver, `ROCKCHIP_BOOT_MODE_REG` 0 (no download-key check), no fastboot or rockusb.
  - Our DT with a `-u-boot.dtsi`.
  - `ARCH_FIXUP_FDT_MEMORY` off, so that the kernel gets our `/memory` with the OP-TEE hole at `0x08400000`, and U-Boot's relocation and malloc stay clear of that hole and of the vendor BL31.

  Tried in the VM on 2026-12-02 with `evb-px30` and v2026.10: `make u-boot.bin` gives 659 KB with a valid arm64 `Image` header. TPL and SPL do not link with the header selected (it is a plain `#if defined` in `start.S`). S3 does not need them.
- **First code.** Before anything else, start `dw_wdt` (clock gate open, longest timeout, about 21 s) and never feed it. The slot kernel adopts the running watchdog.
- **Boot the healthy case only.**
  - Read `WALLVIEW-TRIES` (never write it); anything but 0 → `reset`.
  - Load the boot copy at `cache` offset 0: kernel, ramdisk, command line (header bytes 64–575 plus ` wallview.slot=primary`, as the loader does), and our DTB. The DTB has to sit where U-Boot can read it: header `second` or a boot image v2 `dtb` section. The frozen loader ignores both; the format is decided with the OTA thread.
  - Make sure `vdd_log` (RK809 DCDC1) is at least 1.1 V before `booti`, because patch `0005` raises DRAM to 666 MHz in a `subsys_initcall` before the RK809 driver probes. If U-Boot cannot set or confirm the voltage, it resets. It passes the value it found on the command line so that the first runs show what the vendor U-Boot leaves.
- **Entry.** The vendor U-Boot jumps to the `Image` at EL2 with the MMU off and `x0` = the vendor DTB. U-Boot ignores that DTB.

**Linux side:**
- The repair counter is re-armed only by the tool that sets `WALLVIEW-TRIES` to 0 and at the same moment (the OTA state tool), so that a slot that never becomes healthy is never booted again through mainline U-Boot.
- The tool writes one vendor storage copy (the next one, version + 1, every other item byte for byte), reads it back, and refuses unless at least two other copies are valid.

## 5. Plan

Every step that changes the panel runs under the panel lock with `Start`/`Done` in issue #7. Every N1 step needs Jakub's explicit yes and an independent review before it runs. While the BCB is set, the repair counter and `boot` have no effect on which partition boots (rule 2 wins).

| Step | What | Writes | Risk | Way back |
|---|---|---|---|---|
| N0.1 | Build mainline U-Boot proper (section 4) and the slim loader: the installed loader's kernel, RSCE and `init`, with the initramfs reduced to the files the loader stage uses, taken from the installed image; at most 32 MiB in total (3 MiB left for the ramdisk) | VM only | none | — |
| N0.2 | Measure the loader stage: slots keep the loader's own log (`misc` log slot 1, with its `uptime`) before they overwrite it, and log the arm64 system counter at `init` start | slot image change through the OTA release path | none | — |
| N0.3 | `kexec` mainline U-Boot proper from WallView, with the watchdog running: it boots the boot copy. Check `vdd_log`, `/memory`, command line and timing. Linux gates clocks and power domains before `kexec`, so a failure here may be an artefact | nothing | low | automatic: watchdog → loader |
| N0.4 | `kexec` the slim loader with a watchdog-enabled copy of the vendor DTB (the [test log](test-log.md) method of 2026-11-26): it must start the boot copy | nothing | low | automatic |
| N1.1 | Repair counter in today's layout: item 15 = 4 → reboot → expect `0x80000005` → reboot → expect `0x80010005` (the forced branch ran; the BCB selected `recovery` anyway) → item 15 = `0x80000001` | vendor storage | none for the boot (BCB set); the write itself checked by read-back | write `0x80000001` |
| N1.2 | Save the stock `boot` to the Mac, write the slim loader to `boot`, read it back | `boot` | none (BCB set) | write the stock image back |
| N1.3 | Forced `recovery` with the BCB cleared: item 15 = 5, clear the BCB, reboot. Expected: `recovery` (bits 16–23 increment). If they did not, the slim loader booted from `boot`: the counter does not work as read, S3 stops, BCB back | vendor storage, BCB | dead panel only if the forced branch **and** the slim loader in normal mode both fail | BCB back, then item 15 = `0x80000001` |
| N1.4 | Normal mode, armed: item 15 = 4, BCB cleared, reboot. Expected: the slim loader from `boot` starts the boot copy | vendor storage, BCB | breaker | forced `recovery` |
| N1.5 | Write mainline U-Boot (the N0.3 binary) to `boot`, arm, clear the BCB, reboot; then a soak of many reboots | `boot`, vendor storage, BCB | automatic once the watchdog runs, breaker before | forced `recovery` |
| N1.6 | S3 in daily use: slot images with the re-arm (OTA release) | slots | as section 4 | BCB `boot-recovery` = today's layout |

N1.3 runs the forced branch with a known-good image behind it in `boot`. N1.4 runs the normal-mode path with our own kernel, with the forced branch already shown behind it. N1.5 changes only the image. Without the re-arm in the slots (before N1.6), every start after the first mainline one is forced into `recovery`, which is today's path.

## 6. Relation to the OTA design

S3 keeps everything that [ota.md](ota.md) freezes: the loader in `recovery`, its interface, the partition table, `uboot`, `trust`, and `misc` beyond the BCB. It changes four things that need agreement with the OTA thread:
1. **DTB in the image.** Slot boot images carry the DTB also outside the ramdisk (header `second` or v2 `dtb`), built by the image builder.
2. **Re-arming the counter.** The state tool that resets `WALLVIEW-TRIES` also re-arms the repair counter. Vendor storage becomes a second write target with its own format and checks.
3. **Breaker procedure.** It needs one more power cut, because the start after the first cut is forced into the loader, which then counts as before. The table in [ota.md](ota.md#breaker-procedure) changes.
4. **`boot` and the BCB.** They get written, and the meaning of a cleared BCB changes: today it means "Android", in S3 it is the normal state. `wallview-boot android` and the loader's Android fallback no longer lead to Android; after M2 they would not anyway. The M0 backup should include `boot`.

S3 comes after M6, when the A/B system and the new golden have proven themselves on the loader path.

For new panels the installer could set up S3 directly: they still have USB at install time.

## 7. Boot logo

In S3 the logo costs no U-Boot code. The vendor U-Boot presumably draws `logo.bmp` from the RSCE of the image it boots, as for stock Android. Our loader's RSCE has no logo. A WallView `logo.bmp` (8-bit, 480 × 480, like the stock one) in the RSCE of the `boot` image would show about a second after power-up. This is untested; the kernel's splash takes over later, possibly with a blink when the kernel resets the panel. A logo from mainline U-Boot itself would need a PX30 VOP, PX30 DSI glue and an ST7701 driver (one to two weeks, impractical without a console).

## 8. Effort and gain

| Work | Estimate |
|---|---|
| Measurement N0.2 | half a day plus a slot release |
| Board port of U-Boot proper: DT, early watchdog, boot of the boot copy, `vdd_log`, wrapper image | 4–6 days |
| Slim loader | 1–2 days |
| Counter tool and re-arm (with the OTA thread) | 2–3 days |
| Trials N0.3–N1.5 with reviews | about a week |

**Gain:**
- Healthy boots skip a full kernel boot on the vendor DT, `kexec` and the unpacking of the slot. N0.2 says how much that is.
- The issue #31 class (our kernel on the vendor DT) remains only on the fallback path.
- U-Boot can verify signed FIT images later.
- Optionally a boot logo.

**Costs:** three writes outside the OTA design, the counter as a new mechanism, a U-Boot to maintain.

**What stays closed:** the 2018 DDR blob, miniloader and BL31, and the vendor U-Boot.

## 9. With a desk unit and USB: the full chain

The full chain (TPL → SPL → BL31 → U-Boot) is safe only where MaskROM over USB is at hand. Panel 1 cannot be that unit:
- its vendor U-Boot hangs on the mainline DTB in its `recovery`, in or after `board_init`, before the BOOT key check and probably before the repair counter in `board_late_init`;
- no eMMC line is reachable outside the shields;
- the shield cannot be removed by the owner ([incident 2026-11-11](incident-2026-11-11-recovery-boot.md)).

A UART would show where the hang happens, but it helps only if U-Boot reaches its autoboot prompt first. A second NSPanel Pro 86 on the desk would be the test unit. Even then, writing the result onto the wall panel stays a write to the first stage without a way back.

What the earlier analysis found for that case, in short:
- **Upstream.**
  - U-Boot v2026.10 has the PX30: TPL with open DRAM init (333 MHz, one DRAM type per build), SPL, binman, rockusb, fastboot, UMS, bootcount, Android A/B, FIT signatures, RK8xx, SARADC.
  - It has no PX30 VOP or DSI glue, and the inno USB2 PHY driver has no PX30 entry (our DT carries the RK3328 fallback).
  - TF-A v2.15 has PSCI and sets `CRU_GLB_RST_CON`, but has no DRAM frequency calls.
  - rkbin has only `px30_ddr_333MHz_v2.12.bin`, whose frequency cannot be changed, and `px30_bl31_v1.37.elf`, which has DRAM frequency handlers whose compatibility with patch `0005` is unknown.
- **DRAM at 666 MHz** then needs rkbin's BL31 (or the open TPL trained at 666 MHz, research); upstream TF-A means 333 MHz and half the bandwidth.
- **MaskROM by software.**
  - The vendor DDR blob and the rkbin DDR blob return to the BootROM in download mode when the register holds `0xEF08A53C` and the boot source is not USB. The mainline TPL does too, but without the USB exemption.
  - The vendor U-Boot writes that value on `rkdeveloptool rd 3` in Loader mode.
  - On a desk unit this allows a RAM boot of the whole chain (`rockchip-ramboot.config`, `rkdeveloptool db`) before anything is written.
- **Design rules for an own first stage:**
  - The escape (register and BOOT key, skipped over USB) runs before anything else.
  - Failures end in download mode instead of `hang()`.
  - Only `idbloader.img` is written, never `u-boot-rockchip.bin`, which would overwrite ID block copies 2–5 and vendor storage.
  - The header sector is written last.
  - The binaries written are exactly the ones booted from RAM.

## Open questions

- How long does the loader stage take (N0.2), and is S3 worth it?
- Does the forced branch of the repair counter work with the BCB cleared as read from the disassembly (N1.1, N1.3)?
- What `vdd_log` does the vendor U-Boot leave after a power-up (N1.5 passes it on the command line)?
- Does the vendor U-Boot boot a 659 KB `Image` with text offset 0 from `boot` without complaint (N1.5; it boots the 30 MB loader `Image` the same way)?
- Which DTB location and which counter re-arm rule does the OTA thread prefer?

# NSPanel Pro 86 (Gen1) — backup and bring-up history

> [!WARNING]
> **Stop after the read-only backup. Do not write to a stock panel.** The old steps overwrite `recovery` and the loader writes to `misc`. The code suggests the panel would then reboot before login. We have not tried this on a fresh panel ([#251](https://github.com/bzumik1/wallview/issues/251)). There is no verified [return to stock](#going-back-to-stock). If you already attempted a write, [stop here](recovery.md#if-a-write-failed).

## What changes on the panel

| Path | What it changes |
|---|---|
| [Inventory and full backup](#step-1-full-backup) | Reads the eMMC and saves files on the computer. |
| Historical test with a boot image alone | Replaced Android `recovery` and logged to `misc`. The current loader counts starts in `misc` and clears the boot control block (BCB) there if neither slot loads. A boot image alone has no kiosk root file system. |
| Legacy slots with the vendor bootloader | Used `recovery` for the loader, `cache` for primary and data, `backup` for golden rescue and `misc` for boot control and logs. A full development image can [format `userdata`](wallview-os.md#browser-file-system-userdata) even with WebKit selected, erasing Android apps and data. An earlier Chromium experiment also replaced `system`. |
| [A/B migration](wallview-os.md#emmc-layout) | Reuses the loader, rescue and data areas. Writes the boot copy in `cache`, state in `metadata`, slot A in `stback` and slot B in `system`. This replaces Android. A/B updates require an existing compatible installation. |
| [Open boot chain experiment](open-boot-chain-write.md#1-what-gets-written) | Also wrote bootloader sectors before the first partition and part of `smatek`. Legacy recovery assumptions do not apply. |

An eMMC backup does not cover the separate touch controller or radio. Upgrading the [factory radio firmware](zigbee-radio-firmware.md#way-back) is one-way.

## What you need

- **Disconnect mains at the breaker before removing the panel. Never connect mains while it is open.** The internal micro-USB port and BOOT button require opening the panel. If you cannot isolate it safely, stop.
- A USB data cable and a Mac or Linux PC with [`rkdeveloptool`](dev-environment.md#test-station-macos-on-apple-silicon) and `shasum`. On Linux you can substitute `sha256sum` for `shasum -a 256` throughout.
- An empty private directory with space for an 8 GB file and a second disk for a verified copy. Keep earlier backups separate.

## Step 1: full backup

**Read only.** Isolate mains at the breaker before removal. Never connect mains while the panel is open. Check [what you need](#what-you-need) first. On a new unit, back up before connecting to Wi-Fi or eWeLink. Run these commands on the computer in the empty directory. Stop on any error, unexpected output or incomplete read. Never publish a backup.

1. Hold BOOT, plug the panel into the PC and release BOOT. Run `rkdeveloptool ld`. Continue only if it lists just the intended device in `Loader` mode.
2. Record the capacity and partition table.

   ```sh
   rkdeveloptool rfi > flash-info.txt
   rkdeveloptool ppt > partitions-gpt.txt
   ```

   Check both files. The following numbers apply only to the [surveyed layout](phase0-findings.md#partition-table-gpt) with **15,269,888 sectors of 512 bytes**. Compare the partition names and start sectors. `rkdeveloptool ppt` prints the start sectors in hexadecimal (for example, `cache` at `0008C000` is decimal 573440). If the count or layout differs, stop here.
3. Read the whole eMMC and check the length. Expect **7,818,182,656 bytes**.

   ```sh
   rkdeveloptool rl 0 15269888 nspanel-emmc-full.img
   wc -c < nspanel-emmc-full.img
   ```

4. Read the first 100 MiB again. Check for **104,857,600 bytes**, then compare the two SHA-256 digests. They must match. This checks only the start of the image.

   ```sh
   rkdeveloptool rl 0 204800 head.img
   wc -c < head.img
   head -c 104857600 nspanel-emmc-full.img | shasum -a 256
   shasum -a 256 head.img
   ```

5. Calculate the full image checksum with `shasum -a 256 nspanel-emmc-full.img > nspanel-emmc-full.img.sha256`. Copy the image, checksum and inventory to the second disk. In that copy's directory run `shasum -a 256 -c nspanel-emmc-full.img.sha256` and check for `OK`.

**Stop here on stock firmware.** The rest of this page covers earlier experiments and existing installations, including a [read-only log check](#logs-without-a-network).

## How the vendor U-Boot is used

On the [surveyed vendor firmware](phase0-findings.md#vendor-u-boot-behaviour), with an empty BCB, a normal start selected Android. Holding BOOT with a PC selected USB Loader mode. With a dedicated charger, BOOT selected `recovery` for one start. That selection did not prevent the code it started from writing to the eMMC.

The vendor U-Boot hangs on the mainline device tree and can stop responding to BOOT ([incident report](incident-2026-11-11-recovery-boot.md#update-2026-11-25-root-cause)). The [two-stage boot](#two-stage-boot) keeps the vendor device tree for U-Boot.

<a name="step-2-build-the-test-image"></a>
<a name="step-3-write-recovery"></a>
<a name="step-4-boot-it-once"></a>
<a name="step-5-log-in"></a>
<a name="step-6-iterate-with-kexec"></a>
<a name="step-7-autoboot-and-assembly"></a>

## Steps 2–7 are history

**Do not follow the old installation steps on a stock panel.** The [original experiment](test-log.md#2026-11-25--panel-2-one-shot-boot-via-charger--boot) wrote a test image to `recovery` and started it once. It relied on reaching Wi-Fi and SSH before installing the slots for automatic boot.

The [current image](dev-environment.md#test-image-through-the-vendor-u-boot) starts as a loader on the vendor device tree. It needs a bootable slot in `cache` or `backup`. Neither was present on the surveyed stock units. From the [loader code](../initramfs/init), we expect it to record the attempt in `misc`, clear the BCB and reboot before login. Android may then start and restore the stock `recovery`. We have not tried this sequence on a fresh panel ([#251](https://github.com/bzumik1/wallview/issues/251)). Repeating the one-shot boot cannot supply a missing slot.

On a running development panel, [`tools/kexec-panel.sh`](../tools/kexec-panel.sh) used SSH to load a kernel and initramfs into RAM. With `/proc/kcore` it used `kexec_load` and a device tree with the running memory fixups. Otherwise `kexec_file_load` kept the running device tree. This depended on an already working system. See [local image inputs](dev-environment.md#local-build-inputs) and [Bluetooth firmware extraction](dev-environment.md#optional-bluetooth-firmware-from-your-own-backup).

## Two-stage boot

The `recovery` partition holds the **loader**. U-Boot boots it with the vendor DTB (from `RSCE` block 13). Our kernel boots with that DTB far enough to run `init`, which sees model `Rockchip PX30 evb ddr3 board` instead of `Sonoff NSPanel Pro` and acts as a loader: it reads kernel, ramdisk and command line of an image slot from the eMMC (Android boot image header), adds `wallview.slot=<slot>` and starts it with `kexec -c` and our DTB. The DTB is taken from the slot's own ramdisk (`boot/wallview.dtb`), so a slot update also updates the device tree; the loader's own copy is only a fallback. Our DTS contains the `/memory` node with the same ranges the vendor U-Boot reports, which `kexec_load` needs.

The loader is separate from the slots. An ordinary slot update leaves it in place.

## Autoboot, slots and fallbacks

**Reference for existing legacy installations only.** [Check the layout](recovery.md#identify-the-layout) before interpreting the slot names. On the A/B layout, after the [migration](ota.md#migration-of-the-development-panel), `cache` 0–64 MiB holds the boot copy of the active slot, golden is a rescue system that repairs the boot copy and retries or switches slots, golden resets the counter itself, as do the good slot's mark-good and `wallview-state userspace-up` ([counter writers](ota.md#counter-writers)), and updates are RAUC bundles; `wallview-boot install`, `promote` and `install-panel.sh` are not used in normal operation there, since they bypass the state record ([WallView OS: eMMC layout](wallview-os.md#emmc-layout), [OTA: golden](ota.md#golden)).

For an assembled panel (no BOOT button, no USB, mains power) the BCB `boot-recovery` is written to `misc`; U-Boot then selects `recovery` on every power-up, still running on the vendor DTB. BOOT + PC still gives Loader mode with the BCB set (tested).

| Slot | Partition | Purpose |
|---|---|---|
| `loader` | `recovery` (64 MB) | the loader; not updated over the network |
| `primary` | `cache` (384 MB, Android's cache, unused while Android does not run) | current image |
| `golden` | `backup` (112 MB, unused by the stock firmware, all zeros on both units) | copy of the last `primary` that booted with Wi-Fi |

The loader keeps a boot counter in `misc` sector 2046 (`WALLVIEW-TRIES=<n>`; anything that is not a plain number reads as 0):

| Counter after increment | Loader tries |
|---|---|
| 1–2 | `primary`, then `golden` if `primary` cannot be loaded |
| 3 and more | `golden`, then `primary` |
| no slot loadable | clears the BCB and reboots: a normal power-up, which starts Android only while `system` still holds it, as expected on a stock unit ([#251](https://github.com/bzumik1/wallview/issues/251)). On the A/B layout `system` is slot B: a boot loop or a stop in Loader mode instead ([OTA failure table](ota.md#power-cut-or-failure-at-each-step)). From the code, not tried on a panel |

On the legacy layout `golden` is sticky: only a healthy `primary` boot resets the counter (the health supervisor, see [Unattended recovery](wallview-os.md#unattended-recovery)), so after two failed `primary` boots the panel stays on `golden` until `wallview-boot reset`. This assumes at least one slot remains loadable.

Health and recovery in the WallView stage:

- The hardware watchdog (`dw_wdt`, about 21 s, cannot be stopped once running) is started by the slot kernel itself when its driver probes, about a second into the boot (`dw_wdt.start_at_boot=1` on the command line, patch `0009`). It logs `dw_wdt ff1e0000.watchdog: started at boot`, and `/sys/module/dw_wdt/parameters/start_at_boot` shows the setting. Until the busybox `watchdog` daemon opens the device, which `init` starts right after mounting devtmpfs, the kernel feeds it until `watchdog.open_timeout=60` s after the probe. A hang of the kernel after the probe, of the initramfs before the daemon starts, or of `init` later ends in a reset: a dead kernel within about 21 s, an initramfs that never starts the daemon about 60 s after the probe (tested before the patch: 67 s from stopping the daemon to WallView again). If the driver started the watchdog and then fails to register it, nothing feeds it and the board resets within about 21 s; on a slot that repeats, the loader reaches golden. The loader itself runs with the vendor DTB, which has no watchdog node, so the loader phase and the slot kernel's first second before the probe are not covered. Slot images built before the patch only start the watchdog with the daemon.
- `panic=5` restarts after a kernel panic (tested: 61 s).
- If `wlan0` does not appear, the SDIO controller is unbound and bound again, which power-cycles the RTL8723DS through `mmc-pwrseq` (up to three times). After `kexec` the chip sometimes fails with `failed to dump efuse logical map`.
- Without an address for 10 minutes the panel reboots, but only when autoboot is enabled (otherwise a reboot would be a normal power-up as in the `no slot loadable` row above: Android while `system` still holds it, on the A/B layout no system that starts).
- In the root file system of `primary`, the health supervisor watches Wi-Fi, the browser, the display and the boot itself, and restarts, resets or reboots with backoff ([Unattended recovery](wallview-os.md#unattended-recovery)).

Legacy `wallview-boot` command reference. **Do not use these commands to install or restore a panel.**

| Command | Effect |
|---|---|
| `wallview-boot status` | checksums of the three slots, BCB and counter |
| `wallview-boot linux` | write BCB `boot-recovery` (autoboot WallView) |
| `wallview-boot android` | clears the BCB. This can leave the panel unable to boot and does not restore Android or its data. |
| `wallview-boot reset` | counter to 0 |
| `wallview-boot confirm` | counter to 0 unless it is above 2 (a pending `rescue`) |
| `wallview-boot rescue` | counter to 99: the next boots start `golden` until `reset` |
| `wallview-boot install <loader\|primary\|golden> <image> <sha256>` | write an image to a slot and verify it by reading back |
| `wallview-boot promote` | copy the boot image from `primary` to `golden` and verify |
| `wallview-boot health <n>` / `wallview-boot proven <identity>` | health supervisor reboot counter / proven-slot marker |
| `wallview-boot reboot [--force] [--reset-tries] [--health <n>] <reason>` | reboot with the hardware watchdog armed, see [Unattended recovery](wallview-os.md#wallview-boot-reboot) |

Never overwrite a running root file system. When the legacy primary was overwritten while mounted, programs failed with “Structure needs cleaning” and even SSH stopped working. The [legacy update procedure](wallview-os.md#building-and-installing-a-full-slot) used golden as a temporary running system. On A/B, use the [OTA update path](ota.md#agent-and-home-assistant).

Never use `kexec` to start the vendor device tree with a running watchdog. The loader does not feed it and may reset before it can start a slot.

## Logs without a network

`init` stores logs in unused space of `misc` (it never touches the BCB area; only `wallview-boot` and the loader fallback do):

| `misc` sectors | Content |
|---|---|
| 0–63 | BCB (`boot-recovery` at offsets 0 and 16 KiB) |
| 2044 | proven-slot marker of the health supervisor (`WALLVIEW-PROVEN=<identity>`) |
| 2045 | consecutive reboots by the health supervisor (`WALLVIEW-HEALTH=<n>`) |
| 2046 | boot counter (`WALLVIEW-TRIES=<n>`) |
| 2047 | marker for the one-shot reboot test (`WALLVIEW-RBTEST`) |
| 2048–4095 | log slot 1: basic log at start |
| 4096–6143 | log slot 2: full log after 15 s |
| 6144–8191 | log slot 3: full log after 60 s |

Only on the [surveyed layout](phase0-findings.md#partition-table-gpt), with `misc` starting at sector 32768 and spanning 8192 sectors, use Loader mode and a new private directory on the PC. Stop on any error. The first command reads `misc` and the length must be 4,194,304 bytes. Only then run the last command to print the first log slot locally. Keep the image and raw logs private.

```sh
rkdeveloptool rl 32768 8192 misc.img
wc -c < misc.img
dd if=misc.img bs=512 skip=2048 count=2048 | tr -d '\0'
```

## Going back to stock

**Stop before writing.** There is no verified restore procedure for either layout. The former loop could mistake a failed or incomplete read for a difference and overwrite a partition. Do not reuse it, clear the BCB or try a partial restore. A backup alone does not guarantee that the panel can boot Android again.

If you started a restore, [preserve the current state and ask for help](recovery.md#if-a-write-failed).

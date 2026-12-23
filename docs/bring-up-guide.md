# Bring-up guide: mainline Linux on an NSPanel Pro 86 without a serial console

This is the procedure that works on an unmodified NSPanel Pro 86 (Gen1) with the original ITEAD firmware. It never changes the bootloader, `boot`, `kernel` or `resource`. What it writes, and how to undo every step from the backup, is in [going back to stock](#going-back-to-stock).

Read the [vendor U-Boot notes](phase0-findings.md#vendor-u-boot-behaviour) and the [incident report](incident-2026-11-11-recovery-boot.md) first. They explain why the obvious approach (BCB `boot-recovery` in `misc`) is dangerous on this panel.

## What you need

- The panel opened (front glass unit with the main board), the internal micro-USB port reachable and the BOOT button accessible. Never connect 230 V while the panel is open.
- A USB data cable (check it: a charge-only cable shows no device at all).
- A plain phone charger with a USB-A port (a "dedicated charging port"; an Android charger works, an Apple charger may be detected differently).
- A Mac or Linux PC with `rkdeveloptool` and an arm64 Linux build environment (see [development environment](dev-environment.md)).
- A 2.4 GHz Wi-Fi network (the RTL8723DS chip has no 5 GHz).

## How the vendor U-Boot is used

| Action | Result |
|---|---|
| Power up normally | Android |
| Hold BOOT, plug into a PC | Loader mode (rockusb `2207:330d`), U-Boot runs on the vendor DTB |
| Hold BOOT, plug into a phone charger | the `recovery` partition boots **once**; U-Boot itself still runs on the vendor DTB from `boot` and only hands our DTB to our kernel |

The third row is the whole trick. U-Boot decides "download" vs "recovery" from the BOOT key and the USB charger type: with a PC (SDP/CDP) it enters rockusb, with a charger (DCP) it sets `reboot_mode=recovery` for this boot only. Nothing persistent is written, so the next normal power-up is Android again and BOOT + PC is always Loader mode.

U-Boot must never run on our mainline DTB: it hangs (see the [test log](test-log.md)). That is why the image in `recovery` carries the **vendor** DTB in its `RSCE` resource and our DTB inside the initramfs (see [two-stage boot](#two-stage-boot) below). With this layout U-Boot behaves exactly as when it boots Android, also when it selects `recovery` by itself.

## Step 1: full backup

1. Do not connect the panel to Wi-Fi or eWeLink before the backup (firmware update 4.10.0 may close the ADB/root path).
2. Hold BOOT, plug the panel into the PC, release BOOT. `rkdeveloptool ld` shows `Loader`.
3. Record the unit:
   ```
   rkdeveloptool rfi > flash-info.txt
   rkdeveloptool ppt > partitions-gpt.txt
   ```
4. Read the whole eMMC (about 10 minutes, 7.3 GB):
   ```
   rkdeveloptool rl 0 15269888 nspanel-emmc-full.img
   shasum -a 256 nspanel-emmc-full.img > nspanel-emmc-full.img.sha256
   ```
   Use the sector count from `flash-info.txt` if it differs.
5. Verify the read: read the first 100 MiB again and compare hashes.
   ```
   rkdeveloptool rl 0 204800 head.img
   head -c 104857600 nspanel-emmc-full.img | shasum -a 256
   shasum -a 256 head.img
   ```
6. Copy the image to a second disk and verify the hash there. Never publish it.
7. Optional but useful: compare the partition table and `uboot`/`resource` partitions with [phase 0 findings](phase0-findings.md). Our DTS was written for the vendor DTB of these units.

## Step 2: build the test image

Inside the build VM:

```
bash ~/WallView/tools/build-recovery.sh
```

The script:

1. copies `kernel/dts/px30-itead-nspanel-pro.dts` into the kernel tree,
2. merges `kernel/config/wallview.config` into the kernel configuration (starting from `defconfig` on a fresh tree),
3. builds `Image` and the DTB,
4. builds a busybox initramfs from `initramfs/init`; if `local/wifi/ssid` and `local/wifi/psk` exist, it adds Wi-Fi (firmware, `wpa_supplicant`, DHCP), SSH (`dropbear`, key-only login with `local/ssh/authorized_keys`) and `kexec`,
5. packs an Android boot image v0 with `tools/mkbootimg.py`. The DTB goes into the `RSCE` resource at block 13, the same offset as in the vendor images, because U-Boot looks it up at the offset it remembered from `boot`.

Local files (never committed, `local/` is in `.gitignore`):

| File | Content |
|---|---|
| `local/wifi/ssid` | Wi-Fi network name |
| `local/wifi/psk` | Wi-Fi password; the build stores only the derived PSK hash in the image |
| `local/ssh/authorized_keys` | public SSH key(s) allowed to log in as root |
| `local/firmware/` | firmware for the image: everything in it is copied to `/lib/firmware` in the initramfs, subdirectories included; the Bluetooth firmware below goes here |

Bluetooth firmware is not in linux-firmware for the RTL8723DS. The image takes it from the panel's own `vendor` partition at boot ([Bluetooth firmware](wallview-os.md#bluetooth-firmware)), so this is optional; to build it into a local image, take it from your own backup (vendor partition, LBA 4538368, 786432 sectors):

```
dd if=nspanel-emmc-full.img of=vendor.img bs=512 skip=4538368 count=786432
mkdir -p local/firmware/rtl_bt
debugfs -R "dump /etc/firmware/rtl8723ds_fw local/firmware/rtl_bt/rtl8723ds_fw.bin" vendor.img
debugfs -R "dump /etc/firmware/rtl8723ds_config local/firmware/rtl_bt/rtl8723ds_config.bin" vendor.img
```

Additional kernel command line options can be passed with `WALLVIEW_EXTRA_CMDLINE`.

## Step 3: write `recovery`

The panel is in Loader mode (BOOT + PC).

1. Confirm it is the expected unit, for example by comparing the first MiB of `boot` with the backup:
   ```
   rkdeveloptool rl 139264 2048 boot-check.img
   ```
2. Write and verify:
   ```
   rkdeveloptool wl 204800 out/recovery-wallview.img
   rkdeveloptool rl 204800 <image size / 512> readback.img
   ```
   The SHA-256 of `readback.img` must equal the image.
3. Check that `misc` has no BCB command (the first 32 KiB of LBA 32768 must be zeros).
4. **Do not** run `rkdeveloptool rd` and do not boot Android afterwards. Android runs `install-recovery.sh` on boot and would restore the stock recovery.

## Step 4: boot it once

1. Unplug the panel from the PC.
2. Hold BOOT and plug the panel into the phone charger; keep BOOT pressed for about 5 seconds.
3. Expected: Sonoff logo (vendor U-Boot), then the Linux text console on the display (an image built before the display driver shows stripes instead), the backlight blinks 3× quickly (our `init` is running), and within a minute 2× slowly (Wi-Fi has an IP address).

## Step 5: log in

The panel requests DHCP with host name `wallview`. If the router does not resolve it, find the panel by its SSH banner:

```
for i in $(seq 2 254); do ping -c1 -W300 -t1 192.168.1.$i >/dev/null & done; wait
for ip in $(arp -an | grep -oE '192\.168\.1\.[0-9]+' | sort -u); do
	nc -G1 -w2 "$ip" 22 </dev/null 2>/dev/null | grep -q dropbear_ && echo "$ip"
done
```

Then:

```
ssh -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null root@<panel-ip>
```

The host key is generated at every boot, hence the options.

## Step 6: iterate with kexec

From now on the panel stays on the charger. A new kernel, DTB or initramfs is started without the bootloader and without writing anything:

```
limactl shell wallview -- bash ~/WallView/tools/build-recovery.sh &&
	OUT=~/WallView/out ~/WallView/tools/kexec-panel.sh <panel-ip>
```

`kexec-panel.sh` uploads `Image`, `initramfs.cpio.gz` and the DTB from the directory `OUT` into the panel's RAM and runs `kexec`. It takes the command line from `recovery-wallview.img` in the same directory. `OUT` has no default: without it the script stops before it contacts the panel, so it never picks an old build from `out/` on its own. The new kernel is back on Wi-Fi after about 15 seconds. Wait for it by watching `/proc/sys/kernel/random/boot_id` change.

How the DTB is passed:

- If the running kernel has `/proc/kcore` (`CONFIG_PROC_KCORE=y`), the script uses `kexec_load` (`kexec -c`) with our DTB. Before that, `tools/kexec-dtb.sh` copies the `/memory` node and `/memreserve/` entries from the running device tree (`/sys/firmware/fdt`, which contains the vendor U-Boot's fixups) into it. Without the memory node the new kernel hangs.
- Otherwise it uses `kexec_file_load`, which works but keeps the running DTB. Run the script a second time from the new kernel to switch the DTB.

If a new kernel does not come back, unplug and repeat step 4: the image in `recovery` still has working Wi-Fi.

## Step 7: autoboot and assembly

Do this while the panel is still open.

1. Verify that the loader, primary and golden already contain images that boot with Wi-Fi. The [legacy installer](#legacy-layout-check) requires an existing full legacy primary and a recognised boot role. A blank panel or a recovery-only image needs separate provisioning before assembly.
2. On the panel: `wallview-boot linux`.
3. Unplug and plug the charger **without** BOOT. The panel must come up with display and Wi-Fi on its own.
4. Hold BOOT and plug into the PC: `rkdeveloptool ld` must show `Loader`. With the vendor DTB in `recovery` U-Boot still sees the button and the USB PHY.
5. Unplug, assemble and connect mains. Use `wallview-boot android` only if you have independently confirmed that `system` still holds a working Android installation. A/B repurposes that partition. Current tools refuse the command there. Older copies can leave the unit unreachable.

## Two-stage boot

The `recovery` partition holds the **loader**. U-Boot boots it with the vendor DTB (from `RSCE` block 13). Our kernel boots with that DTB far enough to run `init`, which sees model `Rockchip PX30 evb ddr3 board` instead of `Sonoff NSPanel Pro` and acts as a loader: it reads kernel, ramdisk and command line of an image slot from the eMMC (Android boot image header), adds `wallview.slot=<slot>` and starts it with `kexec -c` and our DTB. The DTB is taken from the slot's own ramdisk (`boot/wallview.dtb`), so a slot update also updates the device tree; the loader's own copy is only a fallback. Our DTS contains the `/memory` node with the same ranges the vendor U-Boot reports, which `kexec_load` needs.

The loader and the slots currently contain the same image; the loader is a separate copy so that a broken or interrupted slot update can never take the loader with it.

## Autoboot, slots and fallbacks

This section describes the legacy layout, which a panel set up with this guide has. On the A/B layout, after the [migration](ota.md#migration-of-the-development-panel), `cache` 0–64 MiB holds the boot copy of the active slot, golden is a rescue system that repairs the boot copy and retries or switches slots, golden resets the counter itself, as do the good slot's mark-good and `wallview-state userspace-up` ([counter writers](ota.md#counter-writers)), and updates are RAUC bundles. The [legacy commands](#legacy-layout-check) refuse A/B, except `linux <loader SHA-256>`, which has its own checks there ([lost boot command](recovery.md#lost-boot-command-on-ab)).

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
| no slot loadable | with a clear BCB (a BOOT + charger start, such as the first boot of step 4 on a fresh unit) it starts its own image from `recovery` with `wallview.slot=recovery`, which comes up as in steps 4–6 ([#251](https://github.com/bzumik1/wallview/issues/251)); a loader written before this change, such as the development panel's `402160a`, reboots instead. Each such start counts, and nothing resets the counter under `wallview.slot=recovery`, so after three of them the first boot after step 7 tries `golden` before `primary` until a healthy `primary` boot resets it. With the BCB set, or when `recovery` does not load, it clears the BCB and reboots: a normal power-up, which starts Android only while `system` still holds it. On the A/B layout `system` is slot B: a boot loop or a stop in Loader mode instead ([OTA failure table](ota.md#power-cut-or-failure-at-each-step)). From the code and `tools/test-loader-no-slot.sh` (loop devices with the stock partition table, `kexec` and `reboot` stubbed), not tried on a panel |

On the legacy layout `golden` is sticky: only a healthy `primary` boot resets the counter (the health supervisor, see [Unattended recovery](wallview-os.md#unattended-recovery)), so after two failed `primary` boots the panel stays on `golden` until `wallview-boot reset`. Repeated failures never lead to Android.

Health and recovery in the WallView stage:

- The hardware watchdog (`dw_wdt`, about 21 s, cannot be stopped once running) is started by the slot kernel itself when its driver probes, about a second into the boot (`dw_wdt.start_at_boot=1` on the command line, patch `0009`). It logs `dw_wdt ff1e0000.watchdog: started at boot`, and `/sys/module/dw_wdt/parameters/start_at_boot` shows the setting. Until the busybox `watchdog` daemon opens the device, which `init` starts right after mounting devtmpfs, the kernel feeds it until `watchdog.open_timeout=60` s after the probe. A hang of the kernel after the probe, of the initramfs before the daemon starts, or of `init` later ends in a reset: a dead kernel within about 21 s, an initramfs that never starts the daemon about 60 s after the probe (tested before the patch: 67 s from stopping the daemon to WallView again). If the driver started the watchdog and then fails to register it, nothing feeds it and the board resets within about 21 s; on a slot that repeats, the loader reaches golden. The loader itself runs with the vendor DTB, which has no watchdog node, so the loader phase and the slot kernel's first second before the probe are not covered. Slot images built before the patch (today's golden) only start the watchdog with the daemon.
- `panic=5` restarts after a kernel panic (tested: 61 s).
- If `wlan0` does not appear, the SDIO controller is unbound and bound again, which power-cycles the RTL8723DS through `mmc-pwrseq` (up to three times). After `kexec` the chip sometimes fails with `failed to dump efuse logical map`.
- Without an address for 10 minutes the panel reboots, but only when autoboot is enabled (otherwise a reboot would be a normal power-up as in the `no slot loadable` row above: Android while `system` still holds it, on the A/B layout no system that starts).
- In the root file system of `primary`, the health supervisor watches Wi-Fi, the browser, the display and the boot itself, and restarts, resets or reboots with backoff ([Unattended recovery](wallview-os.md#unattended-recovery)).

Commands on the panel (`wallview-boot`):

| Command | Effect |
|---|---|
| `wallview-boot status` | checksums of the three slots, BCB and counter |
| `wallview-boot linux` | write BCB `boot-recovery` (autoboot WallView) |
| `wallview-boot android` | clear BCB (next boot is Android, which restores the stock `recovery`; coming back needs Loader mode). Use only while `system` still holds Android: after the A/B migration the panel does not come back by itself and needs the BOOT button |
| `wallview-boot reset` | counter to 0 |
| `wallview-boot confirm` | counter to 0 unless it is above 2 (a pending `rescue`) |
| `wallview-boot rescue` | counter to 99: the next boots start `golden` until `reset` |
| `wallview-boot install <loader\|primary\|golden> <image> <sha256>` | write an image to a slot and verify it by reading back |
| `wallview-boot promote` | copy `primary` to `golden` and verify |
| `wallview-boot health <n>` / `proven <identity>` | health supervisor reboot counter / proven-slot marker |
| `wallview-boot reboot [--force] [--reset-tries] [--health <n>] <reason>` | reboot with the hardware watchdog armed, see [Unattended recovery](wallview-os.md#wallview-boot-reboot) |

### What changes on the panel

A full development image can [format Android data](wallview-os.md#browser-file-system-userdata). Stop on stock or unknown layouts.

### Legacy layout check

The host runs the read-only layout check over SSH before uploading the tool or image and repeats it after a rescue reboot. The writer takes the metadata lock and checks again before `install`, `promote`, `linux`, `android`, `rescue`, `reset`, `confirm` or `reboot --reset-tries`. Ordinary reboots and the RAUC hold and release commands remain available on A/B.

A supported legacy panel boots as primary or golden without a RAUC slot or test argument. The seven relevant partitions must have unique names and the expected positions and sizes on one eMMC. Both record sectors must be zero. The primary in `cache` must have an Android boot header without a RAUC slot and an EROFS at 64 MiB. Neither `stback` nor `system` may have a slot boot image or slot EROFS. The old `system` must show ext4 or a standalone EROFS. Only ext4 passes the additional Android check. A filesystem signature cannot establish whether Android still boots.

An unknown layout, failed probe or busy lock stops the legacy operation. A supervisor reboot with `--health` still proceeds without resetting tries, subject to the normal reboot holds. Do not clear metadata to make the check pass. On A/B use [RAUC](ota.md) for a signed update and the state tool for rescue maintenance. Leave the installed loader alone.

For a recognised legacy installation, `tools/install-panel.sh <panel-ip> <loader|primary|golden>` uploads the repository's `wallview-boot` and the selected image. Use `IMAGE=…` to select a [full primary image](wallview-os.md#building-and-installing-a-full-slot) for `primary`. The default `out/recovery-wallview.img` contains only the boot image.

Never write `primary` while the system runs from the root file system in that slot: the EROFS changes under the running system, programs fail with "Structure needs cleaning" and even SSH stops working (happened once on 2026-11-26, a power cycle was needed). `wallview-boot install primary` therefore refuses when `/` is EROFS. `install-panel.sh` handles it: it runs `wallview-boot rescue`, reboots into `golden`, installs, runs `wallview-boot reset` and reboots into the new `primary`.

Update procedure:

1. Build and test with `kexec-panel.sh` (only in RAM).
2. `IMAGE=out/wallview-primary.img tools/install-panel.sh <ip> primary`, then `reboot -f` on the panel (done by the script when it went through `golden`): the loader starts the new `primary`.
3. Check display, Wi-Fi and `wallview-boot status` (counter back to 0 after about a minute).
4. `wallview-boot promote`.

Update the `loader` only when really needed, and only while the panel is still reachable through Loader mode if possible.

Limitations of `kexec` with a running watchdog: never `kexec` into a kernel with the vendor DTB (it does not feed the watchdog, the loader takes longer than 21 s, the watchdog resets the panel). Our own kernels pick up the running watchdog in their first second, so `kexec-panel.sh` is fine.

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

Read them in Loader mode:

```
rkdeveloptool rl 32768 8192 misc.img
dd if=misc.img bs=512 skip=2048 count=2048 | tr -d '\0'
```

## Going back to stock

Going back to stock means writing back from your full backup every partition that no longer matches it (the BCB area is cleared, not restored). On the legacy layout WallView writes `misc` (BCB, counters and logs), `recovery` (the loader), `cache` (`primary` and `/data`), `backup` (`golden`), `userdata` (the [browser file system](wallview-os.md#browser-file-system-userdata) of development images, and the Chromium profile of PR #18) and `system` (the Chromium root of PR #18 on the development panel, 2026-11-27); Android itself may have changed others if it ran after the backup. This section is for the legacy layout only; on the A/B layout ([how to tell](recovery.md)) going back to Android is not documented. It restores the eMMC only: a [Zigbee radio upgrade](zigbee-radio-firmware.md#way-back) cannot be undone, and the touch controller firmware is not covered. None of it has been done on a panel yet: that Android starts again afterwards is expected, not tried.

The order matters: clear the BCB first, then write `recovery`, then the rest. With the BCB cleared, U-Boot takes its device tree from `boot`, so an interrupted or wrong write of `recovery` is expected to still leave Loader mode; with the BCB set, the same write can leave U-Boot without the vendor device tree and without Loader mode ([incident lessons](incident-2026-11-11-recovery-boot.md#lessons)). The sector numbers are those of the [partition table](phase0-findings.md#partition-table-gpt); use the ones in your `partitions-gpt.txt` if they differ. The loops keep at most one partition's image and read-back on the PC (`userdata` about 7.5 GB together). In Loader mode:

1. Check the backup against the hash saved in [step 1](#step-1-full-backup), in the directory where it was saved (`sha256sum -c` on Linux without `shasum`); it must print `OK`:
   ```
   shasum -a 256 -c nspanel-emmc-full.img.sha256
   ```
2. Compare the boot chain and the unit's own partitions with the backup; WallView writes none of them. Every line that starts with a partition name must end in `same`; `short` means the PC's disk is full or the backup is cut off. A failed read also shows as `DIFFERS`, so check `rkdeveloptool ld` first. If one says `DIFFERS`, stop and write nothing: writing `uboot`, `trust`, `resource`, `kernel` or `boot` is not covered here and can take away Loader mode ([safety first](recovery.md#safety-first)), and a difference in `security`, `frp`, `smatek`, `keypart` or `STSN` may mean that the backup is from another unit or that Android changed it, and this unit's copy may be the only one; [open an issue](https://github.com/bzumik1/wallview/issues) with the output. A match shows that the firmware matches the backup; it cannot prove the unit, since another unit with the same release would likely pass the boot chain, and `smatek` and `STSN` were all zeros on the unit in the phase 0 notes. The first 16384 sectors (partition table, loader, vendor storage) and the backup partition table in the last 33 sectors are not compared; WallView never writes them.
   ```
   for p in uboot:16384:8192 trust:24576:8192 resource:40960:32768 kernel:73728:65536 boot:139264:65536 security:565248:8192 frp:5849088:1024 smatek:5850112:32768 keypart:5882880:512 STSN:5883392:512; do
     set -- $(echo "$p" | tr : ' ')
     dd if=nspanel-emmc-full.img of="$1-stock.img" bs=512 skip="$2" count="$3"
     [ $(wc -c < "$1-stock.img") -eq $(( $3 * 512 )) ] || { echo "$1 short"; break; }
     rm -f "$1-readback.img"
     rkdeveloptool rl "$2" "$3" "$1-readback.img"
     if cmp -s "$1-stock.img" "$1-readback.img"; then echo "$1 same"; else echo "$1 DIFFERS"; fi
     rm -f "$1-stock.img" "$1-readback.img"
   done
   ```
3. Clear the BCB and read it back; it must print `BCB cleared`, otherwise stop and do not go on to step 4:
   ```
   head -c 32768 /dev/zero > misc-zero-restore.img
   rkdeveloptool wl 32768 misc-zero-restore.img
   rm -f misc-readback.img
   rkdeveloptool rl 32768 64 misc-readback.img
   cmp misc-zero-restore.img misc-readback.img && echo "BCB cleared"
   ```
4. Write back, `recovery` first, every partition WallView or Android may have written that differs from the backup, each read back. `misc-rest` is `misc` after the BCB area, so its write also removes WallView's counters and logs (read the logs first if you need them, [logs without a network](#logs-without-a-network)). Every line that starts with a partition name must end in `same` or `written`; the loop stops at the first image that is short or the first read-back that differs. Reading and writing `userdata` and `stback` is long.
   ```
   for p in recovery:204800:131072 cache:573440:786432 backup:335872:229376 system:1359872:3145728 userdata:7981056:7288799 vendor:4538368:786432 oem:5324800:524288 metadata:4505600:32768 stback:5883904:2097152 misc-rest:32832:8128; do
     set -- $(echo "$p" | tr : ' ')
     dd if=nspanel-emmc-full.img of="$1-stock.img" bs=512 skip="$2" count="$3"
     [ $(wc -c < "$1-stock.img") -eq $(( $3 * 512 )) ] || { echo "$1 short"; break; }
     rm -f "$1-readback.img"
     rkdeveloptool rl "$2" "$3" "$1-readback.img"
     if cmp -s "$1-stock.img" "$1-readback.img"; then
       echo "$1 same"
     else
       rkdeveloptool wl "$2" "$1-stock.img"
       rm -f "$1-readback.img"
       rkdeveloptool rl "$2" "$3" "$1-readback.img"
       cmp -s "$1-stock.img" "$1-readback.img" || { echo "$1 DIFFERS"; break; }
       echo "$1 written"
     fi
     rm -f "$1-stock.img" "$1-readback.img"
   done
   ```
   If the loop stops, do not reboot: the BCB stays cleared, so Loader mode is expected to keep working. The image and read-back of the partition it stopped at stay on the PC. Find the cause (disk space on the PC, the USB connection) and run the loop again; if the panel had to be unplugged, hold BOOT while plugging it into the PC (with the BCB cleared, Loader mode is expected); partitions already written print `same`.
5. `rkdeveloptool rd`: the panel is expected to boot Android.

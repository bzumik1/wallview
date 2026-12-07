# Recovery

What to do when a panel running WallView stops working after a change. Each step links the section that has the details; this page only says which one to read and in what order. Where the documentation does not cover a symptom, it says so: then [open an issue](https://github.com/bzumik1/wallview/issues) with what you see and what you changed last.

Most steps below were written for the development setup. Two layouts exist: the legacy one (primary slot in `cache`) and the A/B one of the [OTA design](ota.md) (slots in `stback` and `system`). Both share the loader in `recovery`, the golden slot in `backup` and the boot counter.

## Safety first

- **The panel runs on mains voltage (230 V AC).** Switch it off at the breaker before you take it off the wall, and never connect mains while it is open ([bring-up guide](bring-up-guide.md#what-you-need)). Everything that needs USB or the BOOT button needs the panel opened.
- **These steps can leave the panel without a way back. Do not take them to "try something":**
  - writing a BCB command into `misc` while `recovery` holds an image whose `RSCE` resource (block 13) does not carry the vendor device tree, or writing such an image into `recovery` while the BCB is set: U-Boot hangs on the mainline device tree and then ignores the BOOT button ([incident 2026-11-11](incident-2026-11-11-recovery-boot.md), [vendor U-Boot behaviour](phase0-findings.md#vendor-u-boot-behaviour), [two-stage boot](bring-up-guide.md#two-stage-boot));
  - writing `recovery` (`wallview-boot install loader`, `install-panel.sh … loader`): with the BCB set, as autoboot always has it, a torn or wrong write is expected to leave U-Boot without the vendor device tree and without Loader mode, opened or not (see the first point); on a panel you cannot open, even a clean write of a loader that does not start needs the panel opened ([OTA constraints](ota.md#constraints-and-facts));
  - writing golden (`backup`) any other way than `wallview-state write-golden` on the A/B layout: `wallview-boot promote` there copies the boot copy, whose `rauc.slot=` makes golden boot that slot again, and `wallview-boot install golden` or `install-panel.sh <ip> golden` bypass the state record ([`write-golden`](ota.md#write-golden)); on the legacy layout, writing golden (`wallview-boot install golden`, `install-panel.sh <ip> golden`, `wallview-boot promote`) with an image that has not first booted as a slot through the loader, or sending the panel into an unproven golden (`wallview-boot rescue`): from the third start the loader always prefers a loadable golden, so a golden that hangs is never left ([migration rules](ota.md#migration-of-the-development-panel), [`write-golden`](ota.md#write-golden));
  - writing `uboot`, `trust`, `boot`, `kernel`, `resource` or the partition table: `uboot` and `trust` are the bootloader itself, and U-Boot takes its device tree from `boot` whenever the BCB is clear, before it checks the BOOT button ([OTA constraints](ota.md#constraints-and-facts), [vendor U-Boot behaviour](phase0-findings.md#vendor-u-boot-behaviour));
  - clearing the BCB (`wallview-boot android`): on the legacy layout Android restores its stock `recovery` and coming back needs Loader mode; on the A/B layout Android no longer exists, so the panel is expected to boot-loop (not tried) until it is opened: BOOT + phone charger boots the loader in `recovery` once, after which **(SSH)** `wallview-boot linux` sets the BCB again, or Loader mode ([commands](bring-up-guide.md#autoboot-slots-and-fallbacks), [migration M2](ota.md#migration-of-the-development-panel));
  - writing a slot while the system runs from it ([autoboot, slots and fallbacks](bring-up-guide.md#autoboot-slots-and-fallbacks));
  - flashing the touch controller ([flashing procedure](touch-controller.md#flashing-procedure), [`tools/touchfw/README.md`](../tools/touchfw/README.md));
  - changing the Zigbee radio firmware: the upgrade from the factory image is one-way, a generic Silicon Labs image locks the radio out, and a partial upload must never be reset or power-cycled ([way back](zigbee-radio-firmware.md#way-back)).
- **MaskROM is not reachable on the 86 board** without going under a shield ([board notes](board-nspanel-pro-86.md#maskrom)). Loader mode through the vendor U-Boot is the last way in over USB.

## Before anything goes wrong

1. Take your own full eMMC backup in Loader mode, verify its hash and keep two copies ([step 1: full backup](bring-up-guide.md#step-1-full-backup)). It contains the original ITEAD firmware: **never publish or distribute it**, and do not ask for anyone else's ([README](../README.md#repository-layout)).
2. The vendor files WallView needs come from your own panel, never from someone else: the Bluetooth firmware from your backup ([step 2](bring-up-guide.md#step-2-build-the-test-image)) or, for CI images, from the panel's own `vendor` partition ([OTA design](ota.md)); the touch controller image ([where the firmware is](touch-controller.md#where-the-firmware-is)); ITEAD's radio GBL, which only newer ITEAD firmware has in `oem` ([Zigbee radio firmware](zigbee-radio-firmware.md)).
3. Before the panel is closed, check that BOOT + PC still gives Loader mode ([step 7](bring-up-guide.md#step-7-autoboot-and-assembly)).
4. Keep a way in that does not depend on the change: SSH keys that golden can use ([golden, access from `/data`](ota.md#golden)), and a USB-UART adapter for the debug console ([board notes](board-nspanel-pro-86.md#debug-console)).
5. Back up ZHA before any radio change ([before any flash](radio-modes.md#before-any-flash)).
6. After installing the loader, keep its image and SHA-256: on the A/B layout it is the only image that may be written back into `recovery` ([migration M0](ota.md#migration-of-the-development-panel)); your full backup holds the stock `recovery`.

SSH is a development feature: production images have it off, and the confirmation on the panel that turns it on is not built yet ([production image](ota.md#production-image-and-development-access)). Steps marked **(SSH)** need it.

## Find the symptom

| Symptom | Go to |
|---|---|
| Panel restarts again and again | [Boot loop](#boot-loop) |
| An update failed or was rolled back | [Update failed](#update-failed-or-rolled-back) |
| "Installing" or "verifying" does not end | [Stuck in an update](#stuck-in-an-update) |
| Panel runs, but no network, no Home Assistant or no SSH | [No network or SSH](#no-network-or-ssh) |
| Screen dark or frozen, panel otherwise unknown | [No picture](#no-picture) |
| Touch does not react, or reacts by itself | [Touch](#touch-not-working) |
| Zigbee or Thread gone | [Radio](#radio-not-working) |
| Dark, no network, the steps above did not help | [Nothing boots](#nothing-boots-at-all) |

## Boot loop

1. Wait. The loader counts every start; from the third start without a reset of the counter it boots golden, which starts Wi-Fi and SSH and, on the A/B layout, repairs the boot copy if it can ([autoboot, slots and fallbacks](bring-up-guide.md#autoboot-slots-and-fallbacks), [golden](ota.md#golden)). A kernel panic restarts by itself (`panic=5`), a hung slot kernel through the watchdog after its first second (images with patch `0009`; older images, including the golden of the legacy layout, only once the watchdog daemon runs); the loader phase is not covered ([health and recovery](bring-up-guide.md#autoboot-slots-and-fallbacks)). On the legacy layout golden stays until **(SSH)** `wallview-boot reset` and `reboot -f`, which boot `primary` again, so first install a working one (`install-panel.sh <ip> primary`).
2. On the A/B layout golden shows a message on the screen when it cannot repair (no good slot, 3 repairs reached). **(SSH)** Log in to the rescue system. Its own boot has rewritten the log slots in `misc` ([logging](logging.md)), so read the failed boot from what survives it. The crash records: `mount -t pstore pstore /sys/fs/pstore` (the rescue system does not mount it); `console-ramoops-0` there should be the failed boot's console (read when golden's kernel bound the zone and reset it; not tried yet), kept only until golden reboots, so copy it off the panel (`ssh -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null root@<panel> cat /sys/fs/pstore/console-ramoops-0 > console.txt`) and do not delete it ([crash records](wallview-os.md#crash-records)). The logs on `/data`, mounted read only as golden does (a read-write mount would replay the journal): `loop=$(losetup -f); losetup -r -o 335544320 $loop /dev/$(grep -l PARTNAME=cache /sys/class/block/*/uevent | xargs sed -n 's/^DEVNAME=//p'); mkdir -p /mnt/data; mount -t ext4 -o ro,noload,nodev,nosuid,noexec,errors=remount-ro $loop /mnt/data`, then `/mnt/data/wallview/log/messages` (and `messages.*.gz`), `/mnt/data/wallview/health.log`, `/mnt/data/wallview/log/boots` and `/mnt/data/wallview/pstore/` ([logs](wallview-os.md#logs)). On the A/B layout, getting from the rescue system back to a slot is not documented: open an issue with these logs.
3. Right after an update, a new version that is never marked good is restarted by the guard after its 10-minute trial ([update failed](#update-failed-or-rolled-back)). Otherwise, if the panel restarts with a working network every so often, it is the health supervisor; its reasons are in `/data/wallview/health.log`, and `/data/wallview/health-off` stops its actions until it is removed again ([unattended recovery](wallview-os.md#unattended-recovery), [pausing it](wallview-os.md#pausing-it)).
4. If neither the slot nor golden can be loaded, the loader clears the BCB and reboots into Android. On the legacy layout Android starts and restores its stock `recovery`; coming back to WallView needs Loader mode. After the A/B migration Android no longer exists, so the panel is expected not to start by itself any more (not tried) and only Loader mode (BOOT + PC, panel opened) gets it back ([failure table](ota.md#power-cut-or-failure-at-each-step)): go to [Nothing boots](#nothing-boots-at-all).

## Update failed or rolled back

1. Nothing to do on the panel. A new version runs on trial for 10 minutes; if it fails twice, golden rolls back to the previous slot, about 22 minutes in all ([power cut or failure at each step](ota.md#power-cut-or-failure-at-each-step), [mark-good](ota.md#mark-good)).
2. Read "Last update" and "Last update detail" in Home Assistant; with the optional WallView integration a rollback or a failed update also raises a repair issue ([agent and Home Assistant](ota.md#agent-and-home-assistant), [repair issues](home-assistant.md#repair-issues)).
3. A version that failed its trial (rolled back after a trial; a slot switch by golden is also reported as rolled back but not held), or one left with "Previous version", is held and not offered again; a newer version is. A failed install is not held. "Check for updates" ends the hold. There is no automatic retry.
4. To go back to the other slot on purpose: the "Previous version" button (disabled by default; refused unless the other slot is good).

## Stuck in an update

1. "Verifying" lasts until the new version is marked good, at most 10 minutes per try; a failed trial ends in the previous version after about 22 minutes. Wait that long first.
2. "Last update" = unknown with an install still pending blocks further installs until the next restart. Wait 30 minutes, then use the panel's Restart button in Home Assistant; an install cut by the restart is reported failed ([install, uncertain ending](ota.md#implementation-install-step-7b), [entities](home-assistant.md#entities)).
3. Dark and not answering after that: a kernel that hangs before the watchdog starts is not reset by anything. Run the [breaker procedure](ota.md#breaker-procedure): switch the panel off for at least 10 s; then twice: on, wait about 30 s, off for at least 10 s; the next start is golden. The timing and its limits are in the linked section.

## No network or SSH

1. Wait. The health supervisor restarts Wi-Fi after 3 minutes, power-cycles the Wi-Fi chip and finally reboots; with the router off it waits 12 hours ([Wi-Fi](wallview-os.md#wi-fi)).
2. Wi-Fi password or network changed: the agent offers Improv over Bluetooth only when the panel has no address 120 s after the agent starts ([adding the panel](home-assistant.md#adding-the-panel)). A panel that loses its network later offers it after its next start: switch it off and on, or wait for the health supervisor's reboot (1 h with a changed password, 12 h when the old network is gone, [Wi-Fi](wallview-os.md#wi-fi)). Inferred from the code; Improv without Wi-Fi has not been tried on the panel yet. Without Bluetooth near the panel this does not work ([known risk](panel-ui.md#known-risk-no-bluetooth-near-the-panel)).
3. Home Assistant moved: remove the panel's ESPHome device in the old Home Assistant first, which clears the key on the panel; if that Home Assistant cannot reach the panel, it keeps the key ([WallView integration](home-assistant.md#automatic-wallview-integration-recommended)). Then add the panel again ([adding the panel](home-assistant.md#adding-the-panel)). Key lost or the old Home Assistant unreachable: **(SSH)** delete `/data/wallview/api.key` and run `killall wallview-agent` (its loop starts it again), then add the panel again.
4. Finding the panel on the network: [step 5: log in](bring-up-guide.md#step-5-log-in). The rescue system makes a new host key at every boot.
5. A slot that boots but cannot be reached: the [breaker procedure](ota.md#breaker-procedure). On the legacy layout golden then stays with Wi-Fi and SSH until `wallview-boot reset` and `reboot -f`. On the A/B layout golden is reachable for only about a minute before it retries the same slot. A second breaker procedure makes golden switch to the other good slot only if its first power cut comes before the retried slot has run 60 s: after that the slot reports itself up, which clears the retry flag and the repair counter, and golden retries the same slot again. After 3 repairs without such a reset golden stays in the rescue system ([golden](ota.md#golden)).
6. Without any network, the last boot logs are in `misc` and can be read in Loader mode ([logs without a network](bring-up-guide.md#logs-without-a-network)). After a start of golden its slots describe golden's own boot, not the failed one.

## No picture

1. Panel reachable: the supervisor restarts a hung browser and reboots on a stuck display; a garbled picture with a live browser is not detected ([display and services](wallview-os.md#display-and-services)). **(SSH)** Check the kernel log for `flip_done timed out` or `commit wait timed out`, and `/run/wallview/browser.alive` (WPE WebKit) or `/run/wallview/kiosk-status` (Chromium).
2. Panel not reachable: treat it as [no network](#no-network-or-ssh), then the [breaker procedure](ota.md#breaker-procedure).
3. For a test image booted from `recovery`, the backlight blinks 3 times quickly when `init` runs and twice slowly when Wi-Fi has an address ([step 4](bring-up-guide.md#step-4-boot-it-once)).

## Touch not working

1. **(SSH)** If the touch controller was ever flashed, check for `/data/wallview/cstfw-failed`. If it exists, do not power off, do not use touch, do not bind the driver and, on the A/B layout, do not use the `wallview-boot android` fallback listed there: only `recover` with the vendor image may touch the chip ([what survives a reboot](touch-controller.md#what-survives-a-reboot), [way back by hand](touch-controller.md#way-back-by-hand)).
2. Touch reports without a finger right after a flash: flash the previous image back at once ([flashing procedure](touch-controller.md#flashing-procedure), step 6).
3. Check that the kernel driver is bound (`/sys/bus/i2c/drivers/Hynitron-TS/1-005a`) and that the host daemon is not the cause: it does not start when `/data/wallview/touch-resampling` is `off` ([host stack](touch-controller.md#host-stack-resampling-and-false-lift-bridging)).
4. Touch that fails without any controller flash is not covered: open an issue.

## Radio not working

1. Check the Radio mode select, and that only one host uses the bridge; ZHA keeps the panel's IP address, so give the panel a DHCP reservation ([Zigbee and Thread](home-assistant.md#zigbee-and-thread)).
2. After a radio flash, follow [way back](zigbee-radio-firmware.md#way-back): remove `/data/wallview/radio-flow-control` and retry, then retry with it set; after an interrupted upload, retry from the bootloader menu at once.
3. If the radio still does not answer, it cannot be reached from software any more; the way back needs a confirmed reset or bootloader GPIO, or SWD with the panel opened, and neither is documented. **The factory image cannot be restored**, and the Zigbee network comes back only from a ZHA backup.

## Nothing boots at all

In this order:

1. [Breaker procedure](ota.md#breaker-procedure), if golden may still be loadable.
2. **Loader mode** (switch off mains, take the panel off the wall and open it): hold BOOT, plug into a PC and release BOOT; `rkdeveloptool ld` shows `Loader` ([how the vendor U-Boot is used](bring-up-guide.md#how-the-vendor-u-boot-is-used)). From there: read the logs in `misc` ([logs without a network](bring-up-guide.md#logs-without-a-network)), or, on the legacy layout only, first clear the BCB (`rkdeveloptool wl 32768 misc-zero-restore.img`, 32 KiB of zeros, as in step 5 of the [incident report](incident-2026-11-11-recovery-boot.md#recovery-procedure-once-a-usb-uart-adapter-is-available)), then write the original `recovery` back from your backup and read it back against the backup ([going back to stock](bring-up-guide.md#going-back-to-stock)); with the BCB cleared, U-Boot takes its device tree from `boot`, so an interrupted write still leaves Loader mode; on the A/B layout that alone gives no working system (step 5). Every write must be checked against your backup first; read the [incident lessons](incident-2026-11-11-recovery-boot.md#lessons) before any write to `misc` or `recovery`.
3. **No Loader mode** (U-Boot hangs before it checks the button): the UART console route of the [incident report](incident-2026-11-11-recovery-boot.md#recovery-procedure-once-a-usb-uart-adapter-is-available), with an adapter as in the [board notes](board-nspanel-pro-86.md#debug-console). It works only if U-Boot reaches its autoboot prompt before it hangs, and it has not been carried out yet. As written, its step 5 zeroes the BCB and restores the stock `recovery`, which ends in Android; on the A/B layout Android no longer exists, so there do it in this order, as for any write of `recovery` ([alternatives considered](ota.md#alternatives-considered)): (a) zero the BCB (`rkdeveloptool wl 32768 misc-zero-restore.img`, 32 KiB of zeros), so U-Boot takes its device tree from `boot` again and BOOT + PC gives Loader mode; (b) write a loader image whose RSCE block 13 carries the vendor device tree (the copy kept in [before anything goes wrong](#before-anything-goes-wrong), item 6) with `rkdeveloptool wl 204800 loader.img`, read it back with `rkdeveloptool rl 204800 <size in sectors> readback.img` and compare the SHA-256; (c) only then write BCB `boot-recovery` with `rkdeveloptool wl 32768` (a 32 KiB file with `boot-recovery` at offsets 0 and 16384 and zeros elsewhere: `{ printf boot-recovery; head -c 16371 /dev/zero; printf boot-recovery; head -c 16371 /dev/zero; } > misc-bcb.img`; after (a) this is what `wallview-boot linux` leaves in `misc`), as on 2026-11-26 in the [test log](test-log.md); keeping the suspect loader and setting the BCB again brings the hang back.
4. **MaskROM**: not possible on this board without going under a shield ([board notes](board-nspanel-pro-86.md#maskrom)). The loader for it is described in [development environment](dev-environment.md#maskrom-loader).
5. A complete return to Android after the A/B migration (which overwrites `system`) is not documented beyond restoring the partitions from the backup ([migration M2](ota.md#migration-of-the-development-panel)): open an issue before you try it.

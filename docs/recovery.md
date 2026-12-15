# Recovery

> [!WARNING]
> **Stock firmware? Do not try to install WallView as a recovery step.** The old steps overwrite `recovery` and the loader writes to `misc`. Its code suggests a reboot before login. This has not been tried on a fresh panel ([#251](https://github.com/bzumik1/wallview/issues/251)). The [inventory and backup](bring-up-guide.md#step-1-full-backup) are read-only. There is no verified [return to stock](bring-up-guide.md#going-back-to-stock).

For an existing WallView installation, check [safety](#safety-first) and [the layout](#identify-the-layout) before choosing a [symptom](#find-the-symptom). If a manual write or restore already went wrong, [stop here](#if-a-write-failed).

## If a write failed

**Stop writing to the eMMC.** If the panel is still connected, keep it in its present state if safe. Do not retry, clear the boot control block (BCB), reset or power-cycle it. Keep the original backup, checksums, read-backs and errors private. [Ask for help](#asking-for-help) before taking another recovery step. A failed read does not establish that a partition needs replacing. For interrupted [touch](#touch-not-working) or [radio](#radio-not-working) flashes, follow the device-specific warnings.

## Asking for help

[Open an issue](https://github.com/bzumik1/wallview/issues) with the model, OS version and layout if known, last working state, last change, any partition already written, what you see and whether you still have access. Report a failed read or write in your own words. Do not post raw logs, backups, dumps or screenshots containing personal information. If an excerpt is essential, inspect it first and remove credentials, addresses, identifiers and private URLs.

## Safety first

- **The panel runs on mains voltage (230 V AC).** Switch it off at the breaker before you take it off the wall, and never connect mains while it is open ([bring-up guide](bring-up-guide.md#what-you-need)). Everything that needs USB or the BOOT button needs the panel opened.
- **These steps can leave the panel without a way back. Do not take them to "try something":**
  - writing a BCB command into `misc` while `recovery` holds an image whose `RSCE` resource (block 13) does not carry the vendor device tree, or writing such an image into `recovery` while the BCB is set: U-Boot hangs on the mainline device tree and then ignores the BOOT button ([incident 2026-11-11](incident-2026-11-11-recovery-boot.md), [vendor U-Boot behaviour](phase0-findings.md#vendor-u-boot-behaviour), [two-stage boot](bring-up-guide.md#two-stage-boot));
  - writing `recovery` (`wallview-boot install loader`, `install-panel.sh … loader`): with the BCB set, as autoboot always has it, a torn or wrong write is expected to leave U-Boot without the vendor device tree and without Loader mode, opened or not (see the first point); on a panel you cannot open, even a clean write of a loader that does not start needs the panel opened ([OTA constraints](ota.md#constraints-and-facts));
  - writing golden (`backup`) any other way than `wallview-state write-golden` on the A/B layout: `wallview-boot promote` there copies the boot copy, whose `rauc.slot=` makes golden boot that slot again, and `wallview-boot install golden` or `install-panel.sh <ip> golden` bypass the state record ([`write-golden`](ota.md#write-golden)); on the legacy layout, writing golden (`wallview-boot install golden`, `install-panel.sh <ip> golden`, `wallview-boot promote`) with an image that has not first booted as a slot through the loader, or sending the panel into an unproven golden (`wallview-boot rescue`): from the third start the loader always prefers a loadable golden, so a golden that hangs is never left ([migration rules](ota.md#migration-of-the-development-panel), [`write-golden`](ota.md#write-golden));
  - writing `uboot`, `trust`, `boot`, `kernel`, `resource` or the partition table: `uboot` and `trust` are the bootloader itself, and U-Boot takes its device tree from `boot` whenever the BCB is clear, before it checks the BOOT button ([OTA constraints](ota.md#constraints-and-facts), [vendor U-Boot behaviour](phase0-findings.md#vendor-u-boot-behaviour));
  - clearing the BCB (`wallview-boot android`). This changes the boot target without restoring Android or its data. A/B and some older experiments overwrote `system`. A full development image can also [erase Android data](bring-up-guide.md#what-changes-on-the-panel) on the legacy layout.
  - writing a slot while the system runs from it ([autoboot, slots and fallbacks](bring-up-guide.md#autoboot-slots-and-fallbacks));
  - flashing the touch controller ([flashing procedure](touch-controller.md#flashing-procedure), [`tools/touchfw/README.md`](../tools/touchfw/README.md));
  - changing the Zigbee radio firmware: the upgrade from the factory image is one-way, a generic Silicon Labs image locks the radio out, and a partial upload must never be reset or power-cycled ([way back](zigbee-radio-firmware.md#way-back)).
- **There is no confirmed UART recovery.** The [search outside the shield](incident-2026-11-11-recovery-boot.md#update-2026-12-12-uart-attempt) found no usable console. A contributor confirmed the [console under the shield](board-nspanel-pro-86.md#debug-console) on another 86. There is no known [MaskROM test point](board-nspanel-pro-86.md#maskrom) outside the shields on the 86.

## Identify the layout

For an existing installation, legacy uses `cache` for primary. [A/B](ota.md#boot-chain) uses `stback` and `system` for its slots and keeps a boot copy in `cache`. Both use `recovery` for the loader and `backup` for golden rescue.

Check the 12 bytes starting at offset 64 of the boot image in `cache` without writing to the panel. It follows from the image format and has not been tested as a layout check on a panel.

- **SSH** — On the panel, `grep -l '^PARTNAME=cache$' /sys/class/block/*/uevent` must return exactly one file. Read its `DEVNAME` and substitute that device name for `DEVICE` in `dd if=/dev/DEVICE bs=1 skip=64 count=12`.
- **USB Loader mode** — Only if the [partition table](phase0-findings.md#partition-table-gpt) matches, in an empty private directory on the PC, run `rkdeveloptool rl 573440 1 cache0.img`. Check that `wc -c < cache0.img` gives 512 before running `dd if=cache0.img bs=1 skip=64 count=12`.

Expect `rauc.slot=A ` or `rauc.slot=B ` on A/B and `console=ttyS` on legacy. If the read fails, is short or gives any other result, or if you are unsure of the installation history, **write nothing** and [ask for help](#asking-for-help). This check cannot prove that Android is intact.

## Before anything goes wrong

1. Take your own full eMMC backup in Loader mode, verify its hash and keep two copies ([step 1: full backup](bring-up-guide.md#step-1-full-backup)). It contains the original ITEAD firmware: **never publish or distribute it**, and do not ask for anyone else's ([README](../README.md#repository-layout)).
2. Keep the panel's own vendor files private, including [Bluetooth firmware](wallview-os.md#bluetooth-firmware), the [touch controller image](touch-controller.md#where-the-firmware-is) and the [radio firmware](zigbee-radio-firmware.md).
3. On an already open panel with the vendor bootloader, [USB Loader mode](bring-up-guide.md#how-the-vendor-u-boot-is-used) lets you read the eMMC. Access today does not guarantee access after a write.
4. Keep SSH keys that [golden can use](ota.md#golden). Do not rely on a serial adapter for rescue.
5. Back up ZHA before any radio change ([before any flash](radio-modes.md#before-any-flash)).
6. For an existing installation keep the loader image and its SHA-256 separately. A stock backup contains Android `recovery`, which cannot substitute for the WallView loader on A/B.

Steps marked **(SSH)** need a local build with `local/ssh/authorized_keys` or a key already on `/data`. CI and release images have no key built in ([development access](ota.md#production-image-and-development-access)).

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

1. On a previously working installation, wait. From the third start without a counter reset the loader prefers [golden](ota.md#golden), which can start Wi-Fi and SSH and, on A/B, repair the boot copy. The watchdog does not cover the loader itself ([boot stages and fallbacks](bring-up-guide.md#autoboot-slots-and-fallbacks)). If legacy golden starts, leave it running and [ask for help](#asking-for-help) before changing primary.
2. If A/B golden reports that it cannot repair the boot copy, leave it running. Golden has already replaced the boot logs in `misc`. A [crash record](wallview-os.md#crash-records) in `/sys/fs/pstore` may survive only until the next reboot. Keep any [logs](wallview-os.md#logs) local. On a migrated development panel, [save the crash record and read logs from golden](migration/ab-recovery.md#save-the-crash-record) before rebooting. [Describe the message and what still works](#asking-for-help).
3. Right after an update, a new version that is never marked good is restarted by the guard after its 10-minute trial ([update failed](#update-failed-or-rolled-back)). Otherwise, if the panel restarts with a working network every so often, it is most likely the health supervisor; its reasons are in `/data/wallview/health.log`, and `/data/wallview/health-off` stops its actions until it is removed again ([unattended recovery](wallview-os.md#unattended-recovery), [pausing it](wallview-os.md#pausing-it)).
4. If neither slot loads, the loader clears the BCB and reboots. Android may start only if it is still intact. After A/B migration it is gone. Repeating the one-shot boot does not supply a missing slot ([failure table](ota.md#power-cut-or-failure-at-each-step)). See [Nothing boots at all](#nothing-boots-at-all).

## Update failed or rolled back

1. Nothing to do on the panel. A new version runs on trial for 10 minutes; if it fails twice, golden rolls back to the previous slot, about 22 minutes in all ([power cut or failure at each step](ota.md#power-cut-or-failure-at-each-step), [mark-good](ota.md#mark-good)).
2. Read "Last update" and "Last update detail" in Home Assistant; with the optional WallView integration a rollback or a failed update also raises a repair issue ([agent and Home Assistant](ota.md#agent-and-home-assistant), [repair issues](home-assistant.md#repair-issues)).
3. A version that failed its trial (rolled back after a trial; a slot switch by golden is also reported as rolled back but not held), or one left with "Previous version", is held and not offered again; a newer version is. A failed install is not held. "Check for updates" ends the hold. There is no automatic retry.
4. To go back to the other slot on purpose: the "Previous version" button (disabled by default; refused unless the other slot is good).

## Stuck in an update

1. "Verifying" lasts until the new version is marked good, at most 10 minutes per try; a failed trial ends in the previous version after about 22 minutes. Wait that long first.
2. "Last update" = unknown with an install still pending blocks further installs until the next restart. Wait 30 minutes, then use the panel's Restart button in Home Assistant; an install cut by the restart is reported failed ([install, uncertain ending](ota.md#implementation-install-step-7b), [entities](home-assistant.md#entities)).
3. Dark and not answering after that: a kernel that hangs before the watchdog starts is not reset by anything. Run the [breaker procedure](ota.md#breaker-procedure): switch the panel off for at least 10 s; then twice: on, wait about 30 s, off for at least 10 s; the next start is golden. The hung start already counted, so golden may come on the first or second start; if SSH answers or the rescue screen shows, leave it on. The timing and its limits are in the linked section.

## No network or SSH

1. Wait. The health supervisor restarts Wi-Fi after 3 minutes, power-cycles the Wi-Fi chip and finally reboots; with the router off it waits 12 hours on a proven slot ([Wi-Fi](wallview-os.md#wi-fi)).
2. Wi-Fi password or network changed: the agent offers Improv over Bluetooth only when the panel has no address 120 s after `/data` is ready at the agent's start ([adding the panel](home-assistant.md#adding-the-panel)). A panel that loses its network later offers it after its next start: switch it off and on, or wait for the health supervisor's reboot (on a proven slot without earlier supervisor reboots 1 h with a changed password, 12 h when the old network is gone; [Wi-Fi](wallview-os.md#wi-fi), [reboots and the boot counter](wallview-os.md#reboots-and-the-boot-counter)). Inferred from the code; Improv without Wi-Fi has not been tried on the panel yet. Without Bluetooth near the panel this does not work ([known risk](panel-ui.md#known-risk-no-bluetooth-near-the-panel)).
3. Moving to a different Home Assistant installation? Follow [Change Home Assistant server](home-assistant.md#change-home-assistant-server), including what to do if the key is lost or the old server is unreachable.
4. To locate a running panel, check your router's DHCP leases. The rescue system generates a new SSH host key at each boot. Use a trusted network and confirm the panel's identity before connecting.
5. A slot that boots but cannot be reached: the [breaker procedure](ota.md#breaker-procedure). On the legacy layout golden then stays with Wi-Fi and SSH until **(SSH)** `wallview-boot reset` and `reboot -f`. On the A/B layout golden is reachable for only about a minute before it retries the same slot (from the code). A second breaker procedure makes golden switch to the other good slot only if its first power cut comes before the retried slot has run 60 s: after that the slot reports itself up, which clears the retry flag and the repair counter, and golden retries the same slot again. After 3 repairs without such a reset golden stays in the rescue system ([golden](ota.md#golden)).
6. Without any network, the last boot logs are in `misc` and can be read in Loader mode ([logs without a network](bring-up-guide.md#logs-without-a-network)). After a start of golden its slots describe golden's own boot, not the failed one.

## No picture

1. If this was an attempted first boot on stock firmware, **stop**. The code suggests a reboot before Wi-Fi starts. This has not been tried on a fresh panel ([#251](https://github.com/bzumik1/wallview/issues/251)). [Preserve the current state](#if-a-write-failed).
2. Panel reachable: the supervisor restarts a hung browser and reboots on a stuck display; a garbled picture with a live browser is not detected ([display and services](wallview-os.md#display-and-services)). **(SSH)** Check the kernel log for `flip_done timed out` or `commit wait timed out`, and `/run/wallview/browser.alive` (WPE WebKit) or `/run/wallview/kiosk-status` (Chromium).
3. Panel not reachable: treat it as [no network](#no-network-or-ssh), then the [breaker procedure](ota.md#breaker-procedure).

## Touch not working

1. **(SSH)** If the touch controller was ever flashed, check for `/data/wallview/cstfw-failed`. If it exists, do not power off or reboot, do not use touch, do not bind the driver and do not use the `wallview-boot android` fallback listed there (on the legacy layout it is a last resort after `recover` failed; on the A/B layout never): only `recover` with the vendor image may touch the chip ([what survives a reboot](touch-controller.md#what-survives-a-reboot), [way back by hand](touch-controller.md#way-back-by-hand)).
2. Touch reports without a finger right after a flash: flash the previous image back at once ([flashing procedure](touch-controller.md#flashing-procedure), step 6).
3. **(SSH)** Check that the kernel driver is bound (`/sys/bus/i2c/drivers/Hynitron-TS/1-005a`) and that the host daemon is not the cause: it does not start when `/data/wallview/touch-resampling` is `off` ([host stack](touch-controller.md#host-stack-resampling-and-false-lift-bridging)).
4. If touch fails without any controller flash, [ask for help](#asking-for-help).

## Radio not working

**Upload interrupted or completion uncertain? Keep power on. Never reset the panel or run a partial image.** Check **Radio status** on the ESPHome device and [follow the recovery steps for the uploader](radio-modes.md#interrupted-radio-upload). Do not change flow control during recovery.

If no upload is pending and the application is running:

1. Check **Radio mode**. For a Zigbee coordinator, allow only one host on the bridge. ZHA remembers the panel's IP address, so reserve it in DHCP ([Zigbee and Thread](home-assistant.md#zigbee-and-thread)).
2. If the coordinator stopped responding after a **completed** flash, see [coordinator flow control](zigbee-radio-firmware.md#flow-control). Removing the override restores automatic selection. Only `none` explicitly disables flow control.
3. If the radio remains silent, [ask for help](#asking-for-help). Software recovery is not assured. The factory firmware cannot be restored after the upgrade. Recovering a lost Zigbee network requires a backup.

## Nothing boots at all

**No usable console was found outside the shield** in the [12 December UART search](incident-2026-11-11-recovery-boot.md#update-2026-12-12-uart-attempt). On a different NSPanel Pro 86, the contributor in [#446](https://github.com/bzumik1/wallview/issues/446) confirmed the [console under the clip-on shield](board-nspanel-pro-86.md#debug-console). We do not know whether a stuck panel reaches the U-Boot prompt or whether autoboot can be interrupted.

- After a failed manual write or restore, [stop here](#if-a-write-failed). Do not use the former BCB or loader rewrite instructions.
- On a previously working installation, only if golden may still be loadable and no write or firmware upload is in progress or interrupted, see the [breaker procedure](ota.md#breaker-procedure).
- If USB Loader mode is available, follow the [power precautions and read-only inventory](bring-up-guide.md#step-1-full-backup). On a matching layout you can also [read the logs locally](bring-up-guide.md#logs-without-a-network). Keep these files separate from the original backup.
- **Already migrated development panel only** — If the vendor bootloader still reaches Loader mode and the WallView loader is suspect, read the [A/B recovery runbook](migration/ab-recovery.md). It does not apply to a stock or legacy panel, an unknown layout or an active open boot chain.
- If Loader mode is unavailable, there is no demonstrated recovery for this failure on the 86. [Ask for help](#asking-for-help) before attempting anything else.

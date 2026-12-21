# Incident 2026-11-11: panel stuck booting the first mainline test image

## Summary

**The [12 December UART search](#update-2026-12-12-uart-attempt) found no usable console outside the shield.** The first panel lost USB Loader mode after we wrote `recovery` and `misc`. A verified backup exists, but we have no demonstrated way to restore it. A contributor later confirmed the [SoC console under the shield](board-nspanel-pro-86.md#debug-console) on a different 86.

## What was written to the eMMC

| Partition | Content |
|---|---|
| `misc` | BCB `boot-recovery` at offset 0 and at 16 KiB (32 KiB written, rest of the 4 MB still zeros) |
| `recovery` | `recovery-wallview.img`: Android boot image v0 with mainline 6.18.63 `Image`, busybox initramfs and our DTB in an `RSCE` resource |

Both writes were verified by reading back and comparing.

## What happened

1. With `misc` set to `boot-recovery`, the vendor U-Boot boots the `recovery` partition on every power-up.
2. The vendor U-Boot loads the device tree from the image it boots ("Using kernel dtb") and binds its drivers from it.
3. Our first DTB (`kernel/dts/px30-itead-nspanel-pro.dts`) intentionally contained only eMMC, PMIC, USB OTG, UART2 and TSADC. It had no `saradc` and no `adc-keys`.
4. The BOOT button is an ADC key (SARADC channel 2). Without `adc-keys` in the DTB, U-Boot's download-key check never fires.
5. Our kernel did not bring up the USB gadget (D+ measured at 0 V), so there is no way in over USB either.

This was our initial interpretation. [Tests on the second unit](#update-2026-11-25-root-cause) suggest the first kernel never started.

## Recovery options considered

| Option | Status |
|---|---|
| BOOT button / UBOOT pad | does not work while our DTB is booted |
| MaskROM via an eMMC test point | no eMMC line exposed outside the shields (see [board notes](board-nspanel-pro-86.md)); pad "A" tried, no effect |
| Removing the shield | We left it in place. The contributor in [#446](https://github.com/bzumik1/wallview/issues/446) lifted the clip-on SoC shield on their 86. |
| UART console | No console found on the exposed pads tested on 12 December. The pads under the shield remain untested on panel 1. |

<a name="recovery-procedure-once-a-usb-uart-adapter-is-available"></a>

## Recovery procedure as planned before 2026-12-12 (did not work, see below)

The plan depended on finding a working UART console, interrupting U-Boot and recovering USB access before attempting a restore. The search failed at the first step. No restore was attempted.

## Update 2026-11-25: root cause

Later analysis and tests on a second unit (see the [test log](test-log.md)) showed that the missing `adc-keys` was only one of the problems:

1. The vendor U-Boot chooses the DTB in `board_init`, before the BOOT key is checked. With the BCB set, it ran on our mainline DTB.
2. The vendor U-Boot **hangs on a mainline DTB** (reproduced on unit 2 with a one-shot reboot-mode test, without any persistent write). So on panel 1 our kernel probably never even started; the "kernel/USB failure" was U-Boot.
3. Even with `adc-keys`, BOOT + PC would not have given Loader mode: the vendor USB PHY driver does not know `rockchip,px30-usb2phy`, so VBUS detection fails and the key means "recovery" instead of "download".

A separate one-shot boot on the second panel was an earlier experiment. **Do not repeat it on stock firmware.** The [current loader needs a prepared slot](bring-up-guide.md#two-stage-boot) before it can reach SSH. The predicted failure has not been tested on a stock unit ([#251](https://github.com/bzumik1/wallview/issues/251)).

## Update 2026-12-12: UART attempt

Pads, voltages and the console pin analysis are in the [board notes](board-nspanel-pro-86.md#debug-console).

### Adapter

- The first adapter, an FT232RL, showed up on the Mac as "Unnamed Device" without descriptors. The chip was most likely fine: macOS was holding it as a USB accessory waiting for approval, because the Mac was locked.
- The second adapter, a WCH CH343, passed a TX–RX loopback at 1 500 000 baud and was used for everything below.

### What was done

- Listen only: GND and the adapter RX on a pad, panel powered from micro-USB, through a full power-on. Wires were soldered to U1, U8 and U9, and held or taped on the other pads.
- 14 back-side pads were checked. H1, H2 and T1 read 0 V and T2 reads 5 V, so they were not connected to the adapter. The other 10 were listened to:
  - U6 and U7 at 1 500 000 and 115 200 baud;
  - U8 at 1 500 000 baud, twice after its wire was resoldered (its first runs at 1 500 000 and 115 200 baud were made with a loose wire);
  - U9 at 1 500 000 baud, twice;
  - L1, L3, L4, L5, Q1 and Q2 at 1 500 000 baud.
- Result: no readable text on any pad. U6, U7 and U9 gave only short bursts of garbage at power-on, most likely the line settling at power-on. The other pads gave nothing or a few 0x00 bytes.
- The panel never appeared on USB, not even as a MaskROM device. So either the BootROM found and started the loader on the eMMC, or the SoC does not run at all.
- After 3 minutes powered, no warmth could be felt on the shields. This is inconclusive: a SoC hung at a low clock would not be felt either.
- Front pad E was not measured: the board would have had to be turned over with the soldered wires underneath.

### Conclusion

The test did not establish whether the SoC started. We could not recover the unit through any pad tested. The [console pads under the shield](board-nspanel-pro-86.md#debug-console) were outside the search area. Neither UART nor MaskROM recovery has been demonstrated on this panel. The eMMC was unchanged.

## Lessons

- Every DTB booted through the vendor U-Boot must contain `saradc` and `adc-keys` with the download ("volume up") key, so the BOOT button keeps working.
- Do not do blind boot experiments without a serial console. The plan's test station requires a USB-UART adapter for exactly this reason. The [console on another 86](board-nspanel-pro-86.md#debug-console) does not show whether panel 1 reaches the U-Boot prompt.
- Prefer a recovery path that does not depend on the image under test, for example the BCB `bootonce-bootloader` or a watchdog that clears `misc`.
- Never write state that makes the vendor U-Boot select our image by itself (BCB in `misc`). Test without persistent changes first. Even a one-shot boot can start software that writes to the panel.
- Have an independent review before any eMMC write that could remove the way back.
- Soldering on the small pads near U8 and U9 risks damaging the board: flux burnt there, and one wire broke off its pad and had to be soldered again. Prefer a taped wire for a listen-only test (a wire held by hand cannot be told apart from contact bounce), check continuity after soldering, and fix the wires so they cannot pull on the pad.

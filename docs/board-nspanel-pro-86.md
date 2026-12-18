# NSPanel Pro 86 Main V1.0 – board notes and test points

The voltage tables record DC measurements against GND on [panel 1](incident-2026-11-11-recovery-boot.md), powered from micro-USB. Our UART search on 12 December covered exposed pads. A contributor later found the [debug console](#debug-console) under the SoC shield on a different 86.

## Photos

| Front (component side) | Back (display side) |
|---|---|
| ![Front overview](img/board/photo-front-overview.jpg) | ![Back near PMIC](img/board/photo-back-pmic.jpg) |
| ![Front, Zigbee and ALS](img/board/photo-front-zigbee-als.jpg) | ![Back near USB](img/board/photo-back-usb.jpg) |
| ![Front, eMMC](img/board/photo-front-emmc.jpg) | |

## Front side

![Measured test points, front](img/board/measured-front.jpg)

| Pad | Location | Voltage | Interpretation |
|---|---|---|---|
| A | next to the "QL2349" silkscreen, above the Zigbee module | 0 V | unknown; shorting it to GND did **not** trigger MaskROM |
| B | near the shield corner, next to a diode and two capacitors | 0 V | unknown, looks like a power circuit area, do not short |
| C | just below the BOOT button | 1.7 V | BOOT key / SARADC line |
| D | bottom-right corner next to the screw | 0 V | unknown |
| E | bottom left, by the Wi-Fi module | not measured | unknown |

The small gold dots along the eMMC package edge are package solder, not test points.

### Zigbee module header

![Zigbee header](img/board/measured-front-zigbee-header.jpg)

`RST`, `VCC`, `TX`, `RX`, two unlabeled pads and `GND` next to the `SM-044` module. `VCC` is 3.3 V and none of the other pads is at 1.8 V. This is the EFR32 module's own header (UART, reset, programming), not the SoC console.

## Back side

### Near the micro-USB connector

![Measured test points, back near USB](img/board/measured-back-usb.jpg)

| Pad | Voltage | Interpretation |
|---|---|---|
| U1 | 0 V | GND |
| U2 | 5 V | VBUS |
| U3 | 0 V | USB D+ or D− (0 V means no device pull-up, the panel is not presenting itself on USB) |
| U4 | 0 V | USB D− or D+ |
| U5 | 1.7 V | BOOT key line or USB ID |
| U6 | 2.9 V | signal, idle high; no text when listened to |
| U7 | 2.9 V | signal, idle high; no text when listened to |
| U8 | 2.6 V | signal, idle high, lower average; only 0x00 bytes when listened to |
| U9 | 2.9 V | signal, idle high; no text when listened to |
| GND (labeled) | 0 V | ground |
| DC5V (labeled) | 5 V | 5 V input from the wall base |

U1–U5 match the "GND / VCC / DM / DP / UBOOT" group that The Roboverse documented on the 120 board. U6–U9 looked like the best candidates for the SoC debug UART (UART2), and the lower average on U8 like a TX line with traffic. Listening on panel 1 found no text on any of them (see [Debug console](#debug-console)), so either they are not the console or the SoC does not print anything.

The measurements above apply only to the exposed pads. The Roboverse reports a 1.8 V console on the 120 board. For the 86, see the [SoC console under the shield](#debug-console).

### Near the RK809 PMIC

![Measured test points, back near PMIC](img/board/measured-back-pmic.jpg)

| Pad | Voltage |
|---|---|
| L1 | 2.9 V |
| L2 | 0 V |
| L3 | 2.9 V |
| L4 | 2.9 V |
| L5 | 2.9 V |

### Other back-side pads

![UART search, back near PMIC](img/board/uart-search-back-pmic.jpg)

![UART search, back near USB](img/board/uart-search-back-usb.jpg)

| Pad | Location | Voltage | Interpretation |
|---|---|---|---|
| H1 | left of the labeled GND pad | 0 V | not an idle UART TX line, which would sit high |
| H2 | left of the labeled DC5V pad | 0 V | not an idle UART TX line |
| T1 | top edge, next to the mounting hole | 0 V | not an idle UART TX line |
| T2 | left of the `EARC` part | 5 V | a supply, never connect it to an adapter |
| Q1 | next to the small QFN chip at the bottom corner | 2.9 V | signal, idle high; no text when listened to |
| Q2 | below Q1 | 2.9 V | signal, idle high; no text when listened to |

## MaskROM

No accessible pad sits at 1.8 V, so no eMMC data, command or clock line is exposed on either side outside the shields. MaskROM via a test point is not possible on this board without going under a shield. The 120 board has a documented D0 pad next to the ALS connector; the 86 board does not have it in the same place.

## Debug console

Our [12 December search](#search-on-panel-1-2026-12-12) found no usable console **outside** the shield on panel 1. In [issue #446](https://github.com/bzumik1/wallview/issues/446), the contributor confirmed the SoC console **under** the clip-on shield on their own NSPanel Pro 86. We have not measured these pads on our panels or demonstrated recovery through them.

![Three pads labelled GND, RX and TX from top to bottom, just left of the BOOT button with the SoC shield off](img/board/uart-console-86.jpg)

Photo by [@basilfx](https://github.com/basilfx), cropped by us and used with permission.

The contributor reported about **2.9 V** at idle. Their CH34x adapter worked at **1 500 000 baud** on Ubuntu 26.10, but they could not get it to work at that speed on their MacBook M4 Pro. We read their output as spanning DDR initialisation through to an Android shell. We recommend **8N1** (eight data bits, no parity, one stop bit). The contributor did not specify the framing.

**Switch off mains at the breaker before removal. With the panel open, never use mains or the mains base. Power it only from a low-voltage USB source (PC or USB charger) through the internal micro-USB port.**

The contributor gently lifted the shield with a pointed tool, starting at the speaker side. They reported that the thermal pad on top comes loose easily. Disconnect all power before handling the shield, take precautions against static discharge and use a non-conductive tool. We recommend putting the thermal pad back in its original position during reassembly.

### Adapter requirements

1. **Measure before connecting an adapter.** With only USB power connected to the panel, use a multimeter to measure the pad marked TX against GND. Expect TX to idle high, around 2.9 V. Stop if the reading is unexpected, especially above 3.3 V. The labels suggest TX and RX from the SoC's perspective. The contributor did not specify which pad they measured, and idle voltage alone cannot confirm direction.
2. **Never use 5 V logic.** A 1.8 V input can be damaged by 2.9 V. Use a 3.3 V adapter only if its RX input tolerates the measured voltage and recognises it as high. Set any 5 V / 3.3 V selector to 3.3 V and check the adapter specification. Some jumpers change only VCC, leaving the signal levels unchanged.
3. Disconnect USB power before wiring. For listening only, connect GND to GND and the adapter's RX to the pad marked TX. Leave the adapter's TX and VCC disconnected. Restore panel power only through micro-USB. Readable boot output confirms the transmit pad. If there is none, stop and check the hardware and serial settings.

Seeing boot output does not establish that U-Boot can be interrupted or that USB Loader mode can be restored.

### Pins and speed

Labels: **[P]** proven on panel 1, **[S]** stated by vendor code or source code, **[A]** assumed.

- UART2 has two pin pairs [S]: M0 is GPIO1_D2 TX and GPIO1_D3 RX, M1 is GPIO2_B4 TX and GPIO2_B6 RX. The vendor kernel DTS puts its debug console (`fiq-debugger`) on `uart2m0` at 1 500 000 baud 8N1 [S].
- The vendor DDR init blob (the `idbloader`, identical on both panels) sets the UART2 pin select to M1, muxes GPIO2_B4 and GPIO2_B6 to UART2 and programs 1 500 000 baud [S]. So the first boot messages go out on M1 TX [S].
- The miniloader and BL31 print through UART2 without touching its pin mux, so they also use M1 [S; the scan follows constant addresses only].
- The vendor U-Boot switches the UART2 select to M0 at the start of `board_init`, before it loads the kernel DTB [S]. In mainline `pinctrl-rockchip.c` that select only routes RX [S], so U-Boot probably reads keys (Ctrl-C at autoboot) on M0 RX, GPIO1_D3 [A], and probably keeps printing on M1 TX [A].
- No U-Boot code writes the GPIO1_D2 (M0 TX) iomux register as a constant, and U-Boot's own DTB has no `pinctrl-0` for the console [S]. GPIO1_D2 drives UART2 TX only if its reset-default mux is UART2 (needs the TRM), or once the kernel DTB's `uart2m0` pinctrl is applied, by U-Boot after it loads that DTB or by the kernel [A].
- The vendor host software drives GPIO1_D2 as sysfs gpio58 (see the [Zigbee radio notes](zigbee-radio-firmware.md)), so on this board M0 TX may be wired to something else rather than to a test pad [A].
- GPIO2_B4 and GPIO2_B6 are also camera (CIF) data pins. The panel has no camera, so they may not be routed to any pad at all [A].

So a pad that shows boot loader text must carry M1 TX; a pad on M0 TX may stay silent until the kernel DTB's `uart2m0` pinctrl is applied [A].

### Search on panel 1 (2026-12-12)

- Adapter: a WCH CH343 (3.3 V, 1 500 000 baud), checked by a TX–RX loopback at 1 500 000 baud [P]. Listen only: GND and the adapter RX, never its TX or VCC.
- 14 back-side pads were checked: 10 idle high and were listened to through a full power-on, 4 (H1, H2, T1, T2) were left out because of their voltage [P].
- U6 and U7 at 1 500 000 and 115 200 baud; U8 at 1 500 000 baud twice after its wire was resoldered (its first runs at 1 500 000 and 115 200 baud were made with a loose wire); U9 at 1 500 000 baud twice; L1, L3, L4, L5, Q1 and Q2 at 1 500 000 baud [P].
- No pad gave any readable text [P]. U6, U7 and U9 gave short bursts of garbage at power-on (on U7 about 9–10 ms of low or irregular line, the same length at both baud rates), most likely the line settling at power-on, not text [A]. The other pads gave nothing or a few 0x00 bytes [P].
- The panel never showed up on USB, not even as a MaskROM device [P]. So either the BootROM found and started the loader on the eMMC, or the SoC does not run at all [A].

This test could not establish whether the SoC started. The pads under the shield were outside the search area. See the [incident report](incident-2026-11-11-recovery-boot.md#update-2026-12-12-uart-attempt).

# NSPanel Pro 86 Main V1.0 – board notes and test points

All voltages are DC, measured against GND with a multimeter while the board was powered from the micro-USB port. All measurements are from panel 1, which is stuck booting our test image (see the [incident report](incident-2026-11-11-recovery-boot.md)). It was first thought that U-Boot and possibly our kernel were running; the UART search of 2026-12-12 found no sign of either, though the console may simply not be on a reachable pad (see [Debug console](#debug-console)).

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

The logic level of these pads is about 3 V. The Roboverse reports a 1.8 V console on the 120 board, but on this 86 board a 3.3 V adapter is the right choice.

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

Labels: **[P]** proven on panel 1, **[S]** stated by vendor code or source code, **[A]** assumed.

### Pins and speed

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

So either the SoC does not start, or its console is on pads we did not reach (under a shield, or not routed out) [A]. See the [incident report](incident-2026-11-11-recovery-boot.md#update-2026-12-12-uart-attempt).

### Adapter requirements

- 3.3 V logic; the pads idle at about 2.9 V.
- Must support 1 500 000 baud (CH340, CH343 or FTDI; the original CP2102 tops out at 1 Mbaud).
- Connect only GND and the adapter RX first (listen only), never the adapter's VCC.

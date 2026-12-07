# Zigbee radio firmware upgrade

The development panel's EFR32MG21 left the factory with the EmberZNet 6.10.1 NCP (EZSP 8). Since 2026-11-30 it runs the EmberZNet 9.1.1.2 NCP built from source (EZSP 19, see `radio-modes.md`); this page covers the first step, ITEAD's 8.0.2, and the procedure that all later flashes follow. Newer ITEAD Android images ship `ncp-uart-hw_nspanelpro86-120_v8.0.2.0.gbl` in `oem.img` (`/firmware/`): EmberZNet 8.0.2 (Simplicity SDK 4), hardware flow control, GBL 3 with one uncompressed `ERASEPROG` tag (241,988 bytes at 0x4000, ending at 0x3F144, stack pointer 0x20001000, reset vector 0x4E9D), unsigned, CRC valid. Its EZSP protocol is 14, which bellows and Zigbee2MQTT's `ember` adapter support. ITEAD's own host (`zgateway`, `libfreezgb.so`) installs it with EZSP `launchStandaloneBootloader` and an XMODEM upload whenever the file version is newer than the NCP version, so panels that left the factory with 6.10.x are upgraded the same way by ITEAD's Android update. The image is vendor firmware: take it from your own panel's backup, never from this repository.

## What is proven

- 2026-11-27, development panel: EZSP `launchStandaloneBootloader` (mode 1) over the agent's TCP bridge starts **Gecko Bootloader v1.12.00** at 115200 baud, and `run` returns to the application (see `test-log.md`). The bootloader is reachable from software, without a reset GPIO, USB or opening the panel.
- 2026-11-30, development panel: upgraded to **EmberZNet 8.0.2.0 build 397, EZSP protocol 14** with the procedure below in one run (about 60 s, `Serial upload complete`, no rejection). The new application answered at once at 115200, still without flow control on the host side (RTS raised by the kernel); EUI64 unchanged, no network. UART5 pinmux showed TX, RX, CTS and RTS owned by the serial device. Manufacturing board name and manufacturer tokens are empty on this radio.
- 2026-11-30, development panel: 8.0.2 → Nabu Casa-built **EmberZNet 9.1.1.2, EZSP 19** (upload 48 s); bootloader re-entry from 9.1.1.2 proven. Then the OpenThread RCP and back to 9.1.1.2, with re-entry over Spinel proven (see `radio-modes.md`).
- The vendor host also drives sysfs gpio58 (GPIO1_D2). On the mainline device tree that pin is the debug console TX (`uart2m0`), so it is not used as a reset line until its function is confirmed read-only.

## Radio pins

Read from ITEAD's 8.0.2 application by emulating its start-up and logging the writes to the GPIO routing registers (2026-11-30, offline):

| Signal | EFR32MG21 pin | Mode |
| --- | --- | --- |
| USART0 TX | PD1 | push-pull |
| USART0 RX | PD0 | input, pull-up |
| USART0 CTS | PC3 | input, pull-down |
| USART0 RTS | PC4 | push-pull |
| SWO (trace output) | PA3 | push-pull, driven high |

Packet trace (PTI) and antenna diversity routes stay disabled. Any router or OpenThread RCP image for this board must use exactly these UART pins and keep PA3 high like ITEAD's image; an image with other pins locks the radio out of software recovery.

## Flow control

The 8.0.2 image expects RTS/CTS. The agent reads `/data/wallview/radio-flow-control` when the bridge opens `ttyS5`: `hardware` sets CRTSCTS, anything else (or no file) runs without flow control. In both cases the agent raises RTS, so a hardware flow control image can transmit before the file is written. The Gecko bootloader uses no flow control, so the file must be absent while flashing. `px30.dtsi` muxes UART5 TX, RX, CTS and RTS.

## Procedure

Run under the panel lock, on stable power, from a wired host, with the owner's explicit approval of the one-way risk, after an independent review.

Read-only checks first:
- `/sys/kernel/debug/pinctrl/*/pinmux-pins`: the UART5 TX, RX, CTS and RTS pins belong to the serial device.
- Manufacturing tokens (board name, EUI64) read over EZSP match an NSPanel Pro.

1. Radio mode Zigbee coordinator, no host connected (ZHA and Zigbee2MQTT not using port 6638), `/data/wallview/radio-flow-control` absent.
2. Record the EZSP and stack version (`universal-silabs-flasher --device socket://<panel>:6638 probe`); the bootloader version comes from the entry test.
3. Check the image: `universal-silabs-flasher dump-gbl-metadata --firmware <gbl>` parses it, and its CRC is valid.
4. Flash: `universal-silabs-flasher --device socket://<panel>:6638 flash --firmware <gbl>`. It probes the application, enters the bootloader, uploads with XMODEM and runs the new application.
5. Verify the new EZSP version at 115200, then prove re-entry: `launchStandaloneBootloader`, menu, `2` (run), probe again. Then write `hardware` to `/data/wallview/radio-flow-control`, switch Radio mode Off and on again, and verify EZSP again.
6. Release the lock; log the result in `test-log.md`.

## Way back

- **Image rejected:** a bootloader that does not accept the GBL header or tag rejects it in the first XMODEM block, before anything is erased; `run` then returns to 6.10.1.
- **Upload interrupted:** the application area may be partly written, and Gecko Bootloader v1.12 only checks the reset vector before starting an application, so it may start a partial image. Retry the upload from the bootloader menu at once; never reset or power-cycle the panel with a partial image.
- **New application runs but does not answer:** while the file says `hardware`, writes block when CTS is not asserted, so first remove `/data/wallview/radio-flow-control` and retry, then retry with it set. If EZSP still does not answer, the bootloader cannot be entered from software and the radio needs a confirmed reset/bootloader GPIO or SWD (panel opened). This is the residual risk of the upgrade, and its worst case needs the panel opened.
- **Back from a newer image:** the ITEAD 8.0.2 GBL can be flashed again from the bootloader. EmberZNet does not migrate NVM3 data backwards, so restore the network from a ZHA backup.
- **No way back to 6.10.1:** the factory application cannot be read out without SWD, and EmberZNet does not support downgrades of its NVM3 data. The upgrade is one-way. Only images built for this board's [radio pins](#radio-pins) and proven on the panel can be left again from software: ITEAD's 8.0.2 and the project's own NCP and OpenThread RCP from `radio-firmware/manifests/`, whose bootloader re-entry was proven on 2026-11-30 (`radio-modes.md`, `test-log.md`). The project's router image is built for these pins but not flashed yet, because it could restart in a loop that only SWD ends (`radio-modes.md`). A generic Silicon Labs image uses other UART pins and would lock the radio out until SWD.
- Network state lives in the radio's NVM3 tokens and migrates forward. Back up first in every case: `bellows backup`, manufacturing tokens and the `probe` output.

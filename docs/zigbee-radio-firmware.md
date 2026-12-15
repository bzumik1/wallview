# Zigbee radio firmware upgrade

The development panel's EFR32MG21 left the factory with the EmberZNet 6.10.1 NCP (EZSP 8). Since 2026-11-30 it runs the EmberZNet 9.1.1.2 NCP built from source (EZSP 19, see `radio-modes.md`); this page covers the first step, ITEAD's 8.0.2, and the procedure that all later flashes follow. Newer ITEAD Android images ship `ncp-uart-hw_nspanelpro86-120_v8.0.2.0.gbl` in `oem.img` (`/firmware/`): EmberZNet 8.0.2 (Simplicity SDK 4), hardware flow control, GBL 3 with one uncompressed `ERASEPROG` tag (241,988 bytes at 0x4000, ending at 0x3F144, stack pointer 0x20001000, reset vector 0x4E9D), unsigned, CRC valid. Its EZSP protocol is 14, which bellows and Zigbee2MQTT's `ember` adapter support. ITEAD's own host (`zgateway`, `libfreezgb.so`) installs it with EZSP `launchStandaloneBootloader` and an XMODEM upload whenever the file version is newer than the NCP version, so panels that left the factory with 6.10.x are upgraded the same way by ITEAD's Android update. The image is vendor firmware: take it from your own panel's backup, never from this repository.

> [!WARNING]
> **If an upload was interrupted, keep power on and never reset the panel.** [Check who started the upload](radio-modes.md#interrupted-radio-upload) before using any manual procedure here.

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

The 8.0.2 image and the project's own images expect RTS/CTS; the factory 6.10.1 NCP uses software flow control (XON/XOFF). `px30.dtsi` muxes UART5 TX, RX, CTS (GPIO3_A3) and RTS (GPIO3_A5), so no device tree change is needed.

When the coordinator bridge opens `ttyS5`, the agent decides from `/data/wallview/radio-flow-control` and from the last probe of the radio:

| File | Radio | Bridge |
| --- | --- | --- |
| `hardware` | any | CRTSCTS |
| `none` | any | no flow control |
| absent or anything else | an NCP that reports hardware flow control over Nabu Casa's XNCP extension, with CTS asserted when the bridge opens | CRTSCTS |
| absent or anything else | any other radio, or CTS not asserted | no flow control |

- The probe asks an NCP with EZSP 13 or newer, as bellows does, for its XNCP features (EZSP `customFrame`, XNCP `GET_SUPPORTED_FEATURES`) and, if it lists the flow control type, for that type (`GET_FLOW_CONTROL_TYPE`). From EZSP 14 the `customFrame` status is a 4-byte `sl_status_t`. Older NCPs, such as the factory 6.10.1 (EZSP 8), get no custom frame, since some vendors use their own protocol there. The project's NCP carries the XNCP extension and reports hardware; ITEAD's 8.0.2 is not expected to carry it (not run against a panel), so it runs without flow control unless the file says `hardware`.
- The CTS check guards against a line that is not driven: with CRTSCTS the UART would not send while CTS is deasserted, and the bridge would look dead. The agent logs the choice (`radio: /dev/ttyS5, flow control hardware`).
- While a host is connected, the bridge turns CRTSCTS off again when CTS stays deasserted for 1 s or when the radio prints `begin upload` (the Gecko bootloader uses no flow control and does not drive its RTS pin), and logs why. Changing the line settings of the PX30's DesignWare UART mid-session may clear its FIFOs, so a few bytes can be lost at that moment; ASH and XMODEM retry them. It stays off until the bridge opens again, so a flash by hand through the coordinator bridge does not stall; writing `none` to the file before such a flash (step 1 below) avoids even the 1 s wait.
- In every case the agent raises RTS when it opens the port, so a hardware flow control image can transmit without CRTSCTS too.
- The recovery bridge, the probes and the agent's own flash always run without flow control.
- The same file governs `otbr-agent` in Radio mode Thread: only `hardware` adds `uart-flow-control` to its radio URL. An RCP cannot report its flow control, so there is no automatic choice for it, and `otbr-agent` gets no CTS check or release ([Thread border router](radio-modes.md#thread-border-router)). With `hardware` and CTS held deasserted, `otbr-agent` cannot write to the radio and gives up, within seconds at its start and within tens of seconds while running (it first tries to restore the RCP), and the agent restarts it with backoff instead of hanging. The way back is to write `none` to the file: the agent reads it at every start of `otbr-agent`, so the next retry, at most 60 s later, runs without flow control; stopping the agent (`/etc/init.d/S60wallview-agent stop`; its script starts it again after 5 s) makes that immediate. The development panel may still have `hardware` in the file, so the panel test records its content first.

Way back from the automatic choice:
- Write `none` to `/data/wallview/radio-flow-control`, then set Radio mode to Off and to Zigbee coordinator again: the file is read only when the bridge opens.
- Radio mode Off closes the port and clears CRTSCTS in any case.
- An agent from before this change, such as the other slot right after the update that brings it, never turns CRTSCTS on by itself; it uses it only with `hardware` in the file.

`wallview-agent radio-check` measures the flow control lines against the running NCP:
- It refuses unless Radio mode is Off and no flash is marked.
- It exits 0 only when the reset held back by RTS was acknowledged and every echo came back unchanged, 1 on a refusal, an error or a failed measurement, and 2 with an argument.
- It takes the same `flock` on the UART as the agent, so an agent that opens the port meanwhile fails instead of interleaving bytes. An agent without that lock (releases before it) must be stopped first.
- It never enters the bootloader and does not write the application or the bootloader: it only sends ASH resets and EZSP `version`, `customFrame` (XNCP `GET_SUPPORTED_FEATURES`, `GET_FLOW_CONTROL_TYPE`) and `echo` commands. Each ASH reset restarts the NCP's application.

It prints:
- the modem lines, and the version and XNCP flow control type from the probe;
- an ASH reset sent while RTS is deasserted: an NCP that honours its CTS sends nothing until RTS is asserted again, then acknowledges the reset at once, which proves that host RTS reaches radio CTS. CTS is sampled every millisecond meanwhile. A restarting NCP releases its RTS pin and the host's CTS pin has no pull, so CTS changes are only consistent with radio RTS reaching host CTS, and no changes do not disprove it;
- 200 EZSP `echo` round trips of 100 bytes without and with CRTSCTS, with the UART's overrun and framing counters (`TIOCGICOUNT`), and the CTS change count with CRTSCTS (without it the kernel does not count them). One frame is in flight at a time, which the NCP's 128-byte receive buffer always takes, so the radio never needs to stop the host: a clean run with CRTSCTS shows that it breaks nothing, not that backpressure works.

On the panel with the 9.1.1.2 NCP (2026-12-12) it showed host RTS reaching radio CTS and clean echo runs with and without CRTSCTS, and the agent chose hardware flow control by itself ([test log](test-log.md)).

## Procedure

Run under the panel lock, on stable power, from a wired host, with the owner's explicit approval of the one-way risk, after an independent review.

Read-only checks first:
- `/sys/kernel/debug/pinctrl/*/pinmux-pins`: the UART5 TX, RX, CTS and RTS pins belong to the serial device.
- Manufacturing tokens (board name, EUI64) read over EZSP match an NSPanel Pro.

1. Radio mode Zigbee coordinator, no host connected (ZHA and Zigbee2MQTT not using port 6638), `none` in `/data/wallview/radio-flow-control`.
2. Record the EZSP and stack version (`universal-silabs-flasher --device socket://<panel>:6638 probe`); the bootloader version comes from the entry test.
3. Check the image: `universal-silabs-flasher dump-gbl-metadata --firmware <gbl>` parses it, and its CRC is valid.
4. Flash: `universal-silabs-flasher --device socket://<panel>:6638 flash --firmware <gbl>`. It probes the application, enters the bootloader, uploads with XMODEM and runs the new application.
5. Verify the new EZSP version at 115200, then prove re-entry: `launchStandaloneBootloader`, menu, `2` (run), probe again. Then remove `/data/wallview/radio-flow-control`, switch Radio mode Off and on again, check the agent's log for the flow control it chose, and verify EZSP again.
6. Release the lock; log the result in `test-log.md`.

## Way back

**Keep the panel powered after an interrupted upload.** The steps below are for a manual flasher only. If the agent started the upload from Home Assistant, follow [Radio status](radio-modes.md#interrupted-radio-upload). A second client can block the agent's recovery.

- **Manual upload interrupted:** keep the panel powered. If the flasher reports an interrupted transfer and the same host still has the bootloader menu and the same verified image, retry the complete upload there immediately. Never send `2` (run), reset or power-cycle with a partial image. If the menu is missing, the image was rejected or completion is uncertain, [stop and ask for help](recovery.md#asking-for-help).
- **Upload completed and the new coordinator is running but the host cannot communicate:** check the [flow control setting](#flow-control). With no upload in progress, try `none`, then `hardware`, reopening the coordinator bridge after each change. Removing the file restores automatic selection. The recovery bridge and the agent's own uploads always use no flow control. If communication still fails, stop. No reset GPIO or SWD recovery procedure is confirmed for this panel.
- **Back from a newer image:** the ITEAD 8.0.2 GBL can be flashed again from the bootloader. EmberZNet does not migrate NVM3 data backwards, so restore the network from a ZHA backup.
- **No way back to 6.10.1:** the factory application cannot be read out without SWD, and EmberZNet does not support downgrades of its NVM3 data. The upgrade is one-way. Only images built for this board's [radio pins](#radio-pins) and proven on the panel can be left again from software: ITEAD's 8.0.2 and the project's own NCP and OpenThread RCP from `radio-firmware/manifests/`, whose bootloader re-entry was proven on 2026-11-30 (`radio-modes.md`, `test-log.md`). The project's router image is built for these pins and was run on the development panel on 2026-12-14 and left again from software, but it is not released, because parts of its guard against a restart loop that only SWD ends are unproven (`radio-modes.md`). A generic Silicon Labs image uses other UART pins and would lock the radio out until SWD.
- Network state lives in the radio's NVM3 tokens and migrates forward. Back up first in every case: `bellows backup`, manufacturing tokens and the `probe` output.

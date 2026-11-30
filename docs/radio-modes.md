# Radio modes: Zigbee router and Thread

The panel's EFR32MG21 needs a different application for each Radio mode: ITEAD's EmberZNet NCP for Zigbee coordinator (`zigbee-radio-firmware.md`), a Zigbee router, and an OpenThread RCP for Thread. ITEAD only ships the NCP (EmberZNet 8.0.2), so the router, the RCP and a newer coordinator NCP are built from Nabu Casa's open-source [silabs-firmware-builder](https://github.com/NabuCasa/silabs-firmware-builder) (the firmware of the Home Assistant Connect ZBT-1, also an EFR32MG21), with manifests for this board in `radio-firmware/manifests/`.

## Board manifests

- Device `EFR32MG21A020F768IM32`: ITEAD's application keeps NVM3 at 0xB6000, which is the end of a 768 KiB part.
- USART0 on TX PD1, RX PD0, CTS PC3, RTS PC4 with hardware flow control, as read from ITEAD's image.
- PA3 is driven high, as ITEAD's image does; its purpose is unknown, so a `simple_led` instance with active-low polarity keeps it high while "off".
- Coordinator NCP at 115200 with hardware flow control, Nabu Casa's xncp extensions and the current Simplicity SDK EmberZNet; it replaces ITEAD's 8.0.2 once reviewed and tested.
- Router at 115200 baud (its CLI can restart into the Gecko bootloader); RCP also at 115200 for now, because the agent's bridge and the recovery path run at 115200 (460800 only once the bridge supports and has tested it); the RCP's NVM3 is set to 32 KiB so all three images keep NVM3 at 0xB6000 like ITEAD's.

## Build

`.github/workflows/radio-firmware.yml` builds both images on GitHub Actions from a pinned builder commit whenever `radio-firmware/` changes. The GBL files are kept as workflow artifacts for 30 days and are never committed.

## Before any flash

- Independent review of the manifests and of the built images (pins in the disassembly, NVM3 location, application start 0x4000 for the 16 KiB Gecko Bootloader v1.12.00).
- Each image must prove that it can return to the bootloader over the UART (router: CLI `bootloader reboot`; RCP: Spinel reset to bootloader) before the agent relies on it.
- Switching modes rewrites the application and its NVM3 data: the Zigbee network on the coordinator is lost unless ZHA has a backup to restore. Going back to coordinator mode means flashing ITEAD's NCP again.

## Review (2026-11-30, Fable 5.2, offline)

- F768 confirmed: ITEAD's NVM3 at 0xB6000 (32 KiB) and manufacturing tokens at 0xBE000; the NCP and router match exactly.
- All three carry the classic bootloader entry (0xF00F0202 at 0x20000000, then system reset) that Gecko Bootloader v1.12 expects, and the same application properties as ITEAD's image. HFXO setup and CTUNE source are identical to ITEAD's.
- Coordinator NCP: GO, flash first. ITEAD to this NCP reuses the tokens in place; going back to 8.0.2 is a downgrade, so restore from a ZHA backup.
- Router: only after the NCP has proven bootloader re-entry on the panel. Its stack asserts on DEVINFO SWCAPA1.RFMCUEN, unproven on this chip. `router_nvram_reset` wipes the coordinator's network on first boot.
- RCP: rebuilt at 115200 with 32 KiB NVM3 after the review. Emulated again: USART0 on PD1/PD0 with CTS PC3 and RTS PC4, CLKDIV 0x14B0 as in the ITEAD image and the NCP (the first build wrote 0x470, 460800 baud), NVM3 base 0xB6000. Still untested on the panel.
- Gecko Bootloader v1.12 only checks the reset vector before starting an application: after an interrupted upload, retry from the bootloader menu at once and never reset or power-cycle with a partial image.

# Radio modes: Zigbee coordinator, Zigbee router and Thread

The panel's EFR32MG21 needs a different application for each Radio mode: an EmberZNet NCP for Zigbee coordinator, a Zigbee router, and an OpenThread RCP for Thread. ITEAD only ships the NCP (EmberZNet 8.0.2, see `zigbee-radio-firmware.md`), so all three images are built from Nabu Casa's open-source [silabs-firmware-builder](https://github.com/NabuCasa/silabs-firmware-builder) (the firmware of the Home Assistant Connect ZBT-1, also an EFR32MG21), with manifests for this board in `radio-firmware/manifests/`.

## Status (2026-11-30)

| Image | Manifest | Version | Development panel |
| --- | --- | --- | --- |
| Coordinator NCP | `nspanel_pro_zigbee_ncp.yaml` | EmberZNet 9.1.1.2, EZSP 19 | **running**; flashed from ITEAD 8.0.2, bootloader re-entry proven |
| Thread RCP | `nspanel_pro_openthread_rcp.yaml` | OpenThread `SL-OPENTHREAD/3.1.1.0` | flashed and tested, then replaced by the NCP again; bootloader re-entry over Spinel proven |
| Zigbee router | `nspanel_pro_zigbee_router.yaml` | EmberZNet 9.1.1.2 | built and reviewed, **not flashed** (see the review below) |

All results are in `test-log.md`. Switching between the images runs from software over the UART; no image tested so far needs the panel opened to leave it.

Not done yet:
- Host flow control: every test so far ran without CRTSCTS on the panel (RTS raised by the kernel and the agent). The agent from main reads `/data/wallview/radio-flow-control`; it is turned on once that agent is installed.
- Switching from Home Assistant (see below): today a host flashes the images by hand.
- `otbr-agent` for Thread is not in the rootfs yet, so the RCP has no user on the panel.

## Board manifests

- Device `EFR32MG21A020F768IM32`: ITEAD's application keeps NVM3 at 0xB6000 (32 KiB), which is the end of a 768 KiB part, and the manufacturing tokens at 0xBE000. All three images keep that layout.
- USART0 on TX PD1, RX PD0, CTS PC3, RTS PC4 with hardware flow control, as read from ITEAD's image.
- PA3 is the SWO pin; ITEAD's image drives it high, so a `simple_led` instance with active-low polarity keeps it high while "off".
- All three run at 115200, because the agent's bridge and the recovery path run at 115200. The RCP was first built at 460800, which nothing on the panel can reach; it is 115200 until the bridge supports and has tested a faster rate.
- Coordinator NCP: Nabu Casa's xncp extensions, board name "WallView", manufacturer "NSPanel Pro 86".
- Router: its CLI can restart into the Gecko bootloader (`bootloader reboot`).
- RCP: Nabu Casa's patches for the GP RX filter and bounded UART transmit, and its watchdog extension.

## Build

`.github/workflows/radio-firmware.yml` builds the three images on GitHub Actions from a pinned builder commit whenever `radio-firmware/` changes. The GBL files are kept as workflow artifacts for 30 days and are never committed. Builds are not bit-reproducible: each run gives new sha256 values, so the sha256 of the exact file that was reviewed is the one to check before a flash.

## Flashing by hand

The procedure for the bridge, the lock and the checks is in `zigbee-radio-firmware.md`. All images use `universal-silabs-flasher` 1.3.0 on a host, over the agent's TCP bridge (Radio mode Zigbee coordinator gives a raw serial bridge on port 6638 whatever the radio runs):

| From | Command |
| --- | --- |
| an NCP | `universal-silabs-flasher --device socket://<panel>:6638 --probe-methods ezsp:115200,bootloader:115200,spinel:115200 flash --firmware <gbl>` |
| the RCP | `universal-silabs-flasher --device socket://<panel>:6638 --probe-methods spinel:115200,bootloader:115200,ezsp:115200 flash --allow-cross-flashing --firmware <gbl>` |
| check only | `universal-silabs-flasher --device socket://<panel>:6638 --probe-methods <ezsp\|spinel>:115200 probe` |

- `--allow-cross-flashing` is needed to change the firmware type (Zigbee to OpenThread or back).
- Never use `--bootloader-reset`: it toggles GPIOs this board does not have.
- Bootloader entry: EZSP `launchStandaloneBootloader` from an NCP (the NCP often does not answer before it restarts, which is normal), Spinel reset with reason bootloader from the RCP (menu after about 3.5 s), CLI `bootloader reboot` from the router.
- Upload times at 115200: NCP 48 s, RCP 21 s.
- After every flash, prove re-entry at once: enter the bootloader from the new application, send `2` (run), probe again.

## Before any flash

- Independent review of the manifests and of the built image (pins in the disassembly, NVM3 location, application start 0x4000 for the 16 KiB Gecko Bootloader v1.12.00).
- The owner's written approval in the thread, naming the flash.
- Switching modes rewrites the application and its NVM3 data: a Zigbee network on the coordinator is lost unless ZHA has a backup to restore. Back up ZHA before any flash once the coordinator has a network.
- Gecko Bootloader v1.12 only checks the reset vector before starting an application: after an interrupted upload, retry from the bootloader menu at once and never reset or power-cycle with a partial image.

## Review (2026-11-30, Fable 5.2, offline)

- F768 confirmed: ITEAD's NVM3 at 0xB6000 (32 KiB) and manufacturing tokens at 0xBE000; the NCP and router match exactly.
- All three carry the classic bootloader entry (0xF00F0202 at 0x20000000, then system reset) that Gecko Bootloader v1.12 expects, and the same application properties as ITEAD's image. HFXO setup and CTUNE source are identical to ITEAD's.
- Coordinator NCP: GO, flash first. ITEAD to this NCP reuses the tokens in place; going back to 8.0.2 is a downgrade, so restore from a ZHA backup.
- Router: only after the NCP has proven bootloader re-entry on the panel (done). Its stack asserts at boot on DEVINFO SWCAPA1.RFMCUEN, which is not proven on this chip; the NCP's equivalent check (SWCAPA1.NCPEN) passes. If RFMCUEN were clear, the router would restart in a loop and could only be left over SWD, so it is not flashed until that bit is known. `router_nvram_reset` wipes the coordinator's network on first boot.
- RCP: rebuilt at 115200 with 32 KiB NVM3 after the review. Emulated again: USART0 on PD1/PD0 with CTS PC3 and RTS PC4, CLKDIV 0x14B0 as in the ITEAD image and the NCP (the first build wrote 0x470, 460800 baud), NVM3 base 0xB6000. A second review before the panel test passed it with a direct Spinel bootloader-reset script as fallback (not needed).

## Switching from Home Assistant (planned, #3)

- **Select:** `Off`, `Zigbee coordinator`, `Zigbee router`, `Thread`. Labels are append-only.
- **Images:** built from source by `radio-firmware.yml`. A run on main publishes them as a GitHub release, and the rootfs build downloads a pinned release (tag plus sha256 per file) into `/usr/share/wallview/radio/`. The panel downloads nothing, so switching works offline.
- **Switch, in `wallview-agent`:**
  1. Stop the bridge or `otbr-agent`.
  2. Probe the running application: EZSP, Spinel or the router CLI, at 115200.
  3. Enter the bootloader as above.
  4. Check the sha256, then XMODEM-CRC upload, then run.
  5. Probe the new application. Only then write `/data/wallview/radio-mode`.
- **If an upload fails:** retry from the menu at once, then fall back to the previous image.
- **Updates:** the radio is never updated automatically. When the rootfs carries a newer image than the one running, Home Assistant shows an update entity for the radio firmware; installing it flashes the same way. During a flash Zigbee or Thread is down, and before a coordinator update ZHA should have a backup.
- **Per mode:**
  - Thread: `otbr-agent` in Buildroot, started only in Thread mode, with the REST API for the Home Assistant OTBR integration.
  - Router: joins an open network through network steering.
- **Gate:** router and Thread are offered in the select only after each image has been flashed and proven on the panel by hand.

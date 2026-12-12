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
- Switching from Home Assistant (see below) is in the agent, but the rootfs carries no images yet, so the select still offers only Off and Zigbee coordinator and a host flashes by hand.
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

The procedure for the bridge, the lock and the checks is in `zigbee-radio-firmware.md`. All images use `universal-silabs-flasher` 1.3.0 on a host, over the agent's TCP bridge (Radio mode Zigbee coordinator gives a raw serial bridge on port 6638 whatever the radio runs; so does any mode while the radio waits in its bootloader and the agent cannot recover it, see "Recovery bridge" below):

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

## Switching from Home Assistant (#3)

- **Select:** `Off`, `Zigbee coordinator`, `Zigbee router`, `Thread`. Labels are append-only. A mode is offered only when this OS can run it: Off and Zigbee coordinator always; Thread once the agent stops `otbr-agent` before a flash (`THREAD_READY`, false until the Thread PR) and `/usr/sbin/otbr-agent` and an RCP image are present; Zigbee router only once RFMCUEN is proven on this chip (`ROUTER_PROVEN` in `agent/src/radio/mod.rs`, false today) and its image is present.
- **Never one tap:** choosing a mode whose firmware already runs applies at once. Otherwise the select only shows the mode as pending (for 10 minutes) and Radio status asks for **Apply radio mode**, which starts the flash. Apply and Install are refused while a Zigbee host is connected to the bridge: ZHA must be backed up and disabled (or Zigbee2MQTT stopped) first.
- **Images:** `/usr/share/wallview/radio/` (`WALLVIEW_RADIO_IMAGES` overrides it for tests) holds the GBL files and a `SHA256SUMS` file in `sha256sum` format; only files listed there are used. The firmware type and version come from the image's own Nabu Casa metadata (`fw_type`, `ezsp_version`, `ot_rcp_version`, `sdk_version`), and an image must state `baudrate` 115200. One image per type; the sha256 and type are checked again just before a flash. How the files get into the rootfs (a pinned GitHub release or a build from source) is open until the licence question is decided; the agent does not depend on it, and the panel downloads nothing.
- **GBL check:** the CRC32 over the whole file, and only plain application tags (header, application, program, erase-program, metadata, end). Bootloader and Secure Engine upgrades, encrypted, signed, compressed and delta images are refused, as is a program tag outside the application area (0x4000 to the NVM3 start) or an image whose vector table does not point into RAM and the application area: Gecko Bootloader 1.12 checks only the reset vector, so the agent checks what it can before it uploads.
- **Switch, in `wallview-agent`:**
  1. Stop the bridge (the Thread mode will stop `otbr-agent`).
  2. Probe the running firmware at 115200: the bootloader menu, then EZSP (ASH), Spinel and the router CLI.
  3. Write `/data/wallview/radio-flash` (`<firmware> <mode>`), then enter the bootloader: EZSP `launchStandaloneBootloader`, Spinel reset to bootloader, or `bootloader reboot`.
  4. XMODEM-CRC upload (up to 3.5 s for each reply, padded with 0xFF), then `2` (run). A block is sent again only after a NAK followed by 0.3 s of silence, at most four sends in all; before every block the agent also checks that nothing but ACK, NAK or `C` is waiting. Silence without a NAK is never answered with the block again, since a bootloader that left XMODEM without printing anything cannot be told apart from a lost reply: the agent cancels with CAN three times, repeated every 2.5 s for up to 15 s until the menu is back (a bootloader that lost bytes of the block takes the first CANs as the rest of it), and the next try starts a new upload from the menu (a lost reply costs one restarted upload). Any other answer (the menu, `Serial upload aborted`, CAN or unknown bytes) means the bootloader may have left XMODEM: the agent sends no more block bytes (a `2` in a block that lands in the menu would start a partial image), cancels with CAN unless the menu is already back, and the next try starts from the menu. The bootloader's own receive timeout is not measured yet; the code no longer depends on it for safety, only the 15 s wait for the menu does for a clean next try. Measuring it belongs to the procedure of the first flash from the agent.
  5. Probe the new firmware for up to 15 s. Only then write `/data/wallview/radio-mode` and remove the marker.
- **If an upload fails:** one more try from the menu, then the image of the firmware that ran before, also twice. The radio is never run after a failed upload, because a partial image would start; it stays in its bootloader instead and Radio status says so.
- **During a flash:** the agent holds the restarts of the health supervisor with `wallview-boot hold 600` (`wallview-boot reboot` without `--force` honours it too), renews the hold every 2 minutes while the flash goes on (for at most 15 minutes, also for an upload by hand), takes it again at the next renewal if someone else has removed it meanwhile (such as `wallview-boot install` started by hand), and releases it when the flash ends, unless someone else has changed it meanwhile. The Restart button and the MQTT restart are ignored, and Install and Previous version of WallView OS are refused while the radio is written; once a Restart has gone through, a flash is refused until the panel has restarted, so a restart cannot cut a flash that starts in the meantime. A flash is refused while a WallView OS install or switch runs (from its start to its end, including the wait for RAUC), while RAUC is busy, or while a slot write holds the restarts (a hold file read empty, as while it is being written, is read again 0.1 s later); after the update has called `reboot`, flashes stay refused for 120 s. Radio status ends with "Do not restart or power off the panel."; a smart plug or a power cut cannot be stopped, so automations that switch the panel's power must not run during a flash.
- **The marker:** it is removed only when a probe finds a working application. While it is there, the coordinator bridge stays closed (a host's `2` could start a partial image); only the recovery bridge below can open, and only while the OS lacks the marked firmware's image or the agent's own last flash failed. No mode that needs firmware counts as ready, and Apply installs the marked mode's firmware again (even after a failed flash set the mode to Off) unless a probe finds it already running. A UART error during a flash keeps it.
- **Interrupted flash:** if the agent starts with the marker present and finds the radio in its bootloader (it probes up to three more times, 10 s apart, while the radio is silent), it installs the marked image again. Without the marker the agent does not run the bootloader's application, since it cannot know whether the flash is complete; the user chooses a mode and presses Apply.
- **Recovery bridge:** when a probe finds the radio in its bootloader, no flash is queued or running, and the agent cannot install the firmware itself (no marker, as after an interrupted flash by hand, the marked firmware's image is missing from this OS, or the agent's own last flash failed and left the radio there), the bridge opens on port 6638 in every mode, without the mDNS advertisement and without hardware flow control (the bootloader uses none), so a flash by hand can be retried with `universal-silabs-flasher` from the bootloader. A radio that is silent gets no bridge. While a host uploads through either bridge (from the bootloader's `begin upload` to its next `BL > ` prompt, or until the host leaves), the agent holds the restarts and ignores the Restart button as during its own flash, and Radio status says not to power off; an idle host, such as a ZHA that keeps reconnecting, holds nothing. When that hold cannot be taken (a WallView OS install or switch, a slot write or a restart), the agent closes the connection before the host sees the bootloader's `C`. On the recovery bridge the agent drops every `2` (run) the host sends outside an upload, until an upload in the same connection has printed `Serial upload complete`, so no stray byte from the network starts a partial image; to run firmware that is already complete, upload it again. An upload counts as over from its `Serial upload aborted`, not only from the next prompt, so a block that the network delivers late, while the bootloader prints its abort text and menu, loses its `2` bytes too (bytes written before the abort cannot be told apart and stay a duty of the host). The coordinator bridge passes every byte, since EZSP frames hold `0x32`, until an upload has begun in the connection; from then on it drops `2` in the same way. When the host leaves the recovery bridge, or leaves either bridge after an upload, the agent probes the radio again; if the radio was in its bootloader or the host uploaded in that connection, and the radio now looks silent (an upload cut off mid-block keeps the bootloader in XMODEM until its own timeout), it sends CAN three times and probes up to three more times, 3 s apart. Radio status says "Checking the radio" meanwhile (up to about 45 s), and mode changes wait for it. A probe that finds any working application removes the marker, as at the agent's start; if it is the marked firmware, it also stores its mode, and in any case the mode applies by itself once the new firmware matches it.
  - The host must never send `2` to a partial image. `universal-silabs-flasher` 1.3.0 without `--bootloader-reset` does not run the application while it probes and sends `2` only after a complete upload; an already configured ZHA or Zigbee2MQTT sends only ASH resets until the radio answers, and those hold no menu key. Tools that probe other radio types (such as ZHA's radio detection while adding the integration) can send any byte; the agent drops their `2` on the recovery bridge, but they are still better not pointed at the panel while its radio waits in the bootloader.
- **A host that connects late:** a queued flash is dropped with the Zigbee-host message if a host is connected when the bridge sees it.
- **Updates:** the radio is never updated automatically. When the rootfs carries a newer image of the running type and the Radio mode uses that firmware, the Radio firmware update entity offers it; installing flashes the same way. An update has no older image to fall back to: after two failed uploads the radio waits in its bootloader and Apply radio mode installs the image again. The router has no update path until it is offered.
- **Per mode:**
  - Thread: `otbr-agent` in Buildroot, started only in Thread mode, with the REST API for the Home Assistant OTBR integration (planned).
  - Router: joins an open network through network steering (planned).
- **Tests:** `agent/src/radio/tests.rs` runs every switch against a simulated chip (bootloader, NCP, RCP, router) with refused blocks and lost XMODEM replies, a bootloader that leaves XMODEM at once or after its own timeout, rejected and cut uploads, silent launches and silent new firmware, the re-probe after an interrupted upload by hand, and checks when the bridge opens; `agent/e2e/radio.sh` drives select, Apply, the flash, the restart hold, an ignored Restart during the flash, the bridge and the recovery bridge (an idle host, an upload by hand cut off after one block, a complete one, the marker cleared by the probe afterwards) through the native API against a pseudo terminal.

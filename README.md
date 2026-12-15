# WallView

Open mainline Linux for the Sonoff NSPanel Pro wall panel, turning it into a fast Home Assistant kiosk.

WallView is not affiliated with ITEAD/Sonoff or the Open Home Foundation. "for NSPanel Pro" and "for Home Assistant" describe compatibility only.

> [!WARNING]
> **Panel still running the original firmware? Stop before writing to it.** The old steps overwrite `recovery` and the loader writes to `misc`. The code suggests the panel would reboot before login ([#251](https://github.com/bzumik1/wallview/issues/251)). This has not been tried on a stock 86. A full development image can also erase Android data. There is no verified full return to stock. See [read-only backup and what each path changes](docs/bring-up-guide.md).

## Status

Mainline Linux 6.18 runs on the NSPanel Pro 86 (Gen1). The development panel boots unattended with a loader in `recovery`, a golden rescue slot and a hardware watchdog. Its [A/B layout](docs/ota.md) replaced Android and supports updates through Home Assistant. There is no A/B installer for other panels. The first development unit is still stuck after an earlier [boot experiment](docs/incident-2026-11-11-recovery-boot.md).

| Hardware | Mainline driver | State |
|---|---|---|
| CPU, cpufreq (600–1296 MHz), thermal | `cpufreq-dt`, `rockchip_thermal` | works |
| eMMC, RK809 PMIC | `dw_mmc`, `rk808` | works |
| Display 480×480 (ST7701S, MIPI DSI) | own `panel-itead-nspanel-pro` | works |
| Backlight | `pwm-backlight` | works |
| GPU Mali-G31 | Panfrost | works (Mesa, renders the kiosk) |
| Touch CST226SE | `hynitron_cstxxx` + patch | works (multi-touch, correct orientation); controller firmware and experiments: [docs/touch-controller.md](docs/touch-controller.md) |
| Wi-Fi RTL8723DS | `rtw88_8723ds` | works |
| Bluetooth RTL8723DS | `hci_uart` H5 + `btrtl` | works (vendor firmware from the panel's own `vendor` partition) |
| Light/proximity sensor | `stk3310` | works |
| Speaker (RK809 codec), microphones (PX30 PDM) | `rk817` codec, `rockchip_pdm` | works (playback; both PDM microphones measured with test signals, no person's speech recorded yet) |
| Zigbee/Thread module EFR32MG21 | UART5 | Zigbee coordinator over the network (EZSP bridge in the agent, EmberZNet 9.1.1.2; used with the panel's radio for probing and flashing, no Zigbee network run through it yet); Thread RCP image tested; the border router (`otbr-agent`) runs in Radio mode Thread; Thread networks tested in the build VM only (on the panel it has only been started), so Thread is hidden in the select until the panel tests are done |
| Hardware watchdog | `dw_wdt` | works |

| Phase | State |
|---|---|
| 0 · Preparation | done |
| 1 · Bootloader and kernel | nearly done; vendor U-Boot kept, own bootloader under analysis |
| 2 · System and kiosk | in progress: Buildroot root file system with WPE WebKit and Mesa, built in CI and running on the panel; health supervisor; Chromium as an opt-in engine in development images |
| 3 · Home Assistant integration | in progress: `wallview-agent` speaks the ESPHome native API (mDNS, Noise, key provisioning, entities, media player, Bluetooth proxy, Improv Wi-Fi setup, not yet tested without Wi-Fi), optional MQTT; the WallView integration for Home Assistant (kiosk sign-in, diagnostics, repairs) |
| 4 · User experience | in progress: boot logo, start/offline screen, native on-panel screens partly implemented, Home Assistant dashboard |
| 5 · Camera and door intercom | started: echo cancellation design, offline results and a Rust port in the agent (off by default) ([docs/aec.md](docs/aec.md)) |
| 6 · OTA, security and long-term operation | mostly done: A/B updates with RAUC, signing and the update entity, running on the development panel since 2026-12-04; [production access](docs/ota.md#production-image-and-development-access) partly done; no stable release yet, development builds are published as GitHub pre-releases |
| 7 · Zigbee and Thread | in progress: Zigbee coordinator and radio images, see the table above |
| 8 · Voice assistant | in progress: Assist satellite in `wallview-agent` (wake word in Home Assistant, Listen button, timers), runs on the development panel with injected audio, no real speech tested yet; [docs/voice-assistant.md](docs/voice-assistant.md), [#28](https://github.com/bzumik1/wallview/issues/28) |
| 9 · Installer for everyone | not started |

## Safety

- **The panel runs on mains voltage.** Switch it off at the breaker before you take it off the wall, and never connect mains while it is open. Everything that needs USB or the BOOT button needs the panel opened.
- **Writing the eMMC can disable USB Loader mode.** A wrong write to `recovery` or `misc`, or a write to `uboot`, `trust`, `boot`, `kernel`, `resource` or the partition table, can leave the panel inaccessible. Take and verify your own [full backup](docs/bring-up-guide.md#step-1-full-backup) first. Even on a migrated A/B panel, read [Recovery — Safety first](docs/recovery.md#safety-first) before any manual write or any `wallview-boot` or `install-panel.sh` command that writes.
- The first unit lost this access after writes to `misc` and `recovery`. The [UART search outside the shield](docs/incident-2026-11-11-recovery-boot.md#update-2026-12-12-uart-attempt) found no usable console. A contributor confirmed the [console under the shield](docs/board-nspanel-pro-86.md#debug-console) on another 86. Recovery through it remains unproven. If a write has already failed, [stop and preserve the current state](docs/recovery.md#if-a-write-failed).
- **Flashing the touch controller can leave it without a way back**; follow the [flashing procedure](docs/touch-controller.md#flashing-procedure).
- **The Zigbee radio upgrade is one-way**: back up the Zigbee network, the manufacturing tokens and the radio's `probe` output first; after an interrupted upload retry at once and never reset or power-cycle the panel; and flash only the coordinator (NCP) or Thread RCP images proven on the panel: a generic Silicon Labs image locks the radio out, and the router image is not yet released for use ([Zigbee radio firmware](docs/zigbee-radio-firmware.md#way-back)). The radio images contain code under the Silicon Labs licence, not MIT ([radio firmware](radio-firmware/README.md)).
- WallView comes without any warranty ([licence](LICENSE)); you use it at your own risk.

## Documentation

- [Documentation index](docs/README.md): every document under `docs/`, grouped by topic
- [Architecture overview](docs/architecture.md): boot chain, A/B updates, processes on the panel, how a change reaches a panel
- [Project plan](docs/plan/plan.md) (English transcription of the [original Czech PDF](docs/plan/WallView-projektovy-plan.pdf))
- [Read-only backup, installation limits and boot history](docs/bring-up-guide.md)
- [Recovery](docs/recovery.md): from a symptom to the step that fixes it, and what to have before anything goes wrong
- [Test log](docs/test-log.md): what was tried on the hardware and what happened
- [Phase 0 findings](docs/phase0-findings.md): unit, firmware, partitions, vendor DTS, vendor U-Boot behaviour
- [Board notes and test points](docs/board-nspanel-pro-86.md): photos and measured voltages of both board sides
- [Incident 2026-11-11](docs/incident-2026-11-11-recovery-boot.md): first test image, loss of Loader mode and the unsuccessful UART search
- [WallView OS](docs/wallview-os.md): eMMC layout, boot flow, root file system, data partition, kiosk
- [Over-the-air updates](docs/ota.md): A/B slots without touching the loader, RAUC, signing, Home Assistant update entity (design and implementation)
- [Home Assistant integration](docs/home-assistant.md): the agent's ESPHome native API, entities, configuration, optional MQTT
- [Touch controller](docs/touch-controller.md): CST226SE wiring, the controller image on the development panel, safe flashing, experiment history; entry to the touch firmware documents
- [Display refresh rate](docs/display-refresh.md): limits of the display chain, whether 75 or 90 Hz is possible and how to try it
- [Voice assistant](docs/voice-assistant.md): audio hardware, Home Assistant Assist satellite design and plan
- [Media player](docs/media-player.md): the panel as a Home Assistant speaker
- [Speaker acoustics](docs/speaker-acoustics.md): speaker measurements with the panel's microphones, the tuning chain and its evidence, open items
- [Development environment](docs/dev-environment.md): macOS test station, Lima build VM, tools
- [Design](docs/design/README.md): WallView OS design kit, logo, colour tokens, typography
- [Upstream register](docs/upstream.md): every change we carry against an upstream project and upstream bugs without a patch

## Repository layout

What each directory holds is in the [architecture overview](docs/architecture.md#repository-layout).

Backups, firmware dumps and build outputs are intentionally excluded (`.gitignore`). The original ITEAD firmware must not be distributed (apart from the device tree in `reference/vendor/`, see [Licence](#licence)); everyone backs up their own unit. An image built with files from `local/` (a local `tools/build-recovery.sh` run with [private build inputs](docs/dev-environment.md#local-build-inputs), a local Buildroot build, or `tools/build-slot.sh` with `DEV_FILES=1`) contains your Wi-Fi network name and PSK hash (enough to join your network) and your SSH public key, and its boot image everything in `local/firmware/` (the vendor Bluetooth firmware from your backup, and any touch controller images kept there); never share such an image.

## Licence

The [MIT licence](LICENSE) covers WallView’s original work unless otherwise marked. The following paths include material with separate terms or attribution.

| Path | Licence |
|---|---|
| `kernel/patches/` | the licence of the kernel files they change or add (GPL-2.0-only for the added drivers) |
| `kernel/dts/` | GPL-2.0-or-later OR MIT, as stated in the file header (the usual licence of Linux device trees) |
| [`bootloader/u-boot/`](docs/architecture.md#u-boot-source-licences) | GPL-2.0-or-later for the device tree include and board files marked `GPL-2.0+`. The regular and trial patches span files with different terms. |
| [`tests/ui/cage-test-input.patch`](tests/ui/cage-test-input.patch) | Test-only changes to Cage’s `cage.c` and `meson.build` ([Cage v0.2.1, MIT](https://github.com/cage-kiosk/cage/blob/v0.2.1/LICENSE)) and a new `test_input.c` |
| `buildroot/patches/` | the licence of the upstream files they change (cage, WPE WebKit) |
| `reference/vendor/px30-evb-ddr3-v10-nspanel-pro-86-vendor.dts` | GPL-2.0-or-later OR MIT: decompiled from the vendor firmware, matching Rockchip's device tree sources that ITEAD publishes; compiled into the boot images for the vendor U-Boot ([reference/vendor/README.md](reference/vendor/README.md)) |
| `agent/src/voice/` | The [echo canceller](docs/aec.md) adapts SpeexDSP’s MDF algorithm. The [wake word frontend](docs/voice-assistant.md) ports TensorFlow Lite Micro’s audio microfrontend. Attribution notices for both adaptations are pending. |
| `agent/proto/` | MIT, from aioesphomeapi, unchanged |
| `buildroot/board/wallview/rootfs-overlay/usr/share/wallview/fonts/InterVariable.woff2`, `custom_components/wallview/frontend/inter.woff2` | SIL Open Font License 1.1 (the Inter font), licence text in `Inter-LICENSE.txt` next to each |
| `custom_components/wallview/frontend/*.js` | built from `frontend/`; the bundle includes Lit (BSD-3-Clause), whose notices it keeps |
| `buildroot/board/wallview/chromium/keys/` | Debian's public archive signing keys, third-party files as published by Debian, not MIT |
| `docs/img/board/uart-console-86.jpg` | [Contributor photo](docs/board-nspanel-pro-86.md#debug-console), used with permission. The project’s MIT licence does not cover this photo. |
| `radio-firmware/` | the manifests are MIT; the images built from them are not ([radio-firmware/README.md](radio-firmware/README.md#licences)) |

The MIT licence does not cover an assembled WallView OS image as a whole. Each third-party component retains its own licence. Examples include the Linux kernel (GPL-2.0-only), the Buildroot packages, the Rust crates built into `wallview-agent` and `wallview-ui` and, in the A/B slot images, a Debian root with Chromium.

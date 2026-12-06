# Radio firmware

Build manifests for the EFR32MG21 radio of the NSPanel Pro 86: Zigbee NCP, Zigbee router and OpenThread RCP. How the images are used and flashed is in [docs/zigbee-radio-firmware.md](../docs/zigbee-radio-firmware.md) and [docs/radio-modes.md](../docs/radio-modes.md).

`.github/workflows/radio-firmware.yml` builds them with [NabuCasa/silabs-firmware-builder](https://github.com/NabuCasa/silabs-firmware-builder) at a pinned commit, against the Silicon Labs Simplicity SDK named in each manifest. The `.gbl` images are kept as workflow artefacts for 30 days; they are not part of the WallView OS image or of any release.

## Licences

| Part | Licence |
|---|---|
| `manifests/*.yaml` | MIT, like the rest of the repository |
| silabs-firmware-builder and its SDK extensions (`xncp`, `xncp_common`, vendor `nabucasa`) | Apache-2.0, the licence of that repository |
| Simplicity SDK (EmberZNet, OpenThread port, RAIL, platform code) | Silicon Labs [Master Software License Agreement](https://www.silabs.com/about-us/legal/master-software-license-agreement) (MSLA) by default; some files carry their own licence, for example Zlib for the RAIL library or the original licence of third-party code (`License.txt` of the SDK) |

A built `.gbl` therefore contains code under the MSLA and is not MIT. The MSLA (version 20210909 was checked) allows the compiled programs to be used only with Silicon Labs devices (§5.1.4) and to be distributed to end users only in object code, for use with an application that contains such a device, "not on a standalone basis" (§4.1.6, §4.2.5); it requires that recipients may not redistribute, modify or reverse engineer them further (§5.4). Whether and how WallView publishes built radio images is decided by the maintainer and tracked in #198; until then the images exist only as short-lived CI artefacts for the panel's own radio.

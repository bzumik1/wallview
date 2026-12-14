# Radio firmware

Build manifests for the EFR32MG21 radio of the NSPanel Pro 86: Zigbee NCP, Zigbee router, a report image of the router's guard and OpenThread RCP. How the images are used and flashed is in [docs/zigbee-radio-firmware.md](../docs/zigbee-radio-firmware.md) and [docs/radio-modes.md](../docs/radio-modes.md).

`.github/workflows/radio-firmware.yml` builds them with [NabuCasa/silabs-firmware-builder](https://github.com/NabuCasa/silabs-firmware-builder) at a pinned commit, against the Silicon Labs Simplicity SDK named in each manifest, on every push that changes `radio-firmware/` or the workflow (on any branch) and on manual runs. The workflow copies `manifests/*.yaml` into the builder's `manifests/wallview/` and `extension/` into the builder's `src/zigbee_router/extension/`, where the builder looks for the SDK extensions of that base project. A run on main puts the `.gbl` images into a draft release of its own, which only accounts with push access can see; other runs keep nothing. The images proven on the panel go into the WallView OS image from a pinned draft release, and only there ([docs/radio-modes.md](../docs/radio-modes.md#images-in-wallview-os)).

## Licences

| Part | Licence |
|---|---|
| `manifests/*.yaml`, `extension/` (the router guard) | MIT, like the rest of the repository |
| Nabu Casa's own code in silabs-firmware-builder (SDK extensions, SDK patches, build tooling) | Apache-2.0, the licence of that repository; files changed by its SDK patches keep their own licence |
| Base projects under `src/` of the builder, taken from Silicon Labs examples | as marked in each file: the Silicon Labs [Master Software License Agreement](https://www.silabs.com/about-us/legal/master-software-license-agreement) (MSLA) for `zigbee_ncp/app.c` and `zigbee_router/app.c`, Zlib for `main.c` and `openthread_rcp/app.c` and `app.h`, BSD-3-Clause for `openthread_rcp/reset_util.h` |
| Simplicity SDK | per file, as the file headers and the SDK's component metadata say (`License.txt` makes the MSLA the default): the EmberZNet stack libraries and the OpenThread library `libsl_openthread_cm33_gcc.a` are under the MSLA; most platform drivers and services under Zlib; OpenThread sources and their EFR32 port under BSD-3-Clause; other third-party code under its own licence, for example Mbed TLS (Apache-2.0 or GPL-2.0-or-later). For the RAIL library, `License.txt` says Zlib and the component metadata says MSLA. Checked against Simplicity SDK v2025.6.3 on GitHub; the pinned 2026.6.1 comes from Silicon Labs' package server and was not inspected, so file and library names may differ |

The router manifests remove Nabu Casa's `router_eui64_unique` component (`remove_components`), so the router keeps the factory EUI64: WallView never uses a custom EUI64. A panel that was the coordinator of a network that was later migrated to another adapter, with the panel's IEEE written into that adapter, cannot join that network as a router.

According to the SDK's component metadata, all images therefore contain object code under the MSLA and are not MIT: the Zigbee images through the EmberZNet stack, the RCP image through the OpenThread platform library. They also contain code under licences that require their notice or licence text to go with a binary, such as BSD-3-Clause (OpenThread in the RCP image) and Apache-2.0 (Mbed TLS, Nabu Casa's extensions).

The MSLA version read is 20210909, as published in [zephyrproject-rtos/hal_silabs](https://github.com/zephyrproject-rtos/hal_silabs) (`LICENSES/LicenseRef-Silabs-MSLA.txt`); the SDK package may carry a newer version. It allows the licensed materials to be used only with Silicon Labs devices (§5.1.4), and compiled programs to be distributed to end users only in object code as part of an application that works with such a device, "not on a standalone basis" (§4.1.6, §4.2.5). A distributor must bind the recipients not to redistribute, modify or reverse engineer them (§5.4).

The maintainer decided (#198) that WallView distributes the images only as part of WallView OS, never on their own: no published release and no workflow artefacts.

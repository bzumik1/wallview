# Architecture overview

What runs on a WallView panel and how it gets there, in one page. Each section links to the documents with the details. Where this page and a detailed document disagree, the code is right; the [documentation index](README.md) lists all documents.

## The pieces

- **WallView OS**: mainline Linux 6.18 with our patches (`kernel/`) and a Buildroot root file system (`buildroot/`), on the panel's eMMC: it uses Android's `recovery`, `cache`, `backup`, `misc` and `userdata`, and on the A/B layout `metadata` for the state record and `stback` and `system` for the two slots. The vendor U-Boot and Android's `boot`, `kernel` and `resource` stay. See [WallView OS](wallview-os.md).
- **`wallview-agent`** (Rust, `agent/`): the panel's Home Assistant device over the ESPHome native API: entities, the OS update entity, the voice satellite, the media player, the Bluetooth proxy, Improv Wi-Fi setup and the Zigbee bridge. See [Home Assistant integration](home-assistant.md).
- **WallView integration** (`custom_components/wallview/`, with its frontend built from `frontend/`): a Home Assistant integration that signs the kiosk in, serves the WallView dashboard, collects incidents and diagnostics, and turns incidents and update results into repair issues. The panel itself is a device of Home Assistant's ESPHome integration.
- **Kiosk browser**: WPE WebKit shows the Home Assistant dashboard; Chromium is an opt-in engine on development images ([Chromium](chromium.md)).

## Boot chain and A/B updates

The vendor U-Boot cannot boot a mainline device tree, so WallView boots in two stages. With the BCB `boot-recovery` in `misc`, the vendor U-Boot starts the **loader** in `recovery` with the vendor DTB on every power-up; the loader picks a boot image and starts it with `kexec` and the mainline DTB. Two slots, each a boot image and a root file system, A in `stback` and B in `system`, are updated by RAUC. The loader is never written by an update; the active slot's boot image is copied into `cache` 0–64 MiB, which the loader tries first at tries 1–2. Details: [OTA: boot chain](ota.md#boot-chain) and [bring-up guide: two-stage boot](bring-up-guide.md#two-stage-boot); [autoboot](bring-up-guide.md#autoboot-slots-and-fallbacks) describes the legacy layout before the A/B migration.

```mermaid
flowchart TD
    uboot["Vendor U-Boot<br/>vendor DTB"]
    loader["Loader in recovery<br/>kernel + initramfs, vendor DTB<br/>never written by updates"]
    copy["Boot copy in cache 0–64 MiB<br/>boot image of the active slot<br/>command line starts with rauc.slot=A or B"]
    golden["Golden in backup<br/>rescue system and boot copy repair"]
    android["Android fallback, BCB cleared<br/>no working Android once system holds slot B"]
    initramfs["Slot kernel + initramfs, mainline DTB<br/>wallview-guard feeds the watchdog<br/>reads the state record in metadata"]
    rootfs["Slot root file system, EROFS at 64 MiB<br/>A = stback, B = system"]
    health["wallview-health<br/>trial checks"]
    good["Slot good<br/>tries reset to 0"]
    agent["wallview-agent<br/>update entity"]
    rauc["RAUC<br/>pre-install checks, writes the inactive slot"]
    ab["wallview-ab set-primary<br/>wallview-state writes the record and the boot copy"]

    uboot -->|"BCB boot-recovery in misc"| loader
    loader -->|"tries 1–2: boot copy first<br/>tries 3 and more: golden first"| copy
    loader --> golden
    loader -->|"nothing loadable"| android
    copy -->|"kexec, DTB from the slot's ramdisk"| initramfs
    initramfs -->|"switch_root"| rootfs
    rootfs --> health
    health -->|"trial passed: mark-good, SIGUSR1 to the guard"| good
    initramfs -->|"trial not good after 600 s:<br/>guard reboots, counter climbs"| uboot
    golden -->|"copies a good slot, tries 0, reboot"| copy
    agent -->|"InstallBundle over D-Bus"| rauc
    rauc --> ab
    ab -->|"new slot on trial; the agent reboots"| copy
```

- **Boot counter.** The loader increments `WALLVIEW-TRIES` in `misc` sector 2046 on every start. With 1–2 it tries the boot copy, then golden; with 3 or more golden first. No slot resets the counter before 60 s of uptime, which is why two starts cut off within 60 s make the third start golden ([breaker procedure](ota.md#breaker-procedure)).
- **State record.** `metadata` holds the A/B state: per slot `empty`, `installing`, `trial`, `good` or `bad`, boot image references, the primary slot and repair flags, in two CRC-protected copies. In A/B images every automatic write of the record and of the counter goes through the static C tool `wallview-state` (`initramfs/state/wallview-state.c`); only the frozen loader increments the counter with its own `dd` ([state record](ota.md#state-record-and-wallview-state), [counter writers](ota.md#counter-writers)).
- **Guard.** `wallview-guard` is `wallview-state` under another name. `init` starts it right after mounting devtmpfs on every A/B boot; it feeds `/dev/watchdog` and keeps running after `switch_root`. On a slot on trial it reboots at 600 s of uptime unless the slot has been marked good ([guard](ota.md#guard)). The kernel starts the `dw_wdt` watchdog at probe (patch `0009`, `dw_wdt.start_at_boot=1` on the slot command line), so a hang after the probe resets by itself.
- **Trial and mark-good.** After an update the new slot boots on trial. `wallview-health` marks it good once Wi-Fi, the kiosk, the browser heartbeat, the display and the agent have been fine for 60 s, then signals the guard. A good slot resets the counter with `wallview-state userspace-up` ([mark-good](ota.md#mark-good)).
- **Golden.** `backup` holds a boot image that the loader starts with `wallview.slot=golden`. It brings up Wi-Fi and SSH first, then runs `wallview-state golden-repair`: it marks a failed trial slot bad and copies the previous good slot into the boot copy, or stays in the rescue system with a message on the screen ([golden](ota.md#golden)). In the A/B design no update or automatic path writes golden; it is written by hand with `wallview-state write-golden` from a good slot. Golden can also retry the same good slot once before it copies the other one. Tested in the build VM (`tools/test-ota-e2e.sh`); on the development panel only golden's `retry` decision has run (a kexec test in M6). As of 2026-12-07 the loader has not started the current golden, so its copy path first runs on a panel at the first real failed trial ([M6](migration/m6-new-golden.md)).
- **Legacy path.** An image without `rauc.slot=` on its command line takes the older path of `initramfs/init`: BusyBox `watchdog`, the root file system from `cache` at 64 MiB, and the counter reset by `wallview-boot confirm` from the health supervisor (and by `init` after 60 s in the rescue system) ([WallView OS: boot flow](wallview-os.md#boot-flow)). Golden takes this path too, but always stays in the rescue system.

## Processes on a running panel

BusyBox `init` runs the scripts in `buildroot/board/wallview/rootfs-overlay/etc/init.d/` and Buildroot's own scripts in order. The guard and the boot splash were started by the initramfs and keep running after `switch_root`.

```mermaid
flowchart LR
    subgraph initramfs["Started by the initramfs"]
        guard["wallview-guard<br/>root"]
    end
    subgraph scripts["Init scripts"]
        log["S00, S07 wallview-log<br/>S01 syslogd, S02 klogd"]
        base["Buildroot's own scripts<br/>udev, sysctl, D-Bus system bus"]
        health["S02 wallview-health<br/>run + deadman"]
        data["S05 /data, S06 pstore<br/>S08 userdata"]
        net["S40 wallview-network<br/>wpa_supplicant, udhcpc"]
        bt["S40 bluetoothd"]
        ssh["S50 dropbear<br/>TCP 22"]
        agent["S60 wallview-agent<br/>TCP 6053, mDNS UDP 5353<br/>TCP 6638 for Zigbee coordinator<br/>or radio recovery"]
        misc["S01 wallview-thermal, S20 wallview-devices<br/>S30 wallview-time, ntpd<br/>S35 wallview-touch, S70 seatd"]
        kiosk["S99 wallview-kiosk"]
    end
    subgraph webkit["Default engine"]
        browser["wallview-browser, WPE WebKit<br/>or cog, root"]
    end
    subgraph chromium["Chromium, development images, opt-in"]
        supervisor["wallview-kiosk supervisor<br/>root"]
        cage["cage<br/>user compositor"]
        chrome["chromium in its own namespace<br/>user kiosk, sandbox on,<br/>browser-allowed managed by agent"]
        ui["wallview-ui<br/>user wallview-ui, unless /data/wallview/ui is off"]
    end
    rauc["RAUC service<br/>D-Bus activated, root"]
    ha(["Home Assistant"])

    kiosk --> browser
    kiosk --> supervisor
    supervisor --> cage
    supervisor --> chrome
    supervisor --> ui
    agent <-->|"ESPHome native API, Noise"| ha
    browser -->|"dashboard over HTTP(S)"| ha
    chrome -->|"dashboard over HTTP(S)"| ha
    agent -->|"D-Bus"| rauc
    agent -->|"D-Bus"| bt
    browser <-->|"/run/wallview/agent/agent.sock<br/>wallview-browser only"| agent
    supervisor <-->|"/run/wallview/agent/agent.sock"| agent
    ui <-->|"/run/wallview/ui.sock"| agent
    health -.->|"mark-good, SIGUSR1"| guard
```

- **Who runs as what.** Every WallView process the init scripts start runs as root (Buildroot's `dbus-daemon` drops to its own `dbus` user): the agent, the health supervisor, the WebKit browser or `cog`, `seatd`, the network, SSH, Bluetooth and time daemons. RAUC is activated as root. Only the Chromium path drops privileges: `wallview-kiosk` (root) starts `cage` as `compositor`, Chromium as `kiosk` inside its own namespace, and `wallview-ui` as `wallview-ui` (`buildroot/board/wallview/users.table`, `agent/src/bin/wallview-kiosk/`).
- **Kiosk.** `S99wallview-kiosk` starts the WPE WebKit browser `wallview-browser` (or `cog`, when `/data/wallview/browser` says `cog` or `wallview-browser` is not built). On a development image with `chromium` selected, the `wallview-kiosk` supervisor starts cage and, unless disabled, `wallview-ui`. Chromium waits for a valid `/data/wallview/browser-allowed` file matching the current Wi-Fi configuration. Once storage is ready, the agent checks the file and automatically writes it if missing or invalid. It repeats the check every minute. The development command `wallview-kiosk allow-browser` can also write it. If Chromium is unavailable, it falls back to WebKit for that boot. `wallview-browser` (with Chromium, the `wallview-kiosk` supervisor) writes a heartbeat that the health supervisor checks; `cog` writes none ([WallView OS: kiosk](wallview-os.md#kiosk), [Chromium](chromium.md)).
- **Agent.** One binary with threads for the ESPHome API server, mDNS announcements, the update entity, voice (`arecord` and audio over the API connection), the media player (`aplay`), Bluetooth (BlueZ over D-Bus and the kernel management socket), Improv over Bluetooth LE while Wi-Fi is not configured or has no address 120 s after the agent starts (not yet tested on the panel without Wi-Fi), the Zigbee bridge between TCP and the radio on `/dev/ttyS5`, and `otbr-agent` as its child in Radio mode Thread. It is restarted by its init script's loop when it exits ([Home Assistant integration](home-assistant.md), [radio modes](radio-modes.md), [voice assistant](voice-assistant.md), [media player](media-player.md)).
- **Health supervisor.** `wallview-health` watches Wi-Fi, the browser, the display and the agent and kiosk loops, restarts them with backoff and reboots through `wallview-boot reboot`; it starts only on a `primary` boot ([unattended recovery](wallview-os.md#unattended-recovery)).
- **Network listeners.** The agent uses TCP 6053 for the ESPHome API (unencrypted connections only while no key is provisioned) and UDP 5353 for mDNS. `dropbear` uses TCP 22 for SSH. The agent listens on TCP 6638 for the Zigbee coordinator bridge. It can also open that port for [radio recovery](radio-modes.md#switching-from-home-assistant-3) in any mode when the radio is in its bootloader and the agent cannot flash it automatically. The recovery bridge does not advertise a coordinator over mDNS. While `otbr-agent` runs in Radio mode Thread: IPv6 is enabled, so `dropbear` also answers on the IPv6 addresses of `wlan0`; TCP 8081 (REST API behind the agent's proxy, which forwards only the addresses of the Home Assistant sessions on the encrypted API, and the last one, to `otbr-agent` on a private Unix socket in `/run/wallview/otbr-rest`; `Access-Control-Allow-Origin: http://localhost`); UDP 5353 on IPv4 and IPv6 (OpenThread's mDNS, beside the agent's); the border agent's DTLS port and the TREL port (both UDP, ephemeral, advertised in `_meshcop._udp` and `_trel._udp`); SRP (UDP 53535 to 53554) and DNS (UDP 53) for the Thread network; and the panel forwards IPv6 between `wlan0` and `wpan0` without a filter ([Thread border router](radio-modes.md#thread-border-router)). Outgoing: the dashboard, the agent's sign-in requests to Home Assistant (pairing, token refresh and revoke over HTTP(S)), media the media player is asked to play, the update channel files and bundles, NTP, and optional MQTT. The rescue system in the initramfs (golden, a boot with `wallview.rescue=1`, or a legacy boot without a root file system) runs `dropbear` on Wi-Fi, and `telnetd` and a serial console on the USB gadget.

## How a change reaches a panel

1. A push to `main` that touches the OS (`buildroot/`, of its Chromium directory only `pin`; `agent/`, `ui/`, `initramfs/`, `kernel/`, `reference/vendor/`, `VERSION`, `MIN_VERSION` or the build scripts) runs `.github/workflows/bundle.yml`, which builds the root file system (`rootfs.yml`) and boot image (`boot-image.yml`), adds the Chromium tree, assembles a RAUC bundle and signs it with the development key.
2. The `publish` job uploads the bundle to the rolling `dev` release and the channel file `dev.json` to the rolling `channels` release. Only development images trust the development key.
3. A release is a tag `vX`: CI builds the release variant; after a test on the development panel the maintainer re-signs it on a local machine with `tools/sign-release.sh`, which publishes it. The release key is never on GitHub. No release has been published yet: the committed release root is a temporary stand-in that `sign-release.sh` refuses to publish with, so today only the development channel exists ([signing and keys](ota.md#signing-and-keys), [bundles, signing and channels](ota.md#bundles-signing-and-channels-step-6)).
4. On the panel, the agent's update entity "WallView OS" reads the channel file at start and every 6 h while automatic checks are on (the default), and on request. An install from Home Assistant downloads the bundle into RAM and hands it to RAUC over D-Bus; the new slot then runs its trial ([agent and Home Assistant](ota.md#agent-and-home-assistant)).

During development, images are also tried in RAM with `tools/kexec-panel.sh`, and installed over SSH with `rauc install`; on the legacy layout also through golden with `tools/install-panel.sh` ([bring-up guide](bring-up-guide.md#autoboot-slots-and-fallbacks), [building a full slot](wallview-os.md#building-and-installing-a-full-slot)).

## Repository layout

| Path | Content |
|---|---|
| `kernel/` | device tree (`dts/`), configuration fragments (`config/`), patches against Linux 6.18 (`patches/`), boot logo |
| `bootloader/u-boot/` | NSPanel Pro 86 defconfig, configuration fragments, device tree include, board and SoC patches and optional kexec trial patches ([licences](#u-boot-source-licences)) |
| `initramfs/` | `init` (loader, A/B boot, rescue system), `ab.sh`, `wallview-boot`, the state tool and guard (`state/`), the boot splash (`splash/`) |
| `buildroot/` | `BR2_EXTERNAL` tree: defconfigs, init scripts and overlay, `post-build.sh`, RAUC configuration and keyrings, package patches (`patches/`, cage and WebKit), the WebKit browser and touch helpers |
| `agent/` | `wallview-agent`, the Chromium supervisor `wallview-kiosk` and the echo canceller test tool `aec-replay` (Rust) |
| `ui/` | `wallview-ui`, the native on-panel screens (Rust, [on-panel UI](panel-ui.md)) |
| `custom_components/wallview/` | the Home Assistant integration |
| `frontend/` | sources of the integration's dashboard and cards ([dashboard](ha-dashboard.md)) |
| `blueprints/` | Home Assistant blueprints |
| `radio-firmware/` | build manifests of the EFR32MG21 radio images |
| `tools/` | image, bundle and release scripts, panel access scripts, VM and CI tests, touch firmware tools (`touchfw/`), measurement tools |
| `tests/` | integration and shell service tests, UI tests including the [Cage input patch](../tests/ui/cage-test-input.patch) applied only to the [test compositor](../.github/workflows/cage.yml) |
| `reference/vendor/` | the decompiled vendor device tree |
| `.github/workflows/` | CI: builds (boot image, root file system, bundle, Chromium tree, radio firmware) and tests |

### U-Boot source licences

The [bootloader script](../tools/build-bootloader.sh) pins [U-Boot v2026.10](https://github.com/u-boot/u-boot/blob/v2026.10/Licenses/README). Its licence guide specifies GPL version 2 and allows later versions for much of the tree. Check each file touched by the [regular patches](../bootloader/u-boot/patches/) and [trial patches](../bootloader/u-boot/trial-patches/) against that revision.

- The [device tree include](../bootloader/u-boot/dts/px30-itead-nspanel-pro-u-boot.dtsi), the marked board sources, headers and Makefile in patches 0001, 0003, 0004, 0013 and 0014, and [trial patch 0101’s `wv_progress.h`](../bootloader/u-boot/trial-patches/0101-kexec-trial-progress-codes.patch) carry `GPL-2.0+` (GPL-2.0-or-later).
- The same trial patch changes [`px30.c`](https://github.com/u-boot/u-boot/blob/v2026.10/arch/arm/mach-rockchip/px30/px30.c), marked `GPL-2.0` (GPL-2.0-only), as are the Rockchip RAM drivers `sdram_px30.c` and `sdram_pctl_px30.c`. Trial patch 0102 also changes [`cmd/read.c`](https://github.com/u-boot/u-boot/blob/v2026.10/cmd/read.c), whose Chromium OS notice offers BSD-style terms or GPL version 2.
- Some files have no individual SPDX identifier, including the board environment and the two DRAM parameter includes added by patch 0012. Their individual terms still need confirmation. See the [repository licence map](../README.md#licence) for the distinction between source files and assembled images.

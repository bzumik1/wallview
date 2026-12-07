# WallView OS

How the system is put together on the development panel (stock bootloader, the A/B slots of the [OTA design](ota.md); Android is gone).

## eMMC layout

The A/B layout of the [OTA design](ota.md#boot-chain). The development panel has used it since its migration ended on 2026-12-04; Android can no longer be started on it.

| Partition | Size | WallView use |
|---|---|---|
| `recovery` | 64 MB | loader (boot image: kernel + initramfs + vendor DTB); never written by an update |
| `cache` | 384 MB | 0–64 MiB boot copy: the active slot's boot image with `rauc.slot=` prepended to its command line, which the loader starts; 64–320 MiB the legacy root file system, unused; 320–384 MiB data (`/data`, ext4) |
| `stback` | 1024 MB | slot A: boot image at 0, root file system (EROFS, read-only) at 64 MiB |
| `system` | 1536 MB | slot B in the first 1024 MB, same layout |
| `backup` | 112 MB | `golden` slot: boot image only, rescue system and repair of the boot copy |
| `metadata` | 16 MB | A/B state record, written only by `wallview-state` |
| `misc` | 4 MB | BCB (`boot-recovery`), boot counter, logs |
| `userdata` | 3558 MB | browser file system ([below](#browser-file-system-userdata)) |
| `vendor` | 384 MB | kept, never written: holds the panel's own Bluetooth firmware, which CI images are to read (not built yet) |

The other partitions (Android `boot`, `kernel`, `resource`, `uboot`, `trust`, ITEAD `oem`, …) are untouched; U-Boot uses `boot`, `kernel` and `resource` when the BCB is cleared. Sizes and offsets are in the [partition table](phase0-findings.md#partition-table-gpt).

In the legacy layout, before the migration, the `primary` slot was in `cache` (0–64 MiB boot image, 64–320 MiB root file system) and `stback`, `system` and `metadata` were not used by WallView OS. The boot flow below describes that layout; on the A/B layout the loader starts the boot copy in `cache` and the slot's `init` mounts the root file system of its own slot ([`init` on a slot](ota.md#init-on-a-slot-step-4c)).

## Boot flow

1. The vendor U-Boot reads BCB `boot-recovery` and boots `recovery` with the vendor DTB.
2. Loader stage (`initramfs/init`, vendor DTB detected): increments the boot counter, picks `primary` or `golden`, extracts kernel, ramdisk and our DTB from the slot and `kexec`s into it with `wallview.slot=<slot>`.
3. WallView stage of the initramfs (our DTB): starts the watchdog daemon. In the `primary` slot it looks for an EROFS super block at 64 MiB of `cache`; if found it mounts it read-only, starts the boot animation (below), moves `/dev`, `/proc`, `/sys` and `switch_root`s into the Buildroot system. Otherwise (and always in `golden`, or with `wallview.rescue=1`) it stays in the **rescue system**: Wi-Fi, SSH, logs.
4. Buildroot system (busybox init, eudev): `S00wallview-log` writes the boot identity line to the kernel log and `S01syslogd`/`S02klogd` start the system log (see [Logs](#logs)), `S01wallview-thermal` tunes the thermal governor and limits the CPU to 816 MHz when the temperature cannot be read (see [Thermal protection](#thermal-protection)), `S02wallview-health` starts the health supervisor (see [Unattended recovery](#unattended-recovery)), `S05wallview-data` mounts `/data`, `S06wallview-pstore` saves the crash records (see [Crash records](#crash-records)), `S07wallview-log` starts the log daemon, `S08wallview-userdata` checks the browser file system on `userdata` in the background (see [Browser file system](#browser-file-system-userdata)), `S20wallview-devices` sets audio and the light sensor, `S30wallview-time` starts NTP (BusyBox `ntpd`, enabled with `board/wallview/busybox.fragment` because Buildroot's BusyBox configuration leaves it out; `-S /usr/sbin/wallview-time-event` writes `/run/wallview/time-synced` on the first synchronisation, a `step` or a `stratum` below 16, so the on-panel UI shows a clock only with a known time), `S35wallview-touch` starts the touch daemon, `S40wallview-network` starts Wi-Fi (`/data/wallview/wpa_supplicant.conf`, else a built-in `/etc/wpa_supplicant.conf`, which exists only in local builds with `local/wifi` or with `DEV_FILES=1`; Buildroot's example file that joins any open network is removed; each start is logged to `/data/wallview/network.log`), `S40bluetoothd` BlueZ (`/etc/bluetooth/main.conf`: experimental interfaces for the advertisement monitor, 30 ms scan window every 320 ms), `S50dropbear` SSH, `S60wallview-agent` the Home Assistant agent, `S70seatd` the seat daemon for cage, `S99wallview-kiosk` the kiosk browser (see [Kiosk](#kiosk)). Buildroot's other scripts (for example udev, sysctl and the D-Bus system bus) run between them.

`wpa_supplicant` is built with the Unix socket control interface (`BR2_PACKAGE_WPA_SUPPLICANT_CLI`, which also installs `wpa_cli`). Without it, it rejects every configuration with a `ctrl_interface` line (the files from `local/`, `DEV_FILES=1` and Improv all have one) and Wi-Fi never connects; that stopped the first boot on the panel.

## Boot animation

`wallview-splash` (`initramfs/splash/wallview-splash.c`, built statically by `tools/build-recovery.sh` into the initramfs) shows the breathing logo from the moment the root file system is mounted until the kiosk browser draws its first frame. Like the watchdog it keeps running after `switch_root` (its file is deleted with the initramfs, the running program is not). Its old root loses `/dev` when init moves the devtmpfs mount, so init starts it with its working directory inside `/dev`, which moves with the mount, and it opens `dri/cardN` and `tty0` relative to it (absolute `/dev/...` only as a fallback for a manual start).

It draws only with kernel interfaces: the first DRM card with a connected connector, two dumb buffers, `SETCRTC` once and then a page flip every vblank (60 fps; `--fps 30` flips every second one). Right after a flip completes it composes the next frame into the back buffer and flips it at once (at 30 fps it first waits one vblank with `DRM_IOCTL_WAIT_VBLANK` relative 1 and an event), so composing never competes with the vblank deadline and the 60 Hz panel gets a new frame every 16.7 ms. The content of a frame is a function of the boot clock rounded to 1/60 s, so a late frame is skipped, never slowed down. A flip refused with `EBUSY` is retried at the next vblank; when no event arrives for a second the chain is restarted. Before the first frame it renders the logo from `initramfs/splash/logo.h` (band outlines and gradients written by `tools/logo/make-logo.py`, the same source as the SVGs), the second palette, the glow (three box blurs approximating the SVG blur) and the halo into a 380 × 260 area once; blending them is then rewritten per pixel as a polynomial in the two animated factors (breathing b, colour t: `base + b·linear + b²·square`, then the colour layer over it with `t`), so a frame needs a few integer multiplications per pixel and no division, and only the pixels that change are written (both buffers get the whole area once). The frames differ from the straightforward blend by at most 4 of 255 per channel. Measured on the panel: about 37 % of one A35 core at 30 fps before this rewrite, 19 % at 30 fps and 37 % at 60 fps after it, with no missed vblank (on x86 1.04 → 0.49 ms per frame). After its first mode set succeeds it switches `/dev/tty0` to `KD_GRAPHICS`, so the text console no longer draws on the display (serial console, SSH and the boot log are unchanged); this stays until the next reboot.

Handover: on the WebKit path `S99wallview-kiosk` sends `SIGUSR1` before it starts the browser for the first time. On the Chromium path of development images ([Chromium](chromium.md)), from the code and not tried on the panel: the `wallview-kiosk` supervisor sends it before every cage start until the splash has released master, and waits up to 10 s for that release by taking DRM master on its own descriptor and dropping it at once; cage starts either way (`drop_splash` in `agent/src/bin/wallview-kiosk/cage.rs`, `start_cage` in `supervisor.rs`). When the supervisor falls back to WebKit for the boot, `S99`'s WebKit branch sends it if the animator still runs. Without the signal the animator hands over by itself 120 s after it started (an older root file system, or an init script that hangs). It then stops after the frame on screen, drops DRM master (`DRM_IOCTL_DROP_MASTER`) so the browser becomes master when it opens the card (on the Chromium path, cage; inferred from the code), keeps its framebuffer on screen and exits as soon as the CRTC shows another framebuffer (polled every 100 ms, with no time limit, because exiting earlier would take its frame off the screen and show the stale console). Any DRM error after the first frame goes the same way. The logo stands still from the signal until the browser's first frame (on the Chromium path, cage's first frame; inferred from the code). `SIGTERM` stops it at once.

Turning it off: on a running panel `kill $(pidof wallview-splash)` over SSH (the kiosk then starts as before). `wallview.splash=0` on the kernel command line turns it off for good, which needs a rebuilt boot image because the command line is in the image header. The golden slot keeps the previous image until a new one is promoted. To try a build without installing it: copy the static binary to `/tmp`, stop the kiosk loop and start it with `cd /dev && /tmp/wallview-splash`. `wallview-splash --dump <dir> <count>` writes frames as PPM files without a display, to check the drawing on a development machine.

## Kiosk

The kiosk browser, `wallview-browser` or Cog (see "Kiosk browser" below; Chromium on development images is in [Chromium](chromium.md)), runs on DRM/KMS without a compositor and is restarted if it exits. It first opens `/usr/share/wallview/launcher.html` (start and offline screen in the design kit style: the breathing vector logo described in the [design notes](design/README.md#boot-screen), clock and date once the time is synchronized, connection status). The page tries the dashboard URL every 5 seconds and switches to it as soon as it answers. Font: Inter (OFL, `usr/share/wallview/fonts/`). Time zone Europe/Prague, locales `en_US` and `cs_CZ`. HTTPS needs `BR2_PACKAGE_LIBSOUP3_SSL` (glib-networking with GnuTLS as the GIO TLS backend, CA certificates from `ca-certificates`); without it every HTTPS dashboard stays at "Connecting to Home Assistant…". WebKit takes the type of `file://` pages from the shared MIME database (`shared-mime-info`, only `mime.cache` on the target); without it the launcher is shown as plain text.

Storage and scale: `/data` has only 64 MiB. WebKit's HTTP cache and Mesa's shader cache filled it within an hour of using a Home Assistant dashboard (51 MB); the WebKit network process then failed at start ("WebKit encountered an internal error", no `WPENetworkProcess`) and the kiosk stayed on the start page. The HTTP cache is therefore in RAM (`XDG_CACHE_HOME=/tmp/wallview-cache`), the shader cache stays on `/data` (`/data/xdg/mesa-shader-cache`, at most 16 MB) so shaders survive reboots, and the old `/data/xdg/cache` is removed at kiosk start. Cookies and local storage (the Home Assistant tokens) stay in `/data/xdg/data`. Cog runs with `--device-scale=1.5`: the 4" panel has about 170 DPI, so the page is laid out for 320×320 CSS pixels and rendered at the full 480×480; `/data/wallview/cog-args` can override it.

Performance (Home Assistant frontend on the PX30, measured 2026-11-26/27 with the WebKit remote inspector):

- CPU: 600–1296 MHz with the `schedutil` governor. 1416 MHz at 1.35 V (the vendor table) is a `turbo-mode` operating point, off by default (`echo 1 > /sys/devices/system/cpu/cpufreq/boost` enables it): it runs at the same voltage as 1296 MHz and was only validated with CoreMark on one cool unit (1512 MHz produced CRC errors in 2 of 24 runs, 1416 and 1296 MHz none in 32). All four cores share one clock and supply, so per-core settings are not possible. See [Thermal protection](#thermal-protection). DDR runs at 664 MHz, the vendor maximum.
- Home Assistant sends every entity change as its own websocket message (about 7/s with 1888 entities on the test installation) and the frontend re-renders its cards for each one. A web-process extension that batched and merged these messages (and made `ha-spinner` rotate only) raised the overview from 6 to 52 idle fps, but it changes how the page behaves, so it was removed: the kiosk shows Home Assistant exactly as served, and performance has to come from the engine, the OS and the hardware.
- Remaining limits found by profiling: WPE's legacy input path (libwpe, used by Cog) sends each touch to the page's main thread before a click or scroll starts and has no kinetic scrolling; WebKit compares the 644 custom properties Home Assistant defines on `:root` repeatedly when they change.

Kiosk browser: `wallview-browser` (`board/wallview/browser/wallview-browser.c`, built in `post-build.sh` when WebKit provides the WPE platform API) is a minimal launcher on WebKit's WPEPlatform DRM backend. Unlike Cog's libwpe path, WPEPlatform recognises gestures in the UI process: drags become wheel events handled by the scrolling thread and taps become clicks without waiting for the page's main thread. It uses the same data directories as Cog (`$XDG_DATA_HOME/wpe`, so the Home Assistant sign-in is kept), runs fullscreen with `WPE_DRM_SCALE=1.5` and reloads the page if the web process dies. Cog stays installed as a fallback: `echo cog > /data/wallview/browser` selects it. WebKit is built with `ENABLE_WPE_PLATFORM=ON` and the DRM backend (`external.mk`) and with `patches/wpewebkit/0001-…` (pointer fast path for custom property comparisons).

Profiling the kiosk: CI uploads the unstripped `libWPEWebKit-2.0.so` from the Buildroot staging directory as the `webkit-symbols` artifact of each run, so `perf` samples taken on the panel (`perf record -e cpu-clock -g -t <WebProcess main thread>`) can be symbolised (`perf report --symfs <dir with usr/lib/libWPEWebKit-2.0.so.1.x>`). The symbols must come from the same run as the installed rootfs. The WebKit remote inspector is enabled with `WEBKIT_INSPECTOR_HTTP_SERVER=0.0.0.0:9222` (Cog `--enable-developer-extras=true`); the probe scripts used for the measurements are listed in the performance notes below.

Known harmless message: when Cog exits (kiosk restart), libepoxy aborts with "No provider of eglReleaseThread found" because the EGL display is already terminated; the kiosk loop starts Cog again.

The watchdog daemon started by the initramfs keeps running after `switch_root`.

Firmware (Wi-Fi, Bluetooth) is not part of the root file system, so a rootfs built in CI contains no blobs. Before `switch_root` the initramfs mounts a tmpfs on `/lib/firmware` of the new root and copies its own firmware there; drivers that load firmware later (Bluetooth on first power-up, Wi-Fi after an SDIO reset) find it.

The agent serves the facts for the on-panel UI (`docs/panel-ui.md`, "UI and agent") on `/run/wallview/ui.sock`. It is a Unix stream socket. Its mode is 0660 with the group `wallview-ui` only when that group exists, has no other members and is no other user's primary group; otherwise it is 0600. If another agent already answers on the socket, a second one leaves it alone. Only root or the `wallview-ui` user may connect, which is checked with `SO_PEERCRED` before anything else, and at most four clients are served at once: a fifth closes the oldest. Prompt answers will be accepted only from `wallview-ui`.

One thread computes the state once a second, and each client gets one JSON line on connect and whenever it changes: `{"type": "state", ...}` with
- `panel`: name, node name, agent version;
- `wifi`: configured, connected (associated per `iw` and an IPv4 address), `network` (the configured network's name from the `ssid=` line of the configuration in use, hex or quoted, cleaned like the names below), `state` (`off` without a configuration, `starting` while no `wpa_supplicant` answers, `searching`, `waiting_for_address` while associated without an IPv4 address, `connected`), `error` while not connected (`wrong_password`, `not_found`, `rejected`, `no_address`), SSID (with `iw`'s `\xNN` escapes decoded), signal, address, and `in_range`: while the panel is not connected, up to 20 named 2.4 GHz networks it sees, each once with its strongest signal, strongest first. The agent reads them from `iw dev wlan0 scan dump` every 5 s. Only in setup, when neither a Wi-Fi configuration nor a bound `wpa_supplicant` control socket was seen in the last 15 s, it also brings `wlan0` up, triggers a scan every 15 s and reads the results 3 s later; otherwise `wpa_supplicant` scans by itself while disconnected, and a trigger could collide with a network restart. Anyone in radio range controls these names, and `iw` prints some beacon fields raw, newlines included, so a nearby sender can forge whole entries. The parser limits names as beacon spam is limited, but a forged entry carries whatever signal its sender writes (−110 to 0 dBm), so a weak, distant sender can outrank real networks and push them out of the list. It takes only well-formed `BSS <address>(on wlan0)` blocks and the first `freq`, `signal` and `SSID` line of each (a later one is ignored even when the first is invalid), names in `iw`'s escape form that decode to 1–32 bytes (bytes that are not UTF-8 shown as U+FFFD), and signals from −110 to 0 dBm; control, format, bidi, zero-width and variation characters are removed, blank names dropped, and entries merged by the cleaned name. The list is therefore unverified: it may hold names that are not real networks and miss real ones pushed out by 20 stronger entries, and the cleaned name need not be the exact SSID; it is empty while connected, so no decision about a network being in range may rest on it. It scans only while a UI client is connected, and never while connected, so a scan cannot disturb a working link;

  The errors come from `wpa_supplicant` 2.11 events. A thread of the agent attaches to its control socket (`ATTACH` from an abstract socket, a `PING` after 5 s without a message, attached again 2 s after the socket fails, so a restarted `wpa_supplicant` is followed within about 12 s). `CTRL-EVENT-SSID-TEMP-DISABLED` with `reason=WRONG_KEY` (its last field) is `wrong_password`, any other reason and `CTRL-EVENT-ASSOC-REJECT` or `CTRL-EVENT-AUTH-REJECT` are `rejected`, and `CTRL-EVENT-NETWORK-NOT-FOUND` is `not_found`. The most specific error is kept (`wrong_password` over `rejected` over `not_found`, because a network disabled after a wrong password then shows as not found), until `CTRL-EVENT-CONNECTED`, `CTRL-EVENT-TERMINATING` or the end of the attach clears it, so an old error never stands next to a new configuration while `wpa_supplicant` restarts. Checked against a real `wpa_supplicant` 2.10 (wired driver on a dummy interface in the VM): `ATTACH` from an abstract address answers `OK`, events reach it, and a stop sends `CTRL-EVENT-TERMINATING`. `no_address` comes from the agent itself: associated for 20 s without an IPv4 address. The UI decides when to show an error. `agent/e2e/wifi-state.sh` checks the states, the errors and their order, the ping, the error cleared on `CTRL-EVENT-TERMINATING`, a restarted and a dead `wpa_supplicant` with a fake control socket;
- `home_assistant`: the dashboard's origin only (scheme, host and port, at most 255 bytes, never a path, a query or credentials), whether an API key exists, whether Home Assistant is connected: a connection encrypted with that key is open and sent a message in the last 60 s, and `signed_in`: the kiosk has signed in to Home Assistant since the key was provisioned. The agent keeps that last fact as the marker `/data/wallview/signed-in` next to the tokens file: written durably with every pairing (and once at start when tokens are held and the marker is missing, for panels signed in before it existed), kept when Home Assistant revokes the sign-in or "Sign in again" drops the tokens, and removed only when the API key is cleared, so the panel UI can tell "signed out" from "never signed in". As ESPHome firmware does, the agent pings every API connection after 20 s without a message and closes it after 60 s of silence (the pings of `docs/logging.md`, which also confirm incident deliveries), so a Home Assistant host that lost power stops counting after a minute instead of after TCP gives up;
- `time`: synchronised (UTC is known), the source (`ntp` when `/run/wallview/time-synced` exists: the system clock is right; else `home_assistant` when `/run/wallview/time-ha` holds a time: the system clock may be wrong and UTC is `boot_epoch` plus `CLOCK_BOOTTIME`), `boot_epoch` in seconds (only with the source `home_assistant`) and the time zone (below);
- `display`: backlight on;
- `update`: the state of "Last update" (`docs/ota.md`), the version being installed or verifying or of the last result (empty while idle or before the version is known), the progress in percent while downloading or writing (`null` otherwise), the detail, and the `result_id` of the last result while no update runs (`null` otherwise), so the update screen can tell a new failure from one it has shown;
- `problems`: temperature sensor unreadable, overheating (the thermal governor has held the CPU at its lowest frequency for 60 s; limits above that are normal in the box), `/data` not ready;
- `browser`: whether an engine is connected to the agent socket, the class of its current page (`null` before the first page and after the browser exits), `failing` (the Chromium supervisor reported 3 failed starts in 10 minutes without a page loaded since; WebKit's shell loop has no such count, so it is always false there), `stalled` (90 s without a loaded page since the engine connected without one, since a navigation started or since the browser exited, also while the supervisor waits for `browser-allowed`; a hold clears it) and `certificate` (the page is a certificate error, or an error page whose https origin the agent's own request refused for its certificate, below).

  While the page is an error page, the agent sends `reload` 30 s after it loaded and every 30 s after that, so a dashboard that failed while Home Assistant restarted comes back by itself. For an error page of an https origin, the agent requests `<origin>/` once per load with `curl` (https only, no proxy, 5 s to connect, 10 s in all) and counts curl's certificate failures (exit codes 51, 58, 60, 77, 83, 90 and 91, the ones the sign-in already treats as certificate errors), so the UI can say a certificate is not trusted under Chromium, whose error pages carry no class of their own (decision on #273). The answer is kept while reloads show the same error page of the same origin, so the screen does not flicker between two texts.

Lines from the UI must be JSON objects with a string `type`. They are capped at 64 KiB and 20 per second, and a connection that breaks either limit is closed, as is one that does not take a state line within 2 s. The agent does not act on them yet; prompt answers come with the prompts. `agent/e2e/ui-socket.sh` checks the socket end to end in the build VM: its permissions, root and `wallview-ui` getting the state, another user in the same group refused, the line and client limits, the origin, and the state pushed after a time sync and after a key is provisioned. `agent/e2e/wifi-scan.sh` checks the network list and when the agent scans, with stub `iw` and `ip`. The agent's end-to-end tests run in their own network namespace, so a Home Assistant instance or another agent elsewhere in the VM cannot reach them.

Time and time zone come from Home Assistant as well, as `docs/logging.md` ("Time") decided: the agent never sets the system clock, because after a shared power cut Home Assistant's clock may be unsynced too. On a connection encrypted with the API key that subscribes to states (Home Assistant's own connection, not the short ones of its config flow, which answer with the zone of the Home Assistant process instead of the configured one), the agent asks for the time (ESPHome `GetTimeRequest`) and again every 15 minutes; Home Assistant answers with the epoch in whole seconds and its time zone. Only the answer to the request still open counts; while no time is known, a request whose time was not taken is repeated after 30 s. Until NTP has synchronised in this boot, the agent turns the answer into the Unix time of the boot, the middle of the reported second plus half the round trip minus `CLOCK_BOOTTIME`, rounded to whole seconds, and keeps it in `/run/wallview/time-ha` (mode 0600, written to `.time-ha.new` and renamed), so UTC is that value plus the uptime (`/proc/uptime`); this is the file the log daemon reads for `time=ha`. Once `/run/wallview/time-synced` exists the file is no longer updated and the system clock is to be used instead. The agent ignores the time of an answer that came after more than 2 s, is before 2026 or is from 2100 on, and a change of at most 2 s; the zone of such an answer still counts. The time zone is taken from `parsed_timezone` (Home Assistant 2026.3 and later), else from the older POSIX string, parsed the way aioesphomeapi parses it. Either way the agent writes it as a POSIX TZ string with numeric names, `<+01>-1<+02>-2,M3.5.0/2,M10.5.0/3` for Europe/Prague, so no name, file or path from Home Assistant can reach a `TZ` variable, and stores it in `/data/wallview/timezone` only when it changes (with `/data` not ready it is kept in memory until the next answer). `agent/e2e/time-sync.sh` checks this in the build VM, in its own network namespace: no request on an unencrypted session or on one that does not subscribe to states, a time before 2026 ignored and asked again after 30 s while its zone counts, the boot time within 2 s and `time-ha` readable by root only, the zone stored and not rewritten when unchanged, a changed zone stored, a different time from Home Assistant moving only the boot time and never the system clock, and with NTP synchronised only the zone taken while the recorded time stays.

Compositor stack for the Chromium engine ([Chromium](chromium.md), D3a): the rootfs contains cage v0.2.1 on wlroots 0.19.2, seatd 0.9.1 and libinput 1.31.1, the versions of Buildroot 2026.02.3. `wallview-kiosk` starts cage only when Chromium is the engine; WebKit stays on direct DRM. `S70seatd` (it replaces the package's script) keeps `seatd -g seat` running in a loop with `SEATD_VTBOUND=0`, so the console stays in graphics mode, and logs it through `log-pipe` with the tag `seatd` ([logging](logging.md)); a leftover `seatd` is stopped before the loop starts; only clients in group `seat` can open the seat; cage does, when Chromium is the engine. Fixed IDs from `board/wallview/users.table`, shared with the Chromium tree: user `kiosk` (1100, the browser; never in `video`), group `wayland` (1101, access to cage's Wayland socket), user `compositor` (1102, cage, in groups `seat` and `video`: the PX30 display controller has no render node, so wlroots opens `card0` itself for EGL and its GBM allocator, which eudev makes `root:video` 0660), group `seat` (1103, pinned so the automatic groups keep their numbers; `wallview-ui`'s user joins it with the direct DRM presenter of the panel UI work), user `wallview-ui` (1104, the on-panel screens, with its own group 1104 and in `wayland` only; cage's `CAGE_UI_UID`). The display controller is `/dev/dri/by-path/platform-display-subsystem-card` (`card0`, `rockchip-drm`), Panfrost `platform-ff400000.gpu-card` and `-render` (`card1`, `renderD128`). Development-only features read `WALLVIEW_VARIANT` from `os-release` (`dev` or `release`, [OTA](ota.md)).

## Unattended recovery

The panel hangs on the wall on mains and is reachable only over Wi-Fi. The hardware watchdog only catches a frozen kernel; several faults left the kernel running with the network or the display dead (2026-11-27 DRAM switch, 2026-11-28 stuck DRM commit, 2026-11-30 slot without Wi-Fi configuration, see the [test log](test-log.md)). The health supervisor `/usr/sbin/wallview-health` handles those. The design was reviewed in five rounds by an independent embedded reviewer (issue #50).

`S02wallview-health` starts it only in the `primary` slot, before `/data` and the network, because those start scripts can hang themselves. It replaces `S95wallview-health`, which `post-build.sh` removes from the target directory, because a Buildroot output restored from the CI cache still holds files that the overlay no longer has. It runs two loops that restart on exit: `wallview-health run` (an evaluation every 30 s) and `wallview-health deadman`. `wallview-health run --dry-run` logs every decision and acts on none. Actions and state changes go to the kernel log (`wallview-health:`), to `/run/wallview/health.log` and to `/data/wallview/health.log`; per-boot state is in `/run/wallview/health/`.

`tests/health/test-health.sh` runs the decisions against stubbed commands and a fake `/proc`, `/sys` and `misc` (with `dash` in the build VM: BusyBox `sh` there prefers its own applets to the stubs). `tests/health/test-boot.sh` runs a copy of `wallview-boot` whose kernel log, `sysrq-trigger`, watchdog, block devices, `/proc/uptime`, `/proc/mounts`, the feeder search in `/proc/*/comm` and `/proc/<pid>/stat`, and `/run/wallview` point into a temporary directory (real `sleep` processes stand behind the fake feeders); it refuses to run as root or under a shell that does not take `reboot`, `sleep`, `sync` and `pidof` from the stubs (`pidof` stays stubbed so a call to it would show).

Every command that can block on the network stack, the Wi-Fi driver, SDIO or the eMMC runs as a probe: its own process group, at most 10 s (120 s for network restarts), then killed and abandoned. A probe kind with an abandoned process still alive is not started again; three such process groups mean the kernel is stuck.

### Wi-Fi

Only when Wi-Fi is configured (`/data/wallview/wpa_supplicant.conf` or `/etc/wpa_supplicant.conf`). "Not configured" is concluded only once `/data` is mounted or `S40wallview-network` has run, and then nothing is done: Improv waits for a configuration. Network checks start after `S40wallview-network` has run once, or after 300 s.

- **ok:** `wlan0` has an IPv4 address and the default gateway answers ARP (or there is no default route). This overrides every other signal. Home Assistant is not checked (it restarts for updates).
- **fast** (reboot after 20 min): `wlan0` missing, `wpa_supplicant` does not answer, or associated without a received packet for 5 min.
- **ap-missing** (12 h): the radio has received something in this boot, but the own network is not in the scan results (router off).
- **slow** (1 h): everything else (own network visible but no association, e.g. a changed password; associated without lease; gateway silent).

While not ok: `S40wallview-network restart` after 3 min and then every 30 min; `S40wallview-network reset` (SDIO unbind and bind, which power-cycles the RTL8723DS) after 8 min for **fast** and every 45 min for **fast** and **slow**, never for **ap-missing**. No network action within 5 min of a change to the Wi-Fi configuration (Improv). `S40wallview-network` holds a lock (`/run/wallview-network.lock`), so the agent and the supervisor never run it at the same time.

### Display and services

- `wallview-browser` writes `<boot time> <pid>` to `/run/wallview/browser.alive` every 10 s, and terminates its web process (which reloads the page) when WebKit reports it unresponsive for 30 s. Once a heartbeat exists in this boot, a running `wallview-browser` whose heartbeat is older than 60 s (or that has not written one 120 s after its start) is killed; the kiosk loop starts it again. Cog writes no heartbeat and is not checked.
- Reboot when a killed browser is still there 30 s later (kernel stuck; a zombie main thread with other threads left counts as still there), after three kills for a stale heartbeat within 30 min, when three or more `flip_done timed out` / `commit wait timed out` lines appear within 10 min again after a browser restart, when the hung-task counter rose within 10 min together with a stale browser, a stuck display or failed Wi-Fi, or when `S99wallview-kiosk` has not started 10 min after boot (`/run/wallview/boot-complete` missing: an init script hangs). Also from 10 min of uptime: `/run/wallview/storage-failed` present, so a transient storage failure is retried by a reboot (see [Data partition](#data-partition)); an `S05wallview-data` that never finishes is caught by the boot-stall rule, which waits while `e2fsck` or `mke2fs` runs, for at most 5 min per process (S05 limits each to 120 s). A permanently failed /data therefore reboots at 15 min, 45 min, 2 h 15, 6 h 45 and then every 12 h; the raised `n` also lengthens the other reboot times, and `/data/wallview/health-off` cannot be read then (the panel lock, `/run/wallview/health-off` and `wallview.test=1` still work).
- The kiosk and agent loops write `/run/wallview-kiosk-loop.pid` and `/run/wallview-agent-loop.pid`; a loop that is gone is started again, after killing a browser or agent it left behind (otherwise two would compete for the display or the API port). The agent itself is not checked. The log daemon's loop (`/run/wallview-log-loop.pid`) is started again the same way with `S07wallview-log respawn`, but not once `/run/wallview/stopping` exists (the system is shutting down).
- Not detectable: a garbled picture with a live browser. A stuck commit with an idle page shows only through the DRM timeout lines or the hung-task counter.

### Reboots and the boot counter

- Every reboot goes through `wallview-boot reboot` (below). `n`, the number of consecutive supervisor reboots, is kept in `misc` sector 2045 and set to 0 after 6 h without problems.
- A slot is **proven** once Wi-Fi has been ok for 60 s with it; `misc` sector 2044 holds the identity of the proven image (hash of the boot image header and the EROFS super block), so a newly installed image starts unproven.
- Wi-Fi reboot: proven slot after the class time × 3^n, at most 12 h (or the class time if longer); unproven slot after the class time, at most 45 min. The time counts from the start of the current uninterrupted phase in this class or a more urgent one (**fast** before **slow** before **ap-missing**), so a router coming back after hours (a short **slow** phase while DHCP runs) does not reboot; no Wi-Fi reboot within 5 min of a network restart or reset. Display reboot: not before an uptime of 15 min × 3^n, at most 12 h; the conditions are evaluated again at every check, except the browser kill limit and repeated DRM timeouts, which are kept until the reboot is due unless the display has had no problem for 1 h.
- The boot counter is reset once per boot: after 60 s of Wi-Fi ok, after 60 s of "not configured" once the kiosk has started, and on a proven slot also after 10 min of uptime once the kiosk has started. It is never reset when it is above 2 (a `wallview-boot rescue` is pending), and the display state never counts, so a display fault never leads to `golden`.
- On an A/B slot (`rauc.slot=` on the command line) the counter is reset only through `wallview-state`: `userspace-up` on a good slot, `mark-good` at the end of a passed trial, and supervisor reboots never reset it ([OTA, mark-good](ota.md#mark-good)). The rest of this list describes the legacy layout.
- Supervisor reboots on a proven slot reset the counter, so only crashes, watchdog resets and power cuts before validation count toward `golden`. A proven slot therefore reaches `golden` only through three boots that each end within 10 min (a crash loop, or three quick power cycles, which is also the way into `golden` without SSH). An unproven slot reaches `golden` after two boots without Wi-Fi ok.
- Deadman: when the supervisor instance has been running longer than 600 s × 3^n (at most 12 h) and its last completed evaluation is older than that on two checks a minute apart, it reboots; if the panel is still up 120 s later, it kills every watchdog feeder with `SIGKILL` (the BusyBox `watchdog` and the OTA `wallview-guard`, looked up again at that moment by name in `/proc/*/comm`, without `pidof`) and triggers `sysrq b`. A supervisor that keeps exiting is only logged.

### Pausing it

- While the panel lock (`/tmp/wallview-panel.lock`) is held, `/run/wallview/health-off` contains an uptime in seconds that has not been reached yet, or the kernel command line has `wallview.test=1` (the test flag of the OTA design, PR #55), nothing is restarted, killed or reset, and the only reboot left is after 2 h without Wi-Fi. For `kexec` tests on the primary partition use `SLOT=primary EXTRA_CMDLINE=wallview.test=1 tools/kexec-panel.sh`: with this flag the supervisor also writes neither the proven marker nor the counter reset, so a test kernel cannot prove a slot whose own kernel is bad.
- `/data/wallview/health-off` switches the supervisor to logging only, across reboots.

### `wallview-boot reboot`

`wallview-boot reboot [--force] [--reset-tries] [--health <n>] <reason>` refuses without `--force` below 15 min of uptime, while `/run/wallview/no-reboot` holds an uptime not yet reached (written by `wallview-boot install` and `promote` for the time of the slot write), and when `/data/wallview/health-off` is set. It then logs `wallview-reboot: by=<requester> reason=<reason>` to the kernel log (requester `wallview-health` with `--health`, else `wallview-boot`; control characters are removed from the reason), has `wallview-log shutdown` write the shutdown marker for the boot record (at most 5 s, skipped where `wallview-log` does not exist), writes the counters (each write abandoned after 5 s), syncs (at most 10 s), arms the hardware watchdog and reboots (`reboot` in the root file system, `reboot -f` in the rescue system). A background `sysrq b` after 60 s covers the steps before the arming; arming last keeps a reset out of a counter write and leaves the whole feeder timeout to the shutdown itself. How the arming finds the feeder and when it opens the device instead is described with the shutdown arming below.

Killing the daemon arms the reset: the PX30 watchdog node has no reset line, so `dw_wdt` cannot stop the hardware, and after a close without the magic character the watchdog core keeps it active and stops feeding it at the 30 s timeout. A normal `reboot` does not have this: BusyBox `watchdog` closes the device with the magic character on SIGTERM, the kernel then feeds the watchdog itself, and a hang in `rcK` or in the kernel shutdown (for example a stuck DRM commit) is never reset. `tools/install-panel.sh` reboots through this command.

Every orderly `reboot`, `halt` and `poweroff` is armed the same way (issue #86): the first `::shutdown:` action in `/etc/inittab` is `wallview-boot arm`, added by `buildroot/board/wallview/inittab-arm.sh` from `post-build.sh` (the build fails if it is not the first and only one). That covers the agent's Home Assistant restart button and MQTT command, people and tools.
- **How it arms:** it finds the feeder by reading `/proc/*/comm`, not with `pidof`, which can block on a process's memory lock. The feeder is the BusyBox `watchdog` or the OTA `wallview-guard`, and it is killed with SIGKILL. Exited processes are skipped; a zombie leader whose threads still run is killed, because a live thread can still hold the device (the supervisor's deadman does the same). Without a feeder it opens and closes `/dev/watchdog` from a killed child, but only when `/run/wallview/watchdog-armed` does not exist yet: a second close would ping once and move the reset later.
- **What it logs:** `wallview-watchdog: <outcome> (<caller>)` goes to the kernel log, where the outcome is one of `armed, killed <name> <pid>`, `armed, opened and closed`, `already armed`, `not armed, no device` or `not armed, open failed`, and the kernel then logs `watchdog did not stop!`, which is expected. The command acts only when started by init (`$PPID` 1).
- **Shutdown budget:** from that line on, the whole shutdown has to finish within the feeder's timeout, about 30 s with the BusyBox daemon and 20 s with the OTA guard. All bounded waits in the stop scripts together should stay at 10 s or less. `S99wallview-kiosk` waits at most 2 s for the browser, `S08wallview-userdata` at most 3 s for `/userdata` (see [Browser file system](#browser-file-system-userdata)), and `S05wallview-data` at most 2 s of unmount retries plus two `fuser` calls of at most 1 s each for the users of `/data` (see [Data partition](#data-partition)); usually none of them waits. A shutdown that takes longer, for example on a slow `/data`, ends in a reset, like a power cut at that moment.
- **Power off:** the RK809 is the system power controller, so a completed `poweroff` still cuts the power, and the panel stays dark until the breaker. Arming only turns a `poweroff` or `halt` that hangs into a reset.
- **Still not covered:**
  - `reboot -f`: no init runs, and the feeder keeps running through the kernel shutdown;
  - `kexec -e` typed in a shell;
  - the `reboot` command's own `sync()` before it signals init, when the eMMC hangs;
  - a request made while `rcS` still runs: init handles it only after `rcS`.

## Root file system

Built with Buildroot 2026.02 (LTS) from the `BR2_EXTERNAL` tree in `buildroot/` (`<checkout>` is the absolute path of the checkout on the Mac, which the build VM sees at the same path, see [the development environment](dev-environment.md)):

```
make -C ~/src/buildroot O=$HOME/build/br BR2_EXTERNAL=<checkout>/buildroot wallview_defconfig
make -C ~/src/buildroot O=$HOME/build/br
```

- Toolchain: Arm GNU Toolchain 14.2 (Bootlin toolchains only exist for x86-64 hosts; the build VM is arm64).
- Graphics: Mesa with Panfrost (EGL, GLES, GBM; Panfrost needs LLVM at build time), WPE WebKit 2.50, Cog 0.18 with the DRM platform (no compositor).
- Wi-Fi credentials and the SSH key come from `local/` through `board/wallview/post-build.sh`, the PSK only as a hash. Without `local/` (CI) there is no built-in Wi-Fi, Wi-Fi is set up with Improv, and `/root/.ssh` is a link to `/data/wallview/ssh`.
- `wallview-agent` is compiled natively by `post-build.sh` (`cargo build --locked` with a clean environment, so Buildroot's cross `pkg-config` is not used) on an arm64 Ubuntu 24.04 host; it needs glibc 2.39, the target has 2.40, and links `libdbus-1` from the target. The host needs Rust (`~/.cargo/bin/cargo`), `libdbus-1-dev` and `pkg-config`.
- Output `images/rootfs.erofs` (LZ4HC).

Known cost: with `BR2_PACKAGE_MESA3D_LLVM` Mesa also builds gallivm, so `libgallium` links `libLLVM.so` (82 MB) at run time although Panfrost itself only needs LLVM for its build-time shader compiler. To be optimised later (target Mesa without LLVM, host-only precompiler). `post-build.sh` removes what the target does not need from the LLVM, Clang, libclc and SPIRV packages (`/usr/share/clc`, `libclang*`, `libLLVMSPIRVLib`, `libLTO`, `libRemarks`, the `*-arch`, `diagtool`, `llvm-spirv` and `spirv-*` tools); `libLLVM` and the SPIRV-Tools libraries stay because `libgallium` links them. Without that the EROFS image was 258 MiB, more than the 256 MiB slot; with it 171 MiB.

The large unified WebCore sources need 2–3 GB per compiler process. With an 8 GB VM and four jobs the OOM killer stopped the build; with two jobs it crawled because of swapping. What works on a 16 GB Mac: VM memory 12 GB (`limactl edit wallview --memory 12`), 16 GB of swap files in the VM (`fallocate`, `mkswap`, `swapon`, again after every VM restart) and four jobs (`make … BR2_JLEVEL=4`; the defconfig keeps the safe value 2). The whole first build takes several hours (LLVM, Mesa, WebKit).

## Logs

Design and the parts still to come: [Logging and diagnostics](logging.md).

- **In RAM:** BusyBox `syslogd` writes `/run/wallview/log/messages` (also reachable as `/var/log/messages`), on its own 8 MiB tmpfs, rotated at 1 MiB with one old file (`messages.0`). `/etc/default/syslogd` sets this up before the daemon starts: `/run/wallview` with mode 0755, `umask 077`, the tmpfs (group `dbus`, mode 0710, so `dbus-daemon` can still log), `/dev/log` as a link to a socket in that directory (so only root and `dbus` can log), and a datagram queue of 512. The kernel log reaches it through `klogd`. The kiosk, the agent and the touch daemon write into FIFOs in `/run/wallview/log-pipes/`, each read by a long-lived `logger` that their loop starts (tags `wallview-kiosk`, `wallview-agent`, `wallview-touch`, priority `notice`), instead of files in `/tmp`; the kiosk's stream loses URL query strings and fragments on the way (`/usr/lib/wallview/log-pipe`).
- **On `/data`:** `wallview-log daemon` (started by `S07wallview-log`, restarted by its loop) follows the RAM log by inode and offset every 2 s and appends new lines to `/data/wallview/log/messages`, each chunk after a header line `@ boot= seq= tries= up= utc= time= ino= to= window= today= kiosk= day=`, then `fsync`s it. It flushes every 5 minutes, at once when a line at `warning` or above appears (at most 12 such flushes, refilled one every 5 minutes), at once and without that limit for `wallview-tries: reset`, and on `wallview-log flush`. It is the only writer of that file. The file is rotated at 1 MiB into `messages.1.gz` and older (at most 5 MiB together); a day keeps at most 3 MiB of ordinary lines, of which at most 1 MiB from the kiosk; below 8 MiB free only warnings and errors are kept, below 2 MiB nothing. Lines that did not fit are counted in `@ dropped=` and `@ skipped=` lines, incident copies trimmed beyond 100 in `/data/wallview/log/incidents-dropped`. Writes to `/data` run in a child process, so a hung `/data` never stops the daemon, and wait for `/run/wallview/storage-ready` from `S05wallview-data`. Without the BusyBox applets it needs (`stat`, `fsync` and the others listed in `wallview-log`) it only writes one line to the kernel log.
- **Heartbeat:** every 5 minutes the daemon writes `wallview-alive: id= seq= tries= up= utc= temp= mem=` to the kernel log and, when the crash records zone exists, to `/dev/pmsg0`, together with every warning line. `S00wallview-log` writes `wallview-boot: id= slot= version=` first in every boot. These lines tie a pstore console record to its boot.
- **Self-checks:** the daemon restarts `syslogd` when it is gone, stopped, or a probe line (sent after 60 s without any new line, never written to `/data`) does not arrive, and `klogd` when it is gone, stopped, or a heartbeat does not arrive; at most once a minute each, and never once `S07wallview-log stop` has created `/run/wallview/stopping`.
- **Boot record:** `S07wallview-log` starts `wallview-log boot-record` in the background once per boot.
  - **How the previous boot ended:** it reads the pstore console record that carries the previous boot's id, the crash dumps that `S06wallview-pstore` saved in this boot, pmsg, the shutdown marker, the requester lines, and the boot and supervisor counters in `misc`.
  - **The reason:** it combines that with who asked for the restart. The rules are the tables in [Logging and diagnostics](logging.md#boot-record).
  - **What it writes:**
    - one line per boot to `/data/wallview/log/boots` (the newest 100, rewritten safely);
    - the same facts as `key=value` lines to `/run/wallview/last-boot` (0600), for the agent;
    - the counters `fault-restarts` and `power-cuts`;
    - an incident for unexpected endings.
  - **Without crash records** (a kernel without the ramoops node) it cannot tell a power cut from a watchdog reset, and says so. The RK809 and CRU reset values are recorded raw and only feed the reason once calibration has measured them.
  - **Without `/data`** it classifies from pstore alone, says "history unavailable", and writes the boot line when `/data` returns, waiting at most 2 hours.
- **Shutdown marker:** `wallview-log shutdown --by <who> <reason>` writes `wallview-shutdown: by= reason=` to the kernel log, then `/data/wallview/log/shutdown` (atomically), then flushes.
  - **Callers:** `S07wallview-log stop` calls it with `--by rcK` (it keeps a marker another requester wrote first), and other components with their own name (`wallview-health`, `home-assistant`, `update`).
  - **Shutdown begin:** `wallview-log shutdown-begin`, the second `::shutdown:` action in `/etc/inittab`, right after `wallview-boot arm` (inserted by `post-build.sh`), writes the `rcK` requester line before any stop script runs.
  - **Validity:** the next boot accepts a marker only for the boot that ended, and renames it to `shutdown.used`.
- **Incidents:** `wallview-event <kind> <info|warning|critical> <detail>` (kinds in [Logging and diagnostics](logging.md#wallview-event)) logs one line and writes one file into `/run/wallview/events/` (`<boot id>-<uptime in 1/100 s>-<pid>`, at most 100, the oldest 10 kept when full).
  - **Persistence:** the daemon copies `warning` and `critical` files to `/data/wallview/log/incidents/` (equal ones within 10 minutes only once).
  - **Delivery:** the agent moves a file to `/run/wallview/events/delivered/` once Home Assistant confirmed it. The daemon then deletes both copies and keeps the last 100 in `/data/wallview/log/delivered`.
  - **After a reboot:** the next boot puts the copies left on `/data` back into the spool.
- **Time:** at every heartbeat the daemon checks whether the wall clock jumped against the uptime (more than 2 s) and logs a `time_step` event with the step. Without NTP it takes the boot's epoch from `/run/wallview/time-ha`, which the agent writes from Home Assistant's time, and marks chunk headers `time=ha`.
- **Diagnostics:** `wallview-diag` prints the boot records, counters, incidents, crash summaries, storage, supervisor and network tails, and the end of the log.
  - **Redaction:** the output is redacted through `wallview-agent redact`, and the command refuses to run when that is unavailable. `wallview-diag --raw` shows it unredacted.
- **Reading:** `cat /run/wallview/log/messages` (this boot), `cat /data/wallview/log/messages` and `zcat /data/wallview/log/messages.*.gz` (earlier boots), `cat /data/wallview/log/boots`. `kernel.dmesg_restrict` is 1, so `dmesg` needs root.
- **Switching off:** `touch /data/wallview/log-off` stops all writes to `/data/wallview/log/`. `/etc/init.d/S07wallview-log stop` stops the daemon after a last flush (it also marks the system as stopping, so nothing restarts `syslogd` or `klogd`); `start` clears that mark and starts it again.

## Data partition

`/data` (ext4 on a loop device at 320 MiB of `cache`, 64 MiB), created on first boot:

`S05wallview-data` never formats `/data` because a mount failed (issue #36). On every boot it:
- attaches the loop device, reusing one that already exists;
- reads the three superblock locations (primary at 1 KiB, backups at 16 MiB and 48 MiB, each recognised by the ext4 magic and the label `wallview-data`);
- mounts first, with `noatime,nodev,nosuid,errors=remount-ro`; the kernel validates without writing.

It formats only:
- **blank**: no location holds a superblock (a fresh panel; stale bytes of Android's old cache do not match the label);
- **unrecoverable**: e2fsck ended with an uncorrected or operational result with every superblock it could use, twice 5 s apart, and the whole area reads back at its full size. That reset is recorded in `/data/wallview/storage-reset` (boot id, uptime, reason, e2fsck output) and in the kernel log.

Repair order when the mount fails:
1. `e2fsck -p` with the backup superblocks (`-b 4096` and `-b 12288`, `-B 4096`);
2. `e2fsck -y` with the first backup it could open.

Plain `e2fsck -p` on the primary superblock runs first only on a file system that mounted with errors recorded, or one without backups. That matters: on a broken group descriptor block it deletes the journal and makes the backups useless.

Never a reason to format; these end in `/run/wallview/storage-failed` with the reason instead:
- a failed read, attach or mount;
- a timeout (every step is bounded with `timeout`);
- an e2fsck exit code above 15, or an I/O error in its output.

The whole start is retried 3 times, 10 s apart. Success writes `/run/wallview/storage-ready`; a repair with a backup or `-y` writes `/run/wallview/storage-repaired` and appends the e2fsck output to `/data/wallview/fsck.log` (capped at 64 KiB).

At shutdown `/data` is unmounted cleanly, so the next boot has no journal to replay:
- **The browser first.** `S99wallview-kiosk stop` runs first in `rcK`. It removes the loop's pidfile, so the health supervisor does not start the loop again, and stops the loop when the pidfile names it (its command line contains `S99wallview-kiosk start`). Then it sends SIGTERM to every browser process, found through `/proc/*/comm` (`wallview-browse`, `cog`, `WPE*`; `WPENetworkProcess` keeps its SQLite files in `/data` open), and SIGKILL after 2 s.
- **Then the remaining users.** `S05wallview-data stop` unmounts `/data`. While it is busy, S05:
  1. sends SIGTERM to the processes that still use it (`fuser -m`, only while `/data` is a mount point, each call limited to 1 s), then retries the unmount for 1 s;
  2. then sends SIGKILL and retries for 1 s more;
  3. as a last resort, remounts `/data` read only.
- **What it logs.** Each step goes to the kernel log: `wallview-data: stopped the processes that still used /data`, `killed the processes …`, `… still busy, remounted read only`, `… stays writable`.
- **Before this:** the browser was killed by name only, and its loop started it again 2 s later. The unmount failed silently, and the journal was replayed on every boot.

`tests/data/test-data.sh` covers the stop as well: writers that end on SIGTERM and writers that ignore it, a working directory in `/data`, an unmount that keeps failing, and the kiosk stop followed by the data stop. It runs in its own PID namespace (`unshare -p`), so its signals reach only its own processes.

New file systems are made with `mke2fs -t ext4 -b 4096 -I 256 -g 4096 -e remount-ro`, so the 64 MiB get 4 block groups with backup superblocks in groups 1 and 3 (blocks 4096 and 12288). Before this change the parameters came from the target's `mke2fs.conf`, whose `small` type gives 1 KiB blocks and backups at blocks 8193 and 24577; S05 checks and uses those too, so an existing /data keeps working and is repaired the same way. Moving it to the new layout is a separate step. `S05wallview-data format --yes-erase-data` formats on request (refused while mounted). `tests/data/test-data.sh` runs the cases against image files with loop devices in the build VM (root needed).

The agent writes every setting with a temporary file, `fsync`, rename and `fsync` of the directory, and removes leftover `*.new` files at start. Improv and Home Assistant discovery wait until `/data` is ready: the flag, plus a writable non-volatile mount in `/proc/self/mountinfo`. Only then do they decide whether Wi-Fi or the URL is configured, so a missing `/data` never opens Wi-Fi provisioning.


| Path | Content |
|---|---|
| `/data/wallview/url` | dashboard URL (default `http://homeassistant.local:8123`) |
| `/data/wallview/cog-args` | extra Cog arguments, e.g. `--ignore-tls-errors` when the URL is an IP address and the certificate is for a domain |
| `/data/wallview/language` | locale for WebKit and the start screen, e.g. `cs_CZ.UTF-8` (default `en_US.UTF-8`) |
| `/data/wallview/wpa_supplicant.conf` | Wi-Fi network written by Improv (SSID in hex, PSK as hash) |
| `/data/wallview/bluetooth-proxy` | `on` when the ESPHome Bluetooth proxy is on, see [Home Assistant integration](home-assistant.md#bluetooth-proxy) |
| `/data/wallview/presence` | `sensitivity=<1–100>` of the Presence binary sensor, see [Home Assistant integration](home-assistant.md#presence) |
| `/data/wallview/api.key` | ESPHome API encryption key provisioned by Home Assistant; mode 0600, and `S05wallview-data` keeps `/data/wallview` itself at 0700 |
| `/data/wallview/log/` | persistent system log, see [Logs](#logs) |
| `/data/wallview/log-off` | if present, nothing is written to `/data/wallview/log/`; the log stays in RAM |
| `/data/wallview/network.log` | Wi-Fi start log (configuration used, missing `wlan0` with the interfaces present) |
| `/data/wallview/health.log` | actions and state changes of the health supervisor (capped at 256 KiB) |
| `/data/wallview/health-off` | if present, the health supervisor only logs and `wallview-boot reboot` refuses without `--force` |
| `/data/wallview/ssh/authorized_keys` | SSH keys when the image has none built in (development only) |
| `/data/wallview/storage-reset` | written when `/data` had to be formatted because it was unrecoverable |
| `/data/wallview/fsck.log` | e2fsck output of repairs |
| `/data/wallview/userdata-formatted` | written by `S08wallview-userdata` before it first formats `userdata`; proves that `userdata` is ours, see [Browser file system](#browser-file-system-userdata) |
| `/data/wallview/mqtt.conf` | MQTT broker for `wallview-agent`, see [Home Assistant integration](home-assistant.md) |
| `/data/xdg/` | WebKit data (local storage with the Home Assistant login, cookies, cache) |

A slot update never writes beyond 320 MiB, so `/data` survives updates.

From the Mac, `tools/panel-config.sh <panel-ip> show|url|language|cog-args|mqtt …` writes these files and restarts the kiosk or the agent. The MQTT password is read from a local file so it does not appear on the command line.

## Browser file system (`userdata`)

The old Android `userdata` partition (3558 MiB) holds the Chromium profile (`docs/chromium.md`, D5). Its contents are disposable: the agent holds the sign-in, so a fresh profile costs one download of the frontend. `S08wallview-userdata` mounts it on `/userdata` with `noatime,nodev,nosuid,noexec,errors=remount-ro`. The Chromium runtime (`wallview-kiosk`, PR 7 of #60) creates `browser/chromium/` there and, in development images, loop-mounts the development override `chromium.erofs` from it.

The check runs in the background (`setsid`, pidfile `/run/wallview/userdata.pid`), so a long `e2fsck` or `mke2fs` of 3.5 GiB never delays Wi-Fi, SSH, the agent or the kiosk. It starts only once `S99wallview-kiosk` has written `/run/wallview/boot-complete`: the health supervisor defers its boot-stall rule while any `e2fsck` or `mke2fs` runs before that file exists, and a userdata check must not postpone that rule. It ends in `/run/wallview/userdata-ready`, or in `/run/wallview/userdata-failed` with a reason; every step goes to the kernel log (`wallview-userdata:`), and repairs and formats also to `/run/wallview/userdata-repaired`. The health supervisor does not read these files yet. The mount point `/userdata` is created at build time (`post-build.sh`), since the rootfs is read-only.

It finds the partition by its GPT name `userdata`, only on an MMC device (`mmcblk*p*`; the panel has only the eMMC) and only when there is exactly one. It reads the primary superblock (1 KiB at 1 KiB) without writing; the file system is ours when it carries the ext2/3/4 magic and the label `wallview-user`. Identity is that label plus the flag `/data/wallview/userdata-formatted`, never the UUID.

| Flag | Superblock | Rootfs has Chromium (the binary under `/usr/lib/wallview/chromium`, or that directory in a `dev` image) | Action |
|---|---|---|---|
| any | unreadable | any | nothing (`read`) |
| present | ours | any | `e2fsck -p`, then `e2fsck -y`, then `e2fsck -y` with the backup superblock (block 32768), then format; the first that mounts wins |
| present | not ours | any | `e2fsck -y` with the backup superblock; format when that fails or the repaired file system is still not ours (for example PR #18's old file system flagged by hand without the relabel) |
| absent | ours | any | `e2fsck -p` and mount; anything more is `fsck`, never `-y` and never a format |
| absent | not ours | yes | write the flag, then format (`first use`) |
| absent | not ours | no | nothing (`foreign`) |
| unknown (`/data` not ready) | ours | any | as "absent" |
| unknown (`/data` not ready) | not ours | any | nothing (`data`) |

Never a reason to format, these end in `userdata-failed` instead: a failed read, an I/O error in e2fsck's output, an e2fsck exit code above 15 (a timeout is one: each e2fsck and mke2fs is limited to 600 s), a missing or duplicate partition (`partition`), a missing mount point (`mountpoint`), a failed mount after a check that passed (`mount`: the repair chain stops there). The flag is written (and synced) before `mke2fs`, not after it, so a format cut short by a power loss is finished at the next boot instead of being left as a broken file system that is no longer provably ours.

Since PR 7e of #60 every image has the mount point `/usr/lib/wallview/chromium` (empty until the slot assembly unpacks the Chromium tree there). A `dev` image counts the empty mount point as Chromium (its kiosk uses the development override), so its first boot formats a `userdata` that still holds Android's data or PR #18's `wallview-browser` ext4 (`first use`); release images without the tree and older images only get `foreign`. The development panel takes this path too (Jakub, 2026-12-05), with no relabel by hand. The format runs in the background after `boot-complete` and is limited to 600 s; a slow `mke2fs` could still overlap the 600 s OTA trial of that image. If the trial fails, it rolls back by itself, and the old slot finishes the format at its next boot because the flag is already written ("present, not ours" above). The kiosk does not wait for it: `wallview-kiosk` gives up after 120 s and runs WebKit for that boot.

New file systems are made with `mke2fs -t ext4 -b 4096 -e remount-ro -E lazy_itable_init=0,lazy_journal_init=0 -L wallview-user`. `/etc/e2fsck.conf` sets `broken_system_clock = 1` for every e2fsck on the panel (also `/data`'s): the panel has no RTC, and before NTP its clock is wrong, so e2fsck must not treat superblock times as errors.

At shutdown, `stop` ends a running check (its process group, and the recorded e2fsck or mke2fs) and unmounts `/userdata` like `/data`, with shorter waits: SIGTERM to its users (`fuser -m`, at most 1 s), unmount retries for 0.5 s, SIGKILL (at most 1 s), 0.5 s more, then a read-only remount as the last resort; at most 3 s.

Way back: leave it, since nothing but the browser uses it (removing the flag and the label does not undo anything on a `dev` image with the Chromium mount point: its next boot formats again); the PR revert removes the script. `tests/userdata/test-userdata.sh` runs all cases against image files as root (Shell tests workflow and the build VM); `TEST_BUSYBOX=1` uses BusyBox's `setsid`, `od`, `dd` and `sleep`. Ubuntu's BusyBox cannot stand in for the panel's `timeout` and shell (it is built with `PREFER_APPLETS`, so it runs its own `mke2fs` and `mount`) or `fuser` (missing).

## Thermal protection

The PX30 has one temperature ADC (TSADC) with two channels (`soc-thermal`, `gpu-thermal`). Everything that protects the SoC reads it: the passive throttling of the thermal zones, the critical trip and the hardware shutdown (tshut, a comparator in the TSADC that resets the SoC through the CRU). There is no independent sensor; the RK809's own thermal shutdown only protects the PMIC.

TSADC freeze after a direct boot (issue #31): until patch `0006`, the ADC stopped converting on every boot through the loader. The loader runs our kernel with the vendor device tree, whose `gpu-thermal` zone has no trips, so it leaves channel 1 with a comparator value of 0 and the controller in its fast "high temperature" sampling mode. The slot kernel's probe then reset the controller (`SRST_TSADC` does not clear the register file) and `initialize()` cleared the auto mode while a conversion was in flight; about 0.5 ms later `USER_CON` bit 12 (`adc_status`) latched and stayed set, the data registers froze at the boot temperature and throttling, the critical trip and tshut were all dead. A `kexec` from a running slot did not reproduce it; an instrumented driver installed in the primary slot did, on every direct boot. Stopping the auto mode before the reset, as the Rockchip BSP driver does, prevents it (`0006`).

Patch `0007` makes a frozen ADC visible and safe instead of silent:

- Every second the driver checks the controller: auto mode enabled, and within 8 reads 1–3 ms apart at least one with `adc_status` (`USER_CON` bit 12) clear and one with `auto_status` (`AUTO_CON` bit 16) set. A live ADC is busy in about 1 % of samples and its auto status is always set; a frozen one stays busy, one whose clock stopped stays idle.
- A stuck controller is restarted (auto mode off, reset, initialize, tshut and alarm thresholds again, auto mode on). After a restart the CPU stays limited to `rockchip_thermal.safe_khz` (816 MHz) for 60 s.
- If the restart does not help, reads of the temperature fail with `-EIO` (Home Assistant shows the CPU temperature as unknown and the "Temperature sensor" problem sensor turns on) and the CPU stays limited until the ADC works again; the zones are then re-enabled.
- Limit: unbinding the driver lifts the CPU limit.

`S01wallview-thermal` also limits the CPU to 816 MHz when the temperature cannot be read at boot.

Policy (device tree and `kernel/config/wallview.config`):

- Both zones use `power_allocator` (IPA) with the CPU energy model (`dynamic-power-coefficient` 90): switch-on at 70 °C, control temperature 80 °C, `sustainable-power` 500 mW. The CPU is the only power actor: the GPU has a single usable operating point (480 MHz), so `gpu-thermal` also throttles the CPU. `S01wallview-thermal` sets `integral_cutoff` to 5000 (5 K) and halves the default `k_i`, so the integral term can unwind below the control temperature. The tunables are lost when the driver is rebound.
- Critical trip 105 °C with `critical-action = "reboot"`; if the orderly reboot hangs, the kernel restarts after 10 s (`CONFIG_THERMAL_EMERGENCY_POWEROFF_DELAY_MS`). A power-off would leave a panel in the wall dark until the breaker is switched.
- Hardware tshut at 115 °C (CRU reset), lowered from 120 °C so that it stays above the critical trip with some margin. The vendor BL31 leaves `CRU_GLB_RST_CON` at 0, so a tshut triggers the second global reset. That reset does not reset the TSADC (nor `CRU_GLB_RST_CON` itself), and the panel stayed off until its power was cut (tested with a 70 °C tshut through a `kexec` device tree). The initramfs therefore sets bit 0 (TSADC triggers the first global reset) at every boot; the same test then came back on its own within a minute. The watchdog keeps the second global reset, which recovers. Mainline TF-A sets the same bit for the TSADC and the watchdog. A normal reboot clears the bit, so the loader (whose image is not updated with the slots) runs its few seconds with the second global reset and its 120 °C tshut, and the golden slot keeps the old behaviour until it is updated.
- The sensor uses Rockchip's generic code table without per-chip trim, as the vendor Android did.

## DRAM rate

The rkbin loader (`px30_ddr_333MHz`) trains the DRAM at 332 MHz and mainline Linux has no DRAM frequency scaling for the PX30, so the DRAM used to stay there. Stock Android ran it at up to 666 MHz through the vendor trusted firmware (BL31, which our boot keeps). Kernel patch `0005` adds `px30_dram_rate`, which uses the same firmware calls as the vendor `rockchip_dmc` driver: before the first switch it hands the timing and de-skew table of the vendor device tree (`ddr_timing`) to the firmware (`DRAM_INIT`, once per boot), then switches with `ROUND_RATE` and `SET_RATE` and checks the result with `GET_RATE`. Only the vendor rates 194, 328, 450, 528 and 666 MHz are accepted; 786 MHz is disabled in the vendor table. `vdd_log` is at 1.1 V or more in our device tree, above the 1.05 V the vendor table asks for at 666 MHz. Any failure blocks further switches until the next boot.

The kernel switches once at boot, in a `subsys_initcall`, when the command line has `px30_dram_rate.boot_mhz=666` (set in `tools/build-recovery.sh`, so every slot built from this tree has it). At that point the display driver and the SDIO Wi-Fi have not started yet; both are reset and initialized after the switch (VOP reset at bind, panel reset GPIO, `dw_mmc` probe). A switch from user space after `/data` was mounted broke both on the first try (shifted image, Wi-Fi never came up) because the firmware is called without display synchronization (`lcdc_type` 0), while the vendor driver times the switch to the VOP. If the DRAM already runs at the requested rate (after `kexec` from a kernel that switched), the kernel only logs `px30-dram-rate: already at 666 MHz`. Each switch is logged in `dmesg` (`px30-dram-rate: 332 MHz -> 666 MHz`). The rate is never lowered again: there is no load-based scaling.

Tested on the development panel (2026-11-28): two boots through the loader (after the slot install and a plain `reboot` from 666 MHz) switched at 0.21 s, with Wi-Fi, display, GPU and kiosk up; a `kexec` from 666 MHz logs `already at 666 MHz`. The `vdd_log` rail is already in its 1.1–1.35 V range when the switch runs (no `vdd_log: Bringing …` line in `dmesg`), because the loader stage applies the vendor DT minimum of 1.1 V.

`/sys/module/px30_dram_rate/parameters/rate_mhz` still switches at runtime for tests; that switch is not synchronized to the display either.

Way back:

- The golden slot (built without this driver) never switches; after two failed boots the loader picks it.
- `kexec` with a command line without `px30_dram_rate.boot_mhz` (or with `=0`) stays at the loader's 332 MHz.
- A reset or reboot always returns to 332 MHz: the loader trains the DRAM again.

## Crash records

The kernel keeps its log in a RAM region that survives a panic reboot and a watchdog reset (pstore `ramoops`). The primary rootfs copies it to `/data` on the next boot.

- **Region:** the `ramoops@110000` node under `reserved-memory` in `kernel/dts/px30-itead-nspanel-pro.dts`.
  - It is 0xf0000 bytes below the memory node (0x200000), the same region as in the vendor Android device tree.
  - BL31, U-Boot and the loader leave it alone. The loader boots with the vendor DTB, whose `ramoops` node has no `reg`, so the loader kernel never binds it.
- **Layout:** ECC of 16 bytes per 128-byte block.
  - Two dmesg zones of 160 KiB (145604 usable bytes each) hold the oops and panic dumps of one boot. The dumps are deflated, so the whole 128 KiB kernel log fits in one zone.
  - The console log of the last boot gets 512 KiB.
  - `pmsg` (`/dev/pmsg0`) gets 128 KiB; nothing writes it yet.
  - The first version of PR #26 used the vendor sizes. There `pmsg-size` 0x50000 is rounded down to 0x40000, which left a single 0x30000 dmesg zone.
- **What the kernel writes:**
  - A dmesg dump on every oops and panic. Every boot starts again at zone 0, so a crash overwrites the dumps of an earlier crash that was not saved yet.
  - The console log, continuously. Each bind reads the previous console and pmsg contents and resets those zones.
- **Panics:** `/etc/sysctl.d/wallview-crash.conf` in the primary rootfs, applied by `S02sysctl`, sets `kernel.panic_on_oops`, `kernel.softlockup_panic` and `kernel.hardlockup_panic` to 1. `panic=5` then reboots.
  - `CONFIG_PANIC_ON_OOPS` and `CONFIG_BOOTPARAM_SOFTLOCKUP_PANIC`/`CONFIG_BOOTPARAM_HARDLOCKUP_PANIC` stay off on purpose. Golden, the rescue system and a rebuilt loader must not panic-loop: after two failed boots the loader always tries golden first, and only Loader mode would break such a loop.
  - Before `S02sysctl` runs, an oops does not panic, but it still writes a dmesg dump.
- **Detectors and timing:**
  - A soft lockup panics after 20 s.
  - Hard lockups use the buddy detector, because the PX30 has no pseudo-NMI. It detects after 12–24 s, then waits 10 s for a backtrace IPI, so the panic comes at 22–34 s. If the stuck CPU is the one feeding the 30 s hardware watchdog, the reset comes first and only the console record shows `Watchdog detected hard LOCKUP`. A lockup of all CPUs is caught only by the hardware watchdog.
  - The kernel only reports hung tasks (120 s); the health supervisor uses their counter (see [Unattended recovery](#unattended-recovery)). For unattended stress tests, run `sysctl kernel.hung_task_panic=1`.
  - Each panic reboot goes through the loader and counts as a boot try, outside the backoff of the health supervisor. Three boots in a row that panic before the boot counter is reset end in golden.
- **Saving:** `S06wallview-pstore` runs after `/data` is mounted.
  - It saves when there is a dmesg dump. It also saves when the previous console log does not end with `reboot: Restarting system`, `Power down`, `System halted` or `kexec_core: Starting new kernel`, or when it contains `HARDWARE PROTECTION` or `critical temperature reached` (thermal critical reboot or power-off).
  - It copies every record, gzipped, into `/data/wallview/pstore/<n>`, together with `saved-by-boot-id`, the id of the boot that saved it.
  - It keeps the newest 10 numbered directories and only then removes the dmesg dumps from pstore.
  - It saves at most once per boot (`/run/wallview/pstore-saved`), also with `wallview.test=1`, and logs one `pstore:` line to the kernel log. Without `/data` it logs that nothing was saved and keeps the dmesg dumps.
- **Reading:**
  - Saved records: `zcat /data/wallview/pstore/<n>/*.gz`. Live records are in `/sys/fs/pstore`.
  - Only `dmesg-*` may be deleted there. Deleting `console-ramoops-0` or `pmsg-ramoops-0` resets the live zone.
  - Each record ends with an ECC summary: `ECC: No errors detected`, or the number of corrected bytes.
- **Hints, not proof:**
  - A save without a dmesg dump only means that the console log ended without a clean line. Possible causes: a watchdog reset, `sysrq-b` (also the supervisor's deadman), a short power cut that left the region readable, or a clean reboot whose last line was lost.
  - A console log damaged by decay can hide its clean last line (BusyBox `grep` stops at a NUL byte), so it is saved as unclean.
  - Some boots count as clean without being clean: a reboot that printed `reboot: Restarting system` and then hung until the watchdog fired, or a kexec into a kernel that died before binding ramoops.
  - After a layout change, the first boot reads the old contents through the new zones and logs header ECC errors. It may save one meaningless directory.
- **Limit:** golden and the rescue system, when built with this device tree, bind ramoops too and reset the console zone, but they save nothing to `/data` (the initramfs has no pstore step and does not mount pstore). So after two failed primary boots that end in golden, the console of the last failed boot is not stored anywhere: it is readable only in golden's running kernel (not after a power cut), as `console-ramoops-0` after `mount -t pstore pstore /sys/fs/pstore`, until golden reboots; then golden's own console replaces it ([recovery: boot loop](recovery.md#boot-loop), step 2). On the A/B layout, a golden repair that succeeds reboots once the repair has finished and golden's 60 s log is saved (about a minute after golden starts, `save_log full t60 3` in `initramfs/init`; `ab_golden` in `initramfs/ab.sh` gives the repair at most 300 s and waits at most 90 s for the log), so the copy is there for about a minute when the repair is quick, or for as long as golden stays in the rescue system; with `wallview.test=1` golden does not reboot. From the code and the ramoops behaviour above, not tried on the panel. The dmesg dumps survive until the next crash.
- **Way back:** remove `etc/sysctl.d/wallview-crash.conf`, or run `sysctl -w kernel.panic_on_oops=0 kernel.softlockup_panic=0 kernel.hardlockup_panic=0` at run time. To turn the records off, drop the DT node.

## Building and installing a full slot

The install commands below (`install-panel.sh <ip> primary`, `install-panel.sh <ip> golden`, `wallview-boot promote`) are for the legacy layout only; they would bypass the state record, and nothing in the tools refuses them on an A/B panel yet (#237 covers `install-panel.sh <ip> primary` and `wallview-boot promote`). On the A/B layout updates are RAUC bundles installed through the update entity ([OTA](ota.md)), and `golden` is written only by `wallview-state write-golden`.

```
limactl shell wallview -- bash ~/WallView/tools/build-recovery.sh
limactl shell wallview -- bash ~/WallView/tools/build-slot.sh
IMAGE=~/WallView/out/wallview-primary.img ~/WallView/tools/install-panel.sh <panel-ip> primary
```

then `reboot -f` on the panel (from a running Buildroot system the script goes through `golden` and reboots by itself, see the bring-up guide), check, and `wallview-boot promote` (copies only the boot image to `golden`, which therefore stays a rescue system).

With the root file system from CI (GitHub Actions, artifact `wallview-rootfs`; runs of `main` come from the workflow "WallView OS bundle", `.github/workflows/bundle.yml`, which calls `rootfs.yml` and `boot-image.yml` and also uploads the signed bundle as `wallview-bundle`) instead of a local Buildroot build:

```
gh run download -R bzumik1/wallview <run-id> -n wallview-rootfs -D ~/WallView/out/ci
limactl shell wallview -- env ROOTFS=$HOME/WallView/out/ci/rootfs.erofs DEV_FILES=1 bash ~/WallView/tools/build-slot.sh
```

Take `<run-id>` from a "WallView OS bundle" run (`gh run list -R bzumik1/wallview -w bundle.yml`); the same run holds `wallview-boot-image` and `wallview-bundle` (`-n wallview-bundle`: the `.raucb`, `SHA256SUMS`, `manifest.raucm` and `rauc-info.json`).

`build-slot.sh` refuses a slot whose root file system has no `/etc/wpa_supplicant.conf` or no `/root/.ssh/authorized_keys` (a development panel would come up without Wi-Fi and SSH, as on 2026-11-30); `NO_DEV_FILES=1` builds it anyway, for a panel that is set up with Improv.

CI caches, so only the first build per configuration takes hours:

| Cache | Key | Content |
|---|---|---|
| downloads + ccache | full builds only (output cache miss), restored from the newest | `br-dl`, `.buildroot-ccache` |
| Buildroot output | Buildroot version + hash of `configs/`, `Config.in`, `external.mk`, `external.desc` | `host/`, `target/`, `staging`, `.config`, and from `build/` only the stamp and file-list files (sources and objects are deleted before saving) |
| Rust | `Cargo.lock` + agent sources | cargo registry and `agent-target` |

With a hit on the output cache, all stamps are touched with one common timestamp (the fresh Buildroot clone has newer files; with different times a `.stamp_installed` older than its `.stamp_built` would start an install from the pruned build directory) and `make` only runs the finalize step: overlay, `post-build.sh` (agent), locales and the EROFS image. A change in the defconfig or the external tree is a miss and a full build (helped by ccache). Removing a file from the overlay does not remove it from a cached `target/`; for that, or if a cached build misbehaves, raise `v1` in the cache key in `.github/workflows/rootfs.yml`.

The CI image contains neither Wi-Fi credentials nor SSH keys. `DEV_FILES=1` unpacks it, adds `/etc/wpa_supplicant.conf` and `/root/.ssh/authorized_keys` from `local/` and packs it again (LZ4HC, same as Buildroot), so a development panel stays reachable. Without it the panel starts Improv and has no SSH access.

The boot image is built in CI too (`.github/workflows/boot-image.yml`, called by "WallView OS bundle" on `main`, run by itself on pull requests; artifact `wallview-boot-image`: boot image, `Image`, DTB, initramfs, command line and kernel configuration), on every change to the kernel, the initramfs or the build scripts (the run that builds both images also builds the bundle):
- The kernel is the kernel.org tarball 6.18.63 and the Wi-Fi firmware `rtw88/rtw8723d_fw.bin` comes from linux-firmware tag 20251111, both checked against the SHA-256 in the workflow.
- The programs in the initramfs come from Buildroot 2026.02.3 (`buildroot/configs/wallview_initramfs_defconfig`): a static BusyBox (the default Buildroot configuration plus `telnetd` and `STATIC`, `board/wallview/initramfs/busybox.fragment`), `aplay`, `amixer` and `arecord` with the ALSA configuration, `wpa_supplicant` and `wpa_cli`, `dropbear` and `kexec`, with the glibc of the Arm toolchain. `board/wallview/initramfs/post-build.sh` removes the toolchain's `libstdc++`, `libgfortran` and `libgomp`, which nothing in the initramfs uses, and fails if any program needs a shared library that is not there. It also removes Buildroot defaults that would change the boot: `/etc/wpa_supplicant.conf` (it joins any open network, so a rescue system without credentials would start Wi-Fi and reboot every 10 minutes for lack of a DHCP script), the link `/etc/dropbear` to the non-existent `/var/run/dropbear` (replaced by a directory, so `dropbear -R` can store its host keys), `ld.so.cache`, `issue`, `linuxrc` and `/etc/network`. `wpa_supplicant` uses its internal TLS, so the rescue system connects to WPA2-PSK networks, not to WPA3-only ones; `dropbear` does no reverse DNS lookup on login. CI caches the resulting `rootfs.tar` by the hash of that configuration; a full build takes a few minutes.
- The build runs `tools/build-recovery.sh` on an Ubuntu 24.04 arm64 runner, the same distribution as the build VM, with `INITRAMFS_BASE` set to that tar: the initramfs is the Buildroot tree plus `init`, `wallview-boot`, the splash, the DTB and the firmware. Without `INITRAMFS_BASE` (local builds so far) it copies the binaries and their libraries from the build host as before; with Buildroot the programs are always there, including `wpa_supplicant`, `dropbear` and `kexec`, which the host path copies only together with `local/wifi`. `RTW88_FIRMWARE` sets the path of the Wi-Fi firmware, which is included whenever the file exists, not only together with `local/wifi`; the build fails if the file is missing while `RTW88_FIRMWARE` was given or `local/wifi` exists.
- `tools/check-initramfs.sh` checks the initramfs: the files above, a statically linked BusyBox, every BusyBox applet that `init`, `wallview-boot` and `udhcpc.script` call, `/etc/dropbear` as a directory, no `/etc/wpa_supplicant.conf` other than a WallView one, and no dangling symbolic link. CI also runs the loader test a second time with the BusyBox from the initramfs, which exercises its `od`, `dd`, `head` and `cpio` with the loader's arguments.
- `tools/test-loader-abi.sh` then runs `load_image` of the loader installed in `recovery` (commit `402160a`) against the image with `kexec` stubbed. It checks that the loader accepts the image, takes the DTB from its ramdisk, passes exactly the built command line plus `wallview.slot=primary`, finds an uncompressed arm64 `Image`, that the command line fits the header and sets `watchdog.open_timeout` and `dw_wdt.start_at_boot=1`, and that the image fits the 64 MiB boot area of a slot. It cannot see differences of the BusyBox binary (it uses the runner's `busybox-static`, not the one frozen in `recovery`) or what the real `kexec -l` would reject.

`build-recovery.sh` finds the repository from its own location. Run from a worktree, it therefore uses that worktree's `local/`, which usually does not exist, and writes to the worktree's `out/`; it prints at the end which `local/` files it included. `tools/build-slot.sh` does the same; to use the main checkout's `out/` and `local/` from a worktree, run it with `WALLVIEW=<main checkout>`. Without Wi-Fi and SSH files it refuses to build unless `NO_DEV_FILES=1` is set.

The CI boot image has no `local/` files: no Wi-Fi credentials, no SSH key, and no Bluetooth firmware (`rtl_bt`), which comes from the vendor partition and is not published, so Bluetooth does not work with it yet (OTA design, #54). It is for checking builds, not for installing. Its files are not byte-reproducible yet (file order and times in the initramfs; the splash is compiled with the runner's compiler); the artifact carries `SHA256SUMS` and the commit.

The Buildroot initramfs base can be built in the VM too (inside `limactl shell wallview`), in its own output directory, and passed to the build:

```
make -C ~/src/buildroot O=$HOME/build/br-initramfs BR2_EXTERNAL=<checkout>/buildroot wallview_initramfs_defconfig
make -C ~/src/buildroot O=$HOME/build/br-initramfs
INITRAMFS_BASE=$HOME/build/br-initramfs/images/rootfs.tar bash <checkout>/tools/build-recovery.sh
```

A kernel tree that is reused across builds keeps options from earlier builds in its `.config`, because the build script only merges `kernel/config/*.config` into it. CI starts from `defconfig` every time. The kernel installed on 2026-12-01 was built in the shared tree and differs from a fresh build only by the panic-on-oops, lockup and hung-task options of the first version of PR #26. With PR #26 merged, the lockup and hung-task detectors are in `main`. The panic options come from `/etc/sysctl.d` instead (see [Crash records](#crash-records)), and the fragment explicitly unsets the Kconfig ones, so a reused tree drops them at its next build.

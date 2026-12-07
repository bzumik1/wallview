# Upstream register

Every change WallView carries against an upstream project, and every upstream bug we found. State of 2026-12-05. A PR that adds, changes or drops a patch against an upstream project, or finds an upstream bug, updates this file.

Status values:

- **not sent**: a candidate; the repository has no record of a submission.
- **sent**: with a link.
- **merged**: with a link or commit.
- **not for upstream**: with the reason.

Only the Home Assistant intents bug report has been sent upstream, as far as the repository records. Whether newer upstream versions already contain an equivalent change has not been checked for any entry (unknown). Sending anything upstream needs Jakub.

## Closest to submittable

| Change | Why it is close | Main gap |
|---|---|---|
| Linux `0003` (btrtl quirk) | 5 lines, failure and cause in the commit message of 4301020 | mail-format patch with Signed-off-by |
| Linux `0006` (TSADC auto mode before reset) | 2 lines, root cause and before/after counts on the panel | mail-format patch with Signed-off-by, `Fixes:` tag |
| Linux `0004` (hynitron acknowledge failed reads) | 1 line | evidence of the effect on hardware |
| WebKit `0001`, `0003` | self-contained, with commit messages and measurements | rebase on WebKit main, tests in the WebKit tree |

## Common gaps

- Linux patches: plain diffs without a mail header, commit message or `Signed-off-by` inside the file; written against 6.18 stable (6.18.63); no recorded `checkpatch.pl` or `dtbs_check` run; not rebased on the subsystem trees.
- WebKit patches: written against WPE WebKit 2.50.5; headers say `From: WallView`, `Upstream: not submitted yet` (Buildroot's trailer), no `Signed-off-by`; not rebased on WebKit main.
- U-Boot patches: plain diffs without a mail header or `Signed-off-by`.

## Linux kernel

All in `kernel/patches/` on `main` unless a PR is named.

| Patch | What it does | Status | Missing before submission |
|---|---|---|---|
| `0001-drm-panel-add-itead-nspanel-pro.patch` | New DRM panel driver for the 480×480 ST7701S DSI panel (`itead,nspanel-pro-panel`). | not sent | DT binding (the patch has none); whether it belongs in the existing ST7701 driver instead is unknown; common gaps |
| `0002-input-hynitron-cstxxx-add-cst226se.patch` | Adds `hynitron,cst226se` to `hynitron_cstxxx` and the binding; skips the bootloader check the chip does not answer ([test log](test-log.md)). | not sent | split binding and driver; commit message; common gaps |
| `0003-bluetooth-btrtl-rtl8723ds-broken-ext-features-page-2.patch` | Marks extended features page 2 as broken on the RTL8723DS; without it `hci0` never powered on. | not sent | common gaps |
| `0004-input-hynitron-cstxxx-ack-failed-reads.patch` | Acknowledges a touch read whose check bytes fail, as the vendor driver does. | not sent | observed effect on hardware (unknown); common gaps |
| `0005-soc-rockchip-px30-dram-rate.patch` | Switches the PX30 DRAM to 666 MHz at boot through the vendor BL31 calls; module parameters as interface. Tested on the panel ([DRAM rate](wallview-os.md#dram-rate)). | not sent | depends on closed vendor firmware and a timing table from the vendor DT; no standard kernel interface; switch is not synchronized with the display; common gaps |
| `0006-thermal-rockchip-stop-auto-mode-before-reset.patch` | Stops TSADC auto mode before the controller reset in probe, so the ADC does not freeze after a boot through the vendor loader ([thermal protection](wallview-os.md#thermal-protection), [test log](test-log.md)). | not sent | reproducer on another board (unknown); common gaps |
| `0007-thermal-rockchip-detect-and-restart-stuck-adc.patch` | Checks the TSADC every second, restarts a stuck one, limits the CPU and fails temperature reads meanwhile. Tested with injected faults. | not sent | depends on `0006`; split; `safe_khz` module parameter and the CPU limit are our policy; per-SoC `adc_status` support beyond the PX30 unknown; common gaps |
| `0008-drm-panel-itead-nspanel-pro-add-90-hz-mode.patch` | Second panel mode, 90 Hz, preferred with `refresh_hz=90`. Trial in [display refresh](display-refresh.md). | not sent | depends on `0001`; the module parameter; image retention check not run |
| `0009-watchdog-dw-wdt-start-at-boot.patch` | `dw_wdt.start_at_boot=1` starts the watchdog at probe. Used on the panel. | not sent | documentation of the parameter; whether a module parameter is the right interface is unknown; common gaps |
| `0010-asoc-rk817-mic-boost-control.patch` (#164) | Replaces the DAPM supplies that forced the microphone boost (`AMIC_CFG0` bits 3:2 to maximum whenever capture ran; the right-channel supplies wrongly used bit 3, the left field) by a "Mic Boost Capture Volume" control over both boost fields; probe sets the left boost to maximum, so capture runs with the same boost as before (bits 3:2 now set from probe, idle 0xfc instead of 0xf0). On this board the codec ADC carries the speaker loopback, which the forced boost clipped; the boot scripts set the boost to 0. Panel check passed (#168): `AMIC_CFG0` 0x80 during capture, the loopback no longer clips. Mainline has no support for the BSP's `pdmdata-out-enable` and `adc-for-loopback`. | not sent | a TLV: measured steps +12.2, +8.1 and +8.7 dB (0 / 12 / 20 / 29 dB, one level, one panel, #168), to confirm with the RK817 datasheet; move the `RK817_MIC_BOOST_*` defines to `include/linux/mfd/rk808.h`; a `Fixes:` tag, maybe a separate patch, for the R1/R2 switches writing bit 3; a source for "bits 1:0 = right boost"; the boost is now written once at probe instead of on every capture, and the driver has no resume handler, so a board whose codec loses its registers in suspend loses the boost; common gaps |
| `0006-input-hynitron-cstxxx-keep-contact-across-unpressed-reports.patch` (draft PR #22) | Keeps a contact over up to two unpressed reads (110 ms limit) against the controller's false lifts ([PR #22](https://github.com/bzumik1/wallview/pull/22)). | not sent | not on `main`; number clashes with `0006` on `main`; depends on `0004`; panel trial of this patch unknown; whether other firmware versions need it is unknown; common gaps |

### Kernel changes without a patch file

Applied by `tools/build-recovery.sh` to the kernel tree.

| Source | What it does | Status | Missing |
|---|---|---|---|
| `kernel/dts/px30-itead-nspanel-pro.dts` (copied in, with a `Makefile` line) | Board device tree for the NSPanel Pro. | not sent | a patch with the board binding entry; bindings for `0001` and `0002` first; `dtbs_check`; Signed-off-by |
| `pdm@ff0a0000` node in `kernel/dts/px30-itead-nspanel-pro.dts` (#164) | The PX30 PDM controller, missing from mainline `px30.dtsi` although `rockchip_pdm.c` supports `rockchip,px30-pdm`; clocks, reset and DMA request as in the Rockchip BSP `px30.dtsi`. | not sent | belongs in `px30.dtsi` as a disabled node; the binding requires `interrupts`, and the PDM interrupt number is not in the BSP or vendor DT (from the PX30 TRM); `dtbs_check` |
| `kernel/logo/logo_wallview_clut224.ppm` (replaces `logo_linux_clut224.ppm`) | WallView boot logo. | not for upstream: our branding | |
| `kernel/config/*.config` (merged over `defconfig`) | Our kernel configuration. | not for upstream: product configuration | |

## U-Boot (draft PR #135)

Against U-Boot v2026.10, applied by `tools/build-bootloader.sh`. PR #135 states that nothing had run on a panel when it was described; later runs are tracked in #133.

| Path in `bootloader/u-boot/` | What it does | Status | Missing |
|---|---|---|---|
| `patches/0001-board-itead-nspanel-pro-86.patch` | NSPanel Pro 86 board: Kconfig target, board code (OP-TEE memory hole), environment with our boot logic; keeps the Linux image header out of TPL/SPL (`start.S`). | not sent | split the `start.S` fix from the board; replace the WallView-specific environment; hardware test; Signed-off-by |
| `patches/0002-board-itead-nspanel-pro-86-boot-key-escape.patch` | Weak `board_brom_dnl_key_pressed()` hook; the board reads the BOOT key from the SARADC and returns to BootROM download mode. | not sent | hardware test; split generic hook and board code; raw register access; Signed-off-by |
| `patches/0003-rockchip-failures-enter-download-mode.patch` | TPL and SPL failures enter BootROM download mode instead of hanging. | not sent | hardware test; changes generic `common/spl` for every board with the BootROM helper, so it likely needs an option; Signed-off-by |
| `configs/nspanel-pro-86_defconfig`, `dts/px30-itead-nspanel-pro-u-boot.dtsi`, our kernel DTS | Board configuration and device tree. | not sent | goes with the board patch; DTS upstream in Linux first |
| `fragments/*.config` | Trial builds (kexec, SPL eMMC test). | not for upstream: test configuration | |

TF-A v2.15.0 is built for `PLAT=px30` without changes.

## WebKit (WPE)

`0001`–`0003` are in `buildroot/patches/wpewebkit/` on `main`.

| Patch | Where | What it does | Status | Missing |
|---|---|---|---|---|
| `0001-style-compare-custom-property-pointers-first` | `main` | Compares custom property values by pointer before the deep comparison. | not sent | measurement after the change (unknown); common gaps |
| `0002-eventhandler-no-hit-test-for-captured-touch-moves` | `main` | No hit test on touch moves of a captured pointer, under `PLATFORM(WPE)`. | not sent | behaviour tests against the pointer events specification; measurement after the change (unknown); common gaps |
| `0003-jsc-clone-cacheable-dictionary-objects` | `main` | `objectCloneFast` also clones cacheable dictionaries; 2.15 → 0.59 ms ([performance](performance.md)). | not sent | the differential test is not in the repository; common gaps |
| `0004-scrolling-commit-layer-positions-on-every-refresh` | closed PR #9 | Scrolling thread commits layer positions on every refresh. | not sent | not carried (see below); worse without `0005` |
| `0005-realtime-compositor-painting-and-vblank-threads` | closed PR #9 | Compositor, painting and vblank threads real-time. | not sent | not carried; scheduling policy fit for upstream unknown |
| `0006-compositor-do-not-wait-for-unfinished-tiles` | closed PR #9 | Compositor does not wait for unfinished tiles. | not sent | not carried; tests |
| `0007-displaylink-full-speed-clients-without-observer` | closed PR #9 | Display link serves full-speed clients without observers. | not sent | not carried; needs `0004` |
| `0008-svg-stroke-dash-change-repaints-circles-without-layout` | draft PR #11 | A dash change repaints SVG circles and ellipses without layout (#10). Measured in a container: about −14 % spinner main-thread time. | not sent | measurement on the panel; WebKit tests; common gaps |
| `0009-eventdispatcher-touch-drags-scroll-on-scrolling-thread` | closed PR #9 | Touch drags scroll on the scrolling thread even in synchronous wheel regions. | not sent | not carried; changes event semantics, needs discussion and tests |
| `0010-webpageproxy-coalesce-touch-moves` | closed PR #9 | Coalesces touch moves while the page has not answered. | not sent | not carried; did not help frames, effect on page latency not measured |

PR #9 was closed because WebKit became the conservative fallback engine; its patches stay on branch `t3-mac/webkit-scroll-frames` with the method and numbers in that branch's `docs/performance.md`.

## cage

`buildroot/patches/cage/`, against cage 0.2.1.

| Patch | What it does | Status |
|---|---|---|
| `0001-Stack-the-panel-UI-above-every-other-client` | The client with uid `CAGE_UI_UID` is stacked above all others. | not for upstream: `Upstream: N/A WallView specific` in the patch |
| `0002-Offer-other-clients-only-the-globals-the-browser-needs` | Other clients see only an allowlist of Wayland globals. | not for upstream: same header |

[Panel UI](panel-ui.md) plans a further cage change for the display hand-over; it has no patch yet.

## Buildroot

| Source | What it does | Status | Missing |
|---|---|---|---|
| `buildroot/external.mk`: `ENABLE_WPE_PLATFORM*` options and `WPEWEBKIT_TARGET_CONFIGURE` dependencies | Builds WPE WebKit with the WPEPlatform DRM backend. | not sent | a Buildroot option and patch; dependencies include `xkeyboard-config`, without which the browser crashed at start ([performance](performance.md)), today selected in our defconfig; Signed-off-by |
| `buildroot/external.mk`: `-mno-outline-atomics` | Faster atomics on the Cortex-A35. | not for upstream: tuning for our CPU | |
| `buildroot/board/wallview/*.fragment`, `post-build.sh`, `inittab-arm.sh` | BusyBox options and root file system changes. | not for upstream: product configuration | |

## Other upstream projects

| Project | Source | What it is | Status | Missing |
|---|---|---|---|---|
| Nabu Casa `silabs-firmware-builder` (pinned in `.github/workflows/radio-firmware.yml`) | `radio-firmware/manifests/*.yaml` | Board manifests for the panel's EFR32MG21: Zigbee coordinator, router, OpenThread RCP. The SDK patches they list are the builder's, not files of ours. | not sent | whether the builder takes third-party boards is unknown; test evidence for the router image unknown |

Debian packages in the Chromium tree (`tools/build-chromium-root.sh`) are assembled without patches.

## Upstream bugs and gaps without a patch

| Project | Finding | Status | Missing |
|---|---|---|---|
| Mesa (25.0.7, Debian) with Chromium's GPU sandbox | The `disk$` shader cache queue starts threads before the sandbox, which is fatal with `--gpu-sandbox-failures-fatal=yes`; with the cache disabled, `disk_cache_set_callbacks()` still starts the queue and its `sched_setscheduler(SCHED_BATCH)` is killed by Chromium's GPU seccomp policy. [Diagnosis](https://github.com/bzumik1/wallview/issues/60#issuecomment-7434581416). | not sent. Worked around in our code since PR #148: `MESA_SHADER_CACHE_DISABLE=true` and the preload shim `buildroot/board/wallview/kiosk/wallview-kiosk-preload.c`, which ignores `pthread_setschedparam(SCHED_BATCH, 0)`; not a patch against Mesa or Chromium. Panel trial passed 2026-12-05 ([Chromium](chromium.md)) | check current Mesa and Chromium; whether Mesa or Chromium should change; minimal reproducer; upstream patch |
| U-Boot, PX30 SDRAM (source reading, [DRAM at 666 MHz](dram-666-open.md)) | `sdram_px30.c` retries gate training without limit; `tpl.c` calls `hang()` on an error. | not sent | patch; `0003` of PR #135 does not cap the retries |
| Linux `rtw88_8723ds` | Once, a `kexec`ed kernel had no Wi-Fi: `failed to dump efuse logical map`. Worked around in the initramfs with an SDIO power cycle ([test log](test-log.md)). | not sent | root cause unknown; reproducer; check a current kernel |
| Home Assistant ESPHome integration (2026.11.3) | `media_player.py` maps only the media player states idle, playing and paused; a device that reports `MediaPlayerState.ANNOUNCING` (4, in the ESPHome API) raises `KeyError` in the state update (seen on the panel 2026-12-05, #41). Worked around in our agent since PR #154: announcements are reported as `playing`. | not sent | check current Home Assistant; whether the API state should be mapped or never sent |
| Home Assistant intents (`cs`, Home Assistant 2026.11.3, unchanged in 2026.12.0) | `HassBroadcast` sentence `<oznam> [<vsude>] [že] {message}` with `oznam: (oznam\|řekni)` matches any sentence that starts with „řekni“: „řekni mi kdy přijde úterní dodávka“ became a broadcast of „mi kdy přijde úterní dodávka“ (checked with the `conversation/agent/homeassistant/debug` WebSocket command). With "Prefer handling commands locally" on, such questions never reach the LLM agent; Home Assistant answers „Hotovo“ and broadcasts the text to the other satellites. | sent: [OHF-Voice/intents#4420](https://github.com/OHF-Voice/intents/issues/4420) | upstream fix |
| Linux `stk3310` | Chip id `0x5f` is unknown to the driver (register map works); the default gain and integration time read 0 indoors. | not sent | patch for the id; part identification |
| Cog | The DRM `modeset` renderer crashed (SIGSEGV) loading Home Assistant on 2026-11-26; we use `gles`. | not sent | backtrace, version, check a current release; cause unknown |
| Home Assistant frontend | The loading spinner animates an SVG stroke dash forever, costing a frame's layout (#10). We fix the engine instead (WebKit `0008`). | not sent | whether the frontend should change is not decided |
| Linux `dw-mipi-dsi` | No interrupt handler, so link errors are never reported ([display refresh](display-refresh.md)). A gap, not a confirmed bug. | not sent | patch |
| Linux and TF-A, PX30 DRAM frequency scaling | Neither has it ([DRAM at 666 MHz](dram-666-open.md)). A missing feature. | not sent | open implementation; a 666 MHz table for the U-Boot TPL is planned in #133 |
| Home Assistant ESPHome integration (2026.12.0) | A device with the voice assistant `SPEAKER` feature gets its WAV TTS options only when a run starts, so announcement text before the first run comes in the TTS engine's default format, MP3 for most engines (#192). Only native API clients other than ESPHome firmware have both features. Our agent decodes MP3 since PR #196. | not sent | [proposed patch](#home-assistant-esphome-speaker-tts-options-at-setup-192); check current Home Assistant; an upstream test |


### Home Assistant ESPHome: speaker TTS options at setup (#192)

Checked against core 2026.12.0, `homeassistant/components/esphome/assist_satellite.py`.

- **Problem.** `handle_pipeline_start` sets `_attr_tts_options` to WAV, 16 kHz, mono, 16-bit for a device with `VoiceAssistantFeature.SPEAKER`. `async_added_to_hass` sets TTS options only for a device without `SPEAKER`, through `_update_tts_format()`. So after setup, and until the first pipeline run, a speaker device has `tts_options` `None`. `AssistSatelliteEntity._resolve_announcement_media_id` (`assist_satellite/entity.py`) synthesises an announcement's text with those options, so the text comes in the TTS engine's default format: MP3 for Home Assistant Cloud, Google Cloud and ElevenLabs. Media files and the pre-announce sound go through the ffmpeg proxy in the announcement format, but TTS media does not. A device that plays only WAV, like our panel before PR #196, plays the announcement text only after a run. ESPHome firmware itself cannot have both features: its `voice_assistant` makes `speaker` and `media_player` exclusive, and it announces `ANNOUNCE` only with a media player (`esphome/components/voice_assistant`, `dev` branch). So only other clients of the native API, like our agent, are affected, and upstream may see the combination as unsupported.
- **Fix.** Set the same options at setup as at the start of a run, from one helper. The diff below omits the hunk line numbers:

```diff
--- a/homeassistant/components/esphome/assist_satellite.py
+++ b/homeassistant/components/esphome/assist_satellite.py
@@ async def async_added_to_hass(self) -> None:
-        if not (feature_flags & VoiceAssistantFeature.SPEAKER):
-            # Will use media player for TTS/announcements
-            self._update_tts_format()
+        self._update_tts_options(feature_flags)
@@ async def handle_pipeline_start(
-        if feature_flags & VoiceAssistantFeature.SPEAKER:
-            # Stream WAV audio
-            self._attr_tts_options = {
-                TextToSpeechCommonOption.PREFERRED_FORMAT: "wav",
-                TextToSpeechCommonOption.PREFERRED_SAMPLE_RATE: 16000,
-                TextToSpeechCommonOption.PREFERRED_SAMPLE_CHANNELS: 1,
-                TextToSpeechCommonOption.PREFERRED_SAMPLE_BYTES: 2,
-            }
-        else:
-            # ANNOUNCEMENT format from media player
-            self._update_tts_format()
+        self._update_tts_options(feature_flags)
@@
+    def _update_tts_options(self, feature_flags: int) -> None:
+        """Set the TTS options for the device's audio output."""
+        if feature_flags & VoiceAssistantFeature.SPEAKER:
+            self._attr_tts_options = {
+                TextToSpeechCommonOption.PREFERRED_FORMAT: "wav",
+                TextToSpeechCommonOption.PREFERRED_SAMPLE_RATE: 16000,
+                TextToSpeechCommonOption.PREFERRED_SAMPLE_CHANNELS: 1,
+                TextToSpeechCommonOption.PREFERRED_SAMPLE_BYTES: 2,
+            }
+        else:
+            self._update_tts_format()
+
     def _update_tts_format(self) -> None:
```

- **Why this way.** The options a run uses do not change between runs, so setting them at setup changes nothing for runs. It only fills the gap before the first run, and announcements then get the format the device plays. A device without `SPEAKER` behaves as before.
- **Missing before sending.**
  - Check the current `dev` branch.
  - Add a test in `tests/components/esphome/test_assist_satellite.py`: after setup of a device with `SPEAKER`, `tts_options` are the WAV options, and an announcement's TTS stream is created with them.
  - Explain why a non-ESPHome client announces `SPEAKER` with `ANNOUNCE`, since no ESPHome firmware does.
  - Jakub's decision to send it.

## Not upstream projects

- Touch controller firmware changes and `tools/touchfw/snapfix/` (draft PR #24): they change the vendor's closed firmware and our own `wallview-touch`.
- `reference/vendor/`: decompiled vendor device tree; a hardware reference, and compiled unchanged into the `RSCE` resource of our boot images for the vendor U-Boot (`reference/vendor/README.md`).

# Kiosk performance

Goal: the unmodified Home Assistant dashboard at a locked 60 FPS on the NSPanel Pro 86 (PX30). Only the panel may change (kernel, engine, build, launcher, OS settings); the page is shown exactly as Home Assistant serves it. This file records how we measure, what we found and what was tried, so the work can be repeated.

## Test setup

- Test Home Assistant: 1888 entities, about 6.7 websocket messages per second (mostly power meters of ESPHome switches updating every second), a dashboard of sections views: overview (badges, map card, history graphs, picture-entity card of an unavailable camera that shows a spinner forever), lights, climate (33 cards incl. history graphs), presence, battery, media, settings.
- Test browser on the panel without the kiosk script: `/tmp/kt.sh` (recreated after every reboot, see "Tools") starts Cog with `WEBKIT_INSPECTOR_HTTP_SERVER=0.0.0.0:9222`, settings from `/tmp/kt.env` (`SCALE`, `RENDERER`, `URL`, `COG_EXTRA`). It waits until the old Cog has exited; starting while the old one still holds DRM master gives `Cannot set mode (Permission denied)` and no frames at all.
- Each browser that pairs gets a new token and the integration revokes the panel's previous one, so switching between test browsers needs "Sign in again" (ESPHome button) and the new code from `/data/wallview/pairing` in the start URL.

## Tools

In `tools/perf/`, run on the Mac with Node 26 (global WebSocket):

| Tool | Purpose |
|---|---|
| `wkbench.mjs host:port "<async js function>"` | evaluate a function in the page through the WebKit remote inspector (`/socket/1/1/WebPage`, messages wrapped in `Target.sendMessageToTarget`) and print its JSON result |
| `wkprofile.mjs` | Timeline recording while a function runs; needs `Page.enable` first, otherwise all timestamps are 0 |
| `wksample.mjs host:port seconds` | ScriptProfiler sampling, top JS functions |
| `wkshot.mjs host:port out.png` | screenshot through `Page.snapshotRect` (the framebuffer `/dev/fb0` only shows the console under Cog) |
| `layers.mjs` | LayerTree: number of compositing layers and their reasons |
| `cdpeval.mjs port "<async js function>"`, `cdpscroll.mjs` | the same for Chromium over the DevTools protocol (port forwarded with `ssh -L`) |
| `cdptrace.mjs port [seconds] [trace.json] ["<async js function>"]` | Chromium trace (`devtools.timeline`, `cc`, `viz`, `input`, `v8`, `blink.user_timing`, `toplevel`) for the given seconds while an optional function runs or a gesture is replayed; everything except the viz draws is taken from the page's renderer process only (`rendererPid`, the main frame's process in `TracingStartedInBrowser`, else the process of the marks), and `dataLossOccurred: true` means the trace buffer overflowed and the numbers are incomplete; prints renderer main-thread tasks (busy time, p95, longest, over 16.7 and 50 ms) and time per thread for raster, paint, layout, style, layerize, commit, script, GC and viz draws, where nested events of a group on one thread count once; for each User Timing mark (`performance.mark`; the browser's own page-load and paint timing marks such as `fetchStart` or `domInteractive` and `performance.measure` spans are not marks and are listed by name in `ignoredMarks`) the time to the next renderer commit, to the activation of that tree on the compositor (its raster done) and to the viz draw after the next compositor frame, so the draw counted is one that contains the change, and from the mark to the next mark (`windowMs`, the last mark to the end of the trace) the `RasterTask` count and the renderer main-thread busy time (`mainBusyMs`); `Display::DrawAndSwap` ends before the picture is on the glass (cage latches it at the next vblank), so cross-check with `firstAfterUpMs` from an untraced `touchtest.py … tap` run; the full trace is written for chrome://tracing or Perfetto. Tracing these categories is heavy on a Cortex-A35: never judge frame budgets from a traced run (use `flipmon`), and with GPU raster count `RasterTask` events rather than trusting their duration, which leaves out the GPU process |
| `cdplayers.mjs port [seconds]` | Chromium layer tree: layers, which draw content, area in screens, compositing reasons and scroll rects per layer; with seconds it waits (replay a gesture meanwhile) and lists the layers repainted meanwhile (`LayerTree.layerPainted` events and the change in paint count). A scroller that is not composited re-rasters without any repaint, so check that the scroller has its own scrolling-contents layer in the list and count `RasterTask` events per swipe with `cdptrace.mjs`; `areaScreens` is relative to the viewport layer, because layer sizes come in device pixels or CSS pixels depending on how the scale is set |
| page probes `idle.js`, `scroll.js`, `allviews.js` | rAF frame intervals at rest; programmatic `scrollTop` per frame; every view in turn |
| `perf` (built from the kernel tree, static) | `perf record -e cpu-clock -F 499 -g -t <tid>` or `-a`; symbols from the CI `webkit-symbols` artifact, symbolised with `nm` (`tools/perf/symbolize.py`) because `perf report --symfs` does not use the library (it has no build ID) |

| `flipmon.c` | DRM client on `/dev/dri/card0` (no master needed, `DRM_CLIENT_CAP_UNIVERSAL_PLANES`): waits for every vblank and checks whether any plane except cursor planes shows a new framebuffer (on 2026-11-27 cage showed Chromium's buffers on a different plane than the primary one WebKit uses); prints flips per run, its own sampling faults (`skippedVblanks`: vblanks it slept through; `lateSamples`: planes read more than 2 ms after the vblank, when the compositor may already have committed the next buffer) and a histogram of gaps between new frames. With `FLIPMON_TIMES=1` it writes `flip <time> plane <id>`, `skip <time> <count>` and `late <time> <ms>` lines to stderr; `touchtest.py` reports them per swipe as `samplingFaults`, and swipes with any should be repeated. This is what reaches the display, independent of the engine |
| `touchplay.c` | virtual multitouch screen through uinput (kernel `CONFIG_INPUT_UINPUT=y`), replays gestures the same way every time, in physical pixels and on a fixed schedule (absolute 8 ms steps): `scroll [x [distance [duration_ms]]]` (vertical swipes, default x=240, 280 px in 250 ms), `tap [x y [hold_ms]]` (default hold 30 ms), `hswipe [y [distance [duration_ms]]]` (left, then right, for horizontal paging), `arc [cx cy r [sweep_deg [duration_ms]]]` (a drag along the top of a circle and back, for a circular dimmer); the second argument is the number of repetitions |

Build both with the Buildroot cross compiler (`touchplay` needs `-lm`), e.g. `host/bin/aarch64-none-linux-gnu-gcc -O2 -o flipmon tools/perf/flipmon.c $(pkg-config --cflags --libs libdrm)` with `PKG_CONFIG_SYSROOT_DIR`/`PKG_CONFIG_LIBDIR` pointing to the staging directory, and copy them to `/tmp` on the panel. Check: during programmatic scrolling on the climate view WebKit/Cog put 64 new frames on the display in 4 s (16 fps) and never two in consecutive vblanks, matching the in-page measurement.

`allviews.js` navigates with `history.pushState` + `location-changed`, waits 7 s, measures 4 s at rest and 4 s of programmatic scrolling. In-page rAF measures main-thread frames, not what reaches the display; compositor-only scrolling has to be measured separately (planned: DRM page-flip counter and uinput touch replay).

## Hardware and OS facts (verified)

- CPU 4× Cortex-A35, 256 KB L2, DRAM random latency 230–290 ns, memcpy about 0.9 GB/s; CoreMark 3255/s at 1.296 GHz, 3792/s at 1.512 GHz.
- CPU 1.416 GHz is the highest stable point on the development unit (1.512 GHz: CoreMark CRC errors in 2 of 24 runs); since issue #31 it is a turbo operating point that is off by default, and the governor is `schedutil` instead of `performance`. DRAM 332 MHz from the loader (the CRU shows the DPLL at 664 MHz, twice the DRAM clock for the Inno DDR PHY); 666 MHz since kernel patch `0005` (see below). GPU Mali-G31 at 480 MHz only (lower OPPs rejected by the regulator). Temperatures about 50 °C under load.
- JSC JIT is active (DFG/FTL, concurrent JIT): a JS loop takes 0.7 s with JIT, 23 s without.
- Free RAM does not help: the work is single-thread CPU bound, the rest of the RAM is page cache.

## Results, unmodified page, scale 1 (2026-11-27)

| View | WebKit 2.50 (Cog) at rest / scrolling | Chromium 156 (Debian, cage) at rest / scrolling |
|---|---|---|
| overview | 20 / 8 fps | 40 / 22 fps |
| lights | 49 / 23 | 46 / 47 |
| climate | 13 / 11 | 39 / 37 |
| presence | 46 / 19 | 46 / 41 |
| battery | 52 / 28 | 54 / 51 |
| media | 58 / 31 | 55 / 52 |
| settings | 48 / 27 | 51 / 38 |

Chromium's window is 500×480 (Chromium's minimum window width is 500 px), i.e. 4 % more pixels. With `--force-device-scale-factor=1.5` under cage it rendered only a 320×320 window, so those first numbers were discarded. Both are solved since: `--kiosk --app=<url>` gives exactly 480×480 and a 150 % default page zoom the same 320×320 CSS px layout as WebKit (see [Chromium](chromium.md), D5).

## Real touch scrolling (display frames)

`tools/perf/touchtest.py root@<panel> scroll` replays 8 swipes (280 px in 250 ms, alternating up and down) through `touchplay` while `flipmon` records the time of every new frame on the display, and reports per swipe: frames per second from touch-down until 300 ms after release, worst gap, missed vblanks and the time from touch-down to the first new frame. Since 2026-12-02 it takes `touchtest.py root@<panel> <mode> [repeat] [mode arguments]` for every `touchplay` mode and ends each gesture's window at the last new frame after release (no new frame for 150 ms, at most 1 s), so a snap or fling animation after the finger lifts is counted; it also prints the first frame after touch-up, missed vblanks while the finger is down and after it lifts, flips that came after the window ended (a stall longer than 150 ms; such a gesture counts as failed), the p95 of the worst gap and of the first frames, and how many gestures missed more than one vblank. `touchplay` runs at `nice -n -10`. The numbers in the tables below were measured with the earlier fixed 300 ms window. Views measured 30 s after navigation, unmodified page, scale 1:

| View | Cog/libwpe (WebKit 2.50, before patches) | Chromium 156 (Debian, cage, GPU raster via ANGLE on Panfrost) |
|---|---|---|
| climate | 5–18 fps, gaps up to 216 ms, first frame 150–240 ms | 36–52 fps (mostly ~50), 0–3 missed per swipe, first frame 70–110 ms |
| lights | 11–29 fps, first frame 83–176 ms | 36–43 fps, first frame 65–111 ms |
| overview | 27–30 fps (the infinite spinner flips at 30 fps all the time) | not valid: the swipe line crosses the map card, which pans the map instead of the page |

`motionFps` (added later) counts frames between the first and the last new frame of a swipe, without the 70–200 ms before the browser starts scrolling; with it Chromium reaches 48–60 fps on climate (some swipes with no missed frame) and 42–57 fps on lights. `--enable-zero-copy --num-raster-threads=4` made no measurable difference; `SystemInfo.getInfo` shows GPU compositing and forced GPU rasterization on Panfrost through ANGLE.

### wallview-browser (WPEPlatform DRM, patches 0001–0003, `-mno-outline-atomics`), 2026-11-27

Same test, CI run 45922728022. The image lacked xkeyboard-config, so the browser crashed at start (`xkbcommon: failed to add default include path`); measured with the data copied to `/tmp/X11/xkb` and `XKB_CONFIG_ROOT`, the next image installs it.

| View | motionFps per swipe | missed vblanks per swipe | first frame |
|---|---|---|---|
| climate | 45–56 | 2–7 | 34–132 ms |
| lights | 47–58 | 1–6 | 46–90 ms |
| presence | 42–60 | 0–8 | 41–100 ms |
| battery | 44–58 | 1–8 | 49–81 ms |
| media | 42–60 | 0–8 | 41–92 ms |
| settings | 35–56 | 2–8 | 5–125 ms |

Control pages served over HTTP from another machine (`file://` cannot be opened from the HTTPS dashboard):

- static page of 200 coloured blocks, no script: 60.1 fps on all 8 swipes, 0 missed, first frame 36–52 ms;
- a compositor-only CSS `transform` animation: 299 new frames in 300 vblanks;
- the static page plus a 40 ms busy loop on the main thread every 150 ms: 50–60 fps, 2–5 missed per swipe.

So input, the scrolling thread, the compositor and DRM can hold 60 fps; the remaining missed frames come from scroll frames still waiting on the WebProcess main thread. During swipes on the settings view the main thread used 48 % of a core, the compositor 12 %, the Skia GPU worker 13 %, the scrolling thread 1 %.

### Touch controller report rate (2026-11-27)

The test replay sends a move every 8 ms; the real CST226SE does much less. Raw `/dev/input/event0` recorded while dragging a finger (`timeout 30 cat /dev/input/event0`, 24-byte `input_event` records, intervals between `SYN_REPORT` while touching): median 21.6 ms (46 Hz), 10th percentile 14 ms, 90th percentile 47.5 ms, worst 93 ms, with no fixed period. Interrupts of the `Hynitron Touch Int` line (`/proc/interrupts`) during continuous circling: 14–44 per second. The driver logs no read failures. With fewer than 60 position updates per second some display frames have no new position, so real finger scrolling cannot be smooth even when the engine is. The I²C bus runs at the default 100 kHz (one report: 28-byte read plus acknowledge, about 3.5 ms) and the interrupt is edge-triggered (`IRQ_TYPE_EDGE_FALLING`, threaded, `IRQF_ONESHOT`). 

`tools/perf/touchprobe.c` reads the controller directly to separate the controller from the driver: unbind the driver (`echo 1-005a > /sys/bus/i2c/drivers/Hynitron-TS/unbind`), sample the INT line (`gpiochip0` line 13) through a GPIO line handle about 5000 times a second, read `0xD000` (28 bytes) and acknowledge (`0xD000 = 0xAB`) like the driver, then bind again; `tools/perf/touchprobe.py` summarises. Do not use a GPIO line *event* request on that line: it leaves the interrupt mapped as both-edge and the driver then fails to bind (`irq: type mismatch, failed to map hwirq-13`) until a falling-edge-only line event is requested once. Result with a finger circling continuously:

| | median | p10–p90 |
|---|---|---|
| INT falling edge interval | 18.5 ms | 13.8–35.8 ms |
| INT low time | 14.3 ms | 9.6–21.8 ms |
| new position, reading at each INT | 22.5 ms | 14.1–54.6 ms |
| new position, reading every 2 ms regardless of INT | 20.1 ms | 13.3–45.2 ms |
| I²C read + acknowledge | 3.7 ms | |

The controller itself produces new coordinates only every 13–20 ms (50–75 Hz) with irregular longer gaps; reading faster or differently does not help, the kernel driver loses nothing, and the I²C speed is irrelevant. The scan rate is set by the controller firmware; no public document or driver (mainline, vendor `hyn_cst3xx` in the original Android kernel) shows a register to change it. Phones with such controllers make scrolling smooth by resampling touch positions to the display frames (Android `InputConsumer` resampling, Chromium scroll resampling).

The controller, its firmware, the image the development panel runs and the experiments of 2026-11-27 to 2026-11-30 that raised its report rate are in [touch-controller.md](touch-controller.md). On the panel side `wallview-touch` (`buildroot/board/wallview/touch/`) grabs the touchscreen (the first input device with `INPUT_PROP_DIRECT` and multitouch slots and positions, on a real bus, never a uinput device such as its own output or a test replay: the Hynitron controller on the 86, the Chipsemi CHSC5xxx on the 120) and feeds the browser a virtual touchscreen at a steady 120 Hz: positions interpolated from the last samples `WALLVIEW_TOUCH_LATENCY_MS` (default 8) behind real time and predicted at most `WALLVIEW_TOUCH_PREDICTION_MS` (default 12) ahead of the last sample; touch down and up pass through at once.

Neither engine holds 60 fps yet; Chromium is close because touch scrolling runs on its compositor thread with GPU raster. During Chromium swipes the GPU is about 3 % busy and the CPU 30 %, so the remaining missed frames are deadline/scheduling problems, not throughput. Disabling the deep idle states (`cpu-sleep` 370 µs, `cluster-sleep` 900 µs exit latency) made no measurable difference (lights 46–57 fps).

### Chromium and WebKit, same method (2026-11-27)

Same panel, same system (PR #9 image), same synthetic input (`touchplay`, 120 Hz uinput swipes, 8 per run) and the same metric: vblanks without a new frame from 100 ms after touch down to 150 ms after release, when the content has to move in every vblank. Two interleaved rounds per value, total in brackets. Chromium 156 from the `system` partition, `--kiosk --app`, page zoom 150 % (320×320 CSS px like WebKit), no other tuning. WebKit = `wallview-browser` with patches `0001`–`0007` (PR #9) and the vblank thread at `SCHED_RR` 5; "+ `0009`" was measured by the WebKit expert in another session with a binary-patched library that forces the decision of patch `0009` (touch drags stay on the scrolling thread in synchronous wheel regions).

| View | WebKit, PR #9 | WebKit + `0009` | Chromium 156 |
|---|---|---|---|
| climate | 3.8 / 13.7 (8.7 %) | 9.1 / 8.3 (8.7 %) | 10.8 / 9.3 (10.0 %) |
| settings | 36.5 / 46.8 (41.7 %) | 5.8 / 8.3 (7.1 %) | 4.0 / 11.9 (8.0 %) |
| lights | 0.7 / 3.3 (2.0 %) | 0.6 / 1.3 (1.0 %) | 4.8 / 13.4 (9.1 %) |

With `0009` the two engines are within the noise of each other on climate and settings, WebKit is better on lights, and neither holds 60 fps. Settings without `0009` is slow in WebKit because the chart on that view registers a non-passive wheel listener, which sent the touch drag's wheel events through the busy main thread (details in the patch header). The choice at the time (2026-11-27) was to keep WebKit as the engine, because WebKit could still be patched where it loses frames and its image is 177 MiB against 480 MiB. Jakub decided on 2026-12-01, after using both, that Chromium becomes the default and WebKit the fallback ([Chromium](chromium.md)). These Chromium numbers were taken with Chromium running as root, so its compositor threads had their raised priorities.

The first Chromium run reported 95–100 % misses, which was a measurement error: the test restarted the kiosk loop without stopping the previous one, so two cage instances fought over the display, and `flipmon` watched only the first primary plane, while cage scans Chromium's buffers out on another plane. `flipmon` counts a frame when the framebuffer of any plane changes since PR #62.

## Findings

- Rendering backend is not the limit: GPU vs CPU Skia raster, device scale 1 vs 1.5, Cog `renderer=modeset` vs `gles` all gave the same 7–8 fps of programmatic scrolling on the overview.
- During WebKit scrolling the WebProcess main thread uses about 91 % of one core, while JIT workers, Skia workers, the compositor and Cog use a few percent and 60 % of the CPU is idle. The Timeline only accounts for a third of that time.
- Symbolised main-thread profile (climate, scrolling): JSC property-table work on large objects (`PropertyTable::find/rehash`, `putDirectInternal`, `objectAssignFast`, `Object.values`, megamorphic get/put slow paths) and per-scroll layer geometry (`RenderLayer::convertToLayerCoords`, `updateLayerPosition`, `calculateLayerBounds`, `RenderLayerCompositor::computeCompositingRequirements`). Raw data: `out/debug/wk-climate-main*.txt` (not in git).
- Custom properties: Home Assistant defines 644 on `:root`; a root custom-property change costs 826 ms, about 45 % of it in `CustomPropertyData::operator==` (fix: `buildroot/patches/wpewebkit/0001-…`).
- Input: with Cog (libwpe) every touch goes to the page's main thread before a click or scroll starts, and there is no kinetic scrolling. WPEPlatform recognises gestures in the UI process and scrolls on the scrolling thread (`wallview-browser`).
- An infinite `ha-spinner` (unavailable camera) costs about 14 ms of every frame in WebKit because its stroke-dash animation repaints on the main thread.

## WebKit patches and build flags

`buildroot/patches/wpewebkit/` (applied through `BR2_GLOBAL_PATCH_DIR`, part of the CI cache key):

- `0001`: pointer fast path for custom property comparisons (826 ms root custom-property change, 45 % in deep comparisons).
- `0002`: no hit test on every touch move when the touch pointer is captured (implicit capture at pointerdown); the hit test was about 20 % of the main thread during a drag.
- `0003`: JSC `objectCloneFast` also clones cacheable dictionary objects. `Object.assign({}, 1888 entity states)`, which Home Assistant's websocket library runs for every state update, 2.15 → 0.59 ms. Differential test (`clone-diff.js` style: 3888 cases with deletes, symbols, getters, indexed, read-only properties, other prototypes, non-extensible objects) identical with JIT, without JIT, with continuous GC and with early optimisation, using `jsc` shells built from the same tree with and without the patch.
- `0008`: a `stroke-dasharray`/`stroke-dashoffset` change repaints a legacy SVG circle or ellipse (no non-scaling stroke, no SVG filter on an ancestor) instead of laying out; every other renderer still lays out. Home Assistant's loading spinner animates the dash pattern of a circle forever, which ran a full frame layout pass, post-layout tasks and a compositing update over the whole page on every animation frame. Container profile (WebKitGTK 2.52, x86, a page with the Web Awesome spinner and 644 root custom properties): of the spinner's main-thread time 14 % is layout, 5 % post-layout tasks and 10 % compositing updates, the parts that grow with the page. WPE 2.50.5 built in a cloud container (x86, 4 cores, MiniBrowser headless, the same page, main-thread CPU over 10 s): 72–77 ticks of 10 ms without the patch, 62–66 with it (about −14 %); with the patch the main thread runs no layout at all (DWARF call graph: no `performLayout`), the remaining cost is style resolution of the animation (about half), the compositing update for the `<svg>` rotation (about 10 %, composited, so no layout) and painting. A page of dashed circles, a circle under a blur filter, a circle in a mask, an ellipse with square caps, a non-scaling stroke, a path, a rect and text, whose dashes change twice after load, renders pixel-identical with and without the patch. Not yet measured on the panel.
- `external.mk`: WebKit only is built with `-mno-outline-atomics` (Cortex-A35 has no LSE; outlined atomics cost 22.4 ns per ref/deref vs 11.7 ns inline, about 2–3.5 % of the main thread).

Measured on the panel with real touch drags (expert analysis, Cog/libwpe): the display got 18.7 new frames/s with stalls up to 1.27 s; the main thread was 93 % busy, 36 % hit testing (touch moves and wheel events, the latter because Home Assistant has a passive `wheel` listener on `document`), 36 % Home Assistant's websocket handling. Programmatic `scrollTop` scrolling (the in-page probe) takes a more expensive path (`updateCompositingLayers(OnScroll)`, 28 %) that touch scrolling does not, so it overstated the gap to Chromium. The climate view's 13 fps was a cold start; in steady state WebKit gives 40–50 fps there. The main thread runs at an IPC of 0.14 and is memory bound (DRAM miss about 340 cycles), so `-O3` is not expected to help; less memory traffic does.

## Tried and dropped

- Batching/merging Home Assistant websocket messages and overriding `ha-spinner` in an injected script (overview at rest 6 → 52 fps): removed, because it changes how the page behaves.
- 1.512 GHz CPU: unstable on this unit.

## Next steps

1. WebKit with WPEPlatform + custom-property patch + `wallview-browser` (CI build running), then measure real touch scrolling.
2. Expert analysis of the JSC and RenderLayer hot spots (flags, patches, build options).
3. Measurement of what reaches the display (DRM page flips) and touch replay through uinput (kernel option needed).
4. Chromium becomes the default kiosk engine and WebKit the fallback (Jakub, 2026-12-01); plan and status in [Chromium](chromium.md).

## DRAM at 666 MHz (2026-11-27)

The stock firmware ran the DRAM at up to 666 MHz (vendor DT: `system-status-freq` normal 666 MHz, `auto-min-freq` 328 MHz), WallView at the loader's 332 MHz. Switched at runtime through the vendor BL31 (firmware DRAM version 0x105, see [WallView OS](wallview-os.md#dram-rate)); 4 threads, 32 MB buffers (`membw`):

| | 332 MHz | 666 MHz |
|---|---|---|
| read | 2.09 GB/s | 4.91 GB/s |
| write | 2.32 GB/s | 4.51 GB/s |

A 200 MB hash test and 2 minutes of copy plus SHA-256 on all four cores were clean at 666 MHz.

Touch scroll frames did not change (missed vblanks from 100 ms after touch down to 150 ms after release, 8 swipes per value, 4 rounds alternating 332 and 666 MHz in one browser session on the PR #9 image): climate 4.1 → 4.6 %, settings 10.7 → 14.6 %, lights 4.2 → 2.0 %; single rounds ranged 0.7–18.7 %. The late frames are therefore not limited by memory bandwidth. 666 MHz stays nevertheless (Jakub, 2026-11-27): everything that waits for memory (page loads, layout, image decoding, the GPU) gets twice the bandwidth, as on the stock firmware.


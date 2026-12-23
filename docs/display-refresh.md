# Display refresh rate above 60 Hz

Question (Jakub, 2026-11-29): can the display run at 90 Hz instead of 60 Hz? This file records what limits the refresh rate, what a higher rate would cost and how it could be tried safely. Nothing has been changed on a panel yet. The plan below was reviewed by two independent reviewers (embedded Linux and DRM; LCD modules) on 2026-11-29, both "safe with required changes"; their requirements are in it.

## Current mode

The mode is fixed in our panel driver (`kernel/patches/0001-drm-panel-add-itead-nspanel-pro.patch`) and copied from the vendor DTS (`docs/phase0-findings.md`, Display):

| | active | front porch | sync | back porch | total |
|---|---|---|---|---|---|
| horizontal | 480 | 12 | 10 | 15 | 517 |
| vertical | 480 | 12 | 8 | 15 | 515 |

Pixel clock 16 MHz: 16 000 000 / (517 × 515) = 60.09 Hz. The blanking is already small (7 % horizontal, 7 % vertical), so a higher rate needs a higher pixel clock; shrinking the porches gains at most a few percent.

## The chain and its limits

| Link | What it is | Limit | 60 Hz today | 90 Hz |
|---|---|---|---|---|
| Display controller | PX30 VOP-B (`rockchip,px30-vop-big`) | 1920 × 1080 at 60 Hz, about 148.5 MHz pixel clock | 16 MHz | 24 MHz |
| DSI host + D-PHY | Synopsys DW MIPI DSI with the PX30 Innosilicon D-PHY, 2 lanes, RGB888, burst video mode, non-continuous clock | D-PHY up to 1 Gbps per lane | 240 Mbps per lane | 360 Mbps per lane |
| Panel driver IC | Sitronix ST7701S (datasheet V1.4) | 2 data lanes at most 550 Mbps per lane | well inside | inside |
| LCD glass | 480 × 480 IPS module, maker unknown, GIP gate timing set by the vendor init sequence (`E0h`–`EDh`) | no datasheet; the module is specified only at 60 Hz (the ST7701S datasheet's typical values are all "frame rate = 60 Hz") | – | unknown |

The lane rate comes from `dw_mipi_dsi_get_lane_mbps()` in `dw-mipi-dsi-rockchip.c`: pixel clock in MHz (rounded up) × 24 bpp / 2 lanes × 10 / 8, so it follows the mode by itself; no DSI or D-PHY setting needs to change.

The ST7701S also drives 480 × 864 panels at 60 Hz, about 52 000 lines per second. 90 Hz here is 515 × 90 = 46 000 lines per second, so the driver IC works inside what it is made for. This comparison holds for the IC only, not for this glass or this init sequence.

Vendor registers that matter here (decoded from datasheet V1.4):

- `C0h` = `3B 00`: 480 lines.
- `C1h` = `0D 02`: VBP 13, VFP 2 lines. The host sends other porches (23 and 12 lines) and the picture is right, so these are not to be "fixed"; counted in lines nothing changes with the clock.
- `C2h` = `21 08`: 2-dot inversion (NLINV = 1) and RTNI = 8, a minimum of 640 "pclk" per line although the line is 517 pixel clocks long. The datasheet does not say what pclk means in DSI video mode; one reading that fits is the clock derived from the lane rate (240 Mbps × 2 / 24 = 20 MHz × 32.3 µs = 646), a ratio that stays the same at 75 and 90 Hz because the lane rate follows the pixel clock. Not proven.
- Bank 1: VCOM `B1h` = `30`, source output bias `B7h` = `85` (minimum), AVDD/AVCL `B8h` = `21` (6.6 / −4.6 V), source pre-drive `C1h`/`C2h` = `78` (4.8 µs per line, absolute time).

Possible rates (pixel clock for the current porches; the lane rate as the driver computes it):

| Refresh | Pixel clock | Lane rate | Remark |
|---|---|---|---|
| 60 Hz | 16.0 MHz | 240 Mbps | today |
| 75 Hz | 20.0 MHz | 300 Mbps | |
| 90 Hz | 24.0 MHz | 360 Mbps | |
| 120 Hz | 32.0 MHz | 480 Mbps | close to the ST7701S's 550 Mbps; not worth trying |

## What can go wrong

- Panel damage in a short test (tens of seconds, up to 15 minutes warm): not expected. The supplies, the init sequence and every count in lines or pixel clocks stay the same; the absolute maximum ratings are voltages only. Gate, source and pump load rise by about 25 % (75 Hz) or 50 % (90 Hz), a few mW.
- Long-term use is a different question: if the glass charges the two polarities unequally, a residual DC builds up and shows as flicker drift and image sticking over hours or weeks, invisible in a 30 s look. Permanent use needs the soak test below.
- The glass may not keep up: after the 4.8 µs pre-drive, the usable charge time per line goes from 27.5 µs to 21.0 µs (75 Hz) and 16.7 µs (90 Hz), −39 % at 90 Hz with the source bias at minimum. Expect undercharge first on high-contrast horizontal transitions and at the far end of the gate lines: washed-out colours, horizontal crosstalk, flicker with the 2-dot inversion and a VCOM tuned at 60 Hz. Motion blur from sample and hold falls by a third at 90 Hz.
- The DSI link can fake a glass failure: in burst mode with a non-continuous clock the low-power gap per line shrinks from about 6.5 µs to 5.2 µs (75 Hz) and 4.3 µs (90 Hz). Sparkle, torn or shifted lines or a rolling picture point at the link or RTNI; check `dmesg` for DSI errors first.
- Shared PLL: `dclk_vopb_src` takes its clock from CPLL or NPLL and may re-rate its parent PLL if no exact divider exists. Every other consumer of that PLL then changes rate too; if SDIO (Wi-Fi), eMMC, GPU or a bus clock hangs off it, the network can die. This is the one credible threat to SSH, and step 1 below rules it out before anything is changed.
- A modeset is a full panel power cycle: the clock change forces disable and enable (sleep in, reset, `vcc3v3_lcd` off and on, the whole init sequence again), twice per test. The VOP and DSI waits are bounded, so the worst realistic outcome is a dark panel with a live kernel; nothing persists, a reboot is a full recovery.
- Wi-Fi: DSI clock harmonics move (150 / 180 MHz instead of 120 MHz); RSSI is logged during the test.
- Frame pacing in WebKit: the compositor and the display link follow vblank. The dashboard does not hold 60 fps yet (40–57 fps during swipes, `docs/performance.md`); at 90 Hz the frame budget drops from 16.7 to 11.1 ms, so the same content would show more missed vblanks and less even frame times, and the engine would spend more CPU and GPU on frames for animations such as `ha-spinner` (issue #10). Content that keeps up (compositor-only animations, the boot logo) would look smoother.
- Touch: the controller delivers about 81–82 touch reports per second while moving with image S (79 over whole runs; P about 77), which the development panel runs since 2026-11-29 (delivered pressed reports, series P and S in `docs/touch-controller.md`; image F gave about 58), below 90, so at 90 Hz some frames would have no new touch point; issue #25 (one sample per display frame, timed from vblank) and #4 (120 Hz report rate) are affected.
- Latency: the average wait for the next vblank drops from 8.3 to 5.6 ms and scanning a frame out takes 11.1 instead of 16.7 ms (the middle of the screen is reached 2.8 ms sooner); about 5 ms less from touch to light at best.

## How it can be tried

Every step on the panel needs Jakub's OK in his own thread, the panel lock and `Start`/`Done` in issue #7; Jakub is at the panel for steps 2 and 3.

1. Read only, no lock: the whole `/sys/kernel/debug/clk/clk_summary` (parent PLL of `dclk_vopb`, its rate and every enabled consumer) and the mode in `/sys/kernel/debug/dri/*/state` of the KMS device (Panfrost may hold index 0). Go on only if the PLL rate divides exactly by 16, 20 and 24 MHz (integer divider up to 256) or the VOP is its only consumer; otherwise choose a clock that divides exactly, or stop. Also check that `/proc/sys/kernel/sysrq` allows `b` and the watchdog daemon runs.
2. Test tool `tools/perf/refreshtest.c` with the panel-side runner `tools/perf/refreshtest-run.sh` and the Mac wrapper `tools/perf/panel-refreshtest.sh root@PANEL <clock-kHz> <seconds> "<lock owner>"` (build like `flipmon.c`; it runs only while that owner holds the panel lock and no earlier run is active). The tool accepts only 96 000 kHz divided by an integer (16 000, 19 200, 24 000, 32 000) unless `REFRESHTEST_ANY_CLOCK=1`, refuses unless the current mode is the panel's preferred one, measures the rate from vblank sequence numbers, keeps each mode at least 2 s, and fails if `dclk_vopb` is not back at 16 MHz after the revert. The runner refuses unless debugfs clocks, sysrq, `panic_on_oops`, `kernel.panic`, the watchdog daemon and CPLL at 96 MHz are as read back, and unless only the WallView kiosk holds the KMS card; it stops the kiosk loop and the browser, starts its guard, runs the tool, starts the kiosk again and prints the new kernel messages. The tool shows eleven patterns for 5 s each, in this order: checker 1 × 2, checker 1 × 1, 1 px vertical stripes, 2 px horizontal stripes, grey 25, 50 and 75 %, grey and RGB ramps, crosstalk boxes, 1 px line pairs, moving bars (so 55 s shows each once). What it does:
   - finds the KMS card by its resources, takes DRM master and fails if refused; nothing else may hold `/dev/dri/card*` (listed first; other agents' processes are not killed, Jakub is asked);
   - changes `clock` in a copy of the kernel's mode (16–32 MHz) and, when given, the front porches and the horizontal back porch, runs `TEST_ONLY` for the new and the original mode before any real commit, uses its own dumb framebuffer kept until after the revert;
   - reverts on a `timerfd` timer (at most 60 s, no option to stay), on SIGINT, SIGTERM, SIGHUP and on any error, and exits by closing the fd, so the fbdev emulation restores the preferred 60 Hz mode even after SIGKILL;
   - runs under `setsid` with its log in `/tmp`, so an SSH drop changes nothing; logs timestamps, requested and read-back mode, `dclk_vopb` and PLL rates before, during and after, vblank interval statistics, RSSI and each commit's result; reverts if the measured rate is more than 2 % off;
   - one rate per run, at least 2 s between modesets, `dmesg` checked after each.
3. Run order: stop the kiosk service `S99wallview-kiosk` (not only the browser, which it respawns) and verify no browser remains; start a detached watchdog first (`sleep N; kill -TERM; sleep 5; kill -KILL; start the kiosk`); set `kernel.panic_on_oops=1` (volatile) so an oops takes the proven panic-to-reboot path. First a 60 Hz reference run (16000 kHz, the same patterns), then 72 Hz (19200 kHz, CPLL / 5, no PLL change) for 15 s, then the visual checklist at 72 Hz (55 s); 90 Hz (24000 kHz, CPLL / 4) only after a clean 72 Hz run, revert and `dmesg`. 75 Hz (20000 kHz) needs a CPLL change or rounding and is tried only if the read-back of a 72 Hz run is clean and Jakub wants it. Restart the kiosk service at the end (its modeset is itself a way back).
4. Way back if the panel stays dark or hangs: `reboot -f`; if still up after 60 s, `echo b > /proc/sysrq-trigger`; else kill the watchdog daemon by its PID and let the hardware watchdog reset it (tested: back in 67 s).
5. Only if the picture is good: measure the dashboard with `tools/perf/touchtest.py` at 60 Hz and at the new rate. A permanent change is a second mode in the panel driver (chosen by a kernel parameter), reviewed like any kernel change, after the soak test; the way back is the 60 Hz kernel in the other slot.

## Read-back on the development panel (2026-11-30, read only)

- Mode in the DRM state: `"480x480": 60 16000 480 492 502 517 480 492 500 515`, as in the driver; DSI-1 on `card0` (rockchip), Panfrost is `card1` and `renderD128`.
- `dclk_vopb` = 16 MHz from `dclk_vopb_src` on CPLL at 96 MHz (divider 6). CPLL has no other consumer: eMMC, SDIO (Wi-Fi), the GPU and the buses run from GPLL (1200 MHz), DDR from DPLL, the CPU from APLL. NPLL (1188 MHz) feeds only the unused `dclk_vopl`.
- So 24 MHz (90 Hz) is CPLL / 4, exact, without touching any PLL. 20 MHz (75 Hz) is not an integer divider of 96 MHz: the clock framework would either re-rate CPLL (harmless, the VOP is its only consumer) or round; the read-back after the commit decides. 19.2 MHz (96 / 5, 72.1 Hz) is the exact alternative.
- The shared-PLL risk to the network is therefore ruled out for this board.
- `kernel.sysrq` = 1, `kernel.panic_on_oops` = 1 and `kernel.panic` = 5 already; the busybox `watchdog -T 30 -t 5` runs.
- No DSI, D-PHY or VOP errors in `dmesg` since boot.
- At the time the kiosk ran Chromium under cage (a trial, issue #7), with seatd, cage and two Chromium processes holding `/dev/dri`; the test waits until the regular kiosk is back and stops that service.

## Test on the development panel (2026-11-30)

Run with `panel-refreshtest.sh` under the panel lock, Jakub at the panel, the WallView kiosk stopped and restarted around each run. Same porches in every run; every revert returned to 16 000 kHz (60.093 Hz) with the PLLs unchanged (CPLL 96 MHz, NPLL 1188 MHz, GPLL 1200 MHz); no DSI, VOP or IOMMU message in the kernel log; the kiosk held the display again after each run. The modeset itself (a full panel power cycle) took about 0.6 s.

| Run | Clock | Seconds | Measured | Flips | Missed vblanks | Frame gaps | Jakub |
|---|---|---|---|---|---|---|---|
| 1 | 16 000 kHz (CPLL / 6) | 55 | 60.092 Hz | 3305 | 0 | 16.52–16.78 ms | reference |
| 2 | 19 200 kHz (CPLL / 5) | 15 | 72.111 Hz | 1040 | 0 | 13.75–13.99 ms | "looked OK" |
| 3 | 19 200 kHz | 55 | 72.111 Hz | 3925 | 0 | 13.73–14.00 ms | "probably OK" |
| 4 | 24 000 kHz (CPLL / 4) | 15 | 90.138 Hz | 1301 | 0 | 10.97–11.22 ms | "probably OK too, nothing major" |
| 5 | 24 000 kHz | 55 | 90.138 Hz | 4907 | 0 | 10.92–11.25 ms | a narrow stripe at the left edge on the ramps |

At 90 Hz Jakub saw, on the ramps pattern (photo in the thread), a stripe a few pixels wide at the left edge that carries the colours of the right edge: each line is shifted right and its end wraps to the start. The flips and the clocks were exact, so this is the panel's line timing, not the host: most likely the IC's own line read-out not finishing within the 21.54 µs line, so the last pixels spill into the next line (a link fault would give sparkle, dropped lines or DSI errors, not a constant clean shift; `C1h` is vertical only; the glass smears, it does not move pixels). Two readings of `RTNI` (640 clocks minimum per line) fit:

- A, internal oscillator: 640 clocks take a fixed time just over 21.54 µs; 72 Hz (26.9 µs) then has about 20 % margin and 60 Hz much more.
- B, clocks derived from the lane rate (line time × lane rate × 2 / 24 ≥ 640): 60 and 90 Hz both give 646, so 90 Hz would fail only through a fixed overhead such as the clock lane's low-power exit; 72 Hz gives 673 (the driver rounds 19.2 MHz up to 20 for the lane rate), and today's 60 Hz mode would have only 1 % margin.

Tests that separate them, cheapest first: (1) a longer line at 24 MHz with the init unchanged (htotal 528, 535, 550), which confirms a line-time minimum; (2) `C2h = 21 09` or `21 0A` at 60 Hz, where a wrap means reading B; (3) `C2h = 21 04` at 90 Hz, where no wrap means `RTNI` is the cause. Tests 2 and 3 need a `C2h` override in the init sequence (a test kernel or a debug module parameter). Fix candidates for 90 Hz: H 480+12+10+26 = 528 with V 480+2+8+15 = 505 at 24 MHz (90.01 Hz, 22.0 µs line, VSA+VBP unchanged, low risk but thin margin), the same with back porch 33 (88.8 Hz), or `RTNI` 4 (576) with today's timing (medium risk: it may also shorten the source and GIP window, and the init is shared by all modes). Never VCOM, the B registers or E0–ED. At 72 Hz: check the leftmost 5–10 columns with a macro photo, warm and cold, before a permanent change. It is a timing symptom, not damage, and it disappeared with the return to 60 Hz. 72 Hz showed nothing to Jakub.

So 72 Hz runs cleanly on the SoC, the DSI link, the ST7701S and, in a short look, the glass; 90 Hz needs a different line timing (a longer horizontal blanking, a lower `RTNI`, or both) before it can be judged. Open before any permanent change: the 10-minute warm check and the 1 h soak (Visual checklist 7 and 8), and dashboard measurements at the new rate.

Notes from the run: the panel has no `sftp-server`, so the wrapper uses `scp -O`; the runner had to accept the kiosk's `WPEWebProcess`, which holds the KMS card too; `/proc/net/wireless` gave no lines, so RSSI was not logged.

## Second opinion on the 90 Hz wrap (2026-11-30)

Two further independent reviews (LCD and embedded Linux) agree on these points:

- At 16 and 24 MHz every count on the host and the link is identical: the lane byte clock is a fixed multiple of the pixel clock, so HSA, HBP and HLINE are the same 19, 29 and 970 byte clocks, and a lane-derived RTNI count is 646 in both. No count-based cause separates clean 60 Hz from striped 90 Hz; only absolute times differ: line 32.3 / 26.9 / 21.5 µs, sync start to first pixel 1.56 / 1.30 / 1.04 µs, low-power window after the burst about 6.6 / 6.3 / 4.4 µs at 60 / 72 / 90 Hz.
- "No DSI errors in dmesg" proves nothing about the link: mainline `dw-mipi-dsi` has no interrupt handler and never reads the panel's error counters, and vblank counts prove only the VOP.
- The vendor firmware drives the panel with a continuous clock at 213 Mbps; the per-line clock stop is a mainline workaround the module was not designed around, and the host's LP↔HS allowance (a table written for the Synopsys PHY) leaves about 2.3 µs slack at 60 Hz but about 0.8 µs at 90 Hz.
- Three causes remain: (a) a minimum line time inside the IC (RTNI × its internal oscillator), (b) too little time from the line start to the first pixel, (c) too short a low-power window with the clock lane stopping each line. They need different fixes:
  - (a) only a lower `RTNI` (`C2h` `21 0x`; mainline's ST7701 driver uses (htotal − 512) / 16, so 0 or 1 here) cures it; without that about 80–83 Hz is the ceiling.
  - (b) 24 MHz with H 480/12/10/26 = 528 and V 480/2/8/15 = 505 (90.01 Hz), or H 526 and V 507 with VFP 4 (89.99 Hz).
  - (c) a faster pixel clock with a long front porch and the same 22.0 µs line: 32 MHz (CPLL / 3, exact) with H 704 × V 505 = 90.01 Hz at 480 Mbps (under the IC's 550), window about 9 µs; or 27 MHz (NPLL / 44) with H 594 × V 505 at 405 Mbps, window about 7 µs. A faster clock gives no more line time, only a longer window.
- A 15 s run never reaches the ramps pattern (it shows at 35–40 s), so run 4 proved nothing visually.
- Keep VSA + VBP = 23 and never touch VCOM, the bank-1 B registers or E0–ED.

Test plan to tell (a), (b) and (c) apart, 15 s each with a pinned pattern and an edge-marker pattern (distinct colours on columns 0–7 and 472–479, a white line at the top and bottom), macro photos of both edges:

1. 24 MHz, 517 × 515: reproduce and read the shift in pixels; read-only register dump of the DSI host (HSA/HBP/HLINE, PHY timers, error status) and the D-PHY PLL.
2. 24 MHz, H 776 (front porch 271) × 515 = 60.05 Hz: the 60 Hz line time at the 90 Hz lane rate. A wrap here means lane rate or PHY (kernel work).
3. 24 MHz, htotal 528 / 540 / 560 / 600 by the front porch (88.3 / 86.3 / 83.2 / 77.7 Hz): the threshold.
4. 24 MHz, 528 with the extra in the back porch: clean means (b).
5. 32 MHz, H 689 × 515 = 90.2 Hz (the failing 21.5 µs line, but a window of about 8.6 µs): clean means (c) and 90 Hz is feasible with a 32 MHz mode; a wrap means (a).
6. The candidate mode for 55 s with the full checklist, warm.

The tool takes the timing as `panel-refreshtest.sh root@PANEL <kHz> <s> "<owner>" <hfp> <hsa> <hbp> <vfp> [<pattern>]` (HFP 12–295, HSA must stay 10, HBP 15–28 at 16 MHz, 15–31 at 19.2 MHz, 15–36 at 24 MHz and 15–37 at 32 MHz, so the DSI host never gets the whole back porch as its low-power allowance (55, 63, 70 and 81 byte clocks at 240, 300, 360 and 480 Mbps per lane); VFP 2–12; no timing with `REFRESHTEST_ANY_CLOCK`; VSA 8 and VBP 15 are kept; htotal at most 800, line at least 21.5 µs, refresh 50–90.2 Hz; clocks 96 MHz divided by an integer from 16 to 32 MHz). It refuses unless `dclk_vopb_src` comes from `cpll`, and checks right after the commit that `dclk_vopb` is the requested clock, that CPLL, NPLL and GPLL did not change and that the parents of `dclk_vopb_src` and `dclk_vopb_mux` are as before, else it reverts. The wrapper checks the same static ranges before it touches the panel. Pattern 8 is the ramps, pattern 12 the edge markers: a white line along the top and bottom rows, ticks every 8 px at the top and bottom, columns 0–7 red, green, blue, white, red, black, green, black and columns 472–479 black, cyan, black, magenta, white, cyan, magenta, yellow, with columns 476–479 yellow on every other 8-row band, over black in the upper half and 50 % grey in the lower half.

| Step | Arguments after the owner | Mode | Purpose |
|---|---|---|---|
| 1 | `24000 15` + `12 10 15 12 12` | 517 × 515, 90.14 Hz | reproduce, photo of the shift |
| 2 | `24000 15` + `271 10 15 12 12` | 776 × 515, 60.05 Hz | 60 Hz line at the 90 Hz lane rate |
| 3 | `24000 15` + `23 10 15 12 12`, `35 10 15 12 12`, `55 10 15 12 12`, `95 10 15 12 12` | 528 / 540 / 560 / 600 × 515 | threshold |
| 4 | `24000 15` + `12 10 26 12 12` | 528 × 515, extra in the back porch | (b) |
| 5 | `32000 15` + `184 10 15 12 12` | 689 × 515, 90.2 Hz | (c) |
| 6 | the candidate, 55 s, cycling patterns, then warm | | checklist |

Each step with pattern 12 and, where the shift shows, again with 8.

72 Hz runs with a small host/PHY mismatch (the host computes 300 Mbps from 19.2 MHz rounded up, the PHY runs 288) and showed nothing, but its margin under (a) is unknown; the edge-marker photos and steps 3–4 measure it before it is made permanent.

## Result of the 90 Hz diagnosis (2026-11-30 evening)

Run with commit 5a9448d on the development panel, Jakub at the panel, each run 15 s with the edge-marker pattern 12 unless noted. Every run reverted cleanly, no kernel messages, `failed` false.

| Step | Clock | Mode (HFP / HBP / VFP) | Measured | Missed vblanks | Picture |
|---|---|---|---|---|---|
| 0 | 16 MHz | 517 × 515 (12 / 15 / 12), the panel's own mode | 60.092 Hz | 0 | clean, reference |
| 1 | 24 MHz | 517 × 515 (12 / 15 / 12) | 90.137 Hz | 0 | wraps: columns 476–479 appear at the left edge, picture shifted right by about 8 px |
| 2 | 24 MHz | 776 × 515 (271 / 15 / 12) | 60.053 Hz | 0 | clean |
| 3a | 24 MHz | 528 × 515 (23 / 15 / 12) | 88.261 Hz | 0 | clean |
| 4 | 24 MHz | 528 × 515 (12 / 26 / 12) | 88.260 Hz | 0 | wraps |
| 5 | 32 MHz | 689 × 515 (184 / 15 / 12) | 90.182 Hz | 0 | clean |
| 6a | 24 MHz | 528 × 505 (23 / 15 / 2) | 90.008 Hz | 0 | clean |
| 6 | 32 MHz | 689 × 515, 55 s, 11 cycling patterns | 90.182 Hz | 9 (longest gap 33.2 ms) | Jakub: all fine |
| 7 | 32 MHz | 689 × 515, 55 s, 11 cycling patterns, repeat | 90.182 Hz | 9 (longest gap 33.3 ms) | |
| 8 | 24 MHz | 528 × 505, 55 s, 11 cycling patterns | 90.008 Hz | 10 (longest gap 33.5 ms) | |

Steps 3b–3d were skipped once 3a was clean. Steps 3a and 4 have the same line length and differ only in where the extra 11 pixels go: a longer front porch fixes the wrap, a longer back porch does not. Step 5 has the same 21.5 µs line as step 1 and is clean. So the cause is (c): the low-power window between the end of the burst and the next line is too short when the clock lane stops every line. It is not (a), the IC's minimum line time, nor (b), the time from sync to the first pixel. The lane rate alone is harmless (step 2).

DSI host registers read with `devmem` (read only) at offsets 0x48 / 0x4c / 0x50 / 0x98 / 0x9c / 0xb0 / 0xbc / 0xc0:

| Mode | Values |
|---|---|
| 60 Hz, 16 MHz | 0x13 / 0x1D / 0x3CA / 0x00180030 / 0x11262710 / 0x1529 / 0 / 0x80 |
| 90 Hz, 24 MHz | 0x13 / 0x1D / 0x3CA / 0x001E003D / 0x14322710 / 0x1529 / 0 / 0x80 |
| 90 Hz, 32 MHz | 0x13 / 0x1D / 0x50C / 0x001F0049 / 0x163B2710 / 0x15BD / 0 / 0x80 |

HSA, HBP and HLINE in lane byte clocks are the same at 16 and 24 MHz, because the lane rate scales with the pixel clock; only the PHY timers change. `INT_ST1` reads 0x80 at 60 Hz too, so it is not caused by the faster modes.

Candidates for 90 Hz:
- 32 MHz, 689 × 515 = 90.18 Hz (or 704 × 505 = 90.01 Hz): a front porch of 184 pixels, about fifteen times the threshold; 480 Mbps per lane against the 550 Mbps limit, the 500 Mbps host and PHY timing buckets. Its 55 s runs missed 9 vblanks twice, and the 24 MHz 528 × 505 candidate missed 10, so the misses do not depend on the mode. A 55 s run switches the pattern 10 times, and at each switch the tool redraws both full buffers pixel by pixel on the CPU before the next flip; every gap is at most 33 ms, one frame late. So the misses are most likely the tool's own redraw, not the link; the tool does not log the time of each miss, which would prove it. The 55 s run of the night before (24 MHz, 517 × 515) missed none, with an older build of the tool.
- 24 MHz, 528 × 505 = 90.01 Hz: the lane rate of the first 90 Hz run, but only 11 pixels of front porch above the wrap, and the vertical front porch at its minimum of 2 lines.

Before a mode is made permanent (a change of the panel driver's mode, so a kernel change with a Fable review and a way back): the repeat runs above, the 10-minute warm check and the 1 h soak of the visual checklist.

## Trial of the 90 Hz mode (prepared 2026-11-30)

`kernel/patches/0008-drm-panel-itead-nspanel-pro-add-90-hz-mode.patch` gives the panel driver a second mode, 32 MHz 689 × 515 = 90.18 Hz (the clean step 5 above), and the parameter `panel_itead_nspanel_pro.refresh_hz`. Without the parameter, or with any value but 90, the 60 Hz mode stays the preferred one and nothing changes on screen; with `refresh_hz=90` the 90 Hz mode is the preferred one, so the console, fbdev and the kiosk start at 90 Hz. Both modes are always listed, so a test tool can switch between them at run time.

The trial leaves the installed kernel and the slots alone: the kernel built from this branch is started with kexec and the parameter on its command line, and any reboot returns to the installed kernel at 60 Hz. As in every kexec trial, the initramfs still writes its log sectors to `misc` and, with `wallview.slot=primary`, resets the tries counter after 60 s. Because `tools/build-recovery.sh` now takes all patches back in reverse order before applying them again, a tree that already has 0001 applied builds with 0008 too.

1. Build `Image` from this branch in the Lima VM as for any kernel trial (`docs/dev-environment.md`).
2. Under the panel lock, with `Start` in issue #7 and Jakub at the panel for the first minutes (a kernel that boots but brings up no Wi-Fi in the root file system is only recovered by a power cycle, as with every kexec trial): `OUT=$PWD/out SLOT=primary EXTRA_CMDLINE=panel_itead_nspanel_pro.refresh_hz=90 tools/kexec-panel.sh <panel>`. Without `SLOT=primary` the kernel stays in the initramfs (console at 90 Hz, SSH, no kiosk), which can be a first, console-only stage.
3. Read back: `uname -v` and `/proc/cmdline` name the new build and the parameter, `cat /sys/module/panel_itead_nspanel_pro/parameters/refresh_hz` is 90 (a missing file means a stale `Image`), the CRTC mode in `/sys/kernel/debug/dri/*/state` is 689 × 515 at 32000 kHz, `dclk_vopb` is 32 MHz from `cpll`, no DSI or VOP messages in `dmesg`.
4. Jakub looks at the dashboard and the edges; then an hour at 90 Hz with `dmesg`, the SoC temperature and the DSI host status `INT_ST0`/`INT_ST1` (offsets 0xbc and 0xc0, read only with `devmem`, 0 and 0x80 at 60 Hz) read every 10 minutes, and the warm checks of the visual checklist. The abort list of the visual checklist is the stop criterion. `refreshtest` under a 90 Hz boot takes the 32 MHz mode as the original one; its timing ranges were written around the 60 Hz mode.
5. Way back: `reboot`; if the panel does not answer, `reboot -f`, then `echo b > /proc/sysrq-trigger`, then the hardware watchdog as in "How it can be tried".

### Trial on the development panel (2026-11-30, 22:25–23:15)

Kernel 6.18.63 built from this branch (the installed configuration plus 0008), started with kexec, `refresh_hz=90`; Jakub chose to run it although the reboots cancelled T3's armed 1416 MHz overnight test.

- Read-back: parameter 90, CRTC 689 × 515 at 32000 kHz, `dclk_vopb` 32 MHz from `cpll`, `INT_ST0`/`INT_ST1` 0 (0x80 once at boot), no DSI or VOP messages.
- The boot logo held the display for 120 s: the initramfs comes from main with the boot-logo animator, and the installed root file system does not yet tell it the browser is ready. Not related to 90 Hz. Home Assistant then paired the panel again and Jakub signed in by touch.
- Jakub: no faults on the dashboard and the touch test pages, edges clean, touch works; the visible difference to 60 Hz is small.
- Frames reaching the screen on the touch test pages, 66 s with scrolling: 5423 (about 84 per second), 5051 of them on the next vblank. On the real dashboard the browser is slower, so it gains little until the engine work in `docs/performance.md`. Touch firmware S reports a moving finger 78–81 times per second, below the 90 Hz frame rate.
- 47 minutes, sample every 10 minutes (SoC temperature, DSI status, dmesg): 47, 68, 66, 78, 58, 53 °C; DSI status 0 and dmesg clean in every sample. The peak of 77.7 °C at 22:59 is close to the first throttling trip at 80 °C; WPE took about 36 % of a core on an idle dashboard at 90 Hz.
- Back on the installed kernel at 60 Hz after the reboot.

Conclusion: the 90 Hz mode works on this panel, but it is not made the default. The browser cannot use it on the dashboard yet, it costs CPU and heat, and item 8 of the visual checklist (image retention) has not run. 72 Hz (19.2 MHz, clean on 2026-11-30) is the milder alternative.

Making it permanent is then only the parameter on the installed kernel command line, a separate change, after item 8 of the visual checklist (static checkerboard, then grey) has passed at 90 Hz.

## Visual checklist

Each at 60 Hz first as reference, then 75, then 90; dim room, backlight fixed.

1. Flicker for 2-dot inversion: checkerboard of cells 1 px wide × 2 px high, 50 % grey against black, plus a 1 × 1 checker, 1 px vertical stripes and 2 px horizontal stripes. Look with peripheral vision; none may flicker more than at 60 Hz.
2. Full-screen greys at 25, 50 and 75 %: uniform, no horizontal banding, no brightness shift against 60 Hz.
3. Grey ramp 0–255 in at least 16 steps and R, G, B ramps: all steps distinct, no tint.
4. Crosstalk: a black and a white box (a third of the screen) on 50 % grey, no shadow bands beside or above and below them.
5. 1 px black and white line pairs and small text: no smeared or coloured edges.
6. Moving bars and scrolling text: ghost trails and overshoot against 60 Hz.
7. Items 1, 2 and 4 again after 10 minutes warm.
8. Before permanent use: 1 h static coarse checkerboard at the new rate, then 50 % grey; any image still visible after 1 minute fails. Flicker check again cold.

Avoid fine stripes moving in step with the frame polarity (a 2 px period at 1 px per frame) for more than a minute, and a static fine pattern for hours before the flicker check passes: both put a net DC on the pixels.

Abort at once on a rolling, torn or shifted picture, missing or doubled lines, strong flicker or slow brightness breathing, a picture fading to white or grey or gate-line garbage, any pattern still visible after the return to 60 Hz, DSI errors in `dmesg`, or a noticeably warm driver area. After an abort, return to 60 Hz with a full panel re-init and show a moving or full-white image for a few minutes.

## Assessment

90 Hz is within every documented limit of the SoC, the DSI link and the ST7701S; the unknown is the glass, which is only specified at 60 Hz and is marginal at 90 Hz with the vendor's minimum source bias. 75 Hz is the realistic permanent candidate and the first step of any test. Since the dashboard does not reach 60 fps yet, a higher rate would mostly add missed frames there until the engine work in `docs/performance.md` is done.

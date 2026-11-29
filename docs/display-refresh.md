# Display refresh rate above 60 Hz

Question (Jakub, 2026-11-29): can the display run at 90 Hz instead of 60 Hz? This file records what limits the refresh rate, what a higher rate would cost and how it could be tried without risk. Nothing has been changed on a panel yet.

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
| Panel driver IC | Sitronix ST7701S (datasheet V1.4) | 2 data lanes at most 550 Mbps per lane; the RGB interface's DOTCLK at least 33 ns (about 30 MHz) | well inside | inside |
| LCD glass | 480 × 480 IPS module, maker unknown, GIP gate timing set by the vendor init sequence (`E0h`–`EDh`) | no datasheet; the module is specified only at 60 Hz (the ST7701S datasheet's typical values are all "frame rate = 60 Hz") | – | unknown |

The lane rate comes from `dw_mipi_dsi_get_lane_mbps()` in `dw-mipi-dsi-rockchip.c`: pixel clock in MHz (rounded up) × 24 bpp / 2 lanes × 10 / 8, so it follows the mode by itself; no DSI or D-PHY setting needs to change.

The ST7701S also drives 480 × 864 panels at 60 Hz, about 52 000 lines per second. 90 Hz here is 515 × 90 = 46 000 lines per second, so the driver IC works inside what it is made for. Its `C2h` register (`RTNI`, minimum pixel clocks per line, 512 + 16 × RTNI) is set to RTNI = 8 (640) by the vendor sequence although the line is 517 pixel clocks long, which works today; it seems to matter only when the chip times lines itself, but this is not proven and is the first thing to look at if the picture breaks.

Possible rates (pixel clock for the current porches; the lane rate as the driver computes it):

| Refresh | Pixel clock | Lane rate | Remark |
|---|---|---|---|
| 60 Hz | 16.0 MHz | 240 Mbps | today |
| 75 Hz | 20.0 MHz | 300 Mbps | |
| 90 Hz | 24.0 MHz | 360 Mbps | |
| 120 Hz | 32.0 MHz | 480 Mbps | close to the ST7701S's 550 Mbps and above its RGB DOTCLK limit; not worth trying |

## What can go wrong

- Panel damage: not expected. The clock stays within the ST7701S and DSI limits, the supplies and the init sequence do not change. The usual failure of an LCD driven too fast is a wrong picture, not a broken one.
- The glass may not keep up: each line gets 21.6 µs instead of 32.3 µs to charge, so colours may wash out, the image may flicker (column inversion with the vendor's VCOM setting tuned at 60 Hz) or show ghosting. The liquid crystal's response time of a cheap IPS module is typically 15–25 ms, so a 11.1 ms frame shows motion blur either way; 90 Hz then looks smoother mostly through shorter waits, not sharper motion.
- Black or garbled screen: the kernel and the network keep running, so the mode is put back over SSH (or by a reboot, since the test changes nothing that persists).
- Frame pacing in WebKit: the compositor and the display link follow vblank. The dashboard does not hold 60 fps yet (40–57 fps during swipes, `docs/performance.md`); at 90 Hz the frame budget drops from 16.7 to 11.1 ms, so the same content would show more missed vblanks and less even frame times, and the engine would spend more CPU and GPU on frames for animations such as `ha-spinner` (issue #10). Content that keeps up (compositor-only animations, the boot logo) would look smoother.
- Touch: the controller delivers about 58–77 points per second while moving (config F and P), below 90, so at 90 Hz some frames would have no new touch point; issue #25 (one sample per display frame, timed from vblank) and #4 (120 Hz report rate) are affected.
- Latency: the average wait for the next vblank drops from 8.3 to 5.6 ms and scanning a frame out takes 11.1 instead of 16.7 ms (the middle of the screen is reached 2.8 ms sooner); about 5 ms less from touch to light at best.

## How it can be tried

1. Read only, no lock: `cat /sys/kernel/debug/clk/clk_summary | grep -i vop` and the mode in `/sys/kernel/debug/dri/0/state` on the panel, to see whether `dclk_vopb` hits 16 MHz exactly and can make 20 and 24 MHz.
2. A test without a new kernel: a small libdrm tool like `tools/perf/flipmon.c` that, with the kiosk stopped, commits a copy of the panel's mode with a higher clock (DRM accepts a user mode; VOP and the DSI host recompute their clocks on every modeset), shows a test pattern with moving bars, measures the vblank interval and puts the 60 Hz mode back after a fixed time by itself. Needs the panel lock, `Start`/`Done` in issue #7 and Jakub's OK; Jakub judges flicker, colours and ghosting by eye.
3. Only if the picture is good: measure the dashboard with `tools/perf/touchtest.py` at 60 and at the new rate (fps, missed vblanks, first frame). A permanent change is a second mode in the panel driver (the preferred one chosen by a kernel parameter), reviewed like any kernel change; the way back is the 60 Hz kernel in the other slot.

## Assessment

90 Hz is within every documented limit of the SoC, the DSI link and the ST7701S; the unknown is the glass, which is only specified at 60 Hz and can be judged only by looking at it. Since the dashboard does not reach 60 fps yet, 90 Hz would mostly add missed frames there until the engine work in `docs/performance.md` is done; 75 Hz is the gentler step if the glass is marginal.

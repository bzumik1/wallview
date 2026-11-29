# Touch controller captures

Raw CST226SE reads recorded with `tools/perf/panel-touchprobe.sh` (driver unbound, vendor firmware `0x99630e41`).

Line format, as written by `tools/perf/touchprobe.c`:

- `F <ns>`: INT falling edge
- `R <ns>`: INT rising edge
- `D <read start ns> <read end ns> <points> <status> <x> <y> <check>`: one read of `0xD000`; `points` is byte 5 & 0x7f, `status` is (byte 0 & 0x0f) >> 1 (3 = pressed), `check` is byte 6 (171 = `0xAB`)
- `E <ns>`: read error

`touch-raw-2026-11-27.txt` (120 s): resting finger 0–18 s, slow circles 19–46 s, about 25 flicks with lifts 47–68 s, about 20 taps 72–83 s, 7 long presses 84–97 s, then no touch.

`touch-raw-2026-11-27-partial.txt` (120 s): 22 s of circling, 13 flicks, then no touch.

`C <ns> <count> <ok>` lines (touchprobe `counter<ms>`): the controller frame counter at `0xD040`; `ok` 1 when its check value matches; `CE <ns>` a failed counter read.

`touch-counter-idle-2026-11-27.txt` (30 s, no touch): 83 frames/s, no INT.
`touch-counter-finger-2026-11-27.txt` (45 s): resting finger about 38 frames/s (INT about 38/s), slow circles 48–53 frames/s (INT 42–44/s).
`touch-counter-poll12-2026-11-28.txt` (30 s, no touch, `0xD000` read and acknowledged every 12 ms): 83.5 frames/s.
`touch-counter-idle-2026-11-28.txt` (30 s, no touch, counter only, control): 83.5 frames/s.

## `touchfw-2026-11-27/`: first configuration experiments

The captures behind the table in `docs/test-log.md`, 2026-11-27 (read that entry for why they are weak). `base166a-*` vendor image, `try166a-*` `cfg[0x66]` = 10 (still, circle, no finger; `-empty` runs missed the finger), `b4-vendor` / `b4-try` vendor against `cfg[0xb4]` = 170 (`.t0` holds the capture start), `b4-420-*` flash and `info` output of the `cfg[0xb4]` = 420 try and its revert, `*.show.txt` the `cstimg.py show` output of each image (configuration fields and checksum).

## `touch-2026-11-28/`: `0xD106`

`d106-before`, `d106-after`, `d106-rebound`: no-finger frame counter before and after sending the vendor driver's `0xD1 0x06`, and after rebinding the driver (`docs/test-log.md`, 2026-11-28).

## `touch-lab-2026-11-29/`: guided touch lab sessions

One folder per session of `tools/perf/touch-lab/` (`analyze.py` explains the fields):

- `blind-5-presets/`: vendor controller image (dead band 64); rounds A-D were `stock`, `new`, `new-p0-lat8`, `new-p0` (`*-order.json`), rated 2, 3, 3, 3; the `raw` round was skipped. Round D is the dead band 64 row of `docs/touch-controller.md`.
- `deadband-32/`, `deadband-16/`, `deadband-0/`: one round each after flashing `cfg[0xae]` = 32, 16, 0 (`16b2-*-flash.txt`), rated 4, 3, 4.

Each folder: `*-round<n>.json` the page's record of every task (pointer events, slider values, scroll positions, rating), `markers` the task start and end times on the panel clock, `raw-events.txt.gz` the controller's input events as logged by `tools/perf/rawtee` (`<sec.usec> <type> <code> <value> <name>`, CLOCK_MONOTONIC; converted from the 24-byte `input_event` records of `raw.bin`).

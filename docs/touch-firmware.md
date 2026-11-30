# CST226SE touch firmware: how it was read and how it works

How the controller's non-rewritable ROM was read on the development panel (2026-11-30), and a
complete reverse-engineered picture of how the whole touch firmware operates: the flash application,
the ROM runtime library, the scan engine, the touch pipeline, the I²C interface and the power/reset
behaviour. Builds on [touch-controller.md](touch-controller.md) (flash image, update protocol, I²C map)
and [touch-rom-read.md](touch-rom-read.md) (the pre-execution plan and the static evidence).

Addresses are absolute. Flash application = `0x0000–0x1DFF`. ROM runtime library = `0x8000–0xDFFF`
(dumped). A third region, the boot ROM, is **not** in the dump (see §9). Confidence is flagged where a
claim is inferred rather than read directly from instructions.

## 1. How the ROM was read (executed 2026-11-30)

The ROM is a separate code memory the application cannot reach over I²C on its own, and the `0xA0xx`
boot loader has no memory-read command. It was read by temporarily adding a read-only diagnostic window
to the application via the standard in-system update, then reading over I²C while the application ran,
then restoring the owner's firmware:

1. **Trampoline patch, built on the vendor image.** The flash I²C handler's unused "else" branch at
   `0x0e6c` was replaced with `bl 0x1980`; a 32-byte stub in the zero padding at `0x1980` implements a
   stateless window: reading I²C register `0xC000 + page` (`page = 0..0x3FF`) sets the handler's read
   base pointer to `page << 6` with index 0, so a read returns 64 bytes at absolute address `page·64`.
   The band `0xC000–0xC3FF` is otherwise unused, so the application behaves identically in normal use.
   Only three regions changed vs the vendor image (hook, stub, checksum `0xdf5511a8`). Tool:
   `tools/touchfw/cst-read-trampoline.py`.
2. **Reviews.** The image was reviewed independently three times (SAFE-TO-FLASH, no image change) and the
   reader tool once more after fixes. The patch writes only the application flash `0x0000–0x1DFF` with
   the proven `cstfw` sequence and never touches the ROM, so recovery to the owner image is the normal
   re-flash path.
3. **Read.** `tools/touchfw/cstrom.c` (driver unbound, chip running the trampoline): a self-test first
   reads flash `0x0000–0x1DFF` through the window and compares it byte-for-byte to the flashed image
   (PASS → the mechanism is proven); each window is read twice and accepted only if the two agree; the
   `0xD040` frame counter is checked around a dump to catch a reset. The ROM `0x8000–0xDFFF` (24576 B)
   was dumped twice byte-identically with no reset.
4. **Restore.** The owner firmware (`snap-P`, checksum `0x42098f28`) was re-flashed and bootloader-verified.

The dump is at `local/firmware/hynitron/rom/rom.bin` (git-ignored vendor material; sha256
`d677c79c8aa0ce3113d5f4ff7a9e3a92afc4ff5a5f84ac9276a7e8e7488deb25`). It covers `0x8000–0xDFFF`, includes
every ROM address the application references (calls up to `0xd516`, veneer table up to `0xDFE8`), and
ends in zero padding from ~`0xdfe8`. Read protection did not materialise: the CPU reads ROM normally.

## 2. Architecture: three code regions, one shared state

- **Flash application `0x0000–0x1DFF`** (rewritable): the reset vector, the main loop and state machine,
  the per-frame orchestration, the noise statistics, the report publisher, the configuration tables, and
  the interrupt handlers. Owns the reset vector once flash is mapped at 0.
- **ROM runtime library `0x8000–0xDFFF`** (non-updatable): the scan engine, the touch-processing
  pipeline, the I²C slave engine and command dispatcher, and the power/AFE/GPIO/NVIC setup. It has **no
  reset vector** and makes **no boot decision** — it is a library the application calls.
- **Boot ROM (not dumped, §9):** entered by reset before the application; runs the `0xA0xx` update
  listener and the flash checksum, then maps the application. Lives outside `0x8000–0xE000`.

**Stable ROM API — the veneer table `0xDF18–0xDFE8`.** The application is linked against 27 fixed
entry points, each `push {r4,lr}; bl <internal>; pop {r4,pc}`, so the ROM's internals can change without
breaking the flash app. Resolved mapping (veneer → internal):

```
df18→8c44 (I²C slave)   df20→cfe4 (IRQ3 group read)  df28→8452 (sleep step)   df30→8f4a (idle/WFI)
df38→887a (power svc)    df40→894c (report build)     df48→9378                df50→9e9c
df58→d49e               df60→b022 (detection driver)  df68→9116 (gesture)      df70→cdf4
df78→d516 (delay)       df80→cee8                     df88→d0ba (coord extract) df90→c2c8 (scan finalize)
df98→cb88 (baseline)    dfa0→ca68 (secondary scan)    dfa8→b3d0 (recalibrate)  dfb0→b6e6 (scan trigger)
dfb8→8e12 (frame start) dfc0→8fbc                     dfc8→8f8e                dfd0→8d80 (I²C init)
dfd8→b4b4 (AFE/timer)   dfe0→8e92                     dfe8→8e2c
```

**Shared RAM state.** One state struct is addressed by the app at base `0x20000a90` and by the ROM at
`0x20000ab0` (= app + 0x20). Key fields: `0x20000ae8` = pointer to the configuration table (a copy of
flash `0x1604`, so `cfg+N` ↔ flash `0x1604+N`); `0x20000ab1` scan done-flag; `0x20000ab2` mode byte;
`0x20000aa0` watchdog tick / wfi flag; `0x20000930 + 0x24·i` the 6-slot touch-track array; `0x20000010`
the report buffer (served as I²C `0xD000+`). At init the app stores several **callback pointers** (an
integer-divide routine and scale/edge helpers) into the struct; the ROM calls back into these flash
routines, so some arithmetic (division rounding, edge extrapolation) lives in flash, not ROM.

## 3. Boot, reset and the state machine

- **Reset** (flash vector `0x0000`: SP `0x2000036c`, reset `0x0435`) → `0x0434 → bl 0x03ba`.
- **`0x03ba`** calls init `0x01ce`, then runs a state machine on the mode byte `[state+2]`: mode 0 → run
  the per-frame main loop `0x02d8`; mode 6 → the sleep/idle handler (ROM `0x8452` via veneer `0xdf28`);
  it loops, re-dispatching as the mode changes. The `0xD1xx` commands move the chip between these states.
- **Init `0x01ce`:** registers the callback pointers, zeroes report state, sets the noise threshold to
  1000 (`0x3e8`), seeds a few config/GPIO fields, then runs the ROM init veneers
  (`0xdfe8/0xdfe0/0xdfd8/0xdfd0/0xdfc8/0xdfc0` → state-clear, AFE/timer setup `b4b4`, I²C slave init
  `8d80`, NVIC/IRQ enable). `8d80` programs the I²C peripheral `0x40002000` (timing, control `0xC1`,
  enable) and builds the 7-bit slave address from config (`(cfg[2]<<4)|cfg[1]`), plus SDA/SCL pin mux.
- **HardFault `0x0428`** writes `SYSRESETREQ` (`0x05FA0004`) to SCB AIRCR and spins → any fault reboots
  the chip. This is also why any bad trampoline or out-of-range read is self-recovering.

## 4. The per-frame main loop (`0x02d8`)

One iteration per frame; the loop ends in `wfi` (`0x0470`) waiting on the tick flag `0x20000aa0`. The
rate is **free-running and scan-bound** — no timer sets a frame period. Order (app call → ROM, confirmed):

1. `0xdfb8→8e12` **frame start / watchdog service**: feed the timer (`TIMER[4]=0`), reset the tick
   counter `0x20000aa0=0`, reprogram the timer reload via `b4b4`.
2. `0xdfb0→b6e6` **scan trigger**: program `AFE[0x108c]=cfg[0x69]|0x2b`, `AFE[0x1084]=8`, **`AFE[0x1080]=5`
   (START)**, select group-0 drive lines, apply phase masks.
3. `0xdfa8→b3d0` **recalibration** — gated to the **first frame only** (SAR gain calibration, thresholds).
4. `0xdfa0→ca68` **secondary scan mode** — gated off by `cfg[0x21]=0` (saves/restores AFE, alt pulses).
5. `0xdf98→cb88` **baseline / idle update** (maintains the baseline buffers at `0x20000370`).
6. `0xdf90→c2c8` **scan finalize / teardown** (collect, clear drive regs, health counter).
7. `0xdf88→d0ba` **coordinate extraction** (pure processing of the node array; no AFE access).
8. `0xdf68→9116` gesture/direction path; `0xdf60→b022` **detection driver**; `0xdf58→d49e`.
9. flash `0x12e0` **tracker** (→ ROM `0x9cb4/0x9ad0/0x98ac`, smoothing `0x95a4`); flash `0x96c`+`0xc32`
   **build report buffer** (→ ROM `0x88ce`×N, `0x8690`); flash `0x0568` **publish** + lower INT.

Interleaved are the flash noise statistics (`0x25c/0x4f2/0x68a/0x9fc`) over the 13×8 node array
(counters at `0x20000002/5`, threshold at `0x20000008` switching 1000↔6000, a re-scan on a noise
condition). The INT GPIO (port `0x40001000`, bit `cfg[0x26]=2`) is driven low when a report is ready.

## 5. Scan engine (AFE `0x40001080`)

Mutual-capacitance scan of 13 TX × 8 RX, **interrupt-driven and overlapped with compute**: `b6e6` starts
group 0; each group completes → **IRQ3 (`0x0137`) → ROM `cfe4`** reads that group's raw data (`b81a`,
right-shift + sign-extend into the node buffer) and, if groups remain, re-arms `AFE[0x1080]|=0x103` for
the next. By the time `d0ba` runs, all 13 groups are in. The low-level primitive `b866` writes
`AFE[4]=8; AFE[0]|=0x102` (start), clears the done-flag, and (blocking variant) spins up to 8000 iters.

AFE register roles (from the loader `b4d8`, effect-identical to flash `0x0180`, and all AFE writers):

| AFE reg | Role | Source |
|---|---|---|
| `0x1080` | scan control / START (`5` start, `0x102/0x103` arm) | `b6e6`, `cfe4` |
| `0x1082` | mode (`0x202`/`0x222` by `cfg[0x9c]`) | `b4d8` |
| `0x1084` | status / arm (`8` arm; IRQ3 sets bit7 = complete) | `b866`, IRQ3 |
| `0x1086` | **active-scan integration / accumulation count** = `cfg[0xb4]` u16 **339** | `b4d8` |
| `0x1088` | drive-pulse / sample count = `(cfg[0x66]<<8)|cfg[0x64]` = `0x1406` | `b4d8` |
| `0x108a` | clock divider / sample window = `cfg[0x65]` (4) | `b4d8` |
| `0x108c` | channel / CDAC gain select | `b6e6`, calib |
| `0x106e` | TX line code = `(cfg[0x68]<<8)|cfg[0x67]` = `0x0c0a` | `b4d8` |

Per-channel AFE addresses come from pointer tables in flash config (`0x172c–0x17f8`): RX-sense selects
`0x40001011/19/1d/21` and TX-drive regs `0x40001040–0x60`, terminated by `0x8000ffff`; drive polarity
from the table at `0x1924` paired with a `0x55555555` phase mask used in `d0ba`.

## 6. Touch pipeline (raw scan → report)

1. **Detection — `b022` → `ae7c`:** builds a differential image `diff = raw − baseline`, rejects
   `diff < cfg[0xa0+0xa]` (detect threshold), confirms each candidate with a 3×3 local-maximum test
   (`ad54`) and a finger-vs-edge/palm gate over a 9-cell window (`abf0`), up to `cfg[0xb]=6` points.
2. **Centroid & pixels — `a344` tail:** region-grows the cluster, computes a sub-node centroid in Q8
   node units `(Σ(idx·v)<<8)/Σv` (via the flash divide callback), then
   `pixel = (scale_axis × (centroid + edge_offset)) >> 16`, clamped to 0..480. Verified:
   **scaleX `cfg[0xc0]=15360 = 60·256` (8 RX × 60 = 480 → X is the RX axis); scaleY `cfg[0xc4]=9452 ≈
   (480/13)·256` (13 TX → Y is the TX axis)**. Amplitude = `Σv >> cfg[8]`. Stored to `0x2000091a+6·i`.
3. **Tracking — `0x9cb4/0x9ad0/0x98ac`:** builds an `m×N` city-block cost matrix `|Δx|+|Δy|` between
   existing tracks and new points, compensated by the mean global motion so a moving hand keeps its IDs;
   greedy minimum-cost assignment; unmatched new points are births, unmatched tracks decay. A **persistence
   down-counter `slot+0x07`, reloaded to `0x80 + cfg[0x20+0xd]` on every update**, is decremented on each
   frame a touch is not matched and the slot is freed only at 0 — this is the **"bridge false lifts"**
   behaviour that hides momentary scan dropouts. Match gates use `cfg[0x1c]=150` (distance) and
   `cfg[0x1d]=30` (jump) scaled by velocity/stationary state.
4. **Smoothing — `0x95a4`:** per point, a velocity IIR `v := (3v + d)/4`, a predicted position
   `new := (3(cur+v) + ref)/4`, then an adaptive weighted blend of raw/predicted/history where the
   correction is clamped to `cfg[0xa0+0xc]=160`: a big jump follows the raw position, a small jump is
   heavily smoothed. The strength operand selects responsiveness: the tracker calls it with **8** (gentle)
   during the update; the flash post-pass `0x10d6` calls it with **9** (stronger, less lag) and then
   reverts to the pre-smoothing position if the total move is below a jitter floor.
5. **Report buffer — `0x88ce`, 5 bytes per point** at `0x20000010` (I²C `0xD000+`):
   `+0 (id<<4)|(event<<1)`, `+1 X[11:4]`, `+2 Y[11:4]`, `+3 (X[3:0]<<4)|Y[3:0]`, `+4 pressure`. Then
   `0xD005` = finger count (bit7 = large-object/gesture), `0xD006 = 0xAB` data-ready marker, up to 6
   fingers. **Publish `0x0568`** writes the count, the `0xAB` marker, `0xD000=0x00`, and lowers INT; the
   host writes `0xD000=0xAB` to acknowledge. A config flag (`cfg[0x20+7]`) can swap X↔Y for orientation.

## 7. I²C interface and command dispatcher

The ROM slave engine `8c44` (and its flash mirror `0x0d58`) reads the host-written 16-bit register from
the peripheral at `0x40002000`, and routes by band: `0xD000–0xD050` report buffer (RAM `0x20000010`),
`0xD040` frame counter, `0xD1F0–0xD213`/`0xD220–0xD240` flash trailer (info mode), and `0xD100–0xD120`
to the command dispatcher **`0x8a28`**.

`0x8a28` is a 33-entry switch (via the Keil `__ARM_common_switch8` helper at `0xd53c`). Full command map:

| Reg | Action | Meaning |
|---|---|---|
| `0xD101` | mode = 7 | **info mode** |
| `0xD102` | SYSRESETREQ | software reset (undocumented) |
| `0xD104` | flags \|= 0x20 | undocumented flag |
| `0xD105` | flags \|= 0x08 | **deep sleep** request |
| `0xD106` | flags \|= 0x10 | vendor "after reset" flag |
| `0xD108/0A/0B/0C/0D` | mode = 2/1/3/4/5 + scan restart | scan sub-modes (undocumented) |
| `0xD109` | mode = 0 + re-enable wdt feed | **normal mode** |
| `0xD110/11/12` | mode = 0xC/0xB/0xA | factory / raw-data modes (inferred) |
| `0xD119/1A/20` | mode = 6 + marker 0xCD/0xEF/0xAB + restart | raw / diff / baseline stream select (inferred) |
| `0xD10E` | ROM no-op | watchdog reset is done by the flash app, not ROM |
| others (00,03,07,0F,13–18,1B–1F) | no-op | — |

**No `0xD1xx` command writes flash or any persistent state** — the only lasting effect is a CPU reset
(`0xD102`, or `0xD10E` via the app). The modes change only RAM (`0x20000ab2`) and the scan behaviour.

## 8. Timers, watchdog, power

The timer at `0x40000200` is a **per-frame watchdog**, not a frame pacer: `b4b4(n)` sets reload `n<<5`
(init `n=60` → 1920); IRQ1 (`0x00fa`) increments `0x20000aa0` each tick and feeds while `< 24`, and at
`≥ 24` ticks without a frame it stops feeding → hardware reset (the ESD/stuck-scan guard, visible to the
host as the `0xD040` frame counter halting). `8e12` zeroes the counter every frame. Deep sleep (`8f4a`,
veneer `0xdf30`) sets the SCB deep-sleep bit and `WFI`, waking on a configured source. The software delay
`d516(n)` is a pure busy-loop ≈ `n×38` inner iterations (absolute time depends on the unknown core clock),
used only in mode-change/settling paths, never in the per-frame loop.

## 9. What is NOT in the dump: the boot ROM

The `0x8000–0xE000` dump is the runtime library only. The `0xA0xx` boot loader is **absent** (searched:
no `0x55` checksum seed, no `0x1DFC`/`1919` flash-length constants, no enter-boot `0xAA`/erase `0xEE`
magic, no `0xA0xx` register decode, and **no flash-programming peripheral is mapped anywhere in the ROM**,
so nothing in this region can erase or program flash). The boot loader — the reset-time `A0 01 AA`
listener, the `0x55 + Σ LE32` flash checksum returned at `0xA008`, and the application-vs-boot decision —
lives in a separate boot ROM that was not captured. Reading it would need either a different window base
(if it is mapped in the CPU address space the app can reach) or hardware (SWD).

## 10. Report rate (the original goal)

Frame time ≈ scan time (13 sequential, interrupt-driven group scans overlapped with compute) + a
processing floor. The direct knob for the **moving-finger** rate is **`cfg[0xb4]` (u16 = 339) →
AFE `0x1086`**, the active-scan integration/accumulation count. This explains the 2026-11-27 experiment:
`cfg[0x66]` 20→10 sped up only the at-rest report (that byte drives the idle/baseline pulse count), while
the active scan is governed by `cfg[0xb4]`. Halving `cfg[0xb4]` (339→~170) is the single best first
experiment; secondary levers are `cfg[0x66]` (drive pulses), `cfg[0x65]` (divider) and the per-line table
`cfg[0x6f..0x85]`.

Realistic expectation: this plausibly brings the frame from ~18 ms toward ~11–14 ms (**≈ 70–90 Hz**).
**120 Hz (8.3 ms) from config bytes alone is unlikely**, because a fixed fraction of the frame is
ROM-fixed overhead that no config byte changes: the hardcoded `d516` settling delays, the 13 sequential
group scans with per-group IRQ re-arm, and the per-frame processing floor (noise stats + the `d0ba`
coordinate extraction over 104 nodes). Trade-off: SNR falls ≈ √(integration), so halving ≈ −3 dB, with
more rest jitter and edge/ghost sensitivity near the mains relay board, and thresholds
(`cfg[0xa4]`, the `d0ba` params) would likely need retuning — none documented. Any value that *lengthens*
a scan past 24 watchdog ticks causes a reset, so raise integration elsewhere only with care.

## 11. Provenance and confidence

Dumped and restored on the development panel 2026-11-30 (both flashes logged in
`local/touchfw-flash-count.txt`). Analysis from static disassembly (capstone, Thumb/Cortex-M0) of
`rom.bin` and the vendor flash image. High confidence: the memory/architecture split, the veneer API, the
per-frame order, the AFE register mapping and config→AFE wiring, the dispatcher command table, the report
layout, the smoothing/tracking algorithms, "no command writes flash", "bootloader not in this dump". Lower
confidence / inferred (flagged in the text): exact AFE start/mode bit encodings (no public datasheet),
the internal meanings of scan sub-modes, the factory/raw-data mode markers, the absolute `d516`/timer
time units (unknown core clock), and the exact scan-byte meaning of a few config fields.

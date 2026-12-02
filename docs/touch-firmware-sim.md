# Touch firmware simulator (CST226SE)

Status: milestone 1 of the implementation (issue #67, phase 1 of #66): engine and Cortex-M0 system model, the
vendor image and image S running from reset with the peripheral and host models, the per-function models of
`tools/touchfw/re/emu/` checked inside whole runs, the open test firmware with its self-tests, and the
fault-injection matrix. Lockstep, the recording-tool twin and the time-model fit follow (plan steps S4-S8). Tags as
in the other touch documents: **[C]** confirmed, **[I]** inferred, **[U]** unknown; "[C, sim]" marks an observation
of the simulator, not of the chip.

## Purpose

A "virtual chip" for the Hynitron CST226SE touch controller:

- runs a complete flash image (the vendor image, image S of the development panel, or our own build) together with the ROM dump, from the reset vector, with models of the peripherals on the live code path;
- drives it the way the host does (the kernel driver's I²C transactions, the INT pin);
- feeds the analog front end from synthetic touch scenarios or from raw frames recorded read-only on the panel;
- runs two images in lockstep on the same input and reports every difference the host can see.

Most firmware development and tuning then happens offline, and the single development panel is used only for final validation. Vendor images and the ROM are read from the git-ignored `local/` at run time. No vendor binary, dump, listing or data table is committed; models written from the disassembly of vendor code live under `tools/touchfw/re/sim/` and are marked as such. The simulator engine in `tools/touchfw/sim/` runs without them on the open test firmware; runs of vendor images need the wiring parameters from `tools/touchfw/re/sim/`.

## Files

| Path | Content | Provenance |
|---|---|---|
| `tools/touchfw/sim/chip.py` | CPU (unicorn 2.1.4, Cortex-M0 model), memory map, ARMv6-M instruction guard, optional alignment check, NVIC, exception entry and return with tail-chaining, `wfi` and deep sleep, faults and lockup, reset and boot window, cycle and time accounting, event queue, call watches | our own |
| `tools/touchfw/sim/periph.py` | timer and watchdog, GPIO and INT, system block, analog front end (digital part, trigger and busy variants), I²C slave event model (STOP and timing variants) | our own, from the register use documented in [touch-firmware.md](touch-firmware.md) §6-8 and the reference |
| `tools/touchfw/sim/host.py` | I²C master and host programs: mainline driver (probe, per-edge report read and acknowledge), frame counter reads, scripted commands | bus sequences of the GPL-2.0 mainline driver; no code |
| `tools/touchfw/sim/frontend.py` | `PanelModel` interface, a constant model and an affine fallback with test fingers | our own |
| `tools/touchfw/sim/system.py`, `core_scenarios.py`, `matrix.py`, `cstsim.py` | system assembly, the engine's scenarios, the fault-injection matrix, the command line | our own |
| `tools/touchfw/sim/tests/` | self-tests, the open test firmware `fw/testfw.c` and its builder `fwbuild.py` (clang, output in `out/touchfw-sim/tests/`) | our own; the test program was written by a session listed in the exposure register and is not a starting point for the firmware |
| `tools/touchfw/sim/requirements.txt` | `unicorn==2.1.4`, `capstone==5.0.7` with all wheel hashes | |
| `tools/touchfw/sim/stimulus.py`, `scenarios.py`, `replay.py`, `simmetrics.py`, `params-default.json` | frame source, scenario catalogue, replay, metrics (signal-processing expert; section to follow) | our own |
| `tools/touchfw/re/sim/vendor_params.json` | panel wiring and interface constants (TX/RX pin tables, channel registers, INT bit, I²C address) | describes the vendor firmware ([touch-firmware-config.md](touch-firmware-config.md) §2-3) |
| `tools/touchfw/re/sim/insitu.py` | adapters that run the `re/emu` models inside a whole run (V2) | describes the vendor firmware |

## Usage

Run from the repository root with `out/venv/bin/python -B` (`pip install --require-hashes -r
tools/touchfw/sim/requirements.txt`). Vendor images are looked up in `local/firmware/hynitron/` or in the directory
named by `TOUCHFW_LOCAL`.

| Command | What it does |
|---|---|
| `tools/touchfw/sim/cstsim.py selftest` | V1: core tests on the open test firmware (no vendor files; needs clang with the ARM target) |
| `tools/touchfw/sim/cstsim.py run --image S --scenario standard [--opt key=value ...]` | one run; writes `capture.txt` (touchprobe format plus the 28 report bytes), `mmio.txt` and `summary.json` to `out/touchfw-sim/run-<image>-<scenario>/` |
| `tools/touchfw/sim/cstsim.py check --images vendor S [--fault]` | V2: the per-function models inside whole runs; `--fault` plants each model's deliberate error |
| `tools/touchfw/sim/cstsim.py matrix --image S [--json FILE]` | V8: the fault-injection matrix of model choices |

Model options (`--opt`): `trigger` (`H-a`, `H-b`, `H-c`, `H-d`), `busy` (`restart`, `ignore`, `queue`),
`watchdog_k`, `reload_restarts`, `stop_event`, `i2c_timing` (`stretch`, `deadline`), `ram_policy` (`zero`, `kept`,
`random`), `ram_seed`, `take_point` (`block`, `instr`), `alignment_check`, `f_cpu_hz`, `flash_fetch_ws`,
`q_listen_us`, `timer_unit_us`, `timer_fixed_us`, `host_latency_us`.

## Design

### CPU and system model

unicorn runs the instructions; everything around them is written in Python [C, sim E1-E3, E9 of the plan]:

- **Instruction set.** Each new instruction is decoded once with capstone; anything outside ARMv6-M (32-bit
  encodings other than `bl`, `mrs`, `msr`, barriers and `udf.w`; `cbz`, `cbnz`, `it`) is a HardFault and a finding,
  because unicorn's Cortex-M0 model executes Thumb-2.
- **Exceptions.** Stacking of r0-r3, r12, lr, pc, xPSR with 8-byte realignment, EXC_RETURN `0xFFFFFFF9`/`F1`,
  IPSR, 2-bit priorities, PRIMASK, nesting and tail-chaining; HardFault on invalid EXC_RETURN, unmapped access,
  instruction guard or (optional) alignment violations; a fault inside HardFault is a lockup and ends the run. SVCall
  and `bkpt` end the run with a finding.
- **Take point.** `block` (default, fast): an interrupt raised by a timed event is taken at the next
  translation-block boundary; one made pending by a write (NVIC, I²C, AFE register) is taken after the writing
  instruction. `instr`: a per-instruction hook takes every interrupt at the first instruction boundary at which it
  is takeable, also after `cpsie`. Block mode can hide or create read-modify-write races between thread code and an
  interrupt (the self-test log of the test firmware showed one before write-triggered interrupts were made exact);
  own-firmware sign-off uses `instr`.
- **Time.** Integer picoseconds; Cortex-M0 cycle counts per instruction class (loads and stores 2, `push`/`pop` 1 + N,
  `pop {pc}` 4 + N, taken branch 3, `bl` 4, `mrs`/`msr`/barriers 4, exception entry and return 16, tail-chain 6
  [I]); the time of an MMIO access inside a block is the block start plus the cost of the instructions before it.
- **Sleep.** `wfi` sleeps until an enabled interrupt is pending (also with PRIMASK set); with SCR.SLEEPDEEP the
  timer stops (no watchdog in deep sleep, as measured) and an I²C address phase can raise IRQ2.
- **Reset and boot.** SYSRESETREQ, the watchdog or the host's reset line reset the core and peripherals; RAM follows
  `ram_policy`; the application starts 28 ms after reset release. The boot loader is not modelled: every host
  transaction before the application starts is refused and reported as `boot_window_traffic`, and the host models
  refuse any `0xA0xx` transaction.

### Peripherals

| Block | Model | Variants (option) | Open question |
|---|---|---|---|
| Timer `0x40000200` | a write to `0x4000020a` restarts the period `n·a + c` (a 0.993 ms, c 0.15 ms); expiry sets status, raises IRQ1 and counts the watchdog; a feed (`0x40000204`) clears it; with bit 5 of `0x40000200` a count ≥ K resets the chip | `watchdog_k`, `reload_restarts`, `timer_unit_us`, `timer_fixed_us` | G-SIM-20, G-SIM-21 |
| GPIO `0x40001000` | INT is bit 2 of the output register once the firmware has written it (pull-up high before); bit 0 of `0x40001006` enables the deep-sleep wake | | G-PWR-1 |
| AFE `0x40001010-0x4000109f` | registers stored; a start schedules completion after the duration of the `0x40001086` code (339 → 0.771, 360 → 1.975, 320 → 3.50, 170 → 1.146 ms measured; `0x11` → `q_listen`); at completion the panel model is called and the eight results are written to `+2` of the channel registers; IRQ3 if bit 8; TX rows decoded from the pin registers and the wiring parameters | `trigger` H-a (default: bit 0 enable, bit 1 start, bit 2 reset, strobes read back 0), H-b, H-c, H-d; `busy`; `q_listen_us` | G-SIM-22, G-TIME-5, G-SIM-4 |
| I²C slave `0x40002000` | one event at a time (9 address match, 1 byte received, 5 byte requested), IRQ4 while an event is outstanding and bit 7 of `0x40002002` is set; a command write ends the event; the next byte follows one byte time later (100 kHz) | `stop_event`, `i2c_timing` (`stretch`; `deadline` reports answers after one byte time) | G-SIM-26, G-I2C-9 |
| System block `0x40000000` | stored | `f_cpu_hz` | G-AFE-3, G-SIM-24 |

### Frame source interface

`PanelModel.convert(t0_ns, t1_ns, kind, tx_rows, afe, frame_seq) -> list[int]`, called once per conversion at
its completion; 8 u16 result values, columns 0-7. `kind` is assigned from registers only (`row`: drive bits 1-2 of
`0x4000103c` set and exactly one TX row driven; `listen`: drive bits clear; `single`: a start without the IRQ
enable, only under H-b; `other`). `afe` holds every AFE register value written so far and the channel register
addresses; `frame_seq` counts `0x4000020a` writes. One count is 2 LSB of a result. The model is a pure function of
its arguments and a seed. The signal-processing expert's `stimulus.PanelModel` implements it.

## Time model

24.19 MHz is calibration (it comes from the 100 000-pass ROM loop of the mode-1 offer timeout); the model is
under-determined, so four hypotheses are carried side by side and none is fitted to the INT-high-to-low path (R → F,
measured 0.66-0.70 ms on `cfg[0x01]` 48-127 images), which stays held out:

| Hypothesis | R → F vendor / S (plan E10) | R → F S, standard scenario (V8) |
|---|---|---|
| T1 one clock 24.19 MHz, no wait states | 0.553 / 0.569 ms | 0.592 ms |
| T2 mode-0 clock 2/3 of mode 1 | 0.829 / 0.853 ms | 0.887 ms (16.13 MHz everywhere) |
| T3 flash fetch +0.74 cycles per instruction | 0.574 / 0.594 ms | 0.628 ms |
| T4 one RAM wait state, 27.22 MHz | 0.601 / 0.617 ms | not modelled yet |

Calibration targets (idle and post-lift periods, the two timeout loops, q, `D1 0E` reset, bare-frame comb) and
held-out targets (post-reset INT time and width, R → F, touched periods, report read duration, dump-mode rates)
are fixed in the plan (§4); held-out misses stay here as "not reproduced".

## Validation status (milestone 1)

**V1, core self-tests** (`selftest`, 21 tests, 0.7 s): priorities, nesting (IRQ1 inside IRQ4 inside IRQ3) and
tail-chaining in both take-point modes; register preservation and 8-byte realignment across an exception
(`instr`); timer period and `wfi`; SYSRESETREQ; watchdog reset at the second (K = 1) and third (K = 2) expiry;
unaligned access and a Thumb-2 instruction ending in HardFault; AFE conversions identical under H-a, H-b, H-c;
I²C write, read and INT with the test firmware's own handler; boot-window traffic refused and reported; `0xA0xx`
refused; deep sleep stops the watchdog and bus activity wakes the chip; a 100-pass loop takes exactly 402 cycles in
both modes; the same output hash in two processes with different `PYTHONHASHSEED`; source rules (no vendor-derived
imports, no wall clock or unseeded randomness, no comments). All pass; the CI job runs them with the signal
expert's tests (63 tests, no vendor files).

**V2, per-function models inside whole runs** (`check`, scenario `standard`: calibration, a resting finger, a
moving finger, three fingers with a weak one, a palm-sized blob, a corner touch, a negative image, `D1 05`/`D1 06`
with recalibration, proximity enabled, frame counter reads; 7.6 simulated s per image):

| Image | Calls compared | Mismatches | Calls with an interrupt that changed the function's inputs |
|---|---|---|---|
| vendor | 63 190 over 21 functions (`frame_period`, `drop_weak_cands`, `baseline_drift`, `ref_minus_raw`, `noise_classify`, `row_spread_stat`, `raised_map_counter`, `noise_stat_cm`, `proximity`, `report_build`, `ref2_update`, `trk_smooth_post`, `tracker`, `cb_row`, `smooth`, `pin_mode`, `rx_pins_mode`, `rx_comp_load`, `noise_listen`, `detect_core`, `i2c_slave` per event) | 0 | 27 (excluded, counted) |
| S | 63 838 over the same 21 | 0 | 24 (excluded, counted) |

A call is excluded only when an interrupt changed one of the fields the model reads or writes during the call (I²C
reads overlapping the noise listen are common and harmless). With `--fault` the planted model error is caught for
15 of 21 functions; it is not exercised by this scenario for `drop_weak_cands`, `raised_map_counter`, `proximity`
and (vendor only) `smooth`, and the shared pin-mode fault cannot reach `rx_pins_mode` and `rx_comp_load`; these
need targeted scenarios (plan V9).

**V8, fault-injection matrix** (`matrix`, image S, 30 runs, 91 s on four workers):

| Choice | Result | Consequence |
|---|---|---|
| `0x40001080` trigger | H-a, H-b, H-c: identical host bytes and times; H-b also reports a first-frame `= 5` start before `0x40001086` is loaded; H-d: no conversion completes, no report, watchdog resets | H-d rejected; H-a/H-b/H-c indistinguishable with S on this scenario; own firmware must start conversions identically under all three |
| start while busy (H-b) | ignore: no report, watchdog resets; queue: post-reset pulse 12.73 instead of 12.11 ms, fewer reports | ignore rejected; queue against restart decided by the post-reset pulse |
| watchdog K | K = 0 resets every 88 ms; K = 2 puts the `D1 0E` reset 3.6 ms after the command | K = 1 (measured 1.3-2.5 ms) |
| timer reload restart | without restart the `D1 0E` reset comes 5.8 ms after the command | restart |
| STOP event | 208 instead of 210 reports: the extra event shifts transaction timing; no dumps in this scenario | decided by the recordings (dump timing and framing, `predictions-U2.json`) |
| RAM at reset | kept = zero after power-on; random: first report bytes `D001-D004` differ | decided by the recordings |
| take point | report counts equal, timing shifts by microseconds | `instr` for own firmware |
| I²C stretch or deadline | identical, no overrun | the vendor handler answers within one byte time |
| `q_listen` 30 / 60 / 120 µs | post-reset pulse 11.88 / 12.11 / 12.60 ms | `q_listen` is fitted on the bare-frame comb (C6) |
| CPU clock, flash wait states | R → F 0.592 (T1), 0.628 (T3), 0.887 ms (16.13 MHz) | held out (H2) |

**Run time** (macOS arm64, Python 3.15.2): image S with a finger and the kernel host about 1.6 s wall per
simulated second; with the in-situ checks about 2.1 s; `instr` mode about ×3.

## Open questions (provisional IDs)

| ID | Question |
|---|---|
| G-SIM-20 | timer: origin of the fixed term c, restart at reload, status layout |
| G-SIM-21 | watchdog count and enable semantics |
| G-SIM-22 | `0x40001080` bit semantics (H-a, H-b, H-c remain) |
| G-SIM-23 | register state at application start (left by the boot loader) |
| G-SIM-24 | CPU clock per mode and wait states (T1-T4) |
| G-SIM-25 | interrupt line semantics and acknowledges |
| G-SIM-26 | I²C peripheral between events (STOP event, prefetch, deadline) |
| G-SIM-27 | RAM at reset |
| G-SIM-28 | AFE register envelope |
| G-SIM-29 | replay fidelity limit |
| G-SIM-1, G-SIM-3, G-SIM-4 | transfer function, scan noise, listen conversion (signal-processing expert) |

## Related documents

- [touch-controller.md](touch-controller.md): entry point, panel procedures, experiment history.
- [touch-firmware.md](touch-firmware.md): architecture, interrupts, modes and dumps, route-A guide and staged test plan.
- [touch-firmware-algorithms.md](touch-firmware-algorithms.md), [touch-firmware-reference.md](touch-firmware-reference.md), [touch-firmware-config.md](touch-firmware-config.md), [touch-firmware-gaps.md](touch-firmware-gaps.md).
- [tools/touchfw/re/README.md](../tools/touchfw/re/README.md): the per-function emulation checks this simulator builds on.

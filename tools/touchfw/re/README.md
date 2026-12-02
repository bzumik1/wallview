# CST226SE reverse-engineering tools

`cstre.py` disassembles the controller's flash image and the ROM dump, annotates every instruction from
`symbols.tsv`, and checks the addresses in `docs/touch-*.md` against both. It reads only the git-ignored vendor
material under `local/` and writes only to the git-ignored `out/`; nothing it produces may be committed. The
documents it serves are the touch documents `docs/touch-*.md`: [touch-controller.md](../../../docs/touch-controller.md)
(entry point), [touch-firmware.md](../../../docs/touch-firmware.md) (architecture),
[touch-firmware-reference.md](../../../docs/touch-firmware-reference.md) (tables),
[touch-firmware-algorithms.md](../../../docs/touch-firmware-algorithms.md) (signal path),
[touch-firmware-config.md](../../../docs/touch-firmware-config.md) (configuration bytes) and
[touch-firmware-gaps.md](../../../docs/touch-firmware-gaps.md) (open questions).

## Setup

```
python3 -m venv out/venv && out/venv/bin/pip install capstone==5.0.7 unicorn==2.1.4
```

`unicorn` is only needed for the emulation checks in `emu/` (below). Verified with Python 3.15.2, capstone 5.0.7 and
unicorn 2.1.4 on macOS (arm64), 2026-12-01.

Inputs (defaults, override with `--flash` / `--rom` before the command):

- `local/firmware/hynitron/cst226se-vendor-0x03000001.bin`: vendor flash image (7680 bytes, sha256 `0496946b…bbf1`).
  Any other image of the same layout works, for example `snap-P.bin` (image S) or a `sweep-*.bin`.
- `local/firmware/hynitron/rom/rom.bin`: ROM `0x8000-0xDFFF` (24576 bytes, sha256 `d677c79c…eb25`). Without it only
  the flash image is analysed.

How both were obtained: `docs/touch-controller.md` ("Where the firmware is", "ROM read (2026-11-30)") and
`docs/touch-firmware.md` §1.

## Commands

Run from the repository root as `out/venv/bin/python -B tools/touchfw/re/cstre.py <command>` (below `$PY` stands for
`out/venv/bin/python -B`; `-B`, or `PYTHONDONTWRITEBYTECODE=1`, keeps Python from writing a `__pycache__` next to
the script; `.gitignore` ignores `__pycache__/` anyway):

| Command | What it does |
|---|---|
| `$PY tools/touchfw/re/cstre.py listing` | writes `out/touchfw-re/<image>.lst` (annotated listing of flash and ROM) and next to it `.functions.tsv`, `.xrefs.tsv` (every call, pointer, indirect call and resolved RAM/MMIO/cfg access with site, function, width and stored value), `.cfg.tsv` (static readers per configuration byte) and `.coverage.txt` (unreached spans, unused veneers, live and dead direct ROM calls) |
| `... func 0x12e0 0xd49e` | prints the annotated function that contains each address |
| `... xref 0x20000aa0 0x95a4` | every call, read, write, pointer and literal that refers to each address (`--block 0x40` also lists accesses inside the following bytes) |
| `... cfg 6a 6b 8c` | static readers of `cfg[0x6a]`, `cfg[0x6b]`, `cfg[0x8c]`; without arguments the whole main table |
| `... diff <a.bin> <b.bin>` | bytes in which two images differ, with the instruction and function or `cfg[]` index they belong to |
| `... check-docs [files]` | checks every `0x…` address, `cfg[0x..]` index, `dfXX→XXXX` veneer pair and gap ID (`G-…`) in `docs/touch-*.md` (or the given files) |
| `... check-symbols` | checks `symbols.tsv`: bad rows, conflicting names, code addresses that are not instructions, and lists functions with several callers that have no name yet |

`check-docs` prints one line per address that needs a look:

- `unknown`: a RAM or MMIO address that is not in `symbols.tsv`, or a gap ID that `docs/touch-firmware-gaps.md`
  does not define;
- `inconsistent`: a code address that falls in the middle of an instruction, an odd address that is not a Thumb
  function pointer, a veneer pair that does not match the ROM, a `cfg[]` index beyond the configuration area, a
  withdrawn `FW-nn` gap ID;
- `unreached`: a flash or ROM address that no static path reaches and no symbol names (wrong address, data, or dead code);
- `ambiguous`: a short form such as `0x1086` that is both a flash address and the low half of a named MMIO
  register (`0x40001086`), or a `0xD0xx` / `0xA0xx` value that is both an I²C register and ROM code; write the full
  MMIO address, put the word `flash` or `ROM` right before the address, or name the I²C register in `symbols.tsv`;
- `noreader` (only with `--noreader`): a `cfg[]` index with no statically resolved reader.

`--all` prints the addresses that check out too, with the function or symbol they resolve to. `--strict` makes both
check commands exit 1 when something needs a look. Exit 0 with "0 findings" is the state the docs should be in
before a commit.

## Emulation checks (`emu/`)

The scripts in `emu/` run ROM functions in the unicorn CPU emulator on the real flash image and ROM dump and compare
them with Python transcriptions of the pseudocode in `docs/touch-firmware-algorithms.md`, on random inputs. They take
the same `--flash` / `--rom` options and defaults as `cstre.py`, read nothing else and write nothing. Optional
positional arguments: number of cases, then the random seed (default 1). Exit 1 when a check fails.

Memory set-up shared by all checks (`emucommon.py`): flash at 0 and ROM at `0x8000` in one 64 KiB region, RAM
`0x20000000-0x20000fff`, `cfg_ptr` `0x20000ae8` = `0x1604`, the callback slots the function needs set to the vendor
callbacks (`0x045d`, `0x0465`, `0x0aa9`), and a return address `0xf000` where the emulation stops.

| Command (from the repository root, `$PY` = `out/venv/bin/python -B`) | What it checks | Expected output | Runtime |
|---|---|---|---|
| `$PY tools/touchfw/re/emu/check_detect.py [cases]` (default 2000; the documents quote 40000) | ROM `detect_core` `0xae7c` with `centroid` `0xa344`, `local_max` `0xad54`, `finger_gate` `0xabf0` and the flash callbacks, against `detect_model.py` (algorithms §10-§11): candidates, `cand_peaks`, candidate count, every `comp_map` byte, flag bit 2, `quiet_frames`. Random difference maps (Gaussian blobs on noise, single spikes, pre-set blob flags) and random `cfg[0x01]`, `0x18`, `0x19`, `0x1a`, `0x9b`, detection threshold, noise mask and edge slot | `cases N mismatches 0 {…}` (the dict counts candidates, scan modes, rejects, corner candidates and valley flags) | about 4 ms per case: 8 s for 2000, 170 s for 40000 |
| `$PY tools/touchfw/re/emu/check_cost.py [cases]` (default 5000) | ROM `trk_cost` `0x9cb4` against its transcription (algorithms §12.2): return value, live-slot count `k`, slot list `s2c`, cost matrix | `cases N mismatches 0` | 10 s for 5000 |
| `$PY tools/touchfw/re/emu/check_assign.py [cases]` (default 10000) | ROM `trk_assign` `0x9ad0` against its transcription (algorithms §12.2, ties included): the full 6-byte `c2s` result must be equal, and every result must have the minimum total cost of an exhaustive search. About half the cases use costs 0-3, so ties are frequent; costs stop at `0xfffe` (a row whose free candidates all cost `0xffff` makes the ROM reuse a stale index, which `trk_cost` never produces) | `cases N with many ties M mismatches against the transcription 0 not minimal 0` | 21 s for 10000 |

Who relies on them: `docs/touch-firmware-algorithms.md` §10, §11 ("Emulation check") and §12.2 (`trk_cost`,
`trk_assign`), and in `docs/touch-firmware-gaps.md` G-TRK-7 and G-TRK-3 (both resolved by transcription and
emulation), G-ROMAPI-8 and the route-B summary. To see that a check can fail, change a constant in
`detect_model.py` (for example add 1 to the result of `idiv`): `check_detect.py 300` then reports mismatches; in
`check_assign.py`, changing `< row_min` to `<= row_min` gives about 540 mismatches in 2000 cases.

### The rest of the signal path (`check_signal.py`)

`$PY tools/touchfw/re/emu/check_signal.py [--fault] <function | all> [cases] [seed]` runs one check, or all of them,
each comparing a ROM or flash function with a Python transcription of its pseudocode in `signal_models.py`. A check
writes the function's inputs (RAM, configuration variant, peripheral page) at random, calls the function once (or,
for the sequence checks, once per frame of a random sequence, carrying the state on), and compares every RAM and
register byte the documents say it writes. Output per check: `<name>: <function, section>: steps N mismatches 0`;
exit 1 if any check fails. `--fault` switches on a deliberate error in each model (the documents' earlier wording
where there was one, otherwise a one-constant change); every check must then report mismatches and the command exit
1. `all` with the defaults takes about 2.5 minutes. Verified 2026-12-01 with the defaults: 0 mismatches in every check;
with `--fault` every check fails.

| `<function>` | Code checked (algorithms section) | Inputs varied | Default (steps) | Runtime | `--fault` |
|---|---|---|---|---|---|
| `noise_listen` | `noise_listen` `0xcb88` with `rx_read` `0xb81a`, `rx_comp_load` `0xb660` (§3); conversions are stubbed: a write to `0x40001080` loads the next random result vector and sets `flags2` bit 0 | `cfg[0x13]`, `0x8e`, `0x10` (1-8), `0x0f`, `cfg16(0xa6)`, first frame (gain search) or later, register page | 2000 | 6 s | `lmin` off by one |
| `convert` | `convert` `0xb866` (§2.1), stubbed conversion: done, polled timeout, mode-6 abort | wait mode, `flags2`, `mode` | 1000 | 2 s | no abort on timeout |
| `pin_modes` | `pin_mode` `0xb75a`, `rx_pins_mode` `0xb524`, `rx_comp_load` `0xb660` (reference "Pin modes", algorithms §2.1) | function, `sel`, mode 0-4, pin, `key_select`, the whole `0x40001000` page | 3000 | 5 s | mode 1 sets `P` too |
| `cb_row` | flash `cb_row` `0x0e94` (§4) | `cfg[0x98]` 0/1/2, `cfg[0x01]`, `cfg[0xb2]`, the P/S neighbour patch, row, pass marker, first frame | 5000 | 10 s | filter average over 4 |
| `noise_classify` | `noise_classify` `0xb9d0` (§5), 40-frame sequences | listen min/max with noise, the level history, `neg_count`, `diag_c` | 300 × 40 | 2 s | threshold base off by one level |
| `ref_minus_raw` | `ref_minus_raw` `0xd0ba` (§6) | raw image with blobs and row offsets, reference, row masks, parity, `cfg[0x01]`, `0xb2`, `0x9a`, frames since calibration | 4000 | 10 s | `below / 4` |
| `row_spread_stat` | flash `row_spread_stat` `0x025c` (§7.1) | `line_cal`, `comp_map` | 3000 | 5 s | sum off by one |
| `raised_map_counter` | flash `raised_map_counter` `0x04f2` (§7.2) | `map_hist1` with 255s and low rows, frame counter, palm hold-off | 3000 | 5 s | palm gate ignored |
| `noise_stat_cm` | flash `noise_stat_cm` `0x068a` (§7.3) including the statistics words `0x20000890-0x200008a7` and the recalibration paths | difference image (blobs, palm, negative images), `row_spread`, `neg_peak`, raised frames, palm, frame counter | 4000 | 15 s | subtracts the full row mean |
| `baseline_drift` | `baseline_drift` `0xcee8` (§8) | difference image, reference, `quiet_frames`, `drift_block`, accumulators, `cfg[0x01]` | 4000 | 7 s | the earlier gate `frames_since_reset < 5` |
| `drop_weak_cands` | `drop_weak_cands` `0xa14c` (§10) | 0-6 candidates, peak values, `detect_thr` | 5000 | 9 s | the earlier "remove every weak candidate" |
| `ref2_update` | `ref2_update` `0x9fb0` (§10), vendor path only (`diag_c < cfg[0x2c]`; the IIR branch is not modelled) | `quiet_frames`, `ref2`, `map_hist1`, `comp_map` | 3000 | 5 s | copy on the 28th frame |
| `smooth` | `smooth` `0x95a4` on one slot record (§13) | `k` 3/5/8/9, age 1/2/5/127/200, positions and velocities near and far, `cfg[0x97]`, `cfg16(0xac)` | 5000 | 10 s | `w = e` instead of `max(e, D >> 4)` for `k` = 8 |
| `trk_smooth_post` | flash `trk_smooth_post` `0x1086` on six random slot records (§12.5) | ids incl. free and out of range, flags, state 0/1/`0x20`, hold 0-4 and matched, ages, `touch_count`, `young_limit`, `cfg16(0xae)` | 4000 | 9 s | the earlier `state = 0x20` kept across frames |
| `tracker` | flash `tracker` `0x12e0` with `trk_rule` `0x1222`, `trk_smooth_post` `0x1086` and the ROM `trk_cost`, `trk_assign`, `trk_update` `0x98ac`, `smooth` `0x95a4` (§12, §13), 40-frame sequences of 0-4 moving fingers with dropouts, jumps and (0,0) candidates | `cfg16(0xae)`, `cfg[0x2d]`, `0x97`, `0x1c`, `young_limit`, `level_class`, mode 5 | 400 × 40 | 4 s | the earlier `state = 0x20` kept across frames |
| `proximity` | flash `proximity` `0x09fc` (§15), 30-frame sequences | node counts around the thresholds, enable byte, hold, `cand_count`, GPIO byte | 200 × 30 | 1 s | threshold 11 |
| `report_build` | `report_build` `0x894c` with `point_encode` `0x88ce` and `diag_tail` `0x8690` (§16) | slots, `touch_count`, key state, diagnostic bytes, `cfg[0x27]`, the 81-byte buffer | 4000 | 7 s | trailing `0xAB` only from three points |
| `frame_period` | `frame_period` `0xd49e` (§17) | flags, key state, `quiet_frames`, `period_hold`, period | 20000 | 29 s | idle switch one frame late |

Not checked by emulation (they need a model of the analog front end or of the I²C host, or they are compositions
of checked parts; the I²C slave handler itself is checked by `check_i2c.py`, below): `prescan_setup` `0xb6e6`, `main_scan` `0xc2c8` / `scan_passes` `0xc0fc` / `irq3_line_done`
`0xcfe4`, `recal` `0xb3d0` with its calibration helpers, `afe_idle` `0xb738`, `detect` `0xb022` (calls checked
functions), `publish` `0x0568`, the frame loop, and the paths that are off in the vendor configuration (keys,
gestures, secondary scan, mode 6, `cfg[0x22]` ≠ 0). `docs/touch-firmware-gaps.md` G-ROMAPI-8 keeps that list.

### The I²C slave handler (`check_i2c.py`)

`$PY tools/touchfw/re/emu/check_i2c.py [--fault [NAME]] [--rom-dispatch] [--c | --c-object FILE] [--entry vector]
[--report A --frame-counter A --halt-flag A] [cases] [seed]` checks the flash I²C slave handler `i2c_slave`
`0x0d58`, entered as on the chip through `irq4_i2c` `0x014a`, against its transcription in
`docs/touch-firmware.md` §8.2 (per-event table) and §14.5 (C). It is a separate script and not an entry of
`check_signal.py`, because it drives a sequence of peripheral events rather than one call on prepared RAM: reads of
`0x40002004` and `0x40002006` are answered from a script of bus events (status and data), and every access is
logged in order.

A case starts from random RAM (with the window base and index set to states the handler can reach) and runs 1 to 12
random host transactions, each split into the events the slave sees: register writes with 0-3, up to 0x60 or 250-300
data bytes (the last for the 8-bit byte count wrap), write-then-read with reads past the `0x51` cap, plain reads,
one- to three-byte writes, out-of-window and window-edge addresses (`0xD050`/`0xD051`, `0xD120`/`0xD121`,
`0xD213`/`0xD214`, `0xD240`/`0xD241`, ...), `0xD040` snapshots, `D0 00 AB` acknowledges, `0xD1xx` commands (`D10E`
and the other common ones boosted), other status codes, status values with bits 4-5 set, 16-bit status and data
values with bits 8-15 set (not for the register high byte, which becomes the index), address bytes with random upper
bits, and whole transactions in the polled-mode branch of `0x014a`.

What is compared, after every event, with the Python model (a line-by-line transcription of the C):

- one ordered log of every access to the peripherals `0x40000000-0x4000ffff` and the core page
  `0xe000e000-0xe000efff` (by any code), of every RAM access and flash write by the handler code (code below
  `0x8000`, so the handler, its wrapper or the code under test), of flash reads in `0x1d00-0x1e3f` (the trailer
  windows), and of the calls into ROM `d1xx_dispatch` `0x8a28` and `timer_load` (veneer `0xdfd8`) with their argument;
  each access with its address, width (8, 16 or 32 bit) and, for writes, the value. Every byte returned to the host
  is a write to `0x40002006` in this log;
- that the handler returned: the return address reached within 200 000 instructions, the stack pointer restored,
  r4-r11 (set to random values before the call) preserved; an emulator fault counts as a mismatch;
- all of RAM `0x20000000-0x20000fff` (the emulator's stack is mapped at `0x30000000`, outside it);
- after every case, all of `0x0000-0xffff` (flash and ROM image).

Not compared: the RAM accesses the ROM code makes inside `0x8a28`/`0xb4b4` (their result is in the RAM snapshot), and
timing. The run stops after 200 mismatches.

| Option | What changes |
|---|---|
| (none) | the two ROM calls are stubs that only record their argument |
| `--rom-dispatch` | the real ROM `0x8a28` and `0xb4b4` run, against a model of them (`touch-firmware.md` §9.1) including their peripheral reads and writes and the `D102` `SYSRESETREQ` write, which ends the case; in addition 2000 direct calls of `timer_load` with random arguments (`timer_load direct 2000 mismatches N`) |
| `--c` | builds `irq4_i2c` and `i2c_slave` from the C block of `docs/touch-firmware.md` §14.5 with `clang --target=armv6m-none-eabi -mcpu=cortex-m0 -mthumb -ffreestanding -fno-pic -Os -c` (with `report`, `frame_counter`, `halt_flag` at the `--report`/`--frame-counter`/`--halt-flag` addresses, default the vendor layout), places `.text` in the zero padding at `0x1980` and enters at `irq4_i2c`; needs a clang with the ARM target (Apple clang works) |
| `--c-object FILE` | as `--c`, with `.text` of a given ELF object (one `.text` section; calls between functions in it are resolved, any other relocation is refused); enters at `irq4_i2c`, or, if the object has only `i2c_slave`, at the vendor `0x014a` with its call at `0x0168` pointed to it |
| `--entry vector` | enters through the IRQ4 vector of the `--flash` image: for a built route-A image, so that the flashed artifact itself is checked (with `--report` etc. if its layout differs from the vendor's) |
| `--fault [NAME]` | plants one error in the model; the check must then fail. `NAME`: `cap` (default; cap `0x52`), `count_wrap` (count saturates at 255), `d10e_order` (tick before `timer_load(1)`), `d1f0_bound` (window ends at `0xD212`), `seed` (`0xD040` check-sum seed `0xa4`), `status_mask` (mask `0xff`), `tail_order` (`0x10` before the count update), `no_truncation` (register without the 16-bit truncation) |

Output: `i2c_slave: <code>, <dispatcher>: cases N events E bytes returned B mismatches M {...}`; the dictionary counts
the transactions, the count wraps, the `D102` resets, the events with bits 8-15 set, the distinct command values
`0x00-0x20` reached, and every path of the §8.2 table (`address_write`, `address_read`, `send_byte`, `send_filler`,
`register_high`, `command`, `command_d10e`, `d040_snapshot`, `window_d000`, `window_d1f0`, `window_d220`,
`out_of_window`, `data_stored`, `data_dropped`, `other_event`, `polled_mode`). Exit 1 on a mismatch.

Verified 2026-12-01 (macOS arm64, defaults 1000 cases, seed 1, about 240 000 events): `mismatches 0` without options
(18 s), with `--rom-dispatch` (23 s), with `--c` (clang build of both functions, 400 bytes), with
`--c --rom-dispatch`, and with `--entry vector` on the vendor image; every `--fault NAME` fails (exit 1). The 14
mutations of the 14.5 C used in the review of PR #47 (access order, byte instead of half-word accesses, a hang after
`D10E`, missing truncation, `tick` before `timer_load`, a saturating count, a stray GPIO, RAM or flash write, an
extra peripheral read) all fail.

## Simulator material (`sim/`)

`sim/` holds the parts of the touch firmware simulator that describe the vendor firmware: `vendor_params.json`
(panel wiring and interface constants from `docs/touch-firmware-config.md`) with its local check
`test_vendor_params.py`, `insitu.py` (adapters that run the `emu/` models at every call of the corresponding
function inside a whole simulated run, with one planted fault each), `mutants.py` (the mutation population and the
calibration images of the vendor image), and the signal expert's `study_hold.py` and `simdeep.py`. The engine itself is in
`tools/touchfw/sim/` and runs without this directory on the open test firmware; usage and validation are in
[docs/touch-firmware-sim.md](../../../docs/touch-firmware-sim.md).

## Bare-frame combs (`rr_combs.py`)

`python3 -B tools/touchfw/re/rr_combs.py [--q 0.771] [--period 9.08] [--rev REV] <capture> ...` reads `touchprobe`
captures (the `R` lines, INT rising edges in ns) and needs only the Python standard library and `git`. A capture is a
file path, or a name under `tools/perf/captures/touchfw-sweep-2026-11-29/captures/` (without `.txt.gz`), read from
the working tree or, while PR #24 is not merged, with `git show REV:…` (default
`origin/claude/project-thread-3bjdnn`). It writes nothing. Per capture it splits the `R → R` intervals below
`T + 2.5 q` by the interval before them (above `T + 2.5 q` = overrun) and prints the phase modulo q of each class
(back-to-back comb `B + c q`; timer-paced comb `T + k q`, where the phase of `interval − T` is near 0); over all
captures it counts consecutive timer-paced pairs `(k1, k2)` with `k = round((interval − T) / q)`.

Used for G-SIG-5 (`docs/touch-firmware-gaps.md`) and `docs/touch-firmware-algorithms.md` §2.5. Expected
(2026-12-01, under a second each):

- the eight A finger captures with `cfg[0x01]` 48-127: `sweep-01605-127-finger-182506 sweep-01605-127-finger-190925
  sweep-01605-48-finger-185614 sweep-01605-48_0169c-1-finger-190001 sweep-01605-48_0169c-1-finger-191811
  sweep-01605-48_0169c-1-finger-192304 sweep-01605-48_0169c-1-finger-192815 sweep-01605-64_0169c-1-finger-191456`
  → `k1 + k2 = 0: 1641 of 1987 (82.6 %)`;
- S at `cfg[0x01]` = 127: `sweep-snap-P-01-127-finger-003451` → `k1 + k2 = 0: 5885 of 7206 (81.7 %)`.

## How the analysis works

- Code is found by recursive descent from the 21 vector-table words, the 27 ROM veneers (`0xDF18-0xDFEF`), every
  `bl`/`b` target, every odd literal-pool word that points at undecoded code (callbacks such as `0x0e95`), and,
  last, every flash or ROM address named in `symbols.tsv` that nothing else reaches. Functions found only through
  that last step are reported as having no live static path (`coverage.txt`; for example the Keil start-up code at
  `0x0054` and the dead functions `0x0b1e` and `0x0c32`).
- The Keil switch helper `0xd53c` (`bl` followed by a byte table) is recognised from its instruction pattern and
  its case targets are followed.
- Register values are tracked per function by constant propagation over the control-flow graph: literal loads,
  `adr`, `movs`/`adds`/`subs`/`lsls`/`lsrs` with known operands, stack slots (`push`/`pop`, `str`/`ldr [sp, #n]`,
  `sub`/`add sp`), and RAM words that every resolved write sets to the same pointer (the configuration pointer
  `0x20000ae8` → `0x1604`, the callback slots, the table pointers `0x20000a8c-0x20000a9c`). Where two paths meet
  with different addresses the register keeps up to four alternatives (shown as `(alt)` / "one of several"); a
  pointer that walks an array in a loop is widened to its start address and its accesses are listed as
  `+index`. A load or store whose base is known is annotated with the RAM variable, MMIO
  register or `cfg[0xNN]` index; a store of a Thumb function pointer is recorded as a callback registration, and a
  `blx` through a register loaded from such a slot is resolved to the callback (for example `0xab3e` in the ROM
  centroid calls `0x0aa8` through `0x20000abc`).
- Not resolved: pointers that arrive as function arguments, and the extent of an indexed or array access (only its
  start is recorded, so `cfg[0x33]` inside a table starting at `cfg[0x32]` shows no reader). A callee is assumed to
  write only the stack word whose address it receives. A `cfg[]` byte without a static reader may still be read;
  `cfg` and `check-docs --noreader` say "no static reader found", never "unused".

## symbols.tsv

Tab separated, one header row, columns `address region name role confidence doc`:

- `address`: hex, either one address or an inclusive range `0xSTART-0xEND` (blocks, tables, register windows).
  Function addresses are even (no Thumb bit). Annotations name an address inside a range as `name+0xOFF` only for
  ranges shorter than 1 KiB; longer ranges only count as known for the checks.
- `region`: `flash`, `rom`, `ram`, `mmio` or `i2c` (I²C register numbers such as `0xD040` or `0xA003`, which
  overlap ROM addresses numerically).
- `name`: snake_case, the name used in the docs where one exists; `v_<name>` for a veneer, `lit_<name>` for a
  literal-pool word, a `_site` or descriptive suffix for an instruction inside a function.
- `role`: one line, with the evidence that matters (registers, values, callers).
- `confidence`: `[C]` confirmed from instructions or measurement, `[I]` inferred, `[U]` unknown or disputed; split
  where the parts differ, for example `[C] writes, [U] meaning`.
- `doc`: the document that describes it.

Append rows, keep one name per address, and run `check-symbols` after editing. The file holds names and roles
only, never bytes or listings of the vendor code.

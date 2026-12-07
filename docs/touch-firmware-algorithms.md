# CST226SE touch firmware: signal path and algorithms

A specification of what the vendor firmware (flash application `0x03000001` plus the ROM runtime library
`0x8000-0xDFFF`) does to turn the 13 × 8 mutual-capacitance sensor of the NSPanel Pro 86 into touch reports,
written so that it can be reimplemented. Architecture, memory map, interrupts, I²C protocol and the ROM API
contract are in [touch-firmware.md](touch-firmware.md) and [touch-firmware-reference.md](touch-firmware-reference.md);
every configuration byte named here is described in [touch-firmware-config.md](touch-firmware-config.md); the
experiment history is in [touch-controller.md](touch-controller.md).

## 0. Conventions

- Addresses are absolute: flash `0x0000-0x1DFF`, ROM `0x8000-0xDFFF`, RAM `0x2000xxxx`, peripherals `0x4000xxxx`.
  Inside code blocks and in the reader lists a ROM address may drop the `0x` (`c0fc` = `0xc0fc`).
- Names: functions and RAM variables carry the names of
  [`tools/touchfw/re/symbols.tsv`](../tools/touchfw/re/symbols.tsv), the one name set of all touch documents, with
  the address on first use in a section. Code blocks use the same function names; for RAM variables they use the
  short names of the table below, each mapped once to its symbols.tsv name.
- Confidence: **[C]** read from the instructions (or measured, with the capture named); **[I]** inferred (code
  and measurements fit, or a physical interpretation of confirmed code); **[U]** unknown or disputed. Physical
  interpretations are always [I] and are kept in separate "Interpretation" paragraphs.
- Pseudocode blocks carry one of two tags. **[C, emulation: `<check>`]**: the block was run next to the ROM or flash
  code with that check of [`tools/touchfw/re/emu/`](../tools/touchfw/re/emu/) (unicorn, random states, 0 mismatches,
  and the check fails on a deliberate model error); it is bit-exact for the fields the check compares. **[C, read]**:
  transcribed from the instructions and not executed; treat it as a careful reading, not as bit-exact. In round 6
  three read-only blocks (§8, §10 `drop_weak_cands`, §12.5) turned out wrong when emulated.
- `cfg[n]` is the byte at flash `0x1604 + n` (the ROM reads it through the pointer at `0x20000ae8`, (`cfg_ptr`), which `app_init`
  `0x01ce` sets to `0x1604` [C]). `cfg16(n)` / `cfgS16(n)` are little-endian u16 / s16 at `0x1604 + n`,
  `cfgS8(n)` a signed byte. Vendor values are given in brackets, for example `cfg[0x01]` (12).
- Geometry [C]: `cfg[0x03]` = `cfg[0x06]` = 13 rows (TX, driven lines, the reported **Y** axis), `cfg[0x04]` =
  `cfg[0x05]` = 8 columns (RX, sensed channels, the reported **X** axis). A node is `(row, col)`, index
  `row * 8 + col`. Every per-node array below is `[13][8]`, row-major.
- "Raw" is the converted value of a node (u8 after scaling, larger = more mutual charge); "difference" `d` is
  `reference - raw` (s16, positive = touch, because a finger removes mutual charge). [C] for the arithmetic;
  "positive = touch" is [I] from all on-panel data (a finger raises `d`).
- Pseudocode is C. Integer division `/` truncates toward zero (the flash helper `aeabi_idivmod` `0x1454`,
  used through the callbacks `cb_div_ptr` `0x20000ab4` (`0x045d`, quotient) and `cb_mod_ptr` `0x20000ab8` (`0x0465`, remainder)) and
  **returns 0 for a zero divisor** (branch `0x1510 → 0x1588 → 0x1590`: `movs r0,#0`), while the remainder callback
  then returns the dividend (`pop {r1, pc}` at `0x1598`) [C; emulated: `0x045d(7, 0)` = 0, `0x0465(-7, 0)` = -7]. `%`
  takes the sign of the dividend. `>>` on signed values is arithmetic.
- `REG8(a)` / `REG16(a)` is the 8-bit / 16-bit peripheral register at absolute address `a` (all AFE registers are
  in `0x40001010-0x40001094`).
- `S` is the state block at `0x20000ab0` (`flags`; `S[1]` = `flags2` `0x20000ab1`, `S[2]` = `mode` `0x20000ab2`).
  Its bytes and words used here: `S[0]` flags (bit 0 recalibration request, bit 1 touch in previous frame, bit 2
  touch in this frame), `S[1]` (bit 0 conversion done, bit 2 row parity), `S[2]` mode, `S+0x10` row callback
  (`cb_row_ptr`), `S+0x14` AFE loader callback (`cb_afe_ptr`), `S+0x1a` (`scan_active` `0x20000aca`) chain flag,
  `S+0x1c..0x2c` noise masks (§5), `S+0x38` config pointer (`cfg_ptr`).

RAM variables of the signal path [C] (who writes and reads them is in the sections below). The "code" column is
the short name used only inside code blocks:

| Address | symbols.tsv | Code | Type, size | Content |
|---|---|---|---|---|
| `0x20000668` | `raw_diff` | `map` | s16 [13][8] | per frame first the raw samples (u16 ≤ 255), then in place the difference image |
| `0x20000398` | `ref_map` | `ref` | u8 [13][8] | reference (baseline) |
| `0x2000044c` | `map_hist1` | `hist1` | u8 [13][8] | last raw sample of each node (also the filter history) |
| `0x200005b4` | `map_hist2` | `hist2` | u8 [13][8] | filter history (previous sample or previous average) |
| `0x20000500` | `ref2` | `ref2` | u8 [13][8] | second reference, used only with `cfg[0x22]` ≠ 0 (off) |
| `0x200007d0` | `comp_map` | `comp` | u8 [13][8] | bits 0-5: per-node compensation code; bits 6-7: per-frame "used by a blob" flags |
| `0x20000884` | `line_cal` | `line_cal` | u8 [13] | per-row value for AFE register `0x4000108c` |
| `0x20000370` | `listen_mean` | `lmean` | u8 [8] | noise listen: mean of max and min per column |
| `0x2000037a` | `listen_noise` | `lnoise` | u8 [8] | noise listen: smoothed peak-to-peak per column |
| `0x20000384` | `listen_acc` | `lacc` | u16 [8] | noise listen: IIR accumulator |
| `0x20000688` / `0x20000698` / `0x200006a8` | `listen_min` / `listen_max` / `listen_sample` | `lmin` / `lmax` / `lsamp` | s16 [8] each | listen min, max, last sample; they live in the `raw_diff` slots of rows 2, 3, 4 and are overwritten by the scan of those rows |
| `0x20000a24` | `listen_gain` | `listen_gain` | u8 | listen gain (§3) |
| `0x20000a38` | `line_request` | `scan_mask` | u64 | rows to convert in the current pass |
| `0x20000a40` | `line_forced` | `forced_mask` | u64 | rows forced into pass 0 of the next frame |
| `0x20000aa8` | `lines_done` | `done_mask` | u64 | rows converted in the current pass |
| `0x20000a1c` | `cur_line` | `cur_row` | u8 | row being converted |
| `0x20000000` | `rowcb_last_line` | `pass_marker` | u8 | highest row seen this frame, `0xff` once a re-scan started |
| `0x20000a1b` | `frames_since_reset` | `frames_since_cal` | u8 | frames since `state_reset` `0x8e92` (1 after init and every calibration, cap 200) |
| `0x20000adc` | `noise_mask` | `noise_mask` | u32 | columns with listen noise ≥ `cfg[0x11]` |
| `0x20000ad0` / `0x20000ad4` / `0x20000ad8` | `noise_mask12` / `noise_mask16` / `noise_mask32` | `mask12` / `mask16` / `mask32` | u32 | noise level masks (§5) |
| `0x20000ac8` | `noise_level` | `prev_level` | u8 | noise level of the previous frame |
| `0x20000a48` / `0x20000a49` / `0x20000a4a` | `level_class` / `young_limit` / `noise_hold` | same / same / `noise_hold` | u8 | §5, §12 |
| `0x20000a1a` | `detect_thr` | `det_thr` | u8 | adaptive detection threshold (§5, §6) |
| `0x20000a16` / `0x20000a18` | `drift_acc_pos` / `drift_acc_neg` | `cm_pos` / `cm_neg` | s16 | drift accumulators (§6, §8) |
| `0x20000a31` | `period_hold` | `idle_flag` | u8 | idle-switch handshake (§6, §17) |
| `0x20000a1d` | `quiet_frames` | `idle_frames` | u8 | frames without a detected touch (§17) |
| `0x20000aca` | `scan_active` | `chain` | u8 | IRQ3 chains rows while ≠ 0 |
| `0x20000a21` | `key_select` | `alt_flag` | u8 | 1 while the alternate (key) channels are scanned |
| `0x20000001` / `0x20000002` / `0x20000005` / `0x20000008` | `row_spread` / `palm_holdoff` / `raised_frames` / `neg_peak` | `row_spread` / `palm` / `raised_frames` / `neg_peak` | u8 / u8 / u8 / u16 | flash statistics (§7) |
| `0x20000a1f` | `cand_count` | `cand_count` | u8 | candidates found this frame |
| `0x2000091a + 6i` | `candidates` | `cand[i]` | {u16 x, u16 y, u16 amp} [6] | touch candidates of this frame |
| `0x2000090e + 2i` | `cand_peaks` | `cand_peak[i]` | {u8 col, u8 row} [6] | peak node of each candidate (byte 0 column, §11) |
| `0x2000093e + 36i` | `slot_records` | `slot[i]` | struct [6] | tracks (§12) |
| `0x20000a23` | `touch_count` | `pressed_count` | u8 | touches listed in the report (§12.5) |
| `0x20000006` | `no_cand_frames` | `no_cand_frames` | u16 | frames without a candidate, cap 1000 (§12) |

Locals of a code block (`marks`, `rows`, `neg_count`, `pos_cols`, ...) are defined where they are used; a RAM
address is given in a comment where one exists. Addresses without a symbols.tsv row of their own (for example
`0x20000a30`, `0x20000acc`, `0x20000ae4-0x20000ae6`) are named by address in prose.

### 0.1 Per-step interface (for a reimplementation without the ROM)

Every step of §1 as a pure function of its inputs and persistent state. Types: `u8`/`s8`/`u16`/`s16`/`u32`/`s32`
as stored in RAM; arithmetic inside a step is 32-bit unless a column says otherwise; "sxth" means the code truncates
an intermediate to s16 (wraps, no saturation) [C, with the emulation or read tag of the section cited].

| Step (§) | Inputs | Outputs | Persistent state (address: type) | Integer rules that matter |
|---|---|---|---|---|
| Noise listen (§3) | AFE results of 8 + 1 conversions; `cfg[0x10]`, `0x0f`, `0x13`, `0x67`, `0x8e`, `cfg16(0xa6)` | `listen_min`, `listen_max` per column | `0x20000688`, `0x20000698`, `0x200006a8`: s16[8]; `0x20000a24` listen gain: u8 (frame 1 only) | samples `= reg >> cfg[0x0f]`, clamped to 255; min/max signed compare; gain step `g/2 + g/4` (unsigned shifts) |
| Main scan (§2.3) | `line_forced`, parity `S[1]` bit 2, `noise_mask` of the previous frame, `line_cal`, `comp_map`, `cfg[0x6f+row]` | `raw_diff` rows (raw u16 ≤ 255), marks | `0x20000a38`/`0x20000a40`/`0x20000aa8`: u64; `0x20000a1b`: u8 (cap 200); `0x20000a1c`: u8 | passes = `cfg[0x99] >> 1` (logical) when `noise_mask` = 0, minimum 2; `lines_done` test uses `1 << row` in 32 bits |
| Row callback (§4) | raw samples of one row, row, pass marker | marks; filtered samples in place | `map_hist1`/`map_hist2`/`ref_map`: u8[13][8]; `0x20000000`: u8 | `d = ref_map - sample` sxth; filter `avg = (s + a + b) / 3` signed, truncating; `(3*b + avg) >> 2` arithmetic; history stores keep the low byte |
| Noise classification (§5) | `listen_min`, `listen_max`, `cfg[0x11]`, `0x12`, `0x13`, `0x00`, `0x01` | `noise_mask`, level masks, level, `detect_thr` base | `0x20000370`, `0x2000037a`: u8[8]; `0x20000384`: s16[8] (`listen_acc`, stored with strh after sxth); `0x20000ac8`, `0x20000a48`, `0x20000a49`, `0x20000a4a`: u8; `0x20000acc-0x20000adc`: u32 masks; `0x20000ae4-0x20000ae6`: u8 | `pp = listen_max - listen_min` sxth, clamped above at 255 only; `listen_acc >> 2` arithmetic; `listen_noise - min_half` stored as u8 (cannot go negative); hold `5 << (prev - level)` stored as u8 |
| Difference image (§6) | `raw_diff` (raw), `ref_map`, row set, `cfg[0x00]`, `0x01`, `0x2f`, `0x59`, `0x9a`, `0xb2` | `raw_diff` as s16 difference, `line_forced`, `detect_thr`, column masks | `0x20000a1a`: u8; `0x20000a16/0x20000a18`: s16 (zeroed in frames 1-4); `0x20000a54/0x20000a58`: u32 | `d` sxth; row `sum` sxth after every add; `cnt` u8; `avg = sum / cnt` signed truncating (0 when `cnt ≤ 2`); thresholds `cfg[0x01] >> 1` logical and `cfgS16(0xb2) >> 1` arithmetic; `below` u8; `detect_thr = min(min(detect_thr,46) + (below >> 1), 80)` |
| Flash statistics (§7) | `raw_diff` (difference), `map_hist1`, `line_cal`, `comp_map`, frame counter | corrected `raw_diff`, recalibration request, palm hold-off | `0x20000001-0x20000008` (u8, u8, u8, u8, u8, u16 `0x20000006`, u16 `0x20000008`); `0x20000890-0x200008a7`: u16 statistics (§7.3) | `neg` sxth, `pos` and `n30` u16; row `sum` sxth; row `avg = sum / 8` toward zero; `avg / 2` toward zero (`(x + (x < 0)) >> 1`); spread sum stored as u8 (wraps) |
| Drift (§8) | `raw_diff`, `ref_map`, `quiet_frames`, `cfg[0x01]` | `ref_map` | `0x20000a16/0x20000a18`: s16 accumulators (wrap) | `ref_map` is u8 and wraps: `ref_map--` at 0 gives 255 (no saturation); `quiet_frames % 100` signed modulo |
| Calibration (§9) | AFE conversions, `cfg[0x2a]`, `0x2b`, `cfg16(0xa4)` | `line_cal`, `comp_map` | `0x20000884`: u8[13]; `0x200007d0`: u8[13][8] | SAR on u8 codes; comparisons on unclamped results (shift `cfg[0x0e] \| 0x80`) |
| Detection (§10, §11) | `raw_diff`, `detect_thr`, `comp_map` flags, `cfg[0x00]`, `0x01`, `0x05`, `0x06`, `0x08`, `0x0b`, `0x18`, `0x19`, `0x9b`, `0xc0`, `0xc4`, `0xa0`, `0xa2`, tables `0x1804`, `0x1824`, edge offsets | candidate list, `S[0]` bit 2 | `0x2000091a + 6i`: {u16, u16, u16}; `0x2000090e + 2i`: {u8, u8}; `0x20000a1f`: u8; `comp_map` bits 6-7 | `Sd`, `Sx`, `Sy` s32; `(Sx << 8) / Sd` signed, 0 when `Sd` = 0; `pos * k` in 32 bits, negative → 0, then `>> 16`, clamp to the limit; amplitude `Sd >> cfg[0x08]` stored u16 |
| Tracking (§12) | candidates, slots, `cfg[0x0b]`, `0x1b`, `0x1c`, `0x1d`, `0x2d`, `0x8d`, `0x91`, `cfg16(0xae)` | slots, `touch_count` | slots `0x2000093e + 36i` (layout §12.1); `0x20000a23`: u8; `0x20000006`: u16 (cap 1000) | distances are `\|dx\| + \|dy\|` with each term u16 (uxth); velocity terms read as s16; ages u7 (`& 0x7f`); hold u8 with bit 7 = matched |
| Smoothing (§13) | slot positions and velocity, `cfg16(0xac)`, `cfg[0x97]`, limits | slot output position | in the slot | `(3v + d) >> 2` arithmetic after sxth; prediction clamped to `0..limit`; the final division by `8D` is signed truncating, result stored s16 |
| Frame period (§17) | `S[0]` bit 2, `0x20000a60` bit 7, `cfg[0x6a]`, `0x6b`, `0x8c` | period, tick | `0x20000a1d`, `0x20000a1e`, `0x20000a31`: u8 | `quiet_frames` u8, wraps at 256 |
| Report (§16) | slots with state 1, `cfg[0x27]`, diagnostic bytes | bytes at `0x20000010` | `0x20000064`, `0x20000065`: u8 | X, Y split as `v >> 4` and low nibbles; amplitude low byte |

## 1. Frame sequence

One iteration of the flash main loop `frame_loop` (`0x02d8`) (entered with `S[0] |= 1`, which requests a calibration in the
first frame) [C]:

| Step | Address | What |
|---|---|---|
| 1 | `0xdfb8 → 0x8e12` | `frame_start`: feed timer (`0x40000204 = 0`), `tick = 0` (`0x20000aa0`), reload the timer with the frame period `0x20000a1e` |
| 2 | `0x02f2` | `frame_counter` `0x2000000c += 1` (read by the host at `0xD040`) |
| 3 | `0xdfb0 → 0xb6e6` | `prescan_setup`: per-frame AFE setup and one conversion (§2.2) |
| 4 | `0x030a` | if `S[0]` bit 0 is still set: `0x20000065 = 0x55` (a release report follows on the next frame without a point) |
| 5 | `0xdfa8 → 0xb3d0` | `recal`: calibration, only if `S[0]` bit 0 (§9) |
| 6 | `0x025c` | `row_spread_stat`: calibration spread statistic (§7.1) |
| 7 | `0xdfa0 → 0xca68` | `secondary_scan`, only if `cfg[0x21]` ≠ 0 (vendor 0: off) |
| 8 | `0x032a` | if `cfg[0x21] >> 4` ≠ 0 and period ≠ `cfg[0x6b]`: skip to step 24 (vendor: never) |
| 9 | `0xdf98 → 0xcb88` | `noise_listen`, 8 conversions with the drive off (§3) |
| 10 | `0x0346` | `rowcb_last_line = 0` |
| 11 | `0xdf90 → 0xc2c8` | `main_scan`: passes over rows (`scan_passes` `0xc0fc`), row callback `cb_row` `0x0e94` per conversion, `noise_classify` `0xb9d0` (§2.3, §4, §5) |
| 12 | `0x04f2` | `raised_map_counter`: raw anomaly counter (§7.2) |
| 13 | `0xdf88 → 0xd0ba` | `ref_minus_raw`: difference image, forced rows, common-mode correction, threshold adaptation (§6) |
| 14 | `0x068a` | `noise_stat_cm`: flash noise statistics and row common-mode correction (§7.3) |
| 15 | `0x035a` | `young_limit` `0x20000a49 = 1` (overrides the value `0xb9d0` wrote, §12) |
| 16 | `0x0362` | INT pin to inactive (mode 0: set bit `cfg[0x26]` of port `0x40001000`; mode 2: clear it) |
| 17 | `0x09fc` | `proximity` statistic, off unless the host wrote `0xD04B` (§15) |
| 18 | `0xdf80 → 0xcee8` | `baseline_drift` (§8) |
| 19 | `0xdf68 → 0x9116` | `key_handler`, returns at once when `cfg[0x07]` = 0 (vendor) (§15) |
| 20 | `0xdf60 → 0xb022` | `detect`: detection and centroids, argument `0x068b` (§10, §11) |
| 21 | `0xdf58 → 0xd49e` | `frame_period`: next frame period (§17) |
| 22 | `0x12e0` | `tracker` (§12-14) |
| 23 | `0x096c` | `gesture_post`; never active in this firmware (`gesture_state` `0x20000a71` stays 0, §15) |
| 24 | `0x0568` | `publish`: wait for the host's acknowledge, build the report, INT active (§16) |
| 25 | `0x0470` | `frame_wait`: wait (`wfi`) until the timer tick `0x20000aa0` ≠ 0; sleep handling |

Startup: `app_init` `0x01ce` calls `0xdfe0 → 0x8e92` (`state_reset`) [C], which sets `frames_since_reset` (`0x20000a1b`) = 1,
the detection threshold `0x20000a1a = cfg[0x00]` and the period `0x20000a1e = cfg[0x6b]` [C].

## 2. Scan engine and analog front end

### 2.1 Registers as the code uses them

No datasheet exists; the register roles below are what the code does with them, the physical meaning is [I] at
best. The firmware expert's MMIO map is in [touch-firmware-reference.md](touch-firmware-reference.md).

Writers named once: `scan_passes` `0xc0fc`, `irq3_line_done` `0xcfe4`, `convert` `0xb866`, `prescan_setup`
`0xb6e6`, `afe_idle` `0xb738`, `cb_afe_loader` (flash `0x0180`, "loader"), `noise_listen` `0xcb88`, `recal` `0xb3d0`,
`main_scan` `0xc2c8`, `rx_comp_load` `0xb660`, `pin_mode` `0xb75a`, `rx_pins_mode` `0xb524`, `rx_read` `0xb81a`.
"(stream)" marks writers in the mode-6 streaming path (`mode6_stream` `0x8452` and its helpers), which a frame-loop
implementation does not need [C, `cstre.py xref`]:

| Register | Written by | Value | Role in the code |
|---|---|---|---|
| `0x40001080` | `c0fc`, `cfe4`, `b866`, `b6e6`, `b738` | `\|= 0x102` start a row conversion (interrupt on completion); `\|= 0x103` start a listen conversion (`cb88`); `= 5` one conversion (`b6e6`); `\|= 4` abort (mode 6, or `b866` timeout); `= 0` stop (`b738`, `0xb756`) | conversion control [C use, U meaning] |
| `0x40001082` | loader `0x0180` | `0x102`, or `0x122` when `cfg[0x9c]` ≠ 0 | mode [C use]; ROM loader `afe_loader_default` `b4d8` writes the values 514 / 546 (`0x222` minus `0x20`, or `0x222`) but is not used (init registers `0x0181`) |
| `0x40001084` | every start | `8` | written before every start [C] |
| `0x40001086` | loader `0x01b2`, `cb88`, `b3d0`, `c2c8`; (stream) `0x84c0` (`0x81`), `m6_channel_test` `0x80c6` (`0x816c`, `0x81aa`, `0x81dc`, `0x81fa`) | `cfg16(0xb4)` (339) for row conversions; `0x11` during the noise listen; `cfg16(0xb6)` (259) during the alternate scan | sets the conversion time [C use; measured: §2.6] |
| `0x40001088` | loader; `b660(2,row)` | low byte `cfg[0x64]` (6); high byte `cfg[0x66]` (20) from the loader, replaced by `cfg[0x6f + row]` (20) before every row and listen conversion | [C]; therefore `cfg[0x66]` only reaches the single conversion of `b6e6` |
| `0x4000108a` | loader | `(cfg[0x9c] << 8) \| cfg[0x65]` (`0x0004`) | [C] |
| `0x4000108c` | `c0fc`, `cfe4`, `cb88`, calibration (`cal_line_gain` `b2bc`, `cal_nodes` `b1ac`); (stream) `0x84b6` (0), `m6_offset_search` `0x8210` | `line_cal[row]` | per-row value found by calibration (§9) [C] |
| `0x40001094` | `cb88` | `\|= 2` during the listen, restored after | [C use] |
| `0x4000106c` | `b6e6`, `b738` (`0xb73e`); (stream) `m6_scan` `0x82d4` (`0x2b`), `0x8040` (`\|= 4`), `0x84c8` (`&= ~4`); `secondary_scan` `ca68` (off) | `b6e6`: `cfg[0x69] \| 0x2b` (`0x2b`); `b738`: `0` | [C] |
| `0x4000106e` | loader; `cb88` | `(cfg[0x68] << 8) \| cfg[0x67]` (`0x0c0a`); during the listen the high byte is the listen gain `listen_gain` `0x20000a24` | [C] |
| `0x4000103c` | `b6e6`, `c0fc`, `b3d0`, `cb88`, `b738` | `b6e6`: `(v & 0x7f) \| 0x69`; `\|= 6` before each row; `&= ~6` for the listen; `b738`: bits 0-2 cleared (`0xb744-0xb74a`) | bits 1-2 enable the drive [I: cleared exactly when no row may be driven] |
| `0x4000103d` | `b6e6`, `b738` | `b6e6`: `cfg[0x0a] \| 2` (`0x42`); `b738`: bits 0-1 cleared (`0xb74c-0xb752`) | [C] |
| RX channel registers `0x40001064, 0x40001040, 0x44, …, 0x58` (columns 0-7, table `0x1754`) | `b660` | `(comp_map[row][col] << 2) \| 0xf00` for a conversion; `0xf00` (mode 1); `0` (modes 0, 3) | per-column compensation [C]; the result of a conversion is read at register + 2 (`b81a`) [C] |
| TX and RX pin registers (tables `0x16cc`, `0x172c`, masks `cfg[0x32..0x53]`) | `b75a`, `b524` | see config doc | which pin is driven [C] |

**AFE stop between frames** [C]: `afe_idle` `0xb738` runs after every main scan (`main_scan` `0xc2c8` calls it at
`0xc308`; the secondary-scan helper `0xc318` at `0xc386`) and leaves `0x4000106c = 0`, `0x4000103c` bits 0-2 and
`0x4000103d` bits 0-1 cleared and `0x40001080 = 0`. A reimplementation without the ROM should reproduce this state
between frames; `prescan_setup` `0xb6e6` sets those registers again at the start of the next frame.

**Pin modes** [C, emulation: `check_signal.py pin_modes`; `pin_mode` `0xb75a-0xb818`, `rx_pins_mode` `0xb524-0xb65e`]. Every TX row and RX column has a
pointer `p` to a byte register (TX: table `0x16cc` = `cfg + 0xc8`, mask `cfg[0x32 + row]`; RX: table `0x172c` =
`cfg + 0x128`, mask `cfg[0x4a + col]`; with `key_select` `0x20000a21` = 1 the key tables `0x177c` and `cfg[0x54 + i]`
replace the RX ones), and each mode sets or clears the mask bit in the four bytes `p[-1]`, `p[0]`, `p[1]`, `p[2]`.
The bit pattern of every mode of both functions (they number the modes differently) is in one table in
[touch-firmware-reference.md, "Analog front end"](touch-firmware-reference.md#analog-front-end-0x40001010-0x40001094).
What the frame loop uses (from the `movs` before each `bl`): `pin_mode(1, 0, row)` drives a row (`p[-1]` and `p[0]`
set; `scan_passes`, `irq3_line_done`, calibration); `pin_mode(1, 1, row)` releases it (`p[-1]` only;
`irq3_line_done`, `recal` for all rows); `rx_pins_mode(2)` (`p[2]` only) every frame in `prescan_setup` (`0xb732`)
and in `recal`; `rx_pins_mode(0)` (`p[-1]` only) after the main scan (`0xc2c0`) and in `recal`. Modes 2 and 3 of
`pin_mode` and modes 1 and 3 of `rx_pins_mode` have no caller in the frame loop, the key scan or the calibration.
The 13 rows map to the port registers `0x40001011/15/19/25/29` (table in the config doc). What the four bytes do
electrically is [U] (G-AFE-1).

**Single conversion `convert(wait_mode)`** (`0xb866`; with the read `convert_read` `0xb8d6`) [C, emulation: `check_signal.py convert`;
`0xb866-0xb8d4`]:

```c
void convert(int timeout)                               /* b866 */
{
    S[1] &= ~1;                                         /* IRQ3 sets bit 0 when the conversion is done */
    REG16(0x40001084) = 8; REG16(0x40001080) |= 0x102;  /* start */
    if (timeout) {
        for (n = 8000; !(S[1] & 1) && --n; ) ;          /* at most 8000 polls */
        if (n == 0) REG16(0x40001080) |= 4;             /* abort */
    } else {
        while (!(S[1] & 1) && mode != 6) ;
        if (mode == 6) REG16(0x40001080) |= 4;          /* abort for the streaming mode */
    }
}
```

The noise listen (§3) and the calibration conversions (§9, "convert once") use it; the main scan does not (it
chains rows in IRQ3, §2.3).

Result read `rx_read` `b81a(dst, shift)` [C, read, `0xb81a-0xb864`; run inside the `noise_listen` check]: for each column
`v = (s16)((*(u16*)(chan_reg[col] + 2)) >> (shift & 0x7f))` (`sxth` at `0xb84a`, before the clamp); `dst[col] = v`;
if bit 7 of `shift` is clear and `v > 255` (signed), `dst[col] = 255`. Row conversions use `shift = cfg[0x0e]` (1), the
listen `cfg[0x0f]` (1); calibration passes `cfg[0x0e] | 0x80` (no clamp).

### 2.2 Per-frame setup `prescan_setup` (`0xb6e6`) [C, read]

```c
REG8(0x4000103c) = (REG8(0x4000103c) & 0x7f) | 0x68 | 1;
REG16(0x4000106c) = cfg[0x69] | 0x2b;
REG8(0x4000103d) = cfg[0x0a] | 2;
REG16(0x40001084) = 8; REG16(0x40001080) = 5;               /* one conversion; IRQ3 (cfe4) only sets S[1] bit 0, no chaining */
b660(1, 0);                          /* all RX channel registers = 0xf00 */
b524(2);                             /* RX pins mode 2 */
```

What this conversion is for is unknown: nothing reads its result [U] (G-AFE-5).

### 2.3 Main scan `main_scan` (`0xc2c8`) → `scan_passes` (`0xc0fc`) with IRQ3 `irq3_line_done` (`0xcfe4`) [C, read]

```c
void main_scan(void)                                   /* c2c8 */
{
    alt_flag = 0;                                      /* 0x20000a21 */
    chain = 2;                                         /* S+0x1a */
    scan_passes();                                     /* c0fc */
    chain = 0;
    if (cfg[0x07]) { REG16(0x40001086) = cfg16(0xb6); alt_flag = 1; key_scan(); alt_flag = 0; REG16(0x40001086) = cfg16(0xb4); } /* b8ec, off */
    b660(0, 0); b738();                                /* RX registers 0, AFE stop */
    if (frames_since_cal < 200) frames_since_cal++;    /* 0x20000a1b */
}

void scan_passes(void)                                 /* c0fc */
{
    u64 mask, marks;
    int passes, pass, row;
    if (frames_since_cal < 5) { scan_mask = ~0ull; forced_mask = 0; }          /* the first four frames after a calibration */
    else if (S[1] & 4) scan_mask = forced_mask | 0x5555555555555555ull;        /* even rows */
    else               scan_mask = forced_mask | 0xaaaaaaaaaaaaaaaaull;        /* odd rows */
    passes = cfg[0x99];                                                        /* 6 */
    if (noise_mask == 0) passes >>= 1;                                         /* S+0x2c = 0x20000adc, set by b9d0 in the PREVIOUS frame */
    if (passes < 2) passes = 2;
    for (pass = 0; pass < passes; pass++) {
        done_mask = 0; marks = 0; mask = scan_mask;
        row = lowest set bit of mask below cfg[0x06]; if none: break;
        cur_row = row;                                                         /* 0x20000a1c */
        REG16(0x4000108c) = line_cal[row];
        b75a(1, 0, row);                                                       /* drive this TX row */
        b660(2, row);                                                          /* REG16(0x40001088) high = cfg[0x6f+row]; RX regs = comp[row][col] << 2 | 0xf00 */
        REG8(0x4000103c) |= 6; REG16(0x40001084) = 8; REG16(0x40001080) |= 0x102;                                 /* start; IRQ3 chains the following rows */
        if (pass == 0) noise_classify();                                       /* b9d0, runs while the first row converts (§5) */
        for (; row < cfg[0x06]; row++, mask >>= 1)
            if (mask & 1) {
                while (!(done_mask & (1u << row)) && mode != 6) wfi();         /* 32-bit test: rows < 32 */
                if (mode == 6) { REG16(0x40001080) |= 4; pass = 6; break; }                /* abort for the streaming mode */
                cb_row(&map[row][0], row, &marks);                             /* S+0x10 = flash 0x0e94 */
            }
        if (pass == 0) scan_mask = marks;                                      /* passes 1.. re-convert exactly the rows marked in pass 0 */
    }
    b524(0);
}

void irq3_line_done(void)                              /* 0x0136 → cfe4 */
{
    S[1] |= 1;
    if (!chain) return;
    b75a(1, 1, cur_row); b660(3, 0);                   /* release the row, RX registers 0 */
    b81a(&map[cur_row][0], cfg[0x0e]);                 /* raw values, >> 1, clamp 255 */
    done_mask |= 1ull << cur_row;
    next = lowest set bit of scan_mask above cur_row; if none (or ≥ cfg[0x06]): return;
    cur_row = next; b75a(1, 0, next); b660(2, next); REG16(0x4000108c) = line_cal[next];
    REG16(0x40001084) = 8; REG16(0x40001080) |= 0x102;
}
```

All [C] (`c0fc` `0xc11a-0xc2be`, `cfe4` `0xcfe4-0xd0b6`). Facts that follow from it:

- Rows are converted in ascending order, one conversion per row per pass. The thread in `c0fc` only waits and
  calls the callback; the hardware sequence runs in IRQ3.
- **Pass 0** converts the parity rows (7 even or 6 odd) plus `line_forced` (rows that carried a touch in the
  previous frame, §6). **Passes 1..N-1** re-convert only the rows the callback marked in pass 0; marks made in
  later passes are discarded (`marks` is cleared at every pass and stored only after pass 0). A pass with no row
  ends the loop, so a frame with no marked row has one pass.
- **N = 3** normally and **N = 6** (`cfg[0x99]`) when the noise listen of the previous frame flagged at least one
  column (`noise_mask` ≠ 0, §5). A marked row is therefore converted 3 or 6 times per frame.
- The first four frames after a calibration (`frames_since_reset` 1-4) scan all 13 rows in pass 0. Round 1 of
  `touch-firmware.md` said "the first five frames"; the code tests `< 5` on a counter that starts at 1 [C].
- The parity bit `S[1]` bit 2 is flipped by `d0ba` every frame (§6).

### 2.4 Alternate scan (`cfg[0x07]` ≠ 0, off) and secondary scan (`cfg[0x21]` ≠ 0, off)

`key_scan` (`0xb8ec`) converts one row with the channel tables `0x177c`/`0x178c` and `cfg[0x07]` channels, writes
`(old + new) >> 1` into `ref_map`/`raw_diff` slots of the last row; `recal` (`0xb3d0`) calibrates it with `0x40001086 = cfg16(0xb6)` [C].
With `cfg[0x07]` = 0 it never runs, and `key_handler` (`0x9116`, §15) is gated by the same byte. It looks like a set of
self-capacitance channels, the touch keys of the firmware document [I]. `secondary_scan` (`0xca68`, reached only with `cfg[0x21]` ≠ 0) reads `cfg[0x24]`, `0x25`, `0x2e`, `0x31`,
`0x6e`, `0x92`, `0x93`, `0xa8`, `0xaa` [C]; not analysed further because it never runs
(G-CFG-1). One effect on the frame sequence is read [C, matching behaviour runs on both images]: with `cfg[0x21]`
bit 4 set, `secondary_scan` sets the period `0x20000a1e` = `cfg[0x6a]` while `frames_since_reset` `0x20000a1b` = 1
(`0xcb12-0xcb42`, from frame 0 on, because `main_scan` is the only incrementer and step 8 skips it), and its last
helper `sec_helper_a` (`0xc318`) counts `quiet_frames` `0x20000a1d` up each idle frame and, at 32 (or on a wake mask
`0x20000a4c`/`0x20000a50`), restores `cfg[0x6b]` with `period_hold` `0x20000a31` = 1; step 8 runs the scan only in
that frame, and its `frame_period` (§17) returns to `cfg[0x6a]` and clears the count. Result: one full frame in 33
(frames 32, 65, 98, ... from the first `frame_start` as 0) while idle; detail in
[touch-firmware.md](touch-firmware.md) 5.3.

### 2.5 Timing model (measured, interpreted with the code)

Measured on the development panel (config review 1.2, review 3 2.1, extra-pass study 2.2; captures in
`tools/perf/captures/touchfw-sweep-2026-11-29/` on PR #24): touched frames are integer multiples of a quantum
`q` = 0.771-0.779 ms; a frame without a marked row is about 10-12 q; each marked row adds 2 q; in 13-20 % of touched
frames the cost per marked row rises by 3 q, and each further step adds 5 q; the probability of those frames is
locked to the 100 Hz mains phase.

Code explanation [I, strong]: one row conversion takes 1 q. A marked row costs passes − 1 extra conversions: 2 with
N = 3, 5 with N = 6. A frame whose previous noise listen found noise switches every marked row from 2 to 5 extra
conversions (+3 q per marked row) and any further row marked in such a frame costs 5 q (the "+5 q per further
repeat" ladder). The 100 Hz lock is that of the noise listen (§3): a finger couples mains-synchronous noise into
the RX columns. The flash delay `0xd516(5000)` (§7.3) is not the extra pass; its step would not scale with `q` (the
extra-pass study, 2.2, measured the ladder in the longer `q` of `cfg[0xb4]` = 360) [C measurement].

Frame length also depends on where the finger sits across a column (issue #7 second review, 2026-11-29): at
`cfg[0x01]` = 48, 12.1 ms with the finger between two RX electrodes against 17.2 ms centred on one; on A 20.0 against
23.3 ms; no dependence on the row pitch [C measurement]. Code explanation [I]: marking is per node (§4, `d ≥ 2 ×
cfg[0x01]`, 96 at 48); a finger centred on a column puts more rows above that threshold than one whose signal is
split over two columns, and every marked row costs 2 (or 5) more conversions.

**Bare frames and their 0-3 q residual** (G-SIG-5). What the captures record per frame is the INT rising edge `R`, which comes at
frame step 16, right after the scan (§1); `R → F` (step 16 to `publish`) is 0.66-0.70 ms in 76-78 % of the frames of the
`cfg[0x01]` = 48-127 captures, otherwise mostly 0.84 or 0.50 ms [C measurement]. So an `R → R` interval spans the end of one frame and the scan of the next, and it depends on
how the next frame started [C code, §17]:

- **Timer-paced** (the previous frame finished within the period `T` = `cfg[0x6b]` = 9 units): the next frame starts
  `T` after the previous start, so `R → R = T + q × (c(N+1) − c(N))`, where `c` is the number of row conversions of
  a frame. `T` is a slow-clock period and not a multiple of `q`.
- **Back-to-back** (the previous frame overran `T`, i.e. it had marked rows): the next frame starts at once, so
  `R → R = B + q × c(N+1)` with a constant `B` (end of the previous frame, frame start, `prescan_setup`, noise
  listen).

In a bare frame `c` is the pass-0 count: the 7 even or 6 odd rows (`S[1]` bit 2 flips every frame, §6) plus the
forced rows `line_forced` of the other parity (rows that had a node `d ≥ cfg[0x00]` in the previous frame, §6) [C
code]. With a resting finger the forced set is stable, so `c` alternates between two values from frame to frame.

Measured [C, finger captures of 2026-11-29/30 in `tools/perf/captures/touchfw-sweep-2026-11-29/captures/` on PR #24,
the subsets named below; `R` lines only; q = 0.771 ms, T = 9.08 ms]:

- Intervals that follow a timer-paced interval lie on the comb `T + k q` (relative phase within 0.05 ms of 0 in the
  `cfg[0x01]` 48-127 captures), `k` = −2 … +2: 7.5, 8.3, 9.1, 9.85, 10.7 ms. `T` = 9.08 ms agrees with the 110
  frames/s free run after a lift (§17).
- Intervals that follow an overrun lie on a second comb, phase 0.72-0.75 ms modulo `q`: 6.85, 7.65, 8.45, 9.25 ms
  (9-12 q), the "10 q right after a long frame" of the config review.
- Consecutive timer-paced intervals cancel: `k1 + k2 = 0` in 82.6 % of 1,987 pairs (eight captures with
  `cfg[0x01]` 48-127 on A) and 81.7 % of 7,206 pairs (S with `cfg[0x01]` = 127), the most common pairs being
  (0, 0), (+1, −1), (−1, +1), (+2, −2), (−2, +2). That is `c` alternating between two values, as the parity rule
  predicts; the rest are frames where the forced set changed or a row was marked. In P and S at `cfg[0x01]` = 12
  most short intervals carry one marked row (+2 q), so these captures do not isolate bare frames (27.6 %).

So the residual is not an unknown conversion: it is the frame-to-frame change of the pass-0 count (parity and forced
rows, 0-3 rows) seen through the timer-paced or back-to-back start, plus `T` not being a multiple of `q` [C
measurement for the combs and the pairs, C code for the pass-0 rule, I for the identification of `k` with the
change of `c`, strong]. Method: classify each `R → R` below `T + 2.5 q` by the interval before it (above `T + 2.5 q`
= overrun), take the phase of `exp(2πi · interval / q)` per class, and count `k = round((interval − T) / q)` for
consecutive timer-paced pairs; `tools/touchfw/re/rr_combs.py` does all of it (`python3 -B tools/touchfw/re/rr_combs.py
<capture> …`, see its README section "Bare-frame combs").

### 2.6 What sets the conversion time `q` [U]

Only `cfg16(0xb4)` (register `0x40001086`) is known to change it, steeply and non-monotonically: 339 → 0.771 ms,
170 → 1.146 ms, 360 → 1.975 ms, 320 → comb period 3.50 ms (G-TIME-6: one refit of the 320 capture; the 1.76 ms of
the issue #7 second review is its half-period) [C measurement]. 170 and 420 made the panel insensitive or slow, 320
reset the controller. Which register sets the conversion length is not visible in the code (G-TIME-5; register
meanings G-AFE-1).

## 3. Noise listen `noise_listen` (`0xcb88`) [C, emulation: `check_signal.py noise_listen`, conversions stubbed]

```c
void noise_listen(void)                                /* cb88, every frame before the main scan */
{
    if (!(cfg[0x13] & 0x80) || cfg[0x8e]) { lmin[] = 0; lmax[] = 0; return; }   /* vendor 0x85 / 0: runs */
    REG16(0x4000108c) = line_cal[0]; b660(2, 0);                   /* row 0 settings on the RX channels */
    save REG16(0x40001094), REG16(0x4000106e), REG16(0x40001086), REG16(0x4000108c), REG8(0x4000103c);
    REG16(0x40001086) = 0x11;                                      /* short conversion */
    REG16(0x4000106e) = (REG16(0x4000106e) & 0xff) | 0x300;
    REG8(0x4000103c) &= ~6;                                       /* no TX drive */
    REG16(0x40001094) |= 2;
    if (frames_since_cal == 1) {                       /* listen gain, once per calibration */
        g = limit = REG16(0x4000106e) & 0xff;          /* the live low byte (0xcc36-0xcc38): cfg[0x67] = 10 from the loader */
        first_up = 0;
        for (;;) {
            REG16(0x4000106e) = (g << 8) | (REG16(0x4000106e) & 0xff);
            convert(0); rx_read(lsamp, cfg[0x0f]);
            lo = min(lsamp[0..7]); hi = max(lsamp[0..7]);  /* lo from 0x7fff, hi from 0 */
            if ((u16)lo >= cfg16(0xa6) + 2) { if (first_up) goto store; g = g/2 + g/4; }   /* cfg16(0xa6) = 8 */
            else if (hi <= cfg16(0xa6) - 2) { first_up = 1; g = (u8)(g + 1); }
            else goto store;                            /* the two breaks store g as it is */
            if (g == 0 || g >= limit) break;
        }
        if (g == 0) g = 1;                              /* only on this exit (0xccc4-0xccc8) */
store:  listen_gain = g;                               /* 0x20000a24 */
    }
    REG16(0x4000106e) = (listen_gain << 8) | (REG16(0x4000106e) & 0xff);
    for (k = 0; k <= cfg[0x10]; k++) {                 /* cfg[0x10] = 8 conversions, pipelined */
        if (k < cfg[0x10]) { S[1] &= ~1; REG16(0x40001084) = 8; REG16(0x40001080) |= 0x103; }
        if (k == 0) { lmax[] = 0; lmin[] = 0x7fff; }   /* then straight to the wait: with cfg[0x10] = 0 it waits for a */
        else {                                          /* conversion that was never started and hangs (0xcd30 -> 0xcd98) */
            for (c = 0; c < 8; c++) { lmax[c] = max(lmax[c], lsamp[c]); lmin[c] = min(lmin[c], lsamp[c]); }
            if (k == cfg[0x10]) break;
        }
        wait for S[1] bit 0 or mode 6 (mode 6: REG16(0x40001080) |= 4);
        b81a(lsamp, cfg[0x0f]);
    }
    restore REG16(0x40001094), REG16(0x4000106e), REG16(0x40001086), REG16(0x4000108c), REG8(0x4000103c);
}
```

Interpretation [I]: eight short conversions of all eight RX columns with the TX drive off measure what the
columns pick up without a stimulus; `listen_max - listen_min` is the peak-to-peak interference per column. The gain search on
the first frame scales the listen so that the quiet input sits near `cfg16(0xa6)` (8) counts.

## 4. Row callback `cb_row` (flash `0x0e94`): marking and in-frame filter

Called by `scan_passes` (`0xc0fc`) once per converted row and pass with `samples = &raw_diff[row][0]` (eight raw values, u16 ≤ 255),
`row`, and `marks` (u64) [C, emulation: `check_signal.py cb_row`, also with the P/S patch bytes; `0x0e94-0x1084`]:

```c
void cb_row(u16 *samples, int row, u64 *marks)        /* flash 0x0e94 */
{
    u8 *a1 = &hist1[row][0], *a2 = &hist2[row][0], *c = &ref[row][0];
    if (pass_marker < row) pass_marker = row;          /* pass 0 visits rows in ascending order */
    else if (pass_marker > row) pass_marker = 0xff;    /* a lower row than before: a re-scan pass started */
    if (frames_since_cal == 1)                          /* first frame after calibration: capture */
        for (i = 0; i < 8; i++) a1[i] = a2[i] = c[i] = (u8)samples[i];
    for (i = 0; i < 8; i++) {                           /* marking, on the unfiltered sample */
        s16 d = c[i] - samples[i];
        if (d >= 2 * cfg[0x01] || d <= cfgS16(0xb2)) {  /* +24 / -12 vendor; -40 in F, P, S */
            *marks |= 1ull << row;
            if (row > 0)              *marks |= 1ull << (row - 1);   /* 0x0f70: patched out in P and S */
            if (row < cfg[0x06] - 1)  *marks |= 1ull << (row + 1);   /* 0x0f8a: patched out in P and S */
        }
    }
    if (cfg[0x98] == 1 && pass_marker == 0xff)          /* median of three conversions */
        for (i = 0; i < 8; i++) { s = samples[i]; a = a1[i]; b = a2[i];
            a2[i] = a; a1[i] = s; samples[i] = median3(s, a, b); }
    else if (cfg[0x98] == 2 && pass_marker == 0xff)     /* vendor */
        for (i = 0; i < 8; i++) { s = samples[i]; a = a1[i]; b = a2[i];
            avg = (s + a + b) / 3; a2[i] = (u8)avg; a1[i] = (u8)s; samples[i] = (3 * b + avg) >> 2; }
    else
        for (i = 0; i < 8; i++) a1[i] = a2[i] = (u8)samples[i];      /* first conversion of the frame: no filter */
}
```

Facts [C]:

- **The filter works across the conversions of one frame, not across frames.** In pass 0 (`rowcb_last_line` ≠ `0xff`)
  the history is reset to the sample and the sample passes unfiltered; only re-conversions (passes 1..N-1) are
  filtered. With `cfg[0x98]` = 2 and N = 3 the stored value of a marked row is
  `out2 = (3*avg1 + avg2) / 4` with `avg1 = (s1 + 2*s0) / 3`, `avg2 = (s2 + s1 + avg1) / 3` (weights about
  0.56 s0 + 0.36 s1 + 0.08 s2, integer arithmetic aside); with `cfg[0x98]` = 1 pass 1 returns s0 and pass 2 the true
  median of s0, s1, s2. An unmarked row is a single unfiltered conversion.
  This corrects review 2 (2.1) and review 3 (1.2.1), which read the filter as trailing "two to three frames";
  that reading also underlies their explanation of the corner dropouts and must be dropped.
- Edge case: if the first row of pass 1 is not lower than the last row of pass 0 (for example odd frame, last
  row 11, only row 11 or 12 marked), `rowcb_last_line` never becomes `0xff` and that frame's re-conversions are not
  filtered; the last conversion wins.
- The reference capture at `frames_since_reset == 1` happens in pass 0 of the first frame; `d0ba` then overwrites
  `ref_map` with the raw image in frames 1-4 (§6), so the reference that counts is the raw image of frame 4.
- `cfg[0x01]` is doubled here (24) and halved in `d0ba` (6), and is used unscaled in three more places (§5, §8,
  §11): it is not only a marking threshold.

Interpretation [I]: rows that carry a touch (or a raw value at least 12 counts above the reference, `d ≤ -12`)
get two more conversions that are averaged; everything else is measured once per two frames (parity). Marking the
neighbours keeps the rows next to a finger triple-sampled and present every frame. Without neighbour marking
(patch P, §18) a neighbour row whose `d` is below 37 is present only in frames of its parity (§6): that is the
mechanism of P's alternation of 16 q / 18 q frames at rest and of its Y-only jitter increase (review 3, 1.1 and
1.2.3), which the reviews observed but did not explain.

## 5. Noise classification `noise_classify` (`0xb9d0`, pass 0 of every frame)

Runs while the first row of pass 0 converts [C, emulation: `check_signal.py noise_classify`; `0xb9d0-0xbd6e`]. In the frames after a calibration
(`frames_since_reset` ≤ 5) it only resets its outputs.

```c
void noise_classify(void)                              /* b9d0 */
{
    thr1 = cfg[0x11]; thr3 = cfg[0x12];                 /* 8, 16 */
    if (frames_since_cal == 1) { lmean[] = 0; lnoise[] = 0; }
    noise_mask = 0; mask12 = mask16 = mask32 = 0; quiet_mask = ~0;   /* S+0x2c, +0x20, +0x24, +0x28, +0x1c */
    noisy_count = 0; quiet_count = cfg[0x04];                         /* 0x20000ae5, 0x20000ae4 */
    if (frames_since_cal > 5) {
        any = 0; min_lo = min_hi = 0xfff;
        for (c = 0; c < 8; c++) {
            pp = min(lmax[c] - lmin[c], 255);                 /* peak-to-peak of the 8 listen samples */
            lmean[c] = min((lmax[c] + lmin[c]) >> 1, 255);
            if (lnoise[c] >= thr1 && pp >= thr1) { lacc[c] += pp - lnoise[c]; v = lacc[c] >> 2; }  /* IIR, weight 1/4 */
            else if (pp >= thr1) { lacc[c] = pp << 2; v = pp; }
            else { lacc[c] = 0; v = pp; }
            if (v >= thr1) any = 1;
            if (c < 4) min_lo = min(min_lo, v); else min_hi = min(min_hi, v);
            lnoise[c] = (u8)v;
        }
        if (any) {
            for (c = 7; c >= 0; c--) {
                v = lnoise[c] - (c < 4 ? min_lo : min_hi);       /* stored back as u8 */
                lnoise[c] = v;
                if (v >= thr1) { noisy_count++; sum += v; noise_mask |= bit(c);
                    if (v >= (thr3 + thr1) / 2) mask12 |= bit(c);    /* 12 */
                    if (v >= thr3)              mask16 |= bit(c);    /* 16 */
                    if (v >= 2 * (thr3 & 0x7f)) mask32 |= bit(c); }  /* 32 */
            }
            quiet_count = 8 - noisy_count; quiet_mask = ~noise_mask;
            if (noisy_count >= 4) {             /* mean = (s16)sum / noisy_count; columns still above it are taken off */
                mean = (s16)sum / noisy_count;
                noisy_count -= #(c in noise_mask with (s16)(lnoise[c] - mean) > 0);   /* via 0x20000ae6; noise_mask unchanged */
            }
        }
    }
    level_class = 1;                                    /* 0x20000a48 */
    if      (mask32) { level = 5; level_class = 3; }
    else if (mask16) { level = 4; level_class = 3; }
    else if (mask12) { level = 3; level_class = 2; }
    else if (noise_mask || *(u8*)0x20000a5d >= cfg[0x2c] /* a5d is 0 here: off */ || neg_count /* 0x20000a30, only with cfg[0x22] >= 2 */) level = 2;
    else level = 1;
    young_limit = level_class + 2;                      /* 0x20000a49, overwritten by flash 0x035a with 1 */
    if (!(cfg[0x13] & 4)) level_class--;                /* vendor 0x85: bit 2 set, no decrement */
    if (prev_level < level)      noise_hold = 5;        /* 0x20000a4a, prev_level = S+0x18 = 0x20000ac8 */
    else if (prev_level > level) noise_hold = (level == 1) ? 0xf0 : 5 << (prev_level - level);
    else if (noise_hold)         noise_hold--;
    else det_thr = cfg[0x00] + cfg[0x01] * (min(level, 3) - 1);   /* 0x20000a1a: 37, 49, 61 */
    prev_level = level;
}
```

Facts [C]:

- `noise_mask` (`0x20000adc`) selects 6 instead of 3 passes in the **next** frame's scan (`c0fc` reads it before
  calling `b9d0`).
- The detection threshold base is written only after the level has been stable for `noise_hold` (`0x20000a4a`) frames; `d0ba` then
  caps and adapts it every frame (§6).
- `level_class` (`0x20000a48`) is used by the track update (§12); `young_limit` (`0x20000a49`) is always 1 at
  tracking time because the flash overwrites it at `0x035a`.

Interpretation [I]: this is a noise detector with hysteresis: a column is noisy when its listen peak-to-peak,
smoothed and referenced to the quietest column of its half of the panel, reaches 8 counts. Mains interference
coupled through the touching body is the measured cause of the 100 Hz-locked extra pass (extra-pass study 2.1);
the code links that study's "re-conversion" to this listen (G-SIG-3).

## 6. Difference image `ref_minus_raw` (`0xd0ba`) [C, emulation: `check_signal.py ref_minus_raw`]

```c
void ref_minus_raw(void)                               /* d0ba, after the main scan */
{
    rows = scan_mask | forced_mask;                    /* scan_mask holds pass-0 marks here */
    if (S[1] & 4) { rows |= 0x5555...; S[1] &= ~4; } else { rows |= 0xaaaa...; S[1] |= 4; }  /* parity flip */
    forced_mask = 0;
    if (cfg[0x07]) rows |= 1ull << (cfg[0x03] - 1);
    pos_cols = neg_cols = 0; neg_count = 0;            /* 0x20000a58, 0x20000a54, 0x20000a30 */
    if (frames_since_cal <= 5) {                       /* frames 1-4 after calibration */
        cm_pos = cm_neg = 0;                           /* 0x20000a16, 0x20000a18 */
        for all nodes: ref2[n] = ref[n] = (u8)map[n];  /* reference = raw */
    }
    below = 0;                                          /* nodes with d < (cfgS16(0xb2) >> 1) */
    for (row = 0; row < cfg[0x03]; row++) {
        if (!(rows & bit(row))) { map[row][*] = 0; continue; }       /* rows not converted this frame are zero */
        cnt = 0; sum = 0;
        for (c = 0; c < 8; c++) {
            d = ref[row][c] - map[row][c]; map[row][c] = d;
            if (cfg[0x22] >= 2 && d < cfgS8(0x59)) { neg_count++; ... }            /* off */
            if (d < 2 * cfg[0x00]) { cnt++; sum += d; }                            /* 74: non-touch nodes */
            if (d > (cfg[0x01] >> 1)) {                                            /* 6 */
                if (d >= cfg[0x00]) forced_mask |= bit(row);                       /* 37 */
                if (idle_flag == 1) idle_flag = 0x81;                              /* 0x20000a31 */
                if (d > cfg[0x2f]) pos_cols |= bit(c);                             /* 30 */
            } else if (d < (cfgS16(0xb2) >> 1)) {                                     /* -6; -20 in F, P, S */
                if (idle_flag == 1) idle_flag = 0x81;
                if (d < cfgS8(0x59)) neg_cols |= bit(c);                           /* -30 */
            }
        }
        if (cfg[0x9a]) {                                                           /* 1: row common mode */
            avg = (cnt > 2) ? sum / cnt : 0;
            for (c = 0; c < 8; c++) {
                d = map[row][c];
                if (avg > 0) { if (d < 2 * cfg[0x00]) { if (d > avg + 1) d -= avg; else if (d > 0) d = 1; } }
                else         { if (d < avg) d -= avg; else if (d < 0) d = -1; }
                map[row][c] = d;
                if (d < (cfgS16(0xb2) >> 1)) below++;
            }
        }
    }
    if (det_thr > 46) det_thr = 46;                    /* 0x20000a1a */
    det_thr = min(det_thr + below / 2, 80);
    if (cfg[0x22] >= 2 && neg_count > 2) { ... 0x20000a2c, 0x20000a2e ... } else { a2c = a2e = 0; }   /* off */
    0x20000a58 = pos_cols; 0x20000a54 = neg_cols;
}
```

All [C] (`d0ba-d49c`). Consequences:

- The difference image has **zero rows** wherever a row was not converted this frame. Touch rows are always
  present: a row with any node `d ≥ cfg[0x00]` (37) is forced into the next pass 0, and the marking (§4) keeps it
  and, without patch P, its neighbours triple-sampled.
- The effective detection threshold is `min(base, 46) + below/2`, at most 80. The base is 37 when quiet; noise
  can raise it to 46 at most through the base, more only through the count of negative nodes. The value `80` and
  "seeded from `cfg[0]`" of the first revision of `touch-firmware.md` (`git show c7300b0:docs/touch-firmware.md`,
  §6.1) are right; the cap 46 and the negative-node term are new.
- `cfgS16(0xb2)` has three readers: marking (§4), this negative-node count, and the unused ROM row callback `rom_row_cb` (`0xbd70`).
  Series 6 (`cfg[0xb2]` -12 → -40) therefore also lowered the threshold increase caused by negative nodes.
- `cfg[0x01] / 2` gates the forced rows: with `cfg[0x01]` ≥ 74 the condition `d > cfg[0x01]/2` exceeds the
  forcing threshold (37), so rows of a weak touch are no longer forced.

Interpretation [I]: `cnt/sum` is a per-row common-mode estimate from the nodes that are not touched (`d < 74`); a
positive common mode (the whole row lower than the reference, typical of a large conductive object or body
coupling) is subtracted from the non-touch nodes, a negative one from the nodes below it.

## 7. Flash statistics and corrections

### 7.1 Calibration spread `row_spread_stat` (`0x025c`, every frame) [C, emulation: `check_signal.py row_spread_stat`]

For each row: spread = max − min over the 8 nodes of `8 * line_cal[row] - comp_map[row][c]` (the whole `comp_map` byte,
bits 6-7 included), each node value truncated to u16 and compared unsigned, so a node with `comp_map` above
`8 * line_cal` wraps to a large value; the spread is stored as u8 (`0x029e`) before the minimum is taken; then
`row_spread` `0x20000001 = Σ (spread[row] - min spread)`, stored as u8 (wraps). Inputs are the calibration results of §9, so
the value changes only after a calibration [C]. This corrects the PR #24 description ("what the two arrays hold
is not known"): they are `line_cal` and `comp_map`. Interpretation [I]: a measure of how uneven the per-node
compensation came out; a calibration taken with a finger or water on the glass makes it large.

### 7.2 Raw anomaly counter `raised_map_counter` (`0x04f2`, frames > 10) [C, emulation: `check_signal.py raised_map_counter`]

`map_hist1` (`0x2000044c`, the last raw sample of each node) is scanned: if any sample is 255, or any row's maximum
raw value lies in 11..59, and the palm hold-off `palm_holdoff` `0x20000002` is 0, `raised_frames` `0x20000005` counts up (to 100); if neither,
it is cleared. The PR #24 text calls `0x2000044c` an unknown "byte map"; it is the raw history of §4.
Interpretation [I]: saturated nodes, or rows whose every node sits far below the calibrated ~180, are an abnormal
raw image (conductive contamination, a broken line, or a stale calibration).

### 7.3 Noise statistics and row correction `noise_stat_cm` (`0x068a`, once per frame; also passed to `detect` `0xb022` as a hook that is never called with `cfg[0x22]` = 0) [C, emulation: `check_signal.py noise_stat_cm`, incl. the
statistics words and both recalibration returns]

Over the 104 nodes of the difference image (after `d0ba`):
`neg = Σ d (d < -40)` (s16, wraps), `pos = Σ d (d > 40)` (u16, wraps), `n30 = #(d > 30)` (u16). Right after the sums,
before either recalibration return, `neg` is stored as u16 at `0x2000089e` and `pos` at `0x200008a0`.

```c
row_spread = *(u8*)0x20000001;  neg_peak = *(u16*)0x20000008; /* neg_peak: init 1000 (0x0218) */
if (row_spread > 25) {                                      /* uneven calibration */
    if (neg < -500 && |neg| > pos) { S[0] |= 1; feed timer; delay(5000) /* 0xd516, about 48-73 ms, G-TIME-3 */; neg_peak = 6000; return; }
    if (neg < -200 && |neg| > neg_peak) neg_peak = |neg|;
} else {
    if (|neg| > pos && neg < -400) neg_peak = 6000;
    else if (neg < -200 && |neg| > neg_peak) neg_peak = |neg|;
}
if (raised_frames /* 0x20000005 */ > 20 && palm == 0 && *(u8*)0x20000003 == 0 && pos < 600) {
    S[0] |= 1; neg_peak = 6000; raised_frames = 0; return;  /* request calibration */
}
if (n30 > 30 && !(S[0] & 8) && frame_counter > 100) { if (palm < 10) palm = 60; }   /* 0x20000002 */
else if (n30 > 10 && palm != 0 && palm < 10) palm = 60;
if (palm) palm--;
for (row = 0; row < 13; row++) {
    sum = Σ map[row][c] (s16, wraps); avg = sum / 8 (toward zero);
    if (max d in row > 60) idle_frames = 0;                 /* 0x20000a1d: keeps the touched period */
    for (c = 0; c < 8; c++) { d = map[row][c];
        if (avg > 0) { if (d >= avg) { if (*(u8*)0x20000003) d -= avg; else if (d < 60) d -= avg / 2; }
                       else if (d > 0) d = 1; }
        else         { if (d <= avg) d -= avg; else if (d < 0) d = -1; }
        map[row][c] = d; }                                 /* stored as s16, wraps */
}
statistics into 0x20000890..                                /* only here, after the row loop, see below */
```

Statistics block `noise_stats` `0x20000890`, all u16 stores, in this order after the row loop: `+0x06` `detect_thr`
(`0x20000a1a`, u8 zero-extended), `+0x08` `row_spread` (u8 read at entry), `+0x0a` `palm` after this frame's update
and decrement, `+0x0c` `*(u8*)0x20000003`, `+0x12` bits 0-15 and `+0x14` bits 16-31 of `frame_counter` `0x2000000c`
(two u16 halves, not one u32; `+0x14` reads 0 while the counter is below 65536), `+0x16` `neg_peak`. `+0x0e` (`neg`)
and `+0x10` (`pos`) are written earlier, on every call. A call that takes either recalibration return writes only
`+0x0e`/`+0x10`; the other words keep the values of the last full pass. `0x068a` never writes `+0x00..+0x05` [C,
emulation: `check_signal.py noise_stat_cm` compares all twelve words, from random start values, on both paths].
`0x200008a6` is write-only [C].

All constants are immediates (`±40` at `0x069c`/`0x06b8`, `30`, `-200`, `-400`, `-500` literal `0x0898`, `25`, `20`,
`600`, `60` at `0x08ac`, `10`, `100`) or literal-pool words (`5000` at `0x08a0`, `6000` at `0x08a4`) [C]. `0x20000003`
is written only by init (0) [C], so the full-average branch never runs. `neg_peak` (`0x20000008`) is never compared; it is a
statistic [C].

`delay` `0xd516(n)` is a busy loop of `n` × 38 inner passes, about 233 cycles per unit with zero wait states [C
instruction count]. Clock [I, not settled, G-TIME-3]: the read-only session of 2026-12-01 (issue #7 comment
7309893428) timed the mode-1 dump-offer loop and gives 24.19 MHz if that loop takes 8 cycles per pass; at that clock
one unit is 9.6 µs and `0xd516(5000)` about 48 ms. The older estimate from the acknowledge timeout (16 MHz, 73 ms)
disagrees: 37500 passes of the 10-cycle loop at `0x0650-0x065c` take 15.5 ms at 24.19 MHz, not the measured
23.5 ms, so either the flash loop has about 5 more cycles per pass (wait states on flash fetches, while `delay` and
the mode-1 loop run from ROM) or a cycle count is wrong. Either way it is about 50 ms, not the 5 ms the PR #24 noise
notes guessed (G-DOC-3). It runs only on the uneven-calibration recalibration
path. Both reports the flash code writes by itself (the count-0 release of §16 and the palm empty report) carry
point count 0, so this path never produces the "count 1, status 0" reads (PR #24 analysis, confirmed by §12.5).

Interpretation [I]: (1) after a calibration that was uneven (§7.1) and a strongly negative image (raw far above
the reference, the signature of a finger that was on the glass during calibration and is now gone), recalibrate;
(2) a persistent raw anomaly without a real touch also recalibrates; (3) more than 30 nodes above 30 is a palm and
suppresses reports for about 60 frames (the report side is in §16); (4) a second, flash-side row common-mode
correction that removes half the row mean from moderate nodes and leaves strong nodes (≥ 60) alone. On a node
corner a finger's nodes are moderate and lose part of their value here (PR #24 analysis, kept as [I]). The palm hold-off counts frames: `0x068a` runs once per frame (§7.4).

### 7.4 Who calls `noise_stat_cm` (`0x068a`)

The main loop calls it once per frame [C]. `detect` (`0xb022`) receives its address and calls it only from the second
detection pass `detect_core(1, cb)` (`0xae7c`), which runs only when `diag_c` `0x20000a5d` ≥ 10; that byte is written only by `state_reset` (0) and `detect_post_c` (`0xa23e`), which runs
only with `cfg[0x22]` ≠ 0 [C]. So in the vendor configuration it runs once per frame. `detect_core` skips the call
when the hook is 0 (`0xaf14-0xaf18`), so `detect(0)` is safe in any configuration [C].

## 8. Baseline drift `baseline_drift` (`0xcee8`) [C, emulation: `check_signal.py baseline_drift`]

```c
void baseline_drift(void)                               /* cee8, frame step 18 */
{
    if (idle_frames < 5 || *(u8*)0x20000a5c) return;    /* 0xcf00-0xcf0c: quiet_frames 0x20000a1d, not frames_since_reset;
                                                           a5c: set only by cdf4 (never called), cleared by state_reset */
    lim = 2 * (cfg[0x01] & 0x7f);                       /* 24 */
    dec = 0; inc = 0;
    if (cm_pos >= 120) { cm_pos -= 120; dec = 1; }      /* 0x20000a16, s16 */
    if (cm_neg <= -140) { cm_neg += 140; inc = 1; }     /* 0x20000a18, s16 */
    maxpos = -2000; minneg = 2000;
    for all nodes n (cfg[0x03] x cfg[0x04]): d = map[n];
        if (d >= lim) { if (idle_frames % 100 == 99) ref[n] -= lim >> 1; }   /* cb_mod, signed */
        else if (d > 0) { maxpos = max(maxpos, d); if (dec) ref[n]--; }
        else if (d < 0) { minneg = min(minneg, d); if (inc) ref[n]++; }
    cm_pos = (u16)cm_pos + maxpos; cm_neg = (u16)cm_neg + minneg;   /* stored as 16 bits, wraps */
}
```

**The reference is frozen while a touch is present** [C]: the gate is `quiet_frames` (`0x20000a1d`, frames without a
detected touch, §17) `< 5`. At step 18 it holds the count of the previous frame, unless `noise_stat_cm` (step 14)
has just cleared it because a row had a node above 60 (§7.3). So nothing drifts while a touch is detected, during the
five frames after the last touched frame, or while any node exceeds 60; it also pauses for five frames each time
the u8 count wraps from 255 to 0 in the idle period (§17). Round 1-5 of this document gated it on
`frames_since_reset`, which would let the baseline creep under a resting finger.

Interpretation [I]: between touches the reference follows the raw image slowly. A node that reads below its
reference by less than 24 counts lowers the reference by 1 whenever the per-frame maximum of such differences has
added up to 120; a node above its reference raises it by 1 whenever the negative minima have added up to -140. A
node at touch level (`d ≥ 24`, but no node above 60 and no detection) is absorbed by 12 counts when `quiet_frames`
is 99 or 199: a weak stuck touch-like region is eaten while no touch is reported. If no node is positive,
`drift_acc_pos` falls by 2000 per run and wraps after about 17 runs, which then lets one decrement through; harmless
because no node qualifies [C arithmetic, I consequence]. Rows not converted this frame are 0 and do not drift.

## 9. Calibration `recal` (`0xb3d0`) [C, read; executing it needs a conversion stub]

Runs at the start of a frame when `S[0]` bit 0 is set [C]. Requesters of bit 0: main loop entry (`0x02e0`), wake
from sleep (`0x04cc`), `noise_stat_cm` (two paths, §7.3) [C]; the D1xx command handler and the streaming mode also touch
`S[0]` ([touch-firmware.md](touch-firmware.md) §9).

```c
void recal(void)                                       /* b3d0 */
{
    timer_load(60);                                    /* b4b4 */
    chain = 0;
    cb_afe_loader();                                   /* S+0x14 = flash 0x0180 */
    alt_flag = 0; REG8(0x4000103c) |= 6;
    for (row = 0; row < cfg[0x03]; row++) b75a(1, 1, row);       /* all TX released */
    b524(2);
    cal_line_gain();                                   /* b2bc */
    cal_nodes();                                       /* b1ac */
    b524(0);
    if (cfg[0x07]) { alternate channels with REG16(0x40001086) = cfg16(0xb6) ... }   /* off */
    b524(2); b660(2, 0); REG8(0x4000103c) &= ~6;
    state_reset();                                     /* 8e92: frames_since_cal = 1, det_thr = cfg[0x00], ... */
}

void cal_line_gain(void)                               /* b2bc: per row, the value of REG16(0x4000108c) */
{
    for (row = 0; row < cfg[0x06]; row++) {
        feed timer; comp[row][*] = 0x3f;
        v = 0x80; bit = 0x80; first_ok = 0x80;
        while (bit) {                                  /* phase 1: lower v until the row minimum reaches cfg[0x2a] */
            REG16(0x4000108c) = v; convert row once; lo = min(row), hi = max(row);
            if (lo < cfg[0x2a]) { if (bit == 8) break; v &= ~bit; }         /* cfg[0x2a] = 20 */
            else if (first_ok == 0x80) { first_ok = bit; break; }
            bit >>= 1; v |= bit;
        }
        comp[row][*] = 0;
        v = all bits <= first_ok; target = cfg16(0xa4) - cfg[0x2b];          /* 180 - 20 = 160 */
        for (bit = first_ok; bit; bit >>= 1) {         /* phase 2: smallest v with row maximum <= 160 */
            v &= ~bit; REG16(0x4000108c) = v; convert; if (max(row) > target) v |= bit;
        }
        line_cal[row] = v;
    }
}

void cal_nodes(void)                                   /* b1ac + b0a0: per node, comp[row][c] */
{
    for (row = 0; row < cfg[0x06]; row++) {
        v = line_cal[row] ? line_cal[row] : 1;
        for (tries = 0; tries < 5; tries++) {
            if (tries && retry && v < 255) v++;        /* raise REG16(0x4000108c) when a node saturates */
            feed timer; REG16(0x4000108c) = v;
            start = highest power of two <= (v << 3), at most 0x20;
            retry = cal_node_sar(row, start, limit = (u16)(v << 3));         /* b0a0 */
            if (!retry) break;
        }
        line_cal[row] = v;
    }
}

int cal_node_sar(int row, int bit, int limit)          /* b0a0 */
{
    comp[row][*] = 0; drive row; flag = 0;
    for (step = (bit ? 0 : 1); step <= 4; ) {
        for (c = 0; c < 8; c++) { comp[row][c] |= bit; if (comp[row][c] > limit) comp[row][c] &= ~bit; }
        load comp; convert row once without clamp (shift cfg[0x0e] | 0x80);
        for (c = 0; c < 8; c++) {
            e = raw[c] - cfg16(0xa4);                  /* 180 */
            if (step == 0) { if (e > 24) comp[row][c] &= ~bit; }
            else if (e > 19 && comp[row][c]) comp[row][c]--;
            else if (step == 5 && raw[c] > 220 && comp[row][c] == 0 && !flag) flag = 1;   /* node saturates even at code 0 */
        }
        bit >>= 1;
        /* loop: at the top, step++ when bit == 0; continue while step <= 4 at the bottom, so the
           bodies run for the SAR bits (step 0) and then for step = 1..5 (five fine-tuning conversions) */
    }
    release row; return flag;
}
```

[C] for the control flow and constants (`b0a0-b3ce`; `cal_line_gain` `0xb2bc`, `cal_nodes` `0xb1ac`, `cal_node_sar` `0xb0a0`). Phase 1 of `b2bc` stops at the first bit that gives an
acceptable minimum, so `first_ok` is a coarse range; when `cal_node_sar` reports a node above 220 with code 0, `b1ac`
raises `REG16(0x4000108c)` by one and repeats the row (at most 5 tries).

Interpretation [I]: `REG16(0x4000108c)` is a per-row gain (a larger value lowers the raw level), chosen so that the
strongest node of the row reads about 160 with no compensation; then each node's 6-bit compensation code
(`comp_map`, written to the RX channel register as `comp_map << 2 | 0xf00`) raises it to about 180-204. A finger lowers
raw values from there; `d` is measured against this level.

After the calibration `state_reset` (`8e92`) clears the flags, sets `frames_since_reset = 1`, `detect_thr = cfg[0x00]`,
period `= cfg[0x6b]`, tick 1 and noise level 1, and clears `noise_mask` `0x20000adc` (the level masks
`0x20000ad0-0x20000ad8` are rewritten by `noise_classify` every frame) [C, `0x8e92-0x8f48`; complete write list in
[touch-firmware.md](touch-firmware.md) §12.2]; the next four frames re-capture the reference (§2.3, §6).

## 10. Detection `detect` (`0xb022`) / `detect_core` (`0xae7c`) [`detect`: C, read; `detect_core`: C, emulation: `check_detect.py`]

```c
void detect(void (*cb)(void))                          /* b022, cb = flash 0x068b */
{
    cand_count = 0; found = 0;                         /* 0x20000a1f, 0x20000a20 */
    S[0] = (S[0] & ~2) | ((S[0] >> 1) & 2); S[0] &= ~4;   /* bit 1 = previous frame's bit 2 */
    if (cfg[0x22]) *(u8*)0x20000a22 = 0;
    detect_core(0, cb);
    if (*(u8*)0x20000a5d >= 10) detect_core(1, cb);     /* never with cfg[0x22] = 0 */
    if (cfg[0x22]) a23e();
    drop_weak_cands();                                 /* a14c */
    ref2_update();                                     /* 9fb0 */
}

void detect_core(int second, void (*cb)(void))         /* ae7c */
{
    thr = det_thr;                                     /* 0x20000a1a */
    p = (mask12 == 0 && *(u8*)0x20000a5d < cfg[0x2c] && *(u16*)0x20000a2c <= (cfg[0x0c] & 0x7f) + 10)
        ? cfg[0x9b] : 0;                               /* region-grow mode, 1 when quiet */
    if (second) { map[n] = ref2[n] - hist1[n] for all n; if (cb) cb(); ... }   /* null test 0xaf14-0xaf18 */
    for (row = 0; row < cfg[0x06]; row++)
        for (col = 0; col < cfg[0x05]; col++) {
            if (comp[row][col] >> 6) continue;         /* node already used by a blob this frame */
            if (map[row][col] < thr) continue;
            if (!local_max(row, col)) continue;        /* ad54 */
            if (!finger_gate(...)) continue;           /* abf0: returns 1 when cfg[0x22] = 0 */
            found = 1;
            centroid(row, col, p);                     /* a344: sets S[0] bit 2, then appends a candidate, absorbs the peak, or rejects (clears bit 2) */
            if (S[0] & 4) { if (cand_count < cfg[0x0b]) continue; return; }
            idle_frames = cfg[0x8c] - 1; *(u8*)0x20000a60 = 0; return;      /* rejected: abort the frame */
        }
}
```

[C] (`b022-b08a`, `ae7c-b020`). Notes:

- **Local maximum `local_max` (`0xad54`)** [C]: the 3 × 3 neighbourhood of `(row, col)`, out-of-panel neighbours = 0; the node is a
  peak if `UL ≤ c, U < c, UR < c, L ≤ c, R < c, DL < c, D ≤ c, DR ≤ c` (ties: a node is not a peak if its upper,
  upper-right, right or lower-left neighbour is equal; an equal upper-left, left, lower or lower-right neighbour is
  allowed (upper = row − 1, right = column + 1). So of two equal nodes in one row the right one is the peak, of two in
  one column the upper one; two equal nodes on the main diagonal both pass, and the first in scan order becomes the
  candidate, whose blob flags the other in `comp_map` bits 6-7 (unless an earlier blob has already flagged the first;
  then the second is the candidate); of two equal nodes on the anti-diagonal neither is a peak, and a filled 2 × 2 or
  larger rectangular plateau has no peak at all, so no candidate although the nodes exceed `detect_thr` [C: branches
  `0xae3c bgt` UL, `0xae44 bge` U, `0xae4c bge` UR, `0xae54 bgt` L, `0xae5c bge` R, `0xae64 bge` DL, `0xae6c bgt` D,
  `0xae74 bgt` DR; emulation-checked models `detect_model.local_max` and `detect_core` (`check_detect.py`)]; how often
  such ties occur in real frames is [U]). It also fills a 3-entry profile from `0x20000896..` (written by `0x068a` and `ca68`) that only the
  disabled `finger_gate` (`0xabf0`) uses.
- Up to `cfg[0x0b]` (6) candidates. A rejection by `a344` (large object, §11) clears all candidates of the frame.
- This function, `local_max` and `finger_gate` (with `cfg[0x22]` = 0) are covered by the emulation check of §11 [C, emulation].
- **`drop_weak_cands` (`0xa14c`)** [C, emulation: `check_signal.py drop_weak_cands`]:

```c
void drop_weak_cands(void)                              /* a14c */
{
    if (cand_count <= 1) return;
    u16 sum = 0;
    for (i = 0; i < cand_count; i++) sum += (u16)map[cand_peak[i].row][cand_peak[i].col];   /* ldrh, stride cfg[0x04] */
    m = (u16)(sum / cand_count) >> 1;                   /* cb_div */
    if (det_thr >= m) return;
    for (i = 0; i < cand_count; i++)
        if ((s16)map[cand_peak[i].row][cand_peak[i].col] < m) {
            shift cand_peak[i+1..] and candidates[i+1..] down by one; cand_count--;
        }                                               /* i still advances (0xa232): the entry moved into place i is not tested */
}
```

  Weak secondary peaks next to strong ones are dropped, but of two adjacent weak candidates in the list only the
  first is removed (the reviewer's example: peaks 44, 43, 311 with `detect_thr` 46 give `m` = 66 and two survivors).
  Rounds 1-5 said "every candidate below `m`", which was wrong.
- **`ref2_update` (`0x9fb0`)** [C, emulation: `check_signal.py ref2_update`, vendor path]: every 30th idle frame (`quiet_frames % 30 == 29`)
  copies `map_hist1` to `ref2` and `cfg[0x04]` halfwords `0x200008be..` to `0x200008e6..` (`0xa010-0xa022`); the IIR update of
  `ref2` outside the touched area runs only when `0x20000a5d ≥ cfg[0x2c]` (never here); finally it clears bits 6-7
  of every `comp_map` entry.
- The second reference `ref2` and the second pass are dead in the vendor configuration (`cfg[0x22]` = 0) [C].

## 11. Centroid and coordinates `centroid` (`0xa344`)

Signature [C, caller `detect_core` `0xafc6-0xafd0`]: r0 = `&raw_diff[row][col]` (the peak), r1 = `&comp_map[row][col]`,
r2 = `row`, r3 = `col`, stack word = `p` (0, or `cfg[0x9b]` = 1 when quiet, §10). Locals live on a 0x13c-byte frame;
the stack offsets in the comments are those of the listing. The whole function is transcribed below, with every
constant [C, emulation: `check_detect.py`; `0xa344-0xabee`]. This section is the evidence for G-TRK-7.

```c
static const s8 DC[4] = { 1, 1, 0, -1 }, DR[4] = { 0, 1, 1, 1 };   /* walk_dir_table 0xd556-0xd55d: four column steps, four row steps */
/* half-direction i = side * 4 + dir: 0 right, 1 down-right, 2 down, 3 down-left, 4 left, 5 up-left, 6 up, 7 up-right
   (right = increasing column, down = increasing row) */

void centroid(int row, int col, int p)                  /* a344 */
{
    int N = cfg[0x06], M = cfg[0x05], thr = cfg[0x00] >> 2, peak = map[row][col];   /* 13, 8, 9 */
    u8 cnt[4][2] = { 0 }, w = 0, shortdirs = 0;         /* sp+0xe4, sp+0x80, sp+0xbc */
    s8 ec[9], er[9];                                    /* extent column / row per half-direction: sp+0xd8, sp+0xcc */
    S[0] |= 4;                                          /* 0xa374, before the walk, whatever follows */

    if (p != 2)                                         /* phase 1, walk: 0xa3c6-0xa550 */
        for (dir = 0; dir < 4; dir++) for (side = 0; side < 2; side++) {
            i = side * 4 + dir;  dc = side ? -DC[dir] : DC[dir];  dr = side ? -DR[dir] : DR[dir];
            ec[i] = col; er[i] = row; r = row; c = col;
            for (;;) {
                prev = map[r][c]; r += dr; c += dc;
                if (r < 0 || r >= N || c < 0 || c >= M) break;
                u = comp[r][c] >> 6;
                if (u) {                                /* node flagged by an earlier blob of this frame */
                    if (u == 3 && cnt[dir][side] <= 1) { comp[row][col] |= 0xc0; return; }  /* peak absorbed */
                    if (u == 2) { ec[i] = c; er[i] = r; cnt[dir][side]++; }                /* wall node: becomes the extent */
                    else if (*(u8*)0x20000a5d >= cfg[0x2c]) return;                       /* never here: a5d is 0 */
                    break;
                }
                v = map[r][c];
                if (v <= thr) break;
                if (p == 1) {
                    diff = (s16)(prev - v);  m = 2 * (max(peak, v) >> 2);
                    if (diff < -m) break;               /* rises again by more than m: not this blob */
                    ec[i] = c; er[i] = r; cnt[dir][side]++; w++;
                    if (diff > m) break;                /* steep drop: node kept, walk ends */
                } else { ec[i] = c; er[i] = r; cnt[dir][side]++; w++; }
            }
        }

    if (p == 1)                                         /* phase 2, valley cut: 0xa55c-0xa7ae */
        for (dir = 0; dir < 4; dir++) for (side = 0; side < 2; side++) {
            n = cnt[dir][side];
            if (n <= 1) { shortdirs++; continue; }
            if (side == 1 && dir != 0) continue;        /* only right, down-right, down, down-left, left */
            i = side * 4 + dir;  dc, dr as in phase 1;  q = (dir + 2) % 4;      /* q: the perpendicular direction */
            u32 sum[12]; dec = 0; r = row; c = col;     /* sp+0x24 */
            for (k = 0; k <= n; k++, r += dr, c += dc) {
                if (k >= 12) { ec[i] = c - dc; er[i] = r - dr; break; }
                sum[k] = map[r][c];
                for (sg = +1; sg >= -1; sg -= 2)        /* both ways along q from (r, c) */
                    for (rr = r + sg * DR[q], cc = c + sg * DC[q];
                         rr, cc inside && !(comp[rr][cc] >> 6) && map[rr][cc] > thr;
                         rr += sg * DR[q], cc += sg * DC[q])
                        sum[k] += map[rr][cc];
                if (k == 0) continue;
                if (sum[k - 1] + cfg[0x1a] >= sum[k]) { if (sum[k] < sum[k - 1]) dec = 1; }   /* unsigned compares; cfg[0x1a] = 100 */
                else if (dec) {                         /* fell, then rose by more than cfg[0x1a]: valley at k - 1 */
                    ec[i] = c - dc; er[i] = r - dr;
                    for (j = -1; j <= 1; j++)           /* node k - 1 and its two neighbours along q */
                        if (inside(r - dr + j * DR[q], c - dc + j * DC[q])) comp[r - dr + j * DR[q]][c - dc + j * DC[q]] |= 0x80;
                    break;
                }
            }
        }
    if (p == 2) shortdirs = 8;                          /* 0xa7b0 */
    if (shortdirs == 8)                                 /* single-node blob: 3 x 3 box, 0xa7ba-0xa828 */
        for (i = 0; i < 8; i++)
            (ec[i], er[i]) = the neighbour of the peak in half-direction i if inside the panel, else (col, row);
    ec[8] = ec[0]; er[8] = er[0];                       /* 0xa82a-0xa848 */

    thr1 = cfg[0x01]; Sd = Sx = Sy = 0; u16 n = 0;      /* phase 3, accumulation: 0xa84a-0xaa16; sp+0x74, 0x7c, 0x78, 0x84 */
    for (quad = 0; quad < 4; quad++) {
        a = 2 * quad; b = a + 1; e = a + 2;             /* quad 0: right, down-right, down; 1: down, down-left, left; ... */
        if (quad == 1 || quad == 3) swap(a, e);         /* a: on the peak row (right or left); e: on the peak column */
        dirn = quad < 2 ? -1 : +1;                      /* column fills run toward the peak row */
        for (seg = 0; seg < 2; seg++) {                 /* a -> b, then b -> e */
            from = seg ? b : a;  to = seg ? e : b;
            inward = (quad == 0 || quad == 3) ? ec[from] >= ec[to] : ec[from] <= ec[to];
            fill = seg ? 1 : inward;  t = inward;
            c = ec[from]; r = er[from];
            for (;;) {                                  /* staircase from 'from' to 'to', one axis per step */
                visit(c, r, fill, dirn);
                if (c == ec[to] && r == er[to]) break;
                if (!t) { c += sign(ec[to] - c); t = 1; } else { r += sign(er[to] - r); t = 0; }   /* sign(0) = 0 */
            }
        }
    }

    if (*(u8*)0x20000a5d == 0) {                        /* large object: 0xaa18-0xaaaa */
        lim0 = (cfg[0x0c] & 0x80) ? (cfg[0x0c] >> 1) & 0x3f : 0;                    /* 0 */
        if (*(u16*)0x20000a2c >= lim0) {
            lim = (*(u16*)0x20000a2e >= cfg[0x0d]) ? (u8)(cfg[0x19] - 2) : (u8)(cfg[0x19] + 2);   /* 28 */
            if (n >= lim) { cand_count = 0; S[0] &= ~4; return; }
        }
    }
    for (axis = 0; axis < 2; axis++) {                  /* coordinates: 0xaaac-0xabb0 */
        /* X: idx = col, len = M, s = Sx, k = cfg32(0xc0) = 15360, lin = (s8)tab_1824[col] (pointer 0x20000a9c), lim = cfg16(0xa0) = 480, offsets cfg[0x5b] near, cfg[0x5c] far
           Y: idx = row, len = N, s = Sy, k = cfg32(0xc4) = 9452,  lin = (s8)tab_1804[row] (pointer 0x20000a98), lim = cfg16(0xa2) = 480, offsets cfg[0x5d] near, cfg[0x5e] far */
        if (idx == 0 || idx == len - 1) {
            far = (idx == len - 1);                     /* checked first: len - 1 wins when len == 1 */
            in = far ? node one step back (col - 1 or row - 1) : node one step forward (col + 1 or row + 1);
            e = cb_edge((u8)cfg[far ? far_off : near_off], axis, &map[row][col], in, row, col);   /* ldrb: zero-extended */
            o = e + lin;                                /* slot 0x20000abc: flash 0x0aa9; when 0, ROM 0xa2f6 */
        } else
            o = lin + 128;                              /* half cell */
        pos = ((s << 8) / Sd + o) * k;                  /* 32-bit; cb_div: signed, truncating, 0 when Sd == 0 */
        if (pos < 0) pos = 0;
        pos >>= 16;
        if (pos > lim) pos = lim;
        if (axis == 0) candidates[cand_count].x = pos; else candidates[cand_count].y = pos;
    }
    candidates[cand_count].amp = (u32)Sd >> cfg[0x08]; /* logical shift; cfg[0x08] = 2 */
    cand_peaks[cand_count].col = col; cand_peaks[cand_count].row = row;   /* byte 0 column, byte 1 row: 0xabce-0xabe6 */
    cand_count++;
}

void visit(int c, int r, int fill, int dirn)            /* 0xa948-0xa9f2 */
{
    for (;;) {
        f = comp[r][c];
        if (f & 0x40) return;                           /* visited by this or an earlier blob */
        d = map[r][c];
        if (d >= thr1 || (shortdirs == 8 && d >= 0)) {
            if (f & 0x80) d >>= 1;                      /* wall node: half weight */
            Sd += d; Sx += c * d; Sy += r * d; n++;
            if (f & 0x80) return;                       /* wall node: never flagged, the column ends here */
        }
        comp[r][c] = f | (w >= cfg[0x18] ? 0xc0 : 0x40);     /* cfg[0x18] = 10 */
        if (!fill || r == row) return;
        r += dirn;
    }
}
```

What follows from it [C, from the instructions and the emulation check below]:

- **Region.** Phase 1 walks from the peak in the eight half-directions of `walk_dir_table` (`0xd556-0xd55d`) and records the last accepted node
  of each as a vertex. A node is accepted while it is inside the panel, unflagged and `d > cfg[0x00] >> 2` (9).
  With `p` = 1 the step from the previous node must also stay within `±2 × (max(peak, d) >> 2)`: a rise beyond it
  stops before the node (a second finger), a drop beyond it keeps the node and stops. `w` counts the accepted nodes
  of all eight walks; wall nodes (below) end a walk as its vertex but do not count.
- **Valley cut (`p` = 1 only).** For the five half-directions right, down-right, down, down-left and left, and only
  if that walk accepted at least two nodes, phase 2 sums each node on the walk with the run of unflagged nodes
  above `cfg[0x00] >> 2` on both sides perpendicular to it (a cross-section profile, up to 12 entries). When the
  profile has fallen once and then rises by more than `cfg[0x1a]` (100), the vertex is pulled back to the node before
  the rise and that node and its two perpendicular neighbours get bit 7 (`0x80`, a "wall"). The up, up-left and
  up-right walks are never cut, so two fingers one above the other are split only by phase 1. A walk of 12 or more
  nodes (only possible downward from row 0) is cut to 11.
- **Fill.** Phase 3 covers the octagon of the eight vertices quadrant by quadrant: it runs a staircase along each
  edge (the edge from the diagonal vertex to the up or down vertex always, the edge from the left or right vertex
  only when its columns run toward the peak column) and fills every column it touches from the edge to the peak
  row. Every visited
  node gets bit 6 (`0x40`), or `0xc0` when `w ≥ cfg[0x18]` (10), and is never visited again in this frame, by any
  blob. Nodes with `d ≥ cfg[0x01]` (12) are accumulated; others are only flagged. A wall node (`0x80` without bit
  6) is accumulated at half weight, is not flagged and ends its column fill, so a later blob that reaches it counts
  it again.
- **Absorption.** A walk that meets a node flagged `0xc0` (a blob of at least `cfg[0x18]` walked nodes) within its
  first two steps ends the call: the peak gets `0xc0`, no candidate is added, and `S[0]` bit 2 stays set from the
  entry. A walk that meets a `0x40` node just stops there.
- **Single-node blob.** When all eight walks accepted at most one node (`shortdirs` = 8, only possible with `p` = 1),
  or with `p` = 2 (not used: `cfg[0x9b]` = 1), the region is the 3 × 3 box around the peak and nodes with `d ≥ 0`
  are accumulated as well. With `p` = 0 (level-3 noise, §5) this exception never applies.
- **Large object.** With `0x20000a5d` = 0 (always here) and `n ≥ cfg[0x19] - 2` (28) accumulated nodes (wall nodes
  count each time), the frame has no touch: the candidate count `0x20000a1f` goes to 0 and `S[0]` bit 2 is
  cleared; `detect_core` then sets `quiet_frames = cfg[0x8c] - 1` and returns (§10). This is the ROM side's palm
  rejection; the flash has its own (`palm_holdoff` `0x20000002`, §7.3). `+ 2` instead of `- 2` applies when
  `0x20000a2e < cfg[0x0d]`, which needs `cfg[0x22]` ≥ 2.
- **Coordinates.** `(Sx << 8) / Sd` is the amplitude-weighted column in 1/256 cell. Interior peaks add half a cell
  (128) and the linearity offset `lin` (§3.6 of the config doc: X 20, 5, 0, 0, 0, 0, -5, -20; Y 20, 5, 0 … 0, -5,
  -20); edge peaks add the edge callback instead of 128. Scales: 15360 / 65536 × 256 = 60 units per column
  (8 × 60 = 480), 9452 / 65536 × 256 = 36.92 per row (13 × 36.92 = 480).
- **Candidate record.** `cand_peaks` holds the column in byte 0 and the row in byte 1 (`0xabda`, `0xabe6`);
  `trk_update` copies them in that order into slot bytes 4 and 5 (§12.1).

**Emulation check** [C, emulation]: the ROM `detect_core` `0xae7c` (with `centroid`, `local_max` `0xad54`,
`finger_gate` `0xabf0` and the flash callbacks `0x045d`, `0x0465`, `0x0aa9`) was run in the unicorn 2.1.4 CPU
emulator on the vendor image and `rom.bin` (flash mapped at 0, ROM at `0x8000`, RAM with `cfg_ptr`, the callback
slots, `tab_1804`/`tab_1824`, `detect_thr`, `noise_mask12`, `raw_diff` and `comp_map` set), next to a Python
transcription of the §10 and §11 pseudocode. 40,000 random frames (one to four Gaussian blobs of 15-600 counts and
0.35-3 nodes width on noise, a random single node in 15 %, random `0x40`/`0x80`/`0xc0` flags in 20 %, `detect_thr`
37-60, `cfg[0x01]` 12-127, `cfg[0x1a]` 0-100, `cfg[0x9b]` 1 or 2, `cfg[0x18]` 0-10, `cfg[0x19]` 12 or 30,
`noise_mask12` 0 or 1, edge slot flash or 0) gave identical candidates, `cand_peaks`, candidate count, every
`comp_map` byte, `S[0]` bit 2 and `quiet_frames` in every frame; each of five deliberate changes to the
transcription (valley cut on all eight sides, wall nodes flagged, a signed offset in the ROM default, `≥` instead of
`>` in the valley test, absorption at count 0) produced mismatches. The harness is
`tools/touchfw/re/emu/check_detect.py` (see its [README](../tools/touchfw/re/README.md)) and reads only the two local
images.

**Edge callback** (slot `0x20000abc`, flash `cb_edge` `0x0aa8`, ROM default `rom_edge_default` `0xa2f6`) [C,
`0xaaf6-0xab40`, `0x0aa8-0x0b1c`, `0xa2f6-0xa342`; emulation: `check_detect.py`, both slot values]:

```c
u32 cb_edge(u32 off_u8,          /* r0: cfg[0x5b] X near, 0x5c X far, 0x5d Y near, 0x5e Y far, loaded with ldrb */
            u32 axis,            /* r1: 0 X, 1 Y */
            const s16 *peak,     /* r2: &raw_diff[row][col] */
            const s16 *inner,    /* r3: the node one step inside the panel along the axis */
            u32 row, u32 col);   /* [sp], [sp+4] */
s32 v = cb_div(abs32((s32)*inner) << 7, (s32)*peak);    /* ldrsh both; 32-bit rsbs, so -32768 -> 32768; slot 0x20000ab4 */
if (v > 127) v = 127;                                   /* signed: a negative quotient (negative peak) is kept */
far = axis ? row != 0 : col != 0;                       /* index only: the callback runs at index 0 or len - 1 */
if (far) v = 256 - v;
v += offset;                                            /* flash 0x0aa8: cfgS8(far ? far_off : near_off), read by
                                                           itself (ldrsb), r0 ignored; ROM 0xa2f6: r0 as passed,
                                                           i.e. unsigned (adds r0, r0, r5 at 0xa332) */
return clamp(v, 0, 256);                                /* signed compares at 0x0b0e/0x0b16 */
```

Edge cases of the vendor callback [C, read]: a zero peak gives `v` = the zero-divisor result of `cb_div`, 0 with
the vendor divide, so the near edge returns the offset and the far edge 256 + offset (both clamped); a negative peak
gives `v` ≤ 0, which the far edge mirrors above 256 and the clamp brings back to 256 unless the offset is negative
enough. On an axis of length 1 the ROM passes the far byte and the node one step back (`idx == len - 1` is tested
first, above), but the vendor callback chooses by `index != 0` and so uses the near byte without the mirror, while
`rom_edge_default` adds the far byte r0 without the mirror; the vendor panel (8 × 13) has no such axis.

With the vendor offsets (`0a f6 0a f6`: +10, -10, +10, -10) the two differ at the far edges only: the flash
callback adds -10 and gives a far-edge term of 119-246 that follows `inner / peak`; the ROM default adds 246 and
the term clamps to 256 whatever `inner / peak` is. A route-A application that leaves the slot at 0 therefore moves
every column-7 position outward by 10-137 Q8 units (2.3-32 X units) and every row-12 position by 1.4-19.8 Y units,
and loses the sub-cell variation there; near edges are the same. It must supply its own callback (or use only
non-negative offsets). Before this round the document called the default "the same with the offset passed in",
which hid the sign problem.

**The (0,0) snaps at `cfg[0x01]` ≥ 48 follow from the accumulation** [C for the arithmetic, I for the link to the
captures]. A peak is detected when `d ≥ detect_thr` (37 to 46 in quiet conditions, §6), but only nodes with
`d ≥ cfg[0x01]` enter the centroid. When `cfg[0x01]` exceeds the peak and the blob is not a single-node blob (`shortdirs` ≠ 8, which
is always the case with `p` = 0), no node is accumulated, `Sd = 0`, the division returns 0, and the
interior position becomes `(128 + lin_table[idx]) * k >> 16`: about **x = 30, y = 18** whatever the real peak
position, i.e. a candidate in the top-left corner cell. That is the "candidate inside the first 32 units of both
axes" the reviews measured (config review 1.4; touch-snap-fix), which the tracker then blends at 41 % (§13).
It cannot happen while `cfg[0x01]` ≤ 37 (the peak always qualifies), and it needs a weak peak between the
threshold and `cfg[0x01]`, which matches "no snaps at ≤ 40, snaps from 48, many at 127". On the last column the
X offset comes from `cb_edge` with `v = 256 - 128 * inner / peak`, giving x ≈ 23-53 instead of 30: the S hook's
`x < 32` test misses most of them, which explains review 4's finding that S removes the snaps on columns 0-6 and
none on column 7 (its hypothesis H1) [I, strong]. The other edges stay mostly inside the box: column 0 gives
x ≈ 7-37, row 0 y ≈ 4-23, row 12 y ≈ 14-33 (same formula with `lin_table` and the `cfgS8(0x5b..0x5e)` offsets). A higher `cfg[0x01]` also
removes the weaker side nodes from every centroid, which coarsens positions (the measured rest jitter at 64 and 127).

Measured position shape within a column [C measurement, issue #7 third review; review 3 §3]: the reported X is not
linear across a column (reported speed ripple about 3:1 at constant finger speed) and the X residual folded on the
60-unit column pitch has an amplitude of 5-6 units in F and P; whether hand or sensor is not settled. Code reading
[I]: the centroid uses only nodes with `d ≥ cfg[0x01]` and adds per-index offsets, not a sub-cell correction, so a
side column that drops below `cfg[0x01]` pulls the position toward the peak column's centre and it then jumps across
the boundary; this matches a ripple with the column pitch. No experiment has separated the two causes (G-TRK-8).

## 12. Tracking

### 12.1 Slot record (`0x2000093e + 36 * i`, i < `cfg[0x0b]` = 6) [C]

The tracker code uses this base; the report code (`88ce`, `894c`) addresses the same records from
`0x20000930 + 36 * i` (= base − 14), so its offsets are 14 larger (amplitude `+0x20` there = `+0x12` here).


| Offset | Type | Field |
|---|---|---|
| 0 | u8 | id (= slot index), `0x0f` free |
| 1 | u8 | flags; bits 0-1 = 3 while alive (the report's event code), cleared at death |
| 2 | u8 | report state: 1 reported this frame, 0 not; `0x20` is only a marker inside `trk_smooth_post` and never survives it (§12.5) |
| 3 | u8 | age in matched frames (1 at birth, max 127) |
| 4, 5 | u8 | peak column, row of the last matched candidate, copied from `cand_peaks` (`0x98f4-0x98fa`, `0x9a22-0x9a2c`); `0xff` when unmatched |
| 6 | u8 | 1 while the touch is still at its touch-down position |
| 7 | u8 | hold counter; bit 7 = matched this frame |
| 8 | u8 | current dead-band threshold |
| `0x0a`, `0x0c` | s16 | previous output x, y |
| `0x0e`, `0x10` | s16 | output x, y (reported) |
| `0x12` | u16 | amplitude |
| `0x14`, `0x16` | s16 | velocity x, y |
| `0x18`, `0x1a` | s16 | raw candidate x, y of this frame |
| `0x1c`, `0x1e` | s16 | touch-down x, y |
| `0x20`, `0x22` | s16 | raw position at the last accepted update |

### 12.2 Frame step: flash `tracker` (`0x12e0`) [C, emulation: `check_signal.py tracker`, 40-frame sequences with `trk_rule`, `trk_update`, `smooth`, `trk_smooth_post`, `trk_cost`, `trk_assign`]

```c
void tracker(void)                                     /* flash 0x12e0; ROM 9e9c is the unused original */
{
    if (mode == 5) goto end;
    u8 *s2c = (u8*)0x20000668, *c2s = s2c + 6; u16 *cost = (u16*)(s2c + 12);   /* scratch in raw_diff bytes 0-83, after detection */
    for (i = 0; i < cfg[0x0b]; i++) { s2c[i] = 0xff; if (slot[i].hold == 0) slot[i].id = 0x0f; }
    m = 0;
    if (cand_count) {
        m = trk_cost(cost, &k, s2c);                   /* 9cb4: 0 = no live slot, 1 = one slot and one candidate, else max(k, n) */
        if (m == 0)      for (j = 0; j < cand_count; j++) trk_update(1, 0xff, j);            /* births */
        else if (m == 1) { s = s2c[0]; trk_update(!trk_rule(s, 0), s, 0); }
        else { trk_assign(cost, c2s, k, cand_count);   /* 9ad0: exact minimum-cost assignment */
               for (j = 0; j < cand_count; j++) { s = (c2s[j] == 0xff) ? 0xff : s2c[c2s[j]];
                                                  trk_update(!trk_rule(s, j), s, j); } }
    }
    trk_smooth_post(m);                                /* flash 0x1086 */
    if (cand_count == 0 && no_cand_frames < 1000) no_cand_frames++;    /* 0x20000006 */
    if (pressed_count && no slot with state == 1 and flags == 3) no_cand_frames = 0;
end: ;
}
```

The last test reads `pressed_count` and the slots after `trk_smooth_post`: `no_cand_frames` is cleared in every
frame that ends with `pressed_count` ≠ 0 and no slot with state 1 and flags 3; while such a slot exists, and while
`pressed_count` is 0, it only counts up in frames without a candidate [C, emulation: route A step-4 behaviour
review 2026-12-06].

The scratch arrays `s2c`, `c2s` and `cost` live in the first 84 bytes of `raw_diff` (rows 0-5; `0x20000668`, flash
literal `0x143c`; `trk_cost` clears `cfg[0x0b]`² words from `0x20000674`) [C]: the difference map is destroyed by
the tracker, so an application that wants the map after detection must copy it before calling `0x12e0`.

Direct ROM calls of the tracker, with types [C, read, call sites `0x1328-0x13b0`, `0x10d2-0x10d6`]:

```c
u8   trk_cost(u16 *cost, u8 *k, u8 *s2c);             /* 0x9cb4; reads slot_records, candidates, cand_count */
void trk_assign(const u16 *cost, u8 *c2s, u8 k, u8 n); /* 0x9ad0; n = cand_count */
void trk_update(u8 is_new, u8 s, u8 j);                /* 0x98ac; s = slot index or 0xff, j = candidate index (§12.4) */
void smooth(u8 *slot, u8 k);                           /* 0x95a4; slot = &slot_records[s] (0x2000093e + 36 s), k = 8 or 9 (§13) */
```

`trk_cost` [C, emulation: `check_cost.py`; `0x9cb4-0x9e9a`]:

```c
u8 trk_cost(u16 *cost, u8 *k, u8 *s2c)
{
    S6 = cfg[0x0b]; n = cand_count; *k = 0;
    for (i = 0; i < S6; i++) if (slot[i].id != 0x0f) s2c[(*k)++] = i;   /* live slots in index order */
    if (*k == 0) return 0;
    if (*k == 1 && n == 1) return 1;
    dx = dy = 0;
    if (*k == n) {                                      /* same count: remove the common motion */
        dx = Σ cand[j].x / n - Σ slot[s2c[a]].raw_x / *k;    /* cb_div, signed, truncating; raw_x/raw_y = slot +0x18/+0x1a */
        dy = Σ cand[j].y / n - Σ slot[s2c[a]].raw_y / *k;
    }
    for (i = 0; i < S6 * S6; i++) cost[i] = 0;
    for (a = 0; a < *k; a++) for (j = 0; j < n; j++)
        cost[a * S6 + j] = (u16)(((u16)|slot[s2c[a]].raw_x + dx - cand[j].x|) + |slot[s2c[a]].raw_y + dy - cand[j].y|);
    return *k > n ? *k : n;
}
```

`trk_assign` [C, emulation: `check_assign.py`; `0x9ad0-0x9cb2`]: `c2s[j]` = the position `a` in `s2c` of the slot given to candidate
`j`, or `0xff`. A greedy pass of mutual best matches gives a first assignment and its cost as a bound; an exhaustive
depth-first search over candidates then replaces it only by a strictly cheaper one:

```c
void trk_assign(const u16 *cost, u8 *c2s, u8 k, u8 n)   /* cost[a * S6 + j], S6 = cfg[0x0b]; n = cand_count */
{
    S6 = cfg[0x0b];
    for (i = 0; i < S6; i++) c2s[i] = 0xff;
    pairs = min(k, n); wide = max(k, n);
    u32 total = 0; found = 0; u16 slot_used = 0, cand_used = 0;   /* r5, sp+0x18 */
    jb = S6; sb = 0;                                    /* r1, ip: kept across iterations */
    while (found < pairs)                               /* greedy, 0x9b1c-0x9bd8 */
        for (a = 0; a < k && found < pairs; a++) {
            if (slot_used & 1 << a) continue;
            m = 0xffff;
            for (j = 0; j < n; j++)                     /* first cheapest free candidate of row a (strict <) */
                if (!(cand_used & 1 << j) && cost[a * S6 + j] < m) { m = cost[a * S6 + j]; jb = j; }
            m = 0xffff;
            for (b = 0; b < k; b++)                     /* last cheapest free slot of column jb (<=) */
                if (!(slot_used & 1 << b) && cost[b * S6 + jb] <= m) { m = cost[b * S6 + jb]; sb = b; }
            if (sb == a) {                              /* mutual best: take it */
                total += m; found++; c2s[jb] = a; cand_used |= 1 << jb; slot_used |= 1 << a;
            }
        }
    best = total;                                       /* depth-first search, 0x9bda-0x9cb2 */
    u8 sel[S6]; depth = 0; sel[0] = 0; u32 acc = 0; used = 0;
    for (;;) {
        s = sel[depth];
        while (used & 1 << s) s++;                      /* next free slot, including dummy slots k..wide-1 */
        if (s >= wide) {                                /* no slot left at this depth */
            if (depth == 0) break;
            depth--; s = sel[depth];                    /* undo the choice one level up */
        } else {
            acc += cost[s * S6 + depth]; used |= 1 << s; sel[depth] = s;
            if (acc < best) {
                if (depth + 1 >= n) { best = acc; memcpy(c2s, sel, S6); }   /* strictly cheaper complete assignment */
                else { sel[++depth] = 0; continue; }
            }                                           /* else: prune (costs are not negative) */
        }
        acc -= cost[s * S6 + depth]; used &= ~(1 << s); sel[depth]++;
    }
    for (i = 0; i < S6; i++) if (c2s[i] >= k || i >= cand_count) c2s[i] = 0xff;   /* 0x9c0a-0x9c28 */
}
```

Consequences [C]:

- The result always has the minimum total cost over all one-to-one assignments of `min(k, n)` pairs, so there is no
  distance gate and every candidate gets a slot while `n ≤ k`; the gate is the rule (§12.3).
- **Ties:** if the greedy assignment is already optimal it is kept, whatever other optimal assignments exist;
  otherwise the result is the first optimal assignment in the search order, i.e. the lexicographically smallest
  vector `(slot of candidate 0, slot of candidate 1, …)`, where with `n > k` a candidate may take a dummy slot
  `k … n - 1` (cost 0, because `trk_cost` cleared the whole matrix) and is reported as `0xff`. In the greedy pass a
  row prefers its first cheapest candidate and a column its last cheapest slot; a row that finds no mutual match
  waits for a later pass.
- With every free candidate of a row at `0xffff`, `jb` keeps its previous value (at first `cfg[0x0b]`, which would
  index the next row and write `c2s[6]`, the first byte of `cost`). `trk_cost` cannot produce `0xffff`: positions
  are at most 480, so a cost is at most 3 × 480 per axis, 2880 in total [C arithmetic].

Checked against the ROM [C, emulation]: the transcription returned the same 6-byte `c2s` as `0x9ad0` in 40,000
random cases (`k`, `n` = 1-6, costs 0-3 in half of them to force ties, otherwise up to `0xfffe`), and each result
was minimal against an exhaustive search; making the column choice strict (`<`) or the pruning `>` instead of `≥`
gave mismatches in a fifth to a quarter of the cases (`tools/touchfw/re/emu/check_assign.py`, which compares the
full `c2s`). The `trk_cost` pseudocode matched the ROM in 5,000 emulated cases
[C, emulation, `check_cost.py 5000`].

### 12.3 Rule `trk_rule` (`0x1222`): 1 = continue the track [C, emulation: `check_signal.py tracker`]

```c
int trk_rule(int s, int j)
{
    if (s == 0xff) return 0;
    v = |slot[s].vx| + |slot[s].vy|; if (v >= 0xffff) v = 0;
    d = |cand[j].x - slot[s].x| + |cand[j].y - slot[s].y|;              /* S hook: before this, see §18 */
    if (d < cfg[0x1c]) return 1;                                        /* 150 */
    if (slot[s].at_down == 1) {
        if (slot[s].hold < cfg[0x2d] - 1) return 0;                     /* 4 */
        if (v <= cfg[0x1b] && slot[s].age <= cfg[0x8d] && slot[s].age >= 10) return 0;   /* 40, 20 */
        if (d >= 2 * cfg[0x1c] && cfg[0x8d] >= no_cand_frames) return 0;               /* 300 */
        return d < 4 * cfg[0x1c];                                       /* 600 */
    }
    return d < 8 * cfg[0x1c];                                           /* 1200 */
}
```

`slot[s].x`, `slot[s].y` are the output position at `+0x0e`, `+0x10` (§12.1), not the raw candidate position
[C, emulation: route A step-4 behaviour review 2026-12-06: perturbing `+0x0e`/`+0x10` changes the births,
perturbing `+0x18-0x23` does not].

The ROM original `rom_trk_rule` (`0x9a30`, called only by the unused `rom_tracker` `0x9e9c`) differs in three
places [C, read (not executed: only the unused `rom_tracker` calls it), `0x9a30-0x9ace`]: its slow-young test uses `age ≥ 5` instead of 10; it has no `2 × cfg[0x1c]` /
`no_cand_frames` clause; and a track no longer at its touch-down point always continues (no `8 × cfg[0x1c]` limit):

```c
int rom_trk_rule(int s, int j)                          /* 9a30 */
{
    if (s == 0xff) return 0;
    v = |slot[s].vx| + |slot[s].vy|; if (v >= 0xffff) v = 0;
    d = |cand[j].x - slot[s].x| + |cand[j].y - slot[s].y|;
    if (d < cfg[0x1c]) return 1;
    if (slot[s].at_down != 1) return 1;
    if (slot[s].hold < cfg[0x2d] - 1) return 0;
    if (v <= cfg[0x1b] && slot[s].age <= cfg[0x8d] && slot[s].age >= 5) return 0;
    return d < 4 * cfg[0x1c];
}
```

### 12.4 Track update `trk_update` (`0x98ac`), arguments `(new, s, j)` [C, emulation: `check_signal.py tracker`]

```c
if (new) {                                              /* birth into the first free slot */
    find s with slot[s].id == 0x0f; if none: return;
    pos = raw = down = last = prev = cand[j]; peak = cand_peak[j];   /* velocity +0x14/+0x16 not touched: stale, reset by smooth at age 1 */
    id = s; age = 1; at_down = 1; db = (u8)cfg16(0xae);               /* 64 */
} else {
    raw = cand[j];
    if (at_down == 1 && |raw - down|₁ > cfg[0x1d]) at_down = 0;      /* 30 */
    mv = |raw - last|₁;
    if (db > mv && age > young_limit + 1) goto no_move;               /* dead band: output and last unchanged */
    if (age > young_limit + 1) db = cfg16(0xae) >> cfg[0x91];         /* 64 >> 3 = 8 after the first move */
    last = raw;
    smooth(slot, 8);                                                   /* 95a4, §13 */
no_move:
    if (age < 127) age++;
}
amp = cand[j].amp; flags = 3; hold = 0x80 + cfg[0x2d];                /* 0x85 */
if ((|peak.row - cand_peak[j].row| > 1 || |peak.col - cand_peak[j].col| > 1)
    && age >= 2 && age <= level_class) { age = 0; hold = 0; }          /* kill a young jumping track under noise */
peak = cand_peak[j];
```

Dead band [C]: a new track does not move until its raw position has moved `cfg16(0xae)` (64, as u8) units (L1)
from the last accepted position; after the first move the band is `cfg16(0xae) >> cfg[0x91]` (8). `young_limit`
is 1 (flash `0x035a`), so the band applies from age 3. With `cfg[0xae]` = 0 both bands are 0. This is the ROM band
the first revision of `touch-firmware.md` placed at `996c` (a block inside `0x98ac`, G-DOC-5); the flash band is in §14.

### 12.5 Post-pass `trk_smooth_post` (flash `0x1086`) and the hold [C, emulation: `check_signal.py trk_smooth_post`]

```c
void trk_smooth_post(u8 m)                              /* flash 0x1086; m (from tracker) is not used */
{
    for (s = 0; s < cfg[0x0b]; s++) {                   /* pass 1: 0x10b6-0x1182 */
        if (slot[s].id == 0x0f) continue;
        h = slot[s].hold;
        if (!(h & 0x80)) {                              /* not matched this frame */
            if (h == 2) {                               /* third missed frame: extrapolate */
                old = slot[s].pos; smooth(&slot[s], 9);
                if ((cfg16(0xae) >> 2) > (s16)((s16)|pos.x - old.x| + |pos.y - old.y|)) slot[s].pos = old;   /* flash dead band, 16 */
            } else if (pressed_count < 2)               /* pressed_count of the previous frame: a single touch */
                slot[s].state = 0x20;                   /* marker for pass 2 only */
            slot[s].peak = { 0xff, 0xff };
            if (slot[s].age <= young_limit) slot[s].hold = 0;     /* raw byte: tracks of age 1 die at once */
        }
        h = slot[s].hold & 0x7f; if (h) h--; slot[s].hold = h;
        if (h == 0) { slot[s].flags &= ~3; slot[s].state = 0; }   /* dies this frame */
    }
    pressed_count = 0;                                  /* 0x20000a23 */
    for (s = 0; s < cfg[0x0b]; s++) {                   /* pass 2: is there a slot to report? 0x1194-0x11ba */
        if (slot[s].id < cfg[0x0b] && (slot[s].age & 0x7f) > young_limit && slot[s].state != 0x20) goto report;
        slot[s].state = 0;                              /* 0x11b2: also clears every 0x20 marker it passes */
    }
    return;                                             /* nothing to report: every state is 0 */
report:
    for (s = 0; s < cfg[0x0b]; s++) {                   /* pass 3: 0x11c4-0x121e */
        slot[s].state = 0;
        if (slot[s].id < cfg[0x0b] && (slot[s].age & 0x7f) > young_limit) {
            slot[s].state = 1; pressed_count++;
            clamp slot[s].pos.x to 0..cfg16(0xa0), pos.y to 0..cfg16(0xa2);   /* signed compares */
        }
    }
}
```

The clamp compares 32-bit signed values, the position sign-extended and the limit zero-extended, so a limit of
`0x8000` or more never clamps from above [C, emulation: route A step-4 behaviour review 2026-12-06, limits 480,
`0x8000` and `0xff00` over the s16 range]. In the dead band the sum of the moves wraps to s16; with
`cfg16(0xae) >> 2` ≤ 16383 the signedness of the cfg value cannot be observed.

So `0x20` never survives the pass: either pass 2 clears it while it searches, or pass 3 rewrites every state. A
slot marked `0x20` blocks reporting only when no other reportable slot comes before it in pass 2 [C].

Consequences [C, emulation: the reviewer's `0x12e0` sequence run, five matched frames and then none, vendor image;
the post-pass itself by `check_signal.py trk_smooth_post`]:

- A matched track leaves the post-pass with `hold = cfg[0x2d] - 1` (4).
- **Lift of a single touch** (`pressed_count` 1 in the frame before): missed frames 1 and 2 are silent
  (`pressed_count` 0, no report); on missed frame 3 (`hold` == 2) the track is extrapolated (`smooth(slot, 9)`) and
  **reported as pressed** (event 3) at the extrapolated position, because the `0x20` marker is not set on that
  frame; on missed frame 4 it dies (`hold` 0, flags 0) and is still listed once with event 0 (released); the next
  frame `tracker` frees the slot. This is the "count 1, status 0" read of the captures, and the flash then sends the
  count-0 release report (§16).
- With two or more pressed touches a missed one keeps being reported every frame at its last (or, on missed frame 3,
  extrapolated) position until it dies.
- A track is reported from its second matched frame on (`age > young_limit` = 1): one frame of touch-down delay.
- `cfg[0x2d]` is therefore the lift debounce: a track dies on its `(cfg[0x2d] - 1)`-th consecutive missed frame
  (also read by the rule, §12.3). It has never been varied on the panel.

**Difference to the ROM original `rom_trk_post` (`0x9742`)** [C, read]: the ROM post-pass extrapolates on the
**first** missed frame (`h == 4`) and keeps the slot reported in that frame, and only sets `0x20` for `h < 4`; the
vendor flash moves the extrapolation to `h == 2`. For a single touch the flash version is therefore silent on
missed frames 1-2, reports the extrapolated point on frame 3, and reports the release on frame 4; a gap of one or two
frames is silent on the bus, a gap of four frames is a lift.

Interpretation of the false lift-offs [I]: the measured dropouts (review 2, issue #7 third review) are frames
without a candidate where the finger's signal is split over four nodes (§11: each node below `detect_thr`), the
silent frames are missed frames 1-2, the third missed frame is a pressed report at the extrapolated position, and
the "status 0" read is the death of the track on missed frame 4, followed by a new track at the re-landing point. The measured dropouts sit on the grid: 72-100 % at a four-node corner (review 2,
1.2.1), and 131 of 133 span an electrode cell boundary, all 79 X-dominant ones within ±8 units of X = 0 mod 60 (issue
#7 third review) [C measurement]. A hold of 4 frames at 13-15 ms per frame is 50-60 ms, the measured median dropout
(57-70 ms) [I] (G-TRK-2). Raising `cfg[0x2d]` would lengthen the bridge inside the controller; untested (G-CFG-3).

## 13. Smoothing `smooth` (`0x95a4`), arguments `(slot, k)` [C, emulation: `check_signal.py smooth`]

`slot` is a pointer to the slot record (`0x2000093e + 36 * s`, r0), `k` the strength (r1): 8 from `trk_update`, 9 from
the flash post-pass (`0x10d2-0x10d6`) [C].

```c
D = cfg16(0xac);                                       /* 160 */
dx = raw.x - pos.x; dy = raw.y - pos.y;
if (age == 1) v = (dx, dy); else v = ((3 * v.x + dx) >> 2, (3 * v.y + dy) >> 2);
pred = ((3 * (pos + v) + raw) >> 2) clamped to 0..cfg16(0xa0) / 0..cfg16(0xa2);
if (k == 8 || k == 9) { e = min(|pos.x - pred.x| + |pos.y - pred.y|, D);
                        w = (k == 9) ? 2 * e : max(e, D >> 4); }
else w = D >> k;
out = ((D - w) * (5 * pos + 3 * prev) + 8 * (w * pred + D / 2)) / (8 * D);   /* per axis */
prev = pos;
if (cfg[0x97])                                         /* 1: pull 1 unit toward raw when 3 or more away */
    out += (|out - raw| >= 3) ? sign(raw - out) : 0;
pos = out;
```

The weight follows the distance between the current output and the prediction: a fast move is reported at the
prediction (no lag), a slow one as `(5 * current + 3 * previous) / 8` mixed with a little prediction. With `k` = 9
(flash post-pass) the weight reaches 2 D and the formula extrapolates beyond the prediction [C]. The 0.59 / 0.39
ratios of the snaps are this filter's response to one bad candidate (config review 1.4) [I].

## 14. Flash dead band

Only on the third missed frame of a track (§12.5): after the extrapolation, a move smaller than
`cfg16(0xae) >> 2` (16) is undone [C]. The PR #24 description ("called once per frame for every tracked point")
is too broad; the dead band that holds matched tracks is the ROM band of §12.4 [C]. Both read `cfg[0xae]`, so the
measured effect of `cfg[0xae]` ([touch-controller.md](touch-controller.md#2026-11-29-movement-dead-band-cfg0xae)) belongs mostly to the ROM band.

## 15. Gestures, touch keys and proximity

- `key_handler` (`0x9116`) [C]: returns at once when `cfg[0x07]` = 0 (vendor). With `cfg[0x07]` ≠ 0 it runs a state machine
  (`key_helper_c` `0x90c8`, `key_helper_b` `0x905a`, `key_helper_a` `0x901c`) on the data of the alternate scan (§2.4) that writes `key_state` `0x20000a60` (bit 7 = active),
  `0x20000a61`, `key_count` `0x20000a66`; the report gate and the frame period use `0x20000a60` bit 7 (§16, §17). The
  firmware document names it the touch-key handler: `cfg[0x07]` alternate channels would be capacitive keys [I].
  The earlier name "gesture" is wrong; the gesture recogniser is `gesture` (`0x9378`).
- `gesture_post` (flash `0x096c`) [C]: when `gesture_state` `0x20000a71` ≠ 0 and the gesture mask `*(u32*)0x17fc` (`0x8000ffff`) ≠ 0, calls
  `0xdf48 → 9378` (track-shape recogniser, tables `0x1836`, `0x1848`, `0x1924`). Result `0xff`: wake (period
  `cfg[0x6a]`, `0x20000a31 = 2`, `quiet_frames = 0`, and only the id byte `+0` of each slot i < `cfg[0x0b]` set to
  `0x0f`; `touch_count` and `0x20000a71` unchanged); `0` / `0xfe`: nothing; `n` in 1-32: if bit `n-1` of the
  mask is set, `0x20000a71 = 0`; any other code (33 and up) leaves it set [C, emulation: route A step-4 behaviour
  review 2026-12-06, codes 0, 1, 16, 17, 31, 32, 33, 40, 64, `0x80`, `0xfe`, `0xff` with the mask `0x8000ffff`]. **This never happens in this firmware [C]:** `0x20000a71` is written only by
  `slots_init` (`0x8e2c`, 0 at `0x8e8e`), by flash `0x09e4` (0) and inside `9378`; `9378` is reached only through
  its veneer `0xdf48`, called only at `0x0986` inside `0x096c`, which returns while `0x20000a71` = 0
  (`0x0972-0x0976`); the byte lies outside the I²C window `0x20000010-0x20000060`, and no `0xD1xx` case writes it
  (firmware expert, dispatcher `0x8a28`; `cstre.py xref 0x20000a71`). Gesture mode is unreachable; the gesture tables
  and `cfg` fields of the recogniser have no effect (touch-firmware.md §9.2; `D104` sets flag bit 5, which nothing
  reads, G-I2C-7).
- `proximity` (flash `0x09fc`, frame step 17, on the difference map after `noise_stat_cm`) [C, emulation:
  `check_signal.py proximity`; `0x09fc-0x0aa6`]:

```c
void proximity(void)                                    /* 0x09fc */
{
    u8 *st = (u8*)0x2000005b;                           /* proximity_enable, I²C 0xD04B */
    if (*st == 0) return;                               /* inactive unless the host writes 0xD04B */
    lim = cfg[0x07] ? 26 : 34;  cnt = 0;                /* the first 34 nodes in row order: rows 0-3 and row 4 columns 0-1 */
    for (i = 0; i < lim; i++) if (((s16*)raw_diff)[i] >= 10) cnt++;
    pulse = 0;
    if (cnt >= 10 || (cnt >= 6 && (*st & 0x7f)) || cand_count > 1) {   /* near; 6 keeps it near (hysteresis) */
        if (*st == 0x80) pulse = 1;
        *st = 0x81; *(u8*)0x20000066 = 20;              /* prox_hold */
    } else if (*(u8*)0x20000066) {
        (*(u8*)0x20000066)--;
    } else {
        if (*st == 0x81) pulse = 1;
        *st = 0x80;
    }
    if (pulse) { GPIO 0x40001000 bit cfg[0x26] = 0; delay(40); bit = 1; }   /* INT low pulse, about 0.4 ms at 24.19 MHz (G-TIME-3), in any mode */
}
```

  So the host reads `0x81` (near) or `0x80` (far) at `0xD04B` and gets an INT pulse on every change between them;
  the first transition from the value the host wrote gives no pulse. `cand_count` here is that of the previous
  frame's detection, because `proximity` runs before `detect` [C, frame order §1]. Whether the vendor driver uses it is not
  known [U]; nothing on the panel writes `0xD04B` today (G-I2C-8).

## 16. Report `publish` (`0x0568`) and the host acknowledge

[C, read, and compared with PR #24 `touch-controller.md` "Code that runs only with a touch"]:

```c
void publish(void)                                     /* flash 0x0568 */
{
    if (mode != 0 && publish_hook() /* 0xdf38 → 887a */) return;
    if (pressed_count || (*(u8*)0x20000a66 >= cfg[0x28] && (*(u8*)0x20000a60 & 0x80))) {
        if (*(u8*)0x20000a71) goto no_point;            /* gesture mode: never set (§15) */
        *(u8*)0x20000064 = 0x55;                        /* a release must follow later */
        if (palm && mode == 0) {                        /* 0x20000002; in other modes the palm hold-off is ignored */
            if (palm == 59 || palm == 1) { empty report (D000 = 0xAB, count 0, D006 = 0xAB);
                INT pulse with delay(100) /* 0xd516, about 1 ms at 24.19 MHz (G-TIME-3) */; }
            return;
        }
        for (n = 0; n < 37500 && report[0] != 0xAB; n++) ;   /* literal 0x0888: wait for the host's acknowledge */
        *(u32*)0x20000aec = 0x20000010;                /* I²C read base = report buffer */
        report_build();                                 /* 0xdf40 → 894c */
        INT active;                                     /* mode 0: clear bit cfg[0x26]; every other mode: set it (0x05e8, 0x067a) */
        return;
    }
no_point:
    if (*(u8*)0x20000065 == 0x55 || (*(u8*)0x20000064 == 0x55 && idle_frames == 6)) {
        0x64 = 0x65 = 0; report[0] = 0; report[6] = 0xAB; report[5] = 0; INT active;   /* release, count 0; store order 0, 6, 5 [C, step-5 behaviour review 2026-12-07] */
    }
}
```

`report_build` (`0x894c`) + `point_encode` (`0x88ce`) [C, emulation: `check_signal.py report_build`, with `diag_tail`]: lists slots with
`state == 1` (none when `touch_count` = 0); point record of 5 bytes: `(u8)((id << 4) | (flags << 1))` with the whole flags
byte (`0x88fc-0x8904`; it only ever holds 3 or 0, so `0x06` pressed, `0x00` released), `x >> 4`, `y >> 4`, `(x & 0xf) << 4 | (y & 0xf)`, `amp`;
X and Y swapped when `cfg[0x27]` = 1; after the first point `count | (0x20000a60 & 0x80)` and `0xAB`; finally `diag_tail` (`0x8690`)
appends four bytes: the low bytes of `0x20000a2e`, `0x20000a2c`, `0x20000a5d` and **the detection threshold
`0x20000a1a`** [C, `0x8690-0x86a8`]. A host that reads those four bytes after the last point can log `detect_thr`
(§6) frame by frame without a firmware change. With `cfg[0x07]` = 0 the second clause of the gate never holds, so a report goes out exactly
when `touch_count` ≠ 0. The acknowledge wait is skipped when the host has already written `0xAB` to `0xD000`.

Trailer bytes in the vendor configuration [C]: bytes 1-3 are always 0 with `cfg[0x22]` = 0. `ref_minus_raw` clears
`diag_b` `0x20000a2e` and `diag_a` `0x20000a2c` every frame when `cfg[0x22]` < 2 (`0xd3e2-0xd3e6`: `blo 0xd48c`,
stores `0xd48c-0xd490`), and `diag_c` `0x20000a5d` is written only by `state_reset` (0, `0x8f06`) and
`detect_post_c` (`0xa23e`), which runs only with `cfg[0x22]` ≠ 0. Byte 4 is `detect_thr`. A host parser can rely
on this.

INT per mode [C]: `publish` clears bit `cfg[0x26]` in mode 0 and sets it in every other mode (`0x05e8`, `0x067a`).
Mode 2 has the opposite idle level (the frame loop clears the bit at `0x0388`), so there "set" signals the report;
in modes 7, A, B, C the line is only ever set, so a built report is not signalled; modes 1, 3, 4, 5 and 6 return
earlier through `publish_hook` (`0x887a`). Details in [touch-firmware.md](touch-firmware.md) §8.5.

Lift timing [C for the code, emulation of the `0x12e0` sequence; I for the match with the captures]: after the
finger leaves, a single touch is silent for two frames, reported once more as pressed at the extrapolated position
(missed frame 3), reported once with event 0 (missed frame 4, the death frame), and the count-0 release report
follows when `quiet_frames` reaches 6, i.e. two frames after the death frame (`quiet_frames` counts 1-4 over the
four missed frames). That is the "release about 18 ms after the status-0 read" of F and H (two 9 ms frames) and
46 ms with the vendor configuration (two frames of about 23 ms) in review 2 and the host review.
The 2.7 % of touched frames with 23-24 ms INT-high when `touchprobe` polled `0xD040` (issue #7 second review) fit a
timed-out wait of about 0.63 µs per pass [I]; at the 24.19 MHz of the 2026-12-01 session that is about 15 cycles per
pass for a loop of 10 instruction cycles (§7.3; G-TIME-3, not settled).

After every reset the 2026-12-01 session saw one INT low pulse of 10.2-11.4 ms, 0.2-0.3 s after the reset (in
`30-idle-a`: `F` 0.215 s after the capture start, `R` 11.4 ms later; the frame counter `0xD040` reads 1 until after
`F` and 10 about 85 ms later) [C measurement]. The code explains it [I, strong]: the first frame starts with `S[0]`
bit 0 set, so step 4 sets the recalibration mark `0x20000065` = `0x55`; that frame runs the calibration (§9), and its
`publish` finds no finger and sends the count-0 release report, pulling INT low; the next frame raises it at step 16
(§1). So the start-up calibration takes about 0.27 s from the application start (about 0.3 s after reset release), and the frames after it run at the `cfg[0x6b]` period (about
9.4 ms per frame in the counter).

## 17. Frame period `frame_period` (`0xd49e`) (summary; timer mechanism in [touch-firmware.md](touch-firmware.md) §5 and §7) [C, emulation: `check_signal.py frame_period`]

If a touch was found this frame (`S[0]` bit 2) or `0x20000a60` bit 7: `quiet_frames = 0`, `0x20000a31 = 0`, and if
the period is `cfg[0x6a]` (12, idle) it becomes `cfg[0x6b]` (9) with the tick flag set (the next frame starts at
once). Otherwise `quiet_frames++` (u8); when it reaches `cfg[0x8c]` (200) while the period is `cfg[0x6b]`, or when
`0x20000a31` = 1, the period returns to `cfg[0x6a]`, and `quiet_frames` and `0x20000a31` are set back to 0
(`0xd502-0xd508`), so the count starts again in idle; a `0x20000a31` of `0x81` (set by `ref_minus_raw`, §6) becomes 1
(`0xd50c-0xd512`). `quiet_frames` is also reset by any difference node above 60
(`noise_stat_cm` `0x068a`) and set to `cfg[0x8c] - 1` when `centroid` (`0xa344`) rejects a large object.

So after the last touch the controller keeps the 9-unit period for 200 frames: the measured free run of
110 frames/s for about 1.8 s after every lift (review 3, 1.3; 200 × 9.09 ms = 1.82 s) is this period, not the
bare scan [I, strong] (G-TIME-1). Touched frames whose work exceeds 9 units run back to back. Two frames do not
wait at all at their end: the first touched frame after idle (`d49e` sets the tick byte to 1, `0xd4de-0xd4e2`) and
the calibration frame itself (`state_reset` `0x8e92` runs inside `recal`, step 5, after `frame_start` cleared the
tick in step 1, and sets it to 1 at `0x8f0e`).

## 18. Code modifications P and S (as algorithm changes)

Byte-level details, checksums and measurements are in [touch-firmware-config.md](touch-firmware-config.md), "Code
modifications".

- **P** [C]: in `cb_row` (`0x0e94`) the two conditional branches that skip the neighbour marks become unconditional
  (`0x0f70` `beq` → `b`, `0x0f8a` `bcs` → `b`). Effect on the algorithm: only rows whose own node crosses a marking
  threshold are re-converted; the rows next to a finger are converted once per two frames unless forced
  (`d ≥ 37`). Measured: +30-33 % delivered reports, Y-only jitter +0.2 units RMS, frame lengths alternating
  16 q / 18 q at rest (review 3). The parity alternation of §4 and §6 explains the last two [I].
- **S** = P + a hook at `0x126a` in the rule (§12.3): if `candidates.x < 32 && candidates.y < 32` and the slot's
  `x + y ≥ cfg[0x1c]` (150) without sign overflow, the candidate's x and y are replaced by the slot's before the
  distance is computed, so the update sees a zero step [C]. It targets the zero-sum centroid of §11; it cannot
  catch last-column or last-row candidates (x or y up to about 53) [I].

## 19. Corrections to earlier documents

| Statement | Where | Correct reading | Evidence |
|---|---|---|---|
| "the first five frames scan all lines" | old touch-firmware.md §5 | the first **four** frames after a calibration (`frames_since_reset` 1-4) | `c11a: cmp r2,#5; bhs` with the counter set to 1 by `8e92` (`0x8f20`) |
| `0xdf68 → 9116` "gesture" | old touch-firmware.md §2, §4 (already corrected there) | touch-key handler, disabled by `cfg[0x07]` = 0 | `0x911c-0x9120` |
| filter `cfg[0x98]` trails the input by two to three frames | review 2 2.1, review 3 1.2.1 | in-frame filter over the 3 (or 6) conversions of a marked row; unmarked rows unfiltered | flash `0x0eb2-0x0ec0`, flash `0x0fd2`, flash `0x1018`, flash `0x106c` |
| `0x025c` inputs unknown | PR #24 touch-controller.md | `line_cal` (`0x20000884`) and `comp_map` (`0x200007d0`) | `0x025e`, `0x026c-0x0276` |
| `0x04f2` reads an unknown byte map | PR #24 | the raw history `map_hist1` | `0x04fe`, written by `0x0e94` |
| flash `0x1086` applies `0x95a4(slot, 9)` and the dead band to every tracked point every frame | PR #24 touch-controller.md "Movement dead band" | only on a track's third missed frame; matched tracks use the ROM band in `98ac` | `0x10c2`, `0x9960-0x99ca` |
| the 0.59 snaps come from a candidate near (0,0) of unknown origin | config review 1.4, snap-fix | a zero-weight centroid when `cfg[0x01]` > peak (§11) | `0xa854`, `0xa97a`, `0xab4a`, `0x1588-0x1598` |
| no table byte sets a lift hold | review 2 2.4 | `cfg[0x2d]` sets the hold (§12.5) | `0x99f0-0x99f4`, `0x112a-0x1138` |
| `cfg[0x2e-0x31]` are probably the touch/release thresholds | config review §2 | `0x2e`, `0x31` are read only by the disabled `ca68`, `0x30` only by the unused `cdf4`; `0x2f` is the column-mask threshold of `d0ba` (no effect on detection) | `0xc3ee`, `0xca20`, `0xceaa`, `0xd188` |
| the 110/s after a lift is probably the bare scan | review 3 1.3 | the touched period `cfg[0x6b]` held for `cfg[0x8c]` frames | `d4e6-d50a` |
| `0x068a` runs two or three times per frame (hook inside detection) | touch-firmware.md, round 1 (corrected) | once per frame: `ae7c` calls the hook only in its second mode, which needs `0x20000a5d` ≥ 10, written only by the off path `a23e` (§7.4) | `0xaec8-0xaed0`, `0xb062-0xb06e`, `0xa2a2-0xa2f2` |
| neighbour rows "trail" in P and lose margin at corners because of the filter | review 3 1.2.1 | in P a neighbour row with `d < 37` is absent in every other frame (§4, §6) | `c13c-c158`, `d0e8-d13a`, `d2c0` |
| the centroid's region walk and accumulation "decoded only in outline [I]"; `cand_peaks` = {row, col} | this document, round 3 | fully transcribed (§11); `cand_peaks` byte 0 is the column, byte 1 the row | `0xa3c6-0xabee`, `0xabda`, `0xabe6`; emulation check §11 |
| the ROM default edge callback "is the same with the offset passed in" | this document, round 3 | it adds the passed byte unsigned: the vendor -10 becomes +246 and far-edge positions clamp to the cell edge | `0xab24`, `0xa332`; emulation check §11 |
| `rom_trk_rule` `0x9a30` "equivalent" to the flash rule, "not checked [U]" | this document, round 3 | differs in three places (§12.3) | `0x9a30-0x9ace` |
| the tracker scratch is "rows 0-3" of the difference map | this document, round 3 | the first 84 bytes, rows 0-5 | `0x9dc6-0x9dec` |
| the residual 0-3 q of bare frames is unexplained, perhaps a noise-listen conversion or pipelining | config review 1.2 | the frame-to-frame change of the pass-0 count (parity, forced rows) seen through timer-paced or back-to-back frame starts (§2.5) | `R → R` combs and pair statistics of the PR #24 captures, §2.5 |
| a single touch is not reported from its first missed frame until it dies (`0x20` held across frames) | this document, rounds 1-5 | `0x20` is cleared in every pass; missed frames 1-2 silent, 3 pressed at the extrapolated position, 4 event 0 (§12.5) | `0x11b2`, `0x10c2-0x1114`; `check_signal.py trk_smooth_post`, the reviewer's `0x12e0` run |
| the drift is gated on `frames_since_reset < 5` | this document, rounds 1-5 | gated on `quiet_frames < 5`: the reference is frozen during a touch (§8) | `0xcf00-0xcf04`; `check_signal.py baseline_drift` |
| `drop_weak_cands` removes every candidate below `m` | this document, rounds 1-5 | the entry moved into the freed place is not tested (§10) | `0xa22c-0xa232`; `check_signal.py drop_weak_cands` |

## 20. Open questions (each with the experiment that settles it)

Gap IDs refer to [touch-firmware-gaps.md](touch-firmware-gaps.md), which alone keeps the status of each gap. The
evidence this document contributes, with the confidence given in each section: G-SIG-1 (§6, §8, §9), G-SIG-2 (§6,
§12.5), G-SIG-3 (§2.5, §3, §5), G-SIG-4 (§0, §4, §7), G-AFE-6 (§9), G-TRK-1 (§11), G-TRK-2 (§12.5), G-TRK-3 (§12.2, §12.3),
G-SIG-5 (§2.5), G-TRK-4 (§15, §16), G-TRK-7 (§11, transcription and emulation check), G-ROMAPI-7 (§2.1 `convert` and pin-mode
callers, §15 `proximity`), G-ROMAPI-8 (the blocks still tagged `[C, read]`: §2.2, §2.3, §9, `detect` in §10,
`rom_trk_rule` in §12.3, `publish` in §16). The list below holds what this document cannot settle statically.


1. (G-AFE-1, G-AFE-5) What the `b6e6` conversion is for, and the meaning of registers `0x40001080`-`0x4000108c`, `0x4000106c`, `0x4000106e`,
   `0x4000103c`, `0x40001094` [U]. Static: none left. Panel, read-only: none (the RAM is not readable over I²C). Needs a flash (an
   instrumented image that copies registers into the 81-byte report window).
2. (G-TIME-5) What sets the conversion time `q` [U] (the value at `cfg[0xb4]` = 320 is in G-TIME-6). With the frame
   counter after a tap (the 110/s free run is the period, not the scan, §17), the existing
   `sweep-01668/01669/0166b/0166c` images measured with a finger (needs a flash each, low risk, way back S).
3. (G-TRK-2, G-SIG-7) Where the remaining dropouts come from: confirm that a dropout frame has no candidate (signal below `detect_thr`) and
   not a rejected match. First step without a flash: log the four trailer bytes of every report (§16); bytes 1-3 are
   0 in this configuration and byte 4 is `detect_thr`; see whether it rises (negative nodes, noise level) before dropouts. Needs raw or difference data: the `0xD119/0xD11A/0xD120` streaming modes (touch-firmware.md §9.3) read
   on the panel without a flash, driver unbound (low risk, reset afterwards).
4. (G-TRK-2, G-CFG-3) Effect of `cfg[0x2d]` (hold) 5 → 7 on S: expected fewer host-visible lifts at the cost of a 2-frame later real lift;
   one flash, config only, low risk, six interleaved runs per arm (measurement protocol of touch-controller.md).
5. (G-SIG-8, G-CFG-3) Effect of `cfg[0x99]` (passes) 6 → 4 on S: quiet frames would keep 2 conversions per marked row (N = max(4/2, 2)),
   noisy frames 4 instead of 6: expected about +2-6 % rate in noisy frames, unchanged in quiet ones, slightly
   more noise in noisy frames. Config only, low risk.
6. (G-TRK-6) Decoupling the marking threshold from the centroid threshold: both read `cfg[0x01]`, and the centroid read
   (`0xa854`) is in ROM. A higher marking threshold without zero-weight centroids needs a flash change: either a
   private marking threshold in the callback `0x0e94` (it is flash code, so `2 * cfg[0x01]` at `0x0ec2` can be
   replaced by another byte) or a candidate filter in the flash tracker that drops candidates whose position equals
   the zero-sum value. Static design work first, then a reviewed flash.

# CST226SE touch firmware: reference tables

Lookup tables for the Hynitron CST226SE firmware: memory map, RAM variables, MMIO registers, the function catalogue
of the flash application and the ROM library, the veneer table and the I²C register map. Architecture and control
flow are explained in [touch-firmware.md](touch-firmware.md); the signal path in
[touch-firmware-algorithms.md](touch-firmware-algorithms.md); configuration bytes in
[touch-firmware-config.md](touch-firmware-config.md); open questions (`G-...`) in
[touch-firmware-gaps.md](touch-firmware-gaps.md). Revision of 2026-12-01, static analysis of the vendor image
(`0x03000001`, checksum `0x99630e41`) and the ROM dump `0x8000-0xDFFF`, plus the read-only panel session of 2026-12-01 (PR #45).

**How these tables were made.** Recursive-descent disassembly from the vector table, the 27 veneers, the five
callbacks and six unreferenced entry points (`0x0b1e`, `0x0c32`, `0x1440`, `0xbd70`, `0xc0e0`, `0x9f7e`), including
the targets of the byte switch `0xd53c`. `cstre.py listing` (run 2026-12-01, round 4; the numbers change when
`symbols.tsv` seeds other entry points or marks data; this is the run after `0x8a46-0x8a68` became a data range):
159 functions, 13083 instructions, 2062 resolved memory accesses, 145 distinct RAM addresses; its `coverage.txt`
counts 5514 flash and 22031 ROM bytes as reached, a metric that includes the literal pools and switch tables of
reached functions, and lists the only non-zero bytes not reached: `0x0090-0x0095` (the scatter-table offset words),
`0x0d14-0x0d18`, `0x14d2-0x14d3` (a dead `b 0x1590` in the divide), `0x15f2-0x15f4`, `0x1600-0x1601`, `0x196c`
(`0xB4`, scatter table), ROM `0x8d14-0x8d19` (`rom_pool_pad_8d14`) and `0xd556-0xd55d` (`walk_dir_table`, data read
through a literal) **[C]**. Earlier revisions
quoted 5290 / 21518 bytes from a different, private script; those figures are withdrawn. Memory accesses come from a
constant-propagation pass over each function (literal-pool bases plus immediate offsets, merged at branch targets);
it finds every access whose address is a constant expression and misses accesses through computed pointers, so a
"none found" cell is evidence, not proof **[C]** for every listed access, **[I]** for absences. Stack figures are
`push` + `sub sp` per function and the deepest static call path, without callbacks. Tags: **[C]** confirmed from
instructions, **[I]** inferred, **[U]** unknown. Regenerate and check with [tools/touchfw/re/](../tools/touchfw/re/README.md).

## Memory map

| Range | Size | Region | Content | Confidence |
|---|---|---|---|---|
| `0x0000-0x0053` | 84 | flash | vector table (SP, reset, NMI, HardFault, reserved, IRQ0-4) | **[C]** |
| `0x0054-0x00f7` | 164 | flash | Keil start-up and library stubs, unreachable | **[C]** |
| `0x00f8-0x017f` | 136 | flash | IRQ handlers and their literal pool | **[C]** |
| `0x0180-0x15ff` | 5248 | flash | application code, literal pools, unreachable Keil tail `0x1440-0x15f3` (only `0x1454` is used) | **[C]** |
| `0x1604-0x194f` | 844 | flash | configuration (`cfg` at `0x1604`, pointer tables, sub-tables) | **[C]** |
| `0x1950-0x196f` | 32 | flash | Keil scatter-load region table, unused | **[C]** |
| `0x1970-0x1dd3` | 1124 | flash | zero, unreferenced (patch space) | **[C]** |
| `0x1dd4-0x1dff` | 44 | flash | markers and trailer | **[C]** |
| `0x1e00-0x7fff` | | ? | unreferenced; `0x1e00-0x1e30` reachable through the `0xD1F0` window (81-byte read; index `0x50` passes the cap); read on 2026-12-01 **[C, measured 2026-12-01, PR #45]**: `0x200009fc`, `0x00000055`, then Thumb code of a checksum loop, the boot loader **[I]** (touch-firmware.md 2, 10) | G-MEM-3 **[U]** |
| `0x8000-0xd555` | 21846 | ROM | runtime library code, literal pools, switch helper `0xd53c` | **[C]** |
| `0xd556-0xd55d` | 8 | ROM | constant table `01 01 00 ff 00 01 01 01`, read by `0xa344` (literal `0xd556`) | **[C]** |
| `0xd55e-0xdf17` | 2490 | ROM | zero | **[C]** |
| `0xdf18-0xdfef` | 216 | ROM | 27 veneers (`push {r4,lr}; bl target; pop {r4,pc}`) | **[C]** |
| `0xdff0-0xdfff` | 16 | ROM | zero | **[C]** |
| `0xe000-` | | ? | not dumped, unreferenced | G-MEM-3 **[U]** |
| `0x20000000-0x2000000f` | 16 | RAM | application `.data` (set by hand in `init`) | **[C]** |
| `0x20000010-0x20000060` | 81 | RAM | I²C window `0xD000-0xD050` (report buffer and status bytes) | **[C]** |
| `0x20000061-0x2000006f` | 15 | RAM | application variables `0x20000064-0x2000006c` | **[C]** |
| `0x20000070-0x2000036b` | 764 | RAM | stack (initial SP `0x2000036c`) | **[C]** references, **[I]** extent |
| `0x20000370-0x20000aef` | 1920 | RAM | ROM data (every ROM RAM literal lies here); the application shares parts of it | **[C]** |
| `0x20000af0-` | | RAM? | unreferenced | G-MEM-1 **[U]** |
| `0x40000000-0x4000002b` | | MMIO | system / clock / power block | **[C]** accesses, **[U]** meaning |
| `0x40000200-0x4000020b` | | MMIO | tick timer and watchdog | **[C]** |
| `0x40001000-0x40001009` | | MMIO | GPIO port | **[C]** |
| `0x40001010-0x40001094` | | MMIO | analog front end: pin modes, channel registers, control | **[C]** accesses, **[U]** meaning |
| `0x40002000-0x40002049` | | MMIO | I²C slave | **[C]** |
| `0xe000e100-0xe000ed10` | | core | NVIC ISER/ICER/IPR, SCB AIRCR/SCR/SHPR | **[C]** |

## RAM map

Writers and readers are the functions whose accesses the constant-propagation pass resolved (see the top of this
document). Arrays are mostly reached through computed pointers, which the pass misses; for them the writers and
readers come from the instruction-level reading in [touch-firmware-algorithms.md](touch-firmware-algorithms.md)
(section given in the row). A route-A application owns `0x20000000-0x2000036f` and must leave
`0x20000370-0x20000aef` to the ROM (every ROM RAM literal lies in that block), apart from the shared variables it is
meant to set (the sub-table pointers `0x20000a8c-0x20000a9c`, the callbacks `0x20000ab4-0x20000ac4`, `0x20000ae8`,
`0x20000aec`; touch-firmware.md 12.1) and the state its own flash functions update like the vendor's (writers
column) **[C]**. Types: `u8`/`s16`/`u64` as stored;
`[13][8]` is row (TX) major.

| Address | Size | Name | Meaning | Writers | Readers | Confidence |
|---|---|---|---|---|---|---|
| `0x20000000` | 1 | `rowcb_last_line` | last line index seen by the row callback 0x0e94; 0xff once a line repeats (enables its temporal filter); zeroed by the frame loop at 0x0346 before the main scan | `0x02d8`, `0x0e94` | `0x0e94` | **[C]** |
| `0x20000001` | 1 | `row_spread` | row-spread statistic from 0x025c; selects the noisy branch of 0x068a (> 25) | `0x01ce`, `0x025c` | `0x025c`, `0x068a` | **[C]** |
| `0x20000002` | 1 | `palm_holdoff` | palm/large-object hold-off counter: set to 60 by 0x068a, decremented once per frame by 0x068a (which runs once per frame, touch-firmware.md section 5), so the hold-off lasts about 60 frames; 0x0568 sends no report while non-zero | `0x01ce`, `0x068a` | `0x04f2`, `0x0568`, `0x068a` | **[C]** |
| `0x20000003` | 1 | `noise_flag3` | read by 0x068a; only ever written 0 (init) | `0x01ce` | `0x068a` | **[C]** |
| `0x20000004` | 1 | `unused4` | written 0 by init, never read | `0x01ce` | none found | **[C]** |
| `0x20000005` | 1 | `raised_frames` | consecutive frames with a raised 0x2000044c map (0x04f2), drift trigger in 0x068a | `0x01ce`, `0x04f2`, `0x068a` | `0x04f2`, `0x068a` | **[C]** |
| `0x20000006` | 2 | `no_cand_frames` | u16 frames without a candidate (cap 1000), counted by the tracker 0x12e0, read by the continuation rule `trk_rule` 0x1222 (algorithms 12.2, 12.3); init 0 | `0x01ce`, `0x12e0` | `0x1222`, `0x12e0` | **[C]** |
| `0x20000008` | 2 | `neg_peak` | peak negative-sum statistic, 1000 at init, 6000 as event mark; copied to 0x200008a6 only | `0x01ce`, `0x068a` | `0x068a` | **[C]** |
| `0x2000000c` | 4 | `frame_counter` | frame counter, +1 per frame at 0x02f2; served big endian at 0xD040 | `0x01ce`, `0x02d8` | `0x02d8`, `0x04f2`, `0x068a`, `0x0d58` | **[C]** |
| `0x20000010` | 81 | `report_buf` | I2C window 0xD000-0xD050 (81 bytes); touch report, 0xD040 counter block, 0xD045-0xD04C status bytes | see meaning | see meaning | **[C]** |
| `0x20000064` | 1 | `report_sent` | 0x55 after a report with points; makes the next empty frame send a release report | `0x0568`, `0x09e8` | `0x0568` | **[C]** |
| `0x20000065` | 1 | `recal_mark` | 0x55 when the recalibration flag was set at frame start; next empty frame sends a release report | `0x02d8`, `0x0568`, `0x09e8` | `0x0568` | **[C]** |
| `0x20000066` | 1 | `prox_hold` | proximity hysteresis counter (0x09fc, 20 frames) | `0x09e8`, `0x09fc` | `0x09fc` | **[C]** |
| `0x20000068` | 4 | `frame_counter2` | second frame counter, +1 per frame end in 0x0470; copied little endian to 0xD047-0xD04A | `0x0470`, `0x09e8` | `0x0470` | **[C]** |
| `0x2000006c` | 1 | `halt_flag` | set by 0xD10E; the frame loop then forces tick=24 and 0x0470 would halt in wfi; measured, the watchdog resets the chip 1.3-2.5 ms after the command, before that (G-TIME-4) | `0x09e8`, `0x0d58` | `0x02d8`, `0x0470` | **[C]** |
| `0x20000070` | 764 | `stack` | main stack, initial SP 0x2000036c (vector 0); nothing else references this range | see meaning | see meaning | **[C]** SP, **[I]** size |
| `0x20000370` | 8 | `listen_mean` | u8[8] per column (max + min) / 2 of the noise listen (algorithms 5) | `0xb9d0` | `0xb9d0` | **[C]** |
| `0x2000037a` | 8 | `listen_noise` | u8[8] smoothed listen peak-to-peak per column; streamed in the mode-1/4/5 dumps (algorithms 5) | `0xb9d0` | `0xb9d0`, `0x86aa` | **[C]** |
| `0x20000384` | 16 | `listen_acc` | s16[8] IIR accumulator of `listen_noise` (algorithms 5) | `0xb9d0` | `0xb9d0` | **[C]** |
| `0x20000398` | 104 | `ref_map` | u8[13][8] reference (baseline): `0xd0ba` forms the difference `ref - raw` from it (`0xd232-0xd23c`); captured from the raw samples by the row callback `0x0e94` on frame 1 after `0x8e92` (`0x0ee8`) and by `0xd0ba` while `0x20000a1b` <= 5 (`0xd1c4-0xd1f2`); drifted by `0xcee8` (algorithms 4, 6, 8). In mode 6 `0x82be(1)` writes an s16 map of 208 bytes here, overlapping `0x2000044c` | `0x0e94`, `0xd0ba`, `0xcee8`, `0x82be` | `0x0e94`, `0xd0ba`, `0xcee8`, `0x8452` | **[C]** |
| `0x2000044c` | 104 | `map_hist1` | u8[13][8] last raw sample of each node, history of the in-frame filter of the row callback (algorithms 4); scanned by `0x04f2`; copied into `ref2` every 30th quiet frame by `0x9fb0`; streamed in mode 1 | `0x0e94` | `0x0e94`, `0x04f2`, `0x9fb0`, `0xae7c`, `0x86aa` | **[C]** |
| `0x20000500` | 104 | `ref2` | u8[13][8] second reference, used only with `cfg[0x22]` != 0 (vendor 0); captured by `0xd0ba` while `0x20000a1b` <= 5 (`0xd1d4`), refreshed from `map_hist1` by `0x9fb0` (algorithms 6, 10) | `0xd0ba`, `0x9fb0` | `0x9fb0`, `0xae7c` | **[C]** |
| `0x200005b4` | 104 | `map_hist2` | u8[13][8] filter history of the row callback (previous sample or previous average, algorithms 4) | `0x0e94` | `0x0e94` | **[C]** |
| `0x20000668` | 208 | `raw_diff` | s16[13][8]: raw results (u16 <= 255) written by IRQ3 `0xcfe4` at `line * 16`, filtered in place by the row callback, turned into the difference `ref - raw` by `0xd0ba`, which also zeroes the rows not converted this frame (`0xd392-0xd3aa`); corrected by `0x068a`; its first 84 bytes `0x20000668-0x200006bb` (rows 0-4 and the start of row 5) are the scratch of the flash tracker after detection (literal `0x143c`: slot-to-candidate bytes at `0x20000668`, candidate-to-slot bytes at `0x2000066e`, the u16 cost matrix of up to `cfg[0x0b]`² entries from `0x20000674`, cleared by `trk_cost` at `0x9dc6-0x9dec`). Rows 2-4 hold the listen statistics (next rows) until the scan overwrites them | `0xcfe4`, `0x0e94`, `0xd0ba`, `0x068a`, `0x82be` | `0x0e94`, `0xd0ba`, `0x068a`, `0xcee8`, `0xae7c`, `0x12e0`, `0x9e9c`, `0x86aa` | **[C]** |
| `0x20000688` | 16 | `listen_min` | s16[8] listen minimum per column, in the `raw_diff` slot of row 2 (algorithms 3) | `0xcb88` | `0xb9d0` | **[C]** |
| `0x20000698` | 16 | `listen_max` | s16[8] listen maximum per column, in the slot of row 3 (algorithms 3) | `0xcb88` | `0xb9d0` | **[C]** |
| `0x200006a8` | 16 | `listen_sample` | s16[8] last listen sample, in the slot of row 4 (algorithms 3) | `0xcb88` | `0xcb88` | **[C]** |
| `0x200007d0` | 104 | `comp_map` | u8[13][8]: bits 0-5 per-node compensation code, programmed as `(code << 2) \| 0xf00` into the RX channel registers by `0xb660(2, line)`; found by the calibration `0xb0a0` (algorithms 9). Bits 6-7: per-frame "used by a blob" flags, set by `0xa344` (`0xa9c4`, `0xa9d0`), tested by `0xae7c` (`0xaf56-0xaf5a`), cleared by `0x9fb0` (`0xa12c-0xa132`); `0x83f6` clears the map in mode 6; streamed in the mode-4 dump | `0xb0a0`, `0xa344`, `0x9fb0`, `0x83f6` | `0xb660`, `0x025c`, `0xae7c`, `0x9fb0`, `0x86aa` | **[C]** |
| `0x20000884` | 13 | `line_cal` | u8[13] per-row value written to `0x4000108c` at each row start; calibrated by `cal_line_gain` `0xb2bc` (row min >= `cfg[0x2a]`, row max <= `cfg16(0xa4)` - `cfg[0x2b]`) and raised by `cal_nodes` `0xb1ac` (algorithms 9) | `0xb2bc`, `0xb1ac` | `0xc0fc`, `0xcfe4`, `0xcb88` (element 0), `0x025c`, `0x86aa` | **[C]** |
| `0x20000890` | 24 | `noise_stats` | u16[12] statistics block written by 0x068a: +0x0e `neg` and +0x10 `pos` on every call, +6, +8, +0x0a, +0x0c, +0x12/+0x14 (frame counter low/high half) and +0x16 only on a pass without a recalibration request; +0..+5 not written by 0x068a (algorithms 7.3); read by 0xad54 (+6, +8) | see meaning | see meaning | **[C]** |
| `0x2000090e` | 12 | `cand_peaks` | {u8 col, u8 row}[6]: peak node of each candidate of this frame; `centroid` stores the column at `0xabda` (byte 0) and the row at `0xabe6` (byte 1), `trk_update` copies them to slot `+4` / `+5` (`0x98f4-0x98fa`) (algorithms 11, 12.4); compacted with the candidates by `0xa14c` | `0xa344`, `0xa14c` | `0xa14c`, `0x98ac` | **[C]** |
| `0x2000091a` | 36 | `candidates` | {u16 x, u16 y, u16 amp}[6]: touch candidates of this frame, compacted by `drop_weak_cands` `0xa14c` (algorithms 10-12) | `0xa344`, `0xa14c` | `0xa14c`, `0x12e0`, `0x1222`, `0x9cb4`, `0x98ac` | **[C]** |
| `0x20000930` | 216 | `touch_slots` | the `cfg[0xb]` (6) slot records of 0x24 bytes as the report code addresses them: base `0x20000930` = `slot_records` - 14, so `+0x0e` id, `+0x0f` flags (event code), `+0x10` report state, `+0x1c` X, `+0x1e` Y, `+0x20` amplitude; layout in [algorithms 12.1](touch-firmware-algorithms.md#121-slot-record-0x2000093e--36--i-i--cfg0x0b--6-c) | `0x8e2c` | `0x88ce`, `0x894c` | **[C]** |
| `0x2000093e` | 216 | `slot_records` | the same records from the tracker's base (`0x2000093e + 0x24 * i`, flash `0x1094`, ROM `0x98ae`); fields in algorithms 12.1 | `0x8e2c`, `0x98ac`, `0x95a4`, flash `0x1086`, `0x12e0`, `0x9742` | `0x12e0`, `0x1222`, `0x9cb4`, `0x98ac`, `0x95a4`, flash `0x1086`, `0x9378` | **[C]** |
| `0x200009f0` | 32 | `scan_masks_base` | base used by 0xc0fc/0x0d58 for 0x20000a28..0x20000a44 | see meaning | see meaning | **[C]** |
| `0x20000a16` | 2 | `drift_acc_pos` | s16 accumulator of the largest positive difference, drives the reference drift (algorithms 8); zeroed by `0xd0ba` while `0x20000a1b` <= 5 | `0xd0ba`, `0xcee8` | `0xcee8` | **[C]** |
| `0x20000a18` | 2 | `drift_acc_neg` | s16 accumulator of the most negative difference (algorithms 8); zeroed like `0x20000a16` | `0xd0ba`, `0xcee8` | `0xcee8` | **[C]** |
| `0x20000a1a` | 1 | `detect_thr` | adaptive detection threshold, seeded `cfg[0]` by 0x8e92; base `cfg[0] + cfg[1] * (min(level, 3) - 1)` from `noise_classify` 0xb9d0 (`0xbd5c-0xbd68`), capped and raised by 0xd0ba (algorithms 5, 6); reported as the 4th diagnostic byte | `0x8e92`, `0xb9d0`, `0xd0ba` | `0x068a`, `0x0b1e`, `0x8690`, `0xa14c`, `0xae7c`, `0xd0ba` | **[C]** |
| `0x20000a1b` | 1 | `frames_since_reset` | frame count since 0x8e92 (set 1), capped 200 by 0xc2c8; < 5 forces a full scan | `0x8e92`, `0xc2c8`, `0xcdf4` | `0x0e94`, `0xb8ec`, `0xb9d0`, `0xbd70`, `0xc0fc`, `0xc2c8`, `0xc438`, `0xca68`, `0xcb88`, `0xd0ba` | **[C]** |
| `0x20000a1c` | 1 | `cur_line` | row being converted (IRQ3 chaining) | `0xc0fc`, `0xcfe4` | `0xcfe4` | **[C]** |
| `0x20000a1d` | 1 | `quiet_frames` | frames without a detected touch, counted by 0xd49e, which switches to the idle period when it reaches cfg[0x8c]; reset to 0 by 0xd49e on a touch, by 0x068a when a difference node exceeds 60 (`0x0822-0x082a`) and by 0x096c; set to cfg[0x8c] - 1 by 0xae7c on a large-object rejection (`0xafea-0xaff2`) | `0x068a`, `0x096c`, `0x8e92`, `0xae7c`, `0xc318`, `0xd49e` | `0x0568`, `0x9fb0`, `0xc318`, `0xcee8`, `0xd49e` | **[C]** |
| `0x20000a1e` | 1 | `tick_period` | tick period in timer units, used by 0x8e12 for the next frame; cfg[0x6b] touched, cfg[0x6a] idle | `0x096c`, `0x8e92`, `0xc318`, `0xca68`, `0xd49e` | `0x02d8`, `0x8452`, `0x8e12`, `0xc318`, `0xd49e` | **[C]** |
| `0x20000a1f` | 1 | `cand_count` | number of candidates of this frame: 0xb022 clears (0xb02c), 0xa344 increments (0xabec) or zeroes on a large object (0xaaa0), 0xa14c compacts (0xa230), 0x8e92 resets; input of the trackers | `0x8e92`, `0xa14c`, `0xa344`, `0xb022` | `0x09fc`, `0x12e0`, `0x9ad0`, `0x9cb4`, `0x9e9c`, `0x9fb0`, `0xa14c`, `0xa23e`, `0xa344`, `0xae7c` | **[C]** |
| `0x20000a21` | 1 | `key_select` | 1 while key channels are scanned (switches pin/result tables to the key tables) | `0x80c6`, `0x82be`, `0x8e92`, `0xb3d0`, `0xc2c8` | `0xb0a0`, `0xb1ac`, `0xb236`, `0xb2bc`, `0xb524`, `0xb660`, `0xb75a`, `0xb81a` | **[C]** |
| `0x20000a23` | 1 | `touch_count` | touches to report, maintained by the trackers (flash function 0x12e0 via its post-pass at flash 0x1086, ROM 0x9742); gates the report path in 0x0568 and the list in 0x894c | flash `0x1086`, `0x8e92`, `0x9742` | `0x0568`, `0x0c32`, flash `0x1086`, `0x12e0`, `0x894c`, `0x9378`, `0x9742` | **[C]** |
| `0x20000a24` | 1 | `listen_gain` | high byte of `0x4000106e` during the noise listen, searched on the first frame after `0x8e92` (`0xcc2a-0xccde`, algorithms 3) | `0xcb88` | `0xcb88` | **[C]** |
| `0x20000a25` | 1 | `i2c_byte_count` | byte count in the current I2C transaction (0 at address match) | `0x0d58`, `0x8c44` | `0x0d58`, `0x8c44` | **[C]** |
| `0x20000a28` | 4 | `i2c_index` | I2C window index; 0xffff = invalid (reads 0xA5, writes dropped) | `0x0d58`, `0x8c44` | `0x0d58`, `0x8c44` | **[C]** |
| `0x20000a2c` | 2 | `diag_a` | negative-blob statistic of d0ba, written only when cfg[0x22] >= 2, else 0 (0xd3e6, 0xd48c); 2nd report trailer byte | `0xd0ba` | `0x8690`, `0xa23e`, `0xa344`, `0xae7c` | **[C]** |
| `0x20000a2e` | 2 | `diag_b` | negative-blob statistic of d0ba, written only when cfg[0x22] >= 2, else 0 (0xd3e6, 0xd490); 1st report trailer byte | `0xd0ba` | `0x8690`, `0xa23e`, `0xa344`, `0xabf0`, `0xd0ba` | **[C]** |
| `0x20000a31` | 1 | `period_hold` | period-hold state used by 0xd49e and the gesture path | `0x096c`, `0x8e92`, `0xc318`, `0xd0ba`, `0xd49e` | `0xc318`, `0xd0ba`, `0xd49e` | **[C]** |
| `0x20000a38` | 8 | `line_request` | u64 lines to convert in the current pass | `0xc0fc` | `0xc0fc`, `0xcfe4`, `0xd0ba` | **[C]** |
| `0x20000a40` | 8 | `line_forced` | u64 lines always converted (added to the even/odd mask) | `0xc0fc`, `0xd0ba` | `0xc0fc`, `0xd0ba` | **[C]** |
| `0x20000a48` | 1 | `level_class` | noise class 1..3 from `noise_classify`, used by the track kill rule of `0x98ac` (algorithms 5, 12.4) | `0xb9d0` | `0xb9d0`, `0x98ac` | **[C]** |
| `0x20000a49` | 1 | `young_limit` | age limit for reporting and dropping young tracks; set by `0xb9d0`, forced to 1 every frame by the flash frame loop (`0x035a`) (algorithms 5, 12.5) | `0xb9d0`, `0x02d8` | `0x98ac`, flash `0x1086`, `0x9742` | **[C]** |
| `0x20000a4a` | 1 | `noise_hold` | frames before `detect_thr` follows a new noise level (hold `5 << (prev - level)`, algorithms 5) | `0x8e92`, `0xb9d0` | `0xb9d0` | **[C]** |
| `0x20000a5d` | 1 | `diag_c` | written only by 0x8e92 (0) and the off path 0xa23e (cfg[0x22] != 0); >= 10 enables the second detection mode; 3rd report trailer byte, 0 in the vendor configuration | `0x8e92`, `0xa23e` | `0x8690`, `0x90c8`, `0x9fb0`, `0xa23e`, `0xa344`, `0xabf0`, `0xae7c`, `0xb022`, `0xb9d0`, `0xcdf4` | **[C]** |
| `0x20000a60` | 1 | `key_state` | bit7 = key event to report (0x894c appends it with 0x20000a62) | `0x8e2c`, `0x901c`, `0x905a`, `0xae7c` | `0x0568`, `0x0c32`, `0x894c`, `0x901c`, `0x905a`, `0x9116`, `0xd49e` | **[C]** use, **[I]** meaning |
| `0x20000a66` | 1 | `key_count` | compared with cfg[0x28] in 0x0568 | `0x8e2c`, `0x901c`, `0x905a` | `0x0568`, `0x905a` | **[C]** use, **[U]** meaning |
| `0x20000a68` | 1 | `dump_divider` | modes 1/5: dump every third frame | `0x887a` | `0x887a` | **[C]** |
| `0x20000a70` | 1 | `m6_marker` | mode-6 frame type 0xAB/0xCD/0xEF set by 0xD120/0xD119/0xD11A | `0x8a28` | `0x8452`, `0x8b1c` | **[C]** |
| `0x20000a71` | 1 | `gesture_state` | gesture state; non-zero suppresses normal reports in 0x0568 | `0x096c`, `0x8e2c`, `0x9378` | `0x0568`, `0x096c`, `0x9378` | **[C]** |
| `0x20000a8c` | 4 | `tab_1836` | pointer to the gesture table 0x1836 (`cfg+0x232`), set by init, read by the gesture helper 0x929e (0x930e; unreachable in this firmware); required shared variable (touch-firmware.md 12.1) | `0x01ce` | `0x929e` | **[C]** |
| `0x20000a90` | 4 | `tab_1848` | pointer to the gesture table 0x1848 (`cfg+0x244`), set by init, read by the gesture helper 0x91e8 (0x924c; unreachable); also the base the flash code uses for 0x20000aa0 | `0x01ce` | `0x91e8` | **[C]** |
| `0x20000a94` | 4 | `tab_1924` | pointer to the gesture table 0x1924 (`cfg+0x320`), set by init, read by the gesture helper 0x915c (0x9162; unreachable) | `0x01ce` | `0x915c` | **[C]** |
| `0x20000a98` | 4 | `tab_1804` | pointer to the Y linearity table 0x1804 (`cfg+0x200`, s8 per row), set by init; the centroid adds `ldrsb [ptr + row]` to the Y sub-position every frame (`0xaaf2-0xaaf4`); required (a 0 pointer makes it read vector-table bytes) | `0x01ce` | `0xa344` | **[C]** |
| `0x20000a9c` | 4 | `tab_1824` | pointer to the X linearity table 0x1824 (`cfg+0x220`, s8 per column), set by init; read the same way for X (`0xaad4-0xaad6`); required | `0x01ce` | `0xa344` | **[C]** |
| `0x20000aa0` | 1 | `tick` | ticks since frame start; IRQ1 increments, 0x0470 waits for != 0; 24 = stop feeding the watchdog | `0x00fa`, `0x011a`, `0x02d8`, `0x0d58`, `0x8452`, `0x8b1c`, `0x8e12`, `0x8e92`, `0xc318`, `0xd49e` | `0x00fa`, `0x0470` | **[C]** |
| `0x20000aa8` | 8 | `lines_done` | u64 lines converted in the current pass (IRQ3) | `0xc0fc`, `0xcfe4` | `0xc0fc`, `0xcfe4` | **[C]** |
| `0x20000ab0` | 1 | `flags` | bit0 recal request, bit1 touch last frame, bit2 touch this frame, bit3 sleep (D105), bit4 resume (D106), bit5 D104 (no reader), bit6 I2C polled mode, bit7 I2C event | `0x014a`, `0x02d8`, `0x0470`, `0x068a`, `0x8534`, `0x85cc`, `0x86aa`, `0x8a28`, `0x8b1c`, `0x8e92`, `0xa344`, `0xb022`, `0xcdf4` | `0x014a`, `0x02d8`, `0x0470`, `0x068a`, `0x8534`, `0x85cc`, `0x86aa`, `0x8a28`, `0x8b1c`, `0x8e92`, `0x9378`, `0xa344`, `0xae7c`, `0xb022`, `0xb3d0`, `0xcdf4`, `0xd49e` | **[C]** |
| `0x20000ab1` | 1 | `flags2` | bit0 conversion done (IRQ3), bit2 even/odd parity (0xd0ba) | `0x8e92`, `0xb866`, `0xc698`, `0xcb88`, `0xcfe4`, `0xd0ba` | `0x8e92`, `0xb866`, `0xc0fc`, `0xc698`, `0xcb88`, `0xcfe4`, `0xd0ba` | **[C]** |
| `0x20000ab2` | 1 | `mode` | operating mode 0..7, 0xA..0xC (0xD1xx) | `0x887a`, `0x8a28`, `0x8e2c` | `0x02d8`, `0x03ba`, `0x0568`, `0x12e0`, `0x8452`, `0x887a`, `0x9e9c`, `0xb866`, `0xc0fc`, `0xc698`, `0xcb88` | **[C]** |
| `0x20000ab4` | 4 | `cb_div_ptr` | callback: signed divide (0x045d) | `0x01ce` | `0x0aa8`, `0x0e94`, `0x929e`, `0x95a4`, `0x9cb4`, `0xa14c`, `0xa2f6`, `0xa344`, `0xb9d0`, `0xbd70`, `0xc438`, `0xd0ba` | **[C]** |
| `0x20000ab8` | 4 | `cb_mod_ptr` | callback: signed modulo (0x0465) | `0x01ce` | `0x9fb0`, `0xa344`, `0xcee8` | **[C]** |
| `0x20000abc` | 4 | `cb_edge_ptr` | callback: edge sub-position (0x0aa9); 0 selects the ROM default 0xa2f6, which mishandles negative offsets (touch-firmware.md 14.4) | `0x01ce` | `0xa344` | **[C]** |
| `0x20000ac0` | 4 | `cb_row_ptr` | callback: row callback (0x0e95); ROM uses 0xbd71 when 0 | `0x01ce` | `0xc0fc` | **[C]** |
| `0x20000ac4` | 4 | `cb_afe_ptr` | callback: AFE loader (0x0181); ROM uses 0xb4d8 when 0 | `0x01ce` | `0x8452`, `0xb3d0` | **[C]** |
| `0x20000aca` | 1 | `scan_active` | 2 during the main scan; IRQ3 chains lines only while != 0 | `0x8452`, `0xb3d0`, `0xc2c8` | `0xcfe4` | **[C]** |
| `0x20000ac8` | 1 | `noise_level` | noise level 1..5 of the previous frame (algorithms 5) | `0x8e92`, `0xb9d0` | `0xb9d0` | **[C]** |
| `0x20000ad0` | 4 | `noise_mask12` | column mask: listen noise >= (`cfg[0x11]` + `cfg[0x12]`) / 2 (algorithms 5) | `0xb9d0` | `0xb9d0`, `0xae7c`, `0xbd70` | **[C]** |
| `0x20000ad4` | 4 | `noise_mask16` | column mask: listen noise >= `cfg[0x12]` | `0xb9d0` | `0xb9d0`, `0xbd70` | **[C]** |
| `0x20000ad8` | 4 | `noise_mask32` | column mask: listen noise >= 2 * `cfg[0x12]` | `0xb9d0` | `0xb9d0`, `0xbd70` | **[C]** |
| `0x20000adc` | 4 | `noise_mask` | column mask: bit c set when column c's listen noise >= `cfg[0x11]`; non-zero selects `cfg[0x99]` scan passes for the next frame, 0 selects `cfg[0x99] >> 1` (at least 2) (`0xc160`, algorithms 2.3, 5). `0xb9d0` also writes a quiet-column mask at `0x20000acc` and counts at `0x20000ae4-0x20000ae6` (read only by the unused ROM row callback `0xbd70`) | `0xb9d0` | `0xb9d0`, `0xbd70`, `0xc0fc` | **[C]** |
| `0x20000ae8` | 4 | `cfg_ptr` | pointer to the configuration table (0x1604); every ROM cfg read goes through it | `0x01ce` | `0x011a`, `0x0180`, `0x02d8`, `0x0470`, `0x0568`, `0x0918`, `0x096c`, `0x09fc`, `0x0aa8`, `0x0b1e`, `0x0c32`, `0x0e94`, flash `0x1086`, `0x1222`, `0x12e0`, `0x8000`, `0x80c6`, `0x82be`, `0x83f6`, `0x8452`, `0x863e`, `0x86aa`, `0x88ce`, `0x894c`, `0x8b1c`, `0x8d80`, `0x8e2c`, `0x8e92`, `0x901c`, `0x905a`, `0x90c8`, `0x9116`, `0x915c`, `0x91e8`, `0x929e`, `0x9378`, `0x95a4`, `0x9742`, `0x98ac`, `0x9a30`, `0x9ad0`, `0x9cb4`, `0x9e9c`, `0x9f7e`, `0x9fb0`, `0xa14c`, `0xa23e`, `0xa344`, `0xabf0`, `0xad54`, `0xae7c`, `0xb022`, `0xb0a0`, `0xb1ac`, `0xb236`, `0xb2bc`, `0xb3d0`, `0xb4d8`, `0xb524`, `0xb660`, `0xb6e6`, `0xb75a`, `0xb81a`, `0xb8ec`, `0xb9d0`, `0xbd70`, `0xc0fc`, `0xc2c8`, `0xc318`, `0xc38c`, `0xc438`, `0xc572`, `0xc624`, `0xc698`, `0xc860`, `0xca68`, `0xcb88`, `0xcdf4`, `0xcee8`, `0xcfe4`, `0xd0ba`, `0xd49e` | **[C]** |
| `0x20000aec` | 4 | `i2c_base` | I2C window base pointer (0x20000010, 0x1de0 or 0x1dc0); report builder output pointer | `0x01ce`, `0x0568`, `0x0d58`, `0x8c44` | `0x0d58`, `0x894c`, `0x8c44` | **[C]** |

## MMIO register map

No datasheet exists for this chip (G-HW-1); names below are inferred from use. The public CST226SE datasheet
(V1.01) lists only features: a built-in watchdog, I²C master/slave, GPIO, up to 26 drive/sense channels, 8 V TX
drive, typical 80 Hz refresh **[I]** (reposted at https://bbs.16rd.com/thread-604040-1-1.html). A literal-pool
scan of the sample CST226SE image shipped with the vendor driver (`cst226se_fw.h`, not downloaded into this
repository) finds the same bases as this image: `0x40000200`, `0x40001000`, `0x40001011` and the TX select
registers, `0x40001040-0x40001064`, `0x40001080`, `0x40002000` (I²C slave, three literals; here the literal at
flash `0x1144`) and the SCB **[I]** (vendor sources, touch-controller.md "Public vendor sources"). Every access the code makes is in the
generated table at the end of this section.

### System block `0x40000000`

| Register | Width | Writes (where) | Inferred use |
|---|---|---|---|
| `0x40000000` | 32 | `\|= 8` before deep sleep (`0x0496`); if bit 7 is set, `0xD0`, `0x50`, `0x10` in sequence on entry to modes 1-6 (`0x8b0e-0x8b18`) | clock / power control **[U]** (G-AFE-3) |
| `0x40000020` | 32 | 0 (`0x8f9e`) | **[U]** |
| `0x40000024` | 32 | `\|= 0x80` (`0x8fa6`), `\|= 0x40` (`0x8e00` I²C init, `0x871c`, `0x8b4c` polled I²C) | clock enables **[I]** |
| `0x40000028` | 32 | low nibble kept, `\|= 0xe0 / 0x10 / 0x30` for `cfg[0x60]` = 0 / 2 / other (`0x8d86-0x8dba`) | I²C pad configuration **[I]** |

### Timer `0x40000200`

| Register | Width | Use | Inferred meaning |
|---|---|---|---|
| `+0x00` | 16 | `0xb4b4`: `(v & 0x20) + 0x88`, then `&= ~8`; `0x8f8e`: `\|= 0x20`; `D109`: `\|= 0x20`; modes 1-6: `&= ~0x20` | bit 7 run, bit 3 load strobe, bit 5 watchdog reset enable **[I]** |
| `+0x02` | 16 | IRQ1 reads and writes back; `0xb4b4` reads | interrupt status, write 1 to clear **[I]** |
| `+0x04` | 16 | 0 from IRQ1 (tick < 24), `0x8e12`, `0xb4b4`, `0x068a`, `0x8452`, `0xb1ac`, `0xb2bc` | watchdog counter, write 0 = feed **[I]**; the reset follows one or two timer periods after the last feed (1.3-2.5 ms after `D1 0E` with a 1-unit period) **[C, measured 2026-12-01, PR #45]** |
| `+0x0a` | 16 | `0x8000 \| (n << 5)` (`0xb4c6`) | period, `n << 5` counts of about 32 kHz **[I]** |

### GPIO `0x40001000` (8-bit registers)

| Register | INT pin `cfg[0x26]` (`0x0918`) | I²C pins `cfg[0x61]`, `cfg[0x62]` (`0x8d80`) | Deep sleep, bit 0 (`0x8f4a`) | Inferred meaning |
|---|---|---|---|---|
| `+0` | set (high); toggled for INT | — | — | output data **[C]** use |
| `+1` | clear | set | — | function select **[I]** |
| `+2` | clear | set | — | function select **[I]** |
| `+3` | set | set | — | **[U]** |
| `+4` | set | set | — | **[U]** |
| `+5` | clear | clear | — | **[U]** |
| `+6` | — | — | set before, cleared after `wfi`; IRQ2 clears mask `cfg[9]` | interrupt enable **[I]** |
| `+7` | — | — | set | interrupt edge / mode **[U]** |
| `+8` | — | — | set | interrupt edge / mode **[U]** |
| `+9` | — | — | written 1 before and after; IRQ2 writes `cfg[9]` | interrupt flag clear **[I]** |

### Analog front end `0x40001010-0x40001094`

| Register(s) | Width | Use | Inferred meaning |
|---|---|---|---|
| `0x40001010 + 4g + 0..3`, g = 0..6 | 8 | channel pin `p = 4g + bit`: four mode bytes `P-1, P, P+1, P+2` with `P = 0x40001011 + 4g`; per pin the code sets or clears the pin's bit (mask byte) in each of them as in the pin-mode table below; TX through `cfg+0xc8`/`cfg+0x32`, RX through `cfg+0x128`/`cfg+0x4a`, keys through `cfg+0x178`/`cfg+0x54` | pin function matrix (drive, ground, sense, ...) **[C]** structure, **[U]** which mode is which. With pin number `4g + bit` (our numbering), the vendor tables put the 13 TX lines on pins 1-8 and 22-26 and the 8 RX lines on pins 9-16 |
| `0x40001036` | 8 | `0xf0` at init | **[U]** |
| `0x40001038` | 8 | 1 before deep sleep, 0 after | analog power-down **[I]** |
| `0x4000103a` | 8 | `&= ~2` (`0x8f8e`) | **[U]** |
| `0x4000103c` | 8 | `\|= 6` per line start (`0xc1ec`) and in recalibration, `&= ~6` for the listen conversion of `0xcb88` (`0xcc10`); `0xb6e6`: low 7 bits kept, `\|= 0x68`, `\|= 1`; mode-6 `0x6f`/`0xa7`; `&= ~6` after recalibration; `&= ~7` idle | bits 1-2: drive enable **[I]** (touch-panel expert), others **[U]** |
| `0x4000103d` | 8 | `cfg[0xa] \| 2` (`0xb6e6`), `0x42`/0 (mode 6), `&= ~3` idle, `0xca68` | **[U]** |
| `0x40001040 + 4k` (k = 0..6), `0x40001064` | 16 | `+0`: per-RX offset `(comp_map[line][k] << 2) \| 0xf00` (`comp_map` `0x200007d0`; its flag bits 6-7 land in bits 8-9, which `0xf00` sets anyway), or 0 / `0xf00` (`0xb660(0)` / `0xb660(1)`, the latter from `prescan_setup` `0xb6e6`); `+2`: conversion result, `>> cfg[0xe]` (`0xb81a`); order through `cfg+0x150`: `0x40001064, 0x40001040, ..., 0x40001058` | per-channel offset and result **[C]** use, **[I]** meaning |
| `0x4000106c` | 16 | `cfg[0x69] \| 0x2b` (`0xb6e6`), 0 idle, `0x2b` mode 6, `&= ~4` / `\|= 4` | **[U]** |
| `0x4000106e` | 16 | `cfg[0x68] << 8 \| cfg[0x67]` (AFE loader), `(v & 0xff) + 0x300` for the listen conversion (`0xcc02-0xcc0c`, restored after), `(cfg[0x90] & 0x7f) * 0x201` (mode 6), stepped by `0x8000` | **[U]** |
| `0x40001080` | 16 | `\|= 0x102` start a line conversion with IRQ3 chaining (`0xc1fc`, `0xd0b4`); `\|= 0x103` listen conversion (`0xccfe`); `= 5` the single conversion of `0xb6e6` (`0xb726`); `\|= 4` abort (`0xc23a` mode 6, `0xcdb2`, `0xb8a2` after the `0xb866` timeout); `= 0` stop (`0xb756`) | conversion control: bit 0 start, bit 8 IRQ enable?, bit 2 abort **[I]** |
| `0x40001082` | 16 | hex 102 / 122 (flash loader, `cfg[0x9c]` = 0 / != 0), hex 202 / 222 (ROM loader), hex 203 (mode 6), `0x286/0x296/0x2a6` (`0xca68`) | **[U]** |
| `0x40001084` | 16 | `8` before each conversion, `\|= 0x80` in IRQ3, `0xf8` (`0xc698`) | interrupt status / acknowledge **[I]** |
| `0x40001086` | 16 | `cfg[0xb4]` (u16, 339), `cfg[0xb6]` (u16, 259) during the alternate-channel scan and its calibration (`0xc2ea`, `0xb43e`), `0x11` for the listen conversion (`0xcc00`, restored at `0xcde4`), `0x81` mode 6 | conversion length or clock **[U]**; measured: changing it changes the conversion quantum (touch-controller.md) |
| `0x40001088` | 16 | `cfg[0x66] << 8 \| cfg[0x64]` (loader), high byte `cfg[0x6f + line]` per line (`0xb6a0`) | **[U]** |
| `0x4000108a` | 16 | `cfg[0x9c] << 8 \| cfg[0x65]` or `cfg[0x65]` (loader), `0x4`, `0x2008` (`0xca68`) | **[U]** |
| `0x4000108c` | 16 | per-line byte `0x20000884[line]` at each line start; `0x80` and a successive approximation in mode 6 (`0x8210`) | per-line offset or gain **[I]** (G-AFE-6) |
| `0x40001090` | 16 | `0x9f` (`0x8f8e`) | **[U]** |
| `0x40001092` | 16 | `0x8f0`, `0x890`, 0 (mode 6) | **[U]** |
| `0x40001094` | 16 | `\|= 2` during the listen conversion (`0xcc1c`), restored at the end of `0xcb88` (`0xcdd8`) | **[U]** |


Pin modes **[C]** (`pin_mode` `0xb75a`, `0xb7a2-0xb818`; `rx_pins_mode` `0xb524`, `0xb546-0xb65e`). "1" = the pin's
bit set, "0" = cleared, in the bytes `P-1`, `P`, `P+1`, `P+2`. The two functions number the modes differently. What
each byte does physically is **[U]** (G-AFE-1, G-HW-1). This table is the pin-mode part of G-ROMAPI-7, and it was checked by emulation against `0xb75a`, `0xb524` and
`rx_comp_load` `0xb660` over the whole `0x40001000` page, every mode, `sel` and `key_select`: 0 mismatches
(`tools/touchfw/re/emu/check_signal.py pin_modes`) **[C]**. Only valid pin indexes: with `sel` != 1 an index of at
least `cfg[0x04]` (or 4 with `key_select`) reads beyond the table, because the code does not check it. Which modes are used where (algorithms 2.1, from the argument loads before each call): the frame loop, the key scan and the calibration use only `0xb75a` modes 0 and 1 and `0xb524` modes 0 and 2; `0xb75a` modes 2 and 3 and `0xb524` modes 1 and 3 appear only in the mode-6 code (`0x8000-0x8452`, for example `0xb75a(…, 3, …)` at `0x8024`).

| Function, mode | `P-1` | `P` | `P+1` | `P+2` | Notes |
|---|---|---|---|---|---|
| `0xb75a(sel = 1, 0, i)` | 1 | 1 | 0 | 0 | TX only; with `sel` != 1 mode 0 does nothing |
| `0xb75a(sel, 1, i)` | 1 | 0 | 0 | 0 | |
| `0xb75a(sel, 2, i)` | 0 | 0 | 1 | 0 | |
| `0xb75a(sel, 3, i)` | 0 | 0 | 0 | 1 | |
| `0xb524(0)`, every RX (or key) pin | 1 | 0 | 0 | 0 | same bytes as `0xb75a` mode 1 |
| `0xb524(1)` | 0 | 0 | 1 | 0 | as `0xb75a` mode 2 |
| `0xb524(2)` | 0 | 0 | 0 | 1 | as `0xb75a` mode 3; runs every frame (`prescan_setup` `0xb6e6` at `0xb732`) |
| `0xb524(3)` | 0 | 0 | 1 | 1 | no `0xb75a` equivalent |

`sel` = 1 selects the TX tables; any other `sel` the RX tables, or the key tables while `key_select` `0x20000a21`
is 1 (`0xb774-0xb794`). `0xb524` uses the RX tables, or the key tables while `0x20000a21` is 1, for `cfg[0x04]`
(or `cfg[0x07]`) pins.

### I²C slave `0x40002000`

See [touch-firmware.md, section 8.1](touch-firmware.md#81-peripheral-use-0x40002000) for the registers and
[section 8.2](touch-firmware.md#82-the-flash-handler-0x0d58-interrupt-driven) for every access of the handler
`i2c_slave` `0x0d58`, event by event (checked by `tools/touchfw/re/emu/check_i2c.py`). What the peripheral does
between two events is G-I2C-9.

### Core

| Register | Use |
|---|---|
| `0xe000e100` ISER | `0x8fe4` enables IRQ 1, 4, 3 (`0x8fbc`) and IRQ 2 (`0x8f4a`) **[C]** |
| `0xe000e180` ICER | `4` (disable IRQ2) after deep sleep **[C]** |
| `0xe000e400` IPR | IRQ4 `0x40`, IRQ3 `0x80` (`0x8d44`) **[C]** |
| `0xe000ed0c` AIRCR | `0x05fa0004` (`SYSRESETREQ`) in HardFault `0x042c` and `D102` (`0x8a74`) **[C]** |
| `0xe000ed10` SCR | `SLEEPDEEP` (bit 2) set around the `wfi` in `0x8f4a` **[C]** |

### Every access (generated)

`R`/`W` per function; `=vh` is a constant written, in hex without the `0x` prefix (so values are not read as addresses). Indirect channel-register accesses through the configuration
pointer tables (pin modes, per-RX offsets and results) are not in this table; they are described above.

| Register | Width | Accesses (function: R/W, constant written) |
|---|---|---|
| `0x40000000` | 32 | `0x0470` R/W; `0x8a28` R/W=10h/W=50h/W=d0h |
| `0x40000020` | 32 | `0x8f8e` W=0h |
| `0x40000024` | 32 | `0x86aa` R/W; `0x8b1c` R/W; `0x8d80` R/W; `0x8f8e` R/W |
| `0x40000028` | 32 | `0x8d80` R/W |
| `0x40000200` | 16 | `0x8a28` R/W; `0x8f8e` R/W; `0xb4b4` R/W |
| `0x40000202` | 16 | `0x00fa` R/W; `0xb4b4` R |
| `0x40000204` | 16 | `0x00fa` W=0h; `0x068a` W=0h; `0x8452` W=0h; `0x8e12` W=0h; `0xb1ac` W=0h; `0xb2bc` W=0h; `0xb4b4` W=0h |
| `0x4000020a` | 16 | `0xb4b4` W |
| `0x40001000` | 8 | `0x02d8` R/W; `0x0470` R/W; `0x0568` R/W; `0x0918` R/W; `0x09fc` R/W; `0x0c32` R/W; `0x8452` R/W; `0x86aa` R/W; `0x8b1c` R/W |
| `0x40001001` | 8 | `0x0918` R/W; `0x8d80` R/W |
| `0x40001002` | 8 | `0x0918` R/W; `0x8d80` R/W |
| `0x40001003` | 8 | `0x0918` R/W; `0x8d80` R/W |
| `0x40001004` | 8 | `0x0918` R/W; `0x8d80` R/W |
| `0x40001005` | 8 | `0x0918` R/W; `0x8d80` R/W |
| `0x40001006` | 8 | `0x011a` R/W; `0x8f4a` R/W |
| `0x40001007` | 8 | `0x8f4a` R/W |
| `0x40001008` | 8 | `0x8f4a` R/W |
| `0x40001009` | 8 | `0x011a` W; `0x8f4a` W |
| `0x40001036` | 8 | `0x01ce` W=f0h |
| `0x40001038` | 8 | `0x0470` W=0h/W=1h |
| `0x4000103a` | 8 | `0x8f8e` R/W |
| `0x4000103c` | 8 | `0x82be` R/W/W=6fh/W=a7h; `0xb3d0` R/W; `0xb6e6` R/W; `0xb738` R/W; `0xc0fc` R/W; `0xcb88` R/W |
| `0x4000103d` | 8 | `0x82be` W=0h/W=42h; `0xb6e6` W; `0xb738` R/W; `0xca68` W |
| `0x4000106c` | 16 | `0x8000` R/W; `0x82be` W=2bh; `0x8452` R/W; `0xb6e6` W; `0xb738` W=0h; `0xca68` R/W |
| `0x4000106e` | 16 | `0x0180` W; `0x8000` R/W; `0x80c6` R/W; `0x8452` W; `0x863e` R; `0xb4d8` W; `0xca68` R/W; `0xcb88` R/W |
| `0x40001080` | 16 | `0xb6e6` W=5h; `0xb738` W=0h; `0xb866` R/W; `0xc0fc` R/W; `0xc698` R/W; `0xca68` R/W/W=5h; `0xcb88` R/W; `0xcfe4` R/W |
| `0x40001082` | 16 | `0x0180` W=102h/W=122h; `0x80c6` W=203h; `0xb4d8` W=202h/W=222h; `0xca68` R/W/W=286h/W=296h/W=2a6h |
| `0x40001084` | 16 | `0x0136` R/W; `0xb6e6` W=8h; `0xb866` W=8h; `0xc0fc` W=8h; `0xc698` W=f8h; `0xcb88` W=8h; `0xcfe4` W=8h |
| `0x40001086` | 16 | `0x0180` W; `0x80c6` W; `0x8452` W=81h; `0x863e` R; `0xb3d0` W; `0xb4d8` W; `0xc2c8` W; `0xca68` R/W; `0xcb88` R/W/W=11h |
| `0x40001088` | 16 | `0x0180` W; `0x863e` R; `0xb4d8` W; `0xb660` R/W; `0xca68` R/W |
| `0x4000108a` | 16 | `0x0180` W; `0x863e` R; `0xb4d8` W; `0xca68` R/W/W=2008h/W=4h |
| `0x4000108c` | 16 | `0x8210` R/W/W=80h; `0x8452` W=0h; `0x863e` R; `0xb1ac` W; `0xb2bc` W; `0xb8ec` W; `0xc0fc` W; `0xc860` W; `0xca68` R/W; `0xcb88` R/W; `0xcfe4` W |
| `0x40001090` | 16 | `0x8f8e` W=9fh |
| `0x40001092` | 16 | `0x8000` W=890h/W=8f0h; `0x80c6` W=0h |
| `0x40001094` | 16 | `0xcb88` R/W |
| `0x40002000` | 16 | `0x8d80` W |
| `0x40002002` | 16 | `0x014a` R/W; `0x8534` R/W; `0x85cc` R/W; `0x86aa` R/W; `0x8b1c` R/W; `0x8d80` W=c1h |
| `0x40002004` | 16 | `0x0d58` R/W=0h/W=10h/W=14h; `0x8534` W=0h/W=14h/W=4h; `0x85cc` R/W=10h; `0x86aa` W=0h; `0x8b1c` W=0h; `0x8c44` R/W=0h/W=10h/W=14h |
| `0x40002006` | 16 | `0x0d58` R/W/W=a5h; `0x8534` W/W=0h; `0x85cc` R; `0x8c44` R/W/W=a5h |
| `0x4000200c` | 16 | `0x8d80` W=0h |
| `0x40002048` | 16 | `0x8d80` W |
| `0xe000e180` | 32 | `0x8f4a` W=4h |
| `0xe000ed0c` | 32 | `0x0428` W=5fa0004h; `0x8a28` W=5fa0004h |
| `0xe000ed10` | 32 | `0x8f4a` R/W |

## Function catalogue

### Flash application

| Address | Name | Role | Callers | Confidence |
|---|---|---|---|---|
| `0x0054` | `keil_main` | Keil __main: scatter-load then __rt_entry; unreachable (reset does not call it) | none | **[C]** |
| `0x005c` | `keil_scatterload` | Keil __scatterload over the region table 0x1950-0x196f; unreachable | 0x0054 | **[C]** |
| `0x0098` | `keil_scatterload_copy` | region copy handler named in the table; unreachable | none | **[C]** |
| `0x00b4` | `keil_scatterload_zeroinit` | region zero handler named in the table; unreachable | none | **[C]** |
| `0x00d0` | `keil_stub_d0` | library stub (push/nop/pop); unreachable | 0x00dc | **[C]** |
| `0x00d8` | `keil_stub_d8` | library stub; unreachable | 0x00ee | **[C]** |
| `0x00dc` | `keil_rt_entry` | Keil __rt_entry: stack/heap setup, main, exit; unreachable | 0x0054, 0x005c | **[C]** |
| `0x00ee` | `keil_exit_tail` | tail of __rt_entry exit path; unreachable | 0x15d8 | **[C]** |
| `0x00f8` | `irq0_default` | IRQ0 handler: branch to self; IRQ0 is never enabled | IRQ0 vector | **[C]** |
| `0x00fa` | `irq1_tick` | IRQ1 timer 0x40000200: ack, tick counter 0x20000aa0++, feed 0x40000204 while < 24 | IRQ1 vector | **[C]** |
| `0x011a` | `irq2_gpio_wake` | IRQ2 GPIO: clear cfg[9] mask in 0x40001006, write it to 0x40001009, tick=1 | IRQ2 vector | **[C]** |
| `0x0136` | `irq3_afe` | IRQ3 AFE line done: 0x40001084 |= 0x80, then ROM 0xcfe4 via veneer 0xdf20 | IRQ3 vector | **[C]** |
| `0x014a` | `irq4_i2c` | IRQ4 I2C: in polled mode (flag bit6) set bit7 and mask IRQ, else 0x0d58 | IRQ4 vector | **[C]** |
| `0x0180` | `cb_afe_loader` | callback +0x14: loads 0x40001082/86/88/8a and 0x4000106e from cfg | pointer 0x20000ac4 | **[C]** |
| `0x01ce` | `app_init` | init: cfg/table/callback pointers, .data by hand, I2C regs, ROM init calls | 0x03ba | **[C]** |
| `0x025c` | `row_spread_stat` | per-line spread of 8*0x20000884[l]-0x200007d0[l][k]; result 0x20000001 | 0x02d8 | **[C]** |
| `0x02d8` | `frame_loop` | per-frame loop; runs while mode != 6 | 0x03ba | **[C]** |
| `0x03ba` | `main` | main: init then dispatch on mode (0 -> frame loop, 6 -> stream, else spin) | 0x00dc, 0x0434 | **[C]** |
| `0x0428` | `hardfault` | HardFault: SYSRESETREQ then spin | HardFault vector | **[C]** |
| `0x0434` | `reset_handler` | reset: calls main 0x03ba directly (no scatter-load) | reset vector | **[C]** |
| `0x043c` | `keil_initial_stackheap` | __user_initial_stackheap; unreachable | 0x159a | **[C]** |
| `0x045c` | `cb_div` | callback +0x04: signed r0/r1 via 0x1454, returns quotient | pointer 0x20000ab4 | **[C]** |
| `0x0464` | `cb_mod` | callback +0x08: signed r0%r1 via 0x1454, returns remainder | pointer 0x20000ab8 | **[C]** |
| `0x0470` | `frame_wait` | end of frame: wfi until tick; deep sleep on flag bit3; counter 0x20000068; halt on 0x2000006c | 0x02d8 | **[C]** |
| `0x04f2` | `raised_map_counter` | counts frames with a raised 0x2000044c map into 0x20000005 | 0x02d8 | **[C]** |
| `0x0568` | `publish` | report publish: modes!=0 hook, ack wait, ROM report build, INT | 0x02d8 | **[C]** |
| `0x068a` | `noise_stat_cm` | noise statistics on 0x20000668, recalibration requests, palm hold-off, per-line common-mode correction; once per frame. Also passed to 0xb022 as its hook, which 0xae7c calls only in its second pass (needs 0x20000a5d >= 10, so cfg[0x22] != 0; never in the vendor configuration) | 0x02d8 | **[C]** |
| `0x0918` | `int_pin_init` | configures the INT GPIO bit cfg[0x26] (output, high) | 0x01ce | **[C]** |
| `0x096c` | `gesture_post` | calls ROM gesture 0x9378 when 0x20000a71 and cfg word 0x17fc are set | 0x02d8 | **[C]** |
| `0x09e8` | `i2c_vars_init` | clears 0x20000064-0x2000006c and 0xD04B | 0x01ce | **[C]** |
| `0x09fc` | `proximity` | proximity-like state in 0xD04B, active only when the host writes 0xD04B != 0 | 0x02d8 | **[C]** |
| `0x0aa8` | `cb_edge` | callback +0x0c: edge sub-position `(off_u8, axis, *peak, *inner, row, col)`; ignores r0 and reads the offset cfg[0x5b..0x5e] itself as signed, `min(|*inner| << 7 / *peak, 127)`, mirrored at the last row or column, plus the offset, clamped 0..256 (touch-firmware.md 14.4) | pointer 0x20000abc | **[C]** |
| `0x0b1e` | `dead_b1e` | unreferenced function over 0x20000668 (no caller, no pointer) | none | **[C]** |
| `0x0c32` | `dead_report_clone` | unreferenced clone of the report builder; calls 0x88ce/0x8690 | none | **[C]** |
| `0x0d58` | `i2c_slave` | flash I2C slave state machine and register decode | 0x014a | **[C]** |
| `0x0e94` | `cb_row` | callback +0x10: per-line callback in the main scan (flags lines, temporal filter) | pointer 0x20000ac0 | **[C]** |
| flash `0x1086` | `trk_smooth_post` | tracker post-pass: hold countdown, track death, extrapolation only on the third missed frame, smoothing 0x95a4 with strength 9 (site 0x10d6), flash dead band. Differs from its ROM original 0x9742, which extrapolates on the first missed frame; a single touch is marked `0x20` (not reported) on missed frames 1 and 2 (0x1114), but that marker lives only inside the pass: the report search clears the state of every slot it passes (0x11b2, 0x1194-0x11b4), and the hold == 2 branch (third missed frame, 0x10c2-0x110c) skips the 0x20 store, so the touch is reported pressed at the extrapolated position on missed frame 3 and with event 0 on frame 4 (round-4 review, emulation of 0x12e0); this, against 0x977c of the ROM post-pass, is the main vendor change to the tracker (algorithms 12.5) | 0x12e0 (at 0x13c0) | **[C]** |
| `0x1222` | `trk_rule` | continuation rule: returns 1 when a candidate continues a track (L1 distance < cfg[0x1c], else the cfg[0x2d] / cfg[0x1b] / cfg[0x8d] / 300 / 600 / 1200 cases, algorithms 12.3); flash copy of ROM 0x9a30 | 0x12e0 | **[C]** |
| `0x12e0` | `tracker` | flash tracker replacing ROM 0x9e9c; skipped in mode 5 | 0x02d8 | **[C]** |
| `0x1440` | `aeabi_uidivmod` | unsigned divide entry; unreferenced | none | **[C]** |
| `0x1454` | `aeabi_idivmod` | signed divide: r0 quotient, r1 remainder; for a zero divisor r0 = 0 and r1 = the dividend (exit 0x1588-0x1598, `push {r0, lr}; movs r0, #0; pop {r1, pc}`); the same code as libgcc's ARMv6-M divide (touch-firmware.md 14.1) | 0x045c, 0x0464, 0x0b1e | **[C]** |
| `0x159a` | `keil_setup_stackheap` | __user_setup_stackheap; unreachable | 0x00dc | **[C]** |
| `0x15d8` | `keil_exit` | exit path; unreachable | 0x00dc | **[C]** |
| `0x15e4` | `keil_libspace` | __user_libspace (0x20000070); unreachable | 0x159a | **[C]** |
| `0x15ec` | `keil_sys_exit` | semihosting exit (bkpt 0xab); unreachable | 0x00ee | **[C]** |

### ROM library

Stack: own frame / deepest static path in bytes, callbacks not included.

| Address | Name | Role | Called from | Stack (own frame / worst path, bytes) | Confidence |
|---|---|---|---|---|---|
| `0x8000` | `m6_channel_sweep` | mode-6 helper: steps 0x4000106e per channel until a result bit 13 condition | 0x80c6 | 48 / 68 | **[C]** code, **[U]** meaning |
| `0x80c6` | `m6_channel_test` | mode-6 per-channel test for TX, RX and keys into a u16 buffer (EF/CD frames) | 0x8452 | 48 / 116 | **[C]** code, **[U]** meaning |
| `0x8210` | `m6_offset_search` | mode-6 successive approximation of 0x4000108c per RX | 0x82be | 40 / 72 | **[C]** code, **[I]** meaning |
| `0x82be` | `m6_scan` | mode-6 full-panel scan with AFE set A (arg 1 -> 0x20000398) or B (arg 0 -> 0x20000668) | 0x8452 | 72 / 144 | **[C]** |
| `0x83f6` | `m6_setup` | mode-6 setup: all TX pins mode 1, clears map 0x200007d0 | 0x8452 | 24 / 44 | **[C]** |
| `0x8452` | `mode6_stream` | mode-6 loop: scan, build frame, transmit on host request, until mode != 6 | 0x03ba via 0xdf28 | 224 / 368 | **[C]** |
| `0x8534` | `i2c_poll_tx` | polled I2C transmit of a buffer (ptr,len,wait_first,last,[sp]=stride) | 0x86aa, 0x8b1c | 20 / 20 | **[C]** |
| `0x85cc` | `i2c_poll_cmd` | polled I2C receive of a 2-byte host command; returns 1 on match | 0x86aa, 0x8b1c | 24 / 24 | **[C]** |
| `0x863e` | `afe_snapshot` | 11-byte snapshot of AFE registers and cfg for the mode-4 dump | 0x86aa | 0 / 0 | **[C]** |
| `0x8690` | `diag_tail` | writes 4 diagnostic bytes (0x20000a2e, a2c, a5d, a1a) at r0 | 0x0c32, 0x86aa, 0x894c | 0 / 0 | **[C]** |
| `0x86aa` | `dump_modes_145` | modes 1/4/5 polled dump on host request 0x80 0x01 | 0x887a | 52 / 76 | **[C]** |
| `0x887a` | `publish_hook` | publish hook for mode != 0; returns 1 to suppress the normal report | 0x0568 via 0xdf38 | 12 / 88 | **[C]** |
| `0x88ce` | `point_encode` | encodes one touch slot as 5 report bytes | 0x0c32, 0x894c | 16 / 16 | **[C]** |
| `0x894c` | `report_build` | builds the touch report at [0x20000aec] | 0x0568 via 0xdf40 | 36 / 52 | **[C]** |
| `0x8a28` | `d1xx_dispatch` | 0xD100-0xD120 command dispatcher (byte switch, 33 cases plus default, count 0x21) | 0x0d58, 0x8c44 | 20 / 20 | **[C]** |
| `0x8b1c` | `m6_transmit` | mode-6 transmit of one frame on host request 0x12 0x14/15/16 | 0x8452 | 32 / 56 | **[C]** |
| `0x8c44` | `rom_i2c_slave` | ROM I2C slave engine; not used by this application | none | 20 / 40 | **[C]** |
| `0x8d44` | `nvic_set_priority` | CMSIS-style NVIC/SCB priority set | 0x8fbc | 0 / 0 | **[C]** |
| `0x8d80` | `i2c_init` | I2C slave peripheral and pin init; address cfg[0x96] | 0x01ce via 0xdfd0 | 16 / 16 | **[C]** |
| `0x8e12` | `frame_start` | per-frame: feed watchdog, tick=0, reload timer with 0x20000a1e | 0x02d8 via 0xdfb8 | 8 / 8 | **[C]** |
| `0x8e2c` | `slots_init` | touch slot and point-list init | 0x01ce via 0xdfe8 | 16 / 16 | **[C]** |
| `0x8e92` | `state_reset` | clears flag bytes and per-frame state; period=cfg[0x6b], threshold=cfg[0] | 0x01ce via 0xdfe0, 0xb3d0 | 16 / 16 | **[C]** |
| `0x8f4a` | `deep_sleep` | deep sleep: GPIO wake on bit r0, SLEEPDEEP+WFI, IRQ2 enabled only around it | 0x0470 | 8 / 8 | **[C]** |
| `0x8f8e` | `clock_afe_init` | clock/power/AFE base init writes | 0x01ce via 0xdfc8 | 0 / 0 | **[C]** writes, **[U]** meaning |
| `0x8fbc` | `nvic_init` | priorities IRQ4=1, IRQ3=2; enable IRQ1, IRQ4, IRQ3; cpsie i | 0x01ce via 0xdfc0 | 8 / 8 | **[C]** |
| `0x8fe4` | `nvic_enable_irq` | CMSIS-style NVIC_EnableIRQ | 0x8f4a, 0x8fbc | 0 / 0 | **[C]** |
| `0x901c` | `key_helper_a` | touch-key helper | 0x9116 | 8 / 8 | **[I]** |
| `0x905a` | `key_helper_b` | touch-key helper | 0x9116 | 20 / 20 | **[I]** |
| `0x90c8` | `key_helper_c` | touch-key helper | 0x9116 | 20 / 20 | **[I]** |
| `0x9116` | `key_handler` | touch-key handler, returns at once when cfg[7]=0 | 0x02d8 via 0xdf68 | 16 / 36 | **[C]** gate, **[I]** role |
| `0x915c` | `gesture_helper_a` | gesture helper | 0x9378 | 16 / 16 | **[I]** |
| `0x91e8` | `gesture_helper_b` | gesture helper | 0x9378 | 52 / 52 | **[I]** |
| `0x929e` | `gesture_helper_c` | gesture helper (divide callback) | 0x9378 | 40 / 40 | **[I]** |
| `0x9378` | `gesture` | gesture recogniser; returns 0xff/0xfe/code | 0x096c via 0xdf48 | 32 / 84 | **[C]** code, **[I]** role |
| `0x95a4` | `smooth` | position smoothing (divide callback) | 0x9742, 0x98ac, flash 0x1086 | 48 / 48 | **[C]** |
| `0x9742` | `rom_trk_post` | ROM tracker post-pass (only from the unused 0x9e9c); extrapolates on the first missed frame; replaced by flash 0x1086 | 0x9e9c | 40 / 88 | **[C]** |
| `0x98ac` | `trk_update` | tracker slot update | 0x12e0, 0x9e9c | 24 / 72 | **[C]** |
| `0x9a30` | `rom_trk_rule` | ROM original of the continuation rule flash 0x1222 (only from the unused 0x9e9c) | 0x9e9c | 20 / 20 | **[C]** |
| `0x9ad0` | `trk_assign` | minimum-cost assignment | 0x12e0, 0x9e9c | 84 / 84 | **[C]** |
| `0x9cb4` | `trk_cost` | `u8 trk_cost(u16 *cost, u8 *k, u8 *s2c)`: cost matrix of live slots against candidates (algorithms 12.2) | 0x12e0, 0x9e9c | 72 / 72 | **[C]** |
| `0x9e9c` | `rom_tracker` | ROM tracker; unused (veneer 0xdf50 not called) | none | 40 / 128 | **[C]** |
| `0x9f7e` | `dead_9f7e` | unreferenced predicate | none | 0 / 0 | **[C]** |
| `0x9fb0` | `ref2_update` | detection post-step: every 30th quiet frame copies 0x2000044c into ref2 0x20000500; clears the flag bits 6-7 of 0x200007d0 (modulo callback) | 0xb022 | 56 / 56 | **[C]** |
| `0xa14c` | `drop_weak_cands` | drops candidates below half the mean peak and compacts 0x2000090e / 0x2000091a | 0xb022 | 32 / 32 | **[C]** |
| `0xa23e` | `detect_post_c` | detection post-step gated by cfg[0x22] | 0xb022 | 20 / 20 | **[C]** |
| `0xa2f6` | `rom_edge_default` | ROM default edge sub-position callback, used by 0xa344 when the slot 0x20000abc is 0; the flash supplies 0x0aa8 instead. Same arithmetic as 0x0aa8 but adds r0 (the offset byte, loaded unsigned by the caller) unsigned (`0xa332`), so a negative offset such as the vendor's -10 (`0xf6`) becomes +246 | 0xa344 | 24 / 24 | **[C]** |
| `0xa344` | `centroid` | region grow, centroid, pixel scaling; sets flag bit2 | 0xae7c | 352 / 376 | **[C]** |
| `0xabf0` | `finger_gate` | 9-cell finger/edge gate | 0xae7c | 52 / 52 | **[C]** |
| `0xad54` | `local_max` | 3x3 local maximum test | 0xae7c | 40 / 40 | **[C]** |
| `0xae7c` | `detect_core` | detection pass (r0 = pass 0 or 1, r1 = hook): peak search over the difference map against 0x20000a1a, calls 0xad54 and 0xa344; only pass 1 rebuilds the map and calls the hook (`blx` at 0xaf1a; `0xaec8-0xaed0` skip it for pass 0) | 0xb022 | 104 / 480 | **[C]** |
| `0xb022` | `detect` | detection entry (r0 = hook): 0xae7c(0, hook) every frame (0xb05c), 0xae7c(1, hook) only if 0x20000a5d >= 10 (0xb062-0xb06e), 0xa23e only if cfg[0x22] != 0, then 0xa14c and 0x9fb0 | 0x02d8 via 0xdf60 | 16 / 496 | **[C]** |
| `0xb0a0` | `cal_node_sar` | successive approximation of the 6-bit per-node compensation code of one row toward cfg16(0xa4) (180), then five fine steps; reports a node above 220 at code 0 (algorithms 9) | 0xb1ac | 56 / 88 | **[C]** |
| `0xb1ac` | `cal_nodes` | loops over the rows calling 0xb0a0; on its report raises the row's 0x4000108c value (0x20000884) by one, at most 5 tries (algorithms 9) | 0xb3d0 | 24 / 112 | **[C]** |
| `0xb236` | `cal_line_minmax` | converts one row and returns its minimum and maximum (algorithms 9) | 0xb2bc | 40 / 72 | **[C]** |
| `0xb2bc` | `cal_line_gain` | per-row search of 0x4000108c in two successive-approximation phases until row min >= cfg[0x2a] and row max <= cfg16(0xa4) - cfg[0x2b] (160) with code 0; result in 0x20000884 (algorithms 9) | 0xb3d0 | 48 / 120 | **[C]** |
| `0xb3d0` | `recal` | recalibration when flag bit0, ends with 0x8e92 | 0x02d8 via 0xdfa8 | 24 / 144 | **[C]** |
| `0xb4b4` | `timer_load` | tick/watchdog timer reload: 0x4000020a = 0x8000|n<<5 | 0x01ce via 0xdfd8, 0x0d58 via 0xdfd8, 0x8452, 0x8e12, 0xb3d0 | 0 / 0 | **[C]** |
| `0xb4d8` | `afe_loader_default` | ROM default AFE loader (only if callback +0x14 is 0) | 0x8452, 0xb3d0, default when 0x20000ac4 is 0 | 8 / 8 | **[C]** |
| `0xb524` | `rx_pins_mode` | sets all RX (or key) channel pins to mode 0..3 | 0x82be, 0xb3d0, 0xb6e6, 0xb8ec, 0xc0fc, 0xca68 | 20 / 20 | **[C]** |
| `0xb660` | `rx_comp_load` | per-RX compensation registers: 0, 0xf00, or map 0x200007d0 for a line | 0x82be, 0xb0a0, 0xb236, 0xb3d0, 0xb6e6, 0xb8ec, 0xc0fc, 0xc2c8, 0xc318, 0xcb88, 0xcfe4 | 20 / 20 | **[C]** |
| `0xb6e6` | `prescan_setup` | pre-scan AFE setup, one conversion setup | 0x02d8 via 0xdfb0, 0x8452 | 4 / 24 | **[C]** |
| `0xb738` | `afe_idle` | AFE idle: clear 0x4000106c, 0x4000103c/3d low bits, 0x40001080 | 0xc2c8, 0xc318 | 0 / 0 | **[C]** |
| `0xb75a` | `pin_mode` | sets one TX/RX/key channel pin to mode 0..3 | 0x8000, 0x80c6, 0x82be, 0x83f6, 0xb0a0, 0xb236, 0xb3d0, 0xb8ec, 0xc0fc, 0xca68, 0xcfe4 | 20 / 20 | **[C]** |
| `0xb81a` | `rx_read` | reads RX results (+2 of each result register) >> shift | 0xb8d6, 0xcb88, 0xcfe4 | 20 / 20 | **[C]** |
| `0xb866` | `convert` | starts one conversion and waits (polls flag 0x20000ab1 bit0) | 0xb8d6, 0xcb88 | 8 / 8 | **[C]** |
| `0xb8d6` | `convert_read` | 0xb866 then 0xb81a | 0x8210, 0x82be, 0xb0a0, 0xb236, 0xb8ec | 12 / 32 | **[C]** |
| `0xb8ec` | `key_scan` | key channel scan (cfg[7]) | 0xc2c8 | 36 / 68 | **[C]** |
| `0xb9d0` | `noise_classify` | noise classification from the listen min/max (pass 0 of every frame): per-column statistics 0x20000370-0x2000038f, column noise masks (>= 8 / 12 / 16 / 32) 0x20000ad0-0x20000adc, level 1-5 0x20000ac8, pass count of the next frame, detection threshold base 0x20000a1a (algorithms 5); selects no rows | 0xc0fc | 112 / 112 | **[C]** |
| `0xbd70` | `rom_row_cb` | ROM default row callback used when callback +0x10 is 0 | pointer at 0xc500 (default when 0x20000ac0 is 0) | 160 / 160 | **[C]** |
| `0xc0e0` | `dead_c0e0` | unreferenced | none | 0 / 0 | **[C]** |
| `0xc0fc` | `scan_passes` | main scan pass loop (IRQ3-chained lines, row callback) | 0xc2c8 | 88 / 200 | **[C]** |
| `0xc2c8` | `main_scan` | main scan entry | 0x02d8 via 0xdf90 | 24 / 224 | **[C]** |
| `0xc318` | `sec_helper_a` | secondary-scan helper (cfg[0x21] bit4 period hold) | 0xca68 | 12 / 32 | **[C]** |
| `0xc38c` | `sec_helper_b` | secondary-scan helper | 0xca68 | 36 / 36 | **[C]** |
| `0xc438` | `sec_helper_c` | secondary-scan helper | 0xca68 | 80 / 80 | **[C]** |
| `0xc572` | `sec_helper_d` | secondary-scan helper | 0xc698 | 20 / 20 | **[C]** |
| `0xc624` | `sec_helper_e` | secondary-scan helper | 0xc698 | 20 / 20 | **[C]** |
| `0xc698` | `sec_helper_f` | secondary-scan helper (writes 0x40001080/84) | 0xc860, 0xca68 | 24 / 44 | **[C]** |
| `0xc860` | `sec_helper_g` | secondary-scan helper | 0xca68 | 52 / 96 | **[C]** |
| `0xca68` | `secondary_scan` | secondary scan, only when cfg[0x21] != 0 | 0x02d8 via 0xdfa0 | 56 / 152 | **[C]** |
| `0xcb88` | `noise_listen` | noise listen: cfg[0x10] (8) conversions with the TX drive bits of 0x4000103c cleared (`0xcc0e-0xcc14`), per-column min / max into 0x20000688 / 0x20000698 for 0xb9d0; searches the listen gain 0x20000a24 on frame 1 (algorithms 3). Feeds no reference | 0x02d8 via 0xdf98 | 60 / 80 | **[C]** structure, **[I]** that it measures noise |
| `0xcdf4` | `unused_cdf4` | unused (veneer 0xdf70 not called); sets the recalibration flag | none | 20 / 20 | **[C]** |
| `0xcee8` | `baseline_drift` | reference drift by the accumulated largest positive / most negative difference; skipped while `quiet_frames` 0x20000a1d < 5 (0xcf00-0xcf04), i.e. during a detected touch, the five frames after it and any frame in which 0x068a zeroed `quiet_frames` (a node above 60), and while `drift_block` 0x20000a5c != 0 (0xcf06-0xcf0c) (algorithms 8) | 0x02d8 via 0xdf80 | 56 / 56 | **[C]** |
| `0xcfe4` | `irq3_line_done` | IRQ3 body: read results, mark line done, start next requested line | 0x0136 via 0xdf20 | 40 / 60 | **[C]** |
| `0xd0ba` | `ref_minus_raw` | reference minus raw, common mode, row selection, parity flip | 0x02d8 via 0xdf88 | 136 / 136 | **[C]** |
| `0xd49e` | `frame_period` | touched/idle tick period selection in 0x20000a1e | 0x02d8 via 0xdf58 | 20 / 20 | **[C]** |
| `0xd516` | `delay` | busy delay: n x 38 inner passes (about 233 cycles per n) | 0x0568, 0x068a, 0x09fc, 0x8000, 0x82be | 0 / 0 | **[C]** |
| `0xd53c` | `switch8` | Keil-style byte switch helper (table follows the bl) | none | ? / ? | **[C]** |

### Veneer table `0xdf18-0xdfef`

Each veneer is `push {r4,lr}; bl target; pop {r4,pc}` **[C]**. The application calls 22 of them and the targets of `0xdf30` and `0xdf78` directly.

| Veneer | Target | Target name | Called by the application from |
|---|---|---|---|
| `0xdf18` | `0x8c44` | `rom_i2c_slave` | not called |
| `0xdf20` | `0xcfe4` | `irq3_line_done` | 0x0136 (at 0x0144) |
| `0xdf28` | `0x8452` | `mode6_stream` | 0x03ba (at 0x03cc) |
| `0xdf30` | `0x8f4a` | `deep_sleep` | not called |
| `0xdf38` | `0x887a` | `publish_hook` | 0x0568 (at 0x0574) |
| `0xdf40` | `0x894c` | `report_build` | 0x0568 (at 0x0660) |
| `0xdf48` | `0x9378` | `gesture` | 0x096c (at 0x0986) |
| `0xdf50` | `0x9e9c` | `rom_tracker` | not called |
| `0xdf58` | `0xd49e` | `frame_period` | 0x02d8 (at 0x039e) |
| `0xdf60` | `0xb022` | `detect` | 0x02d8 (at 0x039a) |
| `0xdf68` | `0x9116` | `key_handler` | 0x02d8 (at 0x0394) |
| `0xdf70` | `0xcdf4` | `unused_cdf4` | not called |
| `0xdf78` | `0xd516` | `delay` | not called |
| `0xdf80` | `0xcee8` | `baseline_drift` | 0x02d8 (at 0x0390) |
| `0xdf88` | `0xd0ba` | `ref_minus_raw` | 0x02d8 (at 0x0352) |
| `0xdf90` | `0xc2c8` | `main_scan` | 0x02d8 (at 0x034a) |
| `0xdf98` | `0xcb88` | `noise_listen` | 0x02d8 (at 0x0342) |
| `0xdfa0` | `0xca68` | `secondary_scan` | 0x02d8 (at 0x0326) |
| `0xdfa8` | `0xb3d0` | `recal` | 0x02d8 (at 0x0314) |
| `0xdfb0` | `0xb6e6` | `prescan_setup` | 0x02d8 (at 0x0306) |
| `0xdfb8` | `0x8e12` | `frame_start` | 0x02d8 (at 0x02ee) |
| `0xdfc0` | `0x8fbc` | `nvic_init` | 0x01ce (at 0x0252) |
| `0xdfc8` | `0x8f8e` | `clock_afe_init` | 0x01ce (at 0x024a) |
| `0xdfd0` | `0x8d80` | `i2c_init` | 0x01ce (at 0x0246) |
| `0xdfd8` | `0xb4b4` | `timer_load` | 0x01ce (at 0x0242), 0x0d58 (at 0x0dea) |
| `0xdfe0` | `0x8e92` | `state_reset` | 0x01ce (at 0x023c) |
| `0xdfe8` | `0x8e2c` | `slots_init` | 0x01ce (at 0x0238) |

## I2C register map (application mode)

The only copy of this table; the slave handler that serves it is described in
[touch-firmware.md 8.2](touch-firmware.md#82-the-flash-handler-0x0d58-interrupt-driven). All windows work in every
mode (`D101` is not needed for the trailer rows) **[C]**.

| Register | Access | Base + index | Content |
|---|---|---|---|
| `0xD000-0xD03F` | R/W | `0x20000010 + (reg - 0xD000)` | touch report ([touch-firmware.md 8.4](touch-firmware.md#84-touch-report)); the host writes `0xAB` to `0xD000` to acknowledge **[C]** |
| `0xD040-0xD043` | R | same | frame counter `0x2000000c`, big endian; snapshot taken when the address `0xD040` is written **[C]** (`0x0dfc`); the vendor driver's ESD check reads `0xD040` 6 bytes every 1 s and resets the chip when the counter stops **[I]** |
| `0xD044-0xD045` | R | same | `0xA5 + b0 + b1 + b2 + b3` of that snapshot, 16 bit big endian **[C]** |
| `0xD046` | R | same | 2 after init, no other writer **[C]**; meaning G-I2C-7 **[U]** |
| `0xD047-0xD04A` | R | same | second frame counter `0x20000068`, little endian, updated at every frame end (`0x0470`) **[C]**; vendor names: `0xD047` "module id", `0xD049` "customer id" (old CST2xx driver) **[I]**; in this firmware `0xD049` (2 bytes) is bits 16-31 of the counter (`0x04d6`) **[C]** |
| `0xD04B` | R/W | same | proximity: 0 = off (init); the host writes non-zero to enable; the firmware writes `0x80` / `0x81` (`0x09fc`) **[C]** |
| `0xD04C` | R | same | `0xA8` (chip type, also in `0xD204`) **[C]**; vendor: gesture enable (`D0 4C 80`) / gesture id, read by the old driver as the chip type (168 = CST226SE) **[I]**; here no code reads `0x2000005c` (its only code writer is `app_init`, `0x022c`), so a host write has no effect **[C]** |
| `0xD04D-0xD050` | R/W | same | unused **[C]** |
| `0xD100-0xD120` | W | — | commands ([touch-firmware.md 9.1](touch-firmware.md#91-command-table)) |
| `0xD1F0-0xD213` | R | `0x1de0 + (reg - 0xD1F0)` | markers `0xD1F0-0xD1F3`, trailer `0xD1F4-0xD20F`, beyond the image `0xD210-0xD213` (flash `0x1e00-0x1e03`, G-MEM-3) **[C]** |
| `0xD220-0xD240` | R | `0x1dc0 + (reg - 0xD220)` | zero `0xD220-0xD233`, markers `0xD234-0xD240` **[C]** |
| anything else | R | — | `0xA5` (index set to the sentinel `0xffff`) **[C]** |

Rules **[C]** at event level (`0x0d58`, per event in touch-firmware.md 8.2, checked by `check_i2c.py`): the
register address is the first two bytes of a write, high byte first, and every write starts back on the base
`0x20000010`; one transaction transfers at most `0x51 - index` bytes from the base, after which reads return `0xA5`
and writes are dropped; the index persists between transactions (an address match resets only the byte count), and
a write of a single address byte leaves the index at that byte; one data byte after `0xD1xx` lands at `0x200000e1`,
after which the index is the sentinel (a read after `D1 xx dd` returns `0xA5`; a read after the bare command
returns one byte from `0x200000e1`, then `0xA5`); data bytes after `0xD1F0`/`0xD220` are stored to flash addresses
(effect G-I2C-6 **[U]**); the byte count is 8 bit, so the 257th byte of one write (the 255th data byte) is taken as
a new register high byte. On the bus **[I]** (G-I2C-9): a read without a new address continues where the last read
stopped if the peripheral raises no byte-request event for a byte the master does not take.

Mode-dependent polled protocols (no register address, the firmware polls the peripheral): modes 1/4/5 expect the
two bytes `0x80 0x01`, mode 6 expects `0x12 0x14` / `0x12 0x15` / `0x12 0x16`, then one read of the whole frame
([touch-firmware.md 9.2-9.3](touch-firmware.md#92-what-the-modes-do)) **[C]**. The vendor documents these as
register reads: raw or difference data "at `0x8001`" after `D10A` / `D10D`, mutual values as 2 bytes each (low
bytes first, then high bytes), and open/short test data "at `0x1215`" after `D119` **[I]** (`hyn_cst226se.c`
`cst226se_get_dbg_data`, `cst226se_get_test_result`, sources in touch-firmware.md); that matches the request bytes
and the low-then-high layout of the mode-5 dump here **[C]**.

Boot loader registers (`0xA000-0xA214`) exist only in boot mode: [touch-firmware.md section 10](touch-firmware.md#10-boot-loader-protocol-host-side).

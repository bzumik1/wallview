# CST226SE touch firmware: configuration area `0x1604-0x196f`

Every byte of the configuration area of the vendor image `0x03000001` (checksum `0x99630e41`), its readers in the
flash application and in the ROM, its meaning as far as the code shows it, the value in the image the development
panel runs (S, `snap-P.bin`, checksum `0x42098f28`), and every on-panel measurement of a change. The algorithms that
use these fields are specified in [touch-firmware-algorithms.md](touch-firmware-algorithms.md) (cited as "alg §n");
the experiment history is in [touch-controller.md](touch-controller.md); image format and checksum in
[touch-firmware.md](touch-firmware.md). The configuration proper is `0x1604-0x194f`; the Keil scatter table
`0x1950-0x196f` that follows it is listed in §1 for completeness.

Vendor data (Jakub's decision, 2026-12-01): the documented parameter values in this document are documentation, not
vendor code, and stay; binaries, region dumps and code are never committed. A new application builds its table from
these values or copies the block from the local vendor image at build time ([touch-firmware.md](touch-firmware.md)
§14.2).

Conventions: confidence **[C]** read from the instructions or measured; **[I]** inferred; **[U]** unknown. `cfg[n]` =
byte at `0x1604 + n`. Readers are given as function name and instruction address (ROM sites without `0x`); "(off)" marks code that does not run
with the vendor configuration (gated by `cfg[0x07]` = 0, `cfg[0x21]` = 0 or `cfg[0x22]` = 0), "(unused)" code that
nothing calls (ROM `bd70`, `9742`, `9a30`, `9e9c`, `cdf4`, `b4d8`; flash `0x0b1e`, `0x0c32`), "(stream)" the
debug/streaming mode 6 path `0x8452` and its helpers `0x8000`, `0x80c6`, `0x82be`, `0x83f6`, `0x86aa`.

Function names are those of [`tools/touchfw/re/symbols.tsv`](../tools/touchfw/re/symbols.tsv), the one name set of
all touch documents. The readers named in this document [C, symbols.tsv]: flash `cb_afe_loader` `0x0180`,
`frame_loop` `0x02d8`, `frame_wait` `0x0470`, `publish` `0x0568`, `int_pin_init` `0x0918`, `gesture_post` `0x096c`,
`proximity` `0x09fc`, `cb_edge` `0x0aa8`, `i2c_slave` `0x0d58`, `cb_row` `0x0e94`, `trk_smooth_post` flash `0x1086`,
`trk_rule` `0x1222`, `tracker` `0x12e0`, `irq2_gpio_wake` `0x011a`; ROM `point_encode` `0x88ce`, `report_build`
`0x894c`, `d1xx_dispatch` `0x8a28`, `i2c_init` `0x8d80`, `slots_init` `0x8e2c`, `state_reset` `0x8e92`,
`gesture_helper_a/b/c` `0x915c` / `0x91e8` / `0x929e`, `gesture` `0x9378`, `smooth` `0x95a4`, `trk_update`
`0x98ac`, `ref2_update` `0x9fb0`, `drop_weak_cands` `0xa14c`, `centroid` `0xa344`, `local_max` `0xad54`,
`detect_core` `0xae7c`, `detect` `0xb022`, `cal_node_sar` `0xb0a0`, `cal_nodes` `0xb1ac`, `cal_line_minmax`
`0xb236`, `cal_line_gain` `0xb2bc`, `recal` `0xb3d0`, `rx_pins_mode` `0xb524`, `rx_comp_load` `0xb660`,
`prescan_setup` `0xb6e6`, `pin_mode` `0xb75a`, `rx_read` `0xb81a`, `noise_classify` `0xb9d0`, `scan_passes`
`0xc0fc`, `main_scan` `0xc2c8`, `noise_listen` `0xcb88`, `baseline_drift` `0xcee8`, `irq3_line_done` `0xcfe4`,
`ref_minus_raw` `0xd0ba`, `frame_period` `0xd49e`; `trk_assign` `0x9ad0` and `trk_cost` `0x9cb4`. "`cal_*`"
stands for the four calibration functions.

How readers were found: the ROM reaches the table only through the pointer at `0x20000ae8` (`[0x20000ab0 + 0x38]`);
the flash reads it the same way. A data-flow pass over both disassemblies (registers and stack slots, per function,
with loop widening) found every load whose address is the pointer plus a constant [C]; reproduce it with
`tools/touchfw/re/cstre.py cfg` (constant-propagation readers per byte, [README](../tools/touchfw/re/README.md)),
which also lists array walks as `(+index)`. Indexed reads inside a walked table (for example `cfg[0x33]` in the
table from `cfg[0x32]`) are not resolved by it and were added by hand from the listings, as given in the rows. "No reader found" means neither method found one; an indexed read through a computed offset could
still exist [I].

## 1. Layout

| Range | Size | Content | Readers |
|---|---|---|---|
| `0x1604-0x16cb` | 200 | main table `cfg[0x00..0xc7]` (§2) | everywhere |
| `0x16cc-0x172b` | 24 × u32 | TX pin register pointers (§3.1) | `pin_mode b75a` (`sel` = 1) |
| `0x172c-0x1753` | 10 × u32 | RX pin register pointers (§3.2) | `rx_pins_mode b524`, `pin_mode b75a` |
| `0x1754-0x177b` | 10 × u32 | RX channel register pointers (§3.3) | `rx_comp_load b660`, `rx_read b81a`, (stream) `0x811a` |
| `0x177c-0x178b` | 4 × u32 | alternate (key) pin pointers `cfg_key_pin_ptrs` (§3.4) | `b524`, `b75a` with `0x20000a21` = 1 (off); not read in mode 6 |
| `0x178c-0x17fb` | 28 × u32 | alternate (key) channel pointers `cfg_key_result_ptrs` (§3.4) | `b660`, `b81a` with `0x20000a21` = 1 (off); `ca68` (off); (stream) entries 4-16 only, frame types `0xCD`, `0xEF` |
| `0x17fc-0x17ff` | u32 | gesture enable mask `0x8000ffff` (§3.5) | `gesture_post 0x0980`, `0x09d8` |
| `0x1800-0x1803` | 4 | zero (`cfg + 0x1fc..0x1ff`) [C, byte read] | no reader found (`cstre.py xref 0x1800`), G-CFG-1 |
| `0x1804-0x1823` | 32 | Y linearity table, s8 × 13 used (§3.6) | `centroid` via `0x20000a98` |
| `0x1824-0x1835` | 18 | X linearity table, s8 × 8 used (§3.6) | `centroid` via `0x20000a9c` |
| `0x1836-0x1847` | 18 | 9 × (dx, dy) direction table (§3.7) | `gesture_helper_c` `929e` via `0x20000a8c` |
| `0x1848-0x1923` | 220 | gesture templates (§3.7) | `gesture_helper_b` `91e8` via `0x20000a90` |
| `0x1924-0x194f` | 44 | 4 × (dx, dy) and a class table (§3.7) | `gesture_helper_a` `915c` via `0x20000a94` |
| `0x1950-0x196f` | 32 | scatter-load table, two 16-byte rows (the second ends with its handler `0xb4` at `0x196c`) | never executed (touch-firmware.md §3.3) |

Init `app_init` `0x01ce` stores the pointers: `0x20000ae8` = `0x1604`, `0x20000a8c` = `0x1836`, `0x20000a90` = `0x1848`,
`0x20000a94` = `0x1924`, `0x20000a98` = `0x1804`, `0x20000a9c` = `0x1824` [C, `0x01d0-0x01ec`]. (The 32-bit word at
`0x20000a90` holds `0x1848`; `0x20000a90` is also used as a base address for the bytes after it.)

## 2. Main table `cfg[0x00..0xc7]` (`0x1604-0x16cb`)

S differs from the vendor image in this table only at `cfg[0xae]` (64 → 0) and `cfg[0xb2]` (-12 → -40) [C, byte
diff]. "Measured" cites touch-controller.md (TC), the PR #24 reviews (R1 = config review 2026-11-29, R2-R4 = reviews
2-4) and the series manifest `tools/perf/captures/touchfw-sweep-2026-11-29/manifest.tsv` (PR #24).

Open items in [touch-firmware-gaps.md](touch-firmware-gaps.md), cited per row where they apply: meaning of
bytes without a live or known reader G-CFG-1; physical meaning of every AFE value G-AFE-1; safe ranges beyond one
panel and one finger G-CFG-3 (every "never changed" row is untested on hardware); gesture recogniser fields G-TRK-4.
The gesture recogniser `gesture` (`0x9378`) never runs in this firmware: `gesture_post` (`0x096c`) calls it only while
`gesture_state` `0x20000a71` ≠ 0, and nothing sets that byte (alg §15) [C]. Every field marked "gesture recogniser"
below therefore has no effect with this flash application.

### 2.1 Thresholds, geometry and noise (`0x00-0x31`)

| cfg | File | Type | Vendor | S | Readers | Meaning | Measured / safe range |
|---|---|---|---|---|---|---|---|
| `0x00` | `0x1604` | u8 | 37 | 37 | `state_reset 8f22`, `noise_classify b9d8`, `ref_minus_raw d0da` (`2 × cfg[0x00]` = 74), `ref_minus_raw d290`, `centroid a378` (`>> 2`) | detection threshold base (`0x20000a1a = cfg[0x00] + cfg[0x01] × (level-1)`, capped 46 + negative nodes/2, ≤ 80); forced-row threshold (`d ≥ 37`); non-touch limit of the row common mode (`d < 74`); region-walk limit (`d > 9`) (alg §5, §6, §11) [C] | never changed |
| `0x01` | `0x1605` | u8 | 12 | 12 | `cb_row 0ec2` (`2×`: marking `d ≥ 24`), `ref_minus_raw d1ac` (`/2`: activity and forced-row gate `d > 6`), `noise_classify bd5c` (threshold step per noise level), `baseline_drift cf0e` (`2×`: drift limit 24, absorb 12), `centroid a854` (**centroid inclusion `d ≥ 12`**), (unused) `bd96` | five roles (alg §4, §5, §6, §8, §11) [C] | 16, 20, 24: one run each on A (series 2), no gain, no snaps or extra lifts; 32 (H, with F) +10 % moving, +23 % rest, 1.5-3× false lifts; 40 no snaps; 48/64/127 faster but 0.59× snaps (R1 1.4, TC series 2-4), explained by the centroid role (alg §11). Above 12 untested on F, P and S (`try-P-01-24` was never flashed, §4); never above `cfg[0x00]` (37) (G-CFG-3) |
| `0x02` | `0x1606` | u8 | 40 | 40 | `90ce` (touch-key path, off) | touch-key handler only [C] | never changed |
| `0x03` | `0x1607` | u8 | 13 | 13 | `recal b418`, `baseline_drift cef4`, `ref_minus_raw d0ca`, `ref2_update 9fba`, `d1xx_dispatch 8b2a`, (stream) ×5, (unused) `0b2c` | rows of the map [C] | geometry, do not change |
| `0x04` | `0x1608` | u8 | 8 | 8 | `cb_row 0ea0`, `scan_passes`, `rx_comp_load`, `rx_read`, `noise_listen`, `noise_classify`, `ref_minus_raw`, `baseline_drift`, `cal_*`, `drop_weak_cands`, `d1xx_dispatch`, (stream) … (41 sites) | columns per row (stride of every per-node array) [C] | geometry |
| `0x05` | `0x1609` | u8 | 8 | 8 | `centroid a354`, `local_max ad64`, `detect_core ae8a` | columns for detection [C] | geometry |
| `0x06` | `0x160a` | u8 | 13 | 13 | `cb_row 0ea2` (last row = `cfg[0x06]-1`), `scan_passes c104`, `irq3_line_done cff6`, `cal_*`, `centroid`, `local_max`, `detect_core`, (off/unused) | rows for scanning and detection [C] | geometry |
| `0x07` | `0x160b` | u8 | 0 | 0 | `0x09fc` at `0a14`, touch keys `911c`, `main_scan c2e0`, `recal b434`, `ref_minus_raw d144`, `b524`, `b660`, `b75a`, `b81a`, `b0a0`, `b236`, `b2bc`, `b8ec`, `d1xx_dispatch`, (stream) (25 sites) | number of alternate channels; 0 disables the alternate scan, its calibration and the touch-key handler `0x9116`; also selects 34 / 26 nodes in `0x09fc` [C]; "touch keys" (self-capacitance buttons) is [I] | never changed |
| `0x08` | `0x160c` | u8 | 2 | 2 | `centroid abb6` | amplitude = `Σd >> cfg[0x08]` (report byte 4) [C] | never changed |
| `0x09` | `0x160d` | u8 | 2 | 2 | `irq2_gpio_wake 0x0124`, `0x012a` | bit mask the IRQ2 handler clears in `0x40001006` and writes to `0x40001009` [C use]; the only sleep path arms GPIO bit 0 with a literal instead (`0x0498 movs r0,#0; bl 0x8f4a`, mask `1 << 0` in `0x8f58-0x8f86`), so the handler clears a different bit from the one armed [C]; its role [U] (G-PWR-1) | never changed |
| `0x0a` | `0x160e` | u8 | 64 | 64 | `prescan_setup b716` (`0x4000103d = cfg[0x0a] \| 2`), (off) `caa4`, (stream) `864e` | AFE setting [C use, U meaning] | never changed |
| `0x0b` | `0x160f` | u8 | 6 | 6 | `tracker 1316`, `13f2`, `trk_smooth_post 1090`, `gesture_post 09c2`, `trk_update 98cc`, `trk_assign 9ae2`, `trk_cost 9cc6`, `point_encode 88d4`, `report_build 8988`, `8994`, `slots_init 8e5c`, `8e7c`, `detect_core afde`, (unused) | number of track slots and maximum candidates per frame [C] | never changed |
| `0x0c` | `0x1610` | u8 | 0 | 0 | `centroid aa24`, `detect_core afb0`, (off) `a278`, `a2ce` | with `cfg[0x22]`: large-object and region-mode variants (bit 7 + bits 1-6) [C], inactive at 0 | never changed |
| `0x0d` | `0x1611` | u8 | 0 | 0 | `centroid aa84`, (off) `a28a`, `ac5c` | selects the `+2` large-object limit when `0x20000a2e < cfg[0x0d]` (needs `cfg[0x22]` ≥ 2) [C] | never changed |
| `0x0e` | `0x1612` | u8 | 1 | 1 | `irq3_line_done d028`, `cal_node_sar b128`, `cal_line_minmax b26c`, (off) `b94e` | right shift of the row conversion result; bit 7 = no 255 clamp [C] | never changed. A change rescales every threshold |
| `0x0f` | `0x1613` | u8 | 1 | 1 | `noise_listen cc66`, `cdc2` | right shift of the listen result [C] | never changed |
| `0x10` | `0x1614` | u8 | 8 | 8 | `noise_listen cb92` | listen conversions per frame (peak-to-peak window) [C] | never changed. Each costs a short conversion per frame [I] |
| `0x11` | `0x1615` | u8 | 8 | 8 | `noise_classify b9dc` | noise threshold: column noisy at smoothed p-p ≥ 8 → 6 passes next frame [C] | never changed. Candidate lever for the extra pass (alg §20; G-SIG-3) |
| `0x12` | `0x1616` | u8 | 16 | 16 | `noise_classify b9de` | noise levels: ≥ (16+8)/2 = 12 level 3, ≥ 16 level 4, ≥ 32 level 5 [C] | never changed |
| `0x13` | `0x1617` | u8 | `0x85` | `0x85` | `noise_listen cb96` (bit 7 enables the listen), `noise_classify bd1a` (bit 2: no `level_class` decrement), (unused) `bed0` (bit 0) | flags [C] | never changed. Clearing bit 7 disables the listen and the extra pass [C], with unknown noise cost |
| `0x14`-`0x16` | `0x1618` | u8 | 29, 14, 7 | same | (unused) `bee6`, `beea`, `beee` | used only by the ROM default row callback `bd70`, which the flash replaces [C] | no live reader |
| `0x17` | `0x161b` | u8 | 3 | 3 | `gesture 94d0` | gesture recogniser [C] | — |
| `0x18` | `0x161c` | u8 | 10 | 10 | `centroid a9bc` | walked-node count from which visited nodes get flag `0xc0` instead of `0x40`; a later peak whose walk meets a `0xc0` node within two steps is absorbed (alg §11) [C] | never changed |
| `0x19` | `0x161d` | u8 | 30 | 30 | `centroid aa8a`, `aa92` | large object: `n ≥ cfg[0x19] - 2` (28) accumulated nodes → no touch this frame [C] | never changed. ROM-side palm rejection |
| `0x1a` | `0x161e` | u8 | 100 | 100 | `centroid a6e4` | valley threshold of the centroid's phase 2 (`p` = 1): a cross-section profile that has fallen and then rises by more than `cfg[0x1a]` cuts the region there and marks a wall (alg §11) [C] | never changed |
| `0x1b` | `0x161f` | u8 | 40 | 40 | `trk_rule 12a4`, (unused) `9aaa` | speed limit `\|v\|₁ ≤ 40` in the far-candidate rule [C] | never changed |
| `0x1c` | `0x1620` | u8 | 150 | 150 | `trk_rule 1228` (and the S hook uses it in r4), (unused) `9a8e` | continuation distance: L1 < 150 always continues; 300 / 600 / 1200 in the far cases (alg §12.3) [C] | never changed |
| `0x1d` | `0x1621` | u8 | 30 | 30 | `trk_update 9962` | clears the "at touch-down" flag after 30 units (L1) of movement [C] | never changed |
| `0x1e` | `0x1622` | u8 | 8 | 8 | `gesture 94ae` | gesture recogniser [C] | — |
| `0x1f` | `0x1623` | u8 | 2 | 2 | `gesture_helper_c 92ca`, `92d4` | gesture recogniser [C] | — |
| `0x20` | `0x1624` | u8 | 22 | 22 | `gesture_helper_b 9218`, `9284` | gesture recogniser [C] | — |
| `0x21` | `0x1625` | u8 | 0 | 0 | `frame_loop 0320` (≠ 0: run `ca68`), `0x032e` (high nibble: skip processing in frames whose period ≠ `cfg[0x6b]`), (off) `ac88`, `ad1a`, `c320`, (unused) `ce0a` | secondary scan enable [C] | never changed |
| `0x22` | `0x1626` | u8 | 0 | 0 | `detect b050`, `b076`, `ref_minus_raw d244` (≥ 2), `d3e2` (≥ 2), (off) `a260`, `a2c2`, `ac02` | enables the negative-blob ("water") logic `a23e`, the finger gate `abf0`, the second reference and the second detection pass [C]; "water" is [I] | never changed |
| `0x23` | `0x1627` | u8 | 0 | 0 | (off) `c87e`, `cb1a` | secondary scan only [C] | — |
| `0x24`, `0x25` | `0x1628` | u8 | 16, 6 | same | (off) `cac8`, `caca` | secondary scan only [C] | — |
| `0x26` | `0x162a` | u8 | 2 | 2 | `frame_loop 036e`, `0384`, `frame_wait 04aa`, `publish 05de-0680`, `int_pin_init 0928-0962`, `proximity 0a84`, `0a9e`, `i2c_slave 0d4c`, (stream) | INT pin bit in port `0x40001000` [C] | hardware, do not change |
| `0x27` | `0x162b` | u8 | 0 | 0 | `point_encode 88e6` | 1 = swap X and Y in the report [C] | — |
| `0x28` | `0x162c` | u8 | 6 | 6 | `publish 059a`, (off, touch keys) `9098` | report gate with the touch-key flag `0x20000a60` bit 7; inactive while `cfg[0x07]` = 0 [C] | never changed. No effect possible with `cfg[0x07]` = 0 [C] |
| `0x29` | `0x162d` | u8 | 4 | 4 | (off) `903c`, `9080` | touch-key handler only [C] | — |
| `0x2a` | `0x162e` | u8 | 20 | 20 | `cal_line_gain b334` | calibration: minimum raw of a row in phase 1 [C] | never changed |
| `0x2b` | `0x162f` | u8 | 20 | 20 | `cal_line_gain b38c` | calibration: row maximum target = `cfg16(0xa4) - cfg[0x2b]` = 160 [C] | never changed |
| `0x2c` | `0x1630` | u8 | 10 | 10 | `detect_core aeb4`, `afaa`, `centroid a538`, `noise_classify bcfc`, `ref2_update a032`, (off/unused) | limit compared with `0x20000a5d` (written only by the off path `a23e`) [C]; no effect while `cfg[0x22]` = 0 | — |
| `0x2d` | `0x1631` | u8 | 5 | 5 | `trk_update 99f0` (hold = `0x80 + cfg[0x2d]`), `trk_rule 1290`, (unused) `9a9c` | **track hold**: a track survives `cfg[0x2d] - 2` missed frames and dies on the next; a single touch is silent on missed frames 1 … `cfg[0x2d] - 3`, reported pressed at the extrapolated position on missed frame `cfg[0x2d] - 2` and with event 0 on the death frame; also a rule term (alg §12.4-12.5) [C, emulation] | never changed. Candidate lever against false lifts (alg §20 item 4; G-TRK-2) |
| `0x2e` | `0x1632` | u8 | 40 | 40 | (off) `ca68 c3ee` | secondary scan only [C] | not a touch threshold (corrects R1 §2) |
| `0x2f` | `0x1633` | u8 | 30 | 30 | `ref_minus_raw d188` | column mask `0x20000a58` (`d > 30`); the mask's only reader is the unused `cdf4` [C] | proposed by R2 as a release threshold ("series T", deferred): changing it has no effect on detection or release [C] (G-SIG-2) |
| `0x30` | `0x1634` | u8 | 60 | 60 | (unused) `cdf4 ceaa`, `ced0` | no live reader [C] | — |
| `0x31` | `0x1635` | u8 | 100 | 100 | (off) `ca68 ca20`, `ca30` | secondary scan only [C] | — |

### 2.2 Pin masks (`0x32-0x57`)

| cfg | File | Type | Vendor = S | Readers | Meaning |
|---|---|---|---|---|---|
| `0x32-0x49` | `0x1636-0x164d` | u8 × 24 | 2,4,8,1,2,4,8,1,4,8,1,2,4, then 11 × 1 | `pin_mode b75a` (`sel` = 1, indexed by row), (off) `ca68 c5b0…` | bit mask of TX row `i` in the port register given by pointer `i` of `0x16cc` [C]; entries 13-23 unused with 13 rows |
| `0x4a-0x53` | `0x164e-0x1657` | u8 × 10 | 2,4,8,1,2,4,8,1,1,1 | `rx_pins_mode b524` (default branch), `pin_mode b75a` (`sel` ≠ 1) | bit mask of RX column `i` for the pointers of `0x172c` [C]; entries 8, 9 unused |
| `0x54-0x57` | `0x1658-0x165b` | u8 × 4 | 1,1,1,1 | `b524` / `b75a` with `0x20000a21` = 1 (off) | masks of the alternate pins (`0x177c`) [C] |

### 2.3 Signed offsets and I²C (`0x58-0x63`)

| cfg | File | Type | Vendor | S | Readers | Meaning | Measured |
|---|---|---|---|---|---|---|---|
| `0x58` | `0x165c` | s8 | -40 | -40 | (off) `ca68 c3d6` | secondary scan only [C] | — |
| `0x59` | `0x165d` | s8 | -30 | -30 | `ref_minus_raw d18e` | negative column mask `0x20000a54` (`d < -30`; reader only `cdf4`, unused) and the negative-node count when `cfg[0x22]` ≥ 2 [C] | — |
| `0x5a` | `0x165e` | s8 | -10 | -10 | `detect_core aec4` | argument of the finger gate `abf0` (off) [C] | — |
| `0x5b`, `0x5c` | `0x165f` | s8 | 10, -10 | same | `cb_edge 0ad8`, `0ad2`; passed zero-extended as r0 at `centroid ab24`, `ab38` (the selected byte of `0x5b-0x5e`), ignored by the flash callback | X edge offsets (first, last column), in 1/256 cell [C]. The ROM default callback `rom_edge_default` (`0xa2f6`, used when slot `0x20000abc` is 0) adds the passed byte unsigned, so -10 becomes +246 and far-edge positions pin to the cell edge (alg §11) [C] | never changed |
| `0x5d`, `0x5e` | `0x1661` | s8 | 10, -10 | same | `cb_edge 0ac8`, `0ac2`; passed as r0 like `0x5b` | Y edge offsets (first, last row) [C]; same unsigned problem with the ROM default (alg §11) | never changed |
| `0x5f` | `0x1663` | u8 | 0 | 0 | no reader found (G-CFG-1) | — | — |
| `0x60`-`0x62` | `0x1664` | u8 | 1, 0, 1 | same | `i2c_init 8d96`, `8dc4`, `8dc2` | `cfg[0x60]`: pad setting ORed into bits 4-7 of `0x40000028` (0 → `0xe0`, 2 → `0x10`, else `0x30`; `0x8d96-0x8dba`); `cfg[0x61]`, `cfg[0x62]`: GPIO bit numbers of the two I²C pins, `0x40002048 = cfg[0x62] << 4 \| cfg[0x61]` (`0x8dc2-0x8dce`), both bits set in `0x40001001-0x40001004` and cleared in `0x40001005` (`0x8dd0-0x8df8`) [C]; meaning of the pad bits [I] (G-I2C-5; touch-firmware.md §8.1) | hardware, do not change |
| `0x63` | `0x1667` | u8 | 2 | 2 | no reader found (G-CFG-1) | — | — |

### 2.4 Analog front end and frame timing (`0x64-0x86`)

| cfg | File | Type | Vendor | S | Readers | Meaning | Measured / safe range |
|---|---|---|---|---|---|---|---|
| `0x64` | `0x1668` | u8 | 6 | 6 | `cb_afe_loader 01b6`, (unused) `b50c` | low byte of `0x40001088` for every conversion [C] | 3 / 12 (series 5, no finger): idle 12 ms, 0 interrupts. Shows only that the scan stayed below the idle period (R1 1.1) |
| `0x65` | `0x1669` | u8 | 4 | 4 | `cb_afe_loader 0192`, (unused) `b4ea` | low byte of `0x4000108a` [C] | 2 / 8 (series 5): as `0x64` |
| `0x66` | `0x166a` | u8 | 20 | 20 | `cb_afe_loader 01b4`, (unused) `b50a` | high byte of `0x40001088` **until the first row conversion**, which replaces it with `cfg[0x6f+row]`; reaches only the single conversion of `b6e6` [C] | 10 (2026-11-27), 10/15/30 (series 1): no effect on q or rate (R1 1.1); explained by the code |
| `0x67` | `0x166b` | u8 | 10 | 10 | `cb_afe_loader 01c0`, (unused) `b516` | low byte of `0x4000106e`; also start and limit of the listen-gain search (alg §3) [C] | 5 / 15 (series 5): as `0x64` |
| `0x68` | `0x166c` | u8 | 12 | 12 | `cb_afe_loader 01be`, (unused) `b514` | high byte of `0x4000106e` outside the listen [C] | 6 / 18 (series 5): as `0x64` |
| `0x69` | `0x166d` | u8 | 0 | 0 | `prescan_setup b70c` (`0x4000106c = cfg[0x69] \| 0x2b`), (off) `ca9e` | [C use] | never changed |
| `0x6a` | `0x166e` | u8 | 12 | 12 | `frame_period d4d2`, `d502`, `gesture_post 0994`, (off) | idle frame period in timer units [C] (12.07 ms measured, R1 1.1; 12.05 ms flat with and without `D1 06` in the read-only session of 2026-12-01, issue #7 comment 7309893428) | never changed |
| `0x6b` | `0x166f` | u8 | 9 | 9 | `frame_period d4d8`, `d4f6`, `state_reset 8f16`, `frame_loop 033c`, (off) | touched frame period [C]; held for `cfg[0x8c]` frames after the last touch (the 110/s free run, alg §17) [I strong] | never changed. Shortening also shortens the watchdog window (touch-firmware.md §7) |
| `0x6c`, `0x6d` | `0x1670` | u8 | 1, 2 | same | no reader found (G-CFG-1) | — | — |
| `0x6e` | `0x1672` | u8 | 2 | 2 | (off) `c6b4`, `cada` | secondary scan only [C] | — |
| `0x6f-0x86` | `0x1673-0x168a` | u8 × 24 | all 20 | same | `rx_comp_load b6a0` (indexed by row) | high byte of `0x40001088` for row `i` (rows 0-12 used; row 0 also for the listen) [C] | never changed |

### 2.5 Gesture, timing and tracking (`0x87-0x9f`)

| cfg | File | Type | Vendor | S | Readers | Meaning | Measured |
|---|---|---|---|---|---|---|---|
| `0x87`-`0x89` | `0x168b` | u8 | 60, 60, 80 | same | `gesture 93ec`, `9526`, `9416`, `9556` | gesture recogniser [C]; not frame periods (corrects R1's guess) | — |
| `0x8a` | `0x168e` | u8 | 0 | 0 | `gesture_helper_a 918e…91dc`, `gesture 957a` | gesture recogniser [C] | — |
| `0x8b` | `0x168f` | s8 | 20 | 20 | `detect_core aebc` | finger-gate argument when `0x20000a5d ≥ cfg[0x2c]` (off) [C] | — |
| `0x8c` | `0x1690` | u8 | 200 | 200 | `frame_period d4f0`, `detect_core afee` | idle frames before the idle period; `cfg[0x8c] - 1` set on large-object rejection [C] | never changed |
| `0x8d` | `0x1691` | u8 | 20 | 20 | `trk_rule 12ac`, `12c0`, (unused) `9ab4` | age and no-candidate-frame limit in the far-candidate rule [C] | never changed |
| `0x8e` | `0x1692` | u8 | 0 | 0 | `noise_listen cb9e` (≠ 0 disables the listen), (stream) `8074`, `80d0`, (off) `c654` | [C] | never changed |
| `0x8f` | `0x1693` | u8 | 1 | 1 | no reader found (G-CFG-1) | — | — |
| `0x90` | `0x1694` | u8 | 132 | 132 | (stream) `831c`, `84a2`, `84b8` | streaming mode only [C]. R1 read `0x90-0x91` as u16 900; `0x91` is a separate byte | — |
| `0x91` | `0x1695` | u8 | 3 | 3 | `trk_update 99c6` | dead band after the first move = `cfg16(0xae) >> cfg[0x91]` (64 → 8) [C] | never changed |
| `0x92`, `0x93` | `0x1696` | u8 | 2, 2 | same | (off) `cab6`, `cab4` | secondary scan only [C] | — |
| `0x94` | `0x1698` | u8 | 90 | 90 | no reader found (G-CFG-1) | — | — |
| `0x95` | `0x1699` | u8 | 0 | 0 | `gesture 938a` | gesture recogniser [C] | — |
| `0x96` | `0x169a` | u8 | 90 (`0x5a`) | same | `i2c_init 8e08` | I²C slave address: `0x40002000 = cfg[0x96] \| 0x80` (`0x8e08-0x8e0e`; touch-firmware.md §8.1) [C] | hardware, do not change |
| `0x97` | `0x169b` | u8 | 1 | 1 | `smooth 96f8` | ≠ 0: pull the output 1 unit toward the raw position when 3 or more away [C] | never changed |
| `0x98` | `0x169c` | u8 | 2 | 2 | `cb_row 0fcc`, (unused) `c046` | in-frame filter of re-converted rows: 0 none (last conversion wins), 1 median of three, 2 weighted average (alg §4) [C] | 0: rest spread p50 6 vs 3 (series 1), within rate spread; 1: within rate spread (series 1, B/C/D). Safe: 0-2 |
| `0x99` | `0x169d` | u8 | 6 | 6 | `scan_passes c15c` | passes per frame with noise; `cfg[0x99] >> 1` (min 2) without (alg §2.3) [C] | never changed. Candidate rate lever (alg §20 item 5; G-SIG-8) |
| `0x9a` | `0x169e` | u8 | 1 | 1 | `ref_minus_raw d30c` | enables the ROM row common-mode correction [C] | never changed |
| `0x9b` | `0x169f` | u8 | 1 | 1 | `detect_core afc4` | centroid mode `p` when no level-3 noise: 1 = valley tests and the single-node exception, 0 = plain walk, 2 = 3 × 3 box only (alg §11) [C] | never changed |
| `0x9c` | `0x16a0` | u8 | 0 | 0 | `cb_afe_loader 018c` (high byte of `0x4000108a`; ≠ 0 also `0x40001082` = `0x122`), (unused) `b4e4`, (off) `cae0` | [C use] | 1 (series 5): 24 interrupts in 10 s without a finger; series stopped. Unsafe (cause G-AFE-7) |
| `0x9d-0x9f` | `0x16a1` | u8 | 0 | 0 | no reader found (G-CFG-1) | — | — |

### 2.6 16-bit and 32-bit fields (`0xa0-0xc7`)

| cfg | File | Type | Vendor | S | Readers | Meaning | Measured / safe range |
|---|---|---|---|---|---|---|---|
| `0xa0` | `0x16a4` | u16 | 480 | 480 | `centroid ab6a`, `smooth 962c`, `9636`, `trk_smooth_post 11f4`, `11fa`, (unused) | X maximum (clamp) [C] | geometry |
| `0xa2` | `0x16a6` | u16 | 480 | 480 | `centroid ab8a`, `smooth 9648`, `9652`, `trk_smooth_post 120e`, `1214`, (unused) | Y maximum [C] | geometry |
| `0xa4` | `0x16a8` | u16 | 180 | 180 | `cal_node_sar b0b4`, `cal_line_gain b388`, (stream) `8644` | calibration target raw level per node (180-204 after fine tuning) [C] | never changed |
| `0xa6` | `0x16aa` | u16 | 8 | 8 | `noise_listen cc2e` | listen-gain target [C] | never changed |
| `0xa8` | `0x16ac` | u16 | 400 | 400 | (off) `c924`, `ca12` | secondary scan only [C] | — |
| `0xaa` | `0x16ae` | u16 | 257 (`01 01`) | same | (off) `cac0` | secondary scan only [C] | — |
| `0xac` | `0x16b0` | u16 | 160 | 160 | `smooth 95b2` | smoothing scale `D` (alg §13) [C] | never changed |
| `0xae` | `0x16b2` | u16 | 64 | **0** | `trk_update 9914` (initial band, stored as u8), `99c2` (band after the first move, `>> cfg[0x91]`), `trk_smooth_post 10fc` (`>> 2`, on the third missed frame only), (unused) `97b6` | movement dead band (alg §12.4, §14) [C] | 64/32/16/0 ([TC 2026-11-29: movement dead band](touch-controller.md#2026-11-29-movement-dead-band-cfg0xae)): holds > 300 ms per 100 moves 8.8 / 1.6 / 0.6 / 0.5; resting finger moves within 6 × 3 units at 0; no reports without a finger at any value. Safe: 0-64 |
| `0xb0` | `0x16b4` | s16 | 0 | 0 | (off) `aca6` | finger gate only [C] | — |
| `0xb2` | `0x16b6` | s16 | -12 | **-40** | `cb_row 0eca` (mark when `d ≤ cfg[0xb2]`), `ref_minus_raw d1b4` (`/2`: activity gate and negative-node count that raises the detection threshold), (unused) `bd9e` | negative marking threshold [C] | -24 (E) slightly faster; -40 (F) +16 % moving, +21 % rest, no side effect found; -128 (G) no faster than -40, more rest jitter (TC series 6, R2). Wet finger, palm and calibration with a finger on the glass untested |
| `0xb4` | `0x16b8` | u16 | 339 | 339 | `cb_afe_loader 01b0` (`0x40001086`), `recal b472`, `main_scan c2fc` (restores it after the alternate scan), (stream) `81a4`, `81f8`, (unused) `b506` | conversion setting; sets the conversion time q steeply [C use, measured] | 170: insensitive, `info` read `d204 = 01 00 00 00` (trailer unchanged) and needed `recover`; 420: about 25 ms frames; 320: comb period 3.50 ms (G-TIME-6), controller resets (counter stepped back 23); 360: q 1.98 ms, 15 frames/s (TC 2026-11-27, series 1, R1 1.5, R3 1.3). Unsafe: never more than ± 2 per step (G-TIME-5, G-TIME-6) |
| `0xb6` | `0x16ba` | u16 | 259 (`03 01`) | same | `recal b43e`, `main_scan c2ea` (alternate scan, off), (stream) `8168`, `81d8` | `0x40001086` for the alternate channels [C] | — |
| `0xb8-0xbf` | `0x16bc` | 8 × u8 | 0 | 0 | no reader found (G-CFG-1) | — | — |
| `0xc0` | `0x16c4` | u32 | 15360 (`0x3c00`) | same | `centroid aaca` | X scale: pixel = (Q8 column + offset) × 15360 >> 16, 60 units per column [C] | geometry. R1 named the byte `0x16c5` (`0x3c` = 60) a possible idle period and proposed 60 → 50: it is the high byte of this scale; do not run that test |
| `0xc4` | `0x16c8` | u32 | 9452 (`0x24ec`) | same | `centroid aae8` | Y scale, 36.92 units per row [C] | geometry |


### 2.7 All reader sites of the fields read in many places

Flash addresses below `0x2000`, ROM above `0x8000` [C, data-flow pass]:

- `cfg[0x03]`: `0x0b2c`, `0x80e4`, `0x83fc`, `0x84ec`, `0x86bc`, `0x8784`, `0x881a`, `0x8b2a`, `0x9fba`, `0xb418`, `0xcef4`, `0xd0ca`
- `cfg[0x04]`: `0x0b28`, `0x0ea0`, `0x80e0`, `0x82ca`, `0x83fe`, `0x84ea`, `0x86be`, `0x8772`, `0x8798`, `0x87aa`, `0x8818`, `0x8830`, `0x8842`, `0x8b2c`, `0x90d0`, `0x9fbe`, `0xa160`, `0xb0b0`, `0xb244`, `0xb2ca`, `0xb2fa`, `0xb35a`, `0xb534`, `0xb674`, `0xb826`, `0xb8f6`, `0xb9e2`, `0xba0a`, `0xba1e`, `0xbd84`, `0xc106`, `0xc394`, `0xc442`, `0xc57a`, `0xc62c`, `0xc6a6`, `0xc870`, `0xcb90`, `0xcef8`, `0xcff8`, `0xd0c6`
- `cfg[0x06]`: `0x0ea2`, `0x82c6`, `0x90e4`, `0xa34e`, `0xad60`, `0xae86`, `0xb1b2`, `0xb2c6`, `0xb456`, `0xb8f2`, `0xbd86`, `0xc104`, `0xc3ac`, `0xc45e`, `0xc58c`, `0xc646`, `0xc6ae`, `0xc878`, `0xcb18`, `0xcff6`
- `cfg[0x07]`: `0x0a14`, `0x815c`, `0x8172`, `0x81ce`, `0x81e2`, `0x837e`, `0x83a6`, `0x83b0`, `0x83d6`, `0x8bb8`, `0x8c06`, `0x9022`, `0x90d2`, `0x911c`, `0xb0cc`, `0xb252`, `0xb2e4`, `0xb434`, `0xb544`, `0xb684`, `0xb83c`, `0xb988`, `0xb9c8`, `0xc2e0`, `0xd144`
- `cfg[0x0b]`: `0x09c2`, `0x0c74`, `0x0c82`, flash `0x1090`, `0x1316`, `0x13f2`, `0x88d4`, `0x8988`, `0x8994`, `0x8e5c`, `0x8e7c`, `0x974a`, `0x98cc`, `0x9ae2`, `0x9cc6`, `0x9ece`, `0xafde`
- `cfg[0x26]`: `0x036e`, `0x0384`, `0x04aa`, `0x05de`, `0x05ee`, `0x062c`, `0x0642`, `0x0670`, `0x0680`, `0x0928`, `0x0932`, `0x093e`, `0x094a`, `0x0956`, `0x0962`, `0x0a84`, `0x0a9e`, `0x0d4c`, `0x8460`, `0x8734`, `0x885e`, `0x8b5e`, `0x8c2a`

## 3. Other tables

### 3.1 TX pin pointers `0x16cc` (24 × u32), masks `cfg[0x32+i]`

Row `i` is driven by `b75a(1, mode, i)` on the byte register `p = ptr[i]` and its neighbours `p-1`, `p+1`, `p+2`
with mask `m = cfg[0x32+i]` (alg §2.1) [C]:

| Row | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 10 | 11 | 12 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `p` | `0x40001011` | `…11` | `…11` | `…15` | `…15` | `…15` | `…15` | `…19` | `…25` | `…25` | `…29` | `…29` | `…29` |
| `m` | 2 | 4 | 8 | 1 | 2 | 4 | 8 | 1 | 4 | 8 | 1 | 2 | 4 |

Entries 13-23 are `0x40001011` / 1 (unused padding) [C].

### 3.2 RX pin pointers `0x172c` (10 × u32), masks `cfg[0x4a+i]`

| Column | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 | (8, 9) |
|---|---|---|---|---|---|---|---|---|---|
| `p` | `0x40001019` | `…19` | `…19` | `…1d` | `…1d` | `…1d` | `…1d` | `…21` | `…11` |
| `m` | 2 | 4 | 8 | 1 | 2 | 4 | 8 | 1 | 1 |

`b524(mode)` sets all eight columns to one of four pin modes [C]. TX and RX pins share the port registers
`0x40001011-0x40001029` [C]; what the four registers around each pointer control is in the firmware reference [U here].

### 3.3 RX channel register pointers `0x1754` (10 × u32)

Column 0 → `0x40001064`, columns 1-7 → `0x40001040`, `44`, `48`, `4c`, `50`, `54`, `58`; entries 8, 9 →
`0x40001040` (unused). Write `(comp << 2) | 0xf00` before a conversion, read the result at register + 2 [C].

### 3.4 Alternate tables `0x177c` (4 × u32) and `0x178c` (28 × u32)

Values [C, image bytes]; S has the same 128 bytes (S changes the configuration only at `cfg[0xae]` and `cfg[0xb2]`,
§2 and §4) [C, byte diff §4]. Readers: "key" = `b524`, `b75a` (pin pointers) and `b660`, `b81a` (channel pointers)
with `0x20000a21` = 1, i.e. with `cfg[0x07]` ≠ 0 (off) [C]; `ca68` (`sec_helper_f` `c698`, indexed from ch 4; how many entries
is not resolved) (off) [C]; "m6" = `m6_channel_test` `0x80c6` and `m6_channel_sweep` `0x8000` in mode-6 frame types `0xCD` (`D119`) and
`0xEF` (`D11A`) [C, sim 2026-12-07].

| Entry | Flash | `cfg+` | Value | Readers with the vendor configuration |
|---|---|---|---|---|
| pin 0 | `0x177c` | `0x178` | `0x40001011` | key (off) |
| pin 1 | `0x1780` | `0x17c` | `0x40001011` | key (off) |
| pin 2 | `0x1784` | `0x180` | `0x40001011` | key (off) |
| pin 3 | `0x1788` | `0x184` | `0x40001011` | key (off) |
| ch 0 | `0x178c` | `0x188` | `0x40001040` | key (off) |
| ch 1 | `0x1790` | `0x18c` | `0x40001040` | key (off) |
| ch 2 | `0x1794` | `0x190` | `0x40001040` | key (off) |
| ch 3 | `0x1798` | `0x194` | `0x40001040` | key (off) |
| ch 4 | `0x179c` | `0x198` | `0x40001044` | m6 (TX row 0 [I]); `ca68` (off) |
| ch 5 | `0x17a0` | `0x19c` | `0x40001048` | m6 (TX row 1 [I]); `ca68` (off) |
| ch 6 | `0x17a4` | `0x1a0` | `0x4000104c` | m6 (TX row 2 [I]); `ca68` (off) |
| ch 7 | `0x17a8` | `0x1a4` | `0x40001050` | m6 (TX row 3 [I]); `ca68` (off) |
| ch 8 | `0x17ac` | `0x1a8` | `0x40001054` | m6 (TX row 4 [I]); `ca68` (off) |
| ch 9 | `0x17b0` | `0x1ac` | `0x40001058` | m6 (TX row 5 [I]); `ca68` (off) |
| ch 10 | `0x17b4` | `0x1b0` | `0x4000105c` | m6 (TX row 6 [I]); `ca68` (off) |
| ch 11 | `0x17b8` | `0x1b4` | `0x40001060` | m6 (TX row 7 [I]); `ca68` (off) |
| ch 12 | `0x17bc` | `0x1b8` | `0x40001048` | m6 (TX row 8 [I]); `ca68` (off) |
| ch 13 | `0x17c0` | `0x1bc` | `0x4000104c` | m6 (TX row 9 [I]); `ca68` (off) |
| ch 14 | `0x17c4` | `0x1c0` | `0x40001050` | m6 (TX row 10 [I]); `ca68` (off) |
| ch 15 | `0x17c8` | `0x1c4` | `0x40001054` | m6 (TX row 11 [I]); `ca68` (off) |
| ch 16 | `0x17cc` | `0x1c8` | `0x40001058` | m6 (TX row 12 [I]); `ca68` (off) |
| ch 17-27 | `0x17d0-0x17f8` | `0x1cc-0x1f4` | `0x40001040` each | no reader with the vendor configuration [C, sim]; `ca68` (off) [U] |

Mode 6 with the vendor configuration (`cfg[0x07]` = 0) [C, sim 2026-12-07, vendor image, frames of all three types
transmitted to the host]: frame type `0xAB` (`D120`) reads none of the 32 entries; types `0xCD` and `0xEF` read
exactly ch 4-16 (13 entries, as many as `cfg[0x03]` = 13 TX rows [I]) and nothing else of `0x177c-0x17fb`. Per frame
`m6_channel_test` first walks the RX channel pointers `0x1754` entries 0-7 (`cfg[0x04]` = 8 columns) and then ch 4-16
in index order, then `m6_channel_sweep` walks the same 21 pointers in the same order. Through each pointer `p` both
functions access only the u16 at `p + 0` (not `p + 2` as `rx_read` does): `m6_channel_test` stores one u16 per
pointer per frame, `m6_channel_sweep` loads the u16 repeatedly while it steps `0x4000106e` [C, sim, pointers ch 4 and
ch 16 relocated to unused RAM]. The normal frame loop reads none of the 32 entries [C, sim, 400 ms of frames before
the mode change].

A zero in ch 4-16 makes the ROM use address `0x0000` (flash, the vector table): the store of `m6_channel_test` goes
to flash `0x0000` and the loads of `m6_channel_sweep` read the vector table. In the simulator the store is a
`code_write` finding and a HardFault (the vendor handler then resets the chip with `SYSRESETREQ`, touch-firmware.md
§6); that is the simulator's model choice, and what the chip does with a store to a flash address is [U] (G-I2C-6),
so the entries must hold the values above. A zero in the pin entries, ch 0-3 or ch 17-27 is not dereferenced by
mode 6 or the frame loop with `cfg[0x07]` = 0 [C, sim].

### 3.5 Gesture mask `0x17fc` = `0x8000ffff`

`gesture_post` runs the recogniser only if this word is non-zero and accepts a result `n` only when bit `n-1` is set
[C]. It never gets that far in this firmware (`gesture_state` stays 0, §2) [C].

### 3.6 Linearity tables `0x1804` (Y) and `0x1824` (X)

Signed offsets in 1/256 of a cell added to the centroid of the peak's row or column (alg §11) [C]:
Y rows 0-12: 20, 5, 0, 0, 0, 0, 0, 0, 0, 0, 0, -5, -20; X columns 0-7: 20, 5, 0, 0, 0, 0, -5, -20. The rest of
both regions is zero. Interpretation [I]: they push the outer rows and columns outward to reach the panel edges.
R1 called them "edge kernels (20, 5, …, −5, −20)"; they are per-index offsets, not kernels.

### 3.7 Gesture tables `0x1836`, `0x1848`, `0x1924`

`0x1836`: nine signed (dx, dy) pairs (1,0), (1,-1), (0,-1), (-1,-1), (-1,0), (-1,1), (0,1), (1,1), (0,0), an
8-direction chain code [C values, I role]; `0x1848`: 220 bytes of gesture templates (nibble-coded direction
sequences) [I] (G-CFG-2, G-TRK-4); `0x1924`: (1,0), (0,-1), (-1,0), (0,1) and a class table [I]. Read only by the
gesture recogniser `gesture` (`0x9378`) and its helpers, which never run in this firmware (§2) [C]. R1 called `0x1836` "3 × 3 neighbour offsets" and `0x1924`
"4-neighbour offsets" of the detection; no detection code reads them.

## 4. Every local image variant against the vendor image

Byte diffs of `local/firmware/hynitron/*.bin` against `cst226se-vendor-0x03000001.bin`, made 2026-12-01; all
checksums verified by the sum rule [C]. Flash dates and results from `local/touchfw-flash-count.txt` (every flash
rc 0, boot-loader verified) and the PR #24 flash log. "A" in the change column means `cfg[0xae]` = 0 (the
dead-band-off base of the 2026-11-29 series).

| Image | Checksum | Change against vendor | Flashed | Result |
|---|---|---|---|---|
| `try-166a-10` | `0x99590e41` | `cfg[0x66]` 20 → 10 | 2026-11-27 | rest faster, moving not; weak ([TC 2026-11-27: first configuration tries](touch-controller.md#2026-11-27-first-configuration-tries)) |
| `try-16b8-170` | `0x99630d98` | `cfg16(0xb4)` 339 → 170 | 2026-11-27 | insensitive; revert refused (rc 3), `recover` |
| `try-16b8-420` | `0x99630e92` | `cfg16(0xb4)` 339 → 420 | 2026-11-27 | about 25 ms frames |
| `try-16b2-32` | `0x99430e41` | `cfg[0xae]` 64 → 32 | 2026-11-29 | dead band 8 |
| `try-16b2-16` | `0x99330e41` | `cfg[0xae]` 64 → 16 | 2026-11-29 | dead band 4 |
| `try-16b2-0` = `sweep-016b2-0-u16` (**A**) | `0x99230e41` | `cfg[0xae]` 64 → 0 | 2026-11-29, many | reference of series 1-6 |
| `sweep-0166a-10/15/30` | `0x99190e41` / `0x991e0e41` / `0x992d0e41` | A + `cfg[0x66]` 10 / 15 / 30 | series 1 | no effect |
| `sweep-0169c-0/1` | `0x99230e3f` / `0x99230e40` | A + `cfg[0x98]` 0 / 1 | series 1 | within spread |
| `sweep-01605-127` | `0x99238141` | A + `cfg[0x01]` 127 | series 1, 2 | 89 / 76 moving frames/s, 139-219 snaps |
| `sweep-016b8-320-u16` / `-360-u16` | `0x99230e2e` / `0x99230e56` | A + `cfg16(0xb4)` 320 / 360 | series 1 | 10 / 15 frames/s, resets at 320 |
| `sweep-01605-16/20/24/32/48` | `0x99231241` / `…1641` / `…1a41` / `…2241` / `…3241` | A + `cfg[0x01]` | series 2 | see `cfg[0x01]` |
| `sweep-01605-48+0169c-1` = `sweep-01605-48_0169c-1` (**B**) | `0x99233240` | A + `cfg[0x01]` 48, `cfg[0x98]` 1 | series 2-3 | 66-75 moving, snaps |
| `sweep-01605-64_0169c-1` | `0x99234240` | A + `cfg[0x01]` 64, `cfg[0x98]` 1 | series 2 | 67 moving, 3 snaps |
| `sweep-01605-40_0169c-1` (**C**) / `-32_0169c-1` (**D**) | `0x99232a40` / `0x99232240` | A + `cfg[0x01]` 40 / 32, `cfg[0x98]` 1 | series 4 | no snaps, no reliable gain |
| `sweep-01668-3/12`, `01669-2/8`, `0166b-5/15`, `0166c-6/18` | `0x99230e3e`, `…e47`, `0x99230c41`, `0x99231241`, `0x94230e41`, `0x9e230e41`, `0x99230e3b`, `0x99230e47` | A + `cfg[0x64]` / `0x65` / `0x67` / `0x68` | series 5 (no finger only) | idle unchanged; q not measured |
| `sweep-016a0-1` | `0x99230e42` | A + `cfg[0x9c]` 1 | series 5 | ghost interrupts |
| `sweep-016b6-65512-u16` (**E**) | `0x99170e41` | A + `cfg[0xb2]` -24 | series 6 | slightly faster |
| `sweep-016b6-65496-u16` (**F**) | `0x99070e41` | A + `cfg[0xb2]` -40 | series 6, 7, P | +16 % / +21 % |
| `sweep-016b6-65408-u16` (**G**) | `0x98af0e41` | A + `cfg[0xb2]` -128 | series 6 | as F, more jitter |
| `sweep-016b6-65496-u16_01605-32` (**H**) | `0x99072241` | F + `cfg[0x01]` 32 | series 7 | faster, more false lifts |
| `try-F-noneighbour` (**P**) | `0xa7071e41` | F + code `0x0f71` `d0` → `e0`, `0x0f8b` `d2` → `e0` | series P, S | +32 % delivered |
| `snap-P` (**S**) | `0x42098f28` | P + code `0x126a` + 36 bytes at `0x1980` (§5) | series S; default since 2026-11-29 23:45Z | panel default |
| `snap-P-01-127` (**S127**) | `0x420a0228` | S + `cfg[0x01]` 127 | series S | snaps gone on columns 0-6, not 7 |
| `try-P-01-24`, `try-P-01-32` | `0xa7072a41`, `0xa7073241` | P + `cfg[0x01]` 24 / 32 | **never flashed** | — |
| `trampoline-vendor` | `0xdf5511a8` | vendor + code `0x0e6c` (`bl 0x1980`) + a 32-byte stub at `0x1980-0x199f` (28 bytes differ from the zero padding, all within `0x1980-0x199d`; `0x198e` and `0x1998` are zero in the stub too; `tools/touchfw/cst-read-trampoline.py`) | 2026-11-30, ROM read | see touch-firmware.md §1 |

The byte diffs confirm that every config experiment changed only the named bytes and the checksum word [C].

## 5. Code modifications

### 5.1 P: neighbour-row marking off

| Address | Vendor | P | Instruction |
|---|---|---|---|
| `0x0f70` | `09 d0` | `09 e0` | `beq 0x0f86` → `b 0x0f86` (skip the mark of row − 1) |
| `0x0f8a` | `0b d2` | `0b e0` | `bcs 0x0fa4` → `b 0x0fa4` (skip the mark of row + 1) |

Built by `tools/perf/captures/touchfw-sweep-2026-11-29/series/mkpatch.py` (PR #24), which asserts the old bytes [C].
Effect on the algorithm: alg §4, §18. Measured (series P, 3 P against 4 F runs; R3): delivered reports +30-33 % in
every phase; rest jitter +0.19 units RMS, all in Y; frames alternate 16 q / 18 q at rest; no row-pitch ripple at
the speeds driven; slow corner crossings 9 dropouts in 55 visits against 3 in 57 for F (not significant); edge row
12: 7 against 2 [C measured]. Code explanation of the alternation and the Y jitter: alg §4 [I].

### 5.2 S: hook for the zero-sum candidate

| Address | P | S |
|---|---|---|
| `0x126a` | `0e 27 0e 88` (`movs r7,#14; ldrh r6,[r1]`) | `00 f0 89 fb` (`bl 0x1980`) |
| `0x1980-0x19a3` | zero padding | 36 bytes, below |

```
1980  ldrh r6,[r1]        ; candidate x
1982  ldrh r7,[r1,#2]     ; candidate y
1984  orrs r6,r7
1986  lsrs r6,r6,#5       ; both < 32 ?
1988  bne  199e
198a  ldrh r6,[r0,#14]    ; slot x
198c  ldrh r7,[r0,#16]    ; slot y
198e  adds r7,r6,r7
1990  cmp  r7,r4          ; r4 = cfg[0x1c] = 150
1992  blo  199e
1994  lsrs r7,r7,#15      ; reject a negative coordinate (sum >= 0x8000)
1996  bne  199e
1998  strh r6,[r1]        ; candidate x = slot x
199a  ldrh r6,[r0,#16]
199c  strh r6,[r1,#2]     ; candidate y = slot y
199e  movs r7,#14         ; the two replaced instructions
19a0  ldrh r6,[r1]
19a2  bx   lr
```

[C, disassembled from `snap-P.bin`; source `tools/touchfw/snapfix/tramp.s` and `mkpatch-snap.py` on PR #24]. In the
rule `0x1222`, r0 = slot record, r1 = candidate record, r4 = `cfg[0x1c]`; r6 and r7 are free at that point; the
rule pushed `lr`, so the `bl` is safe. The padding `0x1970-0x1dd3` is unreferenced; the ROM-read trampoline used
`0x1980` too, so the two cannot be combined.

Measured (series S, R4): at `cfg[0x01]` = 12 no difference from P that survives a permutation test (dropouts 5
against 13.7 per run in 2 against 3 runs, p ≈ 0.1; the same P image an hour earlier gave 13, 3, 8); at
`cfg[0x01]` = 127 snaps 0 in 75 s on columns 0-6 and 2.1 per second on column 7. The code explains both: the hook
only acts on zero-sum candidates (alg §11), which do not occur at `cfg[0x01]` = 12, and the last column's
zero-sum candidates lie at x ≈ 23-53, mostly outside the 32-unit box [I]. Functional risk (R4 1.3): a real touch
inside the 32 × 32 corner while another slot is alive far away is rewritten to that slot's position every frame;
never exercised on the panel.

### 5.3 Proposed, never flashed

`D127` (R4 2.3, a diagnostic variant of the hook) and the S' condition: the code explanation of the snaps is in
alg §11; whether an image is still needed is kept in G-TRK-1, and the code fix in G-TRK-6.

## 6. Measured effects and safe ranges in one place

| Field | Tested values | Verdict |
|---|---|---|
| `cfg[0x01]` | 12, 16, 20, 24, 32, 40, 48, 64, 127 | 16-24 ran once each on A without snaps or extra lifts; untested on F, P, S; 32 more false lifts; ≥ 48 snaps (zero-sum centroid). Never above `cfg[0x00]` (37) |
| `cfg[0x66]` | 10, 15, 20, 30 | no effect (reaches only one dummy conversion) |
| `cfg[0x64]`, `0x65`, `0x67`, `0x68` | ½× and 1.5×/2× | no idle change, no ghosts; effect on q and signal unknown |
| `cfg[0x98]` | 0, 1, 2 | all usable; 0 noisier at rest |
| `cfg[0x9c]` | 0, 1 | 1 gives ghost interrupts: unsafe |
| `cfg[0xae]` | 0, 16, 32, 64 | all safe; 0 best rated |
| `cfg[0xb2]` | -12, -24, -40, -128 | -40 best; untested for water and palm |
| `cfg16(0xb4)` | 170, 320, 339, 360, 420 | only 339 usable; steps of more than ± 2 unsafe |
| code P, S | — | in use (S); see §5 |

Fields never varied that the code marks as levers (alg §20): `cfg[0x2d]` (track hold), `cfg[0x99]` (passes),
`cfg[0x11]`/`cfg[0x13]` bit 7 (noise listen and extra pass).

Never set `cfg[0x07]` (alternate/key channels, `key_scan` `0xb8ec`, `key_handler` `0x9116`), `cfg[0x21]`
(`secondary_scan` `0xca68`) or `cfg[0x22]` (negative-blob logic `detect_post_c` `0xa23e`, `finger_gate` `0xabf0`,
second detection pass) to a non-zero value as an experiment without a static review first: each enables ROM paths
that have never run on this panel and are only named, not specified, in these documents (G-CFG-3).

Open points of this document in [touch-firmware-gaps.md](touch-firmware-gaps.md): G-CFG-1 (ROM-only bytes; the
live ones are now explained in §2, the rest are off, unused, gesture or no reader), G-CFG-2 (tables, §3; the gesture
templates remain [I]), G-CFG-3 (safe ranges beyond one panel and one finger), G-AFE-7 (`cfg[0x9c]`).

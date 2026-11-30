# CST226SE configuration review: what limits the touched frame rate

Read-only review, 2026-11-29. Nothing was sent to a panel, nothing flashed, nothing committed.
Sources: `fw.dis` (checked against the vendor image), `docs/touch-controller.md`, and my own re-analysis of
`tools/perf/captures/touchfw-sweep-2026-11-29/captures/*`, `touchfw-2026-11-27/b4-*.txt`, `touch-2026-11-28/d106-*.txt`.
Analysis scripts were one-off Python over the committed captures; not kept in the repository.

Confidence labels: **code** = read from the flash code; **data** = measured in the existing captures;
**inferred** = code + data fit together but the ROM part is not visible; **speculation** = guess.

---

## 1. Headline findings (things the study so far got wrong or missed)

### 1.1 The idle 83 frames/s is a timer period, not the scan length (data + code, high)

- Idle period is 12.07 ms ± 0.05 for **every** image of series 1-5 (`cfg[0x64]` 3/12, `0x65` 2/8, `0x66` 10/15/30,
  `0x67` 5/15, `0x68` 6/18, `0x98`, `0x01`), fitted over 20 s to 0.01 %.
- The idle period and the touched-frame time quantum (below) drift independently from capture to capture
  (idle 12.01-12.12 ms, quantum 0.7656-0.7759 ms, no correlation): two different clocks. Idle is paced by the
  timer at `0x40000200` (IRQ1, `0xdfd8(60)` at flash `0x240`; 60 × 0.2 ms = 12 ms, a slow RC clock), the
  touched frames by the fast RC clock of the front end.
- With a finger, frames as short as **6.8-7.7 ms** exist (`cfg[0x01]` ≥ 48 images; 52 % of all frames at 127
  are shorter than 11.2 ms). A full frame (scan, processing, report) therefore fits in about 7.6-9.1 ms
  (110-130 Hz). In idle the main loop simply waits in `0x0470` for the next 12 ms tick.
- With `cfg[0xb4]` detuned the conversion gets so slow that the scan exceeds 12 ms, and only then does the idle
  counter move (27-36 ms). After `0xD106` the idle period creeps smoothly from 11.99 to 14.3 ms in 50 s
  (`d106-after.txt`), which is the same thing: the scan grows past the tick.

Consequences:

1. **The no-finger frame counter is blind to any scan length below 12 ms.** Series 5 ("`cfg[0x64]`, `0x65`,
   `0x67`, `0x68` do not change the idle scan") proves only that the scan stayed below 12 ms. These four fields
   are untested as far as conversion time goes. `cfg[0x66]` is the only one with finger captures; there the
   quantum is unchanged (0.770 / 0.771 / 0.772 ms at 10 / 15 / 30), so `0x66` really has no timing effect.
2. **"The host's I²C read does not slow the scan" (2026-11-28) is not established** for the same reason: the
   test ran in idle, where up to about 3-5 ms of extra scan time hides under the tick.
3. "A touched frame takes twice as long as the scan" is the wrong picture. The bare scan is about 7.6-9.1 ms;
   the vendor configuration adds 6-20 ms of re-scans on top when touched.

### 1.2 What the touched frame is made of (data, high; interpretation inferred)

R→R intervals (INT rising edge to the next) are integer multiples of one quantum q = 0.771 ms (fit over all A
runs: offset 0.09 ms, coherence 0.75-0.78). Counts n per image group (60 ms cap):

| image | min | p10 | median | mean ms | < 11.2 ms ("bare") | 11.2-13 ms | > 17.5 ms |
|---|---|---|---|---|---|---|---|
| A (`cfg[0x01]` 12, thr 24), 7 runs | 13.8 | 14.9 | 20.1 | 22.6 | 0 % | 0 % | 72 % |
| `cfg[0x01]` 16 / 20 / 24 | 12.3-12.5 | 14.7-16.2 | 20.9-22.4 | 23-25 | 0 % | 0-2 % | 79-86 % |
| 32 (thr 64) | 12.3 | 13.3 | 17.2 | 19.2 | 0 % | 5 % | 49 % |
| 32 / 40 with median | 7.7-8.2 | 12.4 | 17.7-18.5 | 19.6-20.5 | 1-5 % | 10-11 % | 53-57 % |
| 48 with median (B) | 7.6 | 7.8 | 13.2 | 14.8 | 30 % | 13 % | 27 % |
| 64 with median | 7.4 | 7.7 | 12.6 | 14.1 | 39 % | 12 % | 24 % |
| 127 | 6.8 | 7.6 | 10.7 | 12.3 | 52 % | 13 % | 14 % |

The distributions are clustered: 9-13 q | 15-18 q | 21-26 q | … at `cfg[0x01]` ≥ 48; 16-18 | 22-26 at 32/40;
18-20 | 24-26 | 28-30 for A. The clusters are about 6 q apart, with even counts preferred.

Model that fits all of it (inferred): **T ≈ 7.6 ms + 1.54 ms (2 q) per row that the flash callback `0x0e94`
marked in that frame**. The callback always marks a row together with both neighbours, so a group costs
6 q (3 rows), 8 q (4 rows), 10 q (5 rows).

- Bare frame (no row marked): 10 q = 7.6 ms right after a long frame, 11-12 q = 8.3-9.2 ms in a steady run.
- One finger over the threshold in one row: 3 rows marked → 16 q = 12.3 ms (the lowest cluster at thr 64/80).
- One finger over the threshold in two rows: 4-5 rows → 18-20 q = 13.9-15.4 ms (the lowest cluster of A; A never
  goes below 18 q).
- Everything above that in A (the 24-26 and 28-30 clusters, 72 % of the frames) is one or two **further groups
  of rows that the finger itself does not cover**.

So "12.5 + k × 0.75 ms" should read "7.6 ms + 2 q per marked row": k = 2 × (marked rows), and the rows
are marked by two thresholds, not one (next section).

There is a residual 0-3 q variation inside the bare cluster (6.85 / 7.6 / 8.35 / 9.1 / 9.85 / 10.6 ms) that
the row model does not explain; I do not know what it is (speculation: a noise-listening conversion, or
pipelining between the background scan and the main loop).

### 1.3 The second threshold: `cfg[0xb2]` = −12 was never tried (code, high; effect inferred)

Callback `0x0e94` (registered at `0x20000ac0`, called by the ROM per row; r0 = 8 u16 samples, r1 = row,
r2 = u64 row mask). For every node `d = C[node] − sample`, with C the 8-bit snapshot at `0x20000398`:

```
0f4c  cmp d, 2*cfg[0x01]   ; 24      bge mark
0f52  cmp d, (s16)cfg[0xb2]; -12     bgt skip
mark: mask |= 1<<row; if row>0: mask |= 1<<(row-1); if row < cfg[0x06]-1: mask |= 1<<(row+1)
```

- The decision uses the **single, unfiltered conversion** of that row (the temporal filter `cfg[0x98]` runs
  after the marking loop).
- The finger direction is `d ≥ 2 × cfg[0x01]` (data: raising `cfg[0x01]` removes the finger's own group; at
  127, i.e. 254, the condition is unreachable for 8-bit data).
- From the bare-frame shares the finger's peak in these units is about 100 ± 20 (bare 0 % at thr 64, 1-5 % at 80,
  30 % at 96, 39 % at 128), its second row about 50-60 (group of 4 rows up to thr 48, of 3 from thr 64).
- At 127, where only the negative branch can mark, **48 % of the frames still carry one or two groups**. That is
  the `d ≤ −12` branch firing. −12 is one eighth of the finger's peak and half the positive threshold; with a
  finger injecting noise into its RX columns (which are shared by all 13 rows), single-conversion noise of a
  few counts hits −12 on some row in about every second frame, and never hits +24. Each hit costs 6 q = 4.6 ms.
- This is the only input to the mask besides `cfg[0x01]`, it is read nowhere else in the flash code, and no
  image has changed it.

Prediction for `cfg[0xb2]` −12 → about −24…−40 with `cfg[0x01]` left at 12: the 24-30 q clusters of A disappear,
frames become 18-20 q = 13.9-15.4 ms, i.e. **65-72 frames/s resting and moving** (today 44-50), and unlike
`cfg[0x01]` ≥ 48 the finger's own rows stay marked in every frame, so there are no bare frames with a finger
and (on present evidence) no snaps.

If the prediction fails (clusters stay), the extra groups come from the ROM itself and not from the mask; the
test costs one flash and one 60 s capture either way.

### 1.4 The snaps are not "3 of 5 rows" (data, high; cause speculation)

Regression over 165 snaps whose five preceding reports were stable (all `cfg[0x01]` ≥ 48 captures):

- snapped X = 0.616 × X − 8, snapped Y = 0.567 × Y + 5; ratio 0.594 ± 0.010 (X) and 0.589 ± 0.012 (Y),
  independent of position (X 324-470, Y 185-295) and of speed.
- Both axes scale by the same factor with zero intercept. A centroid that missed rows would move only the TX
  axis, by less than one row pitch, and by an amount that depends on where the finger sits between rows. So this
  is not a partial centroid. It is **one frame in which the ROM tracker was given a coordinate at the (0,0)
  corner**, blended by the ROM position filter (41 % toward it).
- Supporting data: consecutive bad frames walk toward the corner (360,236 → 213,138 → 84,53; lowest reported
  points (22,15) and (13,8)); the "0.39" is the second step of such a pair, not a separate mechanism; at 127
  there are 5 and 11 two-point reports with one finger on the glass (a second candidate existed); the recovery
  is the same every time (−149, −99, −104, −78, −56, −37, −22, −14 units from the true X), i.e. the impulse
  response of a filter with a velocity term.
- Snaps occur only in images that have bare frames with a finger (≥ 48), in about 0.2 % of the frames at 48 and
  3-6 % at 127. Most bare frames report a correct, quiet position (rest spread p50 2 at 127 against 3 for A), so
  an unmarked finger is normally harmless. Snap frames themselves are both bare and marked ones; I found no
  frame-length signature.

Where the (0,0) candidate comes from is in the ROM (speculation, two candidates):

- a peak whose centroid weights sum to zero; the soft-divide helper the flash hands to the ROM
  (`0x045c`/`0x0464` → `0x1454`) returns 0 for a zero divisor, which gives exactly (0,0);
- the tracker `0x12e0` uses the first 18 bytes of the difference map `0x20000668` (row 0, nodes 0-7, and row 1,
  node 0) as its scratch arrays (`r5`, `r5+6`, `r5+12`, literal at `0x143c`). That is harmless only if the ROM
  rewrites those rows before it looks for peaks. If rows that were not marked are not rewritten, stale slot
  indices can read as a signal at node (0,0). This is a code fact with a speculative consequence.

Numerical coincidence, not more: 0.586 = 150/256 and 0.39 = 100/256, and `cfg[0x1c]` = 150, `cfg[0x1a]` = 100.
The flash rule `0x1222` uses `cfg[0x1c]` as a jump distance (150 / 300 / 600 / 1200 units), not as a weight.

**Companion field asked for in the task:** there is no row-count or window-size field. The ±1 neighbours are
hard-coded in the callback (`0x0f6e-0x0fa2`), the last row comes from `cfg[0x06]`. The companion of `cfg[0x01]`
is `cfg[0xb2]`. A higher `cfg[0x01]` cannot be made safe by another table byte that I can see; it is safe only
while 2 × `cfg[0x01]` stays below the weakest finger signal, and "no snaps at ≤ 40" was shown for one person's
firm fingertip in a ring, with two or three touch-downs per capture. A light touch, a small finger or an edge
touch has a lower peak and may produce bare frames (and snaps) at 32-40. That case has not been tested.

### 1.5 `cfg[0xb4]` changes the conversion time itself (data, high; meaning speculation)

Quantum of the frame time: 339 → 0.771 ms; 170 → 1.146 ms; 360 → 1.975 ms; 320 → 3.53 ms. The number of quanta
per frame stays in the usual 17-36 range in all four, and the idle frame becomes 10-14 quanta of the longer
kind. So `0x40001086` is not a noise problem that adds passes: it lengthens every conversion, non-monotonically
and steeply (±6 % → × 2.6 / × 4.6, half → × 1.5). A TX period would not behave like that. It looks like a
timing alignment (drive edge against the RX integration window, whose phases would be `cfg[0x64..0x68]` =
6, 4, 20, 10, 12 in the same tick) with the conversion length being a self-calibrated quantity (cycles until
the signal reaches a target). Speculation; the practical statement is: the conversion time q is the common unit
of everything, something determines it, and only finger captures (or the tick patch of 3.5) can see it.

### 1.6 `0xD106` is not a speed mode (data)

Idle after `0xD106`: 11.99 → 12.08 → 12.2 → 12.7 → 12.8 → 13.1 → 14.3 ms over 50 s, smoothly, per-200 ms counts
mixing 15/16/17. That is rows being marked in idle more and more often, as when the samples drift away from a
snapshot C that is no longer tracked. `0xD106` most likely freezes the baseline tracking (the vendor driver
sends it before reading the info registers and returns to normal with `0xD109` every second in its ESD work).
Never leave the chip in that state; the mainline driver does not send it.

---

## 2. Configuration table map (file 0x1604 + n)

The ROM gets the table pointer (`0x20000ae8`) and reads it by itself; "ROM only" means no flash instruction
reads the byte. Flash functions `0x0b1e` (edge boost) and `0x0c32` (a report builder) have no caller and no
literal reference: dead code, the ROM uses its own copies. Meanings of ROM-only bytes are guesses from value,
position and from the constants the flash code uses in the same places.

| cfg | file | vendor | read by | meaning | conf. |
|---|---|---|---|---|---|
| 0x00 | 0x1604 | 37 | ROM only | unknown; with 0x02 possibly a touch/leave pair in difference units | low |
| 0x01 | 0x1605 | 12 | flash `0x0ec2` (callback), ROM unknown | row-mark threshold, finger direction, doubled: `C − sample ≥ 24` | high |
| 0x02 | 0x1606 | 40 | ROM only | unknown (touch threshold? the flash noise code hard-codes ±40) | low |
| 0x03 | 0x1607 | 13 | dead flash `0x0b2c`; ROM | TX rows of the map | high |
| 0x04 | 0x1608 | 8 | flash `0x0ea0` (nodes per row); ROM | RX columns | high |
| 0x05 | 0x1609 | 8 | ROM only | RX count (second copy) | medium |
| 0x06 | 0x160a | 13 | flash `0x0ea2` (last row = value − 1); ROM | TX count for the scan | high |
| 0x07 | 0x160b | 0 | flash `0x0a14` | proximity node count 34 / 26; path off unless `0xD04B` ≠ 0 | high |
| 0x08 | 0x160c | 2 | ROM only | unknown small count | - |
| 0x09 | 0x160d | 2 | flash IRQ2 `0x0124` | GPIO mask of the wake interrupt (bit 1 of port `0x40001000`), one-shot | high |
| 0x0a | 0x160e | 64 | ROM only | unknown | - |
| 0x0b | 0x160f | 6 | flash `0x09c2`, `0x1090`, `0x1316`, `0x13f2` | number of tracker slots (36-byte records at `0x2000093e`) | high |
| 0x0c-0x0d | 0x1610 | 0, 0 | ROM only | unknown | - |
| 0x0e-0x0f | 0x1612 | 1, 1 | ROM only | flags | - |
| 0x10-0x17 | 0x1614 | 8, 8, 16, 0x85, 29, 14, 7, 3 | ROM only | probably analog front-end set (gains, bit field 0x85, …); prime unknowns for the conversion time | low |
| 0x18-0x1a | 0x161c | 10, 30, 100 | ROM only | tracker parameters | low |
| 0x1b | 0x161f | 40 | flash `0x12a4` (rule) | speed limit (‖v‖₁) in the far-candidate rule | high |
| 0x1c | 0x1620 | 150 | flash `0x1228` (rule) | jump distance: a candidate nearer than 150 (‖·‖₁) is the same touch; 300 / 600 / 1200 used for the far cases | high |
| 0x1d-0x1f | 0x1621 | 30, 8, 2 | ROM only | tracker parameters | low |
| 0x20 | 0x1624 | 22 | ROM only | unknown | - |
| 0x21 | 0x1625 | 0 | flash `0x0320`, `0x032e` | ≠ 0 enables ROM `0xdfa0`; high nibble ≠ 0: frames whose mode ≠ `cfg[0x6b]` skip processing | high |
| 0x22-0x23 | 0x1626 | 0, 0 | ROM only | - | - |
| 0x24-0x25 | 0x1628 | 16, 6 | ROM only | unknown | - |
| 0x26 | 0x162a | 2 | flash (many) | INT pin bit number | high |
| 0x27 | 0x162b | 0 | ROM only | - | - |
| 0x28 | 0x162c | 6 | flash `0x059a` | report gate: `0x20000a66` ≥ 6 together with bit 7 of `0x20000a60` also counts as "point present" | high (use), low (meaning) |
| 0x29-0x2c | 0x162d | 4, 20, 20, 10 | ROM only | unknown | - |
| 0x2d | 0x1631 | 5 | flash `0x1290` (rule) | debounce: slot age < 4 → far candidate rejected | high |
| 0x2e-0x31 | 0x1632 | 40, 30, 60, 100 | ROM only | the same numbers the flash noise code hard-codes (±40, 30, 60): very likely the difference-map thresholds (touch 40, release 30, strong 60, large 100) | medium-low |
| 0x32-0x57 | 0x1636 | 38 × {1,2,4,8} | ROM only | pin bit masks of the 38 sensor pins | medium |
| 0x58-0x5a | 0x165c | −40, −30, −10 | ROM only | edge correction terms | low |
| 0x5b-0x5e | 0x165f | 10, −10, 10, −10 | flash `0x0ac2…0x0ad8` (callback `0x0aa8`) | per-edge offsets of the edge coordinate correction | high |
| 0x5f | 0x1663 | 0 | ROM only | - | - |
| 0x60-0x63 | 0x1664 | 1, 0, 1, 2 | ROM only | unknown flags / counts | - |
| 0x64 | 0x1668 | 6 | flash `0x01b6` → `0x40001088` low | front-end timing phase; **conversion time untested** | medium |
| 0x65 | 0x1669 | 4 | flash `0x0192` → `0x4000108a` low | as 0x64 | medium |
| 0x66 | 0x166a | 20 | flash `0x01b4` → `0x40001088` high | no effect on quantum or frame counts at 10 / 15 / 30 | high (no timing effect) |
| 0x67, 0x68 | 0x166b | 10, 12 | flash `0x01be`, `0x01c0` → `0x4000106e` | as 0x64 | medium |
| 0x69 | 0x166d | 0 | ROM only | - | - |
| 0x6a | 0x166e | 12 | flash `0x0994` | mode value stored on a gesture wake | high |
| 0x6b | 0x166f | 9 | flash `0x033c` | mode value compared when `cfg[0x21]` high nibble ≠ 0 | high |
| 0x6c-0x6e | 0x1670 | 1, 2, 2 | ROM only | unknown small counts | - |
| 0x6f-0x86 | 0x1673 | 24 × 20 | ROM only | per-channel table (13 + 8 + 3?), gain or compensation start values | low |
| 0x87-0x89 | 0x168b | 60, 60, 80 | ROM only | possibly scan periods in timer units (60 = the immediate the flash passes to `0xdfd8`) | low |
| 0x8a-0x8c | 0x168e | 0, 20, 200 | ROM only | unknown | - |
| 0x8d | 0x1691 | 20 | flash `0x12ac`, `0x12c0` (rule) | limit for slot strength and for the frames-without-touch counter in the far-candidate rule | high (use) |
| 0x8e-0x8f | 0x1692 | 0, 1 | ROM only | - | - |
| 0x90 | 0x1694 | 900 (u16) | ROM only | probably the idle time before the low-power wait (900 frames ≈ 10.8 s) | low |
| 0x92-0x93 | 0x1696 | 2, 2 | ROM only | unknown small counts | - |
| 0x94-0x97 | 0x1698 | 90, 0, 90, 1 | ROM only | unknown | - |
| 0x98 | 0x169c | 2 | flash `0x0fcc` (callback) | temporal filter of the row samples: 0 none, 1 median of 3, 2 = (3 × previous average + (s + A + B)/3)/4 | high |
| 0x99-0x9b | 0x169d | 6, 1, 1 | ROM only | unknown | - |
| 0x9c | 0x16a0 | 0 | flash `0x018c` | `0x4000108a` high byte and bit 5 of `0x40001082`; 1 gave reports without a finger | high (use) |
| 0x9d-0x9f | 0x16a1 | 0 | ROM only | - | - |
| 0xa0, 0xa2 | 0x16a4 | 480, 480 | flash `0x11f4`, `0x120e` (clamp); ROM | resolution | high |
| 0xa4 | 0x16a8 | 180 | ROM only | unknown | - |
| 0xa6 | 0x16aa | 8 | ROM only | unknown | - |
| 0xa8 | 0x16ac | 400 | ROM only | unknown | - |
| 0xaa-0xab | 0x16ae | 1, 1 | ROM only | flags (axis swap / mirror?) | low |
| 0xac | 0x16b0 | 160 | ROM only | unknown | - |
| 0xae | 0x16b2 | 64 | flash `0x10fc` | movement dead band × 4 | high |
| 0xb0 | 0x16b4 | 0 | ROM only | - | - |
| 0xb2 | 0x16b6 | −12 (s16) | flash `0x0eca` (callback) | row-mark threshold, opposite direction: `C − sample ≤ −12` | high |
| 0xb4 | 0x16b8 | 339 (u16) | flash `0x01b0` → `0x40001086` | sets the conversion time, steep and non-monotonic; tuned | high (effect), low (meaning) |
| 0xb6-0xb7 | 0x16ba | 3, 1 | ROM only | unknown small counts | - |
| 0xb8-0xc3 | 0x16bc | 0…, 0xc1 = 60 | ROM only | unknown | - |
| 0xc4 | 0x16c8 | 0x24ec | ROM only | identifier or check value | low |
| 0xc8-0x1f7 | 0x16cc | 2 × 38 pointers | ROM only | per-pin GPIO mode registers and channel registers | medium |
| 0x1f8 | 0x17fc | 0x8000ffff | flash `0x0980`, `0x09d8` | gesture enable mask | high |

Other tables (pointers stored by init, not callbacks): `0x1836` 3 × 3 neighbour offsets, `0x1848` gesture
templates, `0x1924` 4-neighbour offsets and a class table, `0x1804`/`0x1824` edge kernels (20, 5, …, −5, −20).

Not configuration but relevant: `movs r0, #60` at flash `0x0240` (bytes `3c 20`) is the idle tick, 60 × 0.2 ms.
The same timer is the watchdog: 24 ticks without a frame stop the feed (290 ms).

Small trap: the start-up copy loads `0x20000000-0x2000000f` from flash `0x1dfc` on, so byte `0x20000000` (the
callback's row-progress byte) starts as the low byte of the image checksum. Harmless (it becomes 255 during the
first or second frame for any value), but it is why that byte looks random.

---

## 3. What could still raise the touched frame rate

Readout for every finger test: R→R histogram in units of q (script `an4.py` / `an15.py` above), not just
frames/s: minimum, share of bare frames (< 11.2 ms), position of the clusters, plus the existing snap count.
Frames/s alone hides which term moved.

Ranked by expected gain against risk.

### 3.1 `cfg[0xb2]`: relax the negative row-mark threshold (config only)

- Field: file `0x16b6`, s16 little-endian, vendor `f4 ff`.
- Images (each with the dead band off, as `sweep.sh` does):
  - −24: `tools/touchfw/sweep.sh root@PANEL 0x16b6 65512:u16 20` (bytes `e8 ff`)
  - −40: `… 0x16b6 65496:u16 20` (`d8 ff`)
  - −128: `… 0x16b6 65408:u16 20` (`80 ff`, practically off for 8-bit samples)
- No-finger gate as before (0 interrupts in 10 s; the counter must stay at 82.9, it cannot show a gain).
- Finger capture: expect the clusters above 20 q to empty, minimum unchanged at about 18 q, no frame below
  11.2 ms, 0 snaps; 65-72 frames/s.
- Expected gain: about +20 frames/s. Chance that it works as predicted: about even (it rests on the extra groups
  being callback marks and not ROM-internal passes).
- Risk: low to moderate. Rows with a raised sample are no longer re-scanned. What the ROM does with those rows
  is unknown (speculation: confirm negative blobs for water or for a baseline taken with a finger on the glass).
  Check explicitly: reset the chip (rebind) with a finger on the glass, lift, touch the same place 2 s later; a
  wet fingertip; palm. Prefer the smallest magnitude that empties the upper clusters.
- If −128 produces bare frames with a finger, my reading of the finger direction is wrong; the snap counter will
  show it.

### 3.2 `cfg[0xb2]` relaxed plus `cfg[0x01]` = 32 (config only)

- `EXTRA="0x1605=32" tools/touchfw/sweep.sh root@PANEL 0x16b6 65496:u16 20`
- Expect the 16-18 q cluster to dominate: 12.3-13.9 ms, **72-81 frames/s**.
- Risk: the finger's second row (about 50-60) is below 64, so marking rests on the peak row alone; a light or
  small touch can fall under 64 and give bare frames, which is where snaps live. Needs a deliberate light-touch,
  edge and corner run (fingertip barely touching, 20 s each) before it is believed. `cfg[0x01]` = 20-24 is the
  cautious variant (no speed difference expected against 12 once the negative groups are gone).

### 3.3 Flash callback patch: mark only the row itself (code, 2 instructions)

- `0x0f70`: `09 d0` (`beq 0xf86`) → `09 e0` (`b 0xf86`): no mark for row − 1.
- `0x0f8a`: `0b d2` (`bcs 0xfa4`) → `0b e0` (`b 0xfa4`): no mark for row + 1.
- With the vendor thresholds the finger's two strongest rows stay marked in every frame (no bare frames), the
  groups shrink from 4-5 rows to 2: about 14 q = 10.8 ms, with 3.1 on top **about 90 frames/s**; with only one
  row over the threshold 12 q = 9.2 ms.
- This is the only route I see to the 100 Hz region without bare frames.
- Risk: moderate, unknown outcome. The neighbours carry 20-50 % of the signal; if the ROM stores re-scanned rows
  on a different scale than single-pass rows, Y gets a periodic error with the row pitch (36.9 units). Test with
  the slow-drag task of the touch lab across rows and look for that period; watch rest jitter and snaps.
  Code change: needs the project's review step, `cstimg.py` must be allowed to touch `0x0f70`/`0x0f8a`, way back
  is the usual re-flash of A.

### 3.4 Fields that may hold the per-row re-scan count (config only, low hit probability)

Each marked row costs 2 q, and in the ROM that is a loop count. If it comes from the table it is one of the
small ROM-only bytes. One image each, finger capture, readout = minimum of A (18 q → about 14 q) and cluster
spacing (6 q → 3 q):

| cfg | file | vendor → try |
|---|---|---|
| 0x08 | 0x160c | 2 → 1 |
| 0x1f | 0x1623 | 2 → 1 |
| 0x63 | 0x1667 | 2 → 1 |
| 0x6d | 0x1671 | 2 → 1 |
| 0x6e | 0x1672 | 2 → 1 |
| 0x92 | 0x1696 | 2 → 1 |
| 0x93 | 0x1697 | 2 → 1 |
| 0x17 | 0x161b | 3 → 2 |
| 0xb6 | 0x16ba | 3 → 2 |

Pure speculation about which byte, if any. Gain if found: with 3.1, 9.5 q + 3-5 q ≈ 9.6-11.2 ms (90-104 Hz).
Risk per image as in series 5: unknown field, ghost reports or no scan; the no-finger gate catches the gross
cases, re-flash A.

### 3.5 Make the idle counter a real instrument: shorten the tick (code, 1 byte), and an artificial finger

- Config first, no finger, two images: `cfg[0x87]` and `cfg[0x88]` 60 → 50 (file `0x168b`, `0x168c`), and
  `cfg[0xc1]` 60 → 50 (`0x16c5`). If one of them is the idle period the counter goes 82.9 → 99.4 frames/s. I
  give this 15 %: the flash passes 60 as an immediate, which suggests it is not in the table.
- Code: file `0x0240`: `3c` → `32` (`movs r0, #50`). Prediction: idle 82.9 → 99.4 frames/s exactly. That alone
  proves 1.1. Then `28` (40, 8.05 ms): the idle counter then shows the bare scan (about 8-9 ms, 110-125
  frames/s) and reacts to anything that changes the conversion time.
- With that, `cfg[0x64]`, `0x65`, `0x67`, `0x68`, `0x10-0x17`, the `0x6f-0x86` table and a fine sweep of
  `cfg[0xb4]` (337, 338, 340, 341; the response is steep, so the unit-to-unit optimum may not be exactly 339)
  can be measured with no finger. Any field that shortens q speeds up every frame, touched ones included.
- Risk: the watchdog window shrinks with the tick (24 ticks: 241 ms at 50, 193 ms at 40). Touched frames are
  below 60 ms, the detuned `cfg[0xb4]` = 320 image had 235 ms frames and would reset, so do not combine. Not
  below 40. Idle gain for the user is small (touch-down latency 2 ms on average); the value is the instrument.
- Without any code patch: a grounded metal slug (coin with a wire to GND, taped to the glass) gives touched
  frames with INT edges and no person at the panel. Every finger test above could then run unattended, and
  `cfg[0x64]`, `0x65`, `0x67`, `0x68` can be re-run for the quantum q with the images that already exist.

### 3.6 Host I²C during a touched frame (no flash)

- Not excluded by the 2026-11-28 test (1.1). With a finger (or the slug), compare R→R histograms for: the
  present 28-byte read at 100 kHz (3.6 ms on the bus) right after INT; a 7-byte read plus acknowledge; the same
  at `clock-frequency = <400000>`; the read delayed by 5 ms.
- If the counts drop with the shorter transaction, the fix is in the driver and free. I give that 15 %.
- Independent of the rate, 400 kHz delivers every report about 2.7 ms earlier, and shortens the time until the
  acknowledge, which matters once frames approach 8 ms: the report path waits for the previous acknowledge
  (`0x064c`, up to about 15 ms).

### 3.7 `0xD1xx` commands (driver unbound, no flash)

- Flash forwards `0xD100-0xD120` to ROM `0x8a28` and special-cases only `0xD10E` (watchdog reset). A data byte
  after the command lands at `0x200000e1`, inside the stack area: do not send one.
- The mode byte `0x20000ab2` has at least 0 (normal), 2 (INT polarity branch in the main loop), 5 (tracker
  skipped in `0x12e0`), 6 (main loop left, ROM `0xdf28`), and any non-zero mode sends the report path through
  ROM `0xdf38` first. So the ROM has debug output modes. From memory of public CST3xx drivers, unverified:
  `0xD10A` raw data, `0xD10D` difference data, `0xD109` back to normal.
- Value: not a rate switch (nothing suggests one), but a raw or difference dump through the 81-byte buffer
  would give the finger signal and the noise in the units of `cfg[0x01]` / `cfg[0xb2]`, which turns 3.1-3.3 from
  trial into arithmetic. Risk as in the document's plan 0.3; reset afterwards.

### 3.8 Fallbacks

- B (`cfg[0x01]` = 48) with a host filter: the snap signature is specific (both coordinates × 0.59 ± 0.03 in
  one report, then eight reports of recovery), so it can be detected reliably, but the controller's output is
  wrong for about 100 ms each time and the host can only hold or extrapolate. With 3.1 on top the share of bare
  frames, and with it the snap rate, goes up. Not recommended while 3.1-3.3 are open.
- `cfg[0x98]` 1 instead of 2: about 1 ms per frame in the data (means 19.7-20.2 against 21-24 ms for A in
  neighbouring runs), within the spread; its real effect is less lag in the samples. Worth combining with 3.1
  at the end, not on its own.

### What I would not spend flashes on

- `cfg[0x66]` (no timing effect in three values), `cfg[0x9c]` (ghost reports), coarse `cfg[0xb4]` changes,
  `cfg[0x01]` ≥ 48, `cfg[0x21]`, `cfg[0x28]`, `0xD106`.

---

## 4. Checks of the established points

| Statement | Verdict |
|---|---|
| `cfg[0xae]` is the dead band | agreed (code) |
| `cfg[0x01]` ≥ 48: faster, snaps; ≤ 40 no snaps and no reliable speed-up | data agreed; the speed-up at 32/40 is real but small (the finger group goes from 4-5 rows to 3; median 17-18 ms against 20 ms), the run-to-run spread is the negative-threshold groups; "safe at ≤ 40" holds only for the tested firm touch |
| snaps are 3/5 or 2/5 of the rows | wrong: a candidate at the (0,0) corner for one frame, blended by the ROM filter; 0.39 is the second consecutive frame |
| `cfg[0x98]` small effect | agreed |
| `cfg[0xb4]` drive frequency, any change slows the scan | effect agreed; it changes the conversion time itself, not the number of passes; "frequency" is doubtful |
| `cfg[0x66]` no effect | agreed, also for touched frames |
| `cfg[0x64]`, `0x65`, `0x67`, `0x68` no effect on the idle scan | true but uninformative: the idle period is the 12 ms tick; conversion time untested |
| host I²C read does not slow the scan | not established (idle test, same blindness) |
| touched frames take 12.5 + k × 0.75 ms | better: 7.6 ms + 2 q per marked row, q = 0.771 ms; the vendor image never shows fewer than 4 marked rows |
| `0x95a4(slot, 9)` runs every frame for every tracked point | agreed for matched slots (slot byte 7 = 2) |

---

## 5. What is speculation

- That the groups beyond the finger's own in A come from the `d ≤ −12` branch (supported by the 127 images and
  by the threshold asymmetry, not proven).
- That a marked row costs exactly two conversions and that the callback runs again on the re-scans.
- The cause of the (0,0) candidate (zero-weight centroid or the tracker scratch aliasing the map); the
  150/256 coincidence.
- The meaning of every "ROM only" byte in the table, including `0x2e-0x31` as thresholds and `0x87-0x89` as
  periods.
- That `cfg[0xb4]` is a timing alignment and the conversion length self-calibrated.
- That the 0.2 ms timer unit is a 10 kHz clock; the 12 ms tick itself is solid.
- The CST3xx command numbers for raw and difference output.
- All predicted frame rates: they follow from T ≈ 7.6 ms + 2 q × rows, which is fitted to the present captures
  and one person's finger.

# CST226SE: second review of series 6 / 7 / H and of the false lift-offs with `cfg[0x01]` = 32

Read-only review, 2026-11-29. Nothing sent to a panel, nothing flashed, nothing committed.
Sources: `docs/touch-controller.md`, `docs/touch-config-review-2026-11-29.md`, all finger captures in
`tools/perf/captures/touchfw-sweep-2026-11-29/captures/`, `tools/perf/captures/touch-raw-2026-11-27.txt`,
`fw.dis` (callback `0x0e94`, tracker `0x1086`/`0x1222`/`0x12e0`, report path `0x0568`).
One-off scripts are in `` (`an1.py` … `an11.py`).

Labels: **data** = counted in the captures; **code** = read from the flash disassembly; **inferred** = code and
data fit, the ROM part is not visible; **speculation** = guess.

Definitions used here:

- dropout = one or more reads that are not "pressed" between two pressed reads less than 400 ms apart. This is
  the document's count (it reproduces 18, 2, 4, 0 for F and 25, 16, 18, 12, 11, 15 for H exactly, and the
  "longer than the 0006 bridge" counts 5, 0, 0, 0 and 8, 5, 7, 3, 1, 4).
- phases, in seconds after the first pressed read: rest 1-19, circles 20.6-39.3, light drags 41-54.5,
  edge laps 56-69.
- sensor grid: 8 RX columns along X (pitch 60 units, boundaries at 60, 120 … 420), 13 TX rows along Y (pitch
  36.9 units, boundaries at 36.9 × k). "Corner" = within 15 units of a column boundary and 9 units of a row
  boundary, i.e. the point where four nodes meet.
- bare frame = INT-high to INT-high interval ≤ 12.5 q (9.7 ms): no row was marked for re-scan. The 11.2 ms limit
  of the earlier review is too wide for the edge laps: a finger on row 0 or row 12 has only one neighbour row, so
  its normal marked frame is 14 q (10.8 ms).

---

## 1. Verification of series 6 / 7 / H

### 1.1 What holds (data)

| | A (series 6, 3 runs) | F (7 runs) | H (6 runs) |
|---|---|---|---|
| frame counter, rest | 47.7-49.4 /s | 54.5-62.6 | 68.7-74.6 |
| frame counter, circles | 53.5-54.9 | 61.6-66.2 | 71.0-77.5 |
| INT period p50, circles | 16.5-17.8 ms | 14.7-14.8 ms | 13.1-13.3 ms |
| frame histogram, circles | 18-20 q 36-40 %, > 20 q 55-60 % | 18-20 q 58-67 %, 15-17 q 4-17 % | 15-17 q 46-57 %, 18-20 q 17-32 %, bare 2-21 % |
| largest pressed-to-pressed step without a lift | 4-7 | 4-39 | 9-23 |
| 0.59 × / 0.39 × steps | 0 | 0 | 0 |
| rest, spread per second p50 (max) | 2-5 (4-7) | 2-3.5 (3-5) | 3-6 (5-9) |
| rest, position changes per second | 7-16 | 8-12 | 11-34 |

Speeds, "no snaps", the slightly higher rest jitter of H and every dropout count of the document are confirmed.
F is exactly what the first review predicted (the clusters above 20 q empty out, the minimum stays at 18 q, no
bare frame); H moves the main cluster from 18-20 q to 15-17 q (one row less in the finger's group) and adds bare
frames.

### 1.2 Corrections and things the analysis missed

1. **The dropouts sit on the sensor grid (data, strong).** 72-100 % of all dropouts of A, F and H happen at a
   four-node corner, where 10-15 % of the moving samples lie; 87-100 % are within 15 units of a column boundary
   (reference 25-37 %). The circles of the guide run through the same four corners every lap, (360, 185),
   (360, 295), (420, 221), (420, 258), and the dropouts repeat there lap after lap: last pressed read about
   (345, 290), first pressed read about (370, 297), and so on. They are not random tracking glitches; the
   point is lost where the finger's signal is split over four nodes. This is true for A as well (20 of 20
   dropouts at a corner), so it is a property of the vendor tuning on this sensor, not of today's fields.
2. **The baseline is not stationary across the day (data, strong).** With the same circle path (10-23 corner
   visits per run) the captures of 18:12-20:19 show almost no dropouts: A 2 in 113 corner visits (7 runs), the
   22 captures of series 1-4 with `cfg[0x01]` ≤ 40 together 7. From 21:21 on the same image A (`0x99230e41`) loses the point in 20 of
   41 corner visits, F in 39 of 90. A was also faster in the evening (53.5-55 against 41-51 frames/s). Something
   lowered the finger's signal between 20:20 and 21:20, or raised the noise: power supply or grounding of the
   panel, cable to the Mac, how it was held, finger pressure or skin, temperature, backlight. I cannot tell
   which from the captures. Consequences: (a) "no dropouts / no snaps" results of the afternoon say little about
   the evening condition and the reverse; (b) the baseline effect (20-fold) is far larger than F against H
   (1.7- to 2.7-fold); (c) every comparison has to be interleaved, as series 6 and 7 were.
3. **The size of the H effect is less certain than "two- to threefold".** F varies between 0 and 11 dropouts
   per circle phase on its own (9, 5, 8, 11, 2, 4, 0), H 15, 8, 12, 9, 8, 11. Per run of circles 5.6 against 10.5
   (× 1.9), per corner visit 0.43 against 0.72 (× 1.7), whole 90 s runs 6.0 against 16.2 (× 2.7, F being
   18, 2, 4, 0). A rank test on the circle counts gives p ≈ 0.05-0.07; the series 7 runs alone (4 F, 3 H) cannot
   reach significance. The effect is real (see the bare-frame evidence in section 2), its factor is 1.5-3.
4. **The frame counter overstates what H delivers while moving (data).** A bare frame often produces no
   report: in the circle phase 96.8 % of the marked frames of F and H are followed by a report, but only 66 % of
   the bare frames of H (4 of 30 and 4 of 23 in the two runs with few bare frames, 248 of 292 in the run with
   most). Pressed reports per second: rest F 57.8 → H 71.0 (+23 %), circles F 59.9 → H 65.6 (+9.5 %; the
   counter says +15 %), light drags 64.4 → 67.9 (+5 %). The gain of H for a moving finger is about 6 reports/s,
   1.4 ms of period.
5. **`sweep-summary.py`.** "single unpressed reads" counts only the pattern pressed / one unpressed / pressed;
   60-70 % of the dropouts are two reads (count 1 status 0, then count 0) and are not counted (H shows 3-7 where
   there are 11-25). "rest spread p50" is taken only over seconds whose spread is ≤ 6, so it cannot exceed 6 and
   hides the worst seconds (H has seconds with 9). "resting" seconds of H are partly classified as moving for
   the same reason (15 s instead of 18-21 in one run).
6. **Durations.** Unpressed time (lift read to next pressed read): median 70 ms for F and H, 100 ms for A;
   26 % (H) and 22 % (F) exceed 110 ms, 12 % and 17 % exceed 150 ms, 9 % and 13 % exceed 200 ms. "30-180 ms"
   leaves out a tail up to 400 ms. After a dropout the point comes back 34 units away (median; p90 54-61),
   because the controller starts a new touch on the far side of the corner.
7. **One gap in every run is unexplained.** All 18 captures of series 6 / 7 / H have a gap of 450-1325 ms at
   19.5-20.2 s, when the guide switches from "rest" to "circles", in every image including A and G. If Jakub
   lifted and replaced the finger there, it is a real lift. If he kept it down (he reports doing so in the last H
   run, which has a 633 ms gap at 19.5 s), it is the longest false lift in the data and independent of the
   image: a finger that rested 20 s on a column boundary and starts to move. Worth one question to Jakub and one
   capture with the instruction "do not lift between rest and circles".
8. **G (`cfg[0xb2]` = −128)** had 0 dropouts in 16 corner visits between an F run with 9 of 21 and an A run with
   9 of 17. One run, and F also has a run with 0 of 19, so I do not read anything into it; noted because it is
   the only setting of the evening without a dropout.

---

## 2. Why `cfg[0x01]` = 32 adds false lift-offs

### 2.1 What the code says (code)

Callback `0x0e94`, per row and conversion:

- marking: `d = C[node] − sample` on the raw conversion; the row and both neighbours are marked for re-scan when
  `d ≥ 2 × cfg[0x01]` or `d ≤ cfg[0xb2]`. C (`0x20000398`) is an 8-bit snapshot written by this callback only
  while the init flag `0x20000a1b` is 1.
- filter, `cfg[0x98]` = 2: with A1 = previous raw sample (`0x2000044c`) and A2 = previous average
  (`0x200005b4`): `avg = (s + A1 + A2) / 3; out = (3 × A2 + avg) / 4`. The new sample enters the output with
  weight 1/12. Step response per call: 8 %, 44 %, 82 %, 94 %. `cfg[0x98]` = 1 is the median of the last three
  conversions.
- the filter state advances once per call. Both filter modes are built on exactly three samples, and a marked row
  costs exactly two extra conversions (first review). **Inferred:** a marked row is converted three times per
  frame and the callback runs on each conversion, so its output settles inside the frame (82 %); an unmarked row
  gets one conversion per frame and its output trails the input by two to three frames.

Tracker `0x1086` (code): a slot lives on a countdown in byte 7 that the ROM sets on a match; the flash code only
decrements it and frees the slot at 0. There is no table byte in the flash code that lengthens this hold. The
pressed count `0x20000a23` is rebuilt every frame from the live slots.

Report path `0x0568` (code): with a pressed count of 0 a report is still built when `0x20000a66 ≥ cfg[0x28]` and
bit 7 of `0x20000a60` is set; otherwise a release report (count 0) goes out only when `0x20000065` = `0x55` or
`0x20000a1d` = 6; otherwise the frame is silent.

### 2.2 What the data says (data)

- Bare frames exist only in H: 7.6 % of the circle frames, 6.2 % of the light drags, and 1-3 % at rest (19 % in
  the run `…222108`, where the resting finger sat exactly on the column boundary x = 360).
- They are where the signal is split: 18.5 % of the frames at a corner and 17.7 % near a column boundary are
  bare, 4.5 % elsewhere.
- Probability that the next report is a lift: after a marked frame 0.51 % (H) and 0.50 % (F); after a bare frame
  5.3 % (circles) and 2.8 % (light drags). 29 of the 63 circle dropouts of H follow a bare frame directly, 76 %
  have one among the last three reported frames.
- Dropouts that do not follow a bare frame: H 4.7 per 1000 circle frames, F 5.0. **H has the dropouts of F plus
  those that follow a bare frame.** The excess is about 5 per 19 s of circling.
- At rest bare frames cost nothing but jitter: no dropout at rest in any run; the run with 19 % bare frames at
  rest has the highest jitter (spread 6, 34 position changes per second against 8-12 for F).
- Anatomy of a dropout, the same in F and H: the last normal report; one or two frames without any report (INT
  stays high); one more pressed report at almost the old position; in the next frame "1 point, status 0", in
  about two thirds of the cases followed by "0 points"; one or more silent frames; a new touch 25-45 units
  further. In H the first silent frame is typically a bare frame of 9-11 q.

### 2.3 Mechanism

Base mechanism, all images (inferred): at a four-node corner each node carries a quarter to a third of the
finger's signal. The ROM's peak falls under its release threshold for a frame or two, the slot's countdown runs
out and the touch is released; when the finger reaches the next node a new touch starts. The flash noise code
makes this slightly worse: the row correction in `0x068a` takes half the row average off every node below 60
and leaves nodes ≥ 60 alone, so a split finger loses about another 10 % and a centred one nothing (code; the
size depends on the unknown scale of the difference map).

What `cfg[0x01]` = 32 adds (inferred from 2.1 and 2.2): the mark threshold becomes 64 raw counts. A centred firm
finger is about 100 ± 20, a finger between two columns 50-60 per node, at a corner 25-35. With 24 the finger's
rows are marked in every frame (F: 0 bare frames in 7700 circle frames). With 64 they stop being marked exactly
where the signal is weakest, and then the finger is measured with one conversion per row instead of three and
through a filter that trails by two to three frames. In two thirds of these frames the ROM still finds the
point, in one third it does not, and a slot that is already close to its release threshold does not survive
that.

What I cannot decide (speculation): which part of the bare frame does the damage: (a) the single conversion
(no averaging over three), (b) the lag of the filter for a moving finger (at 60-100 units/s the signal changes
by less than 10 % in three frames, so this alone is weak), (c) the ROM treating a frame with an empty mask
differently (no update of the difference rows, or baseline tracking allowed on unmarked rows, which would
absorb a weak finger). The fact that static bare frames are harmless and moving ones are not points to (b) or
(c).

**Consequence for the choice of a value.** The speed of H comes from two things: the finger's second row
(50-60) falls under 64, so the group is three rows instead of four (this is the legitimate part, 18-20 q →
15-17 q), and bare frames. Both come from the same comparison of the same quantity: a second row of a centred
finger and the peak of a finger between two rows are the same 50-60 counts. No value of `cfg[0x01]` can drop
the second row and keep the split finger marked. A value between 12 and 32 gives a share of the speed and the
same share of the bare frames; the single runs of series 2 (16, 20, 24 without `cfg[0xb2]`) already showed no
gain below 32.

### 2.4 The fields named in the task

| Field | Verdict |
|---|---|
| `cfg[0x01]` between 12 and 32 | no decoupling possible (2.3). 24 is a compromise, not a fix. |
| `cfg[0xb2]` | the companion threshold in the callback; already used (−40). It does not mark the finger. −128 was not faster and jittered more. |
| `cfg[0x98]` (2 → 1) | the only table field that changes how an unmarked row is measured: median of three removes most of the lag (one frame instead of two to three). If the damage is (b), H with 1 loses its excess. Already flashed many times (B, C, D), no side effect seen. **Worth one test.** |
| `cfg[0x28]` | applies only when no point is pressed; it gates an extra report, not the pressed reports and not the tracker's decision. Its counter `0x20000a66` is ROM-owned. It cannot keep a point alive. Not recommended. |
| ROM thresholds `cfg[0x2e-0x31]` = 40, 30, 60, 100, `cfg[0x00]` = 37, `cfg[0x02]` = 40 | ROM-only; if `0x2e`/`0x2f` are touch / release, lowering the release threshold is the textbook cure for the corner dropouts of all images. Which byte it is, is speculation; see test 5. |
| a hold or debounce for lifts | none in the flash code or the table that I can see; the slot countdown is set in ROM. The host bridge is the only lift debounce available. |

---

## 3. Recommendation

**Go back to F as the default until one of the tests below changes the picture.** H buys a moving finger +10 %
reports (60 → 66 /s, 1.4 ms) and a resting finger +23 %, where it is not needed, and pays with 1.7-2.7 times the
false lift-offs and visibly more rest jitter. After the 110 ms bridge of patch 0006 H still passes 1-8 false
lifts per 90 s to the application (F: 0-5), each one an ended drag or an unwanted fling. F keeps most of the
day's gain over the vendor image (moving 44 → 64, resting 38 → 58 frames/s) with no bare frame. If Jakub wants
to judge H in real use first, that is defensible: nothing in H is unsafe, and the lifts are the only cost.

Next steps, ranked by expected gain against risk:

1. **Find what changed between 20:20 and 21:20 (no flash).** Same image, 2 % against 49 % lost corner
   crossings. Repeat the 60 s guide with the present image under the conditions that may have differed: panel
   powered from its normal supply against any bench supply, with and without the debug or USB cable to the Mac,
   lying on the desk against mounted or held, firm against normal pressure. Readout: dropouts per corner visit
   (`an7.py`), share of bare frames. If a condition restores the afternoon behaviour, most false lift-offs of
   every image are gone and the F / H question has to be asked again under that condition. Gain: possibly
   everything. Risk: none.
2. **Ask about the 20 s gap and capture it once deliberately (no flash).** See 1.2, point 7.
3. **Host bridge (no flash, not my field, numbers only).** A bridge of 150 ms covers 88 % of the H dropouts and
   83 % of F (110 ms: 74 % and 78 %; 200 ms: 91 % and 87 %). In `touch-raw-2026-11-27.txt` (taps, flicks, long
   presses) no false lift is longer than 121 ms and no real lift-to-touch gap is shorter than 232 ms, so 150 ms
   does not merge double taps there. The bridged point comes back 34 units away (p90 about 55), so the bridge
   needs to smooth that step.
4. **H1 = H + `cfg[0x98]` = 1 (config, low risk).** `tools/touchfw/cstimg.py set <vendor> <out> 0x16b2=0:u16
   0x16b6=65496:u16 0x1605=32 0x169c=1`; expected checksum `0x99072240` (one less than H, as A → `0x99230e40`;
   take the value `cstimg.py` prints). Order F, H1, H, F, H1, H with the 90 s guide. Readout: dropouts per
   corner visit, share of dropouts that follow a bare frame, reports per second, rest jitter. Expectation: about
   one chance in three that the H excess disappears; speed as H. If it works, H1 replaces H; if not, mechanism
   (b) is excluded.
5. **Release threshold, F + one ROM byte (config, moderate risk, speculative target).** One image each on top
   of F: `0x1633=22` (`cfg[0x2f]` 30 → 22); if without effect `0x1632=32` (`cfg[0x2e]` 40 → 32). No-finger gate
   as in series 5 (0 interrupts in 10 s, then 60 s more, because a lower threshold shows ghosts late), then
   three guided runs interleaved with F. Readout: dropouts per corner visit for the non-bare kind. Chance that
   one of the two bytes is the threshold: perhaps one in three. Risk: ghost touches and water sensitivity if it
   is; unknown behaviour if it is something else. Review step required, way back F.
6. **Callback patch "mark only the row itself" on top of F (code, moderate risk).** File `0x0f70`: `09 d0` →
   `09 e0`; `0x0f8a`: `0b d2` → `0b e0` (checked against `fw.dis`: `beq 0xf86` → `b 0xf86`, `bcs 0xfa4` →
   `b 0xfa4`). Today's data raises its rank above any further `cfg[0x01]` value: it is the only way to re-scan
   fewer rows while every row that carries finger signal (≥ 24) stays triple-sampled, so there is no bare frame
   by construction. Expected: groups of 2-3 rows, 14-16 q, about 80-90 frames/s moving and resting. Open
   risk as in the first review (Y error with the row pitch of 36.9 units if single and triple conversions differ
   in scale); H's own data cannot settle that, because in H the neighbours of a marked row are still marked.
   Needs the project's review, `boot-check`, and the slow-drag test across rows.
7. **`cfg[0x01]` = 24 on top of F (config, low risk, low value).** `0x1605=24`, checksum by `cstimg.py`.
   Expect a part of H's gain and a part of its bare frames (2.3). Only worth a run if 4 fails and a compromise is
   wanted; readout is the share of bare frames, which should be near 0 for the value to be acceptable.

On the untested ideas of the first review:

- **Re-scan count bytes (its 3.4): drop.** The callback's two filter modes are both written for exactly three
  conversions (median of three; mean of sample, previous sample and previous average). That makes "two extra
  conversions per marked row" a design constant rather than a table value, and if a byte did reduce it, the
  median would run over one fresh and two stale samples. Nine flashes for a low chance and a doubtful result.
- **Neighbour-marking patch (its 3.3): keep, see 6.** It is now the best candidate for more speed.
- **Tick patch and artificial finger (its 3.5):** the grounded slug is worth making for another reason: step 1
  and every dropout test above depend on how a person draws the circle (F: 0 to 11 per run). A slug on a slow
  turntable or a ruler-guided stylus through one corner gives a lost-crossing rate that needs three runs
  instead of ten.
- **Raw or difference output through `0xD1xx` (its 3.7):** would turn steps 5-7 into arithmetic (signal at a
  corner against the thresholds). Unchanged in risk; more valuable now.

---

## 4. Speculation, collected

- That a marked row is converted three times and the callback runs on each conversion (fits the cost of 2 q per
  row and the three-sample filters; not seen directly).
- Which property of a bare frame loses the point (2.3 a-c).
- That the corner dropouts of A and F are a release-threshold crossing, and that `cfg[0x2e]`/`cfg[0x2f]` are
  those thresholds.
- That the evening session had a weaker signal rather than more noise; the cause of the change.
- The raw signal figures (100 ± 20 centred, 50-60 between two nodes, 25-35 at a corner): derived from the share
  of bare frames at the thresholds 24, 64, 80, 96 in different sessions, not measured.
- All predicted frame rates and success chances.

# CST226SE, third controller review: series P (F vs P) and what is left up to 100-120 Hz

Read-only review, 2026-11-29. Nothing sent to a panel, nothing flashed, nothing committed.
Sources: the seven finger captures and seven no-finger captures of series P
(`tools/perf/captures/touchfw-sweep-2026-11-29/captures/`, `sweep-016b6-65496-u16-*23*` = F,
`sweep-try-F-noneighbour-*` = P), all other finger captures of the day for one cross-check,
`touchmetrics.py`, `fw.dis`, the two earlier reviews, the pre-patch review, the vendor and P images (bytes read only).
One-off scripts: `` … `a14.py`.

Labels: **data** = counted in the captures; **code** = read from the image or disassembly; **inferred** = data and
code fit, ROM not visible; **speculation** = guess.

Phases, seconds after the first pressed read (capture clock is about 4.4 s later): rest 1-19, circles 21-39,
light drags 41.5-54.5, edge laps 56-69, "horizontal" drags 71.5-84. q = 0.775 ms.

---

## 1. Verification of series P

### 1.1 What holds (data)

| | F (4 runs) | P (3 runs) | verdict |
|---|---|---|---|
| pressed reports/s, rest | 51.2, 51.7, 52.8, 51.9 | 68.7, 65.8, 66.9 | +30 %, confirmed |
| circles | 54.1, 56.0, 58.7, 59.7 | 76.3, 79.1, 73.2 | +33 % |
| light drags | 58.5, 47.8, 56.3, 59.8 | 74.7, 72.5, 73.9 | +33 % |
| edge laps | 61.2, 59.2, 62.6, 61.7 | 81.4, 79.8, 74.7 | +29 % |
| frame counter against reports (silent frames), circles | 1-4 % | 4 % | same: the gain is delivered, unlike H |
| frame time, rest (share of frames) | 20 q 35 %, 22 q 26 %, tail 24-50 q | 16 q 34 %, 18 q 32 %, tail 20-32 q | two rows fewer per frame, as designed |
| frame time, moving | 18-19 q 46 %, 21 q 19 % | 14-15 q 49 %, 17 q 17 % | same |
| 0.59 x / 0.39 x snaps, steps > 150 | 0 | 0 | confirmed |
| largest pressed-to-pressed step without a lift | y 15-54 (fast strokes) | y 19-22 | no jump in P |
| reports with 2 points, bad check byte, read errors, counter not monotonic | 0 | 0 | confirmed |
| rest jitter, RMS per 1 s window, X / Y | 0.34 / 0.80 | 0.33 / 1.01 | the whole increase is in Y |
| no-finger capture after each flash (20 s) | 83.03 /s, 0 INT | 83.03 /s, 0 INT | confirmed |
| after the last lift | release at +10 / +28 ms, then silence | identical | no ghost, no stuck touch in 15 s |

Row-pitch ripple (my own method: local linear fit over +-1 row pitch of travel, residual at the centre, folded on
36.9 units, first harmonic; null = 95 % point with shuffled phases): P light drags 0.13 units amplitude (null 0.20),
P "horizontal" drags 0.13 (null 0.23); F 0.13 and 0.54. Per run P stays below 0.6 units amplitude, by direction
and by speed class (120-300 and > 300 units/s) nothing above the null. **No row-pitch ripple, confirmed**, for the
speeds that were driven (see 1.2, point 4). The light-drag phase also runs along raw Y (2900-4600 units of Y path per
run), so there are two phases across the rows, not one.

Rest drift: 2 s means of Y over the 18 s of rest stay within 1.1 units in every P run (F 1.0). No creep.

### 1.2 What the summary missed or states too strongly

1. **"Dropouts unchanged" is true only for the sum; the composition moved (data, small numbers).**

   | dropouts (runs) | F | P |
   |---|---|---|
   | slow circles | 1, 2, 0, 0 = 3 in 57 corner visits (0.05) | 4, 1, 4 = 9 in 55 (0.16) |
   | light drags | 6 in 118 corner visits | 5 in 89 |
   | edge laps, raw Y > 443 (row 12) | 2 in 1015 reads | 7 in 680 reads (5, 1, 1) |
   | edge laps, row 0 / column 0 / column 7 | 0 / 0 / 0 | 0 / 0 / 0 |
   | fast strokes across rows (280-480 units/s) | 2, 5, 3, 4 (0.91 per 1000 units) | 0, 1, 2 (0.26 per 1000 units) |

   All nine circle dropouts of P are at a four-node corner, eight of them at the same one ((340, 285) -> (368, 291),
   corner (360, 295)). Circles: Fisher p = 0.07, per-run permutation p = 0.14; row 12 p = 0.2; fast strokes
   p = 0.1. With 3 against 4 runs no permutation test can go below 0.057, so **nothing here is established and
   nothing is excluded: a threefold rise at slow corner crossings is as compatible with the data as no change.**
   The pooled metric of `compare-F-vs-P-seriesP.txt` hides it because F loses more in the fast strokes. The
   circle phase is the one where H was judged (x 1.9); "unlike H, P does not raise the false lift-off rate" is
   therefore not shown for slow movement, which is what sliders and slow scrolling are.

   Mechanism that would make it real (inferred): at a four-node corner each row carries 25-35 counts, right at
   the mark threshold of 24. In F either row over 24 also marks the other; in P each row stands alone, so one of
   the two finger rows falls back to a single conversion behind the lagging filter in some frames. The same at
   row 12: P runs 12 q frames there (one marked row; 59 %, 19 %, 26 % of the row-12 frames per run, F: 0 %, its
   edge frame is 14 q). The pre-patch review predicted both (items 3.1 and 3.3).

2. **Frames of 11 q and less with a finger down exist in P (data).** 0.6-1.4 % of the moving frames in two runs,
   4.3-6.0 % in run `231349`; F has none. In the pre-patch review a bare frame with a finger was a stop criterion.
   I cannot tell a bare frame (10 q) from a one-row frame minus one (12 q is one row in P) by length alone.
   Against "H-type bare frame": none of the 237 short frames was followed by a lift (H: 5.3 %), and they are spread
   over row and column phase. So I read them as one-row frames, harmless so far, but the criterion should be
   restated for P ("<= 10 q") and watched.

3. **Rest was measured only at a row centre.** All seven rests sit at Y = 237-243, row phase 0.42-0.57 (centre
   of row 6), X 360-378. That is the predicted worst case for threshold flipping, and it shows: P alternates
   16 q / 18 q about 1 : 1, Y changes value 19-21 times per second against 10-16 (F), Y RMS +0.2. Fine as a
   result, but rest at a row boundary, at a four-node corner and in rows 0 / 12 is unmeasured. Edge laps: the
   perpendicular residual inside rows 0 and 12 is 0.9-1.1 units RMS for P against 0.5-0.9 for F; columns 0 / 7
   unchanged (1.1-3.2 both).

4. **No slow drag across rows was driven.** Median Y speed of the cross-row drags is 280-480 units/s (45-77 mm/s)
   in every run; P has fewer than 50 samples below 120 units/s. A scale error between tripled and single rows
   would show at any speed and does not, so the main worry is settled; what is untested is the slow crossing
   (20-100 units/s), where a tail row sits near the threshold for many frames. The run `230202` (F) drew the
   last phase along raw X, so F's ripple reference rests on three runs.

5. **The 0.4-1.1 s gap at 19.5-19.8 s is a real lift (data, answers point 7 of the second review).** During the
   gap the frame counter runs at 110 frames/s (22 per 200 ms), which happens only with no row marked, i.e. no
   finger on the glass; the point returns 35-40 units to the right, on the circle. Not a false lift.
   (P's gaps are longer than F's, 751-1066 against 418-659 ms; with a real lift that is the person, not the chip.)

6. **Nothing in series P tests two fingers, palm, wet finger, reset with a finger down, taps, long holds, or
   anything longer than 105 s.** No report with two points exists in any capture, and `touchprobe` logs one
   point per read, so a two-finger test needs the tool extended (all points of the 28-byte read) or `rawtee`.

7. Method trap, for whoever repeats it: frames that contain a counter read look 1-2.6 q longer than their
   neighbours. That is length-biased sampling (a long frame is more likely to contain the read). Corrected, the
   excess is 0.09 +- 0.18 q for P and 0.73 +- 0.24 q for F: a second, short I2C transaction does not lengthen
   P's frames.

### 1.3 Two findings on the side (data)

- **After every lift the chip free-runs for about 1.8 s (about 200 frames) at 110 frames/s (9.09 ms, 11.7 q)**
  before it returns to the 12 ms tick. Same in every image of the day with `cfg[0xb4]` = 339 (A, E, F, G, H, B, C,
  D, P). The ratio to the idle tick is 0.7556 +- 0.0007 over 14 captures, not 0.750, so it is probably the bare
  scan and not a second timer value (not proven: the counter's 200 ms sampling limits one capture to 0.6 %).
  If it is the scan, the frame counter after a tap **is** the instrument the first review wanted from the tick
  patch.
- `cfg[0xb4]` = 320 (`sweep-016b8-320-u16-finger-182754`): after the lift the counter steps back by 23 and stands
  still for 1 s. That is a reset (watchdog) on a detuned front end. Do not take coarse steps on `0x16b8` again.

---

## 2. What is left between P and 100-120 Hz

### 2.1 Budget (data for the terms, inferred for the model)

Touched frame = 10 q base + 2 q per marked row + (in 13-20 % of the frames) one extra pass.

| P, pooled | q | ms | /s |
|---|---|---|---|
| moving, measured mean | 16.4-16.7 | 12.7-12.9 | 77-79 |
| rest, measured mean | 19.1 | 14.8 | 67 |
| main cluster only (no long frames), moving / rest | 15.2 / 17.0 | 11.8 / 13.2 | 85 / 76 |
| two rows in every frame | 14 | 10.9 | 92 |
| one row in every frame | 12 | 9.3 | 107 |
| no row (free run after a lift, measured) | 11.7 | 9.09 | 110 |

- The extra pass costs +9 q in P and +15 q in F (16 -> 25, 18 -> 27; 20 -> 35, 22 -> 37): 3 q per marked row,
  i.e. the marked rows converted three times again (inferred). What triggers it is in the ROM (speculation:
  the three conversions of a row disagree by more than a limit; finger-injected noise). It is the largest single
  term left: 11 % of the rest rate, 8 % of the moving rate.
- **120 Hz (8.3 ms) is below the bare frame.** No marking rule, threshold or code patch in the callback can
  reach it; only a shorter conversion (q) could, and no field that shortens q is known.
- **100 Hz needs at most 1.5 marked rows per frame and no extra passes**, i.e. the finger's second row measured
  with a single conversion most of the time. That is the regime of H and B, where the dropouts and then the
  snaps come from. A clean configuration ends at about **85-92 reports/s**; P at 75-79 has taken most of it.

### 2.2 Next steps, ranked (gain against risk)

All images on top of P; checksums are the sum rule applied to `0xa7071e41`, take the value `cstimg.py` /
`mkpatch.py` prints.

1. **Validation of P, no flash** (section 2.3). Gain: knowing whether P can stay. Risk: none. Do this before any
   further image; step 2 depends on its T3 / T4 result.
2. **P10 = P + `cfg[0x01]` = 10** (file `0x1605`: `0c` -> `0a`, threshold 24 -> 20; expected checksum `0xa7071c41`).
   The follow-up the pre-patch review named. Purpose: give the corner and row-12 cases back their margin while
   the far neighbours stay unmarked. Expected: a few per cent slower than P (more 16-18 q frames), circle-corner
   and row-12 dropouts back to F's level, less 16 / 18 q flipping at a row centre. Risk: low (config only,
   lower than vendor by 2 counts per LSB, the negative branch is untouched). Run it only if T3 / T4 confirm an
   excess; interleave F, P, P10. If 10 is not enough, 8 (`0xa7071a41`).
3. **P1 = P + `cfg[0x98]` = 1** (file `0x169c`: `02` -> `01`, median of three; expected `0xa7071e40`). In P the
   tail rows are single-conversion rows behind a filter that trails two to three frames; the median trails one.
   Aim: the Y-only rest jitter (+0.2) and the corner dropouts if their cause is the lag. Rate: within +-1 ms of P.
   Risk: low; the field was flashed in B, C, D and `0169c-1` without side effects. One chance in three that it
   changes anything (speculation).
4. **Find the trigger of the extra pass, no flash.** Artificial finger at rest on a row centre, P, five 30 s
   captures: default; `0xD000` read delayed by 5 ms; 7-byte read; counter polling off; panel on its normal
   supply without the cable to the Mac. Readout: share of frames at +9 q (P rest today: 13-20 %). Gain if a host
   or supply condition removes them: rest 67 -> 76, moving 77 -> 84 /s. I give the host timing 10-15 % (the
   length-bias result of 1.2.7 speaks against it) and the supply / grounding condition more (the second review's
   unexplained evening shift is the same kind of quantity).
5. **Conversion time q, the only route to 100 and beyond (config, moderate risk, low hit probability).** First
   validate the instrument once without a flash: the post-lift free run must be 110 /s on P and must not move
   with the host's polling interval. Then one tap per image with the images that already exist
   (`sweep-01668-3/12`, `01669-2/8`, `0166b-5/15`, `0166c-6/18`): free-run frames/s and touched-frame q. Then
   `cfg[0xb4]` (`0x16b8`, u16) 338 and 340 only, never further than +-2 without the previous step being clean.
   Every per cent of q is a per cent of rate in every frame. Risk: analog timing, so lower signal-to-noise, ghost
   reports, and the reset seen at 320; no-finger gate 60 s, way back P or F. Whether any of these fields shortens q
   is speculation.
6. **P + `cfg[0x01]` = 16 or 20** (thresholds 32 / 40; `0xa7072241` / `0xa7072641`). The only config step toward
   the 12 q frame: expected 82-88 /s. I rank it low: P is already marginal where the signal is split, and this
   moves the threshold into the 25-35 counts of a corner and toward the 50-60 of a row boundary, which is H's
   mechanism without H's neighbour marking as a safety net. Only if T3 / T4 come out clean for P, only with six
   runs per arm, never 24 or more.
7. **Timer tick patch (`0x0240`: `3c` -> `32`).** No longer needed as an instrument if 1.3 holds. As a feature it
   buys 1 ms of mean touch-down latency and shrinks the watchdog window from 290 to 241 ms. Not recommended.
8. **Further code changes (speculation, higher risk).** A hysteresis in the mark (mark at >= 24, keep a row that
   was marked in the previous frame down to about 16) would stop the 16 / 18 q flipping and the corner unmarking
   without marking neighbours. It needs new code (the two unreferenced functions `0x0b1e` and `0x0c32` give the
   room) and a per-row state byte: a real patch with its own review, not two bytes. Worth it only if P10 fails.
   The extra pass and the base scan are in the ROM and cannot be patched.

Not worth a flash: `cfg[0xb2]` beyond -40 on P (a negative hit now costs one row, 2 q), `cfg[0x66]`,
`cfg[0x9c]`, `cfg[0x28]`.

### 2.3 Tests before P is trusted for daily use

Interleaved with F where a comparison is meant; six runs per arm or the artificial finger, because 3 against 4
runs cannot show a threefold change in a rare event.

- **T1 soak.** 10 min idle with the frame counter: 0 interrupts, 83.0 /s in every 1 s window, counter monotonic
  (a step back or a 1 s standstill is a reset). Then 10 min with the grounded slug resting on a row centre:
  0 dropouts, Y drift of the 10 s means below 2 units, free run and return to 83 /s after removal, no report
  afterwards; touch the same place and one row beside it within 2 s and compare the position with a fresh touch
  (stale baseline under the unmarked neighbour rows: speculation that it can happen, cheap to exclude).
- **T2 two fingers** (tool must log both points): same column, 1, 2 and 3 rows apart (37, 74, 111 units of raw Y,
  i.e. side by side on the screen), held 10 s, pinched together and apart, one finger still and one circling;
  control: same row, 1-3 columns apart. Count frames with 1 point while 2 are down, identity swaps, merged
  position. Then five fingers and a flat palm (hold-off of about 60 frames expected, no ghost afterwards).
- **T3 slow corner crossings.** The circle guide, six runs per arm, or the slug on a turntable path through a
  four-node corner. Readout: dropouts per corner visit in the circle phase only. Fail: P above 2 x F.
- **T4 edge rows.** Slow light laps along raw Y > 443 and < 37, 30 s each. Readout: dropouts per 1000 units,
  perpendicular RMS, share of 12 q frames. Fail: as T3.
- **T5 slow straight drags across rows** along a ruler at about 20 and 100 units/s, both directions, ripple fold
  on 36.9 units. Fail: more than 1.5 units amplitude above F.
- **T6 rest positions.** 5 s each at a row boundary, at a four-node corner, in row 0 and row 12: Y RMS, share of
  frames at 12 q or below, dropouts (must be 0 at rest).
- **T7 taps.** 20 at row centres, 20 at row boundaries: first reported position against the mean of reports 3-5,
  Y against X.
- **T8 wet fingertip; rebind (chip reset) with a finger on the glass, lift, touch again after 2 s.** These are
  open for F as well (`cfg[0xb2]` = -40).
- **T9 the real chain.** Driver bound, `wallview-touch`, a day of use with the false-lift count of the host
  review as the readout.

---

## 3. Speculation, in one place

- That the circle-corner and row-12 dropout excess of P is real, and its mechanism (single conversion of a row
  that sits at the threshold).
- That 11 q frames in P are one-row frames and not bare ones.
- What triggers the extra pass, and that it is a triple re-conversion of the marked rows.
- That the post-lift free run is the bare scan and not a second tick.
- That any table field shortens q; the hit probabilities and the expected rates of steps 2-6.
- That a stale baseline can form under unmarked neighbour rows.
- Aside, not followed up: with X drifting slowly (20-40 units/s) during the Y strokes, the X residual folded on the
  60-unit column pitch has 5-6 units amplitude in F and P alike, and under 1 unit at 430 units/s. It may be the
  hand's stepwise movement rather than the sensor; a slow straight drag along X would tell.

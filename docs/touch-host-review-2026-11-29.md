# Host-side review: false lift-offs with H, patch 0006, wallview-touch at ~74 Hz

Read-only analysis, 2026-11-29. Inputs: `touchfw-sweep-2026-11-29/captures/*finger*.txt.gz` (H: 215052, 215633, 220206, 221840, 222108, 222347; F 90 s: 214806, 215340, 215920, 220459), `touch-raw-2026-11-27.txt` (vendor config, flicks and taps), patch 0006 and `wallview-touch.c` from `origin/claude/project-thread-brfduo`. Scripts: `` (`ep.py` episodes, `sim.py`/`sim2.py` kernel and daemon models, `st*.py`, `trav.py`, `old.py` statistics).

Method limits: the kernel and daemon were modelled in Python from the source (hold, rejoin, velocity fit; no coast, blend or tap-radius special cases), not run. Ground truth for "real lift" is inferred: no return, or a gap of 450 ms or more at a guide phase change or with a far landing. Everything is one person's finger, slow guided motion; there are no taps or flicks in any H capture.

## 1. What the dropouts look like

Phases, time from the first read: rest 0-19.5 s, circles to 39.5 s, light drags to 54.5 s, edges to 70 s.

**Shape.** Every unpressed episode is one of two patterns:

| pattern | H | F |
|---|---|---|
| one read (count 1, status 0), then pressed again | 28 | 11 |
| count 1 status 0, then a read with point count 0 (the release report), then silence until the next press | 95 | 30 |

The release report follows the unpressed read after 16-26 ms (p50 18.2 ms H, 18.7 ms F; one outlier 131 ms). In the vendor-config capture that 0006 was designed on it came 28-123 ms later (median 46 ms). This is the central change: the faster firmware sends the count-0 report before the finger comes back.

**Length**, first unpressed read to next pressed read (add about 10 ms for last pressed to next pressed):

| gap | H (6 runs) | F (4 runs) | reading |
|---|---|---|---|
| under 30 ms | 20 | 4 | false |
| 30-60 | 19 | 8 | false |
| 60-110 | 33 | 9 | false |
| 110-150 | 13 | 1 | false |
| 150-200 | 3 | 0 | false |
| 200-500, mid-phase, jump under 80 px | 10 | 5 | probably false (same places and jump as the short ones) |
| 485-1300 at about 19.7 s (rest to circles), jump 40-52 px | 6 of 6 runs | 4 of 4 runs | unknown: a lift on the new instruction or a loss when a rested finger starts to move; worth one run where the finger deliberately stays down |
| phase changes at 39.8 and 54.8 s (jump 140-430 px), end | rest | rest | real |

Short false dropouts (under 200 ms): H 88 (p10/p50/p90/max 23/69/128/179 ms), F 22 (29/52/100/113 ms). So the docs' "30-180 ms" holds for these, but there is a tail of 200-500 ms that no reasonable debounce covers.

**Where.** None at rest in any of the 10 runs. In the circle phase they sit at fixed places: crossing x of about 345-377 at the top and bottom of the circle, and y of about 215-270 on its right side, in both directions. x = 360 and y = 240 are multiples of 60 px, the pitch of an 8-node axis, so this looks like the signal splitting between two nodes and falling under the touch threshold (speculation; fits H = lower margin = more dropouts; a firmware-side question for threshold or hysteresis fields).

**Positions around them.** The reported position stalls before the dropout and reappears ahead: jump p10/p50/p90/max 17/28/47/72 px in H (F 23/31/53/104, the 91 and 104 px ones in a fast swipe), while the fitted speed just before is only p50 68 px/s. The speed implied across the gap is p50 400-490 px/s against a real finger speed of 40-120 px/s. The jump is always along the direction of travel. Slower fingers give longer dropouts (path speed under 50 px/s: p50 171 ms; 50-400 px/s: p50 62-77 ms).

**Before a lift.** Time since the last coordinate change: false p50 10, max 62 ms. Path travelled in the 500 ms before: false min 15 px (H), 19 px (F); the lifts after the rest phase 5-16 px; taps in the 2026-11-27 capture 0-1 px. Real re-touches in the 2026-11-27 capture come 232 ms or more after the lift (taps 232-960 ms, flicks 338 ms or more).

## 2. Patch 0006 on this data

**Finding: 0006 does not bridge "two unpressed frames within 110 ms". It bridges only the single-read pattern.** The driver registers its slots with `INPUT_MT_DIRECT | INPUT_MT_DROP_UNUSED` (checked against v6.18). On the count-0 read no loop runs, `cst3xx_keep_contact()` is not called, and `input_mt_sync_frame()` drops the kept slot at once. `CST3XX_MAX_UNPRESSED_FRAMES = 2` is never reached, because the controller never sends a second read that still lists the finger. The branch's own `docs/touch-controller.md` says this ("a real lift is reported one read later"); the newer sentence under "False lift-offs with H" and its counts (8, 5, 7, 3, 1, 4 for H; 5, 0, 0, 0 for F) describe a time-only rule that the code does not implement. My time-only model reproduces those counts (7, 5, 6, 2, 1, 5; 5, 1, 0, 0); the code as written gives:

| pipeline | H: false lifts reaching the output, per run | H total of 98 | F per run | F total of 27 |
|---|---|---|---|---|
| mainline driver, no daemon | 25, 16, 18, 12, 11, 16 | 98 | 20, 3, 4, 0 | 27 |
| 0006 as coded, no daemon | 19, 13, 14, 7, 7, 12 | 72 | 13, 2, 1, 0 | 16 |
| 0006 as coded + daemon defaults (today) | 13, 11, 11, 4, 5, 7 | 51 | 10, 1, 1, 0 | 12 |
| time-only kernel keep 110 ms (what the doc assumed) | 7, 5, 6, 2, 1, 5 | 26 | 5, 1, 0, 0 | 6 |
| time-only kernel keep 150 / 200 / 300 ms | | 13 / 10 / 4 | | 5 / 5 / 3 |

So with H about 8.5 false lifts per 70 s of touch still reach the browser today, not 1-8. 0006's share fell from 16 of 21 dropouts (vendor timing) to 28 of 123 (H), because the release report now arrives after 18 ms instead of 46 ms. Its cost fell too: a real lift is delayed by about 18 ms (p90 26 ms), not 46 ms.

Why the daemon lets 51 through (model): 44 times `holds()` refuses the hold, 7 times the 80 ms hold expires. The refusals come from the speed test: `HOLD_PX_PER_S` 60 / `START_PX_PER_S` 150 on a fit over the last three samples, which now span about 27 ms and sit on the stalled position (p50 68 px/s, often 12-50).

## 3. Proposed bridging rule

Put the long bridge in the daemon, not in the kernel. A kernel keep of 150 ms hands the daemon a lift that is 150 ms older than its last sample: `holds()` fails `HOLD_RECENT_MS` (100) and `coast()` fails `COAST_AFTER_MS` (85), so the output stands still for 150 ms and then lifts with no velocity. That is the dead-fling case already documented once in `docs/performance.md`. The daemon can keep moving (coast), check position and blend the jump. "Three frames, 150 ms" in 0006 would also change nothing unless the count-0 read is kept as well.

Rule (daemon):

1. A contact that has not moved recently (path under about 12 px in the last 500 ms, or never left the tap radius) lifts at once. No dropout was seen at rest, so taps and long presses pay nothing.
2. A contact that moved is held for T = 150 ms from the lift event, whatever the fitted speed.
3. It rejoins when the finger comes back within about 60 px plus slack of the last position, ahead of or beside the motion (existing `along` test).

Model on the captures (hold when moved, no speed test):

| daemon hold / rejoin | H leaks of 98 (per run) | F leaks of 27 | delay of a real lift after motion |
|---|---|---|---|
| today (80 ms, 30 px, speed test) | 51 (8.5) | 12 | 22 ms, 102 ms when held |
| 110 ms / 60 px | 17 | 6 | about 130 ms |
| 150 ms / 60 px | 13 (2.2) | 6 | about 170 ms |
| 200 ms / 80 px | 11 | 4 | about 220 ms |
| 250 ms / 80 px | 5 | 4 | about 270 ms |
| 300 ms / 80 px | 3 | 4 | about 320 ms |

Of the 13 left at 150 ms, 10 are the 200-500 ms tail. No real lift was merged in any variant (26 in H, 15 in F), and in the 2026-11-27 capture the nearest real re-touch is 232 ms after a lift, on a tap, which rule 1 never holds. 150 ms is the knee; 250 ms buys 8 more of 98 at 100 ms more delay on every drag release and starts to approach real re-touch times. A distance gate is not needed for the data at 150 ms (no real re-touch that early) but costs nothing at 60 px in H (largest false jump 72 px, one case; F needs speed slack for its 91 and 104 px jumps in a fast swipe); keep it as protection against a second finger reusing id 0.

## 4. Review at ~74 Hz

Input cadence with H while moving: read interval p50 13.2 ms, p90 19.5, p95 21.8, p99 31.4; 1.2 % over 30 ms. I²C read 3.62 ms (p99 3.98), so event timestamps lag the INT edge by a steady 3.6 ms with little jitter.

Patch 0006:
- Correct as far as it goes; locking, per-slot deadline, landing pre-frame and error paths look right. HZ 250 makes 110 ms 108-112 ms.
- The 110 ms timer and the 2-frame limit are now nearly dead code (in H the count-0 read came later than 110 ms once in 95 two-read episodes). Comment and docs describe more than it does.
- A timer-released lift is stamped 110 ms after the last sample, which disables the daemon's hold and coast for it (110 > `HOLD_RECENT_MS` 100, > `COAST_AFTER_MS` 85). Rare today, but any widening of the kernel keep makes it the normal case.

wallview-touch:
- `velocity()` and `HISTORY 4`: three samples were about 45 ms at 44 Hz and are about 27 ms now, so 1 px quantisation is a larger share of the fit and the hold decision sees only the stall. A time window (samples of the last 45-50 ms, up to 5-6) restores the old baseline.
- `holds()` speed thresholds: the main leak, see above.
- `REJOIN_PX` 30: equal to the median jump (28 px), and the slack term uses the stalled speed (limit about 33 px). Few rejections in the model once the hold is granted (3), more with F's fast swipe.
- Gap blend: of the 28 dropouts that 0006 bridges in H, 27 reach the screen as one step (jump p50 27, max 48 px): 23 have a gap under `GAP_BLEND_MIN_MS` 60 and most jump less than `REJOIN_PX` 30. At 74 Hz a 30 ms gap is already abnormal (1.2 % of intervals), so the 60 ms floor that protected normal 60-75 ms reports at 44 Hz is no longer needed.
- `LATENCY_MS` 16: now longer than the input period, so the output is almost always pure interpolation, prediction hardly ever runs (it is capped at the last interval, about 13 ms), and the lag is 16 ms plus 3.6 ms read. Scaled with the period, 16 × 13.2 / 22.7 is about 9-10 ms.
- `MAX_GAP_MS` 150, `PREDICTION_MS` 30, `PREDICT_EASE_MS` 100, coast settings: nothing found that the rate breaks.
- 120 Hz output against 74 Hz input and a 60 Hz display: fine; vblank mode stays the better A/B.

## 5. Recommendations, ranked

1. **Fix the documentation of what 0006 does and of the H leak rate** (certain). "False lift-offs with H": 0006 bridges 28 of 123 dropouts; about 8.5 per run reach the browser with H, 3 with F. This changes the H-or-F decision input.
2. **Daemon `holds()`: replace the speed test for contacts that moved** (data-backed, model 51 to about 13-17 leaks). Hold when the contact left the tap radius and its path over the last 500 ms is 12 px or more; keep `age_ok` and the tap-radius rules as they are. Needs a longer history or a running path counter (`HISTORY` 4 holds 40 ms). Quick trial without code: `WALLVIEW_TOUCH_HOLD_PX_PER_S=0 WALLVIEW_TOUCH_START_PX_PER_S=0` in `/data/wallview/touch.env` (side effect: a drag that ends at rest is also held; harmless but 80-150 ms later).
3. **`WALLVIEW_TOUCH_LIFT_MS` 80 to 150** together with 2 (data-backed; alone it only moves 51 to about 46). Verify fling feel on the panel: the touch-end of a flick comes up to 150 ms later while the coast keeps moving. Speculation: a shorter hold above about 400 px/s would keep flings as they are; the captures have too few fast strokes to size it.
4. **`WALLVIEW_TOUCH_REJOIN_PX` 30 to 60**, and compute the rejoin slack from a windowed speed, not the stalled three-sample fit (data-backed for H, small effect).
5. **Gap blend for kernel-bridged dropouts**: `WALLVIEW_TOUCH_GAP_BLEND_MIN_MS` 60 to 30 and a jump threshold of its own of about 12 px, or better a deviation from the extrapolated position (data-backed for the count, 27 unblended steps of about 27 px in 6 runs; feel is speculation, check with `wallview-touch-replay` on the H captures).
6. **Do not widen the kernel keep.** Leave 0006 as the one-read bridge it is, or drop its dead parts (frame limit) when next touched. If a kernel-only solution is ever wanted, it must keep kept slots alive through the count-0 read (call the keep for every active slot with `unpressed` set when `touch_cnt` is 0) and stamp nothing late; the daemon then needs `HOLD_RECENT_MS` and `COAST_AFTER_MS` above the keep time. Not recommended.
7. **`velocity()` over a 45-50 ms window** instead of three samples (reasoned, not measured; replay first).
8. **A/B `WALLVIEW_TOUCH_LATENCY_MS` 16 against 10** (speculation on feel; about 6 ms less lag, prediction active on roughly a third of ticks as at 44 Hz).
9. **Captures still missing for H**: taps and double taps (does a light tap drop out, how soon does a real re-touch come), flicks (dropout length at speed), and a run where the finger stays down across the rest-to-circles change (the 485-685 ms loss in 10 of 10 runs). The 200-500 ms tail and the fixed locations are a firmware question (touch threshold or hysteresis); the host cannot remove them without making every drag release 300 ms late.

## 6. Addendum: taps that misfire (drift during a tap)

Input: `raw-taps.bin` (H, evdev of the Hynitron device): 36 contacts, 31 taps (91-188 ms, p50 138 ms) and 5 drags. Checked also against the drags in that file and the non-tap contacts of `touch-lab-2026-11-29/*/raw-events.txt.gz` (script `x2/slop.py`). The circle captures are raw `D` lines without `ABS_MT_TOUCH_MAJOR` and hold only long contacts, so they say nothing about a contact's first 200 ms.

**Tap drift** (largest distance from the landing point): p50 4, p90 16, max 21 units. Over 8 units: 8 taps; over 10: 6; over 13 (the daemon's tap radius): 5; over 16: 3; over 20: 1; over 24: 0. The drift is monotonic over the whole tap (a rolling fingertip), not only at the end: 0, 3, 9, 12, 15, 17, 21 units at 0, 17, 34, 66, 86, 93, 120 ms in the worst one.

**Freezing on low touch major is not the fix.** Freezing at the first frame with major 2 or less (after a peak of 4 or more) removes at most 4 units; taps over 13 units go from 5 to 3 and the three over 16 stay. And it would hurt: in the light drags of the same capture 42 % of all frames have major 2 or less (14 % have 1), and one drag runs at 1-3 for its whole length.

**Speed does not separate them either.** The drags in the capture pass 13 units after 42-119 ms and 24 units after 83-139 ms; the worst taps pass 13 units after about 70-90 ms. A tap is only known when it lifts.

**Rule: a time-limited touch slop in the daemon.**

- From the landing, emit the landing position only, while the contact is younger than `SLOP_MS` = 200 and has stayed within `SLOP_PX` = 24 units of the landing point.
- A lift inside the slop goes out at the landing position, with no motion ever sent: the browser sees a clean tap whatever its own tap threshold is.
- When the contact passes 24 units, or reaches 200 ms, the slop ends for good for that contact and the output catches up through the existing blend offset (no step). After that the daemon behaves as today.
- Not for a second finger, and not for a contact that lands within about 300 ms and 60 units of a held or just-released moving contact (a leaked false lift must not freeze a drag for 200 ms; with the fixes of section 5 these get rarer).

Check of the values:

| | result |
|---|---|
| 31 H taps | 31 of 31 stay inside 24 units and 200 ms (today 5 leave the 13-unit radius, 8 move more than 8 units) |
| drags in `raw-taps.bin` | start 41 ms later (p50; max 43 ms) than with a 13-unit threshold |
| touch-lab non-tap contacts (273 over 5 sessions) | start p50 0-18 ms, p90 33-48 ms, max 88 ms later |
| small precise drags (contacts that never pass 24 units: 92, 6, 11, 8 per session) | released by the 200 ms limit, so at most 200 ms after landing; their motion is not lost, only blended in |

24 units leaves 3 units of margin over the worst tap, and 200 ms 12 ms over the longest; 20 units would still let 1 tap of 31 through, 16 units 3. If the start delay of fast drags is felt, 20 units / 180 ms is the fallback. Open: one person, 31 taps; the browser's own tap threshold was not read from source, which this rule makes irrelevant for taps but not for the moment a drag starts scrolling.

Rank: between 2 and 3 of section 5 (it fixes a wrong action, not a visual flaw).

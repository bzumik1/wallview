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

## Second host review: config P and commit 279104b

The tap capture (raw-taps) was recorded with controller config H.


Read-only work, 2026-11-29. Nothing was run on the panel, nothing flashed, nothing pushed.

## Method and limits

- The real daemon code was replayed, not a Python model. `wallview-touch-replay.c` from the worktree was built twice (including `wallview-touch.c` of 279104b and of 0ce6512) with one addition: a dump of every output down, up and position. Built and run in a temporary directory of the local Lima VM (removed afterwards). Both unit-test binaries pass (`ok`).
- Kernel 0006 is the harness's own model (`REPLAY_KEEP_UNPRESSED=1`: a read that still lists the finger with status 0 is kept, the count-0 read releases). "0006 off" is the mainline driver.
- Captures: P = `sweep-try-F-noneighbour-finger-{230646,231349,232103}`, F = `sweep-016b6-65496-u16-finger-{230202,230958,231701,232414}` (series P, same guide, interleaved) and the four F runs of series 7. Taps: `raw-taps-final.D.txt` (82 taps, 5 drags; already behind 0006; I could not establish which controller config it was recorded with).
- Ground truth is inferred as in the earlier review: a dropout under 200 ms is false, a longer one is a real lift unless it is 200-500 ms, mid-phase and lands within 80 px.
- One person's finger, guided slow motion. There are almost no fast strokes in the P/F captures, so everything about flings below is from a synthetic stroke and is marked as such.
- Scripts and dumps: `` (`an.py`, `an2.py`, `sweep.txt`, `dumps/`, `sw/`, `syn/`).

## 1. Replay results

### False lifts, real-lift delay, steps (defaults of each version)

| capture set | version | 0006 | false dropouts | reach userspace (per run) | real lifts merged | real-lift delay after a drag, p50 / max | largest output step per run | steps over 20 px |
|---|---|---|---|---|---|---|---|---|
| P (3 runs) | 0ce6512 | on | 24 | 9 (4, 0, 5) | 0 of 15 | 18 / 172 ms | 45, 46, 39 px | 6 |
| P | 279104b | on | 24 | **1** (1, 0, 0) | 0 | **172** / 239 ms | 45, 24, 23 px | 5 |
| P | 0ce6512 | off | 24 | 17 (8, 2, 7) | 0 | 0 / 87 ms | 12, 16, 14 px | 0 |
| P | 279104b | off | 24 | 4 (3, 0, 1) | 0 | 154 / 156 ms | 32, 25, 23 px | 6 |
| F series P (4 runs) | 0ce6512 | on | 24 | 5 (0, 2, 3, 0) | 0 of 21 | 18 / 120 ms | 39, 30, 23, 37 px | 12 |
| F series P | 279104b | on | 24 | 3 (0, 1, 2, 0) | 0 | 170 / 195 ms | 29, 21, 18, 16 px | 3 |
| F series 7 (4 runs) | 0ce6512 | on | 22 + 5 long | 7 + 5 | 0 of 15 | 18 / 102 ms | 76, 17, 19, 6 px | 4 |
| F series 7 | 279104b | on | 22 + 5 long | 1 + 5 | 0 | 172 / 176 ms | 34, 10, 9, 6 px | 3 |

Delay is measured from the first unpressed read. "5 long" are the 200-500 ms dropouts that no version bridges.

Reading:
- The fix does what it was built for: 9 to 1 leaks on P, 12 to 6 on F series 7, and no real lift merged anywhere (also none in the tap capture or the 2026-11-27 vendor capture).
- The price is that **every lift after a drag now comes about 170 ms after the finger left** (18 ms kernel wait for the count-0 read + 150 ms + one tick), where it was 18 ms for a slow drag and about 100 ms for a fast one.
- All four remaining leaks of 279104b with 0006 on are **rejoin rejections, not hold refusals**: the finger comes back 74, 97, 111 and 138 px away. Three of them are in the edge phase, where the controller reports a staircase along the edge: the position sticks, an unpressed read follows, and the position reappears one node pitch (56-74 px, up to 111 px in a faster stroke) further on. The fitted speed at that moment is about 0, so the limit is the bare 60 px.
- The 45 px step that remains in P (run 230646) is a dropout bridged by 0006: last sample, one kept read, new sample 67 px ahead 29 ms later. 29 ms is just under `GAP_BLEND_MIN_MS` 30, so it is not blended. At P's 12.4 ms period a single lost read gives a gap of 25-31 ms, i.e. it sits exactly on the new threshold.

### Taps (82 taps, raw drift p50 3, p90 16, max 21 px; 11 drift 13 px or more)

| version | one down and one up per tap | output travel during the tap p50 / p90 / max | taps with travel over 10 px | up delayed by a hold | delay of those |
|---|---|---|---|---|---|
| 0ce6512 | 82 of 82 | 3 / 19 / 57 px | 14 | 21 | 80-87 ms |
| 279104b | 82 of 82 | 3 / 19 / **82** px | 14 | 21 | 82-87 ms (10 taps under 13 px), **111-158 ms (the 11 that drift 13 px or more)** |
| 279104b, `SLOP=1` | 82 of 82 | 0 / 0 / 0 px | 0 | 0 | 0 |

The 11 drifting taps are the ones that already misfire. In 279104b they pass `reach >= PREDICT_TRAVEL_PX`, so they are held by the path rule for 150 ms instead of 80, and 7 of them coast for the whole hold: output travel 28-57 px before, 36-82 px now. That is a regression for exactly the taps the owner complained about. With the slop on none of them moves at all and none is delayed.

### Release in motion (synthetic: constant speed, 12.4 ms reports, unpressed read, count-0 read 18 ms later; 0006 on)

| finger speed at lift | 0ce6512: up after / output speed in the last 33 ms / distance past the last sample | 279104b |
|---|---|---|
| 100 px/s | 105 ms / 0 / 1 px | 171 ms / 0 / 1 px |
| 300 px/s | 105 ms / 200 px/s (0.67) / 23 px | 171 ms / 160 px/s (0.53) / 35 px |
| 450 px/s | 105 ms / 320 (0.71) / 35 px | 171 ms / 240 (0.53) / 54 px |
| 600 px/s | 105 ms / 480 (0.80) / 49 px | 171 ms / 360 (0.60) / 74 px |
| 800 px/s | 104 ms / 600 (0.75) / 64 px | 112 ms / 600 (0.75) / 72 px |
| 1000 px/s and more | same in both (the 80 px coast limit ends it first) | |

Between about 200 and 700 px/s the longer hold lets the coast decay further: the touch ends with roughly 0.55 of the finger's speed instead of 0.7-0.8, and 50 % further past the point where the finger left. Expected effect (speculation, not measured in WebKit): shorter flings for medium-speed swipes, and more overshoot when a slider is released while moving.

## 2. Code review of 279104b

Correctness of what is there: the trail ring, `recent_path()`, the option plumbing, the `tap_hold` default (taps keep 80 ms whatever `LIFT_MS` is) and the slop state machine are consistent, and I found no crash, overflow or stuck-contact path. Two fingers and palms are unchanged: `multi` and "another contact is down" still disable the hold, a second finger cancels the slop with a blend. Findings, most important first:

1. **The path sum does not tell a resting finger from a moving one with the dead band off.** In the rest phase of the P captures the summed path over the last 500 ms is p50 10, p90 15, p99 20, max 22 px (F: p50 7, p90 14), because 1 px jitter is added 80 times a second. `HOLD_PATH_PX` 12 is exceeded 39 % of the time on P (19 % on F). So after any contact that once moved 13 px, a lift at rest is held 150 ms at random, and the statement "drag, rest, lift is immediate" (unit test with a perfectly still finger) does not hold on the panel. Measures that do separate (rest max against false-lift minimum, P): path counted only in steps of 4 px or more from an anchor point: 9 against 17 px; bounding-box extent: 7 against 14 px. Change `add_sample()` to add to `path` only when the position is 4 px or more from the last counted point. Until then `WALLVIEW_TOUCH_HOLD_PATH_PX=24` is a stopgap (no change in leaks on P or F series P; F series 7 has false lifts down to 18 px of path, so not for F).
2. **Drifting taps are held longer and coast further** (table above). Either enable the slop, or do not coast a contact younger than about 250 ms, and give contacts younger than that the tap hold.
3. **The hold also lengthens the coast** (synthetic table above). Split it: 150 ms when the contact is not coasting (fitted speed under `COAST_PX_PER_S`, output frozen, costs only the late up), about 100 ms when it coasts. In the debug traces of all 11 P and F runs, 7 held lifts with a fitted speed of 150 px/s or more rejoined, after 27, 27, 30, 49, 55, 78 and 89 ms; the 16 slower ones after 22-138 ms. So the split would cost nothing on this data (small n).
4. **`GAP_BLEND_MIN_MS` 30 sits on the gap of a single lost read at P's rate** (25-31 ms). Lower it to 20; the deviation test of 12 px already keeps normal reports out. Replay: largest step on P 45 to 31 px with 0006 on, nothing else changes.
5. **Rejoin limit against the staircase.** `REJOIN_PX` 60 plus slack from a fitted speed that is about 0 rejects jumps of 74-138 px. `REJOIN_PX=100`: leaks P 1 to 0, F series P 3 to 1, no merge in the tap capture, the vendor capture or any real lift here. The cleaner fix is the second half of the earlier recommendation: slack from the speed over the path window, not from the stalled three-sample fit.
6. **`REJOIN_BEHIND_PX` has no effect when the fit is 0**, which is the usual case at a dropout: `along` is then 0 and the contact may come back 60 px in any direction, backwards included. Use `dir_x/dir_y` as the direction when the speed is 0 and the contact is not a tap. Low risk today (no re-touch under 232 ms in any capture).
7. **Leaks cascade.** After a leaked lift the new contact starts with `reach` 0, so the next dropout in the same staircase is judged by the old speed rule and leaks too (P run 230646 with 0006 off: three in a row at 59.5-59.8 s). A contact that lands within `SLOP_NEAR_MS`/`SLOP_NEAR_PX` of a moving lift could inherit `moved`/`reach`.
8. **`HOLD_RECENT_MS` 100 now includes 0006's 18-28 ms.** Four lifts with a path of 32-93 px were refused because the last coordinate change was 104-126 ms old. None of them is among the leaks counted above, so no change is needed now; it becomes the limit if the controller stalls longer before a dropout.
9. **Gap blend extrapolates over `min(gap, interval)`**, not the gap. A fast real drag that loses one report (1000 px/s, 35 ms gap, 22 px deviation) is blended too, which adds a short lag (the offset decays by 0.7 per tick, about 50 ms). Harmless visually; use the full gap if fling velocity is found to suffer.
10. Slop (off by default): a short quick flick that stays within 24 px and 200 ms is emitted as a tap at the landing point, with no motion; 24 px is 5 % of the screen. If the slop expires between two ticks and the lift arrives in that window, `release()` emits the last position, a step of up to 24 px in the lift frame (window of one tick, rare). Unit tests cover the main paths.
11. Behaviour changes that the unit test had to follow: a second touch within 150 ms and 60 px of a moving lift is now the same contact (test moved from 55 to 80 px); every drag release 150 ms instead of 80 ms.
12. Deployment trap: `S35wallview-touch` sets `WALLVIEW_TOUCH_LIFT_MS` from `/data/wallview/touch-lift-ms` and sources `/data/wallview/touch.env`. A value left there (80) silently undoes the new default. Check both files on the panel before judging the fix (not checked, read-only).
13. Repository rule: the commit mixes the daemon change with `guided.html`, `serve.py` and `controls.html` (one problem per PR).

Timer and resampling at 80 Hz input: nothing breaks. `HISTORY` 4 spans about 37 ms, enough for a 16 ms latency; the output stays pure interpolation with `LATENCY_MS` 16 (prediction is capped at one input interval). The three-sample velocity fit now spans 25 ms and is noisy; after this commit it only decides coast, rejoin slack and the tap rule.

## 3. Parameters at ~80 Hz (P: read interval p50 12.4, p90 16.7, p99 27.2 ms; F in the same series: p50 15.6 ms)

Replay of 279104b on P, 0006 on (`an2.py`); "error" is the distance of the output from the raw path at each tick, mostly lag:

| setting | leaks | largest step | error p50 / p95 | jerks | stalls |
|---|---|---|---|---|---|
| defaults | 1 | 45 px | 1.73 / 9.3 px | 51 | 53 |
| `GAP_BLEND_MIN_MS=20` | 1 | 31 | 1.73 / 9.3 | 51 | 49 |
| `REJOIN_PX=100` | 0 | 45 | 1.73 / 9.3 | 53 | 53 |
| `LIFT_MS=110` / 200 / 250 | 2 / 1 / 1 | 45 | same | same | same |
| `LATENCY_MS=12` | 1 | 53 | 1.33 / 7.1 | 50 | 69 |
| `LATENCY_MS=10` | 1 | 58 | 1.17 / 5.9 | 62 | 75 |
| `LATENCY_MS=8` | 1 | 62 | 1.00 / 4.8 | 79 | 87 |
| `LATENCY_MS=6` | 1 | 65 | 0.87 / 3.8 | 106 | 122 |
| `GAP_BLEND_MIN_MS=20 REJOIN_PX=100 LATENCY_MS=10` | 0 | 31 | 1.20 / 5.9 | 63 | 71 |

Recommendations:
- **Now, by environment:** `WALLVIEW_TOUCH_GAP_BLEND_MIN_MS=20`, `WALLVIEW_TOUCH_REJOIN_PX=100`. Data-backed on these captures.
- **`LIFT_MS` stays 150.** 110 leaks one more on P and on F, 200 and 250 buy nothing on P and 250 merged one real lift on F.
- **`LATENCY_MS` 16 to 11-12 as an A/B arm, not as a default yet.** About 4-5 ms less lag and a quarter less path error; jerks unchanged at 12 and +20 % at 10, stalls +30-40 %. Below 10 the jerk count climbs fast. With F's slower rate the same change costs much more (jerks 96 to 159 at 10), so it is tied to P. Whether 4 ms is felt is speculation.
- **Prediction:** leave `PREDICTION_MS` 30. It is nearly inactive at latency 16 and becomes active on part of the ticks at 11; no separate tuning is justified by this data.
- **Cadence:** leave `RATE` 120. Vblank mode is the better comparison for 80 Hz input on a 60 Hz display but cannot be judged by replay (speculation).
- **Code changes, in order:** hysteresis path (finding 1), no coast and tap hold for young contacts or slop on (2), split hold (3), windowed rejoin slack (5).

### Kernel 0006

With the fixed daemon 0006 is no longer what bridges dropouts. What it still does:
- adds 18-28 ms to the effective hold. That is the whole difference in the table (P: 1 leak with it, 4 without; with `REJOIN_PX=100`: 0 and 1; the one left without it is a 155 ms dropout that expires at 150 ms). `LIFT_MS=170` without 0006 should give the same result (inferred, not replayed);
- delays every tap and every lift at rest by the same 18-28 ms, where the daemon alone would release at once;
- hides single-read dropouts from the daemon, which then sees only a stale gap and cannot hold, coast or reliably blend it (the 45 px step).

Recommendation: do not widen it and do not change it for the blind test (a kernel change is in the risky class and cannot be switched per round). Drop it at the next kernel rebuild together with `LIFT_MS=170`, if nobody needs the panel usable with `touch-resampling` off; if that fallback matters, keep 0006 as it is. Low priority: the gain is about 20 ms on taps and a simpler stack.

## 4. Blind A/B protocol with `tools/perf/touch-lab/`

Controller stays on P, kernel unchanged. The lab starts the daemons itself on the tee device, so `/data/wallview/touch.env` and `touch-lift-ms` do not apply inside it.

Preparation (needs the panel lock and the Start/Done comments in issue #7): copy `wt-fix` to `/tmp/lab/wt-new`, and add three cases to `preset()` in `lab-panel.sh`:

| preset | command |
|---|---|
| `stock` | `/usr/bin/wallview-touch` (0ce6512), exists |
| `new` | `wt-new` with defaults (279104b), exists |
| `new-tuned` | `WALLVIEW_TOUCH_GAP_BLEND_MIN_MS=20 WALLVIEW_TOUCH_REJOIN_PX=100` |
| `new-tuned-slop` | `new-tuned` plus `WALLVIEW_TOUCH_SLOP=1` |
| `new-tuned-lat11` | `new-tuned` plus `WALLVIEW_TOUCH_LATENCY_MS=11` |

Sessions: `LAB_PRESETS="stock stock new new-tuned new-tuned-slop new-tuned-lat11"`, six rounds, order shuffled by `server.py`, labels A-F. `stock` is in twice so the difference between its two ratings shows the noise of the rating itself. Run three sessions on the same day with at least five minutes between them (about 3 minutes per round, an hour in total); the owner must not see the server terminal or `*-order.json`.

Tasks per round: the existing five (`still` 3 s, `small` 4 times, `circles` 6 s, `slider` to 37 and 62 %, `fling` 5 times) and one rating. Two things the versions differ in are not covered, so add two tasks to `lab.js` before the test (their logic exists in `touch-tests/guided.html` and `taps.html`):
- `taps`: 16 targets of 44 px, 6 of them at the edges, counted as hit, miss, moved (pointermove over 10 px) and extra down;
- `edge`: one slow drag along each of the four edges about 10 px from the border, without lifting, counted by downs per stroke.

Ask for a second rating for taps only, since slop can only help there and could only hurt in the other tasks.

Evaluation per round, from `raw.bin`, the markers and the page events with `analyze.py`: downs per intended stroke in `circles`, `small` and `edge`; largest pointer step; delay from the raw up to `pointerup` in `slider`; tap counts; fling distance per swipe (the split-hold question); then the ratings. A preset is adopted if its mean rating over three sessions is higher than both `stock` rounds by more than the two `stock` rounds differ from each other, and no count is worse than `stock`. With one rating per round and three sessions this detects only clear differences; treat a tie as "no preference" and decide by the counts.

Order of adoption suggested by the replay: `new-tuned` should beat `stock` on downs per stroke; `new-tuned-slop` should beat it on taps; `new-tuned-lat11` is the open question; fling distance in `new` against `stock` tells whether the split hold (finding 3) is needed before the fix ships.

## Third host review (2026-11-30): config S and Chromium


Read-only work, 2026-11-30. Nothing was run on the panel, nothing flashed, nothing pushed, no repository file changed.

## Method and limits

- The real daemon code was replayed (not a model): `wallview-touch-replay.c` built against `wallview-touch.c` of 0ce6512, of 279104b and of 279104b + `tools/touchfw/snapfix/wallview-touch-snap.patch`, with the dump of every output down, up and position from review 3. Built and run in a temporary directory of the Lima VM (`/tmp/expert4-work`, removed afterwards).
- Kernel 0006 is the harness's model (`REPLAY_KEEP_UNPRESSED=1`); "mainline" is without it.
- Captures (series S, same guide, interleaved, 120 s `extended-y`): S = `sweep-snap-P-finger-{002247,003043}` (82 and 81 s of touch, read interval p50 11.7, p90 16.5, p99 25 ms), P = `sweep-try-F-noneighbour-finger-{001832,002620,003826}` (p50 12.4 ms), S127 = `sweep-snap-P-01-127-finger-003451` (diagnostic only). Taps: `T-taps` from review 3 (82 taps, recorded with config H, behind 0006). Flings: the synthetic constant-speed strokes of review 3.
- Ground truth is inferred as before: a dropout under 200 ms is false, a longer one is a real lift (no 200-500 ms episode exists in S or P of this series).
- One person's finger, slow guided motion (speed before a false lift p50 150, p90 590 px/s). Two S runs. Review 4 of the controller already notes that S against P is not significant with 2 against 3 runs; nothing below depends on that difference.
- Chromium: facts marked **[source]** were read today in the Chromium main branch (`features.cc`, `ui_base_features.cc`, `linear_resampling.cc`, `scroll_predictor.cc`, `velocity_tracker.cc`, `gesture_configuration*.cc`, `event_switches.cc`, `wayland_touch.cc`). The panel runs Debian's Chromium 156; its binary was not inspected and no flag was tried on the panel. Everything about what Chromium then does with the events is a model built on those sources and is marked **[model]**; **[speculation]** is neither.
- Scripts, dumps and outputs: `` (`an4.py` leaks and steps, `an5.py` dropouts and kernel bridge, `an7.py` taps, `an8.py` 60 Hz frame model, `an9.py` fling velocity, `sweep.txt`, `sw/`).

## 1. Replay of the S captures

### Dropouts in the raw data

| | S (2 runs, 163 s of touch) | P (3 runs, 248 s) |
|---|---|---|
| false dropouts (per run) | 10 (7, 3) | 40 (15, 14, 11) |
| length p10 / p50 / p90 / max | 21 / 43 / 95 / 95 ms | 21 / 44 / 111 / 132 ms |
| landing distance p50 / p90 / max | 32 / 72 / 72 px | 36 / 60 / 73 px |
| with a count-0 read (pass 0006) | 3 | 19 |
| real lifts, nearest re-touch | 13, 493 ms / 92 px | 22, 272 ms / 201 px |

Same shape as in P, only fewer. S did not make them shorter or closer.

### False lifts reaching userspace, real-lift delay, steps

| stack | S: leaks of 10 (per run) | P: leaks of 40 (per run) | real lifts merged | real-lift delay after a drag p50 / max | largest step per run S / P | steps over 20 px S / P |
|---|---|---|---|---|---|---|
| mainline kernel, no daemon | 10 (7, 3) | 40 | - | 0 | - | - |
| 0006, no daemon | 3 (2, 1) | 19 (5, 11, 3) | - | 18 ms | - | - |
| 0006 + 0ce6512 (installed) | 1 (0, 1) | 10 (2, 6, 2) | 0 | 18 / 106 ms | 30, 30 / 33, 24, 24 | 4 / 12 |
| 0006 + 279104b defaults | **0** | 1 (0, 1, 0) | 0 | **173** / 176 ms | 15, 22 / 24, 14, 24 | 2 / 5 |
| 0006 + 279104b tuned (`GAP_BLEND_MIN_MS=20 REJOIN_PX=100`) | 0 | **0** | 0 | 173 / 176 ms | 15, 22 / 24, 22, 24 | 2 / 6 |
| mainline + 0ce6512 | 6 (4, 2) | 21 (6, 10, 5) | 0 | 0 / 87 ms | 11, 22 / 21, 10, 24 | 2 / 3 |
| mainline + 279104b tuned | 0 | 0 | 0 | 153 / 157 ms | 16, 22 / 24, 21, 24 | 2 / 6 |

- Path error against the raw path is the same for both versions (p50 1.6, p95 7.5 px); `LATENCY_MS=11` gives 1.2 / 5.2 px with no more jerks on S (18 against 19) and fewer stalls (19 against 32).
- Lifts at rest are not delayed by either version (18 ms, the kernel's wait).
- On S the tuning changes nothing (there is no leak left to fix); on P it removes the last one. `HOLD_PATH_PX=24` changes nothing on either.
- Snap filter (`SNAP_PX=40`): byte-identical results on S and P (there are no snaps to catch, and it catches nothing by mistake). On S127: steps over 20 px 134 to 73, but the largest step (222 px) stays and stalls rise 59 to 143. It is harmless at the normal `cfg[0x01]` and not needed there.
- S127 (diagnostic): 32 false + 2 long dropouts; 13 leak with 0ce6512, 5 (+2) with 279104b.

### Taps (82 taps, config H capture)

| version | one down and one up | output travel p50 / p90 / max | taps moving over 15 px | up delayed by a hold |
|---|---|---|---|---|
| 0ce6512 | 82 / 82 | 3 / 19 / 57 px | 10 | 21 taps, up to 87 ms |
| 279104b, also tuned | 82 / 82 | 3 / 19 / 82 px | 10 | 21 taps, up to 158 ms |
| 279104b + `SLOP=1` | 82 / 82 | 0 / 0 / 0 px | 0 | 0 |

Unchanged from review 3. The 15 px line is new and matters for Chromium, see 2.

## 2. Chromium as the engine

### What Chromium does with touch [source]

- Scroll resampling is on by default on every platform (`ResamplingScrollEvents`, enabled; predictor `linear_resampling`; touchscreen scrolls only). It takes the last two events and evaluates the position at frame time minus 5 ms, extrapolating at most min(8 ms, half the event interval).
- The resample latency is a feature parameter: `ResampleScrollEventsLatency` (off by default), `mode` `fixed_ms`, `value` -5.
- Pointer and touch move events for page scripts are not resampled; they are coalesced to the frame (rAF-aligned queue). Sliders and cards driven by `pointermove` therefore see the latest event of each frame.
- Fling velocity comes from the browser-side velocity tracker over the last 100 ms of touch moves. It is cleared when no move arrived for 40 ms, and **when the up comes 80 ms or more after the last move**.
- Tap slop is 15 px (DIP; device scale factor is 1 here because the 150 % is page zoom). `--touch-slop-distance=<px>` overrides it on Linux. Double tap is not recognised on Linux, so taps are not delayed.
- Wayland touch events carry the compositor's millisecond time stamp, which Chromium uses.

### The daemon's hold against Chromium's fling [model]

The up of a real lift after a drag arrives 173 ms after the finger left. If the output is frozen during the hold, Chromium sees a gap of more than 80 ms and starts no fling at all. Only the coast keeps moves flowing, and its decay becomes the fling velocity. Velocity that Chromium would compute, as a fraction of the finger's speed (linear fit / quadratic end fit; synthetic strokes, 0006 on):

| config | 100 px/s | 200 | 300 | 450 | 600 | 800 | 1000 and more |
|---|---|---|---|---|---|---|---|
| no daemon | 1 | 1 | 1 | 1 | 1 | 1 | 1 |
| 0ce6512 | 0 | 0.87 / 0.70 | 0.84 / 0.61 | 0.85 / 0.69 | 0.88 / 0.73 | 0.89 / 0.70 | 0.88 / 0.70 |
| 279104b, also tuned | 0 | 0.71 / 0.56 | 0.63 / 0.55 | 0.67 / 0.53 | 0.68 / 0.53 | 0.86 / 0.68 | 0.88 / 0.70 |
| tuned + `COAST_MS=0` | 0 | **0** | **0** | **0** | **0** | **0** | **0** |
| `cr`: tuned + `HOLD_MAX_PX_PER_S=700 LIFT_MS=120 COAST_MS=400` | 0 | 0.86 / 0.72 | 0.80 / 0.80 | 0.83 / 0.74 | 0.85 / 0.76 | 1.00 | 1.00 |

Consequences:
- A "bridge only, no prediction, no coast" mode is the worst choice with Chromium: every fling dies. The same holds for any kernel-level hold of 80 ms or more.
- 279104b as committed shortens flings of 200-700 px/s to about 0.55-0.7 of their speed, more than 0ce6512 does. With WPE this was a suspicion (review 3, finding 3); with Chromium's 80 ms rule it follows from the source.
- `cr` leaks nothing on S and on P with 0006 on (replayed; P with the mainline kernel leaks 3 of 40), delays lifts by 142 instead of 173 ms, and gives fast swipes their true velocity because contacts faster than 700 px/s are not held. `HOLD_MAX_PX_PER_S=500` leaks 3 on P, 300 leaks 5; `LIFT_MS=100` leaks 2 on P.
- Release overshoot of a slider let go in motion (distance past the last raw sample, 300 px/s): no daemon 0, 0ce6512 23 px, 279104b 35 px, `cr` 32 px. The price of any hold with a coast.

### Double resampling: latency against smoothness [model]

Sixty-hertz frames laid over the S captures (moving frames only, four frame phases); lag is the delay that best aligns the frame positions with the raw path:

| event stream | script-driven (latest event per frame): lag, frame-to-frame acceleration rms, frozen frames | native scroll (Chromium's resampler): lag, acceleration rms |
|---|---|---|
| kernel direct (0006) | 6 ms, 3.4 px, 5.4 % | 6 ms, 2.5 px |
| kernel direct, resample latency -8 / -12 / -16 ms | - | 8 ms, 2.2 / 12 ms, 1.9 / 16 ms, 1.75 px |
| 279104b tuned or `cr` (120 Hz, latency 16) | 20 ms, 1.8 px, 3.3 % | 22 ms, 1.8 px |
| same with `LATENCY_MS=11` | 16 ms, 1.8 px, 3.5 % | 16 ms, 1.85 px |
| bridge only at 120 Hz (`LATENCY_MS=0 PREDICTION_MS=0`) | 11 ms, 3.1 px, 5.3 % | 10 ms, 2.75 px |
| bridge only at 500 Hz (`RATE=500` too) | 8 ms, 3.2 px, 5.4 % | 7 ms, 2.3 px |

- The daemon's resampling is not wasted under Chromium: it costs 14-16 ms and buys about 30 % less frame-to-frame roughness for native scrolling and about 45 % for script-driven sliders, which Chromium does not resample at all. Chromium's resampler on top of the daemon's output adds about 2 ms and changes nothing else, so there is no harmful stacking.
- Chromium's own resampler reaches the daemon's scroll smoothness when its latency is raised from 5 to 12 ms, at 12 instead of 22 ms lag. Five milliseconds was chosen for 120 Hz and faster touch; at this controller's 12 ms interval it extrapolates most frames.
- A bridge-only daemon must not quantise to 120 Hz ticks: that is worse than the raw stream for Chromium's resampler. Only a pass-through (or 500 Hz ticks) keeps the raw timing.
- Limits: the finger is slow here, so 1 px quantisation dominates and all differences are 1-2 px per frame. At swipe speed the beat between 81 reports/s and 60 frames/s should weigh more [speculation].

### Taps [model]

10 of the 82 recorded taps travel more than 15 px (raw drift up to 21 px, more when the daemon coasts them). In Chromium such a tap becomes a scroll or a pointer cancel and no click. Either the daemon's `SLOP=1` (output travel 0) or, without the daemon, `--touch-slop-distance=24` (covers all 82 raw taps) removes this. Whether Home Assistant's cards then accept every tap is not verified [speculation].

### Which stack

1. **Recommended: Chromium on wallview-touch 279104b with a Chromium-aware release**, i.e. `cr` plus slop. It is the only stack with no false lift on these captures, the smoother input for sliders, and near-true flings. `/data/wallview/touch.env`:
   ```
   WALLVIEW_TOUCH_GAP_BLEND_MIN_MS=20
   WALLVIEW_TOUCH_REJOIN_PX=100
   WALLVIEW_TOUCH_HOLD_MAX_PX_PER_S=700
   WALLVIEW_TOUCH_LIFT_MS=120
   WALLVIEW_TOUCH_COAST_MS=400
   WALLVIEW_TOUCH_SLOP=1
   ```
   `/data/wallview/touch-lift-ms` must be absent or 120, since it overrides `LIFT_MS`. Optional arm: `WALLVIEW_TOUCH_LATENCY_MS=11` (4-6 ms less lag, same roughness on S).
2. **Minimal mode (bridge only)**: the same six lines plus `WALLVIEW_TOUCH_RATE=500`, `WALLVIEW_TOUCH_LATENCY_MS=0`, `WALLVIEW_TOUCH_PREDICTION_MS=0`, and in `/data/wallview/chromium-args` `--enable-features=ResampleScrollEventsLatency:mode/fixed_ms/value/-12`. Lag 7-8 ms instead of 20-22, no false lifts, the same flings and taps; scrolling as smooth as today if the flag works on 156, sliders rougher. The 500 Hz timer runs only while a finger is down; its CPU cost on the PX30 is not measured [speculation]. A real pass-through (emit on the input report, timer only for hold, coast and blend) is the proper form and a small code change.
3. **Chromium directly on the kernel device with 0006**: `--touch-slop-distance=24 --enable-features=ResampleScrollEventsLatency:mode/fixed_ms/value/-12`. Lowest lag, true flings, no overshoot, simplest stack, but 3 false lifts in 163 s on S (19 in 248 s on P), each ending a scroll or committing a slider value mid-drag. Worth one blind round: with S it may be good enough.
4. **A better kernel-level bridge: not now.** A plain hold of T ms from the first unpressed read needs T = 100 ms for S and 150 ms for P to leak nothing (rejoin within 100 px; no real lift merged up to 200 ms). Without synthesised motion that is over Chromium's 80 ms limit, so it would kill flings; with a coast or a speed gate it is the daemon's still-moving rule set inside a risky-class kernel change. Keep 0006 as it is: it supplies 18-28 ms of the hold and the fallback when the daemon is off.

Flags for `/data/wallview/chromium-args` (one line; the launcher splices it unquoted into `sh -c`, so no quotes or semicolons; put all features into one `--enable-features`):

| flag | effect | status |
|---|---|---|
| `--touch-slop-distance=24` | tap slop 15 to 24 px | [source], not tried on the panel |
| `--enable-features=ResampleScrollEventsLatency:mode/fixed_ms/value/-12` | scroll resampling 12 ms behind the frame instead of 5 | [source] for main; may not exist in 156; effect [model] |
| `--disable-features=ResamplingScrollEvents` | Chromium's scroll resampler off | [source]; expected to save about 2 ms behind the daemon and to make direct-kernel scrolling rougher [model] |
| `--enable-features=ResamplingScrollEvents:predictor/kalman` (or `lsq`) | another predictor | [source] names; effect [speculation], low priority |
| `--enable-features=FilteringScrollPrediction` | one-euro filter on the prediction (off on desktop) | [source]; effect [speculation] |
| `--disable-pinch`, `--overscroll-history-navigation=0` | no pinch zoom from a ghost second contact (S127 had 216 two-point reads), no back swipe | kiosk hygiene [speculation] |
| `--touch-events=enabled` | forces the TouchEvent API | should already be on with a Wayland touch device; check `'ontouchstart' in window` [speculation] |

No environment variable of Chromium, cage or libinput is involved: cage takes every touch device from udev, and the daemon grabs the kernel device, so the stack is switched by `/data/wallview/touch-resampling` and `touch.env` only.

## 3. Blind A/B plan in the touch lab

Controller stays on S, kernel unchanged, engine Chromium. Panel lock and Start/Done in issue #7 as usual. Way back: stop the lab (`lab-panel.sh finish`), remove `/data/wallview/chromium-args` and `/data/wallview/touch.env`, restart the kiosk.

Preparation:
- `wt-new` (279104b) in `/tmp/lab`, and presets in `lab-panel.sh`: `cr` (the five lines without slop), `cr-slop`, `pass-slop` (`cr-slop` + `RATE=500 LATENCY_MS=0 PREDICTION_MS=0`); `raw` and `stock` exist.
- Lab tasks to add: `taps` (16 targets of 44 px, 6 at the edges: hit, miss, pointer cancel), `slowscroll` (drag the list slowly for 6 s without lifting: `scrollTop` per frame, `touchstart` count), and a release-in-motion pass in `slider`. `fling` and its native list exist.
- Check first, not blind: the command line in `chrome://version`; with `--touch-slop-distance=24` the list must start to scroll after 24 instead of 15 px of finger travel (`slowscroll` shows it); with the latency flag the lag of `scrollTop` behind the raw log must grow by about 7 ms. A flag that fails this check is dropped from the plan.

Session A, daemon arms, default Chromium flags, no restart between rounds. `LAB_PRESETS="stock stock raw cr cr-slop pass-slop"`, three sessions on one day. Expected order [model]: `cr-slop`, `pass-slop`, `cr`, `stock`, `raw`.

Session B, Chromium flags. Every round rewrites `chromium-args` and restarts the kiosk, also when the arm repeats, so the restart tells nothing; `--disable-pinch --overscroll-history-navigation=0` in all arms. Ranked:
1. `raw` + `--touch-slop-distance=24` + latency -12 (stack 3) against the winner of A: decides whether the daemon stays at all.
2. `pass-slop` + latency -12 (stack 2) against `cr-slop` with default flags: lag against slider smoothness.
3. `raw` with default flags, twice: the noise reference.
4. Winner of A + `--disable-features=ResamplingScrollEvents`: the double-resampling question; expect no visible difference.
5. `cr-slop` + `LATENCY_MS=11`: only if time remains.

Measures per round, from `raw.bin`, the markers and the page: `touchstart` per intended stroke (`circles`, `slowscroll`, `slider`); fling distance against the raw speed at lift (the hold and coast question); slider value at release against the raw position; tap hits and cancels; delay from the raw up to `pointerup`; per-frame roughness of `scrollTop`; then the rating, with a separate rating for taps. Adoption rule as in review 3: better than both reference rounds by more than they differ from each other, and no count worse. Three sessions detect only clear differences; on a tie the counts and the lower lag decide.

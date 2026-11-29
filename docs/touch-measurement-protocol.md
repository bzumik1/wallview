# Touch qualification protocol: NSPanel Pro 86 (CST226SE, 13 TX x 8 RX, 480 x 480)

Draft 1, 2026-11-29. Written from the existing tools and captures on `claude/project-thread-3bjdnn`; nothing was
run on a panel. Numbers marked **(P)** are provisional limits to be replaced by the first baseline session.
Limits quoted as "OEM-class" are typical Windows-HLK / Android-CTS-style targets from memory, not from a
standard text; treat them as orientation.

Purpose: decide, for a controller image, a firmware patch or a host-side change (kernel patch 0006,
`wallview-touch`), whether it is better, equal or worse than a reference, with differences of 5-10 % resolved
for the continuous metrics, and with no result depending on how one person drew a circle that evening.

## 0. Principles

1. **Three layers, three kinds of stimulus.** Each layer is tested with the stimulus that removes the most
   variance.

   | Layer under test | Tap point | Stimulus | Why |
   |---|---|---|---|
   | L1 controller (image, patch) | `touchprobe` (driver unbound), `D`/`F`/`R`/`C` lines | artificial finger on a jig or gantry | no person, known path, known lifts |
   | L2 host (driver, 0006, daemon) | recorded L1/evdev corpus replayed offline and through uinput | recorded data, bit-identical for every candidate | zero stimulus variance; 5 % is trivial |
   | L3 whole chain (feel, photon) | `rawtee` + page events + camera | artificial finger for latency; human, guided and blind, for feel | only place where a person is needed |

2. **A lift is false by construction, not by inference.** In every L1 test the stimulus stays down for a whole
   *pass*; passes are separated by a lift of at least 2 s. Any unpressed read inside a pass is a false lift.
   This removes the "censored" 200-500 ms tail and the ambiguous 20 s gap of the 2026-11-29 reviews.
3. **Normalise by exposure.** Dropouts are counted per four-node-corner crossing and per metre, never per run.
4. **Every comparison is interleaved inside one session** and bracketed by a sentinel measurement of the
   reference (section 3.3). A result from one session is never compared with a number from another session
   (the 20-fold baseline shift between afternoon and evening of 2026-11-29 is the reason).
5. **Delivered reports, not the frame counter.** The `0xD040` counter is a diagnostic; H showed +15 % on the
   counter and +9.5 % delivered. No-finger counter data says nothing about scans shorter than the 12 ms idle
   tick; rate claims need a touched stimulus.
6. **The unit of analysis is the pass (or block), not the sample.** Confidence intervals are computed over
   passes/blocks.

Geometry used below (verify once with a caliper and write the constant into the session file):
`k = active width in mm / 480`, expected about 0.15-0.17 mm per unit. RX column pitch 60 units (about 9-10 mm)
along X with boundaries at 60, 120 ... 420; TX row pitch 480/13 = 36.92 units (about 5.5-6 mm) along Y with
boundaries at 36.92 x n. "Corner" = within 15 units of a column boundary and 9 units of a row boundary
(definition of the second controller review; keep it).

---

## 1. Metrics

All L1 metrics are computed from `D` lines (`pressed` = points > 0 and status 3) inside pass windows; the L2/L3
equivalents use evdev `SYN_REPORT` frames (`rawtee`) with the same definitions. Positions in units and in mm.

### 1.1 Rate and regularity

| ID | Metric | Definition |
|---|---|---|
| R1 | Delivered report rate | pressed reads inside pass windows / total pass time, per phase (rest, slow 10 mm/s, medium 50 mm/s, fast 200 mm/s). Primary rate metric. |
| R2 | Report interval distribution | pressed-to-pressed read-start intervals inside a pass (gaps that contain an unpressed read excluded and counted under D1): p50, p95, p99, max; share > 25 ms and > 33 ms (two display frames). |
| R3 | Position update rate | reads whose (x, y) differs from the previous pressed read / moving time. Separates "reports" from "new information" (dead band, ROM smoothing holds). |
| R4 | Hold length | longest and p95 run of identical positions while the stimulus moves, in ms and in mm of true travel. |
| R5 | Frame counter rate | `0xD040` delta / time, per phase. Diagnostic only; report next to R1 and report R1/R5 (delivery ratio). |
| R6 | Bare-frame share | INT-high to INT-high interval <= 12.5 q (q = 0.77 ms, fitted per capture) / all touched frames. Diagnostic for row-mark threshold changes. |
| R7 | Idle period | no-finger counter period (expect 12.07 ms). Sanity only: a changed value means the scan exceeded the tick or the clock moved. |
| R8 | Transport cost | read duration (D end - D start) p50/p99; INT fall to read start p50/p99. |

### 1.2 Latency

| ID | Metric | Definition | Ground truth |
|---|---|---|---|
| L1 | Touch-down latency to controller | electrical touch (stimulus edge `S`, section 2.3) to INT falling edge of the first pressed report | switched slug |
| L2 | Touch-down latency to host | `S` edge to kernel timestamp of the first evdev frame with a tracking id (driver bound, `rawtee`) | switched slug |
| L3 | Lift latency to host | `S` release edge to the evdev frame with tracking id -1 (shows the cost of 0006 and of the daemon hold) | switched slug |
| L4 | Touch-down to photon | LED-on frame to first frame in which the screen region under/next to the slug changes, 240 fps video | LED on the stimulus signal |
| L5 | Move latency to photon | lag distance between slug centre and the drawn cursor at constant speed v, divided by v (v >= 100 mm/s) | video, gantry or ruler-guided |
| L6 | Host pipeline latency | evdev kernel timestamp to daemon output event to page `pointer*` event to flip (`flipmon`) | internal timestamps, replay |

Report p50, p95, max and n. Touch-down latency has a uniform component of one scan period (stimulus phase is
random against the 12 ms tick), so the distribution, not one number, is the result. Stimulus period must be
randomised (0.7-1.3 s) so it cannot lock to the scan.

### 1.3 Position quality

| ID | Metric | Definition |
|---|---|---|
| P1 | Accuracy (absolute) | for each of N target positions: mean reported position over 2 s minus jig position. Report (a) raw offset vector mean and max; (b) after a least-squares affine fit of reported to target (removes jig registration and scale): residual per target, RMS and max, separately for centre zone and edge zone (edge zone = within one node pitch of the active-area border). |
| P2 | Linearity | slow straight lines (10 mm/s): perpendicular deviation of every sample from the least-squares line of that pass: RMS, max; plus the amplitude of the component periodic with the node pitch (fit a sinusoid of period 60 units along X, 36.92 along Y). Lines: 3 along X, 3 along Y (node centre, node boundary, edge row/column), 2 diagonals, 2 shallow (about 7 degrees off axis, crosses every boundary slowly). |
| P3 | Along-track linearity | with a constant-speed stimulus: residual of position against a straight line in time (speed wobble), RMS and max; reveals stalls and catch-up jumps. |
| P4 | Jitter at rest | stimulus stationary 30 s per position at three positions (node centre, column boundary, four-node corner): radial RMS about the mean, peak-to-peak in X and Y, position changes per second. No censoring (the present `rest spread p50` only looks at seconds with spread <= 6). |
| P5 | Jitter while moving | high-pass residual of the path (deviation from a 100 ms centred moving line fit), RMS. |
| P6 | Snaps | pressed-to-pressed step, without an intervening unpressed read, that exceeds expected travel (v x dt) by more than 5 mm (about 30 units); plus the ratio test of `sweep-summary.py` (0.59x / 0.39x scaling). Count per metre. |
| P7 | Edge accuracy | P1 and P2 for the edge zone, and "reach": the extreme coordinate reported when the slug centre is at the active-area border and at 0.5 slug diameter inside it (dead margin in mm per edge and corner). |
| P8 | Tap drift | largest distance from the landing position during a contact shorter than 250 ms. Electrical taps give the controller's own drift (slug does not move); human taps give drift including the rolling fingertip. p50, p90, max. |

### 1.4 Contact integrity

| ID | Metric | Definition |
|---|---|---|
| D1 | False lift-offs | any sequence of one or more non-pressed reads, or a pressed-to-pressed gap > 3 x the pass median interval, inside a pass. Count per four-node-corner crossing (primary), per column-boundary crossing, per metre, and per minute at rest. Report the pattern (one read status 0 / status 0 then count 0) and the duration distribution (p50, p90, max; shares > 110, > 150, > 200 ms). |
| D2 | Lost-crossing probability | corner crossings with a D1 event within 15/9 units of the corner / corner crossings. A proportion with a binomial interval; the best single discriminator found so far. |
| D3 | Re-landing jump | distance between last pressed position before and first after a D1 event; p50, p90. |
| D4 | False lifts delivered to the application | same events counted on the daemon's output device and as `pointerup`/`pointercancel` in the page, per corner crossing. The number the user feels. |
| D5 | Signal margin | the largest attenuation step (section 2.2) at which D2 is still < 1 % and the smallest at which touch-down fails. An ordinal "how far from the cliff" reading that makes sessions comparable. |
| D6 | Tap reliability | electrical taps of 30, 50, 80, 120, 200 ms: share reported as exactly one down/up pair; reported duration against true duration. Double taps with gaps of 50-300 ms: share reported as two contacts. |
| G1 | Ghost touches | pressed reports or INT falling edges with no stimulus, per 10 min, per condition (section 3.2 noise conditions included). |
| G2 | Stuck touch | time until release after the stimulus is removed; any contact alive > 500 ms after lift. |
| N1 | Noise immunity | P4, D2 and G1 repeated under each noise condition; result is the ratio to the quiet condition and, for injected noise, the amplitude at each frequency where the first ghost or the first false lift appears. |
| M1 | Two-touch separation | smallest centre distance (12, 15, 20, 30 mm bridge) along X, along Y and diagonal at which two contacts are reported for >= 99 % of a 10 s hold. |
| M2 | Two-touch integrity | with the 30 mm bridge moved along lines and rotated: id swaps, contact count != 2, per metre; P4 for both points at rest; ghost third contact. |

`touchprobe` logs only the first point today, so M1/M2 need the tool change of section 5 or the evdev tap.

---

## 2. Fixtures and stimuli

### 2.1 Artificial fingers

| Item | Spec | Use |
|---|---|---|
| S7 (standard) | brass rod 7.0 mm diameter, 20-25 mm long, flat lapped face, 0.3 mm chamfer; one layer of 0.06 mm polyimide tape on the face if the glass must be protected (then always, and noted) | all tests; the comparison slug |
| S5 | 5 mm, same build | small/light finger, worst case for a 9 x 5.5 mm node |
| S10 | 10 mm | thumb, upper bound; multi-touch pairs |
| S7 pair bridge | two S7 in a printed bar at 12/15/20/30 mm centres, each with its own wire | M1, M2 |
| Sled | printed non-conductive carrier 30 x 30 mm, PTFE or felt feet, slug in a sliding fit so its own weight (plus a 50 g nut on top) rests it flat on the glass | keeps the face flat; force is irrelevant for a rigid slug, tilt is not |
| Ground lead | 0.1 mm^2 very flexible silicone wire, 30 cm, soldered to the slug, to **panel GND** (USB shell or a GND pad), strain-relieved on the sled | "grounded finger" condition |
| Coupling ladder | pluggable series element between slug and panel GND: direct, 100 pF, 47 pF, 22 pF, 10 pF (C0G) | models a person's weaker return path; with D5 gives a margin scale in fixed steps |
| Shim ladder (alternative) | PET film 0.1 / 0.2 / 0.3 mm between slug and glass | same purpose without electronics |

Gate tests for a new slug before it counts (once per slug, 5 min):
- floating (lead open) S7 resting on the glass for 60 s: record whether it is detected at all;
- grounded S7 at a node centre: one stable contact for 60 s, no D1 event, P4 recorded;
- grounded against a real finger at the same three positions: note the ratio of P4 and whether the slug sits
  above or below the finger on the coupling ladder (find the ladder step whose D2 on the rake path matches
  the finger's). That step is the "human-equivalent" setting used for D2 comparisons.

### 2.2 Jigs (3D printed, all register on the panel housing, not on the glass)

1. **Frame**: a bezel that drops over the 86 mm housing with a 0.2 mm fit and carries a 100 x 100 mm
   dovetail or two pins for interchangeable inserts. All inserts index to it, so positions repeat to about
   0.2 mm between sessions.
2. **Grid insert** (P1, P4, P7, D6, L1-L4): holes 7.15 mm for S7 at a 5 x 5 grid plus the special points:
   a node centre, a column-boundary midpoint, a row-boundary midpoint and a four-node corner near the middle,
   and the same four classes in the outermost row/column. Hole centres engraved in units.
3. **Rail insert** (R1-R4, P2, P3, D1-D3): a slot that guides the sled along a straight line; the slot can be
   placed at engraved offsets. Required lines:
   - **Corner rake**: X on a column boundary (x = 240 or 360), travel along Y over at least 10 row
     boundaries: 10+ corner crossings per pass. The main dropout stimulus.
   - **Control line**: same travel at a column centre (x = 270 or 330): boundary crossings without corners.
   - **Row rake**: Y on a row boundary, travel along X (7 corner crossings).
   - Shallow line (about 7 degrees) and both diagonals for P2.
   - Edge lines with the slug centre 3.5 mm and 6 mm from each border.
4. **Circle insert**: a pivot pin and an arm with the slug at r = 15 and 25 mm, centre placed so the circle
   passes through four corners (as the guide's circle did) and, second position, through none.
5. **Hand pacing** for jig runs: a metronome (phone, 60 bpm) and millimetre marks every 10 mm on the rail:
   one mark per beat = 10 mm/s, five = 50 mm/s. Speed is measured afterwards from the data and each pass is
   binned (5-15, 30-70, > 150 mm/s); passes outside a bin are dropped by rule, not by judgement.

### 2.3 Switched slug (electrical taps, latency)

- The grounded S7 sits in a grid hole; its lead goes through a **reed relay** (about 1 pF open, 0.3-0.5 ms
  operate; a 2N7002 only if the open-state gate test passes: the slug must not be detected with the switch
  open) to panel GND.
- A microcontroller (ESP32 or any 3.3 V board, common GND with the panel) closes the relay for a programmed
  duration at randomised intervals and drives an LED with the same signal.
- Time base for L1-L3: the same signal goes to a free 3.3 V panel GPIO, and `touchprobe` (or a small evdev
  companion) logs its edges as `S` lines on CLOCK_MONOTONIC. If no pad is free, L1-L3 are not available and
  L4 (camera) carries the latency comparison; do not improvise with the console UART.
- Relay operate time is measured once (scope, or LED against a photodiode) and subtracted as a constant.

### 2.4 Camera

Phone at 240 fps on a tripod, panel and the stimulus LED in one frame, fixed bright lighting (240 fps modes
drop or duplicate frames in dim light: check frame timestamps with `ffprobe` and discard clips with
irregular spacing). The page shows a full-screen colour change on `pointerdown` (L4) or a 10 mm cursor
disc at the pointer (L5). Resolution is 4.2 ms per event; with n = 30 events the standard error of the mean
is about 1.5 ms. Always measure at the same screen position (the LCD scans top to bottom in 16.7 ms).

### 2.5 Motorised option

Worth it, in this order:

1. **A 3D printer as XY(Z) gantry (preferred, no cost if one is available).** Panel fixed on the bed in a
   printed cradle (heaters off), a printed toolhead bracket with a vertical sleeve in which the slug hangs
   by gravity (so Z only lowers and lifts it, no force on the glass), ground lead to panel GND. G-code gives
   paths repeatable to 0.05 mm, speeds from 1 to 200+ mm/s with known acceleration, taps by Z, unattended
   hundreds of passes. Constant-speed sections must exclude the acceleration ramps (lead-in/out 10 mm outside
   the measured window). The printer is an electrical environment of its own (steppers, earthed frame):
   run G1 with motors energised and idle first, and never compare gantry numbers with hand-jig numbers.
   Each pass starts with a 1 s stationary dwell after touch-down, which also marks the pass in the data.
2. **28BYJ-48 stepper + ULN2003 + ESP32 on the circle insert** (a few euros): up to about 0.2 rev/s, i.e.
   20-30 mm/s at r = 15-25 mm; enough for the slow-circle dropout test, constant speed, unattended.
3. A dedicated touch robot is not justified.

### 2.6 Human finger runs (L3 only, and as realism check)

A finger is used for what a slug cannot do: feel, taps with a rolling fingertip, flings. To make runs
comparable:
- the guided page shows a **moving target** the finger must stay on (speed and path fixed by the page:
  rake line at 10 and 50 mm/s, circle through four corners, circle through none), not a text instruction;
- an explicit on-screen "keep the finger down" between phases and a 2 s countdown lift between passes;
- the page logs target position per frame, so tracking error per pass is known and passes with a mean
  error > 5 mm or a speed outside the bin are excluded automatically;
- same finger, same hand, panel in the stand (never held), other hand in the lap, no contact with the Mac
  or any earthed metal unless that is the condition under test; hands washed and dried 5 min before;
- tap task: 50 taps on 10 targets in page-randomised order (P8, D6), then 20 double taps;
- fling task as in the present lab.

---

## 3. Run design

### 3.1 Session structure

```
warm-up 20 min (backlight fixed, test page shown) 
environment record (3.2) 
sentinel block S0  (reference config, T-sentinel)
block 1: A B   (order randomised by the server, seed logged)
block 2: B A
...
sentinel block S1  (reference config again)
environment record
```

- Controller images (each change is a flash, the chip has limited erase cycles and each flash is a risk):
  default **ABBA** (3 flashes plus the way back). Small effects: ABBAABBA. Never AABB.
- Host-side candidates (no flash, switching is a daemon restart): randomised complete blocks, at least 6
  blocks; L2 replay runs every candidate on the whole corpus.
- Within a block every arm runs the same test list in the same order; a block takes < 15 min so that
  drift inside a block is small against drift between blocks.
- A pass that violates an exclusion rule (speed bin, tracking error, read errors `E`, a second contact) is
  dropped by the analysis script; nothing is dropped by hand. Exclusions are listed in the report.

### 3.2 Environmental controls (recorded for every session, fixed inside a session)

| Factor | Standard condition | Recorded as |
|---|---|---|
| Power | the panel's own mains supply, the way it is installed | `power`: mains / bench 5 V / USB |
| Cables | none except power; captures over Wi-Fi ssh | `cables`: none / UART / USB to Mac (Mac on charger or battery) |
| Mounting | printed stand on a wooden desk, no metal within 10 cm | `mount` |
| Slug return | S7, direct to panel GND (plus the human-equivalent ladder step for D2) | `stimulus`, `coupling` |
| Glass | wiped with isopropanol and dry | checkbox |
| Display | fixed backlight level, fixed test image (mid-grey; the noise test adds white and 1-px stripes) | `backlight`, `image` |
| Temperature | room 20-25 C, SoC temperature from the thermal zone at start and end of each block | values |
| Radio | Wi-Fi associated and idle; no transfer during a pass except the ssh stream | `wifi` |
| Time | wall-clock start of every block | value |
| Operator | none in L1; named in L3 | `operator` |
| Controller | `0xD20C` checksum read before and after | value |
| Host | kernel build id, patch 0006 present, `wallview-touch` commit and environment | values |

Mains safety: the panel carries mains inside. Jigs, slug leads and the gantry touch only the closed unit;
panel GND is taken from the low-voltage connector, never from inside the supply.

Noise conditions (N1), each an ABBA against the quiet standard condition with the reference image first:

1. **Grounding matrix** (this is also the investigation of the afternoon/evening shift): slug direct to
   panel GND; slug to a 30 x 30 cm foil under the desk mat (floating body); slug to mains protective earth
   through 100 pF; each with and without the USB/UART cable to the Mac, Mac on charger and on battery.
2. Display: white full screen at maximum backlight; 1-px black/white stripes; backlight at 10 %.
3. Radio: continuous Wi-Fi transmit (iperf or a large upload) during the pass.
4. Neighbours: a cheap phone charger and an LED dimmer running 10 cm from the panel.
5. Injected: ESP32 PWM (3.3 V square, common GND) through 100 pF into the slug, 10 kHz to 1 MHz in 1/6
   octave steps, 10 s per step at rest and one rake pass per step; record the frequencies with ghosts,
   jitter above 2x quiet, or D2 above 2x quiet. A function generator, if available, adds an amplitude axis.

### 3.3 Sentinel (baseline re-check)

`T-sentinel`, about 4 min, always with the reference image and S7 at the human-equivalent coupling step:
G1 for 60 s, P4 at the three positions (30 s each), 10 corner-rake passes at 10 mm/s, the D5 ladder at the
rake (one pass per step).

- The values go into a control chart file (one row per sentinel, section 4.2). After five sessions the
  limits are mean +- 3 sd of R1 and P4 and an exact binomial 99 % band for D2.
- A session whose S0 and S1 disagree beyond those limits, or by more than a factor 2 in D2, is reported as
  **unstable**: its A/B result is kept as data but not used for a decision.
- A sentinel outside the chart limits at S0 means: stop, find the environmental cause first.

### 3.4 Repetitions and power

Rule of thumb for two arms, alpha 0.05 two-sided, power 0.8: `n per arm = 15.7 x (sd / difference)^2`
(add 2 for small n).

| Metric | Stimulus | Expected sd between passes | n per arm for 10 % | n per arm for 5 % |
|---|---|---|---|---|
| R1, R2 p50 | finger, free | 10 % (seen) | 16 runs | 63 runs |
| R1, R2 p50 | slug on rail or gantry | 1-2 % (to be confirmed in the first session) | 3 | 4-6 |
| P4, P2 RMS | slug | about 10 % | 16 x 30 s | 63 |
| L4 photon | switched slug, camera | about 8 ms on about 70 ms | 16 taps | 63 taps (use 100) |
| L1-L3 | switched slug, GPIO | about 4 ms (scan phase) | 30 taps | 100 taps |

Event counts (D1, D2, P6, G1) do not follow that rule. To detect a ratio r between two Poisson rates needs
about `15.7 / ln(r)^2` **events per arm**: r = 2: 33; r = 1.5: 95; r = 1.2: 470; r = 1.1: 1730. For a
proportion near 0.4, 10 % relative needs about 2400 crossings per arm; near 0.02 about 60000. Consequences:

- with 10 corner crossings per rake pass, a hand jig session (40 passes per arm) resolves a factor 1.5 when
  the lost-crossing rate is high and only a factor 2-3 when it is low;
- 5-10 % on dropouts is reachable only on the gantry (2500 crossings per arm is about 45 min at 50 mm/s)
  and only in a condition where the rate is high (use the coupling ladder to move there: compare at the
  step where the reference loses 20-50 % of the crossings, and report D5 as well);
- finger runs showed over-dispersion (F: 0 to 11 per circle phase), so finger counts are never tested with
  a plain Poisson model.

### 3.5 Blind rating (L3)

The present blind lab (labels A-D, hidden preset order) stays, with these changes:
- every preset appears **twice** per session in a Latin-square order; the rater's repeatability (difference
  between the two ratings of the same preset) is reported and is the yardstick for any difference;
- rating per attribute on 1-7: small slow drags, slider precision, scroll smoothness, fling, taps, overall;
- for a decision between two candidates use **paired forced choice**: X then Y in random order, "which was
  better" per task; 16 pairs need 12 for the same candidate, 20 need 15, 24 need 17 (one-sided binomial,
  p < 0.05). Spread the pairs over at least two days and, if possible, two people;
- the controller image cannot be switched blind by the rater's own hands but can by the server: the rater
  does not see which image a flash step wrote;
- objective data (`rawtee`, page events) is recorded in every rated round, so a rating can be explained.

---

## 4. Data handling and analysis

### 4.1 What to log, always

- Raw: `touchprobe` text (`F`, `R`, `D` with **all** points, `C`, `E`, new `S` stimulus edges, new `T`
  line with CLOCK_REALTIME and CLOCK_MONOTONIC at start and end), or `rawtee` binary for driver-bound tests;
  page JSON (pointer events with `getCoalescedEvents`, target path per frame, ratings); `markers`; video
  files for L4/L5 (kept locally, only the extracted CSV is committed).
- Per session `session.json`: every field of 3.2, `k` (mm per unit), fixture ids, G-code or jig insert id and
  offsets, random seed and realised order, tool commit, operator, free-text notes.
- Per run a row in `runs.tsv`: run id, block, arm (blind label and, after unblinding, config id), test id,
  condition, start/end on the panel clock and wall clock, file names, excluded yes/no and the rule.

### 4.2 Layout

```
local/touch-qual/                         (ignored, working copy)
tools/perf/captures/touch-qual-<date>-<slug>/
  session.json
  runs.tsv
  raw/<run id>.touchprobe.txt.gz | <run id>.evdev.bin.gz | <run id>.page.json
  video/<run id>.photon.csv
  metrics.tsv            one row per run x phase x metric (tidy, written by the analysis tool)
  report.md              section 4.5 template
tools/perf/captures/touch-qual-control-chart.tsv     one row per sentinel
tools/perf/captures/touch-corpus/                    frozen L2 replay corpus with a README and expected lifts
```

No IP or MAC addresses, serial numbers or host names in any of these files (the session script must not
record them); firmware images are named by checksum and field list only, as in the sweep manifest.

### 4.3 Statistics

- **Continuous metrics** (R1-R4, P2-P5, L*): per-block difference B - A; report the mean difference as a
  percentage of A with a 95 % bootstrap interval over blocks (10000 resamples; with fewer than 6 blocks use
  the paired t interval and say so), plus the Hodges-Lehmann median difference. Effect size: difference
  divided by the within-arm sd between passes.
- **Proportions** (D2, D6, M1): pooled counts with a Wilson interval per arm, and the ratio with an
  interval from a block-stratified permutation test (shuffle arm labels inside blocks, 10000 times). Check
  dispersion: variance of per-pass counts over the binomial expectation; above 1.5 the pooled exact test is
  not used, only the permutation over passes.
- **Rates** (D1 per metre, P6, G1): same, Poisson in place of binomial; zero-event arms are reported with
  the rule-of-three upper bound (3 / exposure).
- **Distributions** (D1 durations, D3, P8): quantiles with bootstrap intervals; no means.
- **Ratings**: paired differences against the rater's own repeat difference; forced choice by exact
  binomial.
- One **primary metric per experiment is named before the session** in `session.json` (for example "D2 at
  10 mm/s on the rake, human-equivalent coupling"). Everything else is secondary and reported without a
  verdict unless it crosses a hard gate.
- A change is called **better** when the 95 % interval of the primary metric excludes zero in the good
  direction, **not worse** when the interval lies inside the equivalence margin of the table below,
  **worse** when it excludes zero in the bad direction or a gate fails, otherwise **undecided: more
  blocks**.

### 4.4 Limits

Gates are absolute and fail a candidate alone. Regression margins are relative to the reference in the same
session. All **(P)** values are to be fixed after the first two baseline sessions with image F.

| Metric | Gate (absolute) | Regression margin against reference | Note |
|---|---|---|---|
| G1 ghost touches, quiet and conditions 2-4 | 0 in 10 min each | none allowed | existing 10 s gate stays as a quick pre-check only |
| G2 stuck touch | 0 | none | |
| R1 delivered rate, moving, S7 | >= 55 /s (P) | lower bound of interval > -5 % | OEM-class is >= 100 /s; this sensor/ROM tops out near 110-125 |
| R2 interval p95 / p99 | <= 25 / 35 ms (P) | +10 % | |
| R4 hold while moving at 10 mm/s | max <= 100 ms (P) | +20 % | dead band off |
| P4 jitter at rest, S7 grounded | RMS <= 0.15 mm, peak-to-peak <= 0.5 mm | +10 % RMS | OEM-class stationary jitter <= 0.5 mm |
| P1 accuracy residual after fit | centre <= 1.0 mm, edge <= 1.5 mm max | +0.2 mm | OEM-class 1 mm / 2 mm |
| P1 raw offset | <= 1.5 mm | +0.2 mm | includes jig registration |
| P2 linearity, max deviation | centre <= 0.75 mm, edge <= 1.5 mm | +10 % RMS | plus pitch-periodic amplitude reported |
| P6 snaps | 0 | none | |
| P7 dead margin per edge | <= 1.0 mm (P) | +0.3 mm | |
| D2 lost crossings, S7 direct ground, 10 and 50 mm/s | <= 1 % (P) | ratio upper bound < 1.25 | today's evening state fails this; that is information |
| D2 at human-equivalent coupling | report | ratio upper bound < 1.25 | primary metric for threshold-type changes |
| D4 false lifts reaching the page | 0 in 500 crossings (P) | none | host candidates are judged here |
| D5 margin | >= 2 ladder steps below direct ground (P) | -1 step fails | |
| D6 taps >= 50 ms registered once | >= 99 % | -1 % | |
| D6 double tap, gap >= 100 ms kept apart | 100 % (P) | none | guards the daemon hold |
| P8 tap drift, electrical | p95 <= 1 mm | +10 % | human taps: reported, judged after slop |
| L2 down latency to host | p50 <= 30 ms, p95 <= 45 ms (P) | +3 ms p50 | OEM-class down latency about 25-35 ms to host |
| L3 lift latency to host, after motion | <= 170 ms (P) | +20 ms | the daemon hold is a design cost, cap it |
| L4 touch-down to photon | baseline first | +8 ms p50 | |
| L5 move latency to photon | baseline first | +8 ms | |
| M1 two-touch separation | <= 15 mm X and Y (P) | +3 mm | |
| N1 injected noise | no ghost at 3.3 Vpp via 100 pF at any frequency (P) | no new sensitive band | |

### 4.5 Report template (`report.md`)

```
# Touch qualification <date> <slug>
Question: <one sentence>            Primary metric: <id, condition>         Verdict: better | not worse | worse | undecided | session unstable
Arms: A = <config id, checksum, daemon commit+env>   B = <...>             Design: <ABBA x n, tests, stimulus>
Environment: <power, cables, mount, coupling, temps start/end, backlight, operator>
Sentinel: S0 <R1, P4, D2, D5>  S1 <...>  chart limits <...>  -> stable | unstable

| Metric | A (95 % CI) | B (95 % CI) | B - A or B / A (95 % CI) | effect size | n passes / events | limit | result |
| ...primary first, then gates, then secondary... |

Exclusions: <n passes, by rule>
Deviations from protocol: <...>
What the data cannot say: <one person, one panel, one temperature, n events ...>
Files: <session folder, tool commit>
```

---

## 5. Gaps in the present tools, in priority order

1. **One metrics implementation, exposure-normalised (new `tools/perf/touchmetrics.py`; `tools/touchfw/sweep-summary.py` and `tools/perf/touch-lab/analyze.py` call it).**
   Today three scripts define a false lift three ways (`sweep-summary.py`: only pressed / one unpressed /
   pressed, misses 60-70 %; `analyze.py` `raw_round`: re-landing within 150 ms on slot 0 only; the reviews'
   one-off `an*.py`: 400 ms rule, not in the repository). `sweep-summary.py` also censors rest spread at 6,
   classifies phases by spread instead of by markers, and reports the frame counter as "fps" without the
   delivered rate. The new module implements section 1 once (pass segmentation, grid and corner
   classification, D1-D3, R1-R6, P2-P6), emits `metrics.tsv` rows, and has a test that reproduces the
   reviewed counts (F 18, 2, 4, 0; H 25, 16, 18, 12, 11, 15) from the committed captures.
2. **`tools/perf/touchprobe.c`.** (a) `D` lines carry only point 0 of the 28-byte report: log every point
   (id, status, x, y, and the pressure/size byte) so multi-touch and second-contact exclusions work;
   (b) add the `T` clock-anchor line and the run arguments as a header line; (c) INT edges are found by
   polling the line every 100 us from a normal-priority process: request edge events with kernel timestamps
   (GPIO v2 line events) and run SCHED_FIFO, otherwise edge times carry scheduler jitter that sits in R6 and
   L1; (d) optional second GPIO line for the stimulus signal (`S` lines); (e) an evdev twin of the same
   output format for driver-bound runs so one analysis reads both (or have `touchmetrics.py` read `rawtee`
   binaries directly).
3. **`tools/perf/touch-lab/sweep.html` + `server.py`: the guide.** Text instructions and a countdown are the
   source of the +-10 % and of the unexplained gap at 19.5-20.2 s in all 18 captures. Replace the phases with
   moving-target paths (rake, control line, corner circle, off-corner circle) at fixed speeds, an explicit
   "keep the finger down" transition, 2 s lifts between passes, a tap phase and a fling phase; post every
   phase/pass boundary to `/api/task` so it lands in `markers` on the panel clock (the sweep path writes no
   markers today); log target position per frame and pointer events with coalesced events (WPE delivered
   almost no `pointermove` in the dead-band sessions: check `getCoalescedEvents` and raw evdev as fallback).
4. **`server.py`: session and randomisation.** Generate the block order (ABBA / Latin square) from a logged
   seed for sweeps as well as for blind rounds; write `session.json` (prompt for the manual fields, read the
   automatic ones: `0xD20C`, kernel, daemon commit and environment, thermal zone, backlight); enforce
   sentinel first and last; refuse to record any address or host name.
5. **`tools/perf/panel-touchprobe.sh`.** 120 s cap prevents the 10 min ghost test and long gantry runs
   (raise to 900 with a size check); add a `--name-prefix`/run-id from the session; capture the thermal zone
   and checksum before and after into the header. `tools/touchfw/sweep.sh`: the 10 s `/proc/interrupts` gate
   stays as a pre-check but the qualification ghost test is G1; call `touchmetrics.py`; stop writing a bare
   `next.json` and take the next arm from the session plan.
6. **`analyze.py`.** Marker handling assumes exactly 12 markers per round; false-lift rule to the shared
   definition; add intervals; add D4 (page `pointerup` during a pass) and tracking error against the target
   path; a `compare.py` that renders section 4.5 from `metrics.tsv`.
7. **New fixtures in the repository:** `tools/perf/touch-lab/jigs/*.scad` (frame, grid, rail, circle, sled,
   gantry bracket, parameterised by `k` and the measured housing size) and
   `tools/perf/touch-lab/paths.py` (G-code for rake, lines, circles, tap grid; prints the expected corner
   crossings per pass so exposure is known without inference).
8. **New `tools/perf/touch-lab/photon.py`:** `ffmpeg` crop of two regions (LED, screen patch) to brightness
   per frame, edge detection, latency per event, frame-timestamp sanity check.
9. **New stimulus firmware** (`tools/perf/touch-lab/stimulus/`): relay taps with randomised period and
   programmed durations, LED, PWM noise sweep; a wiring note in `docs/`.
10. **L2 corpus:** freeze `tools/perf/captures/touch-corpus/` (the F and H finger captures, the tap capture,
    the flick capture of 2026-11-27, later gantry captures with known lifts) with a truth file of real
    lifts, and make the replay comparison (`wallview-touch-replay`, on the other branch) report D4, L3 and
    stall/jerk counts per candidate. Host candidates are then compared with zero stimulus variance before
    anyone touches the panel.
11. **`rawtee.c`:** measure once what the grab + uinput hop adds (timestamp in, timestamp out) and state it
    in the captures README; it is in every L3 latency number.

## 6. First steps tomorrow (no flash, image F stays)

1. Write `touchmetrics.py` (gap 1) and run it over the 110 committed sweep captures: per image and phase R1,
   R2, D1 per corner crossing with intervals, and the time-of-day table for image A and F. This turns
   today's reviews into the first rows of the control chart and costs no panel time.
2. Make S7 with a ground lead and the sled; print the frame and the rail insert (corner rake at x = 360 and
   control line at x = 330). Measure `k`.
3. Under the panel lock, image F, 30 min: slug gate tests (2.1); then 10 rake passes and 10 control passes
   by hand with the metronome at 10 mm/s, twice (repeatability: is the pass-to-pass sd of R1 really 1-2 %,
   and what is D2 with a grounded slug?).
4. The grounding matrix of 3.2 (condition 1) with the rake, ABBA per pair, reference image only: this is the
   controlled version of "what changed between 20:20 and 21:20" and decides which condition all later
   comparisons use.
5. One finger capture with the instruction "do not lift between rest and circles" (closes the 20 s gap
   question) and one tap/double-tap capture on F.
6. Decide on the gantry: if a printer is at hand, print the bracket and run G1 with its motors energised
   before any other use.

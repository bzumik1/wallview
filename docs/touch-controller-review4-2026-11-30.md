# CST226SE, fourth controller review: series S (the (0,0) hook)

Read-only review, 2026-11-30. Nothing sent to a panel, nothing flashed, nothing committed.
Sources: the raw captures of series S (`sweep-try-F-noneighbour-finger-00*` = P, `sweep-snap-P-finger-*` = S,
`sweep-snap-P-01-127-finger-003451` = S127), the three P captures of series P one hour earlier (`...-23*`), the two
unpatched 127 captures (`sweep-01605-127-finger-*`), `touchmetrics.py`, `fw.dis` (0x1086-0x1420), `tramp.s`,
`mkpatch-snap.py`, the pre-flash hook review. One-off scripts: scratchpad `e4/` (`a1.py` ... `a8.py`, `d.s`).

Labels: **data** = counted in the captures; **code** = read in the disassembly; **inferred** = data and code fit,
ROM not visible; **speculation** = guess.

Run names: P1-P3 = P at 23:06, 23:13, 23:21 (series P, 105 s guide); P4-P6 = P at 00:18, 00:26, 00:38; S1, S2 = S at
00:22, 00:30. Phases in seconds after the first pressed read: rest 1-19, circles 21-39, light drags 41.5-54.5, edge
laps 56-69, horizontal drags 71.5-84, corner phase 86-101 (on the panel only in S2, S127, P6).

---

## 1. Verification of the series S claims

### 1.1 Numbers reproduced (data)

`touchmetrics.py` on the raw files gives exactly the published table: dropouts P 16, 14, 11 against S 7, 3; delivered
75.4 against 78.7 /s; snaps 0 / 0; S127 98.75 /s, 37 dropouts, 27 snap steps (19 separate snap onsets). The arithmetic
is right. The conclusions drawn from it are not, see below.

### 1.2 "Dropouts -64 %, CI excludes 0": not established (data)

1. **The same image one hour earlier.** P1-P3 are the identical P image with the same guide up to 84 s:

   | run | P1 | P2 | P3 | P4 | P5 | P6 | S1 | S2 |
   |---|---|---|---|---|---|---|---|---|
   | dropouts | 13 | **3** | 8 | 16 | 14 | 11 | 7 | 3 |
   | per corner crossing | 0.151 | **0.029** | 0.151 | 0.193 | 0.250 | 0.125 | 0.109 | 0.034 |
   | per 1000 units of path (4 moving phases) | 0.88 | 0.22 | 0.72 | 1.14 | 1.44 | 0.90 | 0.51 | 0.25 |
   | longer than 110 ms | 0 | 0 | 1 | 3 | 2 | 0 | 0 | 0 |

   P2 is as good as the best S run. P alone spans 3-16 with a variance twice Poisson (mean 10.8, variance 22.2).
   Exact permutation tests: S against the three P of series S, one-sided p = 1/10 (the smallest value 2 against 3 runs
   can ever give); S against all six P, p = 3/28 = 0.11 (count and per-path alike). Welch t on six against two:
   p about 0.12-0.2.
2. **The bootstrap interval is invalid for two runs.** Resampling two runs has three distinct outcomes; the "95 % CI"
   is the range of the two S runs against the three P runs and nothing more. `touchmetrics.py compare` should refuse
   or flag arms with fewer than about five runs and print the exact permutation p instead.
3. **Built-in negative control: the same table says S is 4 % faster, "CI excludes 0".** The hook is at most 11
   instructions in the tracker rule; it cannot change the scan. The frame-time histograms show where the 4 % comes
   from: the share of touched frames of 13 q or less while moving is bimodal per run and not tied to the image:

   | run | P1 | P2 | P3 | P4 | P5 | P6 | S1 | S2 |
   |---|---|---|---|---|---|---|---|---|
   | frames <= 13 q, moving (mean of circles, light, horizontal) | 0.03 | **0.12** | 0.02 | 0.04 | 0.04 | **0.16** | **0.10** | **0.13** |
   | extra-pass share at rest (>= 23 q) | 0.135 | 0.219 | 0.168 | 0.180 | 0.131 | 0.136 | 0.181 | 0.098 |
   | delivered, circles /s | 76.4 | 79.2 | 73.3 | 76.6 | 75.5 | 82.7 | 80.5 | 81.8 |

   Both S runs happen to be "short-frame" runs, as are P2 and P6. A method that finds a significant speed-up from a
   patch that cannot change speed will find a significant dropout change the same way.
4. **The short-frame class predicts the dropouts better than the image does.** Short-frame runs (P2, P6, S1, S2):
   3, 11, 7, 3 dropouts; the others (P1, P3, P4, P5): 13, 8, 16, 14 (permutation p = 2/70). Inside the short-frame
   class: P 3 and 11, S 7 and 3, no difference. What sets the class is unknown (**speculation**: lighter or
   smaller finger contact so that one row carries the signal, or the baseline taken at the reset after each flash; the
   unit of replication is then the flash/boot, of which S has two).
5. **Where the difference sits.** Per phase (P4, P5, P6 | S1, S2): circles 1, 3, 1 | 1, 2 (hot corner (360, 295)
   alone: 1, 3, 1 | 1, 2); edge laps 2, 0, 1 | 0, 1; light drags **7, 7, 5 | 1, 0**; horizontal drags 5, 4, 4 | 4, 0.
   The whole effect is the light-touch phase, the one most dependent on how the finger is held, and P1-P3 had 3, 0, 1
   there. P of series S against P of series P (same image) differs by as much as S against P.
6. **Mains.** The 100 Hz lock of the extra pass is present in every run (Rayleigh power 19-38 at 99.98-100.05 Hz). The
   extra-pass share at rest does not follow the image (S1 0.181, S2 0.098; P 0.131-0.219) nor the dropouts (P2 has the
   most extra passes and the fewest dropouts). Mains explains part of the rate spread (S2), not the dropouts, as
   in the earlier study. Time of day: all five runs lie within 20 minutes, alternating; no trend.
7. **Kind of dropout.** S's ten dropouts have the same signature as P's: a pressed read after a 26-34 ms stall, one
   status-0 read (in a third to a half of the cases also a count-0 read), re-landing 16-45 units further across a
   column or row boundary, same hot corner ((343-347, 290-295) -> (362-367, 288-299)). All ten are at x + y >= 260,
   where the hook's slot condition holds; if (0,0) candidates caused dropouts the hook would have removed these too.

Verdict: **S is not worse than P (holds); "S removes two thirds of the false lift-offs" is not supported.** Most
likely chance plus run class. My estimate that the hook has any real effect on dropouts at `cfg[0x01]` = 12: below
10 % (**speculation**). Please reword the "Series S" paragraph and the state line in `touch-controller.md`
("S (fewer false lifts)").

### 1.3 Corner behaviour (data)

- S2's corner phase contains one tap (7, 27-49), one 3.8 s hold (9-15, 11-37) and one flick (291, 90) -> (11, 22)
  whose largest step is 36 units (L1) per report. The hook needs a step of at least 88 units into the 32-unit box in
  one frame, so **the hook's condition was never reached in the corner test**. The test shows that ordinary corner
  use is unaffected (as designed: slot `0xff` or slot within 150 of the corner), not that the hook's sticky case is
  harmless.
- P6 (no hook) and S127 look the same in that phase. No two-finger contact can be verified: `touchprobe` logs one
  point per read, and S2 has no contact after the flick at all.
- Untested and the only real functional risk of S (pre-flash review, point 4.1): a slot still alive far from the
  corner (hold countdown after a lift, or a dropout / long frame during a fast stroke) while a real touch is in the
  5 mm corner box; the candidate is then rewritten every frame, without a time limit, and the touch is reported at
  the old place until it lifts.

### 1.4 S127: what the hook really does (data, the strongest result of the series)

Snap onsets per second of contact, by sensor column (x pitch 60):

| | columns 0-5 | column 6 (360-419) | column 7 (420-479) |
|---|---|---|---|
| unpatched 127, 18:25 | (3.0 /s in col 5) | 2.2 /s | 2.1 /s (1 s) |
| unpatched 127, 19:09 | (1.7 /s in col 5) | 4.2 /s | 2.6 /s (5 s) |
| **S127** | **0 in 40 s** | **2 in 35 s, both at x = 415 and 419** | **17 in 8.0 s = 2.1 /s** |

The hook removes the snaps completely on columns 0-6 and has no effect at all on column 7. "About ten times fewer"
is an average of these two. The split is by x (column), not by x + y: 49 s at x + y >= 512 on columns 0-6 give zero
snaps, so a 15-bit overflow in the slot sum is excluded. "Ten times fewer than unpatched 127" is also confounded
(other base image A, 60 s guide, six hours earlier), but 0 in 75 s against 2-4 /s needs no statistics.

S127's 37 dropouts: 0.55 per second of movement against 0.05-0.27 for P and S; 10 longer than 110 ms and 8 longer
than 150 ms (P and S: 0-3 and 0-1), i.e. beyond what the host hold bridges. None at rest (108 reports/s, jitter 1.14).
The unpatched 127 runs had 0-1 dropouts next to 100-157 snaps.

---

## 2. Mechanisms

### 2.1 Why the hook would reduce dropouts at `cfg[0x01]` = 12

No supported mechanism.

- (data) P has no snap in six runs: at 12 no (0,0) candidate reaches the tracker in a way that shows, so the hook
  has nothing to act on.
- (data) Where (0,0) candidates are plentiful (unpatched 127) they produce snaps and practically no lifts (0 and 1
  dropouts). A (0,0) candidate is blended, not rejected.
- (data) The dropouts are signal loss where four nodes meet: stall, release, re-landing across the boundary. In such
  a frame there is no candidate at all, the rule is not called (code: `0x1322`, candidate count 0 skips to `0x13be`).
- The only path by which the hook could matter (**speculation**): the rule returns 0 for a far candidate only when
  slot byte 6 is 1 and one of the conditions at `0x128a-0x12d0` holds (code); `0x98ac(1, slot, candidate)` may then
  release the slot. If a (0,0) candidate appeared at a node corner in exactly that state, the hook would turn a
  lift into a hold. Against it: point 7 of 1.2 and the first two bullets.

### 2.2 Why snaps remain on column 7 at 127

Facts: the hook is entered on both tracker paths (`0x135c` trivial mode, `0x139e` general mode; code), and it works
on seven of eight columns. On the last column either its condition fails or the ROM does not take the position from
the table entry the hook rewrites. Candidates:

- **H1, candidate outside the 32-unit box (inferred, about 45 %).** The bogus candidate of an edge column is not
  (0,0) but carries an edge term (the ROM stretches centroids of the last electrode outward). Landing points do not
  settle it: 470-473 -> 286-287 always, 465 -> 291, 469 -> 292 (not monotonic, so the reported x at the edge is not the
  slot's internal x); with a blend weight of 0.407 the implied candidate x is anywhere between 0 and about 45.
  The two column-6 snaps (x = 415, 419) are within 5 units of the boundary and fit a peak on column 7.
- **H2, another path in the ROM for an edge peak (speculation, about 45 %).** `0x98ac` or the edge compensation
  recomputes the position from raw column data or from candidate bytes 4-5 when the peak is on the last column, so
  the rewritten x / y are ignored. Then no condition in the rule can help.
- Excluded (data / code): slot `0xff` (no blend would follow), mode 0 (no live slot), a negative or overflowing slot
  sum, the `x + y >= 150` test.

y ratios on column 7 are 0.55-0.58 instead of 0.59; the finger was moving along the edge at about 250 units/s in all
of them, so I read that as the tracker's prediction, not as a different candidate (inferred).

### 2.3 A refined condition: one diagnostic image, no production change yet

A production change is **not** justified by the data: at 12 the hook is not needed, and for column 7 it is unknown
whether any condition can work. What is justified is one diagnostic flash that separates H1 from H2.

**D127 (diagnostic only, single finger, never the default):** replace the candidate whenever it lies at least
`cfg[0x1c]` (150) closer to the origin than the slot in x + y, wherever it is.

```
ldrh r6,[r0,#14]
ldrh r7,[r0,#16]
adds r6,r6,r7
lsrs r7,r6,#15
bne  1f
ldrh r7,[r1,#0]
subs r6,r6,r7
ldrh r7,[r1,#2]
subs r6,r6,r7
cmp  r6,r4
blt  1f
ldrh r6,[r0,#14]
strh r6,[r1,#0]
ldrh r6,[r0,#16]
strh r6,[r1,#2]
1: movs r7,#14
ldrh r6,[r1,#0]
bx   lr
```

Same hook (`0x126a: 00 f0 89 fb`), same place and length (36 bytes at `0x1980`), same registers (r6, r7 only), no
stack. Bytes, assembled with clang for thumbv6m:
`c6 89 07 8a f6 19 f7 0b 09 d1 0f 88 f6 1b 4f 88 f6 1b a6 42 03 db c6 89 0e 80 06 8a 4e 80 0e 27 0e 88 70 47`.
Expected checksums by the sum rule (my recomputation reproduces S's `0x42098f28`): with `cfg[0x01]` = 127
`0xdb4a14da`, with 12 `0xdb49a1da`; take the value `cstimg.py` prints. Not run through the Thumb interpreter of the
snap-fix work and not independently reviewed: both are required before a flash.

Readout (60 s: rest, 20 s of laps inside the strip x >= 420, circles): column-7 snaps gone -> H1, and a narrow
production condition can be designed from it (S'); still about 2 /s -> H2, the flash-code route is closed for
column 7 and every `cfg[0x01]` that produces bogus candidates stays unusable.

Why D must not stay on the panel: with two fingers, when finger A lifts and finger B lands further toward the
origin within A's hold frames, B's candidate is rewritten for as long as B is down (ghost at A, B never seen).
S has the same defect only inside the 5 mm corner box.

S' (only after D says H1; no bytes yet because the box is unknown): candidate x below the bound D reveals, y < 32,
and `slot sum - candidate sum >= cfg[0x1c]` instead of `slot sum >= cfg[0x1c]`. The last term alone would already
be a small improvement of S: it raises the smallest real step that can trigger the hook from 88 to 150 units per
frame.

---

## 3. Next steps toward 90-100 Hz, ranked

Where S stands: 78-82 delivered reports/s moving, 67-72 at rest. S127 marks the ceiling of this route: 96 moving,
106 at rest. So 90-100 Hz needs mostly one-row or bare frames, which is `cfg[0x01]` of roughly 48 and more
(**speculation**, interpolated from H: +10 % at 32), exactly where bogus candidates and dropouts begin.
Checksums of S + `cfg[0x01]` = N: `0x42098f28 + ((N - 12) << 8)`: 16 `0x42099328`, 20 `0x42099728`, 24 `0x42099b28`,
32 `0x4209a328`, 48 `0x4209b328`.

1. **No flash: make S trustworthy and take the free rate.**
   - Sticky-hold tests on S (section 1.3): (a) two hands, lift mid-screen and tap the raw (0,0) corner as close in
     time as possible, 30 times; (b) 30 fast flicks and 30 fast drag-and-hold strokes into that corner from more than
     25 mm away; (c) two fingers with all points logged (`touchprobe` extended to the 28-byte read, or `rawtee`):
     one finger mid-screen, the other tapping and holding the corner, then lifting the first. Fail = a pressed
     report that stays more than 150 units from the corner while only the corner is touched.
   - Soak: 10 min idle (0 interrupts, counter monotonic), 10 min resting finger or grounded slug, 0 snaps, 0 dropouts.
   - Grounding / battery A/B for the extra pass (`mainslock.py`): the extra pass costs 8-11 % of the rate and no
     firmware can remove it. Gain if it works: about 78 -> 85 moving. Risk none.
2. **S16, S20, S24 against S (config only, low risk).** Expected +2 to +8 % (speculation). Interleaved S, Sx, S, Sx,
   ...; the candidate that survives gets six runs per arm. Stop rules: any snap (add 20 s of laps inside the
   strip x >= 420 to the guide, because the hook does not cover it); dropouts per second of movement above 0.27
   (P's worst run) in two runs; any dropout longer than 150 ms at rest. Risk: P has no neighbour marking, so the
   margin at four-node corners shrinks faster than it did from F to H; snaps on the P base may start below 48.
3. **D127, one flash (section 2.3).** Decides whether anything at 48 and above is reachable. Risk as S (same
   hook, same size), after its own review and interpreter run; single finger only; straight back to S.
4. **Only if D says H1: S' + `cfg[0x01]` 32, then 48.** Expected 85-90 at 32, 90-95 at 48 (speculation). Risks:
   dropouts 1.5-3x (H's result; S127: 0.55 /s with a quarter longer than 110 ms), the sticky case grows with the
   box, snaps chain into frozen positions. Needs the full protocol of section 4.
5. **Not worth a flash:** 127 or 64 as anything but diagnostics; repeating S against P only to settle the dropout
   claim (a real halving needs about 12 runs per arm at this variance; S is harmless at 12 either way).

Honest ceiling: with the extra pass removed and `cfg[0x01]` about 24, 85-88 /s clean is realistic; 90-100 needs
step 4 to succeed and the dropouts to be bridged on the host.

---

## 4. What must be repeated before S (or any successor) is trusted

- **Runs:** at least six per arm, interleaved, operator not told which image is on; analysis by exact permutation
  test over runs, never a bootstrap over fewer than five. Report the short-frame share (<= 13 q, moving) and the
  extra-pass share per run next to every dropout count, and compare inside the same class.
- **Control inside every series:** one metric the change cannot move (frame-time histogram for a tracker patch). If
  it "changes", the series is confounded.
- **Guide:** the corner phase on the panel in every run, plus the sticky-hold items of step 1 and a strip phase on
  column 7.
- **Soak:** 10 min idle, 10 min rest, one hour of normal dashboard use with `rawtee` logging, then count steps above
  150 units without a lift and frozen stretches during movement.
- **Two fingers:** nothing in series S tests them (one point logged). Pinch, two-finger hold, alternate tapping,
  one finger in the (0,0) corner; all points logged.
- **Not covered at all so far:** wet finger, palm, reset with a finger down, the reference panel.

## 5. Side notes

- `touch-snap-fix-2026-11-29.md` ends with "Panel left on P (`0xa7071e41`)"; `touch-controller.md` says S is the
  default since 00:45. One of them needs the correction.
- "Positions cover the whole screen again" at S127 is true (4-474) and follows from 1.4.

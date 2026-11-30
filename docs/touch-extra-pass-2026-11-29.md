# CST226SE: what triggers the extra pass in a touched frame

Read-only analysis, 2026-11-29. Nothing sent to a panel, nothing flashed, nothing committed.
Sources: finger captures in `tools/perf/captures/touchfw-sweep-2026-11-29/captures/` (series P: 3 x P, 4 x F; series 7: 6 x H; all
other finger captures of the day for cross-checks), the 2026-11-27 captures, `fw.dis`, `touchprobe.c`.
Scripts: `` (`h2.py` … `h14.py`, readout tool `mainslock.py`).

Labels: **data** = counted in captures; **code** = read in the disassembly; **inferred** = data and code fit, ROM not visible;
**speculation** = guess.

## 1. Result in one paragraph

The extra pass is **locked to twice the mains frequency (100 Hz)**. At rest, the probability that a frame carries an extra
pass swings from 2-8 % to 24-34 % over the 10 ms mains half-period, in every P, F and H capture of the evening. It does
not depend on host read timing, on a second I2C transaction during the scan, on position, row phase, time since
touch-down or on the image. The controller is re-converting because a conversion was disturbed by mains-synchronous
noise that is present only while a finger (a body) touches the glass. The trigger is therefore in the supply /
grounding / body-coupling path, not in the host protocol, and the first experiment is a supply and grounding A/B, not an
I2C change.

## 2. Evidence

### 2.1 The 100 Hz lock (data, strong)

Method: times of INT-low of all touched frames in the rest phase (1-19 s), frames labelled long (P: >= 23 q, F: >= 30 q),
Rayleigh power of the long-frame times over 20-220 Hz in 0.025 Hz steps, null by shuffling the labels over the same
frame times (keeps the frame-time structure).

| run | long frames | peak | power | null maxima (6 shuffles) | P(long) by 100 Hz phase, 10 bins, min … max |
|---|---|---|---|---|---|
| P 230646 | 168 | 99.98 Hz | 22-25 | 8-12 | 0.02 … 0.24 |
| P 231349 | 260 | 100.03 Hz | 29-31 | 10-14 | 0.04 … 0.34 |
| P 232103 | 201 | 99.98 Hz | 18 | 9-16 | 0.08 … 0.29 |
| F 230202 | 176 | 99.91-99.93 Hz | 10-11 | 9-12 | 0.10 … 0.30 (weakest run) |
| F 230958 | 151 | 99.97 Hz | 19 | 8-11 | 0.05 … 0.30 |
| F 231701 | 167 | 99.98 Hz | 13 | 9-14 | 0.09 … 0.28 |
| F 232414 | 166 | 99.96-99.98 Hz | 29-31 | 9-12 | 0.05 … 0.33 |

- The 100 Hz line is the highest peak of the whole 20-220 Hz spectrum in 6 of 7 runs. Nothing at 50 Hz (both mains
  half-cycles act alike), nothing at the 12.07 ms controller tick (82.85 Hz), nothing at 150 / 200 Hz.
- All six H runs of series 7 show it too (power 10-41 for the extra-pass class), as do F and G of series 6. For A and
  the vendor image the long class cannot be separated cleanly from the negative-threshold groups; the lock is weak
  there (power 1-14) and I do not claim it.
- **It is mains, not a host clock (data).** Against an exact 100.000 Hz reference on the panel's own clock the phase
  of the long frames wanders smoothly within a capture (F 230958, 8 s windows: -144, -83, -27, -1, +41, +28, -5, -11,
  -31, -18 degrees) and the fitted frequency differs between captures (99.94 … 100.04 Hz over 83 s windows, resolution
  0.012 Hz). A crystal-derived source (scheduler tick, PWM; the backlight PWM is 40 kHz) would give one fixed
  frequency and a fixed phase. Mains wanders by a few 10 mHz.
- Vector strength is 0.30-0.43. A susceptible window of 6-7 ms inside the frame smears a perfect lock down to about
  0.4, so the numbers are compatible with **all** extra passes being mains-triggered; the lower bound from the
  min-phase rate is 50-85 % of them.
- The same lock shows on the row marks of the negative branch: in the `cfg[0x01]` = 48 images (19:18-19:28), where
  frames are either bare or carry a negative-threshold group, P(marked) swings 0.47 → 0.86 with the 100 Hz phase
  (power 24-39 for the marked class, 50-60 for the bare class). So the `d <= cfg[0xb2]` hits that series 6 removed
  (F) were mains noise as well: series 6 bought noise margin, not a different scan.

### 2.2 What the extra pass is (data; the mechanism inferred)

- It is one main-loop iteration, not a silent second frame: at rest the frame counter and the INT edges agree to
  0.1-1.1 % while 12-22 % of the frames are long.
- The time sits between INT low and INT high (scan side); INT high → low stays 0.67 ms. The acknowledge wait at
  `0x064c` (code) is on the other side and does not run.
- Size, from frames whose two neighbours are equal: first repeat **+3 q per finger row** (P rest 16/18 → 25/27,
  P moving 14/15 → 20/21, F rest 20/22 → 35/37, F moving 18/19 → 30/31), **every further repeat +5 q** (P rest 27 → 32
  → 37; F rest 37 → 42 → 47 → 52 → 57). The repeat count falls off roughly geometrically (79 : 26 : 3 in P). That is
  a retry loop: convert again until the result is accepted.
- The 5 q step scales with the conversion time: with `cfg[0xb4]` = 360 (q = 1.98 ms) the same ladder appears at
  43/44, 48-50, 53-55, 58-60, 63-65, 68-70, 73-75 q. So the step is five conversions, **not** the flash delay
  `0xd516(5000)` in `0x068a` (which would keep its length). The noise branch of `0x068a` is not the extra pass.
- The review's "+9 q in 13-20 % of frames" undercounts for moving P: two-row frames repeat to 20/21 q, which hide in
  the base cluster. Per frame the rate is about the same at rest and moving.
- Gaps between long frames at rest are geometric (memoryless), only slightly clustered (P: 22 % after a long frame
  against 16 %).

### 2.3 What it does not depend on (data)

| candidate | test | result |
|---|---|---|
| second I2C transaction during the scan | the 200 ms counter read falls at a random time; frames with a counter read 0-4 / 4-8 ms after INT low | P rest 0.16 / 0.11 against 0.17 without; F rest 0.19 / 0.15 against 0.16. No effect (the apparent excess for reads > 12 ms after INT low is length bias) |
| read start delay, read length | constant in level mode (start < 0.2 ms after INT low, read + acknowledge 3.62 ms); long share flat over the 3.5-4.5 ms spread | no effect, but the range is narrow: not tested beyond it |
| late acknowledge | acknowledge always 3.6 ms after INT low, 7 ms before the next report; INT high → low constant | not the trigger |
| time since touch-down | 2 s bins over 18 s of rest | flat (0.16-0.19) |
| position at rest | by reported X, Y; row phase | flat (the few samples at the ends of the drift are noise) |
| row boundary / column phase while moving | deciles | flat |
| speed | steps per report | flat up to 12 units per report; higher only above that (few samples) |
| image | F against P, per frame | same rate (0.176 against 0.173 at rest); H the same |
| dropouts | phase of 147 dropouts (F, H, P) against the local 100 Hz phase of the long frames | no lock (vector strength 0.01-0.21, p > 0.07). The dropouts are geometry (four-node corners), not mains |

After a long frame the next report is more often unchanged in position (0.21 of frames before an unchanged report
are long, 0.10 before a changed one): the repeat does what it is for.

### 2.4 Code facts that bear on it

- The row-mark callback `0x0e94` keeps a pass marker at `0x20000000` (code): set to 0 once per frame in the main loop
  (`0x0346`), raised to the highest row seen, and set to `0xff` as soon as the ROM calls with a lower row than before,
  i.e. on the first repeated conversion of the frame. Only in that state the `cfg[0x98]` filter runs (mode 2: mean
  of the new sample and two history bytes, then 3 : 1 with the older value); in the first pass the history is just
  overwritten with the sample. So the flash code expects the ROM to convert rows more than once per frame and
  filters across those conversions, and the mark comparison runs on every one of them, on the raw sample.
- Nothing in the flash loops on the result; how many repeats happen and why is decided in the ROM (code: the
  callback has no return value that the ROM could branch on, apart from the mask).
- `0x068a` noisy branch: re-baseline request, `0xd516(5000)`, early return when `0x20000001` > 25 and the negative sum
  is below -500 and larger than the positive one. It exists (code) but is excluded as the extra pass by 2.2.
- `cfg[0x21]` (vendor 0): low part enables ROM `0xdfa0`, high nibble skips processing. Not active in any image.
- No noise threshold of the repeat is visible in the flash; if it is in the table it is a ROM-only byte.

### 2.5 Reading (inferred)

The ROM checks each multi-conversion row measurement for consistency and repeats it when the samples disagree. A
touching body couples mains-synchronous common-mode noise into the RX columns (the panel's ground moves against earth
with the rectifier's 100 Hz conduction pulses, or the body carries 50 Hz hum whose slope peaks twice per cycle).
Without a finger there is no such path, which is why idle shows nothing. This also fits the second review's
unexplained evening shift (20-fold change in corner dropouts for the same image) as a change of the same coupling,
although the dropouts themselves are not phase-locked.

Speculation: which of the two paths it is (panel supply against earth, or hum on the body); that the repeat
criterion is a spread limit over the three conversions.

## 3. No-flash experiments, ranked

Common frame: image P, driver unbound by the script, finger or slug resting on a row centre, 30 s,
`tools/perf/panel-touchprobe.sh root@PANEL 30 <name> counter200` (level mode, acknowledge). Readout:
`python3 xp/mainslock.py local/touchprobe/<name>.txt 23 0.7793 15` prints the long share (>= 23 q), the histogram and
the 100 Hz power against a shuffled control. Today's reference at rest: long share 0.14-0.22, power 18-30, control
below 14. Interleave the arms (A B A B), three captures each: the share alone moves between 0.14 and 0.22 run to run.

1. **Supply and earth reference (likelihood 60 %).**
   - a) as today (reference);
   - b) same supply, the free hand firmly on the panel's ground (USB shell or a GND pad) so the body sits at panel
     potential;
   - c) panel fed from a USB power bank on the internal micro-USB port, mains disconnected (the bring-up guide forbids
     230 V on an open panel, so this arm is power bank only), no cable to the Mac, SSH over Wi-Fi;
   - d) as a), every cable to the Mac removed and the Mac on battery, if one was attached today.
   Signature if this is the trigger: in b) and c) the long share falls below 0.03, the 25/27 q peaks vanish, the
   100 Hz power drops to the control; rest rate 67 → about 76 /s, moving 77 → about 84 /s. If only d) clears it, the
   Mac's charger was the source and the installed panel is unaffected.
2. **Body against slug (likelihood 25 % that it separates the paths; run with 1).** Coin on the glass at a row centre,
   wired (i) to panel GND, (ii) to protective earth through 1 MΩ, (iii) held by a person standing on an insulating
   mat and touching nothing else. Signature: (i) clean and (ii) long = common mode between panel ground and earth (the
   supply); (i) and (ii) clean and only a person long = hum carried by the body. This also gives the artificial
   finger the earlier reviews asked for.
3. **Mains-phase sanity check without hardware (likelihood of confirming 90 %, costs one capture).** A 60 s rest
   capture in today's setup; `mainslock.py` with 8 s windows must show the power in every window and a drifting
   phase. Then switch off or unplug nearby loads one at a time (dimmer, LED driver, phone chargers on the same strip)
   and repeat. Signature of a single culprit: the long share drops by more than half with one load off.
4. **Host read variants (likelihood 5 %, only to close the question).**
   - `panel-touchprobe.sh root@PANEL 30 <name> counter200 poll12`: the read is no longer tied to INT, so its start
     falls 0-12 ms after INT low; `mainslock.py` prints the long share by read offset. Trigger signature: the share
     depends on the offset. Expected: flat, 100 Hz lock unchanged.
   - `... counter200 poll25`: every second report is read late, so the acknowledge wait `0x064c` runs. Expected: INT
     high → low grows to 12-19 ms on those frames (that measures the CPU clock, an old open point) and the scan side
     is unchanged.
   - 7-byte read: `touchprobe.c`, the `28` in `read_touch` → `7` (1.3 ms on the bus). 400 kHz: `clock-frequency =
     <400000>` on `&i2c1` and a kexec of the new DTB (a kernel change, needs the review rule; way back is a reboot).
     Expected for both: no change in the long share. Worth doing for the 2.7 ms earlier report, not for the extra pass.

## 4. Flash, last resort

Not recommended now. If experiment 1 shows that the noise is real in the installed state (mains supply, user at earth
potential), the extra pass is the controller's noise rejection working, and removing it trades rate for jitter and
ghost touches. Only then, with the slug on mains as a repeatable noise source and one byte per image: the ROM-only
bytes that the config review suspected as thresholds (`cfg[0x2e]`-`cfg[0x31]`), readout = long share at unchanged rest
jitter. Hit probability low (speculation that the repeat limit is in the table at all). A conversion-time change
(`cfg[0xb4]` ± 1-2) would move the susceptible window, not remove the noise, and has the known reset risk.

## 5. Consequences for the measurements so far

- Rate comparisons carry a mains-coupling term of about 10 % that changes with posture, with what is plugged in and
  with the time of day. Keep interleaving, and log the long share and the 100 Hz power per capture as a covariate.
- Series 6 (`cfg[0xb2]` -12 → -40) is noise margin against the same source; G (-128) gained nothing more because the
  repeat mechanism, not the mark, then limits.
- "Host I2C may slow the touched scan" (config review 3.6) is answered for a second transaction during the scan: it
  does not, in P or F.

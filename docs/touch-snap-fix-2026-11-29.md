# Dropping the (0,0) candidate behind the 0.59x snaps (2026-11-29)

With `cfg[0x01]` ≥ 48 the controller sometimes reports a resting or moving point at about 0.59 × its position, then 0.39 ×, then converges back over about 100 ms (see `touch-controller.md`, "Snaps without lift"). Over 145 snaps from stable positions the ROM tracker blends the slot with a candidate inside the first 32 units of both axes, with the same weight whatever the rule result. Two fixes were prepared; nothing was flashed or installed.

## What the flash code shows

Tracker `0x12e0`, per frame: ROM `0x9cb4` returns a mode (0 no live slot, 1 trivial, other general); candidates go to ROM `0x98ac(!rule(slot, i), slot, i)`; then `0x1086` (hold countdown, `0x95a4(slot, 9)`, dead band, clamp to 0..480).

Rule `0x1222(slot, candidate)`: slot records at `0x2000093e + 36 × slot` (x s16 at +14, y s16 at +16, velocity at +20/+22); candidate records at `0x2000091a + 6 × candidate` (x u16 at +0, y u16 at +2), same coordinate space; returns 1 when the L1 distance is below `cfg[0x1c]` = 150. It is the only flash code that sees a candidate before the ROM consumes it. Not knowable without the ROM: whether `0x98ac` reads the candidate from that table (very likely), and why the candidate is at the corner.

## Option A: firmware patch (`tools/touchfw/snapfix/mkpatch-snap.py`, `tramp.s`)

`0x126a` (`movs r7,#14; ldrh r6,[r1,#0]`) becomes `bl 0x1980`; 36 bytes of Thumb-1 at `0x1980` in the zero linker padding `0x1970-0x1dd3` (no literal points into it). If the candidate's x and y are both below 32, the slot's x + y is at least `cfg[0x1c]` and neither slot coordinate is negative, the candidate's x/y are overwritten with the slot's; then the two replaced instructions run and the rule continues (distance 0, return 1). The ROM then sees a zero step before its filter, so the filter state is not polluted. A new touch in the corner (slot `0xff`) never reaches the hook; a finger sliding into the corner is unaffected (its slot is within 150 of the corner).

Bytes on top of P (`0xa7071e41`): `0x126a: 0e 27 0e 88 → 00 f0 89 fb`; `0x1980: 0e 88 4f 88 3e 43 76 09 09 d1 c6 89 07 8a f7 19 a7 42 04 d3 ff 0b 02 d1 0e 80 06 8a 4e 80 0e 27 0e 88 70 47`. Checksums: P + patch `0x42098f28`; with `cfg[0x01]` 48 `0x4209b328`, 64 `0x4209c328`, 80 `0x4209d328`.

Verified offline: assembled with clang for thumbv6m (identical bytes); a small Thumb-1 interpreter ran the rule of P and of the patched image on 40 000 random states: identical outside the condition (31 578), position held inside it (8 422). At most 6 more instructions per rule call, no stack use.

Risks: effect unproven (60-70 % estimate that the ROM reads the same table; if not, the patch does nothing); candidate bytes 4-5 stay those of the bogus candidate; a held frame is a one-frame hesitation of about 10 ms for a moving finger; padding assumed unused by the ROM (changed code boots with P, changed padding is new). Flash risk as for P; way back: flash P or `recover` with the vendor image.

Test plan (each step only with Jakub's approval, an independent review and `boot-check` first): (1) P + patch at `cfg[0x01]` = 12 against P, plus taps in all corners and drags into the (0,0) corner; (2) `cfg[0x01]` = 127 as the diagnostic: zero snaps proves the mechanism, unchanged counts close option A; (3) if clean, 48 / 64 / 80 against P, three alternating runs each with the light-touch and edge guide.

## Option B: host filter in `wallview-touch` (`tools/touchfw/snapfix/wallview-touch-snap.patch`)

Applies to the local branch `claude/touch-dropout-hold` (279104b, the dropout-hold fix); three hunks fail on `claude/project-thread-brfduo`. Off by default; `WALLVIEW_TOUCH_SNAP_PX=40` turns it on (`SNAP_RETURN_PX` 16, `SNAP_HOLD_MS` 200). It detects a new position on the line to the (0,0) corner at 0.30-0.75 of the distance (at most 10 px off the line, a jump of at least 40 px and three times the expected travel plus 20 px), keeps showing the last good position until a report returns near it (16 px + speed × elapsed) or 200 ms pass, then blends.

Replay through the real daemon: at `cfg[0x01]` 48 and 64 all 16 snaps held, largest output step 85-147 px → 9 px, hold 79-136 ms; 0 false holds on P, F, H, flick, tap and touch-lab data (about 2 690 s). At 127 snaps chain: frozen 21-30 % of the time, a few 130-166 px steps remain, not usable. With the variable unset the output is tick-for-tick identical.

## Recommendation

Both: B first as the safety net, then A as a one-flash experiment (step 2 above). Removing snaps does not by itself make a high `cfg[0x01]` good: bare frames and false lift-offs must be measured separately.

## Series S: option A on the panel (2026-11-30, 00:18-00:40 local)

Reviewed beforehand (Fable 5.2: GO; `boot-check` passed), approved by Jakub. Order P, S, P, S, S127, P (S = P + hook, `0x42098f28`; S127 = S + `cfg[0x01]` = 127, `0x420a0228`), 120 s guide with a top-left corner phase (tap, hold, flick into the corner, two fingers; the corner phase only reached the panel from round 4), 60 s no-finger check after each patched flash: 0 interrupts each time. Measured with `tools/perf/touchmetrics.py` (`tools/perf/captures/touchfw-sweep-2026-11-29/metrics/compare-P-vs-S-seriesS.txt`, `S127-vs-127.txt`).

S against P at `cfg[0x01]` = 12 (2 against 3 runs): delivered +4 % [+1, +7] (moving 81.6 against 78.0), rest jitter unchanged within noise, snaps 0 / 0, and dropouts 5 against 13.7 per run, per corner crossing 0.066 against 0.181. **Correction (review 4, [touch-controller-review4-2026-11-30.md](touch-controller-review4-2026-11-30.md)): this is not established.** With 2 against 3 runs the exact permutation p is about 0.10 and the bootstrap is invalid; the same P image an hour earlier gave 13, 3 and 8 dropouts; the difference sits entirely in the light-drag phase and follows a per-run share of short frames better than the image; and the same table shows S 4 % faster, which a tracker hook cannot cause. No mechanism links the hook to dropouts at `cfg[0x01]` = 12. Corner tap and hold in round 4 were reported at the corner (about 10, 30); review 4 notes that the largest step was 36 units, below the 88 the hook needs, so the sticky-hold case was never exercised.

S127 against the two unpatched 127 runs: snaps 27 in 120 s (about 14 per minute) against 100 and 157 in 60 s, so about ten times fewer; delivered 98.7 reports/s (rest 106); positions cover the whole screen again (4-474; unpatched 127 reached only about 300 on one axis); but 37 dropouts, so 127 is still not usable. Review 4: the hook removes snaps completely on columns 0-6 (0 in 75 s) and not at all on column 7 (x ≥ 420, 2.1 per second, as unpatched).

Conclusion: the snap mechanism is confirmed for columns 0-6; the dropout effect at the normal `cfg[0x01]` is unproven. Panel left on P after the series, then S was flashed as the default (see `touch-controller.md`, state). Trusting S needs at least six interleaved blind runs per arm, a sticky-hold test and a soak.

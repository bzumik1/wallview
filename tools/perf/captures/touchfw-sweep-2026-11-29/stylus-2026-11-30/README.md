# Passive stylus against finger, 2026-11-30

Controller image S (`0x42098f28`), no flash. Six guided captures of 72 s (mode `stylus` of `tools/perf/touch-lab/sweep.html`): 30 s at rest in the centre ring, then 20 s of slow horizontal strokes across the centre (the stylus along a ruler; the finger freehand, a ruler did not work for it). Round 2 was labelled "prst" but done with the stylus.

| capture | tool |
|---|---|
| sweep-snap-P-finger-203824 | stylus |
| sweep-snap-P-finger-204045 | stylus |
| sweep-snap-P-finger-204324 | stylus |
| sweep-snap-P-finger-204537 | finger |
| sweep-snap-P-finger-204818 | stylus |
| sweep-snap-P-finger-205035 | finger |

Result (`compare-stylus-vs-finger.txt`): at rest the stylus is very repeatable, 86.0-90.2 delivered reports/s in all four runs against 64.3-65.9 for the finger (the thin tip marks fewer rows), jitter alike (about 1 unit RMS). While moving the stylus drops out a lot and inconsistently (4, 0, 22, 37 dropouts per run; the finger 0 and 0 in these slow straight strokes): its signal sits near the touch threshold, so tilt and pressure decide. Use the stylus for rest and rate comparisons between controller configurations, and finger runs for dropouts. Holding the stylus through a tissue still works (capacitive coupling through the cloth).

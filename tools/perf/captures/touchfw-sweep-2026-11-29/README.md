# Touch controller configuration study, 2026-11-29

Series 1-6 of `docs/touch-controller.md`, "Scan rate: configuration study". Development panel, CST226SE, firmware images built from the vendor image `0x03000001` (`0x99630e41`) by `tools/touchfw/sweep.sh`; the images themselves are not distributed (vendor firmware), the manifest lists their fields and checksums so they can be rebuilt with `tools/touchfw/cstimg.py`.

- `manifest.tsv`: one line per finger capture: capture name, image, changed fields, checksum, and the summary of `tools/touchfw/sweep-summary.py` on that capture.
- `results.txt`: the summaries as they were printed during the run (no-finger capture, then finger capture, per image, in order). The column `snaps without lift` was added afterwards and is only in `manifest.tsv`.
- `captures/sweep-<image>-<time>.txt.gz`: 20 s with no finger after the flash; `sweep-<image>-finger-<time>.txt.gz`: 60 s guided finger capture (5 s nothing, 20 s finger resting in a ring, 20 s slow small circles, 15 s nothing). Format as in `../README.md` (`F`, `R`, `D`, `C` lines, CLOCK_MONOTONIC ns). Times in the names are local time (UTC+1).
- `flash/<image>-flash.txt`, `<image>-info.txt`: output of `panel-cstfw.sh flash` and `info` (chip registers `0xD1F4-0xD20F`, `0xD20C` is the running checksum, little-endian); each file holds the last flash of that image only; `flash/flashes.txt`: every write with UTC time, image and checksum.
- `series/series<n>.sh`: the scripts that chained the flashes and waited for each guided capture.

Image names: `<file offset>-<value>` joined by `_`, `-u16` for a 16-bit field; every image also has `cfg[0xae]` (`0x16b2`) = 0 unless it is the field itself. `016b2-0-u16` is the dead-band-0 baseline (A); `01605-48_0169c-1` is `cfg[0x01]` = 48 with `cfg[0x98]` = 1 (B).

Order: series 1 `cfg[0x66]` 15, 10, 30, `cfg[0x98]` 0, 1, `cfg[0x01]` 127, `cfg[0xb4]` 320, 360, back to A; series 2 `cfg[0x01]` 16, 20, 24, 32, 48, then 48 with `cfg[0x98]` 1, back to A; `cfg[0x01]` 127 again; series 3 64 with `cfg[0x98]` 1, then B, A, B, A, B, A; series 4 `cfg[0x01]` 40 with `cfg[0x98]` 1 (C), A, 32 with `cfg[0x98]` 1 (D), C, D, C, D, A; series 5 (no finger only) `cfg[0x64]` 3, 12, `cfg[0x65]` 2, 8, `cfg[0x67]` 5, 15, `cfg[0x68]` 6, 18, `cfg[0x9c]` 1 (stopped: reports without a finger), back to A. `series/series5-output.txt` is that run's console output; series 6 (`series6a.sh`, `series6b.sh`) `cfg[0xb2]` (`0x16b6`, image names carry the u16 value: 65512 = −24, 65496 = −40, 65408 = −128) −24, −40, −128, A, then −40, A, −40, A.

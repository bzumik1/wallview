# CST226SE touch firmware: how it was read and how it works

How the controller's non-rewritable ROM was read on the development panel (2026-11-30), and a
reverse-engineered picture of how the touch firmware operates. **This revision (2026-12-01) corrects
the first draft after six independent expert reviews (three Claude Sonnet, three GPT, cross-checked
against the binaries and, for timing, against the on-panel captures of 2026-11-27/29).** The first
draft was wrong about frame timing, the scan loop, several register roles and — most importantly — the
report-rate recommendation; those are fixed below. Builds on [touch-controller.md](touch-controller.md)
and [touch-rom-read.md](touch-rom-read.md).

Addresses are absolute. Flash application = `0x0000–0x1DFF`. ROM runtime library = `0x8000–0xDFFF`
(dumped). A third region, the boot ROM, is not in the dump (§9). Confidence is tagged: **[C]** confirmed
by multiple reviewers from instructions; **[I]** inferred/structural; **[U]** unproven / disputed.

## 1. How the ROM was read (executed 2026-11-30)

The application cannot reach the ROM over I²C on its own and the `0xA0xx` boot loader has no memory-read
command, so a temporary read-only window was added to the application:

1. **Trampoline, built on the vendor image.** The flash I²C handler's unused "else" branch at `0x0e6c`
   was replaced with `bl 0x1980`; a 32-byte stub in the zero padding implements a stateless window:
   reading I²C register `0xC000 + page` (`page = 0..0x3FF`) sets the handler's read base pointer to
   `page << 6`, index 0, so a read returns 64 bytes at absolute address `page·64`. Band `0xC000–0xC3FF`
   is otherwise unused. Only three regions changed vs the vendor image (hook, stub, checksum
   `0xdf5511a8`). Tool: `tools/touchfw/cst-read-trampoline.py`.
2. **Reviewed** three times (SAFE-TO-FLASH, no image change) plus a reader re-check. The patch writes only
   the application flash `0x0000–0x1DFF` with the proven `cstfw` sequence and never touches the ROM.
3. **Read** with `tools/touchfw/cstrom.c`: a self-test first reads flash through the window and compares
   byte-for-byte to the flashed image (PASS → mechanism proven); each window is read twice and accepted
   only if the two agree; the `0xD040` frame counter is checked around a dump to catch a reset. The ROM
   `0x8000–0xDFFF` (24576 B) was dumped twice byte-identically, no reset.
4. **Restored** the owner firmware (`snap-P`, `0x42098f28`), bootloader-verified.

Dump: `local/firmware/hynitron/rom/rom.bin` (git-ignored vendor material; sha256
`d677c79c8aa0ce3113d5f4ff7a9e3a92afc4ff5a5f84ac9276a7e8e7488deb25`). It covers `0x8000–0xDFFF`, includes
every ROM address the application references, and ends in zero padding from `0xDFF0` (with a larger
zero gap `0xD55E–0xDF17` before the veneer table). Read protection did not materialise. **[C]**

## 2. Architecture: three code regions

- **Flash application `0x0000–0x1DFF`**: reset vector, main loop + state machine, per-frame orchestration,
  noise statistics, report publisher, configuration tables, interrupt handlers, and five callbacks the
  ROM uses. Owns the reset vector. **[C]**
- **ROM runtime library `0x8000–0xDFFF`** (the dump): scan engine, touch pipeline, I²C slave engine and
  `0xD1xx` dispatcher, AFE/GPIO/NVIC/power setup. No reset vector, no boot decision. **[C]**
- **Boot ROM — not dumped (§9).** **[I]**

**Shared RAM state.** The app loads base `0x20000a90`, the ROM `0x20000ab0` (= app + 0x20); these are the
same struct seen at two offsets (there is no real "app base vs ROM base" split). `[+2]` mode byte. The
pointer at `0x20000ae8` points **directly at flash `0x1604`** (not a copy). Init `0x01ce` stores it and
registers five callbacks at `0x20000ab4–0xac4`: `0x045d` divide, `0x0465` modulo, `0x0aa9` scale/edge,
`0x0e95` per-line filter / active-line select, `0x0181` AFE loader — so part of the scan/report pipeline
lives in flash and the ROM calls back into it (`BLX`). **[C]**

**The ROM API veneer table `0xDF18–0xDFEF`** — 27 eight-byte stubs (`push {r4,lr}; bl <internal>;
pop {r4,pc}`); all 27 target mappings verified. **But it is NOT a clean stable API** (first-draft error):
the application also calls ROM internals **directly** — `0x8690, 0x88ce, 0x8a28, 0x8f4a, 0x95a4, 0x98ac,
0x9ad0, 0x9cb4, 0xd516` — and uses only 22 of the 27 veneers (`0xDF18/0xDF30/0xDF50/0xDF70/0xDF78` are
unused). So ROM internals cannot move freely without breaking the app; stability across ROM versions
cannot be shown from one dump. **[C]** Veneer→internal map:

```
df18→8c44*  df20→cfe4(IRQ3 read)  df28→8452(mode-6 stream)  df30→8f4a*(sleep)  df38→887a(mode1/4/5 stream)
df40→894c(report build)  df48→9378  df50→9e9c*  df58→d49e(frame-period set)  df60→b022(detection)
df68→9116(gesture)  df70→cdf4*  df78→d516*(delay)  df80→cee8(baseline drift)  df88→d0ba(ref-raw/row-select)
df90→c2c8(MAIN SCAN)  df98→cb88(short baseline scan)  dfa0→ca68(secondary)  dfa8→b3d0(recal, gated)
dfb0→b6e6(pre-scan setup)  dfb8→8e12(frame start/timer)  dfc0→8fbc  dfc8→8f8e  dfd0→8d80(I²C init)
dfd8→b4b4(AFE/timer loader)  dfe0→8e92  dfe8→8e2c    (* = veneer not used by this app)
```

## 3. Boot, reset and the state machine **[C]**

Reset (flash `0x0000`: SP `0x2000036c`, reset `0x0435`) → `0x0434 → bl 0x03ba` → init `0x01ce`, then a
state machine on mode `[state+2]`: mode 0 → per-frame loop `0x02d8`; mode 6 → `0xdf28→0x8452` (the
raw/diff/baseline **streaming** loop, not sleep). Deep sleep is separate: `0xD105` sets flag bit 3 →
`0x0482 → 0x8f4a`, and the chip waits for `0xD106` (resume). HardFault `0x0428` writes `SYSRESETREQ`
(`0x05FA0004`) to AIRCR and spins → any fault reboots (and is why any bad read/patch self-recovers).

## 4. The per-frame main loop (`0x02d8`) and frame timing

**Frame timing is timer-influenced, not free-running** (first-draft error). The loop ends waiting
(`0x0476`) on byte `0x20000aa0`; **IRQ1 (the timer at `0x40000200`) increments that byte**, so a frame
lasts at least one timer period. `0x8e12` clears the byte each frame and reloads the timer with
`[0x20000a1e]`; `0xdf58→d49e` sets that reload to **`cfg[0x6b]=9` when touched** and **`cfg[0x6a]=12`
when idle** (after ~`cfg[0x8c]=200` quiet frames), and forces the first touched frame to skip the wait.
The on-panel captures match this: ~83 fps idle (~12 ms) and ~110–115 fps touched — i.e. **the unit is
~1 ms and the touched frame period is bounded by `cfg[0x6b]`**. **[C]** for the mechanism; **[I]** (from
captures) for the 1 ms unit.

Call order (app → ROM), with corrections: `0xdfb8(8e12)` frame start/timer → `0xdfb0(b6e6)` pre-scan
setup → `0xdfa8(b3d0)` recalibration (gated by flag bit 0 — set on loop entry, by noise handling, and on
wake; **not first-frame-only**) → `0xdfa0(ca68)` secondary scan (gated off by `cfg[0x21]=0`) →
`0xdf98(cb88)` short baseline scan (8 conversions, AFE `0x1086=0x11`) → `0xdf90(c2c8)` **the main scan**
(see §5) → `0xdf88(d0ba)` reference−raw + row selection → `0x9fc` → `0xdf80(cee8)` baseline-drift
correction → `0xdf68(9116)` gesture → `0xdf60(b022)` detection → `0xdf58(d49e)` set next frame period →
flash `0x12e0` tracker → report build (ROM `0x894c` via `0xdf40`, from `0x0660` inside `0x0568`) →
publish + INT. Interleaved flash noise statistics `0x25c/0x4f2/0x68a/0x9fc` (the `0x68a` path calls the
`0xd516` delay with 5000 and can request recalibration). The INT GPIO is port `0x40001000` bit
`cfg[0x26]=2`. **[C]**

## 5. Scan engine (AFE `0x40001080`) **[C] structure, [U] physical semantics**

The **main scan is `c2c8 → c0fc`** (the first draft mislabelled this "finalize/teardown"). `c0fc` starts
the first line, waits (`wfi`) per line, and calls the flash row callback `0x0e94`; IRQ3 (`0x0136` →
`cfe4`) chains the next line while `[0x20000aca]≠0`. It is **not 13 flat sequential lines**: the first
five frames scan all lines; after that pass 0 scans forced lines `[0x20000a40]` plus the **even or odd**
lines (`d0ba` flips the parity bit each frame), and later passes rescan only lines `0x0e94` flagged
(baseline−raw ≥ +24 or ≤ `cfg[0xb2]`) plus neighbours; `cfg[0x99]=6` passes (or 3 when `[0x20000adc]=0`),
exiting early if nothing is flagged. **`0x55555555` is the even/odd line-interleave mask**, not a
drive-polarity mask. The role of `b6e6`'s one conversion is unknown — `cfe4` neither reads nor chains it.
**[C]**

AFE register writes that are confirmed (the physical meaning behind each is **[U]** — no public
datasheet): the flash AFE loader `0x0180` writes `cfg[0xb4]=339`→`0x1086`, `(cfg[0x66]<<8)|cfg[0x64]`→
`0x1088`, `cfg[0x65]`→`0x108a`, `(cfg[0x68]<<8)|cfg[0x67]`→`0x106e`, and `0x102/0x122`→`0x1082`. The ROM
fallback `b4d8` writes `0x202/0x222`→`0x1082` and runs **only if callback `0x20000ac4` is null**; init
sets it to the flash loader, which `b3d0` calls — so **the two loaders are not equivalent** (first-draft
error). `b6e6` writes `cfg[0x69]|0x2b` to **`0x4000106c`** (not `0x108c`); `cfe4` re-arms with **`0x102`**
(not `0x103`; `0x103` appears only in `cb88`); per-line, `0x108c` is written from the table at
`0x20000884`. **`cfg[0x66]` is overwritten before line scans**: `b660(2,line)` puts `cfg[0x6f+line]`
(all 20 here) into the high byte of `0x1088` — so `cfg[0x66]` is not a usable "idle pulse count" lever.
**TX and RX are the opposite of the first draft**: the 13-entry table at flash `0x16cc` (regs
`0x40001011/15/19/25/29`) is **TX select**; the 8-entry table at `0x172c` and `0x40001040–58`/`0x1064`
are the **8 RX channels** (`b81a` reads raw results at `+2`). **[C]**

## 6. Touch pipeline **[C] except where noted**

1. **Detection — `b022` → `ae7c`:** the main call `ae7c(0)` works on `d0ba`'s output (reference−raw with
   common-mode correction); only the second call builds a difference image. The detect threshold is a
   **RAM byte at `0x20000a1a`** (seeded from `cfg[0]=37`, adaptive, capped 80) — **not `cfg[0xaa]`**. The
   3×3 local-maximum test (`ad54`) and up to `cfg[0xb]=6` points are confirmed; the 9-cell finger/edge
   gate `abf0` is **disabled** here (`cfg[0x22]=0` → returns 1). `d0ba` itself does **not** produce
   coordinates (first-draft error): it does reference−raw, common-mode, threshold adaptation, next-frame
   row selection and the parity flip.
2. **Centroid & pixels — `a344`:** region-grow, Q8 node-unit centroid via the flash divide callback, then
   `pixel = (scale × (centroid + edge_offset)) >> 16`, clamped 0..480. **`scaleX cfg[0xc0]=15360 = 60·256`
   (8 RX × 60 = 480 → X = RX axis); `scaleY cfg[0xc4]=9452 ≈ (480/13)·256` (13 TX → Y = TX axis).**
   Amplitude = `Σv >> cfg[8]`, stored at `0x2000091a+6·i`. (Omits the +128 half-cell offset and per-line
   correction tables.) **[C]**
3. **Tracking — `0x9cb4/0x9ad0/0x98ac`:** a city-block `|Δx|+|Δy|` cost matrix, compensated by mean global
   motion **when track and point counts match**; `0x9ad0` does an **exact** minimum-cost assignment
   (greedy bound + backtracking with pruning), not plain greedy. Unmatched new points are births,
   unmatched tracks decay via a **persistence counter `slot+0x07` reloaded to `0x80 + cfg[0x2d]`
   (`cfg[0x2d]=5`)**, decremented each frame including matched ones; it can bridge ~3 missed frames (young
   tracks are dropped at once) — this is the "bridge false lifts" behaviour, though on-panel data shows it
   does not hide all dropouts. Match gate `cfg[0x1c]=150` is a distance gate; **`cfg[0x1d]=30` only clears
   the "still at touch-down position" flag** (not a jump gate). **[C]**
4. **Smoothing — `0x95a4`:** velocity IIR `v := (3v + d)/4`, predicted `new := (3(cur+v) + ref)/4`, then an
   adaptive blend with the correction clamped to `cfg[0xa0+0xc]=160`. **At maximum weight the output is
   the prediction, not the raw** (first-draft error: "big jump follows raw" is backwards). The tracker
   calls it with strength 8; the flash post-pass `0x10d6` calls it with 9 (doubles the weight up to 320
   vs the 160 divisor, so it can extrapolate) and only when `slot[7]==2` (the third missed frame). A ROM
   dead band (`996c`, threshold `cfg[0xae]=64` dropping to 8) skips smoothing for small moves on mature
   tracks. **[C]**
5. **Report — ROM `0x894c`, 5 bytes per point** at `0x20000010` (I²C `0xD000+`): `+0 (id<<4)|(event<<1)`,
   `+1 X[11:4]`, `+2 Y[11:4]`, `+3 (X[3:0]<<4)|Y[3:0]`, `+4 pressure`; then count at `+5` and `0xAB` at
   `+6`, further points after. **Publish `0x0568`** manages the INT and the ack handshake; on the normal
   path it first **busy-waits (up to ~37,500 iterations) for the host to acknowledge the previous report**
   (`report[0]==0xAB`) before building the next — this is part of the effective report rate. (Which
   routine assembles the multi-point list — `0x894c` vs a flash helper — is where reviewers disagreed;
   `0x894c` is the best-supported builder, `0x0c32`/`0x096c` are disputed/likely gesture or dead code.)
   **[C]** for the layout and the ack wait; **[U]** for the exact builder split. A `cfg[0x20+7]` flag can
   swap X↔Y.

## 7. I²C interface and command dispatcher **[C]**

The active I²C slave handler is **in flash** (`0x0d58`, reached from IRQ4 `0x014a`); it decodes
`0xD000–0xD050`, `0xD040`, `0xD100–0xD120`, `0xD1F0–0xD213`, `0xD220–0xD240`. The ROM has its own slave
engine `0x8c44` (veneer `0xdf18`) but **the app does not call it** and it is **not identical** (it covers
only `0xD000–0xD036`/`0xD100–0xD120`/`0xD1F0–0xD213`, cap `0x37`, no `0xD040`/`0xD220`). The slave address
is set by `cfg[0x96]|0x80` (= `0x5A|0x80`) written to the I²C peripheral.

`0xD100–0xD120` dispatch to **`0x8a28`** (a 33-case switch via the Keil-style helper `0xd53c` **[I]**):
`D101`=info (mode 7); `D102`=SYSRESETREQ; `D104/05/06`=flags 0x20/0x08(sleep)/0x10(resume); `D108/0A/0B/
0C/0D`=modes 2/1/3/4/5; `D109`=normal (mode 0); `D110/11/12`=modes C/B/A; `D119/1A/20`=mode 6 + marker
CD/EF/AB (raw/diff/baseline streaming via `0x8452`, polling I²C regs `0x1214–0x1216`); `D10E`=**ROM
no-op** (the flash handler, after calling `0x8a28`, recognises `D10E` and arms the watchdog —
`0xdfd8→b4b4(1)`, counter=24 — rather than resetting directly like `D102`). **No `0xD1xx` command writes
flash**; the only persistent effect is a CPU reset.

## 8. Timers, watchdog, power **[C] code, [I] reset semantics**

The timer `0x40000200` both paces frames (§4, reload `(n<<5)|0x8000`, `n = cfg[0x6b]/cfg[0x6a]`) and acts
as the per-frame watchdog: IRQ1 (`0x00fa`) increments `0x20000aa0` each tick, feeds (`timer+4=0`) while
`< 24`, and stops feeding at `≥ 24` ticks without a frame → reset (the ESD/stuck guard; the host sees the
`0xD040` counter stall). Deep sleep (`0x8f4a`) uses the SCB deep-sleep bit + `WFI`. The `d516(n)`
busy-loop (≈ `n×38` inner iterations, absolute time unknown) **is reachable on the per-frame path**
(conditionally, from publish/noise), contrary to the first draft. An unclassified MMIO block at
`0x40000000` (writes `D0,50,10` on some mode changes; also touched before sleep) is **not identified**.

## 9. What is NOT in the dump: the boot ROM **[C] absence, [I] placement**

The `0x8000–0xDFFF` dump is the runtime library only. The `0xA0xx` boot loader is **absent** — two
independent reviews found no `0x55` checksum seed, no `0x1DFC`/`0x77F`/`0x1E00` flash-length constants, no
enter-boot `0xAA`/erase `0xEE` comparison (those bytes occur only as a register offset and a mask), and no
`0xA0xx` register decode. No recognisable flash-programming peripheral is mapped in the ROM **—** though
the unclassified `0x40000000` block means "no peripheral could program flash" cannot be stated absolutely.
What is firm: **the updater is absent from this 24 KiB window.** Its placement in a separate boot ROM
entered at reset, and whether that boot ROM also calls this veneer table, are **inferences, not verified**;
likewise the total ROM size is unknown (meaningful ROM could exist below `0x8000` or above `0xE000`, though
nothing the app references lies there). The dump is a faithful, artifact-free contiguous image of the
captured range (two identical reads + the flash self-test).

## 10. Report rate — corrected (the original goal)

**The first draft's recommendation ("halve `cfg[0xb4]`") was wrong and must not be acted on.** On-panel
measurements (2026-11-27/29 studies; see `claude/project-thread-3bjdnn`, `docs/touch-controller.md`,
`docs/touch-*-2026-11-29.md`) show `cfg[0xb4]=170` made reporting **slower** (median interrupt interval
~17.8 → ~26.4 ms) and the panel far less sensitive / unusable, changed the `0xD204` id, and needed a
`recover`; `cfg[0xb4]=320` triggered a watchdog reset. `cfg[0xb4]=339` is a real AFE input to `0x1086`,
but it is **not** a proven integration count and **not** a usable rate lever, and large/coarse steps are
dangerous.

What the binaries + captures actually show about the rate:
- **Touched frames are paced by the timer period `cfg[0x6b]=9` (~1 ms unit) → an upper bound of ≈111 Hz,**
  regardless of scan speed. **120 Hz (8.3 ms) requires `cfg[0x6b] ≤ 8`** first. `cfg[0x6a]=12` is the idle
  period. These are **untested leads**, not flashing recommendations: a shorter period also shortens the
  watchdog window (24 × period).
- Frame time is roughly the larger of that timer period and the actual work (the `cb88` conversions, the
  first-pass lines, repeat passes × flagged lines, processing, and the host-ack busy-wait). There is **no**
  fixed 13-line sweep and **no** fixed per-frame `d516` delay — so the first draft's "120 Hz is unlikely
  because of ROM-fixed overhead" reasoning does not hold as stated (120 Hz may still be hard, but for the
  pacing reason above).
- The owner image `snap-P` already reaches a higher delivered report rate than vendor by changing the
  line-marking/tracking behaviour (the 2026-11-29 study recorded ~74.6 vs ~56.7 reports/s), i.e. without
  touching `cfg[0xb4]` at all.

Any further rate work should be driven by on-panel measurement (`touchprobe`), one small change at a time,
starting from `cfg[0x6b]` and the pass-count `cfg[0x99]` as hypotheses — not from the static model alone.

## 11. Provenance, confidence, and verification

Dumped and restored on the development panel 2026-11-30 (both flashes logged). Static disassembly (capstone,
Thumb/Cortex-M0) of `rom.bin` + the vendor flash image. This revision incorporates six independent reviews
(Claude Sonnet ×3 and GPT ×3, three roles each: touch-firmware, embedded, ROM/RE). **Well-confirmed:** the
memory/architecture split and the (non-exclusive) veneer table; the reset/HardFault/IRQ1/IRQ3 paths; the
dispatcher command table and `D10E`; the detection→centroid→tracking→smoothing→report pipeline and the
coordinate scaling; "no `D1xx` command writes flash"; "boot loader absent from the dump"; the dump is
faithful and complete for referenced code. **Inferred / not provable statically:** the physical meanings of
the AFE registers (no datasheet); the exact frame-time numbers and whether `cfg[0x6b]` is the binding limit
in practice (needs on-panel measurement); the boot ROM's location/size and whether it calls this library;
whether the unclassified `0x40000000` block can touch flash; the exact report-list builder. The report-rate
section defers to the on-panel captures, which overrule the static guesses.

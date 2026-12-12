# CST226SE route A application: plan

Plan for our own flash application for the Hynitron CST226SE touch controller that keeps the chip's factory ROM
(`0x8000-0xDFFF`) and replaces only the vendor flash application (`0x0000-0x1DFF`). Umbrella issue #66, simulator
#67. Nothing here has been built or flashed. Revision of 2026-12-06, after one independent review.

Tags as in [touch-firmware.md](touch-firmware.md): **[C]** confirmed by the cited document, a tool or a measurement;
**[I]** inferred; **[U]** unknown. Gap ids (`G-...`) refer to [touch-firmware-gaps.md](touch-firmware-gaps.md). This
document adds no fact about the vendor code; every firmware fact below is cited from the other touch documents.

## 1. Clean-room rule

The application is written from our documentation only (coordinator's decision for #66):

| Who | May read and run | Must not |
|---|---|---|
| architect and developers of the application | read `docs/` (all touch documents), `tools/touchfw/sim/**` including `tests/fwbuild.py`, `tools/touchfw/cstimg.py`, `tools/touchfw/cstfw.c`; run the simulator on **our own image only** (with the local ROM), in the `host` profile and single-image commands; execute `tools/touchfw/re/cstre.py check-docs` / `check-symbols` | read `tools/touchfw/re/**`, `local/` or any `*.bin`; open disassembly or decompiled vendor code; run a disassembler on vendor files; run the vendor image in the simulator, the `deep` profile or any comparison against the vendor image |
| separate reviewer (own subagent, not a developer) | all of the above, plus the vendor image in the simulator: lockstep (`host` and `deep`), `tools/touchfw/re/emu/check_i2c.py` gates, coverage and mutation runs on the vendor image | report to the developers anything but behavioural differences: host event streams, values at documented RAM addresses, the order of MMIO writes, and aggregate counts of the vendor image (cycles, instructions, flash fetch words, data beats, taken branches) per call, interval, path or scenario, as the gates need them (coordinator's decision, 2026-12-10); never code, listings, instruction sequences or vendor instruction addresses |

Honest limits. The exposure register on #66 counts `docs/touch-firmware.md` section 14.5 and all of
`docs/touch-firmware-algorithms.md` as vendor-derived, and it named the phase-2 firmware architect as "not to be
briefed before the clean-room decision"; the flash-side functions are specified only in those documents. The touch
documents also contain instruction-level material: the libgcc zero-divisor exit sequence in 14.1, per-instruction
addresses in the 8.2 table and in 14.4, and the 14.5 C, which is a transcription of vendor functions. Every
`cstsim.py` run also reads `tools/touchfw/re/sim/vendor_params.json` (panel wiring and interface constants described
from the vendor configuration). So this is a **documentation-based clean room**, not a strict two-team one, and must
not be described as one. The developers write their own code from the behavioural tables (8.2 per event, algorithms
pseudocode) instead of copying the 14.5 C, and the reviewer checks behaviour, not text.

## 2. Application structure on top of the ROM

**ROM entry points** (G-ROMAPI-1, -3, -5, all resolved): the application calls the same 22 veneers and 7 direct
entries as the vendor application, with the contracts of [touch-firmware.md](touch-firmware.md) section 12.2 **[C]**.
Calling the same entries (veneer where the vendor uses a veneer) keeps the ROM's view identical; the unused veneers
(`0xdf18`, `0xdf50`, `0xdf70`, G-ROMAPI-4) are not called. Addresses are those of the one dumped ROM (G-BOOT-9).

| Group | ROM functions called |
|---|---|
| init | `slots_init` `0x8e2c`, `state_reset` `0x8e92`, `timer_load` `0xb4b4`, `i2c_init` `0x8d80`, `clock_afe_init` `0x8f8e`, `nvic_init` `0x8fbc` (sets the vendor IRQ priorities and enables IRQ 1, 3, 4) |
| frame | `frame_start` `0x8e12`, `prescan_setup` `0xb6e6`, `recal` `0xb3d0`, `noise_listen` `0xcb88`, `main_scan` `0xc2c8`, `ref_minus_raw` `0xd0ba`, `baseline_drift` `0xcee8`, `key_handler` `0x9116`, `detect` `0xb022`, `frame_period` `0xd49e`; `secondary_scan` `0xca68` only if `cfg[0x21]` != 0 |
| tracking | `trk_cost` `0x9cb4`, `trk_assign` `0x9ad0`, `trk_update` `0x98ac`, `smooth` `0x95a4` (direct) |
| report, modes | `report_build` `0x894c`, `publish_hook` `0x887a`, `mode6_stream` `0x8452`, `gesture` `0x9378`, `d1xx_dispatch` `0x8a28`, `deep_sleep` `0x8f4a`, `delay` `0xd516` |
| interrupts | `irq3_line_done` `0xcfe4` from our IRQ3 handler |

**Flash-side functions we provide**, each a separate C module with its specification:

| Module | Functions | Specification |
|---|---|---|
| `init` | reset handler, RAM zeroing, `app_init` equivalent (configuration and table pointers, callback slots `0x20000ab4-0x20000ac4`, I²C status bytes, INT pin output high) | touch-firmware.md 4, 12.1, 14.3 |
| `afe` | `cb_afe_loader` (vendor `0x0180`, slot `0x20000ac4`) | touch-firmware.md 14.4; algorithms 2.1 |
| `div` | `cb_div`, `cb_mod` (slots `0x20000ab4`/`0x20000ab8`), own `__aeabi_idiv`-family helpers | touch-firmware.md 14.1, 14.4 (quotient 0 and remainder `a` for `b == 0`) |
| `row` | `cb_row` `0x0e94` (slot `0x20000ac0`) | algorithms 4 |
| `stats` | `row_spread_stat` `0x025c`, `raised_map_counter` `0x04f2`, `noise_stat_cm` `0x068a` | algorithms 7 |
| `edge` | `cb_edge` `0x0aa8` (slot `0x20000abc`; required, the ROM default breaks negative offsets) | algorithms 11; touch-firmware.md 14.4 |
| `track` | `tracker` `0x12e0`, `trk_rule` `0x1222`, `trk_smooth_post` flash `0x1086` with the flash dead band | algorithms 12, 14 |
| `post` | `proximity` `0x09fc`, `gesture_post` `0x096c` (its gated path never runs in this configuration) | algorithms 15 |
| `report` | `publish` `0x0568` with the acknowledge wait, release and palm empty reports, INT levels | algorithms 16; touch-firmware.md 5.2, 8.5 |
| `loop` | frame loop in vendor order, `frame_wait` `0x0470` (sleep, `D10E` halt), mode dispatch of `main` | touch-firmware.md 4, 5, 5.1 |
| `i2c` | `irq4_i2c`, one naked asm handler for the polled-mode branch and each event (the C model stays for the host tests) | touch-firmware.md 8.2 table |
| `irq` | IRQ1 tick and watchdog feed, IRQ2 wake, IRQ3 wrapper, HardFault (`SYSRESETREQ`), IRQ0 spin | touch-firmware.md 6 |

Interrupt rules **[C]** (touch-firmware.md 8.2, G-I2C-9 conditions for route A): IRQ4 keeps the vendor priority
`0x40`, which `nvic_init` sets; no code masks interrupts (no `cpsid`, no PRIMASK writes); the I²C handler path has no
loop and is about as long as the vendor's (316 bytes; the clang build of 14.5 is 356). This is what makes the
unknown peripheral timing (G-I2C-9) irrelevant **[I]**.

**Vector table**: 21 words at `0x0000`: initial SP, reset, NMI 0, HardFault, zero words up to `0x3F`, IRQ0-4 at
`0x40-0x50`, every handler entry with the Thumb bit set **[C]** (touch-firmware.md 3.1, 14.2).

**RAM layout.** The linker accepts no `.data` or `.bss` (section 3), so every variable lives at a fixed address,
declared once in `ram.h` as an absolute address; the build checks that no two declarations overlap and that each lies
in an allowed region:

| Range | Use | Rule |
|---|---|---|
| `0x20000000-0x2000006f` | application variables at the vendor addresses (`rowcb_last_line` `0x20000000` ... `halt_flag` `0x2000006c`), report buffer `0x20000010` (81 bytes, the I²C window `0xD000-0xD050`) | vendor addresses, reference "RAM map" **[C]**; the report buffer must stay at `0x20000010` while `i2c_slave` mirrors the vendor (touch-firmware.md 14.2) |
| `0x20000070-0x2000036f` | stack, top `0x20000370` | 768 bytes (the vendor's initial SP `0x2000036c` gives it 764); at least 700 must stay stack (touch-firmware.md 14.2), so private reservations at the bottom are capped at 68 bytes; peak use bounded by the static check below |
| `0x20000370-0x20000aef` | ROM block | never allocate; write only the shared variables of 12.1 and the state the flash functions own (slot records, `touch_count` `0x20000a23`, tick `0x20000aa0`, flags `0x20000ab0`, ...; writers in the reference RAM map) |
| `0x20000af0` and up | unknown | not used (G-MEM-1) |

**Stack check.** Static, in `build.py`: per-function frame sizes from clang `-fstack-usage`, the call graph from the
`R_ARM_THM_CALL` relocations, hand-written edges for the calls the ROM makes into our callback slots (`cb_div`,
`cb_mod`, `cb_edge`, `cb_row`, `cb_afe_loader`, with the ROM callers of touch-firmware.md 12.1 and 14.4), and a stated
stack bound for every ROM entry we call, listed per entry with its basis in `rom.py` so the reviewer can see each
one. The ROM function table in touch-firmware-reference.md gives the own frame and worst path of every entry we
call; for most of them the bound is that worst path plus the veneer, callbacks counted on top. The scan entries,
`detect`, `timer_load`, `irq3_line_done` and `d1xx_dispatch` keep a bound measured on the vendor image or taken
from touch-firmware.md 12.5, each at least the table's worst path plus the veneer (`timer_load` 28 against 0 + 8,
`detect` 512 against 496 + 8, `irq3_line_done` 76 against 60 + 8, `d1xx_dispatch` 28 against 20, `prescan_setup`
32, `recal` 152, `noise_listen` 88, `main_scan` 232 equal to it, `secondary_scan` 376 against 152 + 8,
`mode6_stream` 376 equal to it). So
that the graph is complete, ROM functions are called as `bl` to absolute symbols that `link.py` defines from one
table of names and addresses (`R_ARM_THM_CALL` relocations, range-checked), never through function-pointer casts of
the 14.5 `ROMFN` kind, which are indirect calls. For the same reason `build.py` compiles with `-fno-jump-tables`:
at `-Os` clang may turn a `switch` into a Thumb-1 jump table that branches with `mov pc, rN`, an indirect jump that
the graph cannot follow and that `isa.py` rejects (the flag did not change the current images).
`-fstack-usage` reports 0 for naked functions, so `stack.py` takes their frames from a table (`NAKED_FRAMES`), and the
build decodes every function's frame from the linked code (`decode_frame`: push, pop, `sub`/`add sp`, both edges of
every conditional branch, a `bl` to a noreturn function ends the path) and fails when one differs from the table or
from `-fstack-usage`, when two paths meet at different depths, or when a return leaves the stack unbalanced.
The worst path that must fit is the vendor's shape: `main` → frame loop → `detect` → `centroid` `0xa344` → `cb_edge` →
`cb_div` → the divide helper on its zero-divisor path, plus IRQ4 (`irq4_i2c` → `d1xx_dispatch`) and IRQ1
nested on top, each with its 32-byte exception frame (vendor total 676 bytes **[I]**, G-MEM-2). Any other indirect call
fails the check. The check has the two phases of 12.5: IRQ3 occurs only while conversions run, so it is counted on top
of a main path that enters only the ROM entries marked `scan` in `rom.py` (`prescan_setup`, `recal`,
`secondary_scan`, `noise_listen`, `main_scan`, `mode6_stream`), and outside those entries IRQ4 and IRQ1 are counted
without IRQ3; the peak is the larger total. The bounds of the scan entries and of `detect` are measured in the
emulator on the vendor image (2026-12-06): the lowest stack pointer below the ROM entry, vendor callbacks included,
nested interrupts excluded, plus the 8-byte veneer, which the measurement does not include (`main_scan` 224 + 8 equals
its 12.5 frame sum): `prescan_setup` 32, `recal` 152, `noise_listen` 88, `main_scan` 232, `mode6_stream` 376,
`detect` 512. Our callbacks are added on top, so the vendor callbacks are counted twice, which errs on the safe side.
`secondary_scan` was not reached on the vendor image (`cfg[0x21]` is 0); on our image with `cfg[0x21]` = 1 it measured
184 bytes (our callbacks, step-1 `accept.py`), and its bound stays at the deepest vendor-measured scan entry, 376, on
the safe side. `detect` also has the edge to the flash `detect_hook` of 14.4. Step 0
gives 184 bytes in the scan phase and 668 outside it (main path 536 through `clock_afe_init` at its assumed 520).
`mode6_stream` (376) is deeper than the old assumption and is the one to watch in step 6. The emulator high-water
mark (fill pattern) is a second, measured check.

Start-up order **[I]** (touch-firmware.md 14.3, G-BOOT-4): write `0x20000000-0x2000006f` and `0x20000370-0x20000aef`
in full (zeros and the start-up image), then the `app_init` sequence in vendor order, then the frame loop. Nothing
touches the I²C pins or their pad registers before `i2c_init`, and start-up before the first frame is no later than
the vendor's ([touch-controller.md](touch-controller.md#flashing-an-application-that-is-not-vendor-code)
precondition 2); the only exception is unknown flash wait states (section 7, F1, start-up).

**ROM fingerprint** (G-BOOT-9 safeguard, step 7). It runs first, before any ROM call and before `nvic_init` enables
IRQ1, so nothing depends on the ROM it checks and it does not interleave with the watchdog feed (whose state at reset
is G-TIME-4 **[U]**). Default scope: the veneer table `0xDF18-0xDFEF` and the aligned words that contain each of the
7 direct entries, read as aligned words only (`deep_sleep` `0x8f4a` and `delay` `0xd516` are not word-aligned, and an
unaligned word read faults on Cortex-M0, which would end in HardFault, `SYSRESETREQ` and a reset loop), a few
hundred bytes, which adds well under 0.1 ms **[I]** (G-TIME-3 clock) and keeps precondition 2. A sum over all of
`0x8000-0xDFFF` (6144 words, roughly 1-2 ms **[I]**) would lengthen start-up and needs Jakub's exception to
precondition 2. The expected value is a number supplied by the separate reviewer from the local ROM. On mismatch the
application makes no ROM call, configures no I²C and no INT, and waits in a loop: the host sees no answer, and the way
back is the boot window after a reset (G-BOOT-3), which runs before the application. The gaps register's variant
"refuse to scan but keep the I²C info rows readable" would need I²C set-up without `i2c_init`, whose writes to
`0x40000024` are not fully specified (G-BOOT-10), so it is not planned. The emulator measures the check's run time. Two
risks stay: a ROM read before any initialisation has never been tried on the chip **[U]**, and a wrong expected value
silences the panel, which is the recovery case that has never been demonstrated (touch-controller.md "Flashing an
application that is not vendor code"). Hence step 7 requires the check to pass against the real local ROM in the
emulator, and the reviewer verifies the expected value in the emulator before the step-8 review.

## 3. Toolchain and source tree

- Compiler: `clang --target=armv6m-none-eabi -mcpu=cortex-m0 -mthumb -Os -ffreestanding -fno-builtin -nostdlib
  -ffunction-sections -fdata-sections` (the `fwbuild.py` flags plus the two section flags) **[C]**: it works with
  Apple clang on the Mac and with the runner's clang in `touchfw-sim.yml`. Apple clang ships no `ld.lld` and no ARM
  `libgcc` (checked 2026-12-06), so the 14.1/14.2 recipe with `ld.lld`, `-lgcc` and a linker script is not available
  on the Mac.
- Linker: extend the small ELF linker of `tools/touchfw/sim/tests/fwbuild.py` rather than add `lld`. Move its ELF
  reader and relocation code into `tools/touchfw/app/link.py`, keep `fwbuild.py` importing it, and add: placement of
  the per-function sections into the two code regions (first fit, largest first), the fixed sections `.cfg` at
  `0x1604` and `.trailer` at `0x1dd4`, a range check of every relocation, a refusal of `R_ARM_THM_JUMP24` (`b.w` does
  not exist on ARMv6-M; `fwbuild.py` writes it today) and of every relocation type not explicitly supported, a refusal
  of undefined symbols, `.data`, `.bss` and `COMMON`, a map file, and the checksum. The application is one translation
  unit (`app.c` includes the modules), so the linker stays single-object; with `-ffunction-sections` the code still
  splits across both regions, and the modules compile separately for the host tests.
- No library. The application supplies every runtime helper clang emits for ARMv6-M: `__aeabi_idiv`,
  `__aeabi_uidiv`, `__aeabi_idivmod`, `__aeabi_uidivmod` (all returning quotient 0 and remainder = dividend for a zero
  divisor, like the vendor, 14.1), the shifts `__aeabi_llsl`, `__aeabi_llsr`, `__aeabi_lasr` (`cb_row` shifts a u64
  mask), and `memcpy`, `memset`, `__aeabi_memcpy`, `__aeabi_memcpy4`, `__aeabi_memset`, `__aeabi_memclr`,
  `__aeabi_memclr4`. `cb_div`/`cb_mod` also test `b == 0` themselves. Step 0 compiles every module and lists the
  undefined symbols, so the helper set is verified by compiling, not assumed.
- Source: `tools/touchfw/app/` with `src/` (target modules), `include/ram.h`, `cfg/` (configuration as C from
  touch-firmware-config.md, vendor values and the S values), `tests/` (host tests), `build.py` (compile, link, pack,
  check), output in `out/touchfw-app/` (git-ignored). No comments in the sources (CLAUDE.md).

## 4. Image layout and checksum

| Range | Content | Rule |
|---|---|---|
| `0x0000-0x0053` | vector table | 3.1 **[C]** |
| `0x0054-0x1603` | code and read-only data | 5552 bytes |
| `0x1604-0x194f` | configuration, vendor layout | kept at the vendor address, so `cstimg.py set` edits it and the ROM finds it through `0x20000ae8` and `0x20000a8c-0x20000a9c` (3.4, 12.1) **[C]** |
| `0x1950-0x1dbf` | more code (the vendor's unused scatter table is not needed) | 1136 bytes |
| `0x1dc0-0x1dd3` | zero, or a build id (open decision, section 5) | host-readable at `0xD220-0xD233` (8.2) **[C]**; the build check allows only zeros or the build id |
| `0x1dd4-0x1dfb` | markers, identity rows, version `0x03000001` | byte for byte as documented in touch-firmware.md 3.1, 3.2 and 14.6 (G-BOOT-5; `cstfw` checks `0x1de4-0x1df7`) **[C]** |
| `0x1dfc-0x1dff` | checksum | `0x55` + sum of the 1919 LE words `0x0000-0x1dfb` mod 2^32, `cstimg.checksum` **[C]** |

The flash application area ends at `0x1E00`: 7680 bytes, 15 pages of 512 **[C]**; the packer refuses any other size.
`build.py` then runs `cstimg.py show` on the output (it loads only an image whose checksum matches). What the boot
loader checks before starting an application is unknown (G-BOOT-2, G-BOOT-5) **[U]**; `cstfw boot-check` verifies
only that boot mode is entered (reset, `A0 01 AA`, `0xA003 == 0x55`, reset), not the image; after programming the
boot loader returns the computed checksum at `0xA008` **[C]** (touch-controller.md "Tools").

## 5. Host protocol: what must match and what may differ

**Bit-compatible with the vendor image** (consumers: the mainline `hynitron_cstxxx` driver with
`kernel/patches/0002` and `0004`, `cstfw`, `cstfw-rec`, `touchprobe`):

| Item | Specification |
|---|---|
| report `0xD000-0xD03F`: points, count byte `D005`, `0xAB` at `D006`, diagnostic tail; release report and palm empty report | touch-firmware.md 8.4, 5.2; built by the ROM's `report_build` except the two flash-written reports |
| acknowledge `D0 00 AB` and the wait for it (at most 37500 passes) | 5.2, algorithms 16 |
| `0xD040` counter block with its check bytes, status bytes `0xD045-0xD04C` (`0xD04B` proximity, `0xD04C` = `0xa8`) | 4, 8.2, reference I²C register map |
| `0xD1xx` commands through `d1xx_dispatch`, `D10E` in the flash handler | 8.2, 9.1 |
| trailer windows `0xD1F0-0xD213` and `0xD220-0xD240` (except `0xD220-0xD233`, above), the cap `0x51`, the filler `0xA5` for out-of-window addresses | 8.2 table |
| every register of the 8.2 per-event table, in the same access order (status mask `0xcf`, answers `0x10`, `0x14`, `0`) | 8.2 |
| INT: mode 0 low with a report until the end of the next scan; mode 2 the opposite levels **[C]** (8.5); dump modes; the pulses of `delay(100)` and `delay(40)` | 8.5, algorithms 15, 16 |
| frame pacing and modes: tick period from `0x20000a1e`, deep sleep `D105`/`D106`, mode 6 | 5, 5.1, 7, 9.2 |
| time from reset release to the first I²C answer: the application answers from about 28 ms (end of the boot window, G-BOOT-3) **[C]**; ours must not answer later than the vendor image, because the driver probes after reset and `cstfw` checks the new image with three `info` reads within about 1 s after flashing (rc 4 otherwise, touch-firmware.md 14.6) | G-BOOT-3; 14.6 item 4 |

**May differ** (not host-visible in normal use, or deliberately changed and documented when changed): code addresses
and size, the callback slot values, stack content, and therefore the bytes a host gets from a one-address-byte read at
`b >= 0x60` (RAM `0x20000010 + b`, inside the stack), from a read after a bare `0xD1xx` command (one byte from
`0x200000e1`) (8.2) and the last 8 bytes of the mode-6 channel buffer of `D119` and `D11A` (types `0xCD`, `0xEF`): the
ROM builds that buffer on its stack with room for `cfg[3] + cfg[4] + 4` = 25 u16 entries (50 bytes) (9.3) and the
per-channel test writes one u16 for each of the 21 channel pointers it walks (RX entries 0-7 and alternate ch 4-16,
touch-firmware-config.md 3.4) **[C, sim]**, so the last 4 entries (8 bytes) carry whatever the stack held (step-6
reviewer results); dead vendor code (Keil start-up, scatter table, the uncalled flash function, the gesture recogniser
path that cannot run); the bytes `0x1dc0-0x1dd3` behind `0xD220-0xD233` (zero on the vendor image; a build id could go
there, open decision for Jakub, **[I]** that no host relies on zeros); RAM the vendor leaves uninitialised at start,
which ours zeroes (section 2, G-BOOT-4), so a report read before the first report is built returns zeros on ours (with
`0xAB` at `D006` on both) and power-on content on the vendor (step-4 reviewer results, round 2). Any change of
behaviour beyond these (other frame period, scan order, thresholds) is a separate, later PR with its own measurement
plan; route A first reproduces the vendor.

## 6. Test strategy

| Layer | What | Who, where | Pass criterion |
|---|---|---|---|
| host unit tests | each pure module (`row`, `stats`, `edge`, `track`, `post`, `div` and the helpers, the `i2c` event function) compiled natively with `clang -fsanitize=undefined,address`, RAM through `ram.h` mapped to a host array; vectors from the documented pseudocode and edge cases (zero divisors, saturations, wraps) | developers, CI | exact |
| build checks | size 7680, checksum, `0x1dd4-0x1dfb` equal to the documented bytes, `0x1dc0-0x1dd3` zero or build id, vector Thumb bits, sections and symbols in allowed ranges, no undefined symbol, relocation ranges, static stack check | developers, CI | exact |
| emulator runs of our image | `cstsim.py run`, `record`, `matrix` with the local ROM, every scenario, `ram_policy` `zero`, `kept`, `random`, the `trigger` and `i2c_timing` variants; stack high-water; start-up time | developers, locally (the ROM is not in CI) | no finding, no fault or reset, stack and start-up within section 2 |
| replay | recorded raw sessions (`replay.py`; recordings stay in `local/`, only scores and digests go to git) | developers on our image; reviewer for the vendor comparison | as lockstep below |
| lockstep, gates, coverage | our image against the vendor image (`cstsim.py lockstep`, `host` and `deep`); `check_i2c.py --flash <image> --entry vector` and the same with `--rom-dispatch`; instruction coverage and mutation runs | separate reviewer, locally | per output, below; behavioural differences only |

Tolerances per output (the simulator's comparison classes, touch-firmware-sim.md "Lockstep"):

| Output | Tolerance |
|---|---|
| bytes of every I²C transaction, number and order of transactions and INT edges | identical, except the stack-content reads of section 5 (one-address-byte reads at `b >= 0x60`, the read after a bare `0xD1xx`), which the scenarios either avoid or the comparison masks; under `ram_policy` `random` also one-address-byte reads of the unused bytes below, and the content of reads of report bytes that nothing wrote yet, for example the start-up release report (28-byte read at about 273 ms: random bytes on the vendor image, zeros with `0xAB` at byte 6 on ours); accepted, deliberate difference (G-BOOT-4 zeroing, row below) |
| time of each host-visible event | shift at most one conversion quantum (0.77 ms), the `timing` class; mean frame period within 1 % of the vendor run |
| `0xD040` counter values | identical sequence |
| `deep` profile RAM per frame | identical outside the stack and the callback slots `0x20000ab4-0x20000ac7`, within the window of each step (section 7); under `ram_policy` `random` not compared in `0x20000000-0x2000006f` and `0x20000370-0x20000aef` where the vendor image has not written a byte yet: we zero both ranges at start (G-BOOT-4, deliberate) and the vendor image leaves about 1040 bytes in them uninitialised; accepted, deliberate difference. The rule applies per bit: a byte the vendor image only read-modify-writes keeps its random content in the bits outside the mask of every read-modify-write it has done since the reset, up to that frame, so those bits are not compared in that frame (for example `flags2` `0x20000ab1`, vendor `0x35` against our `0x05` from frame 0 on: bits 4-5 survive on the vendor image and are zero on ours). Under `zero` both ranges are compared in full, so a stray write of ours to a byte the vendor image never writes is caught there; under `kept` the `random` rule applies to the bytes and bits the vendor image has not written since the reset, because they keep their content from before it while ours are zeroed. MMIO stays identical under every policy |
| `deep` profile ordered MMIO writes per frame | identical within the window of each step |
| replayed reports (coordinates, ids, events) | identical to the vendor image on the same recording |

`--resync` cannot be used: it copies CPU registers and stack between arms and needs images with the same code layout
(touch-firmware-sim.md "Lockstep").

**Sign-off** (touch-firmware-sim.md, "Why the gate is not met in phase 1"): agreement with the vendor image is
evidence only for the code and values the scenarios reach. Every sign-off states the instruction coverage of our image
per scenario set and lists uncovered code as unverified; the mutation gate is applied to all first-order mutants of
our own code, measured on executed code, with unreached mutants reported against a coverage target; code reached but
not visible at host level needs the `deep` profile; behaviour outside the scenarios (long-running counters, error
paths) still needs panel validation. "Reproduces the vendor" is always scoped to the reached code.

**CI**: a new workflow `.github/workflows/touchfw-app.yml` (paths `tools/touchfw/app/**`, `tools/touchfw/cstimg.py`,
`tools/touchfw/sim/tests/fwbuild.py`, this document): host tests, cross build and build checks, and an attestation
check. `attest.py` today hashes only `tools/touchfw/sim` and `tools/touchfw/re`; an `app` tier must hash
`tools/touchfw/app/**` including the configuration sources, the linker and the simulator, and record the sha256 of the
built image, of the ROM and, for the reviewer's runs, of the vendor image. `touchfw-sim.yml` stays as it is, with the
shared linker module added to its paths.

## 7. Implementation steps

Each step is one PR, reviewed by the `reviewer` (Opus) with the high-risk aspects named below as explicit review
questions. One `risk-reviewer` (Fable 5.2) review covers the release-candidate image and the flash plan together
(step 8), before anything can reach the chip (CLAUDE.md: touch controller flashing). Comparison windows: our image
lacks the functions of later steps, so its RAM and MMIO diverge from the vendor once a missing function would have
run; each step names the window inside which the reviewer's lockstep must be identical, and every difference after it
must be attributable to a missing function.

| Step | Content | Acceptance (developers / reviewer window) | High-risk aspects |
|---|---|---|---|
| 0 | build chain (`link.py`, `build.py`, packer, checksum, layout and stack checks, helper inventory by compiling every module); minimal image: vectors, reset with RAM zeroing, init in vendor order, IRQ1, IRQ4 with `i2c_slave`, HardFault, timer-paced loop with `frame_start`, `0xD040` counter, `frame_wait`, no scan | developers: build checks in CI; `idle` and `i2c` clean, trailer rows and `0xD040` as specified, `D101`/`D109` accepted, `A5` filler, `D10E` resets, `record` twin `info` passes. Reviewer: the stage-1 gate of touch-firmware.md 14.7, `check_i2c.py --flash <image> --entry vector` and with `--rom-dispatch`, 0 mismatches; host stream of `i2c` against the vendor | flash layout, boot and start-up, I²C and IRQ timing |
| 1 | `cb_div`/`cb_mod` and the helpers, `cb_afe_loader`, `cb_row`, IRQ3 wrapper, frame steps 1-14 (scan through `ref_minus_raw`, INT levels), `publish` for modes other than 0 and the mode-0 release path | developers: host tests; `idle`, `recal` clean. Reviewer window: from reset to the end of `ref_minus_raw` in the first frame, MMIO writes and RAM identical; in later frames of `idle` until the first difference | IRQ3 handling, INT levels, AFE register order |
| 2 | `row_spread_stat`, `raised_map_counter`, `noise_stat_cm`, `proximity` | host tests. Window: every frame through `proximity` on `idle` and `recal`, and on `standard`, `palm` up to the first frame with a candidate | — |
| 3 | `cb_edge`, `baseline_drift`, `key_handler`, `detect`, `frame_period` in the loop | host tests. Window: from reset through `detect` of the first frame with a candidate, over short runs that each start one touch at a different place (corners, edges, middle) | — |
| 4 | `tracker`, `trk_rule`, `trk_smooth_post` with the dead band, `gesture_post` | host tests. Window: all frames of the touch scenarios, RAM identical except the variables `publish` owns (`0x20000010-0x20000060`, `0x20000064`, `0x20000065`, `0x20000aec`), until the first shift of a frame boundary | — |
| 5 | full `publish`: acknowledge wait, release and palm reports, mode-0 INT | window: whole runs; `host` profile within the tolerances on every scenario, mainline-driver host program | INT timing, acknowledge wait |
| 6 | sleep and modes: `D105`/`D106`, `D10E` halt, mode 6 in `main` | `sleepreads`, `watchdog`, `mode6stay`, `i2c` within tolerances | watchdog and reset, IRQ2 wake |
| 7 | ROM fingerprint (section 2), stack high-water, start-up time | emulator with the real local ROM: the check passes (no fault, no unaligned access); with a one-byte change in the checked ROM range: no ROM call, no I²C answer; the reviewer verifies the expected value in the emulator; with the real ROM start-up as short as the vendor's; stack within section 2 | boot and start-up |
| 8 | release candidate: full lockstep tier, replay, the S configuration build, `cstsim.py matrix`, coverage and mutation sign-off (section 6), the stage-0 checklist of touch-firmware.md 14.7 | every tolerance met, sign-off written | Fable 5.2 review of the image and the flash plan |

The step-0 image is the stage-1 image of touch-firmware.md 14.7; the step-8 images (vendor and S configuration) are
stages 2 and 3.

**Status (2026-12-06).** Step 0 is built; the reviewer gate of step 0 has not run yet. The `D10E` halt `wfi` of 5.1
step 4 moved from step 6 into step 0: without a scan the frame is too short for the 1-unit timer to expire before the
next `frame_start` feeds the watchdog, so `D10E` resets only with the halt in place. The frame loop also sets the tick
to 24 when the halt flag is set (touch-firmware.md 5, step 2, `0x02f2`), as the vendor does; `D10E` itself sets it
in the I²C handler (8.2), so the step only matters for a halt flag set between `frame_start` and `frame_wait`.

Frame rate: until `frame_period` arrives (step 3) the period stays `cfg[0x6b]` = 9 units, so the step-0 image runs
at about 110 frames/s, and `accept.py` checks the `0xD040` counter against the period read from the image. For our
image the stage-1 criterion of touch-firmware.md 14.7 ("about 83 frames/s") is therefore about 110 frames/s.

Timing for step 7: in `idle` our first frame starts 0.149 ms later than the vendor's (48.176 against 48.027 ms
after reset), which bears on precondition (b) of touch-firmware.md 14.7.

**Step 1 status (2026-12-06).** Built; the reviewer gate of step 1 has not run. New modules: `div.c` (`cb_div`,
`cb_mod`, `__aeabi_idiv`, `__aeabi_uidiv`, `__aeabi_idivmod`, `__aeabi_uidivmod`: restoring shift-subtract on
magnitudes; zero divisor gives quotient 0 and remainder = dividend; `INT_MIN / -1` wraps to `INT_MIN`, remainder 0,
the two's-complement result libgcc gives **[I]**), `afe.c` (`cb_afe_loader`, the five 16-bit writes in the 14.4
order `0x4000108a`, `0x40001082`, `0x40001086`, `0x40001088`, `0x4000106e`), `row.c` (`cb_row`, algorithms 4),
`report.c` (`int_release` for frame step 14 and `publish`), and in `irq.c` the IRQ3 handler `irq3_afe`
(`0x40001084 |= 0x80`, then `bl rom_irq3_line_done`; the exception frame saves r0-r3, r12, lr, pc, xPSR, the
handler pushes 8 bytes, the ROM preserves r4-r7, nothing masks interrupts). `app_init` stores the callback slots
after the table pointers, as `0x01ce` step 2; `0x20000abc` stays 0 until `cb_edge` (step 3), harmless while `detect`
is not called. The frame loop runs touch-firmware.md section 5 steps 1-5, 7-10, 12, 14, 18, 19; steps 6, 11 and 13
(flash statistics) are step 2, steps 15-17 later. `recal` is called every frame and acts only on flag bit 0
(12.2). Deviations: `publish` has the `publish_hook` call for modes other than 0 and the release path (recal mark
`0x55`, or `0x20000064 == 0x55` with `quiet_frames == 6`) in every mode, which the step-1 row needs for the INT
levels of 8.5; the report-wanted branch (acknowledge wait, palm, `report_build`) is step 5 and cannot run before
it, because only the flash tracker writes `touch_count`. Every configuration byte is now read at run time through
`cfg_u8` (a volatile read): with `cfg` visible in the one translation unit clang folded `cfg[0x21]` to 0 and
deleted the `secondary_scan` call, so a `cstimg.py set` of such a byte would not have reached our code; the step-0
INT pin set-up reads `cfg[0x26]` the same way now, and `test_build` checks that `rom_secondary_scan` stays in the
call graph.

Results: static stack peak 700 of 768 bytes (scan phase 676 through `secondary_scan` 376 + `cb_div` 40; outside it
568 through the assumed 520 of `ref_minus_raw` + `cb_div` 40, plus IRQ4 96 and IRQ1 36). Measured on our image with
every instruction (`take_point` `instr`), nested interrupts excluded, veneer included: `prescan_setup` 32, `recal`
152, `noise_listen` 88, `main_scan` 232 (equal to the vendor-image bounds of section 2, now with our callbacks),
`ref_minus_raw` 184 (stated bound 520), and with `cfg[0x21]` = 1 `secondary_scan` 184 over 100 calls (stated bound
376, kept on the safe side in `rom.py`; `accept.py` fails that run on a reset or on any finding other than this
simulator model gap: it reports `afe_duration` findings
because the model knows no conversion time for `0x40001086 = 0x101`, the `cfg16(0xaa)` value `secondary_scan`
writes). Stack high-water over whole runs: 280 bytes in `idle`, 304 in `recal`. Timing: the first frame starts
48.19 ms after reset, the start-up release report pulls INT low at 272.8 ms (the vendor's measured pulse came
0.2-0.3 s after reset, algorithms 16), INT goes high again at 284.5 ms after `ref_minus_raw` of the next frame;
mean frame period 9.09 ms in `idle` (period 9 until `frame_period`, step 3) and 15.8 ms in `recal`, where marked
rows get 3 conversions. The step-0 host probe keeps its read-only checks (`D101`, `D1F0-D20F`, `D220-D240`, `A5`
filler) at about 60 ms after reset, inside the calibration frame when the Linux driver probes, and measures the
`0xD040` counter rate only from 410 ms: during the calibration frame (about 225 ms) the counter stays at 1, as on
the vendor image. Mode runs: `D108` during the calibration frame (mode 2) gives INT low after `ref_minus_raw` of
frame 1, high from the release report in frame 1 (`int_signal` in a non-zero mode), low again after
`ref_minus_raw` of frame 2 and no further edge; `D10B` (mode 3) makes `publish_hook` return non-zero, so no release
report is sent, the recal mark stays `0x55` and INT never moves. Mode 7 (`D101`) runs in the step-0 probe without an
INT check.

Reviewer results on the step-1 image (behaviour reviewer, 2026-12-06): the stage-1 gate `check_i2c.py` 0/1000 in
both modes. Step-1 window (reset to the end of the first `ref_minus_raw`) with panel noise 0: MMIO identical in
order, width and value, RAM identical except `row_spread` `0x20000001`, which the vendor sets about 11.7 ms before
the first `ref_minus_raw` ends (the step-2 window must expect it there). With the scenario noise the window differs
only because our start-up is about 149 µs later and the noise is time-binned (a step-7 topic). Later `idle` frames:
MMIO identical per frame through 190 frames; the RAM differences from frame 2 on are all step-2 or step-3
variables. Mode-0 INT edges: vendor low 273.337 ms, high 285.447 ms; ours 272.801 ms and 284.483 ms. The rise is
963 µs early, outside the 0.77 ms quantum, because the vendor runs the step-2 statistics between `ref_minus_raw`
and the INT edge; it is expected to come into tolerance with step 2. Divide `INT_MIN / -1` identical (quotient
`INT_MIN`, remainder 0); access widths identical (`0x40001084` 16-bit, INT 8-bit). `recal`: the first host-visible
difference is the mode-0 report path at about 730-747 ms (step 5).

**Step 2 status (2026-12-06).** Built; review round 1 done, its findings fixed (below). New modules: `stats.c`
(`row_spread_stat`, `raised_map_counter`, `noise_stat_cm`, algorithms 7.1-7.3) and `post.c` (`proximity`, algorithms
15). The frame loop now runs touch-firmware.md section 5 steps 1-15, 18 and 19: `row_spread_stat` after `recal`
and before `secondary_scan`, and inside the scan `raised_map_counter` after `main_scan`, `noise_stat_cm` after
`ref_minus_raw`, then `young_limit`, the INT level, and `proximity`. `int_level` in `report.c` is shared with the
proximity pulse (INT low, `delay(40)`, INT high, in any mode). `row_spread_stat` and `noise_stat_cm` use the fixed
13 × 8 map of the pseudocode, not `cfg[0x03]`/`cfg[0x06]` (both 13 in every configuration we build). Round 1 fixes,
after the corrections of algorithms 0.1, 7.1 and 7.3 and of the reference RAM map: `noise_stat_cm` stores `neg` at
`0x2000089e` and `pos` at `0x200008a0` right after the sums, and on a pass without a recalibration request writes the
rest of the statistics block after the row loop (`+6` `detect_thr`, `+8` `row_spread` read at entry, `+0x0a` the
palm hold-off after its update, `+0x0c` `0x20000003`, `+0x12`/`+0x14` the frame counter halves, `+0x16` `neg_peak`);
`row_spread_stat` truncates each node value to u16 and compares unsigned; the row sum of the common-mode correction
wraps as s16. The host-test reference models were rewritten from the corrected text, with tests of the block on a
full pass and on both recalibration returns, the u16 wrap in `row_spread_stat` and the s16 wrap of the row sum.
Choices the documents leave open **[I]**: `raised_map_counter` leaves `raised_frames` unchanged when the raw image is
abnormal but the palm hold-off runs, and does not count past 100 (a value above 100 is never written). Whether the
statistic runs on a frame whose scan is skipped (step 8 of section 5) is not tested: the skip needs a period other
than `cfg[0x6b]`, which only `frame_period` (step 3) sets.

Results (ours): static stack peak 700 of 768 bytes, unchanged (scan phase 676 through `secondary_scan`; outside it
568 through `noise_stat_cm` 40 + the assumed 520 of `delay`, which touch-firmware-reference.md lists with 0 bytes,
plus IRQ4 96 and IRQ1 36). Stack high-water 280 bytes in `idle`, 304 in `recal` and `palm`. `row_spread_stat` of
the first frame returns 11.69 ms before the first `ref_minus_raw` ends. Mode-0 INT in `idle`: low 273.160 ms, high
285.200 ms. Mean frame period 9.09 ms in `idle`, 16.5 ms in `recal`, 11.7 ms in `standard`, 12.8 ms in `palm` (period
9 until `frame_period`, step 3). In `recal` the negative finger holds `raised_frames` up to 20 and the next frame
requests a calibration (INT low again at 2256.4 ms); in `standard` and `palm` the palm hold-off reaches 59.
`proximity` with `0xD04B` = 1 and a hover over rows 0-3 (own run, no driver): the first change from the host's 1 to
`0x80` gives no pulse, then four changes between `0x80` and `0x81` give four INT low pulses of 0.386 ms each; in
`standard` and `palm` it stays `0x80`, because `cand_count` is 0 until `detect` (step 3). The uneven-calibration path
of `noise_stat_cm` (`row_spread` > 25, watchdog feed and `delay(5000)`) is reached only by the host tests.

Reviewer results on the round-1 image (behaviour reviewer, 2026-12-06, before the fixes above): stage-1 gate
`check_i2c.py` 0/1000 in both modes (`--rom-dispatch` `timer_load` 0/2000). MMIO identical through the window: `idle`
through frame 200, until the step-3 period change at 2092.7 ms; `recal` and `standard` through frame 48, `palm`
through frame 47, the first differences coming from steps 3 and 5. With the vendor's entry RAM injected, 0 return
differences over about 2,100 calls of the four functions apart from the host-timed `0xD040` bytes; row common-mode
correction identical. `row_spread` 46, first stored at 261.071 ms on the vendor image and 261.189 ms on ours;
`raised_frames` peak 20; palm hold-off maximum 59; recalibration request in frame 114 and recalibration in frame 115
on both. Mode-0 INT in `idle`: vendor 273.338/285.448 ms, ours 273.141/285.167 ms, within the 0.77 ms quantum.
Proximity state changes in the same frames on both, 4 pulses of 0.386 ms; on the vendor image `palm` and `standard`
reach "near" only through `cand_count` from step 3. Mean frame periods differ by 1.7-8.6 % until `frame_period`
(step 3). Findings fixed since: `pos`/`neg` in swapped words, the missing statistics words, the signed compare in
`row_spread_stat`, the 32-bit row sum; the step-2 order check now also requires the INT release (frame step 14)
before `proximity`.

Reviewer results on the fixed image (behaviour reviewer, round 2, image sha256 `02a7c62c...4a17`): stage-1 gate 0/1000
in both modes; with the vendor's entry RAM injected, the four functions return identical RAM over about 2,100 calls,
the whole statistics block included, also on the recalibration-request frames; per frame, the step-2 variables are
identical over whole runs in `idle`, `recal` and `palm`, and the statistics block in every `idle` frame. The block
differences from frame 47 on come from a different input difference map after the vendor's `baseline_drift` changes
the reference in frame 40 (step 3). Mode-0 INT in `idle`: ours 273.156 / 285.197 ms against 273.338 / 285.448 ms,
largest shift 246.5 µs. On the stock panel `row_spread` is 38 on the vendor image and 64 on ours from the first frame:
the stock panel keys noise to 50 µs bins and our start-up is about 0.15 ms later (step 7), so the calibration frame
samples different noise; on a panel model with noise keyed by frame and conversion both images give 46.

- `TOUCHFW_LOCAL=<dir with the ROM> python -B tools/touchfw/app/accept.py run --step step2 --write`: the step-2
  acceptance (`idle`, `recal`, `standard`, `palm` with each RAM policy: frame steps in vendor order through
  `noise_stat_cm`, the INT release and `proximity`, no finding or unexpected reset; in `idle` and `recal` also the step-1 items, INT high only after
  `noise_stat_cm` of its frame and `0xD04B` untouched; the proximity run; stack high-water), written to
  `attestation/step2.json`, checked in CI like steps 0 and 1. About 4.5 minutes.

**Step 3 status (2026-12-06).** Built and reviewed: Opus code review clean after 3 rounds, behaviour reviewer results below. New module `edge.c` (`cb_edge`,
touch-firmware.md 14.4 and algorithms 11 "Edge callback"): `x = min(|*inner| << 7 / *peak, 127)` through the signed
divide with the `cb_div` contract (0 for a zero peak), `256 - x` when the index is != 0 (row for axis 1, column for
axis 0), plus the signed offset `cfg[0x5b..0x5e]` read by the callback itself and chosen by the same index test,
clamped to 0..256; r0 is ignored, as on the vendor image. This is the corrected 14.4 / algorithms 11 text ("Edge
callback" and "Edge cases"): 32-bit `|*inner|` (-32768 gives 32768), signed compare at 127, zero peak gives 0, and on
an axis of length 1 the near byte without the mirror although the ROM passes the far byte in r0; the host tests
cover each of these. `app_init` stores it in `0x20000abc` between `cb_mod` and `cb_row`, the vendor order.
The frame loop now runs section 5 steps 1-16, 18 and 19: after `proximity` it calls `baseline_drift`, `key_handler`,
`detect` and `frame_period` inside the scan branch, so a frame skipped at step 8 runs none of them (it goes straight
to `publish`). `detect` gets `noise_stat_cm` (Thumb bit) as its hook because the vendor
passes it: a 0 hook would also be safe, since `detect_core` skips a zero hook with any `cfg[0x22]` (touch-firmware.md
5 and 14.4), but with `cfg[0x22]` != 0 and the second detection pass the vendor runs `noise_stat_cm` again, and so
do we. `edge.c`, its host tests and the `accept.py` reference formula all follow the same text, so the vendor-image
run is the independent confirmation; a peak that reaches the callback from the ROM is always `>= detect_thr > 0`, so
the zero and negative peak cases are reached only by the host tests. The vendor `cb_edge` divides through the
`cb_div` slot (12.5); ours calls the divide helper directly (clang inlines `cb_div`, zero test included), which gives
the same result while the slot holds our `cb_div`; the stack graph follows the call our build makes (`cb_edge` 16
+ `sdivmod` 16 + `udivmod` 16 = 48 bytes), which bounds what runs; a slot call would add the 8-byte `cb_div` frame
(56), still inside the 68-byte margin. The stack bound of `rom_delay` is
now 0, from the reference ROM table (`0xd516` own frame 0, worst path 0, direct call), instead of the assumed 520;
`rom.py` names `noise_stat_cm` as the `detect` hook edge (`rom.DETECT_HOOK`; `accept.py` checks that `detect` gets
exactly that function in r0), and the stack check now fails when a callback or hook named on a ROM entry the image
calls is not a function of the image (until step 3 the hook was named `detect_hook`, which matched nothing and was
skipped silently). `baseline_drift`, `key_handler` and `frame_period` keep the
assumed 520.

Results (ours): static stack peak 700 of 768 bytes, unchanged; outside the scan 568 through `rom_detect` 512 +
`cb_edge` 16 + the divide 32 (and equally through the assumed 520 of `baseline_drift` + `cb_mod`), plus IRQ4 96 and
IRQ1 36; scan phase 676 as before. Measured below `rom_detect` with our callbacks, veneer included: 528 bytes on edge
and corner touches, 520 in the middle (static bound 560). Stack high-water 280 bytes in `idle`, 592 in `recal` and
`palm`, 536 in the single-touch runs (528 for the middle touch). Mean frame period with `frame_period`: 9.94 ms in
`idle` (period 12 after 200 quiet frames), 16.9 ms in `recal`, 11.9 ms in `standard`, 13.0 ms in `palm`, 10.2-10.8 ms
in the 1.5 s touch runs. Mode-0 INT in `idle`: low 273.384 ms, high 285.424 ms. Single-touch runs (amplitude 150,
700-1100 ms, one per corner, edge midpoint and the middle): `detect` finds one candidate in 23-30 frames of each;
`cb_edge` is called for both axes at the corners (60-62 calls), only axis 1 at the row 0 and row 12 midpoints, only
axis 0 at the column 0 and column 7 midpoints, never in the middle; in `standard` 50 calls; every return equals the
reference formula computed from the call's arguments in the emulator. `palm` and `standard` now reach proximity
"near" through `cand_count` (INT pulses of 0.40 ms). Scan skip: with `cfg[0x21]` = `0x10` the period hold of
touch-firmware.md 5.3 applies (one full frame in 33 while nothing wakes the panel), so most frames are skipped: in `accept.py` (`idle` panel, 4 s) 229 skipped and 7 full frames,
mean period 14.8 ms; a full frame, with the scan, `detect` and `frame_period`, runs every 33 frames (the 33rd, 66th,
... frame after the first `frame_start`, the first starting at 1495 ms). A
skipped frame runs `row_spread_stat` (step 6) and not `raised_map_counter`, `noise_stat_cm` or `proximity`, which
answers the step-2 question; findings only the `afe_duration` model gap of `secondary_scan`. `accept.py` requires
every frame to be one of the two kinds, at least one of each, and lists the full frames.

- `TOUCHFW_LOCAL=<dir with the ROM> python -B tools/touchfw/app/accept.py run --step step3 --write`: the step-3
  acceptance (`idle`, `recal`, `standard`, `palm` with each RAM policy: frame steps in vendor order through
  `frame_period` and `publish`, callback slots with `cb_edge`, the `detect` hook, every `cb_edge` return against the
  formula, the step-1 INT items in `idle` and `recal`; nine single-touch runs with stack high-water and the depth
  below `rom_detect`; the `cfg[0x21]` = `0x10` skip run), written to `attestation/step3.json`, checked in CI like
  steps 0-2. About 5 minutes.

Reviewer results on the step-3 image (behaviour reviewer, 2026-12-06, image sha256 `81ae524f...2000`): stage-1 gate
`check_i2c.py` 0/1000 in both modes (`--rom-dispatch` `timer_load` 0/2000). Lockstep on `idle`, `recal`,
`standard`, `palm` and the nine single-touch runs, with quiet noise and with noise keyed by frame: the window ends at
`detect` of the first frame with a candidate (frame 50, about 712-728 ms; `idle` has none, so the whole run). MMIO
identical in order, width and value (for example 22451 writes on both in the middle run); RAM identical at every
`detect` return except `no_cand_frames` `0x20000006` from frame 4 (tracker, step 4); at frame boundaries the vendor
writes `0xFF` over `raw_diff` `0x20000668-0x2000066d` after `frame_period` (tracker scratch, step 4). Per frame
`cand_count`, the candidate list, `ref_map` and the drift accumulators and the period `0x20000a1e` identical, and
the four step-3 ROM calls in the same order every frame. First differences after the window: frame 51 (725-730 ms)
the mode-0 report INT and report buffer (step 5), `touch_count` `0x20000a23` from frame 49 (step 4); in `palm` the
scan data at frame 76 (1517 ms), after a drift of about 3 µs per frame over the long palm frames. A per-frame
input/output check over 1949 frames found 0 frames with equal step-3 inputs and different outputs. With the stock
time-binned noise the window differs from the calibration frame on (`0x40001058` `0xfa0` against `0xfe0`,
`row_spread`), the step-7 start-up shift. `cb_edge`: call counts equal to the vendor's (corners 62/60, edge
midpoints 31, 24, 24, 30, middle 0, `standard` 48) with identical arguments and returns; an injected oracle gave 0
mismatches over 100,000 calls (25 offset sets, random r0, negative inner, zero and negative peak, both axes,
out-of-range axis, row and column), and a control with every offset +1 gave 2000 mismatches in 2000. Mean frame
period in `idle` 9.9303 ms vendor against 9.9293 ms ours (-0.01 %); the touch runs and `recal` within 0.35 %.
Mode-0 INT in `idle`: vendor 273.337/285.447 ms, ours 273.384/285.424 ms, largest shift 47.3 µs. Scan skip with
`cfg[0x21]` = `0x10`: the full frames are the same frames on both images (32, 65, 98, ... counted from the first
`frame_start` as 0; the first starts at 1495.9 ms vendor, 1495.4 ms ours), with the same ROM call sequence per
frame, under every RAM policy. Proximity "near" through `cand_count`: 4 pulses on both in `palm` and `standard`, 0.401 against 0.402 ms;
the first "near" in `standard` at 3074.2 ms ours against 3074.7 ms vendor. Not a bug: the leftover r0/r1 at the
entry of `baseline_drift` differ from the vendor's (the four entries take no argument besides the `detect` hook),
with no effect on any output. Not covered: the `kept` and `random` RAM policies in the lockstep.

**Step 4 status (2026-12-06).** Built and reviewed: Opus code review clean (round 1 nits fixed in round 2, the changes A-D of round 2 reviewed and its nits fixed in round 3), behaviour reviewer results below. New module
`track.c` with `tracker` (flash `0x12e0`), `trk_rule` (flash `0x1222`) and `trk_smooth_post` (flash `0x1086`), and `gesture_post`
(`0x096c`) in `post.c`, written from touch-firmware.md 5 and algorithms 12. Frame step 17 runs `tracker` and then
`gesture_post` after `frame_period` inside the scan branch, so a frame skipped at step 8 runs neither. `tracker`
returns at once in mode 5; otherwise it frees each slot whose hold is 0, calls `trk_cost`, `trk_assign`,
`trk_update` and `smooth` of the ROM directly (no veneer), decides continue or birth with `trk_rule`, and the
post-pass extrapolates a slot on its third missed frame through `smooth(slot, 9)` with the flash dead band
(`cfg16(0xae) >> 2` against `|dx| + |dy|`), counts the hold down, reports the slots that are old enough and clamps
their position to `0..cfg16(0xa0/0xa2)`. `gesture_post` calls the ROM gesture entry only while `0x20000a71` is set
and the mask `cfg32(0x1f8)` is not 0; `0xff` (wake) sets the period from `cfg[0x6a]`, the period hold to 2, the quiet
frames to 0 and frees every slot; a code 1-32 whose mask bit is set clears `0x20000a71`.

Publish while `touch_count` != 0 (or a key event of `cfg[0x28]` presses, or a gesture pending): in step 4 it
returned after the hook check without writing `0x20000064`, without an acknowledge wait, without a report and without
an INT edge, so a held touch never produced a release report. The release path is unchanged once `touch_count` is 0.
Step 5 added the touch report in that branch (step 5 status below).

Stack (`rom.py`, every bound with its basis): `trk_cost` 72, `trk_assign` 84, `trk_update` 72 (its worst path is
the call of `smooth`), `smooth` 48, each plus the `cb_div` slot (12.2 lists slot `+0x04` for the tracking entries;
for `trk_assign` this is a conservative choice), all from the reference ROM function table. Deviation: `gesture` is
now 92 (worst path 84 plus the veneer `0xdf48`) instead of the assumed 520, which with 520 made the gesture path the
peak (716, margin 52). Round 2 replaced the last assumed 520s by the same table (worst path plus the veneer 8,
callbacks on top): `slots_init` 24, `state_reset` 24, `i2c_init` 24, `clock_afe_init` 8, `nvic_init` 16,
`frame_start` 16, `ref_minus_raw` 144 (+ `cb_div`), `baseline_drift` 64 (+ `cb_mod`), `key_handler` 44,
`frame_period` 28, `report_build` 60, `publish_hook` 96, `deep_sleep` 8 (direct); `rom.py` no longer has an assumed
bound. `ref_minus_raw` with `cb_div` is 184, equal to the depth measured below it, and the step-1 stack check now
requires every measured depth to stay within its static bound. Static peak 700 of 768 bytes, margin 68, unchanged;
the tightest path is now only `rom_detect` (560 with `cb_edge` and the divide), 568 outside the scan plus IRQ4 96
and IRQ1 36: detect path margin 68. Below `frame_loop` (8) the next calls outside the scan go 184 deep
(`ref_minus_raw`), 148 (`tracker`, `gesture_post`) and 112 (`publish`; 128 since step 5); in the scan phase the main path is 424
through `secondary_scan` (376). Tracker path: `frame_loop` 8 + `tracker` 24 + `trk_assign` 84 +
`cb_div` 40 = 156, with the interrupts 288, margin 480. Measured, veneer and our callbacks included: below
`trk_update` 112, `trk_cost` 112 at most, `trk_assign` 84, `smooth` 88, `rom_detect` 520-528; stack high-water 592
bytes in `standard`, 528-536 in the single-touch runs.

Round 2 (2026-12-07). (A) Every `accept.py` run of our image, all steps, now has the simulator's `alignment_check`
on, so an unaligned halfword or word access by our code, or by the ROM under our callbacks, stops the run as a
fault; steps 0-4 pass with it, so no unaligned access was found. (B) The stack bounds above. (C) Build guardrails:
`pack.check_vectors` requires every handler slot (reset, HardFault, IRQ0-IRQ4) to be non-zero, Thumb and inside
placed code (IRQ2 points at `irq_spin` until step 6); `link.place` fails unless `.vectors`, `.cfg` and `.trailer`
are each placed exactly once; `isa.judge` also rejects every `msr` (our image needs none), `udf`, and any write
to pc other than `bl`, `b`, `bx lr` and `pop {..., pc}` (`mov pc`, `add pc`, `ldr pc`, `ldm {..., pc}`); unit
tests in `test_pack.py`, `test_link.py` and `test_stack.py`. The images did not change. (D) The step-4 acceptance
also runs the simulator's `targeted` scenario (several fingers) with each RAM policy: `touch_count` up to 3, up to
4 live slots, `trk_assign` 42 calls, every one with 3 live slots (the scenario has at most three fingers down at
once; 4-6 live slots are covered by the reviewer's probes, reviewer results round 2), 3 releases checked and none stuck. The `i2c` event
function now has the host tests that section 6 lists: the C model of `irq4_i2c` against a model
of touch-firmware.md 8.2 (each event, the masked status, the `0xD1xx` commands with `D10E`, `0xD040`, the
trailer windows, `0xD000-0xD050`, the sentinel and the cap, the 8-bit count wrap, the polled-mode branch) and
2000 random transaction sequences.

Results (ours): `idle`, `recal`, `standard` and `palm` pass under each RAM policy (tracker ROM calls only inside
`tracker`, slot records plausible after every `tracker`, no release report while `touch_count` != 0, `touch_count`
up to 2 in the touch scenarios, 0 and no ROM tracker call in `idle`; after 5 frames without a candidate following a
candidate frame, `touch_count` 0 and every slot free: 5 such releases in `standard`, 4 in `palm`, 1 in `recal`). The
nine single-touch runs give one id, a position spread below 40 and the lift sequence of algorithms 12.5 (missed frames
1-2 silent, 3 reported pressed with flags 3, 4 reported released with flags 0, 5 nothing; slot free at the end). The stack run reaches every
tracker ROM entry, `trk_assign` included, within its static bound; with `D10D` during a touch `tracker` changes
nothing and calls no ROM entry, and `gesture_post` still runs. Mean frame period 9.94 ms in `idle`, 16.96 ms in
`recal`, 11.95 ms in `standard`, 13.07 ms in `palm`. In `recal`, one track (the finger at 700-6700 ms) stays
reported until the end of the run at 8600 ms because `detect` keeps one candidate there after the recalibration at
about 2.3 s; the vendor image does the same (reviewer results below); `accept.py` therefore does not require a
release to be reached in `recal`, only that every release it reaches frees the slots.

The questions written for the behaviour reviewer are settled (results below) and the answers are in
touch-firmware-algorithms.md: `trk_rule` compares the output position `+0x0e`/`+0x10` (12.3); the `no_cand_frames`
reset is the literal reading (12.2); the gesture wake writes only the id byte, and codes outside 1-32 leave
`0x20000a71` set (15); the clamp takes the limit zero-extended (12.5); the dead band matches, the signedness of the
cfg value cannot be observed. The vendor writes `0x55` to `0x20000064` at the first publish with `touch_count` != 0
and keeps it while touching: step 5 added that with the report path.

- `TOUCHFW_LOCAL=<dir with the ROM> python -B tools/touchfw/app/accept.py run --step step4 --write`: the step-4
  acceptance (`idle`, `recal`, `standard`, `palm`, `targeted` with each RAM policy: frame order through `tracker`,
  `gesture_post` and `publish`, the tracker items above; nine single-touch runs with the lift sequence and the depth
  below `rom_detect` and the tracker ROM entries; the `standard` stack run at every instruction; the mode-5 run),
  written to `attestation/step4.json`, checked in CI like steps 0-3. About 12 minutes.

Reviewer results on the step-4 image (behaviour reviewer, 2026-12-06, image sha256 `db071444...831a`): stage-1 gate
`check_i2c.py` 0/1000 in both modes (`--rom-dispatch` `timer_load` 0/2000). Lockstep: RAM identical at every
snapshot (`frame_start`, `tracker`, `gesture_post`, `publish` entry and return) inside the window; in `idle` all 278
frames, the whole call sequence (4135 calls) and the MMIO writes outside I²C (97,738) identical, host stream largest
shift 65.6 µs. Single-touch runs identical until the first frame after the lift at 1100 ms (frame 71, 1102-1104 ms,
for the middle and row-6 edges; frame 78, about 1110 ms, for corners 00 and 07 and edge 03 with keyed noise; corners
120 and 127 and edge 123 identical to the end at 1500 ms), with the same call sequence in all nine (24-31
`trk_cost`/`trk_update`, 3 `smooth`, 0 `trk_assign`). `standard`: first difference at frame 101 (1506 ms, after the
first lift), 145 tracker frames in the same order. `recal`: frame 95 (1515-1519 ms); the recalibration at 2259.8 ms
vendor against 2277.5 ms ours, both with 3 `state_reset`. `palm`: frame 94 (1919 ms) with keyed noise, frame 107
(2313 ms) without noise. Every first difference is in the tracker inputs (difference map, scan data) and comes from
the shifted frame boundary: the vendor `publish` runs the report path (step 5) and is 1.0-1.6 ms behind at the lift
in the single-touch runs, 2.7 ms in `standard`, about 10 ms in `recal`. The first MMIO difference outside I²C is
the vendor's report INT write in frame 51 (about 725-730 ms), step 5. Slot records, `touch_count`, `no_cand_frames`,
the scratch `0x20000668-0x200006bb`, `quiet_frames`, the tick period, the period hold and `gesture_state` identical
inside the window; the step-3 differences in `no_cand_frames` and the `0xFF` scratch are gone. Per-frame
input/output check (vendor RAM injected at the `tracker` entry): 0 differences over about 3,500 unperturbed frames
and over about 1,700 frames each of seven perturbation families (reported position, raw fields, rule inputs, dead
band, clamp, all of them, gestures), and 0 with clamp limits `0xFF00` and `0x8000` and `cfg16(0xae)` = `0xFFFC`.
`recal`: the vendor also keeps a track (born at about 3520 ms, ours 3516 ms) reported to the end at 8600 ms. Gesture
wake (`0xff`): only slot byte `+0` becomes `0x0f`, the tick period goes from 9 to 12 and the period hold from 0 to 2,
`touch_count` and `gesture_state` stay; `0x20000a71` stays set for codes 0, 17, 31, 33, 40, 64, `0x80`, `0xfe`,
`0xff` and is cleared for 1, 16 and 32 (mask `0x8000ffff`); the order of the gate tests cannot be observed. Not a
bug: leftover registers differ without effect (r2/r3 at `smooth`, r3 at `trk_update`, r1 the stack address passed
to `trk_cost`). Not covered: the `kept` and `random` RAM policies, the stock time-binned noise, mode 5 against the
vendor.

Reviewer results, round 2 (behaviour reviewer, 2026-12-07, image rebuilt at ba3ef1a and identical): `targeted`: RAM
identical at every snapshot until the `tracker` entry of frame 127 (2605.8 ms vendor, 2606.6 ms ours, keyed noise)
or frame 69 (1304 ms, no noise); the first differences are in the tracker inputs after the frame-boundary shift from
the vendor's report path (step 5); the injection check found 0 differences over 346 and 348 frames (69-72
`trk_cost`, 42-43 `trk_assign`, 158-161 `trk_update`). The reviewer's own 4-, 5- and 6-finger probes: injection 0
differences in both noise modes (about 220 frames each, 75-80 `trk_assign` calls with every live-slot count from 1
to N, `touch_count` up to 4, 5 and 6, up to 362 `trk_update`); window to frame 53 (789.6 ms, keyed) and frame 56
(867.4 ms). `alignment_check` on both images over `idle`, `recal`, `standard`, `palm`, `targeted`, the 6-finger probe
and the nine single-touch runs: no finding on either. `kept` RAM policy: identical to `zero` (first difference in
the same frame at the same time). `random` RAM policy: about 1764 bytes differ at the first `frame_start` because the
vendor leaves RAM uninitialised where ours zeroes it (section 2, G-BOOT-4); tracking is not affected (injection 0
differences over 113 frames in the middle touch and 578 in `standard`; a vendor birth keeps garbage in the
undocumented slot byte `+0x09` and a stale velocity `+0x14`/`+0x16` for one frame). One host-visible difference: the
first 28-byte report read at 273.5 ms returns uninitialised RAM on the vendor and zeros on ours except byte 6
(`0xAB` on both), a consequence of our RAM zeroing; accepted deviation, listed in section 5 under "may differ".

**Step 5 status (2026-12-07).** Built and reviewed: code review round 1 and behaviour reviewer results below. `publish`
in `report.c` now runs the report-wanted branch of touch-firmware.md 5.2 (step 4) with the INT levels of 8.5, written
from the behavioural text: `0x20000064` = `0x55`; in mode 0 a
non-zero palm hold-off `0x20000002` ends the publish, and only at 59 and 1 it first writes the empty report (`D000`
= `0xAB`, `D001-D005` = 0, `D006` = `0xAB`) and pulses INT low for `delay(100)`; otherwise it waits for the host's
acknowledge (`D000` == `0xAB`) for at most 37500 passes, sets `0x20000aec` = `0x20000010`, calls `report_build`
through its veneer and makes INT active (mode 0 low, every other mode high, as in 8.5). Other modes ignore the hold-off.
The release path is unchanged (its store order is corrected in round 1, below). The IRQ2 handler, the alternate channel table `cfg+0x188..0x1f7`, the ISR/main
read-modify-write races and the `frame_wait` wake stay in step 6; G-I2C-6 stays an accepted risk.

Acknowledge wait. Its time is the one timing the host sees, so the loop is shaped to cost what touch-firmware.md 7
(busy delay paragraph) gives for the vendor loop: 10 cycles per pass under the simulator's time model. Inlined into `publish`, clang produced a loop of 13-14
cycles; as its own `noinline` function `ack_wait` (flash `0x103c`) it compiles to seven instructions, `ldrb`, `cmp
#0xab`, `beq`, `adds`, `cmp`, `mov`, `blo` (2 + 1 + 1 + 1 + 1 + 1 + 3 = 10 cycles, 14 bytes in 4 fetch words), with
the volatile read of byte 0 in every pass. The call adds about 7 cycles once per wait. The counter is a `uint16_t` in
C; clang keeps it in a register and compares it before the increment, so the loop reads byte 0 exactly 37500 times on
a timeout. Choices the documents leave open **[I]**: the empty palm report writes bytes 0 to 6 in order, then the
pulse, low then high through `int_level`, starting from the high level that frame step 14 leaves; `0x20000aec` is
written after the wait, as 5.2 step 4 orders it; the vendor loop sits at an aligned address (`0x0650-0x065c`), ours at
`0x1042-0x104f`, the same number of fetch words; the INT level after `report_build` follows the mode byte read at that
moment, not at the entry of `publish`, so a `D1xx` mode command that arrives during a spinning wait sets the level of
the new mode.

Host tests: `publish` against a reference model over every branch (mode 0, modes 2, 7 and `0x0C`, hook non-zero,
gesture state, key events against `cfg[0x28]`, palm 59, 1 and other values, the wait ending on the acknowledge after
1, 2 and 37499 passes and timing out at 37500, the markers, `0x20000aec` at the build, INT levels and the pulse order)
and 3000 random cases; the test driver acknowledges at a chosen read of byte 0 and moves the I²C base at that moment,
so writing `0x20000aec` before the wait fails the tests. 81 host tests. Images before round 1: vendor configuration
sha256 `c59c6909...0036`, S `a5981a9f...8737`; region 1 4204 bytes used, 1348 free.

Results (ours): static stack peak 700 of 768 bytes, margin 68, unchanged; the tightest path is still `rom_detect`
(568 outside the scan plus IRQ4 96 and IRQ1 36). `publish` is now 120 deep (its frame 24 plus `publish_hook` 96; the
report branch 24 + `report_build` 60 = 84), 128 below `frame_loop`, 260 with the interrupts. Measured: below
`report_build` 60 (bound 60), `delay` 0 (bound 0), `publish_hook` 20 (bound 96), `rom_detect` 520-528 (560);
high-water 592 in `standard`, `palm` and mode 2, 528-536 in the single-touch runs. `idle`, `recal`, `standard`,
`palm` and `targeted` pass under each RAM policy: every report the driver reads equals the RAM report of its
publish and decodes (8.4) to the slots reported at the `report_build` entry; every wait ends on the acknowledge;
every INT edge is a report or release held low until after `noise_stat_cm` of the next frame, a palm pulse or a
proximity pulse; the release comes exactly when 5.2 step 3 allows it (in `targeted` 15 publishes after one lift,
while a large object keeps `quiet_frames` below 6). Mean frame period 9.94 ms in `idle`, 16.94 ms in `recal`, 11.93
ms in `standard`, 13.06 ms in `palm`, 13.28 ms in `targeted`, 10.19-10.86 ms in the touch runs. First report INT
low at 725.2-725.3 ms (corners, rows 0 and 12) and 730.2 ms (row 6), release INT 1148.1-1164.0 ms after the lift at
1100 ms. Palm pulses 1.006-1.015 ms, each read by the driver as the empty report. Without an acknowledge (a host that
reads but never writes `D0 00 AB`) each wait reads byte 0 37500 times, all 524958 pass pairs without an exception
entry between them 10 cycles apart (the 28 pairs with one take 63-65), and lasts 15.5068-15.5069 ms against the
nominal 15.5021 ms; the report is still built and INT goes low. Every frame with a report lasts 31.7-33.3 ms, from
the first (715.7 ms, whose wait already times out because nothing acknowledged the start-up release report); the
touched frame before it (700.3 ms, no report yet) lasts 15.5 ms. With an 18 ms driver latency 19 waits spin: 18 of
3.3-4.9 ms while the finger is down and one of 12.9 ms that starts at 1143.2 ms, after the lift at 1100 ms; each ends
while the acknowledge write is on the bus. Mode 2 (`D108` during a
touch): 80 reports built, also while the palm hold-off is non-zero, INT high at each report and low only at frame
step 14. Mode 3 (`D10B`): `publish_hook` returns non-zero, no report and no INT edge. Mode 7 (`D101`): reports
built, INT never pulled low, so the driver never acknowledges and 49 of 50 waits time out (frame period 21.7 ms).
The key-event path needs `cfg[0x07]` and the gesture state needs `0x20000a71`, neither reachable in the vendor
configuration; both are covered by the host tests only.

Earlier steps on the new image: the step-2 proximity run has no driver, and its hover finger now gives touch
reports; `accept.py` sets the INT pulses that start inside `publish` apart (30 in the run) and checks the
proximity pulses as before. The step-4 item on release reports while `touch_count` != 0 now tests the markers
instead of INT low inside `publish`, which step 5 uses for every report: no such publish clears a `0x55` marker it
found at entry, and in the touch scenarios at least one such publish is checked (24-309 per scenario).

Round 1 (2026-12-07). (A) `build.py` checks the acknowledge-wait loop (`isa.ack_wait_check`): exactly one loop in
`ack_wait`, 10 cycles per pass under the simulator's cycle table (`chip.insn_cycles`, a taken branch +2), 4 fetch
words, one `ldrb` and no store inside; it then runs `ack_wait` alone in unicorn and requires 37500 reads of the byte
`0x20000010`, one per pass, without an acknowledge, one read with it, and no write. A compiler that changes the loop
now fails `build.py`, locally and in the CI build steps (`accept.py check` with another compiler checks the source
hash only and would still pass); unit tests in `test_build.py` mutate the built loop (bound literal
37500, address `0x20000014`, an extra `ldrb`, an `ldrh`) and expect each to fail; `accept.py` uses the same analysis.
(B) `accept.py`: every `report_build` must follow an acknowledge wait of the same publish; the mode-2 wait item fails
when no wait runs; the no-acknowledge run requires every pass pair to be 10 cycles apart unless an exception entry
falls between them; the late-acknowledge run records every spinning wait with its start. (C) Behaviour review F2:
`send_release` writes byte 0, then byte 6, then byte 5, the vendor's order (touch-firmware.md 5.2 step 3 and
algorithms 16 corrected); not host-visible. The host driver records the order in which the report bytes change, and
the tests require 0, 6, 5 for the release and 0-6 for the palm report. 87 host tests. Images: vendor configuration
sha256 `8a229a58...d171`, S `630d4857...6430`; static stack and acceptance figures unchanged.

- `TOUCHFW_LOCAL=<dir with the ROM> python -B tools/touchfw/app/accept.py run --step step5 --write`: the step-5
  acceptance (`idle`, `recal`, `standard`, `palm`, `targeted` with each RAM policy, with the mainline driver: the
  step-3 and step-4 items and the report, acknowledge, INT, palm and release items above; nine single-touch runs
  with the depths and the first report INT; mode runs 2, 3 and 7; the palm run; the no-acknowledge run at every
  instruction; the late-acknowledge run; the stack run), written to `attestation/step5.json`, checked in CI like
  steps 0-4. About 12 minutes.
- `TOUCHFW_LOCAL=<dir with the ROM> python -B tools/touchfw/app/accept.py run --step step6 --write`: the step-6
  acceptance (`sleepreads` and `i2c` with each RAM policy, `watchdog`, `mode6stay` and the three streams with
  `d81_us` 60 and 0, the `D105` and `D106` sweeps at every instruction, the read-modify-write list, the stack run),
  written to `attestation/step6.json`, checked in CI like steps 0-5.

Reviewer results on the step-5 image (behaviour reviewer, 2026-12-07, image sha256 `c59c6909...0036`; the re-check
after round 1 confirmed them on `8a229a58...d171`, below):
`cstre.py check-docs` rc 0, `check-symbols` 442 rows, 0 problems; stage-1 gate `check_i2c.py` 0/1000 in both modes
(`--rom-dispatch` `timer_load` 0/2000); `verify-all` quick 12/12, unchanged apart from date and wall times;
`alignment_check` on both images over 23 scenarios, no finding. Method: keyed noise and aligned input (our image gets
the vendor run's conversion values per frame and conversion). With aligned input, RAM at every frame boundary, the
MMIO writes outside I²C and the host content and order are identical to the end in `idle`, `palm`, `targeted`, all
nine single-touch runs, the reviewer's 4-, 5- and 6-finger probes, `D108`, `D10B`, `D101`, a 3.6 s palm run, a
no-acknowledge run and an 18 ms latency run: the step-4 frame-boundary shift is gone. `recal` to the end except one
`0xD040` read at 7414 ms (`0x1c3` vendor, `0x1c2` ours) and one swap of event order, both a read on the other side of
a counter step. `standard`: the window ends at 4300 ms, where after `D105`/`D106` the vendor enters deep sleep and
ours does not (step 6); before that a `0xD040` read at 1606 ms (`0x70`/`0x71`) and report read 124 at about 3059 ms
(byte 11 = 49 vendor, 0 ours: the next report is built during that read on both images, byte 11 written 1.23 ms
vendor and 1.33 ms ours after the read starts; the report-read race class). Mean frame period within -0.07 % to
+0.42 %, except `standard`, which reaches -4 % only after the deep-sleep divergence at 4300 ms. `kept` equals `zero`; `random` differs only in the documented start-up report and random-only bytes. The S
image against the vendor image with the S configuration (image "F"): RAM identical every frame in `palm`,
`targeted`, `mid63`, `multi6` and `recal`; in `standard` a `0xD040` read at 2008 ms differs (timing) and the
deep-sleep divergence comes at 4300 ms (step 6); F1 below shows on this pair too (`palm` 795.7 µs, `targeted` up to
4.8 ms, `multi6` up to 12.1 ms). Answers: the no-acknowledge wait reads 37500 times on both, 15506.42-15506.59
µs vendor and 15506.18-15506.26 µs ours, 14 waits each, publish by publish; the palm report is `AB 00 00 00 00 00 AB`
written in order 0-6 on both, INT high before and after, INT falls 3.555 µs (vendor) and 4.837 µs (ours) after
the publish entry, pulse 1009.3/1016.4 µs vendor and 1006.3/1008.5 µs ours;
`D101`: 54 publishes, 50 reports built, 49 waits timed out and no INT edge on both; first report INT 725.42-725.51 /
730.37-730.43 ms vendor, 725.21-725.31 / 730.18-730.24 ms ours, release 48.9-64.7 ms after the lift vendor, 48.2-64.0
ms ours, identical release reports; `targeted`: releases at the same publish on both, `quiet_frames` and
`touch_count` equal at every publish, our releases 2.3-2.9 ms later in absolute time (F1). The reviewer did not
measure the stack high-water. Open finding F1 (not fixed in step 5, decision pending): the 0.77 ms per-event
bound is exceeded in `standard` (773.9 µs at 1296 ms), `palm`, `targeted` (up to 3.2 ms), the multi-finger probes (up
to 8.1 ms), `D108` (2.4 ms), `recal` (1.5 ms), edge 123, the 3.6 s palm run (773 µs at 3393 ms) and the no-acknowledge run;
within it: the corners, edges 03,
60 and 67, `mid63`, the latency run, `D10B` and `D101`. The drift accumulates from the per-call compute times of the
flash functions of steps 1-4, not step 5 (`publish` 13.8 µs vendor against 14.2 µs ours, `report_build` equal): at 4
fingers ours is longer in `trk_cost` (77.5 → 95.9 µs), `smooth` (19.2 → 32.9), `trk_update` (9.7 → 11.4), `detect`
(551 → 576), `ref_minus_raw` (395 → 418) and the row callback (43 → 61 µs per row), and shorter in `noise_stat_cm`
(327 → 272), `raised_map_counter` (115 → 58) and `row_spread_stat` (109 → 92); start-up frames 2-5 are 67-83 µs
shorter; timer-paced frames 1.1 µs shorter (timer restarted 3.51 µs after the tick acknowledge, vendor 4.59 µs).
Finding F2 (release byte order, step-1 code): fixed in round 1 above. Re-check on `8a229a58...d171` (behaviour
reviewer, 2026-12-07): every release writes byte 0, 6, 5 on both images (start-up release, every lift in `standard`
before 4300 ms, `mid63`, edge 123 and corner 00 to the end, every publish matching); the aligned lockstep of
`standard`, `targeted`, `mid63`, `multi6` and the no-acknowledge run is identical field by field to the first
review; `check-docs` rc 0, `check-symbols` 0 problems, `check_i2c.py` 0/1000 in both modes; `verify-all` not re-run,
because nothing it hashes changed. The open nit, a failing unit test for the 4-fetch-word rule of the loop check, is
closed in step 6 (`test_fetch_word_count_fails`).

**F1 timing parity (#67, PR #275).** Per-function single-call timing on synthetic RAM states, ours against the
vendor. Only a separate reviewer subagent runs the vendor image, and it reports cycle counts only; the thread that
writes the code never runs or reads it. `raised_map_counter`: exact on all 385 inputs. `noise_stat_cm`: both node
loops are naked asm (`diff_sums`, `common_mode_rows`) whose per-node and per-row costs follow the vendor model by
construction, relative to a node with average <= 0 at or below the average: a node < -40 in the sum pass -1; a strict
running-maximum update from 0 and a strict running-minimum update from the row's first node -1 each; average > 0 rows
cost +8 for a node at or above the average and < 60, +1 for one >= 60, +2 for a positive node below the average, -2
for a node <= 0 below it; average <= 0 rows cost +2 for a negative node above the average; a row whose maximum is
> 60 costs +3; a strict update of the running minimum of the row minima -1; an average > 0 row whose maximum
exceeds that of the earlier average > 0 rows +1. The branches of the negative-image, peak and palm checks carry
their own pads (`PAD_*` in `stats.c`), fitted so that each path constant is within 0.5 cycles of the vendor. Output
RAM is identical to the C reference (kept for the host tests) on all 675 inputs. Residual against the vendor: on 480
random maps 268 exact, the rest within ±3 cycles (86 at +1, 86 at -1, 20 at -2, 14 at +2, 4 at -3, 2 at +3; mean
-0.04, rms 0.75); on the 195 targeted probes 174 exact, the rest +1 or -2. The residual depends on the map content in
ways the model does not capture (a few row-maximum and single-large-node cases); the bound is ±3 cycles per call, and the
mean is -0.04 cycles, so it does not build up over a run.
`trk_smooth_post` is naked asm (the C version stays for the host tests) with its own pad on each leaf path: free slot, matched, the three miss kinds (extrapolated, single, multi) with the dead-band restore or keep, young or old, count-down live, zero or dead, and in the report pass each slot, valid id, valid age, and each axis in range, above the maximum or negative (`PAD_SP_*` in `track.c`). The extrapolation is inlined; as a C call it alone was 15 cycles slower than the vendor. The pads were fitted on single-call timings of 438 RAM states (151 snapshots from simulator runs with one to six fingers, taps and lifts, quiet and noisy, plus synthetic slot states), with the image's own pointer words (cfg, tables, callbacks) written into each state for each image. Output RAM is identical to the C reference on all 438. Residual against the vendor: snapshots 145 of 151 exact, the rest ±1; realistic synthetic states 242 of 265 exact, the rest within ±3 (mean -0.004); states with an id at or above the slot count or an age with bit 7 set, which the tracker does not produce, within ±4. Bound: ±1 cycle per call on states seen in runs, ±4 on any state.
`tracker` stays C with pads (`PAD_TRK_*` in `track.c`) on the mode-off return, each slot of the head loop and its freed or held branch, the no-candidate, unmatched-birth, single and multi-match paths, each assigned or unassigned candidate, the no-candidate counter (counted or capped), and the live-report search (per slot, found, or reset). Before, it was 12 cycles fast on the mode-off return, 33 when idle and about 60 to 120 with one to six candidates. Fitted the same way on 249 RAM states (209 snapshots, 40 variants of mode, counter and holds); output RAM identical to the C reference on all. Residual, inclusive of `trk_smooth_post` and `trk_rule` called inside: 149 of 249 exact, all within ±3; snapshots mean -0.23 cycles (116 of 209 exact, 50 at -1). Where the ±1 at one finger comes from is not isolated; `trk_rule` and `trk_smooth_post` run inside and have residuals of ±1 to 2 cycles of their own. Bound: ±3 cycles per call on these states; in the whole runs below the mean is -1 at one touch and +3.9 at three, almost all of it from the three `trk_rule` calls inside (+1.9 each).
`publish` is naked asm (the C version and its helpers stay for the host tests; `ack_wait` stays C) with a pad on each leaf path: mode hook return or continue, touch count, key event (pressed, released, count below `cfg[0x28]`), gesture, report wanted, palm hold or palm in a hook mode, report, palm report, recalibration, release quiet or not, not sent, and INT high or low (`PAD_PUB_*` in `report.c`). The release stores sit twice, once after the quiet check and once after the recalibration check, so neither path takes an extra branch. Fitted on 228 RAM states (68 snapshots, 160 synthetic states over mode, key, gesture, palm, recalibration and release bytes); output RAM identical to the C reference on all. Residual against the vendor: snapshots 64 of 68 exact, the rest +1 (release after a key count below the threshold); synthetic states 152 of 228 exact overall, 9 at -2, 10 at -1, 26 at +1 or +2 (a palm report differs by -2 to +1 depending on the palm byte), and 31 at +3 to +8, the paths of a mode other than 0 whose hook continues, or a pressed key event: our branch layout makes them slower than the vendor and pads cannot take cycles off. None of the snapshots has a mode other than 0 or a pressed key event, but the `D108` (mode 2) and `D101` (mode 7) runs do reach the mode paths, once per frame. Bound: +1 cycle per call in mode 0 without key events; -2 to +8 on any state, so at most 8 cycles (0.33 µs) per frame in the mode runs.
Timer restart: `irq1_tick` waits 4 cycles before the watchdog feed and `frame_wait` 11 cycles after its halt check, so
on timer-paced frames the acknowledge, the `0x40000204` write, the handler return and the ROM `frame_start` entry
come 7, 22, 27 and 109 cycles after the handler entry (vendor: 4, 22, 27 and 109; before: 4, 18, 23 and 94; the
acknowledge moved from 4 to 7 with the exposure change below). The pad is a
straight run of nine nops (`PAD_NOPS(9)`, 11 cycles with the layout around it in mode 0; the mode 6 path reaches its dispatch one cycle earlier than with the loop), not a count-down loop, so that the
`D105` sweep finds one instruction per PC. The 11 cycles first sat right after the wait loop, which moved the flag-bit-3 load 11 cycles later and failed the step-6 `D105`
sweep (the probe takes the first instruction after the wait loop as the flag test). Measured after the handler
return (reviewer on the vendor image, counts only): the vendor reads the tick at 16, flag byte 23, second counter 31
(store 34), halt flag 49, `frame_start` 82; ours with the pad after the halt check 19, 25, 31 (34), 49, 82.
IRQ4: `irq4_i2c` is one naked asm handler (the C model in `i2c.c` stays for the host tests) laid out on the vendor's cycles: on every path the RAM and I/O reads and writes, the `rom_d1xx_dispatch` and `rom_timer_load` calls with their argument, and the return come at the vendor's cycle. Cycles from entry to return with the ROM calls stubbed, equal on both: polled 29, other event 76, write 78, send byte 86 (filler 79), address-match read 95 (filler 88), first byte 91, data byte 95 (filler 84), command 106, `D10E` 125, `D040` 140, `D1F0` 115, `D220` 123, `D000` 126, unknown register 128. `accept.py` checks this (`STEP1_I2C_PATHS_CHECK`, 4264 runs over each event, status bit, index, count, window and register, every access compared against the vendor image) and `tests/test_asm.py` (`test_irq4_i2c`) checks the result against the host model and the cycle table. Before, the C handler with pads was 1-2 cycles slower on the first byte, `D1F0` and the commands.
`proximity`: once the host has written `D04B` (the lockstep scenarios do at 400 ms), the vendor's node loop costs the
same for every node and the whole call was 119 to 163 cycles longer than ours, the 4.5 µs per frame that the lockstep
runs lost between `ref_minus_raw` and `baseline_drift` (paired calls in aligned `standard` and `targeted`: every other
call in that segment within a few cycles). Ours now costs the same for a near node (`PAD_NOPS(1)`), tests the node
count before the keep bits as the vendor does, and pads each path (`PAD_PROX_*` in `post.c`: entry, near by count,
keep, six to nine nodes without keep bits, near by candidates, hold count-down, far, and the INT pulse). On 91
single-call states (proximity byte, near-node count and position, hold, candidate count, random maps) 90 are exact and
the output RAM is identical; a far transition with an INT pulse is +1, and the first INT write of a near pulse +1.
Divide and row callback. `__aeabi_idivmod`, `cb_div` and `cb_mod` (`div.c`) and `cb_row` (`row.c`) are naked
Thumb-1 asm timed to the vendor's cycle model, measured by the reviewer on single calls. Divide: by the bit length of
the quotient, (≤ 1, 17), (≤ 4, 38), (≤ 8, 65), (≤ 14, 124), (≤ 20, 168), (≤ 26, 212), (≤ 32, 256) cycles for two
non-negative operands and (≤ 4, 54), (≤ 8, 81), (≤ 14, 127), (≤ 20, 171), (≤ 26, 215), (≤ 32, 259) when a sign is
negative; +1 for a ≥ 0 > b, -1 for both negative, +1 for an odd quotient; `cb_div` and `cb_mod` cost the divide plus
13 and 14. A quotient of 0 or 1 with a ≥ 0 takes its own short path, 10 and 11 cycles. Division by 0 and `INT_MIN`
operands are not modelled (the results are tested, not the cycles). In this round the reviewer's per-call timing found
the a ≥ 0 > b path 2 cycles slower than the model; it is fixed. `cb_row`: the keep path 492 cycles + 1 when the pass
marker equals the row; the first frame after a reset (copy) +243; each hit 51, 12 less in the first and in the last
row; a rescan 920 + the divide of each three-sample sum by 3; a rescan with a filter other than 1 or 2 costs 499. The
median filter (`cfg[0x98]` = 1) is not modelled; the vendor configurations select the average (2). On recorded vendor calls
on the keep path the vendor itself takes 491 to 493 cycles where the model gives 492 or 493. `row_spread_stat` and
`cb_edge` are C with one constant pad each (`PAD_CYCLES` in `stats.c` and `edge.c`): over the whole runs below
`row_spread_stat` is within 0.5 cycles per call of the vendor and `cb_edge` equal (it was +3 per call; its pad is now
10, was 13). `cb_row` writes only the low 32 bits of the 64-bit row marks, which is enough for up to 32 rows; the
build fails when the configured row count (`cfg[0x06]`) exceeds the 13 rows of the map (`cfg_problems` in
`build.py`).
Fetch cost of `cb_row`. Cycle parity at 0 wait states hides a difference in flash fetches. The last row of a pass is
processed before `main_scan` starts the next conversion, so any extra fetch there lengthens that conversion interval
at 1 and more wait states; in the other rows WFI absorbs it. The rescan path with the average filter divided each
three-sample sum with `cb_div`: at equal cycles it executed up to 28 instructions more per call than the vendor's (34
in row 0) and fetched 9 to 50 more words. It now multiplies sums of 48 to 767 by 683 / 2048 with shifts and adds
(exact for every sum up to 2047; no `muls`, whose cycle count on this chip is not documented) and spends the rest of
the divide's cycles in two-cycle load pads and `nop`s. Other sums still go through `__aeabi_idivmod` at the same
cycles. The column loop and the pad loops of the copy and the average path are now word-aligned: a loop that starts
on an odd halfword can cost one more fetch word per pass. `test_cb_row_instruction_and_fetch_counts` holds the most
instructions and fetch words of one call with eight equal samples (levels 16 to 255, three rows) at 953 and 481 on
the average path (before: 1059 and 581; the vendor's lowest instruction count there is 961), 321 and 165 on the keep
path (322 and 179), 469 and 246 on the copy path (470 and 260). Reviewer's count over all conversion intervals of the
idle, touch, driver, three and palm scenarios at 0 wait states (3746 intervals, image `6f941c5a`): none fetches more
words, executes more instructions or takes more cycles than the vendor's; before, 3025 fetched more words (up to
+50) and 457 executed more instructions (up to +34). Taken branches alone are still higher in some `cb_row` calls;
words, data beats and branches together never are.
`tests/test_asm.py` runs the nine asm functions above (`__aeabi_idivmod`, `cb_div`, `cb_mod`, `cb_row`,
`raised_map_counter`, `noise_stat_cm` with both asm loops, `trk_smooth_post`, `publish`) and `zero_ram` in Unicorn
without the ROM (the ROM calls they make return at once and are recorded): edge vectors, random vectors against the
C references of the host tests, every instruction of the ten functions executed, and the divide and `cb_row` cycle
models above. It runs in CI with the other app tests. The naked functions store registers below SP across a `bl` in
a few places without keeping SP 8-byte aligned; ARMv6-M does not need that alignment and no callee depends on it.
Start-up (G-BOOT-4, decided 2026-12-07 and 2026-12-08, `out/coord/decision-gboot4.md`): full zeroing of both
regions stays and start-up must be no later than the vendor's. `reset_handler` moves SP to the top of the ROM-shared
RAM and writes it from the top down with `push {r0-r7, lr}`, the non-zero words of the start-up image loaded into the
register that lands on them, and ends with SP at `STACK_TOP`; `zero_ram`, `rom_slots_init`, `rom_state_reset` and the
C init routines are gone from the start-up. `app_init` is naked asm: `rom_timer_load(60)`, `rom_i2c_init`,
`rom_clock_afe_init`, then the INT pin set-up (one read-modify-write per port register, the mask from `cfg[0x26]`) and
the app region `0x20000000-0x2000006f` as four `stmia` of seven registers, then `rom_nvic_init` and the vendor's
post-NVIC stores. Nothing runs before `rom_timer_load` that the vendor does not run there. `tests/test_asm.py` checks
the ROM call order and argument, the app region against the image modelled from touch-firmware.md 12.2 and the cfg,
nothing else written, the INT port writes and the 99 cycles from `rom_clock_afe_init` to `rom_nvic_init` (91 plus the
8-cycle constant load of V-t4).
`accept.py` (`STEP0_STARTUP_CHECK`) runs ours and the vendor from power-on and through a reset line, watchdog and
`SYSRESETREQ` reset under the RAM policies `zero`, `kept`, `random` 1 and 2 and requires every lead <= 0, one lead set
for all 16 start-ups, and no write to the I²C pins or pads before `rom_i2c_init`. The MMIO trace records a store's value
at its access width (a `strb` from a register that holds more than the byte records the byte only), so the order check
compares what reaches the register. Ours minus vendor, cycles:

| `flash_fetch_ws` | first `timer_load` | `i2c_init` | `clock_afe_init` | `nvic_init` | first `frame_start` |
|---|---|---|---|---|---|
| 0 (the check) | -25 | -25 | -25 | -17 | -39 |
| 0.25 | -12 | -12 | -12 | -5 | -28 |
| 0.5 | 0 | +1 | +1 | +7 | -18 |
| 1.0 | +27 | +27 | +27 | +31 | +4 |

Ours runs from flash where the vendor runs from ROM, so somewhere between 0.25 and 0.5 flash wait states per fetch `nvic_init`
starts to come later than the vendor's (MMIO lag at 0: -17 cycles over 55 accesses); this is the only start-up exception (Jakub, 2026-12-08) and G-TIME-3 stays open for
the step-7 measurement. Before the inlined `app_init` (int pin and app region as C calls, 53 cycles for the region)
`nvic_init` was -5 and `frame_start` -27 at 0 wait states, +22 and +4 at 0.5, +50 at 1.0.
Whole-run drift after these changes (quiet panel, frame starts 300-1500 ms, ours minus vendor, against the
reviewer's recorded vendor runs): the timer-paced period is equal (9093.5 µs on both); idle is +17.7 µs throughout
(start-up +24.6 µs, then frames 1-4 shorter); at 1500 ms one finger +13.0 µs, four +6.8 µs, six +1.6 µs; largest
|drift| 17.8 µs. Per call still differing (mean over the run, ours minus vendor): `tracker` -1.0 at one touch and +3.9
at three, which includes three `trk_rule` calls at +1.9 each (`trk_rule` is C with two pads, `PAD_CYCLES(3)` before
the near test and `PAD_CYCLES(19)` on the near return; +0.8 to +1.9 per call when touched); `irq3_afe` and
`gesture_post` -1; `publish`, `trk_smooth_post`, `cb_edge`, `detect`, `cb_row` and the divide equal; `noise_listen`
+8 (ROM code, not padded: its length follows the app code around it). `main_scan` takes 21 more cycles of main-line
time per touched scan. `cb_row` runs in the thread, called by `main_scan` after each conversion, and the exceptions inside one scan take
16 fewer cycles on ours (`irq3_afe` -1 per call), so the scan's wall time differs by -8 to +5 cycles: the AFE-paced
waits absorb the difference. With one more cycle in `irq3_afe` it is equal, `main_scan` stays +21 and the drift at
1500 ms grows to +51 µs, so `irq3_afe` stays as it is. The +260 to +326 cycles per touched scan before this round
were the divide: on the image before the fix the same run gives +269.7, after it +21.
Lockstep after the IRQ4 and `proximity` pads (behaviour reviewer, aligned input, the 10 scenarios, image of
9af9a4f1 with the `frame_wait` nops): every host event within the 0.77 ms bound, largest shift per scenario
`standard` 139.2 µs, `multi6` 159.4, `targeted` 139.2, `recal` 148.5, `multi4` 166.5, `idle` 139.2, `palm` 139.2,
`mid63` 139.2, `noack` 135.8, `palmrun` 148.6 (most of it the start-up +150 µs tolerance above; the image of
79676ad2, with the count-down loop, gave the same within 0.1 µs); in no scenario except `idle` is the last tenth of
the run above the largest shift before it, so nothing grows. `idle` has 8 host events and its last is the start-up
event at 285.5 ms, 0.6 µs above the ones before it. Content identical in all except `standard`, one `0xD040` read one count apart (the known F1 timing read, at
601.2 ms). Before these pads `standard` reached 931.8 µs (101 events over the bound) and `targeted` 598 µs, still
growing; after the IRQ4 pads alone 687.5 and 405.3 µs, the rest from `proximity`.

Flash fetch models (2026-12-10, simulator of #291). `accept.py` runs the five F1 scenarios in 16 corners (`CORNERS`):
`word` N = 0, N = 1 and 2 with all four refill combinations, `line` 8 and 16 at N = 1 and 2, `uniform` 0.25, 0.5 and
1.0. What it compares on top of the rules above:
- `wfi` marks pair by the interrupts of each number taken before them, the same source events, the same loop and the
  same frame and row (touch-firmware-sim.md, "Pairing `wfi` marks"); unpaired marks fail the check.
- Lost wake-ups: a `wfi` in the thread whose loop read a RAM value (within 32 bytes of the `wfi`) that an interrupt
  has changed since. None on a wait where the vendor has none.
- The four slopes (words + beats + vectors, with and without each branch class) at every mark, from reset and since the
  last sleep that both images have in common.
- Events due inside a flash fetch stall (`stall_hits`): a hit is open when the event belongs to the register block
  that the instruction accesses or can raise an interrupt there.
  Second proof: if either image has an open hit, both run again with every such event taken before its instruction
  (`take_events_in_stalls`: the fetch completes, then the event and its interrupt come, then the instruction). In that
  run no mark may be late, no IRQ4 entry over its cap, no `wfi` unpaired and no lost wake-up may be over the vendor's. The fetched word counts
  twice there, so the slopes are not judged on it.
- IRQ4 blocked time ends at the next instruction or at a sleep. Before, a `wfi` as the first instruction after a handler
  return was not seen and the whole sleep (up to 16366 cycles) counted as blocked. In `driver` at `word` N = 1 b0 p0 our
  tick handler blocks 52 to 54 cycles without that error. The failing "blocked time" rows there and in `touch` at
  `line` 16 N = 2 came from it: without it no frame of any corner is over the vendor (reviewer, 2026-12-10).
- Instruction waits use measured durations (`insn_t0` to the next boundary) instead of static cycles, also in the IRQ4
  caps. Flash handler instructions are compared up to every `frame_start`; the total at the end of the run counted one
  interrupt more for the image that is ahead.

Exposure of the handlers (2026-12-10, the cycles in which an interruption costs a word, E, at N = 0, 1 and 2):

| Exception | vendor | ours before | ours |
|---|---|---|---|
| 17 | 11 / 19 / 27 | 14 / 23 / 32 | 11 / 19 / 27 |
| 19 | 5 / 9 / 13 | 7 / 11 / 15 | 5 / 8 / 11 |
| 20, shortest path | 30 / 49 / 68 | 29 / 48 / 67 | unchanged |

- `irq3_afe` starts on the second halfword of a flash word, behind two bytes that are never executed, and loads the
  mask before the address. Its call of the ROM is one aligned word, which has no successor in its own word. The section
  is aligned to 8 bytes so that both handlers take as many lines as before in the `line` corners. It is written in asm outside a C
  function, because a C function cannot start on that halfword; `stack.py` takes its frame from `NAKED_FRAMES` and
  checks it against the code.
- `irq1_tick` has the same instruction lengths, only in another order: both literal loads stand in the second halfword
  of a flash word, because in the first one their flash read adds N to E, and five of the eight first halfwords take
  one-cycle instructions. The two stack loads that fill the four cycles moved from behind the acknowledge to both
  sides of the last branch, and the saturation is tested on the new tick value, so one compare with `0xff` follows the
  addition.
- Instructions, fetch words, flash reads, vectors, taken branches, duration and return span of both are as before in
  every flash model on the path that feeds the watchdog. With the watchdog stopped exception 17 is 1 cycle shorter, at
  a full tick counter 2 cycles; their words, flash reads and instructions are as before.
- The order, width and value of all RAM and I/O accesses are the same, apart from the two stack loads, whose value is
  not used: they come after the tick store, and the stopped path has one fewer, the full path two fewer. Moved inside
  their handler: the timer status is read N + 1 cycles later and acknowledged 3 + 2N cycles later, the tick is read
  and stored 3 + N cycles earlier, the watchdog is fed at the same cycle; the AFE status is read N + 1 cycles later
  and acknowledged N cycles later, before the call of the ROM that everything else follows. No order of these sixteen
  instructions reaches 11 / 19 / 27 with an earlier timer acknowledge.
- A single 4-cycle `mrs` instead of the two stack loads also reaches the limit, but fails the step-0 gate "interrupt
  wait in flash code" at N = 0: a longer instruction in the handler raises its mean wait and P(W>=2) over the vendor's.

Alignment: `diff_sums` loads its base from a literal so that its loop starts on a flash word, `raised_map_counter` and
two branch targets of `cb_row` have padding behind an unconditional jump or return (never executed, checked in
`tests/test_asm.py`), and `publish` starts on a 16-byte line so that the `ack_wait` loop stays inside one line
(`ack_loop` in `isa.py` fails the build otherwise). Every event time at N = 0 is unchanged in `idle`, `three` and
`palm`. Flash words + beats + vectors in our image fall from 370963 to 352331 (`idle`), 606525 to 592694 (`three`) and
1039921 to 996738 (`palm`).

Result for image `264cac22` (vendor side by a separate reviewer, numbers only; simulator e2e1c9c1, `wfi` pairs still
by the number of interrupts alone):
- `wfi` and `touch` are never late (before: `wfi` up to +1709 cycles at `word` N = 2, `touch` up to +2533640 at `line`
  16 N = 2).
- Exception 17 is later by one tick in four runs: `three` at `word` N = 1 b = 1 (p = 0 and 1) and at `line` 8 N = 2,
  `palm` at `line` 16 N = 2. In one frame of each the vendor runs past the second timer period and takes one tick
  more, while ours reloads 69 to 370 cycles before that. Paired by frame no tick is late (closest -99). The gate pairs
  by index and still fails there.
- The four slopes are at most -17/-25/-20/-28 in every `word` corner except the two `three` runs above, where the extra
  tick of the vendor shifts the pairs.
- Lost wake-ups remain, all in ROM `main_scan`. Ours: `word` N = 2 b0 p0 `three` 1; b0 p1 `three` 11, `palm` 13; b1 p0
  `three` 22, `palm` 26; b1 p1 `driver` 1, `three` 24, `palm` 27; `line` 16 N = 2 `driver` 1, `three` 25, `palm` 25.
  None in the other corners and none without host traffic. Each one is the same sequence: an I²C byte wakes the core
  about 205 cycles before the conversion ends, and the conversion interrupt falls between the check of the ROM loop and
  its `wfi`; the next byte wakes the core about 970 cycles later. The vendor has 1/24/28 at `line` 16 N = 2 and 0 at
  `word` N = 2 b1 p1 (reviewer of #291). The phase between host and conversion is fixed in the model, so one unlucky
  phase repeats in most frames. Proposed, not decided: judge them over a host phase sweep.
- Still over the vendor: the ROM thread sums of `main_scan` in `three` and `palm` (timer wake-ups, a rule is
  proposed) and the IRQ4 cap in ROM at `word` N = 2 b1 (next paragraph).

Second vendor run (2026-12-10, reviewer, numbers only): same image, 80 pairs on the simulator of 992a2b47 with the rules
above. Preliminary, because that simulator still misses a tail-chain for an interrupt due during `bx lr` or
`pop {..., pc}` (#290).
- No mark of ours is later than the vendor's in any corner when exception 17 is paired by frame, reload and tick after the
  reload. Four vendor ticks have no partner (`three` at `word` N = 1 b1 and `line` 8 N = 2, `palm` at `line` 16 N = 2):
  our reload comes 2999 to 22803 cycles before them. No tick of ours lacks a partner.
- The slopes since the last common sleep are over the vendor in 32 of 40 `word` pairs at N > 0, up to 142 transfers
  without the four shifted runs and `three` at N = 2 b0 (589). Analysed below. From reset they hold except in `three` at
  `word` N = 1 b1, where the extra tick shifted the pairs; with the correction below they hold there too.
- 36 pairs have `wfi` without a partner, all in the conversion wait of ROM `main_scan`.
- Lost wake-ups, ours against the vendor (`driver`/`three`/`palm`): `word` N = 2 b0 p0 0/1/0 against 0/2/0, b0 p1 0/11/13
  against 0/2/0, b1 p0 0/22/26 and b1 p1 1/24/27 against none, `line` 16 N = 2 1/25/25 against 1/24/28.
- Stall hits: 39 pairs have an open hit in one of the images. The second run with the events taken first adds no failure
  that the first run does not have.
- The IRQ4 waits over the ROM cap are 13 cycles at p = 0 and 19 at p = 1, all behind a return of IRQ3. At p = 1 the byte
  comes during the `pop` (3.2 cycles, then the 16 of the return), which is the simulator defect; at p = 0 it comes 2.8
  cycles into the return. The longest return span of each handler is not above the vendor's (IRQ1 19 against 21, IRQ3
  and IRQ4 24 against 24 at `word` N = 2 b1 p0).

Slopes since the last common sleep (2026-12-10, reviewer, numbers only; simulator before #296). 1640 marks are over
the vendor in 32 of the 40 `word` pairs at N > 0. All of them are asynchronous: exceptions 17, 19 and 20 and the
arrival of an I²C byte. No `wfi`, `frame_start`, `publish`, INT edge or `cb_row` return is over in any pair.
- Extra work of ours: none. Between two common sleeps no context of ours (`cb_row`, exceptions 17, 19 and 20, the rest
  of the thread) has more words or beats than the vendor's, for example `cb_row` 161 words against 168, exception 17 9
  against 10, exception 20 24 against 26. Single contexts have up to two branches or one vector more; the sum over all
  of them is below the vendor's at every mark.
- Finishing earlier: 1618 marks. Ours slept earlier, so it is awake longer when the tick, the conversion end or the
  byte comes, and the mark sees more of the same work. At the next common sleep every one is under the vendor, at
  worst -8/-15/-9/-15. Examples: `driver` N = 1 b1 p0 at 275.77 ms +122/138/123/139, ours 707 cycles into `cb_row` and
  the vendor 206, then -9/-18/-10/-19; `three` N = 2 b0 p0 at 407.08 ms +546/588/547/589, because the vendor lost a
  wake-up and ours has already done the row, then -142/-251/-158/-267. Without host traffic the exception 17 marks
  stay (`idle` N = 2 b1: three marks at each p, +2 to +9), so the host is not the cause.
- Measurement error: 22 marks, all exception 17 in `three` at `word` N = 1 b1 (up to +15410), paired by index after
  the vendor's extra tick. Fixed: the slopes are judged against the vendor run without the extra tick
  (`without_ticks`: its marks, counts, handler and return). With an extra tick the slope items also fail when any
  condition of the tick report below fails. The removed cost is the recorded cost of that handler plus one word that
  the interrupted code may fetch again. Against vendor runs with the tick suppressed this is exact or one word too
  strict. The vendor's times are not corrected: its marks after the tick stay 71 to 73 cycles later, less than our
  smallest lead (89 to 106 cycles at ticks, reloads and conversion starts). The two `three` runs had no common sleep
  after 388 ms before; now they are judged to the end: no slope from reset is over (at worst -17/-25/-20/-28), 166 marks in
  each are over since the last common sleep (up to +124/142/124/142), and all of them are gone at the next one (at worst
  -8/-16/-9/-17).

Rules in force since 2026-12-10 (Fable's ruling; Jakub decided the tick pairing and the return class). They are items
of the frames check, one switch each at the top of `accept.py`:
- `GATE_ASYNC_SLOPES`, in the `word` corners. The slopes since the last common sleep are not judged at exceptions 17,
  19 and 20 and at a byte arrival: their time comes from the timer, the ADC or the host, so a mark there says how long
  an image has been awake. Instead all four slopes must hold
  - at every mark of the thread, timer reload and sleep since the last common sleep;
  - from reset at every mark, the asynchronous ones and the timer reload included;
  - inside every handler, from its entry to every conversion start, reload write, INT edge, I²C data write and its
    return, against the vendor's handler of the same source event (`handler_slope_rows`). The cost of a handler leaves
    out the handlers nested in it. Without this rule a handler with one fetch word more and two cycles fewer would pass
    everything else up to N = 2 and start every conversion a cycle later at N = 3.

  No asynchronous mark may be over after the last common sleep. It is only counted if that sleep and the mark are both
  behind the end of the run, because our run can go on longer than the vendor's recording; what was over before the end
  shows at that sleep. Every handler needs one partner with the same marks, and a vendor sleep without a partner inside
  a segment fails.
- `CREDIT_WORDS_FETCHED_AGAIN`: a handler that an interrupt enters between two instructions of one flash word fetches
  that word again. The word leaves our count in the handler-local slopes only, one per entry (a tail-chained group is
  one entry), never a data beat, vector or branch, and only where the exposure E of our handler is known and not above
  E of its partner in the vendor's run. E is the cycles of those own instructions of the handler whose successor
  follows without a taken branch and starts in the word just fetched, as if nothing interrupted them: an arrival in
  them costs the word, at every phase and from every source. `test_accept.Exposure` pins E of exceptions 17, 19 and 20
  against the vendor's (table in "Exposure of the handlers" above), a nested entry does not change it. The word of a returning instruction that an arrival preempts (#296) counts as
  fetched again too. E is defined for the `word` model only: in the `line` models a held line survives the ROM code, so
  the whole time in ROM is exposed as well; there E is unknown and nothing is credited.
- `GATE_TICK_PAIRING`: exception 17 is paired by frame, reload in the frame and tick after the reload. No tick of ours
  may lack a partner, and reloads and conversion starts are the same and none later. A vendor tick without a partner is
  proven by: our next reload before its expiry and the vendor's after it, our two reload writes not later, the same
  period, no open stall hit on our reload write, the tick did not end a sleep, no polling pass of the vendor left out
  of the fetch counts since its reload, the same watchdog count and period at the last `frame_start` before the next
  reload, and for `TICK` between the tick and that reload (`tick_window`):
  - ROM code clears it exactly once in both images and never reads it. A tick between the entry of `frame_start` and
    the clear is covered too;
  - until the clear the results of `== 0`, `< 24` and `!= 0xff` are the same in both images at every read. The check
    is stricter than that: it takes every value read, written or held there;
  - ours is not above the vendor's just before the clear, and both stay 0 after it;
  - the longest interval between watchdog feeds is not above the vendor's, and we have fewer feeds by exactly the
    unpaired ticks. Feeds of the ROM outside the tick handler and `frame_start` count too.

  With the proof the vendor run is compared without the tick: its fetch words, executed instructions and blocked
  cycles go from every later count, and a word the tick made the interrupted handler fetch again goes from the marks of
  that handler. The handler around it does not get longer: its nested time still leaves the tick out. The longest
  blocked stretch cannot be taken back and keeps the tick. The conditions on ticks gate in the second run with early
  events and in the runs without a host as well.

  `test_accept.TickReaders` pins the instructions of our image that load `0x20000aa0`: one in `irq1_tick` and the two
  of `tick_wait`, which the compiler puts into `mode_loop`. The static scan cannot resolve loads with an index, so a
  simulator test also compares it with the instructions that really read the byte, and the frames check fails when
  any other instruction of ours reads it in a run. The factory ROM has no instruction
  that reads `TICK` and six that write it (`frame_start`, `state_reset`, `frame_period`, `sec_helper_a`,
  `mode6_stream`, `m6_transmit`), from a static scan by the reviewer; in 68 runs none of 21444 reads came from the ROM.
  A vendor tick after the end of the run whose next reload our run does not have is listed as undecided and left out
  of the vendor run like a proven one, which only lowers its counts.
- `GATE_RETURN_CLASS`: an IRQ4 byte that arrives in the 16 cycles after the returning instruction of another handler,
  with no instruction in between, is a class of its own: its wait is below the unstacking and the vendor's longest
  return of that handler, and it is not later than the vendor's. The longest return and the blocked cycles with the
  returns are not above the vendor's. The total of the return cycles is not judged but split exactly (`return_split`):
  - a pair of returns of the same event is compared instruction by instruction: the returning instruction of ours is no
    longer than the vendor's, and the unstacking is that of our kind (16 cycles, none before a tail-chain). Kinds are
    to ROM, to flash, into a handler and tail-chained;
  - the one exception is the stall of a returning instruction whose word a nested entry threw away. If only ours had to
    fetch it again, that stall is allowed to its length; if only the vendor's, its stall is no margin for ours. It is
    subtracted only as far as the vendor's return is longer than its shortest one of that exception without such a
    stall: a word the returning instruction fetches in every run is not a repeated one. The log has no address of the
    returning instruction, so this holds for an exception with one of them, or with each of them seen undisturbed;
  - the totals differ by exactly these changes of kind and our shorter returns;
  - every return of another kind belongs to one class below, else it fails. Times are taken inside the handler of one
    run, never between the runs: `body` is the time from the first instruction to the end of the returning one, the
    offset of an arrival is its distance from the first instruction, both without the handlers nested before:
    - nested only in ours, also behind a word fetched again: the offset in our handler is below the vendor's body;
    - flash against ROM: one kind, "thread", allowed when ours is not longer (coordinator, 2026-12-10). A shorter return
    of ours is booked as `shorter` and never enters the expected difference, so it pays for no longer one;
    - a chain X to Y only in ours: the offset of Y in our X is below the vendor's body of X, and our Y enters no later;
    - X nested in Y only in the vendor's: our Y has returned before our X enters and entered no later, ours not longer;
    - a chain X to Y only of the vendor, shorter handler: the offset of Y in our X is between our body and the vendor's;
    - the same with our Y arriving before our X ("other order"): a new relaxation, off (`ALLOW_OTHER_ORDER`), fails
      until Jakub decides. Its conditions are built: the vendor's offset is below our body, a nested X meets the nested
      rule, no body of ours is longer than its partner's except by credited words, and the exception cycles of the paired
      handlers (entry, body, return) are not above the vendor's in the run. The sum over the host phase sweep is open;
  - the report has the count, return cycles and entry cycles of every class, and the return cycles add up to the
    expected difference. The stall of a returning instruction fetched again is allowed only with the exposure proof.

  The residual of the split is 0 whenever no return is longer than allowed. It is bookkeeping and proves nothing about
  the matching; only the conditions of the classes do.

  The class holds in the second run with every event taken before the stalled instruction as well.
- `GATE_CHAIN_BOUND`, off: tail-chained IRQ4 entries. Proposed bound: behind a handler that blocks IRQ4 (exceptions 17
  and 20) the length of the vendor's handler of the same index plus the chain, behind exception 19 the vendor's longest
  returning instruction plus the chain, and none later than the vendor's.
- `RETURN_VARIANTS`: the simulator option `return_arrival` of #296 (`preempt` by default, `tail_chain`) as one more
  corner dimension. The variant runs where either image, in either run, has a higher-priority arrival in a returning
  instruction (`stall`, `pop`, `branch` and `end` of `chip.return_counts`), and both variants gate. The counts of both
  images are in the report. For `branch` and `end` the model does the same in both variants, so the second run adds no
  proof there: the margin of ours has to cover the error of the model (touch-firmware-sim.md 2) or the arrival is judged
  by hand. That rule is not built, so a run where ours has one of them needs a look at the report.

- `GATE_MAIN_SCAN` (`mainscan.py`): the `wfi` wait loop of ROM `main_scan`, pinned from runs of our own image to
  `0xc24e-0xc272`, 18 instructions and 31 cycles per pass. Every sleep there gets one verdict:
  - `same`: a sleep of the other image ended by the same interrupt, in the same call after the same number of
    conversions;
  - `paired`: a sleep after the same interrupts in the same frame and row (the approved key), when another one ended it;
  - `extra` of ours: the tick or the byte that ended it finds the vendor awake in the same call and conversion, and the
    vendor did not enter the wait before us. `extra` of the vendor: ours is ahead, or entered that wait no later;
  - `moved`: ended by the same interrupt in both, ours being ahead. No real run has one;
  - `lost`: the exit condition was already true. Ours is not settled and stays in the ROM sums until the host phase
    sweep exists and passes (`LOST_JUDGED_BY_SWEEP`, off);
  - `unproven`: anything else, also every sleep only a conversion ended. It fails.

  Settled sleeps are no longer unpaired `wfi` marks or vendor sleeps alone. Extra passes of both images, and lost ones of
  the vendor, leave the ROM thread sums, so the vendor's extra passes are no margin for ours. Per call: the cycles add up
  to 0, the loop differs by whole passes, conversions and callbacks are as many and none later, no more ROM instructions
  outside the loop, no more flash and handler cycles where the byte count is equal; duration and active cycles not above
  the vendor's without host traffic and in every call with an extra pass of ours. Without host traffic also every
  conversion interval, equal interrupt counts and no lost wake-up. A tick more of the vendor in a call is no margin: its
  longest tick handler and one fetch leave the vendor's cycles for each. Once the sweep judges the lost wake-ups
  (`LOST_JUDGED_BY_SWEEP`), a callback behind one of ours may be later by the length of that sleep and its handler, less
  the vendor's own lost sleep there; until then it may not. `three` and `palm` run without a host in every corner as
  well.

  A call the end of the run cuts off is judged whole: both runs go on until it has returned, ours also until the
  vendor's partner of that call has (`finish_scan`, 100 ms at most). So every call of ours that began before the end
  is compared, and every sleep in it, also after the end. We have begun as many calls by the end as the vendor. A call
  that does not return fails, there is no proof that replaces the return. What the vendor does after its old limit, 8
  ms behind the end, is no permission: it raises neither the number of events allowed nor the lost wake-ups nor the
  longest latency from `wfi`. A lost wake-up after the end counts when its call began before the end, in both images.

Not on this branch yet: the host phase sweep for the lost wake-ups of `main_scan` (`tools/touchfw/app/hostsweep.py`
`gate` and `attribute`, PR #298 commit 9ab91ec9, `docs/touch-firmware-sweep.md`), and the tick sweep in steps of one
cycle around the end of the row work. Until then every lost wake-up fails as before.

Two corrections of the method, not relaxations, applied to both images alike (Opus expert, 2026-12-11,
`opus/touchfw-q2-decision.md` section 1):
- **Exception 20 from `wfi`.** An entry is in the class `wfi` only if the core was asleep when IRQ4 arrived: the sleep
  began (end of the `wfi` instruction, the simulator's `sleep` event) at or before the first IRQ4 arrival that is still
  pending, and no exception entry came between. An entry whose stacked PC follows a `wfi` that was still executing (or
  had not begun) is an awake entry: it goes to the class of the region of that `wfi`, `rom` (per-event cap: wait at most
  the vendor's longest ROM instruction - 1) or `flash thread` / `flash handler` (flash rules), and must pass there. The
  rule "latency no longer than the vendor's latency from `wfi`" is for wake-ups from sleep only. Other exceptions keep
  the class by stacked PC (`irq4_entry_class`, `asleep_at`).
- **Longest stretch in which exception 20 cannot be taken.** A stretch ends when the architectural execution priority
  drops, not at the next executed instruction: at the end of the unstacking on a return, at the vector choice of a tail
  chain (the end of the returning instruction), and so at the start of a lower-priority entry. Before, priority was
  sampled only at instructions, so a return of exception 20 followed by the entry of exception 19 counted about 20
  cycles in which no instruction runs and an IRQ4 is taken as a late arrival (`driver` N = 2 b1 p1, host offset 680:
  268 against 248). A tail chain into a handler that blocks IRQ4 continues the stretch. The start of a stretch is
  unchanged (first instruction of the blocking handler). Blocked time is still judged in every point; whether it may be
  judged over the host phase sweep is Jakub's question.

`irq3_afe` rewinds the stacked PC to 0xC250 only where a wake-up would be lost: 0xC24E (the `wfi` not yet executed) and
0xC25C to 0xC272 (the mask was read at 0xC25A). Asleep (0xC250) and 0xC252 to 0xC25A, where the pass still reads the
mask, keep their PC, so no partial pass is repeated there. Bit 7 of 0x40001084 is the AFE interrupt acknowledge (write 1
to clear), not the conversion start: the ROM's `irq3_line_done` starts the next conversion, so everything before the
tail jump delays the start. The handler therefore keeps its three constants in r8-r10 (V-t2 and V-t3, #275, decisions
of 2026-12-12): r8 = 0x40001050, r9 = `rom_irq3_line_done` + 1, r10 = -0xC250. r8 is the AFE block base 0x34 below the
status register, so the acknowledge is `ldrh r1, [r0, #0x34]` / `strh r1, [r0, #0x34]`, the same bus access with the
same encoding size and cycles as at offset 0, and the low byte of r0 is already the 0x50 the rewind stores. The handler
is `mov r0, r8`, the acknowledge (`ldrh`, `movs #0x80`, `orrs`, `strh`), `ldr r3, [sp, #24]; add r3, r10`, the two
tests, the rewind store and `bx r9`: 30 bytes (V-s 44), no literal, no data read from flash. The first test (PC - 0xC250
at most 10) branches past the store for asleep and the unread mask, the second (PC - 0xC24E at most 0x24) branches past
it for every PC outside the loop; the rewind falls through to the store. The store writes only the low byte, because
the high bytes are 0x0000C2 on every rewound PC; Thumb-1 has no SP-relative `strb`, so it is `add r1, sp, #24; strb r0,
[r1]` (r1 is dead after the acknowledge). V-t2 had r8 = 0x40001084 and needed a third instruction, `movs r2, #0x50`,
which cost 1 + ws cycles of start on the rewind path. `reset_handler` loads the constants after the fourth `stmia` of
the app region, immediately before `bl rom_nvic_init` (`adr r0`, `ldm r0, {r0-r2}`, three `mov`, from a 3-word table
after the start-up tables; r0-r2 are dead there and `rom_nvic_init` takes no arguments), so r8-r10 are valid before
`rom_nvic_init` enables IRQ 3 (V-t4). Everything up to `rom_clock_afe_init` is still the start-up of V-s instruction for
instruction: the reset takes 30 cycles to `rom_timer_load` (V-t2 loaded them right after the first MMIO write, +7
cycles there, which broke G-BOOT-4's "nothing runs before `rom_timer_load` that the vendor does not run there"). The load
costs 8 cycles at N = 0 (8 / 10 / 12 / 16 at ws 0 / 0.25 / 0.5 / 1.0): `rom_nvic_init` and `frame_start` 1 come that much
later than A, every other start-up event is equal, and against the vendor `rom_nvic_init` stays earlier at every ws
(-40 before the load, so -32 / -30 / -28 / -24). `test_asm` pins 99 cycles from `rom_clock_afe_init` to `rom_nvic_init`
(91 before the load). V-t3 loaded the constants after the post-NVIC stores, immediately before `bl mode_loop`, which
left about 15 cycles at N = 0 with IRQ 3 enabled and r8-r10 not yet set (Cortex-M0 high registers are UNKNOWN after
reset); a line-done left pending by a warm or watchdog reset would then have run the handler on garbage constants.
With the V-t4 order such an interrupt takes the vendor's path: the handler acknowledges, the stacked PC is outside
0xC24E-0xC272, so there is no rewind, and it enters `irq3_line_done`. No ROM function writes r8-r10, so the values
survive `rom_nvic_init` and everything after it. `test_accept.StaleIrq3` sets the AFE line-done flag and IRQ 3 pending
at the `rom_nvic_init` entry of a boot (`idle`, at `word` N = 0, N = 2 b1 p1 and `uniform` ws 1.0, 150 ms): no finding,
exactly one exception 19 entry before `frame_start` 1, with the stacked PC outside the rewind window and the constants
in r8-r10, one `irq3_line_done` entry, then as many frames and one more exception 19 entry than the same boot without
the injection. On V-t3's order the same test fails with a code write through the unset r8. `test_accept.BootOrder`
checks in every scenario of `wait_scenarios` and `quiet_scenarios` at the same corners over 150 ms that r8-r10 hold
the constants at the `rom_nvic_init` entry and at every exception 19 entry, and that `mode_loop` is entered before the
first exception 19 entry.
N = 0: asleep 20, rewind 24, elsewhere 23 cycles in `test_irq3_afe` (V-s 24, 27, 27; V-t2 rewind 25). The exposure
of exception 19 has two values, one per path (`driver`, 500 ms): 5/7 at N = 0, 9/13 at `word` N = 1 b1 p1 and 13/19 at
N = 2 (V-s 8/9, 13/15, 18/21); the lower value equals the vendor's 5/9/13, the higher one is above it. Jakub's grant
allows that only with no lost wake-up and no corner in which the handler is longer than the vendor's, so `Exposure` pins
the values and checks the limit for exceptions 17 and 20 only. No handler of ours returns through a `pop` in flash any
more, so no returning word is fetched again in a run of our image.

Reserved registers. Apple clang has no `-ffixed-r8`, so the build decodes every `.text` section and fails on any
instruction outside `.text.reset_handler` that writes r8, r9 or r10 (`isa.py` `writes_reserved`; `mov r8, r8`, the
Thumb nop, is allowed; unit test `ReservedRegisters`). The compiled C writes no high register but r12. Before V-t2,
`common_mode_rows` (frame step 14, called from `noise_stat_cm`) used r8-r10 as scratch with save and restore; an IRQ3
entry in that window would have acknowledged a wrong address and jumped to a wrong place. It now uses r11 (the mask),
r12 (the minimum) and lr (the maximum), with the timing of V-s bit for bit: the prologue saves r11 three times (`mov r4,
r11; mov r5, r11; mov r6, r11; push {r4, r5, r6}`) and the epilogue restores into r11, r12 and lr (`pop {r4, r5, r6}`,
three `mov`; r12 and lr are scratch for the caller, which does not keep a value in them across the call), so the instruction sizes, cycles, data
beats and the 32-byte frame stay as they were. A shorter save of r11 alone would take 8 cycles and 4 data beats off
each call and move the fitted F1 residual. Checked on the 480 random and 195 targeted F1 inputs and 1500 more random
maps: the single-call cycles of `common_mode_rows` and `noise_stat_cm` are equal per input to V-s, the RAM is equal
except the stacked return address of the test call (with r8-r10 preset to 0; preset to the handler constants,
V-s saves those into its frame where ours saves r11, so the saved slots differ too), so the F1 residual against the
vendor is unchanged. Whether the
ROM writes r8-r10 anywhere IRQ3 can be taken is a reviewer item (the ROM is outside the clean room).

Layout against V-s (V-t3): `irq3_afe` shrank to 30 bytes and `reset_handler` grew to 424, so the size-ordered placement
moved `reset_handler` by -824 (before `tracker`), `tracker` and `irq4_i2c` by +424, `__aeabi_idiv` by -3660 (after
`irq4_i2c`), `irq_spin` to `raised_map_counter` by +32, `int_level` by +1552, `irq3_afe` by +112, `cb_div` and `cb_mod`
by +24, `hardfault_handler` by +24, `irq1_tick` by -44, `irq2_gpio` by -8 and `__aeabi_uidiv`, `__aeabi_uidivmod` by
+16. Each address mod 4 is kept, so the `word` timing is the same; the address mod 16 changed for `tracker`,
`irq4_i2c`, `reset_handler`, `__aeabi_idiv`, `cb_div`, `cb_mod`, `hardfault_handler`, `irq1_tick` and `irq2_gpio`, so
the `line` corners may differ there.

First vendor runs of `GATE_MAIN_SCAN` (2026-12-10, reviewer, numbers only; 38 pairs: every `word` corner at N > 0 in
`three`, `palm` and `driver`, `three` at N = 0 and `line` 8, `palm` at `line` 16, three of `touch` and `idle`, eight
without a host; image `264cac22...`; without the second run with early events and the `tail_chain` variant):
- 30 of 38 pass, all eight without a host. Nothing of ours is late in any pair, every call adds up, the sleeps differ by
  whole passes. Without a host no call, no active time and no interval is longer than the vendor's.
- Sleeps of ours: 41696 `same`, 126 `paired`, 203 `extra`, 101 `lost`, 4 `unproven`. Vendor sleeps alone: 3 left, all in
  `palm` at `line` 16, which does not gate.
- Six pairs fail on the duration of one call (`three`, `palm`, `driver` at `word` N = 1 b1, +147 and +148 cycles). The same
  byte is taken inside our conversion handler and before the conversion in the vendor's run. Ours has 251 and 277 active
  cycles less in that call (seen in `three`) and ends 1096 and 786 cycles earlier. Cause: the rule compares one host phase.
- `three` at `word` N = 2 b0 p1 has one `unproven` sleep in the call the end of the run cuts off, `palm` at `line` 16
  three: ours slept 18 to 62 cycles until the conversion, the vendor was awake in the loop.
- The sums of the ROM thread that are still over are not timer wake-ups. They are the passes after our lost wake-ups
  (18 instructions each) and `noise_listen`, whose polling loop runs 7 to 13 times more in frames with host bytes because
  our handlers are shorter. `noise_listen` outside of host traffic has no excess. Its phase rule is not in force.

Vendor rerun of 34 pairs on these rules (2026-12-10, reviewer, numbers only; every `word` corner in `driver`, `palm`
and `three`, eight in `touch` and `idle`, `three` at `line` 8 and `palm` at `line` 16 N = 2; 29 of them with the second
run with early events; simulator before #296, our image `264cac22...`, firmware unchanged):
- Ticks: 34 of 34 pass, 29 of 29 in the second run. Four vendor ticks have no partner (`three` at `word` N = 1 b1 p0
  and p1 and at `line` 8, `palm` at `line` 16), all proven. `TICK` holds 1 against 2, the longest interval between
  feeds is 219672/219818 cycles at most (ours/vendor), the feeds are 62/63 and 368/369, and our
  reload comes 69 to 370 cycles before our own timer would have expired. No unknown instruction of ours reads `TICK`.
- Asynchronous slopes: 15 of 34 pass. Thread marks at most 0, from reset at most -10, at the next common sleep at most
  -8, none over after the last one. Two rules fail:
  - handler slopes in 6 `word` pairs (58 marks; `driver` b0 p1, `palm` b0 p0 and p1, `three` b0 p0 and p1 and b1 p1,
    all N = 2): always exception 19 by exactly one fetch word, with a byte nested only in our handler. It is the word
    fetched again, so no work of the handler is over and the firmware was left alone: the only change would move the
    handler away from the byte, which is ruled out. With `CREDIT_WORDS_FETCHED_AGAIN` all `word` pairs pass.
    `palm` at `line` 16 has 3 more, which do not gate;
  - a vendor sleep without a partner in 16 pairs, 392 in all. They are waits of `main_scan`, settled by
    `GATE_MAIN_SCAN` above.
- Returns: 2 of 34 pass (`touch` at b0). No return is longer than the vendor's instruction allows, none is unpaired,
  the residual is 0 (which follows from the first and is no proof), and the waits, the longest return and the blocked
  cycles hold everywhere, in the second run too.
  The total of the return cycles differs by -2169 to +1108, all of it changes of kind. What fails is only the matching
  of changes the ruling does not name: back to flash against ROM code (530, no cost), a chain only in ours (266), a
  nested entry only of the vendor (148), and a chain only of the vendor (237), where the two events come in the other
  order: the vendor runs exception 20 first and chains into 19. In 212 cases the byte nests into our 19, in 25
  (`three` at `line` 8) our 19 has already finished. None comes from a shorter handler of ours. The classes above
  settle the first three on these recordings; the last one is the other order and fails.
- The sums of the ROM thread are over in 12 pairs, as before. The cause given here first, the timer wake-ups of
  `main_scan`, was wrong: see the first vendor runs of `GATE_MAIN_SCAN`.

Vendor run of the 43 priority pairs on head `48d3296e` (2026-12-10, reviewer, numbers only; the 34 pairs above and the
38 of `GATE_MAIN_SCAN`, with early events and the `tail_chain` variant, simulator with #296, image `264cac22...`):
- 13 of 43 pass every rule (4 of the 34, 9 of the 38); `GATE_MAIN_SCAN` alone passes in 30 of the 38, as before. No
  miss, no finding, every call returned and has its partner, all conditions on ticks hold.
- E of exceptions 17, 19 and 20, ours against the vendor's (20: the shortest path): 14/11, 7/5 and 29/30 cycles at
  N = 0, 23/19, 11/9 and 48/49 at N = 1, 32/27, 15/13 and 67/68 at N = 2. Exception 19 is 2 cycles above the vendor's
  in all 5202 pairs of `driver`, so no word is credited. Its flash cycles are equal (22, 31, 40).
- Handler slopes: 81 invocations over, all exception 19, each by one word fetched again. 53 come from a preempted
  returning instruction, which E leaves out and whose window is equal in both images; 28 from an ordinary nested byte,
  where the 2 cycles of E are a real difference of the firmware.
- Returns: 464 without a class. 237 are the other order; 132 of exception 17 to flash against ROM code and 39 nested
  only of the vendor are 1 or 2 cycles shorter in ours and fail only on the demand for equal cost; 56 are fetched
  again only in ours. The exception cycles of ours are above the vendor's in no run.
- Lost wake-ups at N = 2, ours against the vendor's (b0 p0, b0 p1, b1 p0, b1 p1): `three` 1/2, 11/2, 12/0, 24/0;
  `palm` 0/0, 13/0, 13/0, 27/0; `driver` 1/0 at b1 p1. None makes a call later. One host phase cannot judge them.
- The ROM thread sums add up from 18 instructions per lost wake-up, the polling of `noise_listen` in frames with host
  bytes, `recal` (-90 to +90 in one frame) and -318 before the first frame.
- The `unproven` sleep of `three` at `word` N = 2 b0 p1 was not caused by the cut: the call now runs to its return, 214
  cycles shorter than the vendor's, and a sleep only a conversion ended still has no rule.
- The six pairs with a call longer by 147 and 148 cycles are the same as before.
- Not gated: at N = 2 b0 one call each of `three`, `palm` and `driver` is 14 to 40 cycles longer without an extra pass
  (`longer_calls_without_an_extra_pass`).
- No run has an arrival in `branch` or `end`; the four variants all started because of `pop`.

The same 43 pairs with the lower exposure and the return rules above (2026-12-10, reviewer, numbers only; image
`0a6fbdec...`; vendor side identical in every run that can be compared):
- 20 of 43 pass every rule, the same 20 as image `264cac22...` under the new rules (13 under the old ones);
  `GATE_MAIN_SCAN` alone passes in 35. No miss, no finding, every call returned.
- Handler slopes fail in no pair (before: 8). 83 invocations are over, all exception 19, all by one word fetched
  again, and all are credited. E of ours is larger than the vendor's in no pair of invocations.
- Returns without a class: 242 (464 before; 293 with the new rules alone). 237 are the other order, 5 in `palm` at
  `line` 16 are fetched again only in ours, 24 cycles against 22 allowed.
- Pairs that still fail, per rule: ROM thread instructions, wait and P(W>=1) 13 each, P(W>=2) 11; returns of another
  kind 8; `wfi` pairs 8; lost wake-ups 7; `main_scan` no more work 6, sleep matched 2; return no longer and total
  return cycles 1 each.
- The step-0 gate "interrupt wait in flash code" passes in all five scenarios, with the values of `264cac22...`.
- Three conditions fail in two runs with early events which `264cac22...` did not start (`palm` and `driver` at `word`
  N = 2 b0 p1); the main runs of these pairs fail them with both images.

Image `0a6fbdec...` against `264cac22...`, both ours, all 7 scenarios in all 16 corners (112 runs):
- In 97 runs no event is later and no count is higher.
- In seven runs with host bytes events are later. `three` and `palm` at `word` N = 2 b0 p1: up to 44 and 39 cycles, with
  8 and 13 more words fetched at the end. At most 3 cycles and one word: `three` at N = 1 b1 p1, N = 2 b0 p0 and N = 2
  b1 p1, `palm` at N = 2 b0 p0, `driver` at N = 2 b0 p1. The handlers themselves cost the same; a host byte meets
  exception 19 at another place and the interrupted word is fetched again. One host phase cannot judge that.
- In the other eight, all at `line` 16, the image is faster, so a tick interrupts another place of a loop: up to 11
  more taken branches and one more flash read counted up to a tick, 514 to 1508 words fewer up to the last
  `frame_start`. In `palm` at N = 2 this moves one tick behind the next `frame_start` and leaves one out (123 against
  124), so the pairs by index shift; paired by frame no event is later there.

The first reports on nine vendor pairs (2026-12-10, reviewer, numbers only; six on this simulator, three with the fix
of #296; before the rules above):
- Ticks: all conditions hold. In the three pairs with an extra vendor tick our reload comes 108 and 69 (`three` at
  `word` N = 1 b1 p0 and p1) and 370 cycles (`palm` at `line` 16 N = 2) before our own timer would have expired again.
  `TICK` is 1 for ours and 2 for the vendor at the next `frame_start`, so the proof uses the vendor's state after its
  last frame without an extra tick (1). The watchdog count is 0 at every `frame_start`, so that part tests nothing.
- Returns: `palm` at `word` N = 2 b1 p0 has 27 entries with a wait of 13.2 cycles, on both simulators. The waits of
  19.2 cycles at p1 (`palm` 27, `three` 25) were the simulator defect; with the fix they are tail-chained. Two pairs
  fail, in neither is a return of ours longer: `palm` at `line` 16 N = 2 has 47888 return cycles of exception 19
  against 47882 (30 nested bytes against 27, 2 cycles each to fetch the line again), `three` at `word` N = 2 b0 p0
  51939 against 51402 because 48 returns of the vendor tail-chain against 22 of ours.
- Tail-chains: 27 and 25 entries of ours at p1 with the fix, none of the vendor's, all behind exception 19, latency
  11.2 cycles against a bound of 18, none late. No run has a chain behind exception 17 or 20.
- Arrivals in a returning instruction: the same 27 and 25 of ours, none of the vendor's, and one more of ours in
  `driver` at `word` N = 2 b1 p1. Of the pairs run so far only these need the second variant of the simulator.
- Lost wake-ups with the fix, ours against the vendor: `palm` at `word` N = 2 b1 13/0 (p0) and 13/0 (p1), `three` b1
  p1 12/0; without it 26/0 and 27/0 in `palm`. The fix alone removes about half of them.

**Step 6 status (2026-12-07).** Built: `frame_wait` runs the `D105` path of touch-firmware.md 5.1 step 2 in a
`noinline` `deep_sleep`: `0x40001038` = 1 (8-bit), `0x40000000 |= 8`, `rom_deep_sleep(0)`, then INT high, flag bit 4
cleared, `wfi` until flag bit 4 (`D106`), `0x40001038` = 0, flag bit 0 set. Like the vendor it leaves flag bit 3 set;
the recalibration that flag bit 0 requests ends in `state_reset`, which clears it, so the next frame end does not
sleep again (touch-firmware.md 5 step 5 and 5.1). The IRQ2 handler `irq2_gpio` (vector 18) writes wake
arm `0x40001006 &= ~cfg[9]`, then wake clear `0x40001009` = `cfg[9]`, then tick = 1 ("Deep sleep" paragraph;
G-PWR-1: `cfg[9]` = 2 is not the documented wake bit, reproduced as it is). The main loop is a noreturn `mode_loop`:
mode 0 runs the frame loop, which sets flag bit 0 at each entry and returns once a frame ends in mode 6; mode 6 calls
`rom_mode6_stream` (no arguments, veneer `0xdf28`); any other mode byte is re-read until it changes. A first version
with a returning frame loop had to save callee-saved registers and gave a stack margin of 52; the noreturn loop keeps
the static peak at 700 of 768, margin 68 (716, margin 52, after F1: outside the scan `rom_detect` 512 →
`noise_stat_cm` → `common_mode_rows` 584 + IRQ4 96 + IRQ0 36; every frame decoded from the code). The alternate channel tables `cfg+0x188..0x1f7` are now the 4 + 28 entries of
touch-firmware-config.md 3.4 (mode-6 types `0xCD`/`0xEF` read channel entries 4-16; a zero entry would make the ROM
store to flash `0x0000`); the S configuration has the same bytes there. Images: vendor configuration sha256
`853afd5b...effed`, S `f2218f0e...ecbfcd`. 96 host tests.

Acceptance (`accept.py run --step step6`, our image only, 17 checks):
- `sleepreads` under each RAM policy: `D105` at 1790.27 ms, sleep entered 1.16 ms later in the same frame end; 20
  `0xD040` reads in sleep return the frozen counter 168; the first read wakes the core, IRQ2 runs at 2090.30 ms and
  `rom_deep_sleep` returns 5 µs later; the wait for `D106` sleeps in its `wfi`; `D106` at 4107.1 ms, `deep_sleep`
  returns 189 µs after the start of its transfer, the next frame calibrates (flag bit 0 and marker `0x55` seen by
  `rom_recal`) and the counter resumes from 168; the second counter (`D047-D04A`) does not move in sleep and keeps a
  constant distance to `D040`.
- `watchdog`: `D10E` at 1500.27 ms, the halt `wfi` at 1500.67 ms, one watchdog reset 2.203 ms after the command, then
  the image boots and runs; the item "halt `wfi` reached before the reset" keeps the halt tested, because without it
  the watchdog would still reset at the same time. In this scenario `D10E` lands near a frame end, so the main line
  reaches the halt first; in `i2c` it lands early in a frame and the reset comes before the halt, as
  touch-firmware.md 8.2 describes. The reset time does not depend on it (2.2037 ms vendor and 2.2035 ms ours in
  `watchdog`, below).
- `mode6stay` (`D105`, `D106`, `D120`, a read of the stream, `D109`): with `d81_us` 60 the stream runs from 2103.4 to
  2340.9 ms and frames resume at once. With `d81_us` 0 the simulator does not know the duration of the mode-6
  conversion code `0x81` and falls back to 0.771 ms; the watchdog then resets the chip 100.39 ms after `D109`, the
  behaviour touch-firmware-sim.md S5 describes for that model gap; the only findings are `afe_duration` `0x81`.
  The accepted reset window after `D109`, 80-130 ms, is S5's "about 100 ms".
- Streams with `d81_us` 60: `D120` (type `0xAB`) 208 bytes equal to RAM `0x20000668` at the INT rise, `D119`
  (`0xCD`) 466 bytes, the first 416 equal to `0x20000668` then `0x20000398`, `D11A` (`0xEF`) 50 bytes; no fault, and
  after `D109` `rom_mode6_stream` returns and frames resume with a calibration. `D120` with `d81_us` 0: the same
  stream, then the S5 watchdog reset 226.8 ms after `D109`, later than in `mode6stay` because the stream transfer
  clears the tick counter just before `D109` (S5, `m6_transmit`), so the counter needs a full 24 ticks of the
  mode-6 period (218 ms) before the feeds stop; the accepted window is 218-240 ms. The stream checks compare the
  `D120` and `D119` map bytes with RAM, and for the channel buffer only its length and that it is not filler:
  its content parity rests on the reviewer's lockstep (below).
- Mode-6 claims and `d81_us`: touch-firmware-sim.md S5 keeps mode 6 out of claims until the duration of the
  conversion code `0x81` is measured. The step-6 items and the claims of touch-firmware-config.md 3.4 are about
  which pointers the mode-6 functions read, the stream layout and content, and the control flow into and out of
  mode 6; with `d81_us` 60 and 0 they come out the same, and only the time of a pass and the reset after `D109`
  depend on the duration. No timing claim about mode 6 is made.
- `i2c` under each RAM policy: the transfers of that scenario, including a sleep cycle (`D105` at 9540.5 ms, `D106`
  at 10443.0 ms) and `D10E` (reset 2.203 ms after it).
- Stack: high-water 304 bytes in `sleepreads`, 536 in `mode6stay`; depth below `rom_mode6_stream` 376 and below
  `rom_deep_sleep` 8, each exactly at its static bound; IRQ2 entry depth 64.
- Thresholds: the item "sleep within 3 frames after `D105`" is the panel measurement of 5.1 ("about three
  frames"); the `D105` sweep below checks the exact frame.

Wake windows (review question deferred from step 5). `D105` landing at every instruction from the flag-bit-3 test
to the next `frame_start`: sleep starts at that frame end when it lands at the flag load, otherwise at the next one;
every cycle wakes on `D106`. `D106` landing at every instruction of the wait loop: at the flag load or while the core
sleeps in the `wfi`, the wake is seen within 3.6 µs; on the three instructions between the load and the `wfi`
(`lsls`, `bmi`, `wfi`) the core goes to sleep with flag bit 4 already set and wakes only at the host's next
transaction (100.1 ms later in the sweep). A second window is not swept: a `D106` that arrives between the return of
`rom_deep_sleep` and the store that clears flag bit 4 is erased, and the chip waits for another `D106`. Both windows
are the vendor's own wait pattern, reproduced deliberately, not fixed: the first is **[C, sim]** on both images
(step-6 reviewer results), the second follows from the order of 5.1 step 2 **[C, code]**. The first window, about
250 ns ours and 330 ns vendor, recurs after every interrupt return during the wait, not only after the waking
transfer, so any `D106` whose IRQ4 lands in it is delayed until the next transaction; the second needs `D106`
within a few µs of the waking transaction. A host sends `D106` after a separate waking transfer (at least about
90 µs between bus events in the simulator), and the vendor driver resets the chip on resume anyway (5.1).

Read-modify-write races (ISR against main line). IRQ4 sets flag bits in `FLAGS` `0x20000ab0` (bit 3 `D105`, bit 4
`D106`, bit 5 `D104`, bit 7 in polled mode); the main line read-modify-writes `FLAGS` in windows of 3-5 instructions
(`deep_sleep` twice, the frame-loop entry, `noise_stat_cm` twice) and `REPORT[0x4B]` in `proximity` (21 and 30
instructions, each with a loop). A flag bit that IRQ4 sets inside such a window is lost, as on the vendor, whose code
has the same read-modify-writes **[I]**; the ROM's own main-line read-modify-writes of `FLAGS` (4-8 instructions) are
unchanged. `accept.py` lists every main-line load and store of both bytes our code executes and fails on an executed
load-then-store pair outside the static list.

Round 1 (2026-12-07): the step-5 palm check failed 30 of 31 after the step-6 timing moved the palm frame by 0.6 ms
(mean period 14.499 → 14.543 ms; the simulator's time-binned noise changes with it). In that run a large-object
rejection sets `quiet_frames` to `cfg[0x8c]` - 1 (algorithms 10), so it goes from 0 to 200 without passing 6 and 5.2
step 3 sends no release; the check's lift heuristic expected a release once `quiet_frames` was >= 6. It now expects one
only when `quiet_frames` reaches 6 before the next touch, and the end-of-run item likewise. The independent review of
steps 4 and 5 found blind spots in the checks, fixed here: the acknowledge-wait check starts its timeout run at `0xAA`
and adds a run with `0xAC` from pass 3 and `0xAB` from pass 7 that must take exactly 7 reads, with unit tests that
change the compare constant and invert the exit branch; mode 2 counts only the waits after the mode change, one per
report; mode 7 requires INT high after each report; an unread report INT edge after the driver has requested its
interrupt fails, unless the next edge comes from a publish without an acknowledge wait (a release or palm report
overwrites it by design, as in the 18 ms latency run); the palm empty report must not wait; `accept.py check` refuses
an attestation for another configuration or a check that passes with a failed item. Its flashing blockers stand: the
ROM fingerprint is step 7; the alternate tables and `D105` are done in this step. Open nits, not fixed: the fetch-word
test changes the expected constant rather than building a 5-word loop; no host test for a mode byte other than 0 and 6
in `mode_loop`, nor pinning the alternate-table bytes; the stack run measures `rom_mode6_stream` for type `0xAB` only
(types `0xCD`/`0xEF` rest on the static bound 376).

Independent review of step 6 (Neon, 2026-12-07, `eed33a8..bbe2641`): no P1. Accepted and fixed: the stream checks
of `D119` and `D11A` test the channel bytes the per-channel test writes (2 × (rows + columns) = 42 bytes) for filler
and all zero, instead of the whole stream, where the map bytes or the stack tail could hide a wrong channel table;
`test_variants` pins the 4 + 28 words of the alternate tables `cfg+0x178..0x1f7` in both images to the values of
touch-firmware-config.md 3.4; the `D106` sweep fails a wake that takes longer than the host's next transaction
(`SWEEP_READ_MS` + 1 ms); the sleep cycle checks that `0x40001038 = 0` is an 8-bit write, that flag bit 3 is still
set at the `deep_sleep` return and clear after the calibration, and that no second sleep follows `D106`; the
mode-6 runs with `d81_us` 0 list their S5 watchdog reset as expected; the disassembly of the checks uses the
M-profile mode. Deferred to step 7, which measures the stack: the stack run for types `0xCD`/`0xEF` and a test of a
mode byte other than 0 and 6 in `mode_loop`. Deferred to the step-8 sign-off: the four read-modify-write windows the
runs do not reach (coverage) and the literal pools in the check listings (the listings end at the next symbol;
not shown to change a result). The flashing blockers it lists are steps 7 and 8 and F1.

Reviewer results on the step-6 image (behaviour reviewer, 2026-12-07, images `853afd5b...effed` and S
`f2218f0e...ecbfcd`, aligned input as in step 5): `standard` now runs to the end, 689 of 695 host events equal in
content; the other six are five `0xD040` reads one count apart and the report read at about 3059 ms (byte 11), the
known counter and report-read races; RAM differs only in the `0xD040` block and all 273,428 MMIO writes outside I²C are
identical, so the deep-sleep divergence of step 5 at 4300 ms is gone (sleep 1.445 ms vendor, 1.136 ms ours after
`D105`; the wait ends 188.6 and 188.7 µs after the start of `D106`; mean period -0.046 %). `sleepreads` 57 of 57
events, one `0xD040` read one count apart (F1); IRQ2 at 2090.3007 ms on both. `watchdog`: identical, the reset 2.2037
ms vendor and 2.2035 ms ours after `D10E`. `i2c`: 283 of 283 events, only the trailer checksum words differ.
`mode6stay`: `D120` arrives mid-frame and ours is 0.54 ms further into its scan (F1); with our `D120` moved 0.50-0.60
ms earlier RAM and MMIO are identical; with `d81_us` 0 the watchdog resets 100.93 ms vendor and 100.39 ms ours after
`D109`. The `D120` stream is identical. `D119` and `D11A`: identical except the last 8 bytes of the channel buffer
(vendor `00 20 b0 0a 00 20 00 00`, ours `00 00 ff ff ff ff 08 00`), uninitialised stack content of the ROM's buffer,
now listed in section 5 under "may differ". `D106` sweep: the vendor loses the wake at the same three positions of its
wait loop and waits for the host's next transaction as ours does; the window from the flag load to the `wfi` is 330.7
ns vendor and 248.0 ns ours. Palm run: identical (316 of 316 events), including `touch_count`, `quiet_frames` 0 then
200 from 1802.6 to 2009.3 ms, the palm hold-off and no release, which confirms the round-1 check change; mean period
14.5472 ms vendor, 14.5429 ms ours (step 5: 14.499). Regression: `idle`, `recal`, `palm`, `targeted`, the nine
single-touch runs and the 4-6 finger probes identical to the end apart from F1 and the known `recal` `0xD040` read;
every mean period within 1 % (idle and the single touches moved toward the vendor, `targeted`, `recal` and the
multi-finger probes by about +0.0003 ms away). The S image against image F: the same results, sleep in `standard` 1.15
ms later in the same frame (F1). Gates: `check-docs` rc 0, `check-symbols` 0 problems, `check_i2c.py` 0/1000 in both
modes and `timer_load` 0/2000 on both images, no alignment finding; `verify-all` not needed (nothing it hashes
changed).

Only the attested image goes forward: `accept.py check` rebuilds the image when the local compiler is the attested
one (`compiler` in the attestation) and fails unless the fresh image has the attested `image_sha256`; CI, with
another clang, checks the source hash only. Commands, from the repository root with the simulator requirements
installed:

- `python -B -m unittest discover -s tools/touchfw/app/tests -t tools/touchfw/app/tests`: host tests, clang, no ROM.
- `python -B tools/touchfw/app/build.py --cfg vendor` (or `--cfg S`): image and checks in `out/touchfw-app/<cfg>/`
  (`app.bin`, `app.map`, `checks.txt`).
- `TOUCHFW_LOCAL=<dir with the ROM> python -B tools/touchfw/app/accept.py run --write`: the step-0 acceptance on our
  image only (`idle` and `i2c` with each RAM policy, a host probe of the step-0 items, the `record` twin), written
  to `tools/touchfw/app/attestation/step0.json`; CI checks with `accept.py check` that the attestation matches the
  sources of `tools/touchfw/app`, `tools/touchfw/sim` and `cstimg.py`.
- `TOUCHFW_LOCAL=<dir with the ROM> python -B tools/touchfw/app/accept.py run --step step1 --write`: the step-1
  acceptance (`idle` and `recal` with each RAM policy: frame steps in order, INT levels, IRQ3 acknowledge before the
  ROM call, `cb_afe_loader` write order, callback slots; stack high-water and per-entry depth; the `cfg[0x21]` = 1
  run), written to `attestation/step1.json`, checked in CI like step 0. About 3 minutes.

## 8. Flash readiness (not part of this work)

No step flashes. A flash of any of these images follows [touch-controller.md](touch-controller.md#flashing-an-application-that-is-not-vendor-code)
"Flashing an application that is not vendor code" and touch-firmware.md 14.7: the panel lock and `Start`/`Done` in
#7, Jakub's explicit approval in the flashing thread, the `risk-reviewer` (Fable 5.2) review of step 8, `boot-check`
and a no-op re-flash of the vendor image first, the recovery path (`recover` with the vendor image; boot window
6.1-27.9 ms, G-BOOT-3), the start-up review of precondition 2, and `0x1dd4-0x1dfb` identical to the vendor image. Such
an image is never shipped into a build that can boot the vendor Android kernel, whose driver re-flashes the vendor
image when the version is not higher (touch-firmware.md 14.6 item 5) **[C]**.

## 9. Open points that the application needs

| Gap | Effect on the application | Plan |
|---|---|---|
| G-BOOT-4 | RAM content at entry | both RAM regions written in full at start (section 2), start-up no later than the vendor's except through flash wait states (section 7, F1; decided 2026-12-07/08) |
| G-BOOT-2, G-BOOT-5 | what the boot code checks | keep `0x1dd4-0x1dfb` byte for byte, correct checksum |
| G-BOOT-9 | ROM of other units | fingerprint check, step 7; only the development panel is targeted |
| G-MEM-1, G-MEM-2 | RAM size, real stack depth | no RAM above `0x20000aef`; static check and emulator high-water; a measured value needs a flash |
| G-I2C-9 | peripheral between events | mirror the per-event sequence and the interrupt set-up (section 2) |
| G-I2C-6 | a trailer-window read that races `publish` makes `report_build` write the report to flash addresses | accepted, untested risk, reproduced as the vendor does (the vendor hosts read the report only after INT, and the tools read trailer windows only with nobody touching); a deliberate fix is a candidate for a later, separate PR with its own design; the simulator treats such a store as a fault, so scenarios keep trailer reads out of touch phases |
| G-ROMAPI-8 | `publish`, the frame loop and the scan sequencing are specified by reading only | the reviewer's lockstep is the first executed check of them; the simulator's AFE is a model |
| G-TIME-4 | watchdog mechanism | keep the vendor feeding rule (IRQ1 feeds while the tick is below 24) |

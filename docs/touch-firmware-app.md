# CST226SE route A application: plan

Plan for our own flash application for the Hynitron CST226SE touch controller that keeps the chip's factory ROM
(`0x8000-0xDFFF`) and replaces only the vendor flash application (`0x0000-0x1DFF`). Umbrella issue #66, simulator
#67. Nothing here has been built or flashed. Revision of 2026-12-06.

Tags as in [touch-firmware.md](touch-firmware.md): **[C]** confirmed by the cited document, a tool or a measurement;
**[I]** inferred; **[U]** unknown. Gap ids (`G-...`) refer to [touch-firmware-gaps.md](touch-firmware-gaps.md). This
document adds no fact about the vendor code; every firmware fact below is cited from the other touch documents.

## 1. Clean-room rule

The application is written from our documentation only (coordinator's decision for #66):

| Who | May read | Must not read or run |
|---|---|---|
| architect and developers of the application | `docs/` (all touch documents), `tools/touchfw/sim/**` including `tests/fwbuild.py`, `tools/touchfw/cstimg.py`, `tools/touchfw/cstfw.c` | `tools/touchfw/re/**` (only *execute* `cstre.py check-docs` / `check-symbols`), `local/` and every `*.bin`, any disassembly or decompiled vendor code; no disassembler on vendor files |
| separate reviewer (own subagent, not a developer) | the above, plus the vendor image run in the simulator | reports to the developers only behavioural differences (host event streams, values at documented RAM addresses, MMIO write order), never code, listings or addresses of vendor instructions |

The simulator may run the vendor image and the ROM as a black box for the developers too (for example to see what a
scenario does); lockstep comparisons of our image against the vendor image are the reviewer's job (section 6).

Honest limit: the exposure register on #66 counts `docs/touch-firmware.md` section 14.5 and all of
`docs/touch-firmware-algorithms.md` as vendor-derived material, and the same register named the phase-2 firmware
architect as "not to be briefed before the clean-room decision". The flash-side functions are specified only in
those documents. So this is a **documentation-based clean room**: the developers see behavioural specifications
(pseudocode, register tables) that were written from the vendor code, but no vendor code itself. It is not a strict
two-team clean room, and it should not be described as one. The C of section 14.5 is a transcription of vendor
functions; the developers write their own code from the behavioural tables (section 8.2 per-event table, algorithms
pseudocode) rather than copying it, and the reviewer checks behaviour, not text.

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
| `i2c` | `irq4_i2c` wrapper (polled-mode branch) and `i2c_slave` per event | touch-firmware.md 8.2 table |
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
| `0x20000070-0x2000036f` | stack, top `0x20000370` | 764 bytes; peak use at most 676 bytes, the vendor's static estimate (touch-firmware.md 12.5, G-MEM-2); new private state only by an explicit reservation at the bottom, which shrinks the stack |
| `0x20000370-0x20000aef` | ROM block | never allocate; write only the shared variables of 12.1 and the state the flash functions own (slot records, `touch_count` `0x20000a23`, tick `0x20000aa0`, flags `0x20000ab0`, ...; writers in the reference RAM map) |
| `0x20000af0` and up | unknown | not used (G-MEM-1) |

Start-up order **[I]** (touch-firmware.md 14.3, G-BOOT-4): zero `0x20000000-0x2000006f` and `0x20000370-0x20000aef`,
then the `app_init` sequence in vendor order, then the frame loop. Nothing touches the I²C pins or their pad
registers before `i2c_init` (touch-controller.md precondition 2).

## 3. Toolchain and source tree

- Compiler: `clang --target=armv6m-none-eabi -mcpu=cortex-m0 -mthumb -Os -ffreestanding -fno-builtin -nostdlib`
  as in `fwbuild.py` **[C]**: it works with Apple clang on the Mac and with the runner's clang in
  `touchfw-sim.yml`. Apple clang ships no `ld.lld` and no ARM `libgcc` (checked 2026-12-06), so the 14.1/14.2 recipe
  with `ld.lld`, `-lgcc` and a linker script is not available on the Mac.
- Linker: extend the small ELF linker of `tools/touchfw/sim/tests/fwbuild.py` rather than add `lld`. Move its ELF
  reader and relocation code into `tools/touchfw/app/link.py`, keep `fwbuild.py` importing it unchanged in
  behaviour, and add: the fixed sections `.cfg` at `0x1604` and `.trailer` at `0x1dd4`, code placement in both free
  regions, a refusal of undefined symbols, `.data`, `.bss` and `COMMON` (as today), a map file, and the checksum.
  The application is built as one translation unit (`app.c` includes the modules), so the linker stays
  single-object; the modules still compile separately for the host tests.
- No library: the application supplies `__aeabi_idiv`, `__aeabi_uidiv`, `__aeabi_idivmod`, `__aeabi_uidivmod`,
  `memset` and `memcpy` itself (clang may emit calls to them); `cb_div`/`cb_mod` test `b == 0` before dividing
  (touch-firmware.md 14.1).
- Source: `tools/touchfw/app/` with `src/` (target modules), `include/ram.h`, `cfg/` (configuration as C from
  touch-firmware-config.md, vendor values and the S values), `tests/` (host tests), `build.py` (compile, link, pack,
  check), output in `out/touchfw-app/` (git-ignored). No comments in the sources (CLAUDE.md).

## 4. Image layout and checksum

| Range | Content | Rule |
|---|---|---|
| `0x0000-0x0053` | vector table | 3.1 **[C]** |
| `0x0054-0x1603` | code and read-only data | 5552 bytes |
| `0x1604-0x194f` | configuration, vendor layout | kept at the vendor address, so `cstimg.py set` edits it and the ROM finds it through `0x20000ae8` and `0x20000a8c-0x20000a9c` (3.4, 12.1) **[C]** |
| `0x1950-0x1dd3` | more code (the vendor's unused scatter table is not needed) | 1156 bytes |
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
| `0xD1xx` commands through `d1xx_dispatch`, `D10E` in the flash handler, bytes after a command | 8.2, 9.1 |
| trailer windows `0xD1F0-0xD213` and `0xD220-0xD240`, the cap `0x51`, the filler `0xA5` for out-of-window addresses | 8.2 table |
| every register of the 8.2 per-event table, in the same access order (status mask `0xcf`, answers `0x10`, `0x14`, `0`) | 8.2 |
| INT: mode 0 low with a report until the end of the next scan, mode 2 inverted, dump modes, the pulses of `delay(100)` and `delay(40)` | 8.5, algorithms 15, 16 |
| frame pacing and modes: tick period from `0x20000a1e`, deep sleep `D105`/`D106`, mode 6 | 5, 5.1, 7, 9.2 |

**May differ** (not host-visible, or deliberately changed and documented when changed): code addresses and size, the
callback slot values, stack content (including what a one-byte read beyond `0x20000060` returns), dead vendor code
(Keil start-up, scatter table, the uncalled flash function, the gesture recogniser path that cannot run), the bytes
`0x1dc0-0x1dd3` behind `0xD220-0xD233` (zero on the vendor image; a build id could go there, open decision **[I]**
that no host relies on zeros). Any change of behaviour beyond these (other frame period, scan order, thresholds) is a
separate, later PR with its own measurement plan; route A first reproduces the vendor.

## 6. Test strategy

| Layer | What | Where it runs | Pass criterion |
|---|---|---|---|
| host unit tests | each pure module (`row`, `stats`, `edge`, `track`, `post`, `div`, `i2c` event function) compiled natively with `clang -fsanitize=undefined,address`, RAM accessed through `ram.h`, which maps to a host array; test vectors written from the documented pseudocode and edge cases (zero divisors, saturations, wraps) | CI | exact |
| build checks | size 7680, checksum, `0x1dd4-0x1dfb` equal to the documented bytes, vector Thumb bits, no section or symbol outside the allowed ranges, no undefined symbol, map file | CI | exact |
| emulator runs | the built image with the local ROM in `cstsim.py` (`run`, `record`, `matrix`) on every scenario, with `ram_policy` `zero`, `kept`, `random` and the `trigger` and `i2c_timing` model variants; stack high-water from a fill pattern | locally (the ROM is not in CI) | no finding, no fault or reset; peak stack use at most 676 bytes (the vendor static estimate), so at least 88 of the 764 bytes stay free |
| replay | recorded raw sessions (`replay.py`, recordings stay in `local/`); only scores and digests go to git | locally | as lockstep below |
| lockstep | our image against the vendor image (`cstsim.py lockstep`, `host` and `deep` profiles, all scenarios), by the separate reviewer | locally, reviewer | per output, below |

Tolerances per output (the simulator's comparison classes, touch-firmware-sim.md "Lockstep"):

| Output | Tolerance |
|---|---|
| bytes of every I²C transaction, number and order of transactions and INT edges | identical |
| time of each host-visible event | shift at most one conversion quantum (0.77 ms), the `timing` class; mean frame period within 1 % of the vendor run |
| `0xD040` counter values | identical sequence |
| `deep` profile RAM per frame | identical outside the stack and the callback slots `0x20000ab4-0x20000ac7` |
| `deep` profile ordered MMIO writes per frame | identical |
| replayed reports (coordinates, ids, events) | identical to the vendor image on the same recording |

CI: a new workflow `.github/workflows/touchfw-app.yml` (paths `tools/touchfw/app/**`, `tools/touchfw/cstimg.py`,
`tools/touchfw/sim/tests/fwbuild.py`, this document): host tests, cross build and build checks, and a check that the
local emulator tier was attested for the current source hash, in the same way as the simulator's quick tier
(`attest.py check quick`). `touchfw-sim.yml` stays as it is, plus the shared linker module in its paths.

## 7. Implementation steps

Each step is one PR with host tests where it adds a module. "Fable" marks the steps that decide what a flash would
carry (layout, boot, I²C or IRQ timing, watchdog); they get the `risk-reviewer` on top of the usual `reviewer`.

| Step | Content | Acceptance | Review |
|---|---|---|---|
| 0 | build chain (`link.py`, `build.py`, packer, checksum, layout checks), minimal image: vectors, reset with RAM zeroing, init in vendor order, IRQ1, IRQ4 with `i2c_slave`, HardFault, timer-paced loop with `frame_start`, `0xD040` counter and `frame_wait`, no scan | build checks in CI; emulator `idle` and `i2c`: no finding, trailer rows and `0xD040` as specified, `D101`/`D109` accepted, `A5` filler, `D10E` resets; `record` twin `info` passes | Fable |
| 1 | `cb_div`/`cb_mod` and the divide helpers, `cb_afe_loader`, `cb_row`, frame steps 1-14 (scan through `ref_minus_raw`, INT levels), `publish` for modes != 0 only | host tests; lockstep `deep` on `idle`, `recal`: scan maps and MMIO writes identical; `record` twin mode 1/5/4 dumps identical | reviewer |
| 2 | `row_spread_stat`, `raised_map_counter`, `noise_stat_cm`, `proximity` | host tests; `deep` RAM of their variables identical on `standard`, `palm`, `recal` | reviewer |
| 3 | `cb_edge`, `baseline_drift`, `key_handler`, `detect`, `frame_period` in the loop | host tests; candidate arrays and centroids identical on `edges`, `targeted` | reviewer |
| 4 | `tracker`, `trk_rule`, `trk_smooth_post` with the dead band, `gesture_post` | host tests; slot records identical on all touch scenarios | reviewer |
| 5 | full `publish`: acknowledge wait, release and palm reports, mode-0 INT | lockstep `host` profile within the tolerances on every scenario; mainline-driver host program | Fable |
| 6 | sleep and modes: `D105`/`D106`, `D10E` halt, mode 6 in `main` | `sleepreads`, `watchdog`, `mode6stay`, `i2c` within tolerances | Fable |
| 7 | ROM fingerprint at start (sum over `0x8000-0xDFFF`; on mismatch no scan, I²C info rows still served; G-BOOT-9 safeguard), stack high-water, start-up time | emulator with a one-byte ROM change: no scan, `info` passes; high-water and start-up as in section 6 and 14.3 | Fable |
| 8 | release candidate: full lockstep tier, replay of the recorded sessions, S configuration build, `cstsim.py matrix` | every tolerance met; the stage-0 checklist of touch-firmware.md 14.7 filled in | Fable |

The step-0 image is the stage-1 image of touch-firmware.md 14.7; the step-8 images (vendor and S configuration) are
stages 2 and 3.

## 8. Flash readiness (not part of this work)

No step flashes. A flash of any of these images follows [touch-controller.md](touch-controller.md#flashing-an-application-that-is-not-vendor-code)
"Flashing an application that is not vendor code" and touch-firmware.md 14.7: the panel lock and `Start`/`Done` in
#7, Jakub's explicit approval in the flashing thread, a `risk-reviewer` (Fable 5.2) review of the image, `boot-check`
and a no-op re-flash of the vendor image first, the recovery path (`recover` with the vendor image; boot window
6.1-27.9 ms, G-BOOT-3), the start-up review of precondition 2, and `0x1dd4-0x1dfb` identical to the vendor image.

## 9. Open points that the application needs

| Gap | Effect on the application | Plan |
|---|---|---|
| G-BOOT-4 | RAM content at entry | zero both RAM regions at start (section 2) |
| G-BOOT-2, G-BOOT-5 | what the boot code checks | keep `0x1dd4-0x1dfb` byte for byte, correct checksum |
| G-BOOT-9 | ROM of other units | fingerprint check, step 7; only the development panel is targeted |
| G-MEM-1, G-MEM-2 | RAM size, real stack depth | no RAM above `0x20000aef`; emulator high-water; a measured value needs a flash |
| G-I2C-9 | peripheral between events | mirror the per-event sequence and the interrupt set-up (section 2) |
| G-I2C-6 | report written to flash addresses when a trailer-window read races `publish` | reproduced as the vendor does; the simulator treats such a store as a fault, so scenarios must keep trailer reads out of touch phases as the tools do |
| G-ROMAPI-8 | `publish`, the frame loop and the scan sequencing are specified by reading only | our lockstep in the simulator is the first executed check of them; the simulator's AFE is a model |
| G-TIME-4 | watchdog mechanism | keep the vendor feeding rule (IRQ1 feeds while the tick is below 24) |

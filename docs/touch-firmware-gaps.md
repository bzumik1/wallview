# CST226SE touch firmware: open questions (gap register)

Every open question about the Hynitron CST226SE touch controller firmware, with a stable ID, why it matters for
our own firmware, the evidence so far and how to settle it. The other touch documents cite these IDs instead of
repeating the question. Revision of 2026-12-06, round 7 with the batch F update; static work plus the results of two
read-only panel sessions: 2026-12-01 (PR #45) and batch F, `F-view-20261206-1359` (2026-12-06, one run per item, one
person, image S, PR #73; [touch-raw-recording.md](touch-raw-recording.md), section 11, "Batch F").

Related documents: [touch-controller.md](touch-controller.md) (entry point, flashing procedure, experiment
history), [touch-firmware.md](touch-firmware.md) (architecture and control flow),
[touch-firmware-reference.md](touch-firmware-reference.md) (memory, RAM, MMIO, function and I²C tables),
[touch-firmware-algorithms.md](touch-firmware-algorithms.md) (signal path),
[touch-firmware-config.md](touch-firmware-config.md) (configuration bytes). Tools:
[tools/touchfw/re/](../tools/touchfw/re/README.md) (annotated disassembly, cross-references, document checks).

## How to read and maintain this register

- **Routes.** A = a new flash application (`0x0000-0x1DFF`) that keeps using the ROM library `0x8000-0xDFFF`.
  B = firmware that does not use the ROM library. "Blocks A" means a route-A application cannot be written to
  the vendor's standard without the answer; "blocks B" likewise. Everything that blocks A also blocks B unless
  it concerns the ROM's own interface.
- **Status.** `resolved (static)` settled from the binaries, with the evidence and who settled it;
  `resolved (measured)` settled by a recorded on-panel measurement; `open: static` can still be settled from the
  flash image and the ROM dump alone; `open: panel read-only` needs a measurement on the development panel but no
  flash (panel lock, driver unbound, `touchprobe` / `rawtee` / I²C reads); `open: needs flash` needs a modified
  controller image; `open: needs datasheet` needs vendor documentation, a debug probe or silicon work;
  `open: needs a second unit` needs a second working panel (the development panel is the only one,
  [touch-controller.md, "Other units"](touch-controller.md#other-units)); `decision` needs Jakub;
  `partly resolved (...)`: the measured or static part is settled, the rest keeps its open status.
- **Confidence** as everywhere in the touch documents: **[C]** confirmed from instructions or measurement,
  **[I]** inferred, **[U]** unknown or disputed.
- **Experiments that need a flash** follow `touch-controller.md`, "Flashing procedure" (Jakub's approval in the
  thread, `boot-check`, review by the senior embedded reviewer on Fable 5.2, the way back written down) and its
  "Measurement method". Read-only experiments still take the panel lock, because they unbind the driver.
- **Settling a gap:** change its status here with the evidence (address, instruction, capture file), carry the
  fact into the owning document, and run `cstre.py check-docs` and `check-symbols`
  ([README](../tools/touchfw/re/README.md)). New addresses go into `tools/touchfw/re/symbols.tsv`.

## Can we write our own firmware today?

**Route A (keep the ROM): yes, and it is now documented.** The vendor flash application is itself a route-A
program, and `touch-firmware.md` §12 and §14 describe what a replacement must provide (callbacks, interrupts, RAM
it must leave to the ROM, the init order) and every ROM function it calls, with a start-up and frame loop in C
(G-ROMAPI-1 to -4 resolved; the callback register contracts, including the edge callback, are [C]). The I²C slave
handler `i2c_slave` `0x0d58` is specified per event (`touch-firmware.md` §8.2) and given as C (§14.5); the C,
compiled with clang, and its Python model both match the vendor code event by event in `check_i2c.py` (order,
width and value of every access, return, all of RAM) **[C]** emulation (issue #46); what the peripheral does
between events, including any answer deadline, is G-I2C-9 **[U]**. The image format, checksum and update protocol are proven by 86 logged programming
runs. The boot-entry window is measured (G-BOOT-3: 6.1-27.9 ms after reset release, measured with image S and, by inference **[I]**, independent of the application,
which can only close it by starting): the precondition of the first flash of a new application is met; recovery from
an application that faults at start remains unproven and is not proposed to test. What remains: the boot code's RAM state at entry (G-BOOT-4; covered by zeroing `0x20000370-0x20000aef`
**[I]**), the ROM version on other chips (G-BOOT-9; read on one chip only, the only working unit; the application can check a ROM fingerprint at start, since
the ROM is readable from code), and anything not mirrored from the vendor (another frame period or scan order),
whose noise behaviour is unmeasured.

**Route B (no ROM): specified as a register-for-register reimplementation of the ROM, with 37 functions checked
against the binary by emulation; the rest transcribed and read, not run (G-ROMAPI-8). Not ready to run: the
reimplementation is blocked by G-ROMAPI-8 and by hardware unknowns, an independent design by more (table below).**
`touch-firmware-algorithms.md` specifies the signal path with its constants (G-SIG-1 to -5, G-TRK-1, G-TRK-3, G-TRK-4,
G-TRK-7, G-AFE-6 resolved); the reference lists every MMIO access (G-AFE-2) and, with `touch-firmware.md` §12.2, the
helpers (G-ROMAPI-7).

- **Checked by emulation** (Python transcription of the documented pseudocode against the ROM or flash code on random
  inputs, 0 mismatches; [tools/touchfw/re/emu/](../tools/touchfw/re/README.md#emulation-checks-emu)): `noise_listen`
  `0xcb88` with `rx_read` `0xb81a` (conversions stubbed), `convert` `0xb866`, `pin_mode` `0xb75a`, `rx_pins_mode`
  `0xb524`, `rx_comp_load` `0xb660`, `cb_row` `0x0e94`, `noise_classify` `0xb9d0`, `ref_minus_raw` `0xd0ba`,
  `row_spread_stat` `0x025c`, `raised_map_counter` `0x04f2`, `noise_stat_cm` `0x068a`, `baseline_drift` `0xcee8`,
  `detect_core` `0xae7c`, `local_max` `0xad54`, `finger_gate` `0xabf0` (with `cfg[0x22]` = 0), `centroid` `0xa344`,
  `cb_edge` `0x0aa8` and `rom_edge_default` `0xa2f6`, `drop_weak_cands` `0xa14c`, `ref2_update` `0x9fb0` (vendor
  path), `tracker` `0x12e0`, `trk_rule` `0x1222`, `trk_cost` `0x9cb4`, `trk_assign` `0x9ad0`, `trk_update`
  `0x98ac`, `smooth` `0x95a4`, `trk_smooth_post` flash `0x1086`, `proximity` `0x09fc`, `report_build` `0x894c` with
  `point_encode` `0x88ce` and `diag_tail` `0x8690`, `frame_period` `0xd49e`, `i2c_slave` `0x0d58` with `irq4_i2c`
  `0x014a`, and with `--rom-dispatch` `d1xx_dispatch` `0x8a28` (all 33 command values reached from the handler) and
  `timer_load` `0xb4b4` (random arguments, called directly) (`check_i2c.py`).
- **Transcribed and read, not emulated** (G-ROMAPI-8): `prescan_setup` `0xb6e6`, `main_scan` `0xc2c8`,
  `scan_passes` `0xc0fc`, `irq3_line_done` `0xcfe4`, `afe_idle` `0xb738`, `recal` `0xb3d0` with `cal_line_gain`
  `0xb2bc`, `cal_nodes` `0xb1ac`, `cal_node_sar` `0xb0a0`, `cal_line_minmax` `0xb236`, `detect` `0xb022` (a sequence
  of checked calls), `publish` `0x0568`, the frame loop, and the paths that are off in the vendor configuration.

Round 6 found three errors in pseudocode tagged [C] from reading alone (the drift gate, `drop_weak_cands`,
`trk_smooth_post`; G-DOC-12 to G-DOC-14), all fixed and now emulation-checked; that is why the unchecked list above
is a gap and not a formality. A register-for-register reimplementation is blocked by the unchecked pseudocode
(G-ROMAPI-8, static) and by what the hardware does where the code only writes registers: the clock (G-TIME-3,
G-BOOT-10), the watchdog (G-TIME-4), the block at `0x40000000` (G-AFE-3) and the RAM size (G-MEM-1). An independent
design is in addition blocked by the physical meaning of the analog front end and of the conversion time (G-AFE-1,
G-TIME-5) and of the I²C peripheral beyond the registers the vendor code uses (G-I2C-5). No public datasheet covers
any of them (G-HW-1).

Batch F (2026-12-06) measured touch behaviour: dropouts, two fingers, palm, a reset with a finger down, stylus and
finger drags, the touched frame period and report rate, and a common-mode level. Every gap it informs (G-TRK-2,
G-TRK-5, G-TRK-8, G-TIME-1, G-TIME-3, G-TIME-7, G-SIG-1, G-SIG-7, G-AFE-1) and the two it opened (G-TIME-8,
G-SIG-10) is non-blocking for both routes; it moved no blocking item. Its one attempt at a blocking item, the palm
INT pulse of G-TIME-3 item 1, gave only an upper bound.

Blocking items in one place (the register's own "Route / blocks" lines; "Moved by F" refers to batch F):

| ID | What is unknown | Why it blocks | Settled by | Moved by F |
|---|---|---|---|---|
| G-BOOT-9 | Whether other CST226SE chips carry the same ROM as the one dumped | A: shipping a route-A image to any panel but the development panel; not the writing of it, and a ROM checksum at start guards it | second unit | no |
| G-ROMAPI-8 | Whether the pseudocode of the scan sequencing, the calibration, `publish` and the frame loop, read but not run, is bit-exact | B (reimplementation): it is the text a reimplementation copies; three read-only errors were found in round 6 | static (emulation with an AFE stub) | no |
| G-TIME-3 | The CPU clock in mode 0 and the flash and ROM wait states (24.19 MHz is measured in mode 1 only) | B: every busy-wait and the I²C timing depend on it | panel read-only (finger, INT edges time-stamped) | no: the palm pulse gave an upper bound only |
| G-BOOT-10 | Which register sets the CPU clock and the pin functions, and whether the boot code sets them first | B: a route-B application must configure or at least know the clock | datasheet | no |
| G-TIME-4 | Which block resets the chip when IRQ1 stops feeding, its enable bit and exact timeout | B: the mechanism (route A inherits it from the ROM) | datasheet | no |
| G-AFE-3 | What the block at `0x40000000` controls | B: it may hold clock or power control | datasheet | no |
| G-MEM-1 | The physical RAM size and what lies above `0x20000aef` | B (and free RAM for new route-A code) | flash (read window) or datasheet | no |
| G-AFE-1 | The physical meaning of the AFE registers | B (independent design only, not a reimplementation) | datasheet; flash series without one | no |
| G-TIME-5 | Which register or setting fixes the conversion quantum q | B (independent scan design only) | flash or datasheet | no |
| G-I2C-5 | The I²C slave peripheral beyond the registers the vendor code uses: clock stretching, error handling, the answer deadline (G-I2C-9) | B (a handler of another design only; not one that repeats the vendor's register sequence) | datasheet, bus capture | no |
| G-HW-1 | The CST226SE datasheet and AFE description | B: the source of G-BOOT-10, G-TIME-4, G-AFE-1, G-AFE-3, G-TIME-5 | Hynitron or a distributor | no |

Not blocking, kept here because the route-A text above names it: G-BOOT-4 (the boot ROM's RAM state at entry; the
application zeroes `0x20000370-0x20000aef` **[I]**; batch F showed that `report_buf` `0x20000010` is not cleared by a
reset, G-BOOT-4).

**Can it start today?** Route A: yes; nothing in the register blocks writing a route-A application, and the first safe
step is to write it and check it offline against the vendor code (emulation, as `check_i2c.py` does for the I²C
handler); putting it on the chip is a flash, which needs Jakub's approval and follows "Flashing procedure" in
`touch-controller.md` (`boot-check`, review, the way back written down). Route B: not as a firmware that could run on
the chip, because the clock, the watchdog, the block at `0x40000000` and the RAM size are unknown without a datasheet
or a flash; the first safe step is static, the AFE stub of G-ROMAPI-8, which needs neither the panel nor a flash.

## Summary

| ID | Question | Route | Blocks | Resolve by | Status |
|---|---|---|---|---|---|
| G-BOOT-1 | Where is the `0xA0xx` boot loader, how large is the ROM? | A, B | no | flash (read window) | open: needs flash; first code at `0x1E08` read [I] |
| G-BOOT-2 | Does the boot code check the application checksum before starting it? | A, B | no | flash | open: needs flash |
| G-BOOT-3 | How long after reset does the boot code accept `A0 01 AA`? | A, B | no (precondition met) | panel | resolved (measured) |
| G-BOOT-4 | Who initialises RAM before the application runs? | A, B | partly | static + flash | resolved (static) for the application; open: needs flash for the boot ROM |
| G-BOOT-5 | Which trailer rows does the boot code or ROM check? | A, B | no | static + flash | open: needs flash |
| G-BOOT-6 | Meaning of `A0 06 00`, `A0 06 EE`, `A0 01 00`, `A0 03 00` | A, B | no | datasheet / boot ROM read | open: needs datasheet |
| G-BOOT-7 | Flash endurance and erase granularity | A, B | no | datasheet | open: needs datasheet |
| G-BOOT-8 | Can application code program its own flash? | A, B | no | datasheet | open: needs datasheet |
| G-BOOT-9 | Is the ROM the same on every CST226SE (other units, other batches)? | A | yes | ROM read on a second working unit | open: needs a second unit |
| G-BOOT-10 | Who sets the CPU clock and pin configuration before the application? | B | yes | datasheet | open: needs datasheet (static part done) |
| G-MEM-1 | RAM size and what lies above `0x20000aef` | A, B | B | flash (probe window) / datasheet | open: needs flash |
| G-MEM-2 | Stack area and stack depth | A, B | no (676 of 764 bytes, margin 88 [I]) | static estimate, flash for the high-water mark | open: needs flash |
| G-MEM-3 | What is mapped at `0x1E00-0x7FFF` and `0xE000-0xFFFF` | B | no | panel read-only for `0x1E00-0x1E30`, flash for the rest | resolved (measured) for `0x1E00-0x1E30`; open: needs flash (rest) |
| G-ROMAPI-1 | Contract of every ROM function the application calls | A | — | static | resolved (static) |
| G-ROMAPI-2 | RAM owned and required by the ROM | A | — | static | resolved (static); zeroing rule [I] |
| G-ROMAPI-3 | Callback contracts (five slots, `0x068b`, ROM-internal `0xbd70`) | A | — | static | resolved (static) |
| G-ROMAPI-4 | What the unused veneers `0xdf18`, `0xdf50`, `0xdf70` do | A | no | static | resolved (static) |
| G-ROMAPI-5 | Does the application call ROM internals directly? | A | — | static | resolved (static) |
| G-ROMAPI-6 | ROM code reached by no static path | A | no | static | resolved (static) |
| G-ROMAPI-7 | ROM (and flash) helpers that route B must rewrite but that were specified only in part | B | — | static | resolved (static) |
| G-ROMAPI-8 | Pseudocode transcribed and read but not checked by emulation | A, B | B | static (emulation with an AFE stub) | open: static |
| G-TIME-1 | Frame pacing; how 6.8-7.7 ms touched intervals fit a 9-tick period | A, B | — | static | resolved (static); timer restart [I] |
| G-TIME-2 | Timer clock and tick unit | B | no | panel / flash | open: needs flash (confirmation) |
| G-TIME-3 | CPU clock; unit of the delay `0xd516` | B | yes | panel read-only | partly resolved (measured): 24.19 MHz in mode 1; mode 0 and wait states open (batch F: palm INT pulse upper bound only) |
| G-TIME-4 | What resets the chip when IRQ1 stops feeding, after how long, also in deep sleep? | B | yes | panel read-only, datasheet | partly resolved (measured); exact count and mechanism: open: needs datasheet |
| G-TIME-5 | What sets the conversion quantum q | B | yes | flash / datasheet | open: needs flash |
| G-TIME-6 | q at `cfg[0xb4]` = 320: 3.53 or 1.76 ms? | A, B | no | captures | resolved (static, captures) |
| G-TIME-7 | The 450-1325 ms gap in every capture | A, B | no | panel read-only (finger) | partly resolved (measured): not a stall [C]; a finger kept on the glass not lost in F14 [C, one run]; the gaps are lifts [I] |
| G-TIME-8 | Touched report rate in mode 0: about 52/s in batch F against about 80/s on series S | A, B | no | panel read-only | open: panel read-only |
| G-AFE-1 | Physical meaning of the AFE registers | B | yes | datasheet / flash series | open: needs datasheet |
| G-AFE-2 | Complete MMIO map | B | — | static | resolved (static) |
| G-AFE-3 | The block at `0x40000000` | B | yes | datasheet | open: needs datasheet |
| G-AFE-4 | Interrupt sources and NVIC set-up | B | — | static | resolved (static) |
| G-AFE-5 | Role of the single conversion in `0xb6e6` | B | no | flash / datasheet | open: needs flash |
| G-AFE-6 | Per-line values `0x20000884` → `0x4000108c` | B | — | static | resolved (static) |
| G-AFE-7 | Why `cfg[0x9c]` = 1 produced ghost reports | A, B | no | datasheet / flash | open: needs datasheet |
| G-SIG-1 | Baseline, reference and drift handling in `0xd0ba`, `0xcee8`, `0xb3d0` | A, B | — | static | resolved (static); recalibration after a negative image seen on the panel (batch F), trigger [I] |
| G-SIG-2 | Touch and release thresholds | A, B | — | static | resolved (static) |
| G-SIG-3 | What triggers the mains-locked extra pass | A, B | — | static; panel read-only to confirm | resolved (static); confirmation open: panel read-only |
| G-SIG-4 | Contents of `0x200007d0`, `0x2000044c` | A, B | — | static | resolved (static) |
| G-SIG-5 | Residual 0-3 q variation of bare frames | B | no | static (captures) | resolved (static, captures) |
| G-SIG-6 | What `0xD106` does besides setting flag bit 4 | A | no | panel read-only | resolved (measured) |
| G-SIG-7 | Run-to-run "short-frame class" and the evening dropout shift | A, B | no | panel read-only | open: panel read-only |
| G-SIG-8 | Rate lever `cfg[0x99]` (passes in noisy frames) | A | no | flash | open: needs flash |
| G-SIG-9 | How often `0x068a` runs per frame | A, B | — | static | resolved (static) |
| G-SIG-10 | Origin of the per-session common-mode level c | A, B | no | panel read-only | open: panel read-only |
| G-TRK-1 | Origin of the (0,0) candidates; why column 7 still snaps | A, B | — | static; captures or flash to confirm | resolved (static); link to the snaps [I] |
| G-TRK-2 | Mechanism of the false lift-offs at node corners | A, B | no | panel read-only, then flash | open: panel read-only (cause); no threshold rise before a dropout [C, batch F] |
| G-TRK-3 | Slot record layout, birth and release rules; matching of `trk_cost` / `trk_assign` | A, B | — | static, emulation | resolved (static, emulation) |
| G-TRK-4 | Event codes, pressure byte, gesture codes of the report | A, B | — | static | resolved (static) |
| G-TRK-5 | Behaviour not yet measured: two fingers, palm, water, soak, slow corner/edge crossings | A, B | no | panel read-only | partly resolved (measured): two fingers, palm, reset with a finger down (batch F, one run); rest open: panel read-only |
| G-TRK-6 | Decoupling the marking threshold from the centroid threshold (both `cfg[0x01]`) | A | no | flash (code) | open: needs flash |
| G-TRK-7 | Exact region walk and accumulation of the centroid `0xa344` | B | — | static, emulation | resolved (static, emulation) |
| G-TRK-8 | Cause of the X ripple inside a column: centroid inclusion threshold or the hand | A, B | no | panel read-only, then flash | partly resolved (measured, stylus): reported staircase [C], made in the firmware's position step [I], threshold [I]; finger reports open: panel read-only |
| G-I2C-1 | What the `0xD1xx` modes 1-5, A, B, C do | A, B | — | static | resolved (static) |
| G-I2C-2 | Mode-6 raw/diff/baseline stream protocol | A, B | — | static | resolved (static) |
| G-I2C-3 | Which RAM counter `0xD040` serves | A, B | — | static | resolved (static) |
| G-I2C-4 | Why `info` read `d204 = 01 00 00 00` on the `cfg[0xb4]` = 170 image | A, B | no | flash (the 170 image) | open: needs flash |
| G-I2C-5 | I²C slave peripheral `0x40002000` register map | B | B (rest) | static, datasheet | resolved (static) for the used registers |
| G-I2C-6 | Where data bytes written after `0xD1xx`, `0xD1F0`, `0xD220` end up | A, B | no | static, datasheet | resolved (static) for RAM |
| G-I2C-7 | Host-visible status bytes `0xD046`, `0xD04C` and the dead flag of `0xD104` | none | no | static | resolved (static) |
| G-I2C-8 | Whether the vendor driver uses proximity (`0xD04B`) | none | no | static (vendor kernel) | open: static |
| G-I2C-9 | What the I²C slave peripheral does between two events (clock stretching, ACK/NACK, status codes other than 1/5/9, the `0x40002004` command bits, the answer deadline) | A, B | no (B only for a handler of another design) | datasheet, bus capture | open: needs datasheet |
| G-PWR-1 | Deep sleep and wake: wake pin, resume path, watchdog in sleep | A, B | no | panel read-only | resolved (measured) for resume and watchdog; IRQ2 mask and current open |
| G-CFG-1 | Meaning of the ROM-only configuration bytes | A, B | — | static | resolved (static) for live readers |
| G-CFG-2 | Tables `0x1804`, `0x1824`, `0x1836`, `0x1848`, `0x1924` | A, B | — | static | resolved (static) |
| G-CFG-3 | Safe ranges beyond one panel and one finger | A, B | no | panel + flash | open: needs flash |
| G-HW-1 | No CST226SE datasheet or AFE description | B | yes | Hynitron | open: needs datasheet |
| G-HW-2 | SWD access | B | no | hardware | open: needs datasheet |
| G-OPS-1 | Flash write count on the development chip (log 86 vs 88) | — | no | bookkeeping | open |
| G-OPS-2 | How a modified image is shipped and checked on every panel | — | — | decision | decision |
| G-DOC-1..16 | Contradictions between existing documents | — | — | static | resolved (static) |

IDs `FW-01` to `FW-18` used in the first drafts of `touch-firmware.md` and `touch-firmware-reference.md` map as
follows: FW-01 G-BOOT-4, FW-02 G-MEM-1, FW-03 G-TIME-3, FW-04 G-TIME-1 (confirmation) and G-TIME-2, FW-05
G-TIME-4, FW-06 G-PWR-1, FW-07 G-AFE-3, FW-08 G-AFE-1, FW-09 G-BOOT-2, FW-10 G-BOOT-3 and G-BOOT-6, FW-11 G-BOOT-1,
FW-12 G-MEM-3, FW-13 G-I2C-7, FW-14 G-I2C-7, FW-15 G-I2C-1, FW-16 G-MEM-2, FW-17 G-TIME-3, FW-18 G-BOOT-7.

## Boot, image and update (G-BOOT)

### G-BOOT-1 Where is the boot loader, how large is the ROM?
- **Route / blocks:** A and B; not blocking (the host-side protocol is known and proven).
- **Evidence:** the `0xA0xx` boot loader is not in `0x8000-0xDFFF`: no `0x55` seed, no `0x1DFC`/`0x77F`/`0x1E00`
  constants, no `0xAA`/`0xEE` comparisons, no `0xA0xx` decode (two reviews, `touch-firmware.md` §2 and §10) **[C]** for
  absence. It runs before the application (reset + `A0 01 AA`, `boot-check` passed 2026-11-27) **[C]**. The bytes
  `0x1E00-0x1E30`, read through the `0xD1F0` window on 2026-12-01 **[C, measured 2026-12-01, PR #45]**, hold the word `0x200009fc`,
  the word `0x00000055` and from `0x1E08` Thumb code that sums words from `0x55` on through a register block (`str
  r0,[r2,#8]; ldr r4,[r2]; adds r1,r4,r1; adds r0,#4; cmp r0,r3; blo`) and sets a status byte to 1 when the sum
  equals the word at the limit: the boot loader's checksum (`0xA000`, `0xA008`) read through a flash controller
  **[I]**. So the boot loader most likely lives in flash above the application **[I]**; its size and the rest of the
  range **[U]**. Its literal pool (`0x1E38-0x1E40`) is beyond the window.
- **Resolve by:** needs flash. A read window like the ROM-read trampoline (`tools/touchfw/cst-read-trampoline.py`,
  band `0xC000 + page`) widened to the pages `0x1E00-0x7FFF` and `0xE000-0xFFFF`, plus the Cortex-M ROM table
  `0xE00FF000` (part number of the core and debug components).
- **Experiment:** read each 64-byte window twice. Expected: either data (then dump and look for the `0xA0xx`
  decode) or a HardFault, which resets the chip (the counter at `0xD040` restarts; the host sees a timeout).
  A fault per page maps the holes.
- **Risk:** as the ROM read (one flash of a reviewed trampoline, way back flash S or `recover`). Never write data
  bytes to the band (the window is not write-protected, see G-I2C-6).
- **Status:** open: needs flash.

### G-BOOT-2 Does the boot code check the application checksum before starting it?
- **Route / blocks:** A, B; not blocking (images are always built with the right trailer).
- **Evidence:** `0xA008` returns the sum over the flash content, also before any programming (`boot-checksum`,
  2026-11-27: `0xA000 = 01`, `0xA008 = 0x99630e41`) **[C]**. Whether a mismatch with the trailer word `0x1DFC`
  stops the application from starting **[U]**.
- **Resolve by:** needs flash: an image whose trailer word is deliberately wrong. Expected: the application runs
  (no check) or the chip stays in boot mode (`0xA003` answers, `0xD1F4` does not). `cstfw flash` refuses such an
  image today (it compares `0xA008` with the trailer), so it needs a tool change and its own review.
- **Risk:** medium: boot entry precedes the application, so `recover` with the vendor image should work in both
  outcomes, but recovery has never been shown for this case.
- **Status:** open: needs flash. Low priority.

### G-BOOT-3 How long after reset does the boot code accept `A0 01 AA`?
- **Route / blocks:** A, B; was a precondition of stage 1 of the route-A test plan (`touch-firmware.md` §14.7,
  [touch-controller.md, "Flashing an application that is not vendor code"](touch-controller.md#flashing-an-application-that-is-not-vendor-code)); now met.
- **Evidence (read-only session, `docs/touch-readonly-probes.md` §12, issue #7 comments 7309893428 and 7310058972):** no acknowledge of the address until 5.6-6.1 ms after reset
  release; `A0 01 AA` enters boot mode (`0xA003 = 0x55`) from 6.1 ms to 27.9 ms; from 28.1 ms the application
  answers and `0xA003` reads `0xA5` **[C, measured 2026-12-01, PR #45]**. The edges were reproducible within the transfer brackets
  (0.5-0.8 ms) over 29 sweep delays and 3 × 10 edge delays; boot mode was entered 41 times in the session (35 in
  this step). `A0 01 AA` while the application runs gives `0xA5`, no entry **[C, measured 2026-12-01, PR #45]**. The `0xA5` is what the code
  predicts: `0xA001` lies outside every window of `i2c_slave` `0x0d58`, so the index becomes the sentinel `0xffff`
  (`0x0e6c`), the `AA` byte is dropped (`0x0e70-0x0e72`) and a read returns the filler (`0x0d98-0x0d9e`) **[C]**.
  The window ends when the application starts, so it should not depend on the application **[I]** (measured with S only). `cstfw` tries at 12 ms
  and about every 6.5 ms after (three tries inside the window); the vendor's 6-16 ms lies inside too; the porting
  manual's "5-20 ms" is roughly right **[I]**. A second way in without the reset line: `D1 0E` resets the chip
  1.3-2.5 ms after the command and the boot loader accepts `A0 01 AA` 5.8-7.0 ms after it **[C, measured 2026-12-01, PR #45]** (G-TIME-4),
  as long as a running application handles `D1 0E`.
- **Still unproven:** boot entry against an application that faults or reset-loops at start; showing it needs a
  flash of such an image, which is the risk itself, and is not proposed.
- **Status:** resolved (measured).
### G-BOOT-4 Who initialises RAM before the application runs?
- **Route / blocks:** A and B; a route-A application must know which RAM the ROM expects initialised.
- **Evidence (resolved here):** the reset vector `0x0435` leads to `0x0434: bl 0x03ba` → `init 0x01ce`; the Keil
  start-up `__main 0x0054` → `__scatterload 0x005c` → `__rt_entry 0x00dc` is never reached: no branch, call or
  literal in flash or ROM refers to it (`cstre.py xref 0x54 0x5c 0xdc`, `coverage.txt`) **[C]**. The scatter-load
  table `0x1950-0x196f` would copy 16 bytes from `0x1dfc` (the checksum word and three words beyond the end of
  flash) to `0x20000000` and zero `0xae0` bytes from `0x20000010` **[C]**; neither happens. The application
  therefore relies on the explicit stores in `init 0x01ce` (noise variables `0x20000001-0x2000000c`, `0x20000008 =
  1000`, `0x2000005b`, `0x2000005c`, `0x20000055/56`) and on the ROM init veneers `0xdfe8, 0xdfe0, 0xdfd8(60),
  0xdfd0, 0xdfc8, 0xdfc0` **[C]**. Whether the boot ROM clears RAM before the jump **[U]**.
- **Partial evidence (batch F, 2026-12-06, image S, resets with RAM kept only):** after every reset the first
  `0xD000` read has bytes 1-3 `8f 09 42`, bytes 1-3 of the S trailer checksum word (flash `0x1dfc`, LE
  `28 8f 09 42`), and byte 4 equal to byte 4 of the last report before the reset (8 of 8) **[C measurement]**. So
  `0x20000014` survives a reset, and something before the application writes the checksum word at `0x20000010`
  (`report_buf`; byte 0 is rewritten by the application). The scatter table above targets `0x20000000`, not
  `0x20000010`, and is never run, so it does not explain the bytes. Neither the application nor the ROM reads the
  trailer rows for its own use (touch-firmware.md, lines 101-102) **[C]**, so the writer must be boot code outside the
  dumped ROM, taken to be the boot loader **[I]**. Not seen: a power cycle (RAM after power-on) and an image with
  another checksum. The simulator models this as `boot_residue=checksum` (touch-firmware-sim.md).
- **Resolve by:** static for the ROM side (which RAM the six init functions write, G-ROMAPI-2; the ROM init
  functions `0x8e2c` and `0x8e92` initialise only part of the ROM's RAM); needs flash for the boot ROM: a
  trampoline image with a RAM read window over `0x20000000-0x20000aef`, read right after a reset pulse before the
  first frame, compared across a power cycle and a `0xD102` soft reset (zeros = the boot ROM clears RAM; old
  values after `0xD102` = it does not).
- **Risk of ignoring it:** a route-A application must zero or set every RAM byte the ROM reads before writing it
  (G-ROMAPI-2), or call the same init sequence in the same order.
- **Status:** resolved (static) for the application; open: needs flash for the boot ROM.

### G-BOOT-5 Which trailer rows does the boot code or ROM check?
- **Route / blocks:** A, B; not blocking if the trailer is kept byte for byte.
- **Evidence:** no instruction in flash or ROM reads `0x1dd4-0x1dfb` except through the I²C info windows
  (`0x1DE0`/`0x1DC0` bases in `0x0d58`) (`cstre.py xref 0x1dd4 0x1de4 0x1df4`) **[C]**. The boot loader is not in
  the dump, so its checks are **[U]**. `cstfw` refuses an image whose `0xD1F4-0xD207` rows differ from the chip's.
  The meaning of trailer row `0xD200` = `02 03 00 00` (flash `0x1df0`) is **[U]**: no public driver reads it, and
  the other public CST226SE image (`cst226se_fw.h`, project `0x1811`) carries the same four bytes (byte compare by
  the documentation expert, 2026-12-01; image not kept).
- **Resolve by:** needs flash (one image with a changed marker row). Not worth a flash: keep the trailer.
- **Status:** open: needs flash; recommendation: route-A images keep `0x1dd4-0x1dfb` unchanged.

### G-BOOT-6 Meaning of the remaining boot commands
- **Route / blocks:** A, B; not blocking (the vendor sequence works as a whole).
- **Evidence:** `A0 06 00` ("clear update key"), `A0 01 00`, `A0 03 00`, `A0 06 EE` ("exit") are named from the
  vendor driver's log strings or by inference; the vendor ignores the results of `A0 06 00` and `A0 03 00`
  (`local/touchfw-second-reader.md`) **[I]**. Vendor material (firmware expert, URLs in `touch-firmware.md`): `A0 06 00`
  appears only in older drivers, `A0 06 EE` is "exit program", and the CST226SE path has no separate erase command
  (`A0 04 EE` commits the page) **[I]**. Whether any `0xA0xx` read command exists (a memory read would make
  G-BOOT-1 and G-MEM-1 flash-free) **[U]**.
- **Resolve by:** a read of the boot ROM (G-BOOT-1) or a datasheet.
- **Status:** open: needs datasheet.

### G-BOOT-7 Flash endurance and erase granularity
- **Route / blocks:** A, B; affects development practice, not design.
- **Evidence:** 512-byte pages programmed with `A0 04 EE` (the page is replaced, so it is erased somewhere in the sequence **[C]**; that `A0 04 EE` itself does the erase **[I]**); endurance and
  whether partial programming without erase exists **[U]**; the
  development chip has 86 logged programming runs, 88 by the numbering in issue #7 (G-OPS-1).
- **Resolve by:** datasheet. Meanwhile: count every write in `local/touchfw-flash-count.txt`.
- **Status:** open: needs datasheet.

### G-BOOT-8 Can application code program its own flash?
- **Route / blocks:** A, B; not needed for either route.
- **Evidence:** no flash-programming peripheral is identified in the ROM; the unclassified block `0x40000000`
  (G-AFE-3) keeps this from being stated absolutely (every MMIO access in `touch-firmware-reference.md`, "MMIO
  register map") **[I]**. No `0xD1xx` command writes flash (the dispatcher `0x8a28` writes only RAM, `0x40000200`,
  `0x40000000` and AIRCR; `touch-firmware.md` §9.1) **[C]**.
- **Status:** open: needs datasheet.

### G-BOOT-9 Is the ROM the same on every CST226SE?
- **Route / blocks:** A; blocking for shipping a route-A image to panels other than the development panel.
- **Evidence:** one dump, from the development panel (sha256 `d677c79c…eb25`). The application calls ROM
  internals directly (G-ROMAPI-5), so the veneer table is not the whole interface **[C]**. The development panel is
  the only working unit: the first unit has not booted since 2026-11-11 and its touch controller cannot be reached
  until that unit is recovered over UART or MaskROM ([touch-controller.md, "Other units"](touch-controller.md#other-units);
  Jakub, 2026-12-01) **[C]**. Whether other units have the same ROM **[U]**.
- **Resolve by:** a ROM read (the trampoline flash of the 2026-11-30 ROM read, way back to that unit's own image)
  on a second working unit, which does not exist now. Safeguard for route A that needs no second unit: the
  application computes a checksum over `0x8000-0xDFFF` at start (the ROM is readable from code, proven by the ROM
  read) and refuses to scan, leaving the I²C info rows readable, if it differs.
- **Status:** open: needs a second unit.

### G-BOOT-10 Who sets the CPU clock and pin configuration before the application?
- **Route / blocks:** B; blocking (a route-B application must configure or at least know the clock).
- **Evidence (static part settled):** the flash application writes no clock register **[C]**. The complete list of
  MMIO writes is in `touch-firmware-reference.md` ("MMIO register map"; `cstre.py` finds the same set). Among the ROM
  init functions, `0x8f8e` writes `0x40000020` = 0, read-modify-writes `0x40000024`, `0x40000200` and `0x4000103a`,
  and writes `0x40001090` = `0x9f`; `0x8d80` read-modify-writes `0x40000024`, `0x40000028` and the GPIO configuration
  `0x40001001-0x40001005` **[C]**. Which of these sets a clock, a divider or a pin function **[U]**; whether the boot
  code sets the clock before the application starts **[U]**.
- **Resolve by:** datasheet (G-HW-1); G-TIME-3 measures the resulting clock on the panel.
- **Status:** open: needs datasheet (the static part is done: every write is listed).

## Memory (G-MEM)

### G-MEM-1 RAM size and what lies above `0x20000aef`
- **Route / blocks:** A (free RAM for new code), B; blocking B.
- **Evidence:** every statically resolved RAM access of flash and ROM lies in `0x20000000-0x20000aec` (145 distinct
  addresses, line "RAM addresses accessed (resolved statically)" of `coverage.txt` from `cstre.py listing`, round 4)
  **[C]**; the application's zero-init region ends at `0x20000aef`
  (scatter table) **[C]**; physical size **[U]** (at least 2800 bytes). Indexed accesses are not resolved, so
  arrays could reach further **[I]**.
- **Resolve by:** needs flash (a read window into `0x20000af0+`; an unmapped address faults and resets) or a
  datasheet.
- **Status:** open: needs flash.

### G-MEM-2 Stack area and stack depth
- **Route / blocks:** A (new code must fit the stack), B; not blocking for an application that keeps the vendor
  call depth.
- **Evidence:** initial SP `0x2000036c` **[C]**. Resolved data addresses between `0x2000006c` and `0x20000398` do
  not exist (the next data above `0x2000006c` is `0x20000398`) **[C]**, so the stack probably occupies about
  `0x20000070-0x2000036b` (764 bytes) **[I]**. The I²C data sink `0x200000e1` (G-I2C-6) lies inside it. The
  static worst path is 552 bytes (main → detection `0xa344` → `cb_edge` `0x0aa8` 24 → `cb_div` 8 →
  `aeabi_idivmod` `0x1454` 8 on its zero-divisor exit, `push {r0, lr}` at `0x1590`) **[C]** frame sizes; on top IRQ4
  32 + 60 (`0x014a` 8, `0x0d58` 24, `0x8a28` 20, `0xd53c` 8) = 92 and IRQ1 32 (no push): 676 of 764 bytes, 88 bytes
  of margin **[I]** that this is the deepest path (`touch-firmware.md` §12.5). A route-A application that
  keeps the vendor call depth fits; one that adds depth needs the measurement below first.
- **Resolve by:** needs flash for a measured high-water mark: fill the stack area with a pattern at boot, read it
  back through a RAM window after a stress session (five fingers, palm, streaming modes).
- **Status:** open: needs flash (static estimate done).


### G-MEM-3 What is mapped at `0x1E00-0x7FFF` and `0xE000-0xFFFF`
- **Route / blocks:** B; not blocking.
- **Evidence:** nothing in flash or ROM refers to these ranges **[C]** (`coverage.txt`). The first 49 bytes are
  reachable without a flash: the `0xD1F0` window starts at flash `0x1DE0` and the handler allows indexes up to
  `0x50` from the base (`cmp r1,#0x51` at `0x0daa` after the increment), so `0xD210-0xD213` and a long read from
  `0xD1F0` reach `0x1E00-0x1E30`; the `0xD220` window (base `0x1DC0`) reaches `0x1E10` **[C]**.
- **Resolve by:** panel read-only for `0x1E00-0x1E30`: read `0xD210` (4 bytes) and `0xD1F0` with an 81-byte (`0x51`)
  read.
  Data = something is mapped (record it); a HardFault resets the chip (the `0xD040` counter restarts), which is
  also an answer. Risk low (reads only). The rest needs a flash (G-BOOT-1 experiment).
- **Result:** `0xD210` returned `fc 09 00 20` and the 81-byte reads from `0xD1F0` and `0xD220` returned the trailer and
  then `0x1E00-0x1E30` (49 bytes) and `0x1E00-0x1E10`; the counter continued after every read, so nothing faulted
  **[C, measured 2026-12-01, PR #45]**. Content: G-BOOT-1 (boot loader checksum code **[I]**).
- **Status:** resolved (measured) for `0x1E00-0x1E30`; open: needs flash (rest).

## ROM library interface (G-ROMAPI, route A)

### G-ROMAPI-1 Contract of every ROM function the application calls
- **Route / blocks:** A.
- **Evidence:** `touch-firmware.md` §12.2 lists the 22 used veneers and the 7 direct calls with arguments, return
  values, RAM read and written, peripherals and callbacks, and §14 gives the start-up, callbacks and frame loop of a
  replacement application in C **[C]** (firmware expert, round 1; spot-checked against `cstre.py func` for `0x8a28`,
  `0x8e12`, `0xb4b4`, `0xb022`, `0xd49e`).
- **Status:** resolved (static).

### G-ROMAPI-2 RAM owned and required by the ROM
- **Route / blocks:** A.
- **Evidence:** every ROM RAM literal lies in `0x20000370-0x20000aef` **[C]**; blocks and owners in
  `touch-firmware.md` §12.3 and the RAM map of `touch-firmware-reference.md`. The per-address order "read before
  written" is not listed; the rule that covers it is to zero `0x20000370-0x20000aef` before `0x8e2c` **[I]**
  (G-BOOT-4).
- **Status:** resolved (static) for the extent; the zeroing rule is **[I]**, sufficient for route A.

### G-ROMAPI-3 Callback contracts
- **Route / blocks:** A.
- **Evidence:** `touch-firmware.md` §12.1 and §14.4: the five slots `0x20000ab4-0x20000ac4` with signatures and
  their ROM callers, the hook argument of `0xb022`, the null-slot defaults (`0xbd70` row callback, `0xb4d8` AFE
  loader), and the IRQ1/IRQ3/IRQ4 duties **[C]**. The edge callback is now **[C]** as well (§14.4; `0xaaac-0xab48`,
  `0x0aa8-0x0b1c`, `0xa2f6-0xa342`): r0 = the edge-offset byte `cfg[0x5b..0x5e]` loaded unsigned, r1 = axis
  (0 = X, 1 = Y), r2/r3 = peak and inner node, `[sp]` = row, `[sp+4]` = column; the vendor `cb_edge` ignores r0 and
  reads the offset signed itself, while the ROM default `rom_edge_default` `0xa2f6` adds it unsigned, so negative
  offsets (vendor far edges `0xf6` = −10) break with an empty slot: a replacement must supply its own callback. The
  divide callbacks return quotient 0 and remainder = dividend for a zero divisor (`0x1588-0x1598`) **[C]**.
  `cstre.py` resolves 32 of the 34 indirect calls through the slots (for example `0xab3e` → `0x0aa8`); the two it
  does not resolve are the row-callback call `0xc27c` in `scan_passes` (the pointer comes through a stack slot; the
  target is `cb_row` `0x0e94` by `0x20000ac0`) and the detection hook `0xaf1a`.
- **Status:** resolved (static).

### G-ROMAPI-4 What the unused veneers do
- **Route / blocks:** A; not blocking.
- **Evidence:** `0xdf18` → `0x8c44` ROM I²C slave engine (cap `0x37`, no `0xD040`, `0xD220` or `0xD10E` handling);
  `0xdf50` → `0x9e9c` complete ROM tracker (calls `0x9742, 0x98ac, 0x9a30, 0x9ad0, 0x9cb4`; the flash tracker
  `0x12e0` replaces it); `0xdf70` → `0xcdf4`, gated by `cfg[0x21]`, reads the masks `0x20000a4c-0x20000a58` and sets
  recalibration flag bit 0 and `0x20000ac9` **[C]**; `0xdf30` and `0xdf78` are veneers to `0x8f4a` and `0xd516`,
  which the application calls directly **[C]** (`touch-firmware.md` §12.2). The purpose of `0xcdf4` **[U]**; it is
  not needed by either route.
- **Status:** resolved (static).

### G-ROMAPI-5 Does the application call ROM internals directly?
- **Status: resolved (static).** Live code calls `0x8a28, 0x8f4a, 0x95a4, 0x98ac, 0x9ad0, 0x9cb4, 0xd516` directly
  **[C]**. `0x8690` and `0x88ce`, listed as direct calls in `touch-firmware.md` §2 (first revision) and in the old
  `touch-rom-read.md`, are called only from `0x0c32` (sites `0x0ca2`, `0x0cc4`, `0x0d3e`), a function with no caller
  and no pointer (dead code) **[C]** (`cstre.py listing`, `coverage.txt`: "ROM addresses called directly from dead
  flash code"). The ROM interface a route-A application inherits from the vendor is therefore 22 veneers plus 7
  internal entries.

### G-ROMAPI-6 ROM code reached by no static path
- **Status: resolved (static).** With every veneer, every call and every pointer followed, two non-zero spans of
  the ROM stay unreached: `0x9f7e-0x9fa1` (a complete function that compares two coordinates with `cfg[0x05]-1`
  and `cfg[0x06]-1`, i.e. an "is edge node" test), `0x8d14-0x8d19` (`rom_pool_pad_8d14`: six `0xff` bytes at the start of the literal pool of `0x8c44`/`0x8a28`; no
  `ldr` or `adr` reaches them, the next word `0x8d1c` is loaded from `0x8958`, `0x895c`, `0x89a0`, `0x8b24`) **[C]**.
  Either dead in this ROM version or called from the boot ROM **[I]**. Not needed for either route. Correction of
  round 2: `0xd556-0xd55d`, listed here before as unreferenced data, is `walk_dir_table`, the step table of the
  centroid's region walk (literal `0xa7d0`, reads `0xa3d2`, `0xa5cc`, `0xa5dc`, `0xa7c2`; `cstre.py xref 0xd556`)
  **[C]**. Until round 4 `symbols.tsv` also named `0xd556` as a code entry, so `cstre.py` decoded the table as
  instructions; it is now a data range, and `coverage.txt` lists `0xd556-0xd55d` among the non-zero ROM spans that
  no code path reaches (data read through a literal), next to `0x8d14-0x8d19`. `0x9f7e` counts as reached there only
  because `symbols.tsv` seeds it (listed under "functions with no live static path").

### G-ROMAPI-7 Helpers that route B must rewrite but that were specified only in part
- **Route / blocks:** B (route A calls them in the ROM, or copies the flash function); blocked a bit-exact
  reimplementation until round 4. Raised by the independent review of round 3 (m-01, m-02, m-03, m-16, m-18).
- **What was missing (round 3 review; each checked with `cstre.py func`):**
  - `convert` `0xb866(wait)`: clears bit 0 of `flags2` `0x20000ab1`, writes 8 to `0x40001084`, sets `0x102` in
    `0x40001080`; with `wait` ≠ 0 it polls `flags2` bit 0 at most 8000 times (`0x7d << 6`, `0xb888-0xb898`) and on
    timeout sets bit 2 (`|= 4`, abort); with `wait` = 0 it waits until bit 0 or mode 6, and in mode 6 aborts
    (`0xb8bc-0xb8d2`) **[C]**. Not in `touch-firmware-algorithms.md` §2.1.
  - `pin_mode` `0xb75a` / `rx_pins_mode` `0xb524`: four modes (`0xb7a2-0xb818`), each setting or clearing a different
    subset of the bytes at `P-1`, `P`, `P+1`, `P+2`; algorithms §2.1 gives modes 0 and 1 for TX only, and the
    reference says "exactly one per pin" **[C]** for the code, the table is missing. Mode 2 of `0xb524` runs every
    frame.
  - `state_reset` `0x8e92` and `slots_init` `0x8e2c`: the write lists in `touch-firmware.md` §12.2 are incomplete
    (for example `0x8f1c` stores 1 to `noise_level` `0x20000ac8`, and `0x8e2c` writes `0xff` to both bytes of each
    `cand_peaks` entry `0x2000090e + 2i`, `0x8e64`) **[C]**.
  - `proximity` (flash `0x09fc`): one-line description only (algorithms §15); inactive unless the host writes
    `0xD04B` **[C]**, so it does not affect the vendor behaviour.
- **Settled (round 4):** the four-mode tables of `0xb75a` / `0xb524` in the reference ("Analog front end", "Pin
  modes"), with the callers of each mode in algorithms §2.1; `convert` with both modes in algorithms §2.1; the
  complete write lists of `state_reset` (`0x8e92-0x8f48`) and `slots_init` (`0x8e3c-0x8e80`) in `touch-firmware.md`
  §12.2; `proximity` as pseudocode in algorithms §15 (`0x09fc-0x0aa6`) **[C]**. The text above records what was
  missing before.
- **Status:** resolved (static).

### G-ROMAPI-8 Pseudocode transcribed and read but not checked by emulation
- **Route / blocks:** B (a reimplementation copies the pseudocode); A for the flash-side functions an application
  writes itself (`publish` `0x0568`; the others listed are ROM).
- **Why it is a gap:** the independent review of round 4 (M-02) ran eight functions whose pseudocode was tagged [C]
  from reading alone and found three wrong (the drift gate on `quiet_frames`, `drop_weak_cands` skipping the entry
  after a removal, `trk_smooth_post` clearing state `0x20` every pass; G-DOC-12 to G-DOC-14). Reading alone is not
  enough for bit-exact pseudocode.
- **Checked (round 6, `tools/touchfw/re/emu/check_signal.py`, `check_detect.py`, `check_cost.py`,
  `check_assign.py`; issue #46, `check_i2c.py`; 0 mismatches, each check fails with its deliberate model error):**
  the 37 functions listed in "Can we write our own firmware today?" **[C]** emulation.
- **Not checked:** `prescan_setup` `0xb6e6`, `main_scan` `0xc2c8`, `scan_passes` `0xc0fc`, `irq3_line_done` `0xcfe4`,
  `afe_idle` `0xb738` (they sequence the AFE through IRQ3: a check needs an AFE stub that raises IRQ3 and returns
  per-row results), `recal` `0xb3d0` with `cal_line_gain` `0xb2bc`, `cal_nodes` `0xb1ac`, `cal_node_sar` `0xb0a0`,
  `cal_line_minmax` `0xb236` (a successive approximation: the stub must answer conversions as a function of the
  programmed codes), `publish` `0x0568` (I²C acknowledge wait and INT), `detect` `0xb022` (its calls are checked;
  the wrapper itself is a few lines), the frame loop `0x02d8`, and the paths that are off in the vendor
  configuration (keys, gestures, secondary scan, mode 6, `cfg[0x22]` ≠ 0, the IIR branch of `ref2_update`).
  Their pseudocode is **[C] read, not emulated**.
- **Found while checking (reported to the owning documents):** `noise_listen` with `cfg[0x10]` = 0 waits for a
  conversion it never started (`0xcd30` branches to the wait at `0xcd98` before the `k == cfg[0x10]` test), so a
  configuration with no listen conversions hangs unless `flags2` bit 0 is still set **[C]**; the listen gain search
  starts from the low byte of `0x4000106e`, not from `cfg[0x67]` directly **[C]**; `noise_classify` lowers
  `0x20000ae5` by the number of noisy columns above their mean when four or more are noisy **[C]**; `ref2_update`
  also copies `cfg[0x04]` halfwords from `0x200008be` to `0x200008e6` in its 30th-frame copy **[C]**.
- **Resolve by:** static: an AFE stub for `unicorn` (IRQ3 on a conversion start, results from a per-node model),
  then the same kind of check; `publish` with a stubbed host that writes `0xAB`.
- **Status:** open: static.

## Timing, clocks and watchdog (G-TIME)

### G-TIME-1 Frame pacing; how 6.8-7.7 ms touched intervals fit a 9-tick period
- **Status: resolved (static); supersedes the config review's reading.**
- **Question:** the config review (PR #24, `touch-config-review-2026-11-29.md` §1.1-1.2) read the idle tick as
  `0xdfd8(60)` × 0.2 ms and concluded from INT intervals of 6.8-7.7 ms that a touched frame fits in 7.6-9.1 ms
  (110-130 Hz); `touch-firmware.md` §7 says a touched frame lasts at least `cfg[0x6b]` = 9 ticks (restart **[I]**).
- **Evidence:**
  - `0x8e12` (veneer `0xdfb8`, the first call of every frame) clears the tick byte `0x20000aa0`, clears the
    watchdog count `0x40000204`, and calls `0xb4b4` with the period byte `0x20000a1e`; `0xb4b4` rewrites the
    control register `0x40000200`, writes `(n << 5) | 0x8000` to `0x4000020a` and clears `0x40000204` **[C]**.
    That this restarts the count (rather than only changing the next reload) is **[I]**: it is what the
    measurements below require.
  - IRQ1 `0x00fa` increments `0x20000aa0` per timer tick; the frame ends in `0x0470`, which waits (`wfi`) until
    `0x20000aa0` ≠ 0 **[C]**. Every frame therefore lasts at least one period counted from its own start.
  - `0xd49e` (veneer `0xdf58`) sets `0x20000a1e` = `cfg[0x6b]` (9) while touched (flag bit 2 of `0x20000ab0` or bit
    7 of `0x20000a60`) and `cfg[0x6a]` (12) after `cfg[0x8c]` (200) quiet frames; at the idle → touched switch it
    also sets `0x20000aa0` = 1 (`0xd4de-0xd4e2`), so that one frame does not wait; the calibration frame itself does
    not wait either (`recal` runs `state_reset` `0x8e92` after `frame_start` cleared the tick, and `0x8f0e` sets it
    to 1), while the first frame after `app_init` does wait, because `frame_start` clears the tick that `app_init`'s
    `state_reset` set (`0x8e1e`) (`touch-firmware.md` §7, `touch-firmware-algorithms.md` §17) **[C]**.
  - `0xdfd8(60)` at `0x0240` in `init` is `0xb4b4(60)`: the period until the first frame restarts the timer, not
    the idle tick **[C]**.
  - INT goes high at `0x0368`, after the scan chain, and low in `0x0568` **[C]**. An INT rising-to-rising interval
    is `max(P, S_k + X_k) − S_k + S_{k+1}` (P period, S time from frame start to `0x0368`, X the rest of the
    frame), which is shorter than P whenever the scan of frame k+1 is shorter than that of frame k **[C]**
    arithmetic. The 6.8-7.7 ms intervals are bare-scan lengths, not frame periods **[I]**.
  - Measurements agree: post-lift free run 9.09 ms (110 frames/s), idle 12.07 ms, ratio 0.7556 ± 0.0007 over 14
    captures, i.e. 9a + c and 12a + c with a ≈ 0.993 ms and c ≈ 0.15 ms (review 3 §1.3); no image ever delivered
    more than 111 reports/s (S127: 106 at rest) **[C]** measured.
- **Post-reset INT pulse:** every reset (and every wake by `D1 06`) is followed, about 0.3 s later, by one INT
  low pulse of 10.2-11.4 ms **[C, measured 2026-12-01, PR #45]**: the frame loop requests a calibration on entry, the first frame sets
  `0x20000065 = 0x55`, runs the calibration and, finding no touch, sends the count-0 release report in its own
  `publish` (`0x05c4`); the next frame's scan clears it (`0x0368`) **[I]** (touch-firmware-algorithms.md section 16). Host tools should ignore INT for 0.5 s after a reset.
- **Consequence:** touched report rate ≤ 1 / (cfg[0x6b] ticks) ≈ 110 Hz; 120 Hz needs `cfg[0x6b]` ≤ 8, which also
  shortens the 24-tick watchdog window (G-TIME-4). The config review's per-row scan model (10 q + 2 q per marked
  row) stays valid as a model of the scan length S.
- **Touched frames in batch F (2026-12-06, `F-view-20261206-1359`, image S, mode 0, one run per item, one person):** a
  touched frame took a median of 14.68 ms per `0xD040` counter step in F03; in the one-frame steps of the F05 and F06
  holds it took 14.1 ms with a light and 19.1 ms with a firm finger, up to 47.6 ms per counted frame; the counter ran
  at 60.7 and 60.2 frames/s while moving in F03 and F11 **[C]** measured. All are above the 9-tick floor of 9.08 ms,
  as the pacing above allows (a frame lasts until its scan ends when the scan is longer than the period); that the
  firm finger's longer frames come from more marked rows (more passes) is **[I]**, not measured per frame. The
  simulator's replay of F04 and F07 gives 11.3 and 13.8 ms against the panel's 14.05 (F05) and 19.12 ms (F06), cause
  not identified (`touch-raw-recording.md`, section 11). The report rate that follows is G-TIME-8.
- **Confirmation (optional, panel read-only):** `touchprobe counter` (PR #24) with every INT edge time-stamped: if every
  INT interval shorter than 9 ms is followed by a longer one so that each `0xD040` step still takes at least
  9 ticks, the restart reading holds; counter steps closer than 9 ticks would refute it.

### G-TIME-2 Timer clock and tick unit
- **Route / blocks:** B (route A takes the period from the configuration); not blocking.
- **Evidence:** 32 timer counts per tick (`n << 5` in `0xb4b4`) **[C]**; a ≈ 0.993 ms per tick from the fit in
  G-TIME-1, i.e. a timer clock of about 32.2 kHz **[I]**.
- **Resolve by:** needs flash for a direct check: `cfg[0x6a]` 12 → 10, no finger: idle period 12.07 → about
  10.08 ms. Cheap and low risk, but only a confirmation.
- **Status:** open: needs flash (confirmation only).

### G-TIME-3 CPU clock; unit of the delay `0xd516`
- **Route / blocks:** B; blocking (every busy-wait and the I²C timing depend on it).
- **Measured (read-only session, `docs/touch-readonly-probes.md` §12, issue #7 comments 7309893428 and 7310058972):** in mode 1 (`D1 0A`) every third frame offers a dump
  and, when the host does not ask for it, waits 100 000 passes of an 8-cycle ROM loop (`0x85e0-0x85e8`) with INT high.
  The INT-high time over 130 offers had a median of 33.069 ms (33.056-40.484), i.e. 800 000 cycles / 33.069 ms =
  **24.19 MHz** at zero wait states **[I]** (the 33.069 ms are **[C, measured 2026-12-01, PR #45]**; with ROM wait states the clock is higher). At that clock `0xd516` is 9.63 µs per unit (`(40)` 0.39 ms,
  `(100)` 0.96 ms, `(5000)` 48 ms); because `0xd516` also runs from ROM, its unit holds even if the ROM has wait
  states, as long as both loops suffer them alike **[I]**. The idle frame period stayed at 12.044 ms after the mode-1
  entry, so the timer is not clocked by whatever the `0x40000000` sequence changes **[C]** measured.
- **New contradiction:** the 23.5 ms ack-wait reading below needs 16 MHz; at 24.19 MHz the 375 000-cycle flash loop
  takes 15.5 ms. Either the INT-high excess of issue #7 is not this loop timing out, or flash has wait states (a
  factor of about 1.5) **[U]**. Whether mode 0 runs at the same clock is open.
- **Earlier evidence:**
  - Neither the flash application nor the dumped ROM writes a clock register that could be identified (G-BOOT-10)
    **[C]** for the flash, **[I]** for the ROM.
  - Host-ack wait `0x0650-0x065c`: `ldrb, cmp, beq, adds, uxth, cmp, blo` = 10 cycles per pass on a Cortex-M0
    with zero wait states, at most 37500 passes (`0x927c`, literal `0x0888`) **[C]** code.
  - Issue #7 second review (2026-11-29): INT-high stretched to 23-24 ms in 2.7 % of frames when `0xD040` was read
    during touched frames ("ack-wait timeout about 23.5 ms") **[C]** measured. If that is this loop timing out:
    375 000 cycles / 23.5 ms ≈ 16 MHz **[I]**.
  - `0xd516(n)`: per unit `movs` + 38 passes of `adds, uxth, cmp, blo` (the last `blo` not taken) + the outer
    `adds, uxth, cmp, blo` = 1 + 226 + 6 = 233 cycles with zero wait states **[C]** code (9.63 µs at 24.19 MHz). The
    PR #24 reading "5000 is probably 5 ms" assumed one pass per unit and is superseded. Whether the 5000-unit noise
    delay explains some of the 45-55 ms report gaps in `docs/performance.md` **[U]**.
- **Resolve by (the rest):** panel read-only, with a finger, no flash:
  1. Palm on the glass (more than 30 of 104 nodes): the palm path sends an empty report and pulses INT with
     `0xd516(100)` (`0x0636`). `touchprobe` level mode timestamps both INT edges; the low time is 100 units.
     Expected 0.96 ms if mode 0 runs at 24.19 MHz.
  2. Finger resting, `touchprobe ... level noack counter200` (`level` and `noack` exist in `touchprobe.c` on main,
     `counter<ms>` only on PR #24): every touched frame runs the ack wait to its
     timeout; INT high → low grows from about 0.7 ms to 375 000 cycles / f (15.5 ms at 24.19 MHz and zero wait
     states; longer with flash wait states).
     `panel-touchprobe.sh` always acknowledges (PR #24 builds `level|poll ack counter`), so this run needs
     `touchprobe` started directly on the panel with the same lock, unbind and rebind steps, or a wrapper option.
  Both together give f and the delay unit; flash wait states show as a ratio different from 233 : 10.
- **Batch F, item 1 (2026-12-06, F13, one run, one person):** three empty palm reports (bytes 0-6 `ab 00 00 00 00 00
  ab`) had INT low (fall to rise) for 5.56, 6.49 and 5.42 ms, against a median of 27.28 ms (p10 15.27, p90 36.51,
  n 271) for pressed reports in the same run **[C]** measured. The tool polls INT and reads the report, the counter
  and the acknowledge inside that time, so 5.4-6.5 ms is an upper bound on the pulse, not the pulse: it cannot
  resolve the expected 0.96 ms and says nothing about the mode-0 clock. Item 1 needs time-stamped INT edges (GPIO
  events) or the no-ack variant; item 2 was not run.
- **Risk:** none beyond the usual unbind (panel lock).
- **Status:** partly resolved (measured): 24.19 MHz in mode 1; mode-0 clock and flash wait states open: panel
  read-only (with a finger, INT edges time-stamped); batch F gave an upper bound only.

### G-TIME-4 What resets the chip when IRQ1 stops feeding?
- **Route / blocks:** B; blocking for the mechanism (route A inherits it).
- **Evidence (code):** IRQ1 writes 0 to `0x40000204` while the tick count is below 24, and stops at ≥ 24 ticks without
  a frame start (`0x0110`) **[C]**. Bit 5 (`0x20`) of `0x40000200` is set by `0x8f8e` and by `0xD109` (`0x8aa4`),
  cleared by the debug and streaming commands (`0x8afe`) and preserved by `0xb4b4` (`ands 0x20`) **[C]**; that it
  enables the watchdog reset is **[I]**. `D1 0E`: the flash handler loads a 1-unit timer period (`0xb4b4(1)`), sets the
  tick byte to 24 and the halt flag `0x2000006c` (`0x0de8-0x0df8`), and writes no AIRCR **[C]**.
- **Measured (read-only session, `docs/touch-readonly-probes.md` §12, issue #7 comments 7309893428 and 7310058972):** after `D1 0E`, `0xD040` still answers 0.6-0.7 ms after the
  command, the first read fails at 5.8 ms, and with the reset line unused the chip is in reset 1.3-2.5 ms after
  the command (boot entry 5.8-7.0 ms after it) **[C, measured 2026-12-01, PR #45]**. So the reset follows one or two timer periods after the
  last feed **[I]**, not "after a long halt" (G-DOC-15). In deep sleep and in the wait for `D1 06` the chip did
  not reset in 35 s (3 s and 30 s asleep, 5 s in the wait) **[C, measured 2026-12-01, PR #45]**: the timer that clocks the watchdog does not
  run between the sleep entry and the reload after `D1 06` **[I]** (G-PWR-1). With `cfg[0xb4]` = 320 the
  `0xD040` counter restarted (issue #7) **[C]** measured, consistent with a watchdog reset after a frame longer than
  24 periods **[I]**.
- **Open:** the exact timeout in timer periods and the mechanism (which block, enable bit): datasheet.
- **Status:** partly resolved (measured): reset 1.3-2.5 ms after `D1 0E`, one or two 1-unit periods after the last feed **[I]**; exact count and mechanism: open: needs datasheet.
### G-TIME-5 What sets the conversion quantum q?
- **Route / blocks:** B; blocking for an independent scan design.
- **Evidence:** touched frames are integer multiples of q = 0.771 ms at `cfg[0xb4]` = 339 (config review §1.2,
  review 3: 0.775) **[C]** measured; q grows non-monotonically when `0x40001086` is detuned (170 → 1.146 ms, 360 →
  1.97 ms, 320 → 3.50 ms comb period, G-TIME-6) **[C]** measured; `cfg[0x66]` does not change q **[C]** measured;
  `cfg[0x64]`, `0x65`, `0x67`, `0x68` were tested only without a finger **[C]**. Static analysis is exhausted: the ROM
  starts each conversion by writing `0x40001080`, waits with `wfi` for IRQ3 and has no timing loop of its own, so
  the length is set by the hardware from the AFE registers (`touch-firmware-algorithms.md` §2.6) **[C]** absence of
  a software timer, **[U]** which register.
- **Resolve by:** needs flash: one of `cfg[0x64]`, `0x65`, `0x67`, `0x68` at a time ±1-2 steps (the existing
  `sweep-01668/01669/0166b/0166c` images) with a finger capture measuring q; or a datasheet.
- **Status:** open: needs flash.

### G-TIME-6 q at `cfg[0xb4]` = 320: 3.53 or 1.76 ms?
- **Status: resolved (static, from the committed captures), 2026-12-01.**
- **Evidence:** the capture `sweep-016b8-320-u16-finger-182754.txt.gz` (PR #24, 139 INT rising-to-rising intervals
  below 200 ms) was refitted with one method, the coherence `|mean(exp(2πi·Δ/q))|` scanned over q = 0.5-4 ms: the
  maximum is at q = 3.50 ms (coherence 0.915) against 0.739 at 1.7585 ms; at 1.75 ms 138 of the 139 intervals are
  odd multiples with an offset of 0.41 ms, i.e. the same comb `3.50 k + 2.16 ms`. The 1.76 ms value of the issue #7
  review is the half-period of that comb; the config review's 3.53 ms is its period **[C]** (data). The control run
  at 360 gives 1.971 ms (coherence 0.904) with both methods. Whether one conversion at 320 lasts 3.5 ms or two
  1.75 ms conversions always come in pairs is **[I]** (at 339 the clusters also prefer even counts).
- **Method:** one-off Python over the capture's `R` lines; reproducible with the capture file and this description.

### G-TIME-7 The 450-1325 ms gap in every capture
- **Evidence:** all 18 captures of series 6/7/H show one gap of 450-1325 ms (review 2 §1.2.7) **[C]** measured.
  Review 3 point 5 (PR #24, `docs/touch-controller-review3-2026-11-29.md`) read `0xD040` every 200 ms through such
  gaps: 22 counts per 200 ms, i.e. 110 frames/s, the no-touch period after a lift; the reported point returns
  35-40 units further along the circle; P's gaps were 751-1066 ms against F's 418-659 ms **[C]** measured. So the
  frame loop runs on and detects no touch: the gap is not a stall, a recalibration or the `0xd516(5000)` delay.
  That the finger really left the glass (rather than the signal dropping below the detection threshold) is **[I]**
  (`touch-controller.md`, "Review 2"). Without a finger, 3 min of idle reads on 2026-12-01 showed no stall of
  400 ms or more **[C, measured 2026-12-01, PR #45]**.
- **Batch F (2026-12-06, `F-view-20261206-1359`, image S, one run per item, one person):**
  - F14, the experiment proposed here: finger at rest for 15 s, then slow circles for 20 s without lifting, mode-5
    dumps every 0.143 s (median; max 0.196 s, so a 0.45 s gap would span about 3 dumps). The largest difference
    stayed at a median of 102 (minimum 42) at rest and 87 (minimum 36) in the circles; 2 single dumps lay at 36, just
    below the 37 floor of the detection threshold, none below 12 **[C]** measured. With the finger kept on the glass
    no gap of 0.45 s or more occurred.
  - F03 and F11 (mode 0, the extended guide): four silent gaps of 1157, 830, 622 and 809 ms. Each holds one event-0
    read and one count-0 read, the counter runs at the idle 109.0-110.6 frames/s inside them, and the point returns
    44-189 units away; two of the four lie 2.5-2.7 s after the guide changes from the ring to the circles **[C]**
    measured.
  - So in F the firmware detected no touch during these gaps. In the one run that kept the finger on the glass
    through the same kind of change the signal did come close to the threshold: the minimum was 36, and about 6 % of
    the circle dumps (1 % of the rest dumps) lay below 47, while the detection threshold (the report's last byte) is
    46 or 47 in nearly all pressed reads; no gap followed. That the F03 and F11 gaps are real lifts is therefore
    **[I]**: mode 0 does not show the signal during them, and one run of one person does not exclude a lost
    detection for another finger or day.
- **Status:** partly resolved (measured): the frame loop runs through the gap (not a stall, no recalibration, not
  the `0xd516(5000)` delay) **[C, review 3 data; idle part 2026-12-01]**; a finger kept on the glass was not lost
  in F14 **[C, one run, one person]**; that the gaps of F03 and F11 and of the older captures are lifts **[I]**. The
  "partly resolved" rests on one mode-15 run in which no gap occurred, while the gaps are a mode-0 tracker question.
  What would settle it: a gap seen in a mode-5 record of a moving finger (signal present = lost detection, no signal
  = lift): open: panel read-only.

### G-TIME-8 Touched report rate in mode 0: about 52 reports/s in batch F against about 80 on series S
- **Route / blocks:** A, B (frame time and the simulator's time model); not blocking.
- **Evidence (batch F, 2026-12-06, `F-view-20261206-1359`, image S, one person):** the extended guide delivered
  51.6 (F03, counter read after every report) and 52.5 reports/s (F11, counter every 200 ms) over the contact
  time, 52.1 and 53.0 while moving; the `0xD040` counter ran at 60.7 and 60.2 frames/s while moving and 54.6 and
  53.5 at rest, so 0.86 and 0.88 of the frames reached the host while moving **[C]** measured. In the holds the
  pressed reads per second of covered time were 52.2-58.1 with a light finger (F05) and 35.4-46.0 with a firm one
  (F06) **[C]** measured. The batch F gap analysis puts series S at 78.7-82 delivered reports/s (local analysis of
  the series S captures, not re-derived here). The touched frame itself takes 14-19 ms per counter step in F
  (G-TIME-1).
- **Open [U]:** why the rate is about 52 now against about 80 then: the host tool's read cadence, a longer touched
  frame in this session (finger pressure, marked rows, G-TIME-1), the SoC load of the guide page on the panel's
  display (used in F, not in S), or the session. The two counter modes of F03 and F11 differ by 0.9 reports/s, so
  reading the counter after every report is not the whole difference **[I]**.
- **Resolve by:** panel read-only: a mode-0 run with and without the counter read in the same slot, and the series
  S guide repeated with the batch F tool.
- **Status:** open: panel read-only.

## Scan engine and peripherals (G-AFE)

### G-AFE-1 Physical meaning of the AFE registers
- **Route / blocks:** B; blocking for an independent design, not for a reimplementation.
- **Evidence:** writes and values are known (`touch-firmware-reference.md` "MMIO register map"; per register as the
  code uses it `touch-firmware-algorithms.md` §2.1-2.2): `0x40001082` control, `0x40001086` =
  `cfg[0xb4]`, `0x40001088`, `0x4000108a`, `0x4000108c` per line, `0x4000106c`, `0x4000106e`, `0x4000103c/3d`,
  the pin-mode groups `0x40001010-0x4000102b` (TX select from table `0x16cc`), the result registers
  `0x40001040-0x40001067` (RX channels) **[C]** (catalogue in `touch-firmware-reference.md`); their physical
  meaning **[U]**. Measured effects per field
  are in `touch-firmware-config.md`. Batch F (F15, 2026-12-06) measured the effect of one step of the per-node
  compensation code (G-SIG-4) on the raw value: 29-40 counts, median about 35, on 12 and 17 unsaturated nodes in
  two runs **[C]** measured; the AFE bytes were the same in every snapshot, so F gives no second AFE setting.
- **Resolve by:** datasheet (G-HW-1). Without one, only one-field flash series with finger captures (q, signal
  amplitude in mode 6, G-I2C-2).
- **Status:** open: needs datasheet.

### G-AFE-2 Complete MMIO map
- **Route / blocks:** B.
- **Evidence:** `touch-firmware-reference.md` "MMIO register map" lists every access with function, direction and
  constant; `cstre.py` (independent propagation) finds the same register set: `0x40000000`, `0x40000020/24/28`,
  `0x40000200/202/204/20a`, `0x40001000-0x40001009`, `0x40001010-0x4000102b` (indexed, from `cfg+0xc8`),
  `0x40001036-0x4000103d`, `0x40001040-0x40001067` (indexed), `0x4000106c/6e`, `0x40001080-0x40001094`,
  `0x40002000-0x40002048`, NVIC `0xe000e100/180/400`, SCB `0xe000ed0c/ed10/ed1c` **[C]**. Meanings: G-AFE-1, G-AFE-3.
- **Status:** resolved (static).

### G-AFE-3 The block at `0x40000000`
- **Route / blocks:** B; blocking (it may hold clock or power control).
- **Evidence:** bit 3 set before deep sleep (`0x048e-0x0496`); the dispatcher writes `0xD0, 0x50, 0x10` to it when
  bit 7 reads set (`0x8b04-0x8b18`) **[C]**; `0x40000020`, `0x40000024` (bits 6/7) and `0x40000028` (high nibble)
  also accessed **[C]**; meaning **[U]**.
- **Resolve by:** datasheet; static only gives the access pattern. A read window onto MMIO is not recommended:
  reading status registers can have side effects.
- **Status:** open: needs datasheet.

### G-AFE-4 Interrupt sources and NVIC set-up
- **Route / blocks:** B.
- **Evidence:** IRQ0 unused (vector spins, never enabled), IRQ1 timer `0x40000200`, IRQ2 GPIO `0x40001000` (enabled
  only inside `0x8f4a`, disabled again through ICER at `0x8f8a`), IRQ3 AFE, IRQ4 I²C; `nvic_init` `0x8fbc` sets the
  priorities through `0x8d44` (NVIC IPR `0xe000e400+` or SCB SHPR) and enables IRQ1, IRQ3, IRQ4 **[C]**
  (`touch-firmware.md` §6, §12.1; `0x8d44` checked with `cstre.py func`).
- **Status:** resolved (static).

### G-AFE-5 Role of the single conversion in `0xb6e6`
- **Evidence:** `0xb6e6` writes `cfg[0x69] | 0x2b` to `0x4000106c` and starts one conversion that `0xcfe4`
  neither reads nor chains, and nothing else reads its result (`touch-firmware-algorithms.md` §2.2) **[C]** absence;
  purpose **[U]** (a settling or wake-up conversion of the front end is the plausible reading **[I]**).
- **Resolve by:** static analysis is exhausted; needs a flash (an instrumented image that copies AFE registers into
  the report window) or a datasheet.
- **Status:** open: needs flash.

### G-AFE-6 Per-line values `0x20000884` → `0x4000108c`
- **Evidence:** `0x20000884` (`line_cal`) is calibrated per row by `0xb2bc` (row minimum ≥ `cfg[0x2a]`, row maximum
  ≤ `cfg16(0xa4) − cfg[0x2b]` = 160 with code 0) and refined by `0xb1ac`; per line it is written to `0x4000108c`
  (`touch-firmware-algorithms.md` §9) **[C]**. `cstre.py` now resolves the `cfg[0x2a]`/`cfg[0x2b]` reads at `0xb334` and
  `0xb38c`.
- **Status:** resolved (static).

### G-AFE-7 Why `cfg[0x9c]` = 1 produced ghost reports
- **Evidence:** `cfg[0x9c]` goes to the high byte of `0x4000108a` and switches `0x40001082` from `0x102` to
  `0x122` **[C]**; with 1, 24 interrupts in 10 s without a finger (series 5) **[C]** measured; why **[U]**.
- **Resolve by:** datasheet. Not worth a flash.
- **Status:** open: needs datasheet.

## Signal path (G-SIG)

### G-SIG-1 Baseline, reference and drift handling
- **Evidence:** `touch-firmware-algorithms.md` §6 (`0xd0ba` difference image, adaptive threshold, row selection,
  parity), §8 (`0xcee8` drift), §9 (`0xb3d0` calibration) as pseudocode with every constant **[C]**; §6 and §8 are
  emulation-checked (`check_signal.py ref_minus_raw`, `baseline_drift`), §9 is read only (G-ROMAPI-8).
- **Correction (round 6, review 4 B-02):** the drift is gated on `quiet_frames` `0x20000a1d` < 5 (`0xcf00: ldrb
  r1,[r5,#0xd]` with r5 = `0x20000a10`; `cmp r1,#5; blo 0xcfe2`), not on `frames_since_reset`: the reference does
  not drift while a touch is detected, in the five frames after the last touched frame, or in a frame in which a
  difference node exceeded 60 (`noise_stat_cm` zeroes `quiet_frames` earlier in the frame) **[C]** (code;
  emulation: the earlier gate gives 1,470 mismatches in 4,000 cases, the corrected one 0). A reimplementation of the
  earlier text would let the baseline drift under a resting finger (G-DOC-12).
- **Measured (batch F, F15, 2026-12-06, finger on T1 through a reset, then lifted; two runs, one person):** the
  calibration at the reset takes the finger into the baseline: the T1 node's compensation code was 11 and 10
  (neighbours 5-8) in the snapshot after the reset, against 7 in the run's end snapshot and in the end snapshots of
  the 9 other record-15 runs **[C]** measured. After the lift the difference image went negative (minimum -54 and
  -57); the mode-5 dumps paused for 0.32 s and were quiet again (every node within 12) 0.64-0.66 s after the lift
  seen in mode 1, with the codes back to 7 **[C]** measured. That the pause is the recalibration of §9 triggered by
  the negative image is **[I]**: it fits the code, but the trigger was not observed inside the chip. One code step
  moved the raw value by 29-40 counts (median about 35) on the nodes whose code changed (G-AFE-1). In the first run
  the T1 node read about 182 raw during the hold, with no finger signal at code 11 **[C]**: a light finger present at
  the reset was not seen at all until it lifted.
- **Status:** resolved (static); the recalibration after a strongly negative image observed on the panel (trigger
  **[I]**).

### G-SIG-2 Touch and release thresholds
- **Evidence:** there is one adaptive detection threshold `0x20000a1a` = min(37/49/61 by noise level, 46) plus half
  the negative nodes, at most 80, and no separate release threshold: a touch ends when its track finds no candidate
  for `cfg[0x2d]` − 1 frames (`touch-firmware-algorithms.md` §6, §12.5; `touch-firmware-config.md` §2.1) **[C]**. `cfg[0x2e]`, `0x30`, `0x31` are read
  only by the disabled secondary scan or the unused `0xcdf4`, `cfg[0x2f]` only feeds the column mask `0x20000a58`,
  which only `0xcdf4` reads (`cstre.py cfg 2e 2f 30 31`: `0xc3ee`, `0xd188`, `0xceaa`, `0xca20`) **[C]**: the deferred
  "series T" (`cfg[0x2f]` 30 → 22) would change nothing.
- **Experiment (the lever that remains):** needs flash: `cfg[0x2d]` 5 → 7 on S (`touch-firmware-algorithms.md` §20
  item 4), the G-TRK-2 experiment.
- **Status:** resolved (static).

### G-SIG-3 What triggers the mains-locked extra pass?
- **Evidence:** the noise listen `0xcb88` (8 short conversions with TX off) feeds `0xb9d0`, which sets the column
  mask `0x20000adc` when a column's smoothed peak-to-peak reaches `cfg[0x11]` (8); in the next frame `0xc0fc` uses
  `cfg[0x99]` = 6 passes instead of 3, i.e. +3 conversions for the finger row and +5 for each further marked row
  (`touch-firmware-algorithms.md` §2.5, §3, §5) **[C]** code; this matches the measured +3 q / +5 q ladder **[C]**
  measured. That the 100 Hz lock is mains picked up by the listen through the finger is **[I]**.
- **Resolve by (optional confirmation):** panel read-only: grounding and battery A/B with `tools/perf/mainslock.py`
  (PR #24). The rate lever is G-SIG-8.
- **Status:** resolved (static); confirmation open: panel read-only.

### G-SIG-4 Contents of `0x200007d0` and `0x2000044c`
- **Evidence:** `0x200007d0` holds per node a 6-bit compensation code (bits 0-5, programmed as `code << 2 | 0xf00`
  into the RX channel register) plus per-frame blob flags (bits 6-7); `0x2000044c` holds the last raw sample of each
  node, the filter history (`touch-firmware-algorithms.md` §0, §4, §7.1-7.2, §9) **[C]**.
- **Status:** resolved (static).

### G-SIG-5 Residual 0-3 q variation of bare frames
- **Was open:** bare frames take 10-13 q (config review §1.2) **[C]** measured; the pass-0 rule (7 even or 6 odd
  rows, parity flipped every frame by `0xd0ba`, plus the forced rows `line_forced` `0x20000a40`) predicted a count
  that alternates frame by frame (`touch-firmware-algorithms.md` §2.3, §6) **[C]** code; that this is the whole
  residual was **[I]**.
- **Evidence (round 5, `touch-firmware-algorithms.md` §2.5, "Bare frames and their 0-3 q residual"):** INT `R → R`
  intervals split into two combs. After a timer-paced frame they lie on `T + k q` (T = 9.08 ms = `cfg[0x6b]` units,
  q = 0.771 ms, phase of `interval − T` within 0.05 ms of 0 modulo q in the `cfg[0x01]` 48-127 captures, k = −2 … +2);
  after an overrun on `B + c q` (phase 0.72-0.75 ms modulo q, 9-12 q). Consecutive timer-paced intervals cancel
  (`k1 + k2 = 0`) in 1,641 of 1,987 pairs (82.6 %, the eight finger captures of A with `cfg[0x01]` 48-127) and
  5,885 of 7,206 (81.7 %, S with `cfg[0x01]` = 127), i.e. the pass-0 count alternates **[C]** measurement.
- **Reproduce:** `python3 -B tools/touchfw/re/rr_combs.py <capture names>` reads the PR #24 captures in
  `tools/perf/captures/touchfw-sweep-2026-11-29/captures/` (from the working tree once merged, otherwise with
  `git show` from `origin/claude/project-thread-3bjdnn`) and prints both combs per capture and the pair statistics;
  the capture names are in the [tools README](../tools/touchfw/re/README.md#bare-frame-combs-rr_combspy). Rerun
  2026-12-01: 1,987 pairs, 82.6 %; 7,206 pairs, 81.7 %.
- **Status:** resolved (static, captures): the residual is the frame-to-frame change of the pass-0 row count (parity
  7/6 and forced rows `0x20000a40`) seen through timer-paced (`T + k q`) or back-to-back (`B + c q`) frame starts;
  `T` = `cfg[0x6b]` is not a multiple of q (`touch-firmware-algorithms.md` §2.5) **[C]** measurement and code,
  **[I]** identification of k with the change of the count.

### G-SIG-6 What `0xD106` does besides setting flag bit 4
- **Evidence (static part settled):** the dispatcher sets bit 4 (`0x10`) of `0x20000ab0` for `0xD106`
  (`0x8a8e-0x8a94`) and does nothing else **[C]**; the only test of bit 4 among the 78 resolved loads of
  `0x20000ab0` is the deep-sleep wait in `0x0470` (`0x04be-0x04c2`, `lsls #27`), which clears it (`0x04b4`) **[C]**.
  Outside deep sleep the command therefore has no effect in code, and the idle-period creep from 11.99 to 14.3 ms
  in 50 s measured after `0xD106` (`d106-*.txt`, PR #24) needs another cause **[U]** (the reset before it, the
  baseline after reset, or the capture itself). The config review's "freezes the baseline tracking" is not
  supported by the code.
- **Measured (read-only session, `docs/touch-readonly-probes.md` §12, issue #7 comments 7309893428 and 7310058972):** three 60 s idle runs after a reset, the middle one with `D1 06`:
  after the first 5 s window (11.19-11.21 ms, the 200-frame 9-unit phase after the reset) the frame period was
  12.019-12.077 ms per 5 s window in all three, no stall of 400 ms or more **[C, measured 2026-12-01, PR #45]**. `D1 06` changes nothing
  while awake; the PR #24 creep had another cause.
- **Status:** resolved (measured).

### G-SIG-7 Run-to-run "short-frame class" and the evening dropout shift
- **Evidence:** the share of touched frames ≤ 13 q is bimodal per run, not per image (review 4 §1.2); image A
  lost 2 of 113 corner visits before 20:20 and 20 of 41 after 21:20 (review 2) **[C]** measured; cause **[U]**
  (baseline at reset, finger contact, mains coupling). The reference does not drift while a touch is reported or
  within five frames after it (G-SIG-1), so a baseline that moves under a resting finger is not a candidate; one
  taken at reset with the finger on the glass is.
- **Batch F (2026-12-06, image S, one person):** the two runs of the same extended guide, 16 min apart in one
  session (F03 at 14:04, F11 at 14:20 UTC), lost 7 and 2 touches (7.38 and 1.87 per minute of contact, 0.127 and
  0.041 per corner crossing) **[C]** measured; the short-frame class was not computed for them. F03 read the counter
  after every report and F11 only every 200 ms, a difference in the tool's read cadence that G-TIME-8 lists among the
  possible causes of the report-rate difference, so 7 against 2 is not a drift between the runs of one guide. The
  cause of the spread is not examined (G-TRK-2).
- **Resolve by:** panel read-only: repeated runs of one image across a reset and across the day, with
  `mainslock.py` (PR #24).
- **Status:** open: panel read-only.

### G-SIG-8 Rate lever `cfg[0x99]` (passes in noisy frames)
- **Route / blocks:** A (tuning); not blocking.
- **Evidence:** `cfg[0x99]` = 6 passes when the listen flags noise, `cfg[0x99] >> 1` (at least 2) otherwise
  (`touch-firmware-algorithms.md` §2.3) **[C]**; never changed on the panel.
- **Experiment:** needs flash: `cfg[0x99]` 6 → 4 on S, config only; expected +2-6 % rate in noisy frames, unchanged
  in quiet ones, slightly more noise in noisy frames; six interleaved runs per arm. Low risk, way back S.
- **Status:** open: needs flash.

### G-SIG-9 How often `0x068a` runs per frame
- **Status: resolved (static), 2026-12-01.** Round 1 of `touch-firmware.md` said two or three times (once from the
  frame loop, again as the hook of detection); the touch-panel expert read once. Settled: the frame loop calls it at
  `0x0356`; `0xb022` passes the hook to `0xae7c`, which calls it (`blx` at `0xaf1a`) only when its mode argument is
  non-zero (`ldr r0,[sp,#0x4c]; cmp r0,#0; beq` at `0xaec8-0xaed0` skips the whole block), and the second, mode-1
  call happens only when `0x20000a5d` ≥ 10 (`0xb062-0xb06e`); `0x20000a5d` is written only by `0x8e92` (0) and the
  off path `0xa23e` (`cfg[0x22]` = 0) **[C]** (checked independently with `cstre.py`; `touch-firmware.md` §5 and
  `touch-firmware-algorithms.md` §7.4 now agree). In the vendor configuration it runs once per frame.

### G-SIG-10 Origin of the per-session common-mode level c
- **Route / blocks:** A, B; not blocking. The vendor signal path works with whatever c is (the reference follows
  slow changes while no touch is detected, G-SIG-1) **[I]**; c matters for the simulator's signal model, for any
  prediction that takes its idle reference from another record, and for an independent front-end design (G-AFE-1).
- **Question:** c is the median residual of an item's mode-1 dumps against the frozen per-node model (offset plus
  about 35.9 counts per compensation code; signal v6 definition, `touch-raw-recording.md`). What sets it per session?
- **Evidence:**
  - Sessions without a person on the glass (P-1241, P-1604, U, I2-I5, batch C, the F rehearsal of 2026-12-06
    00:29-00:46 UTC): c between -2.30 and +4.88, the top in the batch C heat segment; outside that segment at most
    +2.87 **[C]** measured. In their 39 items c does not follow the hour (Pearson +0.04) or the uptime (-0.11)
    **[C]**.
  - Batch F with a person (2026-12-06 14:06-14:33 UTC, uptime 35,013-36,635 s): c rose from +7.61 in the first item
    to +16.37 in the last, +4.78 per 1000 s (se 0.68) **[C]** measured. The residual map after the common level has
    a spatial standard deviation of 1.77-4.17 counts against at most 1.25 in every earlier item, and correlates
    0.59-0.85 with the batch C load fingerprint **[C]**. F differs from the earlier sessions in several ways at once
    (a person, the guide pages on the panel's own display, an uptime more than twice any earlier one, the
    afternoon); the data do not separate them.
  - Batch C, by its frozen rules: temperature as a prompt, returning step (D-T) not supported (drift-corrected step
    +4.53 under the load, back by only 1.34 at the probe the rule reads); backlight (D-D) not supported (0.26 and 0.16
    against the 0.5 needed); boot or power history (D-B) not measured; a warm reboot and a 15 s power cut did not set
    c to a fixed value **[C]** measured.
  - A delayed-temperature fit on the 24 batch C items, made after the data: delay about 420 s, +0.567 counts per °C,
    rms 0.40, from one heat test **[I]**. F has no temperature record; at that slope F's rise of 8.8 counts would need
    a delayed rise of about 15 °C (arithmetic on the fit, not a measurement).
- **Open [U]:** whether c follows the delayed temperature in ordinary operation, the person or the panel's display
  load, or something in the boot history.
- **Resolve by:** panel read-only, no flash: the unattended no-person afternoon control at the F time of day and
  uptime (U-A), and U-A2, the same items with the guide pages on the display and no finger, as the control for the
  display content; a several-hour common-mode logger with temperature, load, backlight and supply samples, and the
  heat test with a long tail (the next-slot plan in `touch-raw-recording.md`); then, only if c stays low without a
  person, a short session with one.
- **Status:** open: panel read-only.

## Detection and tracking (G-TRK)

### G-TRK-1 Origin of the (0,0) candidates; why column 7 still snaps
- **Evidence:** the centroid `0xa344` accumulates only nodes with `d ≥ cfg[0x01]` (`0xa854`); a peak between the
  detection threshold and `cfg[0x01]` gives Σd = 0, the divide helper returns 0 (`0x1588-0x1598`), and the candidate
  lands at about (30, 18), the half-cell offset plus the linearity table; on column 7 or row 12 the edge callback
  moves x to about 23-53, mostly outside the S hook's 32-unit box (`touch-firmware-algorithms.md` §11,
  `touch-firmware-config.md` §5.2-5.3) **[C]** arithmetic, **[I, strong]** the link to the measured snaps. So
  `cfg[0x01]` is both the row-marking and the centroid threshold. The D127 diagnostic image of review 4 is not
  needed to explain the snaps. This rests on the accumulation threshold (`0xa854`) and the coordinate step
  (`0xaab6-0xabae`), which are **[C]**; the complete walk and accumulation are transcribed in algorithms §11 (G-TRK-7).
- **Data to check it against:** the S capture at `cfg[0x01]` = 127 (`sweep-snap-P-01-127-finger-003451.txt.gz`,
  PR #24) has 15 single-touch steps from x ≥ 461 toward the corner (longer than 40 units, x and y both falling), all
  landing at x = 283-308 (one-off scan of its
  `D` lines, 2026-12-01) **[C]** data. The host sees the smoothed output (§13 of the algorithms document), not the
  candidate, so these positions confirm the zero-sum candidate's x only after the smoothing is inverted.
- **Resolve by (optional confirmation):** static on that capture: run the `smooth` model of
  `touch-firmware-algorithms.md` §13 forward from each step's previous position and check that a candidate at
  x ≈ 23-53, y ≈ 18 reproduces the landing points; otherwise panel with a flash (`cfg[0x01]` = 127 on S, column-7
  snaps should come from candidates at x ≈ 23-53).
- **Status:** resolved (static); link to the snaps [I]. The fix needs code: G-TRK-6.

### G-TRK-2 Mechanism of the false lift-offs at node corners
- **Evidence:** a single touch is silent on its first and second missed frames (`state = 0x20` at `0x1114`, which
  the search loop of the same pass clears again, `0x11b2`), is reported as pressed at the extrapolated position on
  the third (`hold == 2`, `0x10c2-0x110c`, which skips the `0x20` store), and with event 0 on the fourth, in which it
  dies; the count-0 release report follows two frames later (`idle_frames == 6`) (`touch-firmware-algorithms.md`
  §12.5, §16; the round-5 text kept `0x20` across frames and had three silent frames, G-DOC-14) **[C]** code paths,
  emulation (`check_signal.py tracker`), **[I]** that this is the mechanism of the measured lifts;
  72-100 % of dropouts sit where four nodes meet (review 2, review 4) **[C]** measured. Whether the dropout frame has
  no candidate (signal below the detection threshold) or a rejected match **[U]**.
- **Resolve by:** first panel read-only: log the four diagnostic bytes after the points (`diag_tail` `0x8690`); with
  `cfg[0x22]` = 0 bytes 1-3 are always 0 (`0xd3e2-0xd3e6`, `0xd48c-0xd490`) and the last one is the detection
  threshold `0x20000a1a`; see whether it rises before dropouts (`touch-firmware-algorithms.md` §20 item 3). Then
  needs flash: `cfg[0x2d]` 5 → 7 on S (expected fewer host-visible lifts, real lifts two frames later), six
  interleaved runs per arm (§20 item 4).
- **Batch F (2026-12-06, `F-view-20261206-1359`, image S, mode 0, one person; F03 and F11, the same extended guide):**
  - Rate and place: 7 and 2 dropouts (7.38 and 1.87 per minute of contact, 0.127 and 0.041 per corner crossing),
    all while moving, none at rest; 8 of 9 at a four-node corner (midpoint within 15 units of a column and 9 of a
    row boundary, a box chosen on F), 9 of 9 within 15 units of a column boundary; 35-130 ms long **[C]** measured.
    F03 read the counter after every report and F11 only every 200 ms (G-TIME-8 names this difference as a possible
    cause of the rate difference), so the 7 against 2 is not a drift between the two runs.
  - The first step above, done: the detection threshold (the report's last byte) in the 3 reports before every
    dropout was 46 or 47, its bulk value (46 or 47 in 2796 of 2945 pressed reads of F03) **[C]** measured. It does
    not rise before a dropout as far as the reports show; the frames of the dropout itself send no report, so their
    threshold is not seen.
  - The reported amplitude of the last 3 reports before a corner dropout did not fall by 25 % or more (against the
    frozen rule's 300 ms reference) in any of the 5 dropouts it could score (changes -0.24 to +0.01; P-F3-7, a frozen
    prediction of the signal-loss reading: a miss) **[C]** measured. This is a miss of that hypothesis in its proxy
    form only: it rules out a falling reported amplitude in the frames before, not a loss of signal in the missed
    frames.
  - The lift path of the code holds (event-0 read 1 frame after a pressed read 3 frames after the one before, 11 of
    11; count-0 read 2 frames after the event-0 read, 4 of 4), and the touch came back 3 to 12 frames after the
    event-0 read (3, 4, 5, 6, 6, 12 over the 6 resolved F03 dropouts), not mostly within 3 **[C]** measured.
  - The holds aimed at corners landed on node centres by their measured centroids, so the corner test of the
    difference image (P-F1-3) was not measured.
  - Not separated: whether the dropout frames have no candidate or a rejected match **[U]**; the draft signal model
    v7 reads them as a rejected candidate whose amplitude holds, a reading fitted on F, in sample **[I]**.
- **Status:** open: panel read-only (the cause: a mode-5 record of corner crossings, or the P-F1-3 holds with the
  aim compensated); the first step done (no threshold rise in the reports before a dropout) **[C, one session]**;
  open: needs flash (lever).

### G-TRK-3 Slot record layout, birth and release rules; matching of `trk_cost` / `trk_assign`
- **Route / blocks:** B (route A calls the ROM functions).
- **Evidence:** slot record, frame step, rule, update and post-pass with every field in
  `touch-firmware-algorithms.md` §12.1-12.5 **[C]**. `trk_cost` `0x9cb4` (§12.2): `k` = number of live slots,
  `s2c[0..k-1]` their indices, a u16 city-block cost matrix with the common motion removed when `k` equals the
  candidate count, no distance gate, return 0, 1 or max(k, n), costs at most 2880 **[C]** (code; emulation,
  `tools/touchfw/re/emu/check_cost.py`, 5,000 cases, 0 mismatches). `trk_assign` `0x9ad0` (§12.2, ties included): a
  greedy pass of mutual best matches (row: first cheapest, strict `<`; column: last cheapest, `<=`) gives a bound,
  then a depth-first search replaces it only by a strictly cheaper complete assignment; `c2s[i]` ≥ `k` or `i` ≥
  `cand_count` becomes `0xff` (`0x9c0a-0x9c28`) **[C]** (code; emulation, `check_assign.py`: the full `c2s` equal to
  the transcription and every result minimal against exhaustive search; 40,000 cases by the touch-panel expert,
  10,000 rerun 2026-12-01 with 5,009 tie-heavy cases, 0 mismatches; changing the row test to `<=` or the search test
  to `<=` gave 539 and 397 mismatches in 2,000 cases). So the gate is the rule `trk_rule` `0x1222` (§12.3). A row
  whose free candidates all cost `0xffff` would make the ROM reuse a stale index; `trk_cost` never produces such
  costs (§12.2). The unused ROM rule `rom_trk_rule` `0x9a30` differs from `0x1222` in three places (§12.3,
  `0x9a30-0x9ace`) **[C]**.
- **Status:** resolved (static, emulation): slot record, frame step, rule, update and post-pass in
  `touch-firmware-algorithms.md` §12.1-12.5; `trk_cost` `0x9cb4` and `trk_assign` `0x9ad0` transcribed in §12.2, ties
  included (greedy mutual best, then the first strictly cheaper assignment in depth-first order), checked by
  emulation (`check_cost.py`, `check_assign.py`: 0 mismatches); `rom_trk_rule` `0x9a30` differs from `0x1222` in three
  places (§12.3).

### G-TRK-4 Event codes, pressure byte and gesture codes of the report
- **Evidence:** event code = slot flags bits 0-1 (3 alive → byte `0x06`, 0 in the death frame); amplitude = `Σd >>
  cfg[0x08]` (`touch-firmware-algorithms.md` §11, §16; `touch-firmware.md` §8.4) **[C]**. Gesture mode is unreachable
  in this firmware: `0x9378` is called only from `0x096c`, which returns while `0x20000a71` is 0 (`0x0972-0x0976`),
  and its only other writers `0x8e2c` and `0x09e4` store 0 (`touch-firmware.md` §9.2, `touch-firmware-algorithms.md`
  §15) **[C]**. The report's last four bytes: bytes 1-3 are always 0 with `cfg[0x22]` = 0, byte 4 is the detection
  threshold (`touch-firmware.md` §8.4) **[C]**. The gesture codes and templates (`0x1836`, `0x1848`, `0x1924`) therefore do not
  matter for either route; their names **[U]**.
- **Status:** resolved (static).

### G-TRK-5 Behaviour not yet measured
- **Evidence:** all measurements are one person's single finger on the development panel (series 1-7, P, S).
  Untested: two fingers (all points logged), palm, wet finger, reset with a finger down, a 10 min idle and rest
  soak, slow corner and edge-row crossings on P/S, the sticky-hold case of the S hook (review 4 §1.3), and any
  second unit (none works today, G-BOOT-9). Also never measured: the physical scale (about 0.16 mm per unit from
  the panel geometry **[I]**; a ruler or caliper on the glass with a logged point settles it). The X ripple inside a
  column is G-TRK-8.
- **Measured in batch F (2026-12-06, `F-view-20261206-1359`, image S, one run each, one person):**
  - Two fingers on T1 and T6 (F12, F13): in mode 5, exactly two peaks in 34 of 40 dumps (three in 2, one in 4), 12-14
    units from the targets, 179 units apart (197 planned); in mode 0, two points in 219 of 223 reads with stable ids
    (the other 4 had one), median 192 units apart **[C]** measured.
  - Flat palm (F12, F13): in mode 5 a median of 31 nodes at 12 or more and 21 at 30 or more, with 2 of 13 rows
    unconverted in every dump, so the dumps do not show the firmware's "more than 30 nodes above 30" palm rule. In
    mode 0 the report went from 1 to 2 to 4 points, then three empty palm reports 2.04 and 1.96 s apart (51 counter
    steps each), and the count-0 release 52 counter steps after the last one; the counter ran at 25.9 frames/s
    during the palm **[C]** measured. That the 51-step spacing is the palm hold-off of the code is **[I]**.
  - Reset with a finger down (F15): the calibration takes the finger into the baseline, and a recalibration follows
    the lift (G-SIG-1) **[C]** measured, trigger **[I]**; in one of two runs a light finger was not seen at all until
    it lifted.
  - Edge rows were crossed in the F03 and F11 guides (reported x 5-470, y 12-469), not as a slow-crossing series.
  - Stylus (S1-S4, rubber and disc, exploratory): see G-TRK-8 and `touch-raw-recording.md`, section 11.
- **Still open:** wet finger, the 10 min idle and rest soak, slow corner and edge-row crossings, the sticky-hold case,
  the physical scale (0.16 mm per unit still assumed), other persons, and any second unit.
- **Resolve by:** panel read-only with `rawtee` (all points, PR #24), protocol in `touch-controller.md` "Measurement
  method".
- **Status:** partly resolved (measured): two fingers, palm and reset with a finger down, one run each, one person;
  the rest open: panel read-only (second unit: open: needs a second unit).

### G-TRK-6 Decoupling the marking threshold from the centroid threshold
- **Route / blocks:** A; not blocking.
- **Evidence:** `cfg[0x01]` is both the row-marking threshold (flash `0x0ec2`, `2 × cfg[0x01]`) and the centroid
  threshold (ROM `0xa854`) **[C]**; raising it for speed produces zero-weight centroids (G-TRK-1).
- **Experiment:** needs flash (code): a private marking threshold in the flash callback `0x0e94`, or a candidate
  filter in the flash tracker that drops candidates at the zero-sum position; static design first, then a reviewed
  flash (`touch-firmware-algorithms.md` §20 item 6).
- **Status:** open: needs flash.

### G-TRK-7 Exact region walk and accumulation of the centroid `0xa344`
- **Route / blocks:** B (candidate positions, the blob flags `0x40`/`0xc0` in `comp_map` `0x200007d0` and the
  large-object count all come from this walk). Route A calls the ROM function.
- **Was open (round 3 review, B-01):** the walk was "summarised, not transcribed" and the accumulation
  `0xa85a-0xaa16` "decoded only in outline" **[I]**.
- **Evidence (round 4):** `touch-firmware-algorithms.md` §11 transcribes `centroid` `0xa344` completely (walk
  `0xa3c6-0xa550`, valley cut `0xa55c-0xa7ae`, single-node box `0xa7ba-0xa828`, accumulation and flags
  `0xa84a-0xaa16`, large object, coordinates and candidate record) and §10 `detect_core` `0xae7c` **[C]**. Checked by
  emulation: the ROM `0xae7c` with `0xa344`, `local_max` `0xad54`, `finger_gate` `0xabf0` and the flash callbacks,
  run in unicorn on the vendor image and `rom.bin`, against a Python transcription: 40,000 random frames without a
  mismatch in candidates, `cand_peaks`, candidate count, every `comp_map` byte, `S[0]` bit 2 and `quiet_frames`;
  deliberate changes to the transcription produce mismatches (touch-panel expert). Rerun from the repository with
  `tools/touchfw/re/emu/check_detect.py 40000` (seed 1): 0 mismatches in 40,000 frames, about 170 s **[C]**
  emulation; a deliberately wrong divide in the model gave 74 mismatches in 300 frames.
- **Status:** resolved (static, emulation).

### G-TRK-8 Cause of the X ripple inside a column
- **Route / blocks:** A, B (position quality); not blocking.
- **Evidence:** the reported X is not linear across a column: a reported speed ripple of about 3:1 at constant finger
  speed and an X residual of 5-6 units folded on the 60-unit column pitch in F and P (issue #7 third review, review
  3 §3) **[C]** measured. The centroid uses only nodes with `d ≥ cfg[0x01]` and per-index linearity offsets, no
  sub-cell correction (`touch-firmware-algorithms.md` §11), so a side column dropping below `cfg[0x01]` would pull
  the position toward the peak column and then let it jump across the boundary **[I]**; the hand is the other
  candidate **[U]**.
- **Resolve by:** first panel read-only: a straightedge drag on S at several speeds, X residual folded on 60 units,
  compared with the per-column signal of the mode-6 stream (G-I2C-2); then, if the threshold is the cause, a flash
  with another `cfg[0x01]` (G-TRK-6 for the coupling with row marking).
- **Batch F (2026-12-06, `F-view-20261206-1359`, image S, one run per tool and mode, one person):** drags along a
  row (path A, x 150-330) behind a dot moving at 125 units/s.
  - Stylus, reported position (S2 rubber, S4 disc, mode 0): a staircase on the column centres 150, 210, 270 and 330
    (S2: dot at 220 → 212, dot at 230 → 268) **[C]** measured. The profile centroid of the raw mode-1 values moves
    almost linearly (S3, disc, mode 15: 222, 236, 252, 269 for dot 220-250) **[C]** measured, but that is another
    run, tip and mode than S2 (rubber, mode 0), not the same stylus in one run. The host-side mode-5 centroids of S1
    and S3 and of the finger drag F09 are already stepped, so the step exists in the firmware's difference image
    before its position step. That the reported ripple is made in the position step and not by the hand is
    therefore **[I]**, not **[C]**.
  - That the step comes from the inclusion threshold `cfg[0x01]` of the centroid is **[I]**: it fits the reading
    above, but the side column's value was not compared with `cfg[0x01]` frame by frame.
  - Finger (F09, mode 5 only; the mode-0 finger drag F10 was dropped from the session): the host-side mode-5
    centroid is also stepped, the raw mode-1 profile less so; the reported position of a finger drag was not
    recorded.
- **Status:** partly resolved (measured, stylus): the reported stylus position is a staircase **[C]**; that the
  ripple is made in the firmware's position step **[I]** (the mode-5 centroids are already stepped), its cause the
  inclusion threshold **[I]**; finger reports: open: panel read-only.

## I²C interface (G-I2C)

### G-I2C-1 What the modes 1-5, A, B and C do
- **Evidence:** `touch-firmware.md` §9.1-9.2: command table from the dispatcher switch (`0x8a42`, 33 cases +
  default) and per mode the frame-loop, report and INT behaviour, including the polled dumps of modes 1, 4, 5
  (`0x86aa`) **[C]**; modes A, B, C take only the generic "mode ≠ 0" paths **[C]**.
- **Status:** resolved (static).

### G-I2C-2 Mode-6 raw/diff/baseline stream protocol
- **Evidence:** `touch-firmware.md` §9.3: entry, per-frame sequence, the host's two-byte requests (`0x12 0x14/15/16`)
  and the stream layouts for `0xAB`, `0xCD`, `0xEF` **[C]** sequence, **[I]** physical meaning. The dispatcher writes
  only RAM and two control registers, so a reset restores normal operation **[C]**.
- **Use:** the cheapest way to read raw and difference data without a flash (panel read-only, driver unbound, reset
  afterwards); see G-TRK-2.
- **Status:** resolved (static).

### G-I2C-3 Which counter `0xD040` serves
- **Evidence:** the frame loop increments `0x2000000c` at `0x02f2`; writing the address `0xD040` makes `0x0d58` copy
  it big-endian with its check bytes into the window (`0x0e08-0x0e32`) **[C]**. A second counter `0x20000068` is
  incremented at the end of every frame in `0x0470` (`0x04ce-0x04d4`) and stored little-endian at
  `0x20000057-0x2000005a` (`0x04d6-0x04e4`), i.e. `0xD047-0xD04A` **[C]**; the vendor driver's "customer id" read of
  `0xD049` (2 bytes) is therefore bits 16-31 of that counter **[C]** (I²C register map in
  [touch-firmware-reference.md](touch-firmware-reference.md#i2c-register-map-application-mode); `touch-firmware.md`
  §8.2-8.3).
- **Status:** resolved (static).

### G-I2C-4 Why `info` read `d204 = 01 00 00 00` on the `cfg[0xb4]` = 170 image
- **Evidence:** the 170 image differs from the vendor image only at `0x16b8-0x16b9` and the checksum
  (`cstre.py diff`) **[C]**, so the trailer was intact; one `info` read returned `01 00 00 00` for `0xD204`
  (`local/touchfw-flash-count.txt`) **[C]**; with 420 the row read normally **[C]**. Cause **[U]** (I²C read during a
  slow scan, ack timing).
- **Resolve by:** panel with the 170 image flashed (the read-only session of 2026-12-01 dropped it, PR #45 §1); only
  worth it if `cfg[0xb4]` is varied again. The race of the window base `0x20000aec` between `i2c_slave` and
  `publish` (`touch-firmware.md` §8.2) is the likely cause **[I]**.
- **Status:** open: needs flash.

### G-I2C-5 I²C slave peripheral register map
- **Route / blocks:** B (a handler of another design only; not one that repeats the vendor's register sequence).
- **Evidence:** `touch-firmware.md` §8.1 and the reference: `0x40002000` (address and enable, from `cfg[0x96] | 0x80`),
  `+2` control (IRQ4 handshake bit 7), `+4` status (masked `0xcf`), `+6` data, `+0x0c`, `+0x48` written by `0x8d80`
  **[C]** use; clock stretching and error handling **[U]** (G-I2C-9).
- **Resolve by:** datasheet for the rest.
- **Status:** resolved (static) for what the code uses; open: needs datasheet for the rest.

### G-I2C-6 Where data bytes after `0xD1xx`, `0xD1F0` and `0xD220` end up
- **Evidence:** the write path stores at `[base + index]` for any base (`0x0e76`) **[C]**; after `0xD1xx` one data
  byte lands at `0x20000010 + 0xd1` = `0x200000e1`, inside the stack area (G-MEM-2), after which the index is the
  sentinel, so a read after `D1 xx dd` returns `0xA5` only; a read after the bare 2-byte command returns one byte
  from `0x200000e1` (stack content, or a data byte stored there earlier), then `0xA5` **[C]**
  (`touch-firmware.md` §8.2, `check_i2c.py`);
  after `0xD1F0`/`0xD220` the base is a flash address **[C]**; what a store to flash does (ignored, or bus fault and
  reset) **[U]**.
- **Rule:** never send data bytes after these registers (nor to the ROM-read band `0xC000`).
- **Resolve by:** datasheet; not worth an experiment.
- **Status:** resolved (static) for RAM; open: needs datasheet for the flash store.

### G-I2C-7 Host-visible status bytes and the dead flag of `0xD104`
- **Evidence:** `init` writes `0x20000056` = 2 and `0x2000005c` = `0xA8` (`0x0228-0x0236`), i.e. `0xD046` and
  `0xD04C`, and nothing in flash or ROM reads them again **[C]**. `init` also writes `0x20000055` (`0xD045`) = 3,
  but that byte is the low byte of the `0xD040` check sum: the first write of the address `0xD040` replaces it
  (`0x0e32` in `i2c_slave` `0x0d58`), so it is not a status byte (round 3 listed it here) **[C]**. No host in use
  reads `0xD046` or `0xD04C` (the
  vendor driver reads `0xD040` and `0xD049`, the mainline driver and `wallview-touch` neither) **[C]**. `0xD104` sets
  bit 5 (`0x20`) of `0x20000ab0` (`0x8a7c-0x8a80`) and no resolved load of `0x20000ab0` tests bit 5 (second reading
  with `cstre.py`, 78 load sites, 2026-12-01) **[C]**; vendor material calls `D104` "Redo_Calibration", which this
  firmware does not implement, and `D047` / `D049` "module id" / "customer id", which here are the second frame
  counter **[I]** names, **[C]** behaviour. Their meaning **[U]**, not needed by either route. Whether a host uses
  `0xD04B` (proximity) is G-I2C-8.
- **Status:** resolved (static).

### G-I2C-8 Whether the vendor driver uses proximity (`0xD04B`)
- **Route / blocks:** none (`proximity` `0x09fc` runs only after a host writes `0xD04B`).
- **Evidence:** the flash `proximity` is specified and emulation-checked (`touch-firmware-algorithms.md` §15,
  `check_signal.py proximity`) **[C]**; nothing on the panel writes `0xD04B` today **[C]**; whether the vendor
  Android driver does **[U]**.
- **Resolve by:** static: the vendor touch driver in the kernel of `extract/boot.img` (symbol recovery as in
  `touch-controller.md`, "Where the firmware is"): look for writes of register `0xD04B` and reads of `0x80`/`0x81`.
- **Status:** open: static.

### G-I2C-9 What the I²C slave peripheral does between two events
- **Route / blocks:** not blocking. B only for a handler of another design (or a polled one), which needs the
  hardware semantics. Route A, on the conditions below: a handler that reproduces the vendor's per-event register
  sequence (`touch-firmware.md` §8.2, C in §14.5) works with the hosts in use as the vendor application does **[I]**.
- **Evidence:** `i2c_slave` `0x0d58` reads `0x40002004` once per interrupt, masks it with `0xcf`, and answers every
  event with exactly one write to `0x40002004`: `0x10` after an address match for a write and after every received
  byte, `0x14` after loading a byte to send, `0` for any other status (`0x0d58-0x0e92`); the polled ROM transmit
  `0x8534` also writes `0x04` and `0` **[C]**. It never distinguishes STOP, repeated start, master NACK or overrun,
  never reads `0x40002006` for a dropped data byte, and for `0xD1xx` it calls the ROM dispatcher before the `0x10`
  of the second address byte; `D102` resets the chip before that write **[C]**. Measured: application-mode
  `A0 01 AA` is acknowledged and `0xA003` then reads `0xA5`; the 2-byte writes `D1 05`, `D1 06`, `D1 09`, `D1 0A`,
  `D1 0E` are acknowledged (`touch-readonly-probes.md` 6.2, 6.7-6.10) **[C]**. Emulation: `check_i2c.py`
  reproduces the sequence (order, width and value of every access) for every event class, 0 mismatches **[C]**.
- **Unknown [U]:** whether the bus is held (clock stretching) from the event until the `0x40002004` write and whether
  that write acknowledges or releases the byte; if it is not held, the deadline from the event to the
  `0x40002006`/`0x40002004` writes; the meaning of the bits of `0x10`, `0x14`, `0x04`, `0`; the status values of
  STOP, repeated start, master NACK after the last read byte, and overrun; whether a byte-request event can come
  for a byte the master does not take (prefetch: then a read without a new address skips a byte); whether
  `0x40002006` is double-buffered; what the registers return in bits 8-15; what the master sees when `D102` resets
  the chip during its write.
- **Conditions for route A** (the timing side, which the access sequence alone does not reproduce): IRQ4 at priority
  `0x40` as set by `nvic_init` `0x8fbc`, preempted only by IRQ1 and IRQ2 at priority 0, whose handlers stay as short
  as the vendor's (`0x00fa`, `0x011a`); no interrupt-masked sections (the vendor has no `cpsid` in flash or ROM,
  the only `cpsie` is `0x8fe0`); a handler path of similar length without loops (vendor `0x0d58-0x0e92`, 316 bytes;
  the 14.5 C as built by clang `-Os`, 356 bytes) **[C]** for the vendor set-up, **[I]** that this suffices.
- **Resolve by:** datasheet; otherwise a logic-analyser capture of SCL/SDA during a long read and a `D1xx` write
  (hardware access, Jakub). A read-only software probe can test the prefetch question: two consecutive 4-byte
  reads of `0xD1F0` without a new address, compared with one 8-byte read (panel lock, no flash); it cannot see
  clock stretching.
- **Status:** open: needs datasheet; not blocking route A on the conditions above.

## Power (G-PWR)

### G-PWR-1 Deep sleep and wake
- **Route / blocks:** A, B; not blocking.
- **Evidence:** `0xD105` sets flag bit 3; `0x0470` then sets `0x40001038` = 1 and bit 3 of `0x40000000`, calls
  `0x8f4a(0)`, which arms GPIO bit 0 in `0x40001006-0x40001009`, sets SLEEPDEEP (`0xe000ed10`), executes `wfi`,
  disarms and disables IRQ2 in the NVIC (`0x8f8a`); `0x0470` then raises INT and waits in a `wfi` loop for flag
  bit 4 (`0xD106`) **[C]**. IRQ1 stays enabled during the sleep, so `0x8f4a` returns on the next timer tick unless
  deep sleep stops the timer; the measurement below shows that no watchdog reset follows, in sleep or in the wait.
  IRQ2 `0x011a` clears the bits `cfg[0x09]` = 2 (bit 1), not bit 0 **[C]**.
- **Measured (read-only session, `docs/touch-readonly-probes.md` §12, issue #7 comments 7309893428 and 7310058972):** the `0xD040` counter froze about three frames after `D1 05`
  (195-196 → 198), stayed frozen through 3 s or 30 s of quiet and 5 s of reads in the wait, and after `D1 06`
  (late or prompt) continued from the frozen value (199-200, then 473-474 three seconds later) **[C, measured 2026-12-01, PR #45]**: clean
  sleep and resume, no watchdog reset in sleep or in the wait (G-TIME-4). After the wake the chip recalibrates and
  sends the post-reset release pulse (G-TIME-1).
- **Still open:** whether the IRQ2 mask `cfg[0x09]` bit 1 against the armed bit 0 matters (another pin, or a latent
  bug) **[U]**; current draw **[U]**.
- **Status:** resolved (measured) for sleep, resume and the watchdog; open: needs datasheet (mask, current).

## Configuration (G-CFG)

### G-CFG-1 Meaning of the ROM-only configuration bytes
- **Route / blocks:** A (tuning), B.
- **Evidence:** every byte of the main table with its readers, value, meaning and measured effect is in
  `touch-firmware-config.md` §2 **[C]** where a reader exists. `cstre.py cfg` (with stack slots, alternatives and
  array walks since round 2) finds readers for 125 of the 200 main-table bytes; the bytes the config document lists
  without a reader (`0x5f`, `0x63`, `0x6c`, `0x6d`, `0x8f`, `0x94`, `0x9d-0x9f`, `0xb8-0xbf`) have none in three
  independent propagations (firmware, touch, `cstre.py`) **[C]** for constant addresses; a read through an index
  into a table that starts below them is not excluded **[I]**.
- **Status:** resolved (static) for the live readers; the remaining bytes are listed as unread.

### G-CFG-2 Tables `0x1804`, `0x1824`, `0x1836`, `0x1848`, `0x1924`
- **Evidence:** `init` stores their addresses in `0x20000a98`, `0x20000a9c`, `0x20000a8c`, `0x20000a90`, `0x20000a94`
  (`0x01d8-0x01ec`) **[C]**; `0x1804`/`0x1824` are per-index linearity offsets of the centroid (`0xaaf4`, `0xaad6`),
  `0x1836`/`0x1848`/`0x1924` are read only by the gesture recogniser (`0x9310`, `0x924e`, `0x9166`), which is
  unreachable (G-TRK-4) (`touch-firmware-config.md` §3.6-3.7) **[C]** readers, **[I]** gesture content.
- **Status:** resolved (static).

### G-CFG-3 Safe ranges beyond one panel and one finger
- **Evidence:** every "safe" value (F, P, S) rests on one finger on one panel, mostly in a ring, with mains
  coupling varying by time of day **[C]**.
- **Resolve by:** G-TRK-5 on the current image; flash only for new values.
- **Status:** open: needs flash.

## Hardware and documentation (G-HW)

### G-HW-1 No CST226SE datasheet or AFE description
- **Evidence:** the CST226SE datasheet V1.01 exists (Chinese, Scribd, behind a paywall); its feature list is reposted publicly (touch-controller.md, "Public vendor sources"); the
  CST3240 application manual and CST340 datasheet describe the protocol, not the front end
  (`touch-controller.md`, sister-chip documents) **[C]**.
- **Resolve by:** Hynitron or a distributor.
- **Status:** open: needs datasheet.

### G-HW-2 SWD access
- **Evidence:** pins unknown; opening the panel needed **[U]**. Would settle G-BOOT-1, G-MEM-1, G-MEM-3 and
  G-TIME-4 without a flash.
- **Status:** open: needs datasheet (hardware).

## Operations (G-OPS)

### G-OPS-1 Flash write count on the development chip
- **Evidence:** `local/touchfw-flash-count.txt` has 86 lines; issue #7 numbers S as write 86 and two flashes of the
  ROM read followed, i.e. 88 **[C]**; two writes are missing from the log.
- **Resolve by:** reconcile the log with issue #7 and the `cstfw-last.log` files.
- **Status:** open.

### G-OPS-2 How a modified image is shipped and checked on every panel
- **Evidence:** the mainline driver never flashes; S runs only on the development panel, the only working unit
  **[C]**; the first unit's controller has not been read and is unreachable until that unit is recovered over UART
  or MaskROM ([touch-controller.md, "Other units"](touch-controller.md#other-units)) **[C]**; what it holds (the vendor
  image by the vendor update rule) **[I]**.
- **Status:** decision (Jakub). Depends on G-BOOT-9 for route A images.

## Contradictions settled in this revision (G-DOC)

| ID | Earlier statement | Settled | Evidence |
|---|---|---|---|
| G-DOC-1 | "The application also calls ROM internals directly: `0x8690, 0x88ce, …`" (`touch-firmware.md` §2, first revision; old `touch-rom-read.md`) | only from the dead function `0x0c32` | G-ROMAPI-5 |
| G-DOC-2 | "Idle is paced by `0xdfd8(60)` at `0x0240`, 60 × 0.2 ms"; "a full touched frame fits in 7.6-9.1 ms" (config review §1.1) | `0xdfd8(60)` is the first period only; every frame restarts the timer with `cfg[0x6a]`/`cfg[0x6b]`; short R→R intervals are scan lengths | G-TIME-1 |
| G-DOC-3 | "`0xd516` unit probably µs, 5000 ≈ 5 ms" (PR #24 noise logic) | 233 cycles per unit: 9.63 µs, ≈ 48 ms at the 24.19 MHz measured in mode 1 | G-TIME-3 |
| G-DOC-4 | "the flash post-pass `0x10d6` calls `0x95a4` with 9" (`touch-firmware.md` §6.4, first revision) | `0x10d6` is the call site inside the post-pass at flash `0x1086` (called from the tracker at `0x13c0`) | `cstre.py xref 0x95a4` |
| G-DOC-5 | "a ROM dead band (`996c`)" (`touch-firmware.md` §6.4, first revision) | `0x996c` is a block inside `0x98ac`, not a function | `cstre.py func 0x996c` |
| G-DOC-6 | "`cfg[0xb4]` = 170 changed the `0xD204` id" (`touch-firmware.md` §10, first revision) | the image's trailer is unchanged; one `info` read returned a wrong row | G-I2C-4 |
| G-DOC-7 | "`0x16c5` (= 60) may be an idle period, try 60 → 50" (round 1 config notes) | it is the high byte of the X scale `cfg[0xc0]` = 15360 (`0x3c00`, 60 units per column) | `touch-firmware-config.md` §2 |
| G-DOC-8 | "`0x068a` runs two or three times per frame" (round 1 `touch-firmware.md`) | once per frame in the vendor configuration | G-SIG-9 |
| G-DOC-9 | "`cfg[0x2e-0x31]` are probably the touch/release thresholds"; series T (`cfg[0x2f]` 30 → 22) proposed (config review §2, review 2) | none is read on the live path; series T would change nothing | G-SIG-2 |
| G-DOC-10 | "the `cfg[0x98]` filter trails the input by two to three frames" (review 2 §2.1, review 3 §1.2.1) | an in-frame filter over the 3 (or 6) conversions of a marked row; unmarked rows are unfiltered | `touch-firmware-algorithms.md` §4, §19 |
| G-DOC-11 | "q at `cfg[0xb4]` = 320 is 1.76 ms" (issue #7 second review) | 3.50 ms comb period; 1.76 ms is its half-period | G-TIME-6 |
| G-DOC-12 | `baseline_drift` gated on `frames_since_reset < 5` (`touch-firmware-algorithms.md` §8, rounds 1-5) | gated on `quiet_frames < 5`: no drift while touched | G-SIG-1; `0xcf00`; `check_signal.py baseline_drift` |
| G-DOC-13 | `drop_weak_cands` removes every candidate below half the mean peak (§10, rounds 1-5) | after a removal the next entry moves into the freed place and is skipped (`0xa22c-0xa232`); the sum is u16 | `check_signal.py drop_weak_cands` |
| G-DOC-14 | a single touch is unreported for three missed frames, `state = 0x20` kept across frames (§12.5, §16, rounds 1-5) | `0x20` is cleared in the same pass (`0x11b2`): silent on missed frames 1-2, reported pressed and extrapolated on 3, event 0 on 4 | G-TRK-2; `check_signal.py tracker` |
| G-DOC-15 | "`D1 0E` halts the frame loop until a slow watchdog resets the chip" (rounds 1-6, PR #45 plan) | the chip resets 1.3-2.5 ms after `D1 0E`, one or two timer periods after the last feed | G-TIME-4 |
| G-DOC-16 | "CPU clock about 16 MHz" (from the 23.5 ms ack-wait excess) | 24.19 MHz in mode 1, derived from a measured loop time [I]; the ack-wait reading conflicts with it | G-TIME-3 |

## Gaps by status

- **Resolved (static):** G-BOOT-4 (application side), G-ROMAPI-1, G-ROMAPI-2 (zeroing rule [I]), G-ROMAPI-3,
  G-ROMAPI-4, G-ROMAPI-5, G-ROMAPI-6, G-ROMAPI-7, G-TRK-3 and G-TRK-7 (with emulation), G-SIG-5 (captures),
  G-TIME-1, G-TIME-6 (captures), G-AFE-2, G-AFE-4, G-AFE-6, G-SIG-1, G-SIG-2, G-SIG-3, G-SIG-4, G-SIG-9, G-TRK-1
  (link to the snaps [I]), G-TRK-4, G-I2C-1, G-I2C-2, G-I2C-3, G-I2C-5 (used registers), G-I2C-6 (RAM), G-I2C-7,
  G-CFG-1 (live readers), G-CFG-2, G-DOC-1 to G-DOC-16. **Resolved (measured):** G-BOOT-3, G-SIG-6, G-TIME-4 (timing), G-PWR-1 (sleep and resume), G-MEM-3 (`0x1E00-0x1E30`), G-TIME-3 (mode-1 clock).
  **Partly resolved (measured) by batch F:** G-TIME-7 (finger on the glass not lost, one run), G-TRK-5 (two fingers,
  palm, reset with a finger down), G-TRK-8 (stylus reports; where the step arises is [I]).
- **Open, can still be settled statically:** G-ROMAPI-8 (emulation of the AFE sequencing, calibration and `publish`),
  G-I2C-8.
- **Open, panel read-only:** G-TIME-7 (a gap seen in mode 5), G-TIME-3 (mode-0 clock, wait states; with a finger),
  G-TIME-8, G-SIG-3 (confirmation), G-SIG-7, G-SIG-10, G-TRK-2 (cause), G-TRK-5 (rest), G-TRK-8 (finger reports).
- **Open, needs a flash:** G-BOOT-1, G-BOOT-2, G-BOOT-4 (boot ROM part), G-BOOT-5, G-MEM-1, G-MEM-2, G-MEM-3 (rest),
  G-TIME-2, G-TIME-5, G-AFE-5, G-SIG-8, G-TRK-2 (lever `cfg[0x2d]`), G-TRK-6, G-CFG-3, G-I2C-4.
- **Open, needs a datasheet or hardware:** G-BOOT-6, G-BOOT-7, G-BOOT-8, G-BOOT-10, G-TIME-4 (mechanism), G-PWR-1
  (IRQ2 mask, current), G-AFE-1,
  G-AFE-3, G-AFE-7, G-I2C-5 (rest), G-I2C-6 (flash store), G-I2C-9, G-HW-1, G-HW-2.
- **Open, needs a second working unit:** G-BOOT-9, G-TRK-5 (second unit).
- **Decision:** G-OPS-2. **Bookkeeping:** G-OPS-1.

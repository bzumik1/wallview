# CST226SE touch firmware: open questions (gap register)

Every open question about the Hynitron CST226SE touch controller firmware, with a stable ID, why it matters for
our own firmware, the evidence so far and how to settle it. The other touch documents cite these IDs instead of
repeating the question. Revision of 2026-12-01; static work only (nothing was sent to a panel for this revision).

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
- **Status.** `resolved (static)` settled from the binaries in this revision, with the evidence;
  `open: static, answer drafted` an answer exists in the owning document and waits for review;
  `resolved (measured)` settled by a recorded on-panel measurement; `open: static` can still be settled from the
  flash image and the ROM dump alone; `open: panel read-only` needs a measurement on the development panel but no
  flash (panel lock, driver unbound, `touchprobe` / `rawtee` / I²C reads); `open: needs flash` needs a modified
  controller image; `open: needs datasheet` needs vendor documentation, a debug probe or silicon work;
  `decision` needs Jakub.
- **Confidence** as everywhere in the touch documents: **[C]** confirmed from instructions or measurement,
  **[I]** inferred, **[U]** unknown or disputed.
- **Experiments that need a flash** follow `touch-controller.md`, "Flashing procedure" (Jakub's approval in the
  thread, `boot-check`, review by the senior embedded reviewer on Fable 5.2, the way back written down) and its
  "Measurement method". Read-only experiments still take the panel lock, because they unbind the driver.
- **Settling a gap:** change its status here with the evidence (address, instruction, capture file), carry the
  fact into the owning document, and run `cstre.py check-docs` and `check-symbols`
  ([README](../tools/touchfw/re/README.md)). New addresses go into `tools/touchfw/re/symbols.tsv`.

## Can we write our own firmware today?

**Route A: yes, as a rebuilt equivalent of the vendor application; not yet as a documented one.** The vendor
flash application is itself a route-A program, and everything it does is visible: its 22 veneer calls and 7
direct ROM calls, the five callback slots it fills, the configuration pointer, its I²C handler, report format
and noise logic. The image format, checksum and update protocol are proven by 86 logged programming runs. What
stands between that and a *documented* route-A application is static work, not missing information: the
contract of each ROM function (G-ROMAPI-1), the RAM the ROM owns (G-ROMAPI-2) and the callback contracts
(G-ROMAPI-3) are drafted in `touch-firmware.md` and wait for review; the RAM state at entry is settled for the
application and open only for the boot code (G-BOOT-4). Two risks remain that no static work removes: the
application only runs on chips with this exact ROM (G-BOOT-9; it can check a ROM fingerprint at start, since the
ROM is readable from code), and anything not mirrored from the vendor (another frame period, another scan
order) has unmeasured noise behaviour.

**Route B: only as a register-for-register reimplementation of the ROM; not as an independent design.** All of
the ROM's peripheral programming is in the dump, so the sequences can be reproduced without understanding them
(G-AFE-2, G-SIG-1, G-ROMAPI-1). What blocks an independent route-B design is the physical meaning of the analog
front end (G-AFE-1), the clock and its configuration (G-TIME-3, G-BOOT-10), the watchdog (G-TIME-4) and the
unclassified block at `0x40000000` (G-AFE-3); no public datasheet covers them (G-HW-1). The size of the job is
the other obstacle: 22 KB of ROM code reached from the application.

Blocking items in one place:

| Route | Blocking, can be settled statically | Blocking, needs panel, flash or datasheet |
|---|---|---|
| A | G-ROMAPI-1, -2, -3, G-I2C-5 (only if the ROM slave engine is used), G-SIG-2 (to tune detection) | G-BOOT-9 (other ROM versions) |
| B | all of A's static items plus G-AFE-2, G-AFE-4, G-AFE-5, G-AFE-6, G-SIG-1, G-SIG-3, G-I2C-5, G-TIME-5 | G-AFE-1, G-AFE-3, G-TIME-3, G-TIME-4, G-BOOT-10, G-MEM-1 |

## Summary

| ID | Question | Route | Blocks | Resolve by | Status |
|---|---|---|---|---|---|
| G-BOOT-1 | Where is the `0xA0xx` boot loader, how large is the ROM? | A, B | no | flash (read window) | open: needs flash |
| G-BOOT-2 | Does the boot code check the application checksum before starting it? | A, B | no | flash | open: needs flash |
| G-BOOT-3 | How long after reset does the boot code accept `A0 01 AA`? | A, B | no | panel | open: panel read-only |
| G-BOOT-4 | Who initialises RAM before the application runs? | A, B | partly | static + flash | resolved (static) for the application; open: needs flash for the boot ROM |
| G-BOOT-5 | Which trailer rows does the boot code or ROM check? | A, B | no | static + flash | open: needs flash |
| G-BOOT-6 | Meaning of `A0 06 00`, `A0 06 EE`, `A0 01 00`, `A0 03 00` | A, B | no | datasheet / boot ROM read | open: needs datasheet |
| G-BOOT-7 | Flash endurance and erase granularity | A, B | no | datasheet | open: needs datasheet |
| G-BOOT-8 | Can application code program its own flash? | A, B | no | datasheet | open: needs datasheet |
| G-BOOT-9 | Is the ROM the same on every CST226SE (reference panel, other batches)? | A | yes | flash on another unit | decision |
| G-BOOT-10 | Who sets the CPU clock and pin configuration before the application? | B | yes | static + flash | open: static |
| G-MEM-1 | RAM size and what lies above `0x20000aef` | A, B | B | flash (probe window) / datasheet | open: needs flash |
| G-MEM-2 | Stack area and stack depth | A, B | A | static estimate, flash for the high-water mark | open: needs flash |
| G-MEM-3 | What is mapped at `0x1E00-0x7FFF` and `0xE000-0xFFFF` | B | no | panel read-only for `0x1E00-0x1E30`, flash for the rest | open: panel read-only |
| G-ROMAPI-1 | Contract of every ROM function the application calls | A | yes | static | open: static, answer drafted |
| G-ROMAPI-2 | RAM owned and required by the ROM | A | yes | static | open: static, answer drafted |
| G-ROMAPI-3 | Callback contracts (five slots, `0x068b`, ROM-internal `0xbd70`) | A | yes | static | open: static, answer drafted |
| G-ROMAPI-4 | What the unused veneers `0xdf18`, `0xdf50`, `0xdf70` do | A | no | static | open: static, answer drafted |
| G-ROMAPI-5 | Does the application call ROM internals directly? | A | — | static | resolved (static) |
| G-ROMAPI-6 | ROM code reached by no static path | A | no | static | resolved (static) |
| G-TIME-1 | Frame pacing; how 6.8-7.7 ms touched intervals fit a 9-tick period | A, B | — | static | resolved (static); timer restart [I] |
| G-TIME-2 | Timer clock and tick unit | B | no | panel / flash | open: needs flash (confirmation) |
| G-TIME-3 | CPU clock; unit of the delay `0xd516` | B | yes | panel read-only | open: panel read-only |
| G-TIME-4 | What resets the chip when IRQ1 stops feeding, after how long, also in deep sleep? | B | yes | panel read-only, datasheet | open: panel read-only |
| G-TIME-5 | What sets the conversion quantum q | B | yes | static + flash | open: static |
| G-TIME-6 | q at `cfg[0xb4]` = 320: 3.53 or 1.76 ms? | A, B | no | captures | open: static |
| G-TIME-7 | The 450-1325 ms gap in every capture | A, B | no | panel read-only | open: panel read-only |
| G-AFE-1 | Physical meaning of the AFE registers | B | yes | datasheet / flash series | open: needs datasheet |
| G-AFE-2 | Complete MMIO map | B | yes | static | open: static |
| G-AFE-3 | The block at `0x40000000` | B | yes | datasheet | open: needs datasheet |
| G-AFE-4 | Interrupt sources and NVIC set-up | B | yes | static | open: static, answer drafted |
| G-AFE-5 | Role of the single conversion in `0xb6e6` | B | yes | static | open: static |
| G-AFE-6 | Per-line values `0x20000884` → `0x4000108c` | B | yes | static | open: static |
| G-AFE-7 | Why `cfg[0x9c]` = 1 produced ghost reports | A, B | no | datasheet / flash | open: needs datasheet |
| G-SIG-1 | Baseline, reference and drift handling in `0xd0ba`, `0xcee8`, `0xb3d0` | A, B | B | static | open: static |
| G-SIG-2 | Touch and release thresholds | A, B | A (tuning), B | static, then flash | open: static |
| G-SIG-3 | What triggers the mains-locked extra pass | A, B | B | static + panel read-only | open: static |
| G-SIG-4 | Contents of `0x200007d0`, `0x2000044c` | A, B | B | static | open: static |
| G-SIG-5 | Residual 0-3 q variation of bare frames | B | no | static + captures | open: static |
| G-SIG-6 | What `0xD106` does besides setting flag bit 4 | A | no | static | open: static |
| G-SIG-7 | Run-to-run "short-frame class" and the evening dropout shift | A, B | no | panel read-only | open: panel read-only |
| G-TRK-1 | Origin of the (0,0) candidates; why column 7 still snaps | A, B | no | static + flash (D127) | open: static |
| G-TRK-2 | Mechanism of the false lift-offs at node corners | A, B | no | static + panel | open: static |
| G-TRK-3 | Slot record layout, birth and release rules | A, B | B | static | open: static |
| G-TRK-4 | Event codes, pressure byte, gesture codes of the report | A, B | B | static | open: static |
| G-TRK-5 | Behaviour not yet measured: two fingers, palm, water, soak, slow corner/edge crossings | A, B | no | panel read-only | open: panel read-only |
| G-I2C-1 | What the `0xD1xx` modes 1-5, A, B, C do | A, B | no | static, then panel read-only | open: static, answer drafted |
| G-I2C-2 | Mode-6 raw/diff/baseline stream protocol | A, B | no | static, then panel read-only | open: static, answer drafted |
| G-I2C-3 | Which RAM counter `0xD040` serves | A, B | no | static | open: static, answer drafted |
| G-I2C-4 | Why `info` read `d204 = 01 00 00 00` on the `cfg[0xb4]` = 170 image | A, B | no | panel | open: panel read-only |
| G-I2C-5 | I²C slave peripheral `0x40002000` register map | B (A if the ROM engine is used) | yes | static + datasheet | open: static, answer drafted |
| G-I2C-6 | Where data bytes written after `0xD1xx`, `0xD1F0`, `0xD220` end up | A, B | no | static | open: static, answer drafted |
| G-I2C-7 | Host-visible status bytes `0xD045`, `0xD046`, `0xD04C` and the dead flag of `0xD104` | none | no | static (vendor driver, second reader) | open: static |
| G-PWR-1 | Deep sleep and wake: wake pin, resume path, watchdog in sleep | A, B | no | panel read-only | open: panel read-only |
| G-CFG-1 | Meaning of the ROM-only configuration bytes | A, B | A (tuning) | static, then flash | open: static |
| G-CFG-2 | Tables `0x1804`, `0x1824`, `0x1836`, `0x1848`, `0x1924` | A, B | B | static | open: static |
| G-CFG-3 | Safe ranges beyond one panel and one finger | A, B | no | panel + flash | open: needs flash |
| G-HW-1 | No CST226SE datasheet or AFE description | B | yes | Hynitron | open: needs datasheet |
| G-HW-2 | SWD access | B | no | hardware | open: needs datasheet |
| G-OPS-1 | Flash write count on the development chip (log 86 vs 88) | — | no | bookkeeping | open |
| G-OPS-2 | How a modified image is shipped and checked on every panel | — | — | decision | decision |
| G-DOC-1..6 | Contradictions between existing documents | — | — | static | resolved (static) |

IDs `FW-01` to `FW-18` used in the first drafts of `touch-firmware.md` and `touch-firmware-reference.md` map as
follows: FW-01 G-BOOT-4, FW-02 G-MEM-1, FW-03 G-TIME-3, FW-04 G-TIME-1 (confirmation) and G-TIME-2, FW-05
G-TIME-4, FW-06 G-PWR-1, FW-07 G-AFE-3, FW-08 G-AFE-1, FW-09 G-BOOT-2, FW-10 G-BOOT-3 and G-BOOT-6, FW-11 G-BOOT-1,
FW-12 G-MEM-3, FW-13 G-I2C-7, FW-14 G-I2C-7, FW-15 G-I2C-1, FW-16 G-MEM-2, FW-17 G-TIME-3, FW-18 G-BOOT-7.

## Boot, image and update (G-BOOT)

### G-BOOT-1 Where is the boot loader, how large is the ROM?
- **Route / blocks:** A and B; not blocking (the host-side protocol is known and proven).
- **Evidence:** the `0xA0xx` boot loader is not in `0x8000-0xDFFF`: no `0x55` seed, no `0x1DFC`/`0x77F`/`0x1E00`
  constants, no `0xAA`/`0xEE` comparisons, no `0xA0xx` decode (two reviews, `touch-firmware.md` §9) **[C]** for
  absence. It runs before the application (reset + `A0 01 AA`, `boot-check` passed 2026-11-27) **[C]**. Its
  location (below `0x8000`, above `0xE000`, or a separate boot ROM) **[U]**.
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
- **Route / blocks:** A, B; not blocking.
- **Evidence:** the vendor driver writes `A0 01 AA` 10-20 ms after releasing reset and retries for about 200 ms;
  mainline CST3xx uses 7-11 ms; `cstfw boot-check` with the vendor timing succeeded every time **[C]**.
- **Resolve by:** panel read-only (no erase, no programming): `boot-check` with a configurable delay after
  reset (1, 5, 10, 20, 50, 100, 200 ms). Expected: `0xA003 = 0x55` up to some delay, then the application
  answers instead. The same session can try `A0 01 AA` without a reset pulse (does boot mode need the reset?).
  Needs a `cstfw` option and its review.
- **Risk:** low (as `boot-check`).
- **Status:** open: panel read-only.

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
- **Resolve by:** needs flash (one image with a changed marker row). Not worth a flash: keep the trailer.
- **Status:** open: needs flash; recommendation: route-A images keep `0x1dd4-0x1dfb` unchanged.

### G-BOOT-6 Meaning of the remaining boot commands
- **Route / blocks:** A, B; not blocking (the vendor sequence works as a whole).
- **Evidence:** `A0 06 00` ("clear update key"), `A0 01 00`, `A0 03 00`, `A0 06 EE` ("exit") are named from the
  vendor driver's log strings or by inference; the vendor ignores the results of `A0 06 00` and `A0 03 00`
  (`local/touchfw-second-reader.md`) **[I]**. Whether any `0xA0xx` read command exists (a memory read would make
  G-BOOT-1 and G-MEM-1 flash-free) **[U]**.
- **Resolve by:** a read of the boot ROM (G-BOOT-1) or a datasheet.
- **Status:** open: needs datasheet.

### G-BOOT-7 Flash endurance and erase granularity
- **Route / blocks:** A, B; affects development practice, not design.
- **Evidence:** 512-byte pages programmed with `A0 04 EE` (erase + program, always both) **[C]**; endurance and
  whether partial programming without erase exists **[U]**; the
  development chip has 86 logged programming runs, 88 by the numbering in issue #7 (G-OPS-1).
- **Resolve by:** datasheet. Meanwhile: count every write in `local/touchfw-flash-count.txt`.
- **Status:** open: needs datasheet.

### G-BOOT-8 Can application code program its own flash?
- **Route / blocks:** A, B; not needed for either route.
- **Evidence:** no flash-programming peripheral is identified in the ROM; the unclassified block `0x40000000`
  (G-AFE-3) keeps this from being stated absolutely (`touch-firmware.md` §9) **[I]**. No `0xD1xx` command writes
  flash (the dispatcher `0x8a28` writes only RAM, `0x40000200`, `0x40000000` and AIRCR) **[C]**.
- **Status:** open: needs datasheet.

### G-BOOT-9 Is the ROM the same on every CST226SE?
- **Route / blocks:** A; blocking for shipping a route-A image to panels other than the development panel.
- **Evidence:** one dump, from the development panel (sha256 `d677c79c…eb25`). The application calls ROM
  internals directly (G-ROMAPI-5), so the veneer table is not the whole interface **[C]**. Whether other units
  have the same ROM **[U]**.
- **Resolve by:** a ROM read on the reference panel (needs a flash there; the reference panel stays untouched
  unless Jakub decides otherwise). Cheaper safeguard for route A: the application computes a checksum over
  `0x8000-0xDFFF` at start (the ROM is readable from code, proven by the ROM read) and refuses to scan, leaving
  the I²C info rows readable, if it differs.
- **Status:** decision (Jakub).

### G-BOOT-10 Who sets the CPU clock and pin configuration before the application?
- **Route / blocks:** B; blocking (a route-B application must configure or at least know the clock).
- **Evidence:** the flash application writes no clock register **[C]** (`cstre.py` MMIO list: `0x40000000`,
  `0x40000020/24/28`, timer `0x40000200-0x4000020a`, GPIO `0x40001000-0x40001009`, AFE `0x40001036-0x40001094`,
  I²C `0x40002000-0x40002048`, NVIC `0xe000e180`, SCB `0xe000ed0c/ed10`). Among the ROM init functions, `0x8f8e`
  writes `0x40000020` = 0, read-modify-writes `0x40000024`, `0x40000200` and `0x4000103a`, and writes
  `0x40001090` = `0x9f`; `0x8d80` read-modify-writes `0x40000024`, `0x40000028` and the GPIO configuration
  `0x40001001-0x40001005` **[C]**. Which of these sets a clock, a divider or a pin function **[U]**; whether the
  boot code sets the clock before the application starts **[U]**.
- **Resolve by:** static for the complete write list (`cstre.py xref --block 0x30 0x40000000`, `func 0x8f8e`),
  then G-AFE-3 / G-HW-1 for the meaning; G-TIME-3 measures the resulting clock.
- **Status:** open: static.

## Memory (G-MEM)

### G-MEM-1 RAM size and what lies above `0x20000aef`
- **Route / blocks:** A (free RAM for new code), B; blocking B.
- **Evidence:** every statically resolved RAM access of flash and ROM lies in `0x20000000-0x20000aec` (130
  addresses; `cstre.py listing`, `coverage.txt`) **[C]**; the application's zero-init region ends at `0x20000aef`
  (scatter table) **[C]**; physical size **[U]** (at least 2800 bytes). Indexed accesses are not resolved, so
  arrays could reach further **[I]**.
- **Resolve by:** needs flash (a read window into `0x20000af0+`; an unmapped address faults and resets) or a
  datasheet.
- **Status:** open: needs flash.

### G-MEM-2 Stack area and stack depth
- **Route / blocks:** A (new code must fit the stack), B.
- **Evidence:** initial SP `0x2000036c` **[C]**. Resolved data addresses between `0x2000006c` and `0x20000398` do
  not exist (the next data above `0x2000006c` is `0x20000398`) **[C]**, so the stack probably occupies about
  `0x20000070-0x2000036b` (764 bytes) **[I]**. The I²C data sink `0x200000e1` (G-I2C-6) lies inside it. The
  firmware expert's static worst path is 544 bytes (main → detection `0xa344` → divide callback) plus exception
  frames, with callbacks and interrupt nesting partly estimated **[I]** (`touch-firmware-reference.md`).
- **Resolve by:** needs flash for a measured high-water mark: fill the stack area with a pattern at boot, read it
  back through a RAM window after a stress session (five fingers, palm, streaming modes).
- **Status:** open: needs flash (static estimate done).


### G-MEM-3 What is mapped at `0x1E00-0x7FFF` and `0xE000-0xFFFF`
- **Route / blocks:** B; not blocking.
- **Evidence:** nothing in flash or ROM refers to these ranges **[C]** (`coverage.txt`). The first 0x30 bytes are
  reachable without a flash: the `0xD1F0` window starts at flash `0x1DE0` and the handler allows 81 bytes from
  the base (`cmp r1,#0x51` at `0x0daa`), so `0xD210-0xD213` and long reads from `0xD1F0` reach `0x1E00-0x1E30`;
  the `0xD220` window (base `0x1DC0`) reaches `0x1E10` **[C]**.
- **Resolve by:** panel read-only for `0x1E00-0x1E30`: read `0xD210` (4 bytes) and `0xD1F0` with a 0x41-byte read.
  Data = something is mapped (record it); a HardFault resets the chip (the `0xD040` counter restarts), which is
  also an answer. Risk low (reads only). The rest needs a flash (G-BOOT-1 experiment).
- **Status:** open: panel read-only (first 0x30 bytes); open: needs flash (rest).

## ROM library interface (G-ROMAPI, route A)

### G-ROMAPI-1 Contract of every ROM function the application calls
- **Route / blocks:** A; blocking for a documented route-A application.
- **Evidence:** the live interface is the 22 used veneers (map in `touch-firmware.md` §2, every pair checked by
  `cstre.py check-docs`) plus 7 direct calls `0x8a28, 0x8f4a, 0x95a4, 0x98ac, 0x9ad0, 0x9cb4, 0xd516` **[C]**.
  The call order in the frame loop is known (`touch-firmware.md` §4) **[C]**. Arguments, return values, RAM read
  and written, MMIO side effects and run time per function are written down only for some (`0xd49e`, `0x8e12`,
  `0xb4b4`, `0x95a4`, `0x894c`) **[C]** where written.
- **Resolve by:** static: per function, `cstre.py func <addr>` and the `xrefs.tsv` rows of its body (RAM/MMIO with
  read/write and width); arguments from the callers' `r0-r3` set-up.
- **Status:** open: static; an answer is drafted in `touch-firmware.md` / `touch-firmware-reference.md`
  (firmware expert, 2026-12-01); close here after the review round checks it.

### G-ROMAPI-2 RAM owned and required by the ROM
- **Route / blocks:** A; blocking.
- **Evidence:** 59 of the 130 statically resolved RAM addresses are accessed by the ROM only, among them `0x20000884`, `0x2000094c`,
  `0x20000a16-0x20000a8a`, `0x20000aa8-0x20000aac`, `0x20000ac8-0x20000ae6` (`xrefs.tsv`) **[C]**; the shared state
  struct `0x20000ab0` (application view `0x20000a90`) **[C]**. Which of them the ROM initialises itself (init
  veneers) and which it expects zero **[U]** (G-BOOT-4).
- **Resolve by:** static: for each ROM-only address, the first write on the init path versus the first read on
  the frame path.
- **Status:** open: static; an answer is drafted in `touch-firmware.md` / `touch-firmware-reference.md`
  (firmware expert, 2026-12-01); close here after the review round checks it.

### G-ROMAPI-3 Callback contracts
- **Route / blocks:** A; blocking (a route-A application must provide them).
- **Evidence:** slots `0x20000ab4` divide `0x045c`, `0x20000ab8` modulo `0x0464`, `0x20000abc` scale/edge
  `0x0aa8`, `0x20000ac0` row mark `0x0e94`, `0x20000ac4` AFE load `0x0180`, registered in `init` `0x01f2-0x0204`
  **[C]**; `0x068b` passed to `0xb022` **[C]**; ROM-internal pointer `0xbd71` stored by `0xc0fc` **[C]**. Resolved
  indirect calls from the ROM: `0xab3e` (centroid) → `0x0aa8`; `0x849c` (stream mode 6) and `0xb3f0`
  (recalibration) → `0x0180` **[C]**. The row-mark callback's arguments (`r0` 8 u16 samples, `r1` row, `r2` u64
  mask) are known from the config review **[C]**; the others' arguments, return values and permitted side
  effects are not written down. A null `0x20000ac4` makes the ROM use its own AFE loader `0xb4d8` (different
  values, `touch-firmware.md` §5) **[C]**.
- **Resolve by:** static.
- **Status:** open: static; an answer is drafted in `touch-firmware.md` / `touch-firmware-reference.md`
  (firmware expert, 2026-12-01); close here after the review round checks it.

### G-ROMAPI-4 What the unused veneers do
- **Route / blocks:** A; not blocking, but could save flash.
- **Evidence:** unused by this application: `0xdf18` → `0x8c44` (ROM I²C slave engine, calls `0x8a28`; cap
  `0x37`, no `0xD040`, `0xD220` or `0xD10E` handling), `0xdf50` → `0x9e9c` (a complete ROM tracker: calls `0x9742,
  0x98ac, 0x9a30, 0x9ad0, 0x9cb4`), `0xdf70` → `0xcdf4` (gated by `cfg[0x21]`, reads the masks
  `0x20000a4c-0x20000a58`, sets recalibration flag bit 0 and `0x20000ac9`; purpose **[U]**) **[C]**; `0xdf30` and `0xdf78` are veneers to `0x8f4a` and `0xd516`, which the application calls directly
  **[C]**. A route-A application could use the ROM tracker instead of the flash tracker `0x12e0` **[I]**.
- **Resolve by:** static.
- **Status:** open: static; an answer is drafted in `touch-firmware.md` / `touch-firmware-reference.md`
  (firmware expert, 2026-12-01); close here after the review round checks it.

### G-ROMAPI-5 Does the application call ROM internals directly?
- **Status: resolved (static).** Live code calls `0x8a28, 0x8f4a, 0x95a4, 0x98ac, 0x9ad0, 0x9cb4, 0xd516` directly
  **[C]**. `0x8690` and `0x88ce`, listed as direct calls in `touch-firmware.md` §2 and in the old
  `touch-rom-read.md`, are called only from `0x0c32` (sites `0x0ca2`, `0x0cc4`, `0x0d3e`), a function with no caller
  and no pointer (dead code) **[C]** (`cstre.py listing`, `coverage.txt`: "ROM addresses called directly from dead
  flash code"). The ROM interface a route-A application inherits from the vendor is therefore 22 veneers plus 7
  internal entries.

### G-ROMAPI-6 ROM code reached by no static path
- **Status: resolved (static).** With every veneer, every call and every pointer followed, three non-zero spans of
  the ROM stay unreached: `0x9f7e-0x9fa1` (a complete function that compares two coordinates with `cfg[0x05]-1`
  and `cfg[0x06]-1`, i.e. an "is edge node" test), `0x8d14-0x8d19` (six bytes after two `pop {…, pc}`), and
  `0xd556-0xd55d` (eight data bytes after the switch helper) **[C]**. Either dead in this ROM version or called
  from the boot ROM **[I]**. Not needed for either route.

## Timing, clocks and watchdog (G-TIME)

### G-TIME-1 Frame pacing; how 6.8-7.7 ms touched intervals fit a 9-tick period
- **Status: resolved (static); supersedes the config review's reading.**
- **Question:** the config review (PR #24, `touch-config-review-2026-11-29.md` §1.1-1.2) read the idle tick as
  `0xdfd8(60)` × 0.2 ms and concluded from INT intervals of 6.8-7.7 ms that a touched frame fits in 7.6-9.1 ms
  (110-130 Hz); `touch-firmware.md` §4 says a touched frame lasts at least `cfg[0x6b]` = 9 ticks.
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
    also sets `0x20000aa0` = 1, so that one frame does not wait **[C]**.
  - `0xdfd8(60)` at `0x0240` in `init` is `0xb4b4(60)`: the period until the first frame restarts the timer, not
    the idle tick **[C]**.
  - INT goes high at `0x0368`, after the scan chain, and low in `0x0568` **[C]**. An INT rising-to-rising interval
    is `max(P, S_k + X_k) − S_k + S_{k+1}` (P period, S time from frame start to `0x0368`, X the rest of the
    frame), which is shorter than P whenever the scan of frame k+1 is shorter than that of frame k **[C]**
    arithmetic. The 6.8-7.7 ms intervals are bare-scan lengths, not frame periods **[I]**.
  - Measurements agree: post-lift free run 9.09 ms (110 frames/s), idle 12.07 ms, ratio 0.7556 ± 0.0007 over 14
    captures, i.e. 9a + c and 12a + c with a ≈ 0.993 ms and c ≈ 0.15 ms (review 3 §1.3); no image ever delivered
    more than 111 reports/s (S127: 106 at rest) **[C]** measured.
- **Consequence:** touched report rate ≤ 1 / (cfg[0x6b] ticks) ≈ 110 Hz; 120 Hz needs `cfg[0x6b]` ≤ 8, which also
  shortens the 24-tick watchdog window (G-TIME-4). The config review's per-row scan model (10 q + 2 q per marked
  row) stays valid as a model of the scan length S.
- **Confirmation (optional, panel read-only):** `touchprobe counter` with every INT edge time-stamped: if every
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
- **Evidence:**
  - Neither the flash application nor the dumped ROM writes a clock register that could be identified (G-BOOT-10)
    **[C]** for the flash, **[I]** for the ROM.
  - Host-ack wait `0x0650-0x065c`: `ldrb, cmp, beq, adds, uxth, cmp, blo` = 10 cycles per pass on a Cortex-M0
    with zero wait states, at most 37500 passes (`0x927c`, literal `0x0888`) **[C]** code.
  - Issue #7 second review (2026-11-29): INT-high stretched to 23-24 ms in 2.7 % of frames when `0xD040` was read
    during touched frames ("ack-wait timeout about 23.5 ms") **[C]** measured. If that is this loop timing out:
    375 000 cycles / 23.5 ms ≈ 16 MHz **[I]**.
  - `0xd516(n)`: per unit `movs` + 38 passes of `adds, uxth, cmp, blo` (the last `blo` not taken) + the outer
    `adds, uxth, cmp, blo` = 1 + 226 + 6 = 233 cycles with zero wait states **[C]** code; at 16 MHz 14.6 µs per
    unit **[I]**, so `0xd516(40)` ≈ 0.6 ms, `0xd516(100)` ≈ 1.5 ms, `0xd516(5000)` ≈ 73 ms (50 ms at 24 MHz). The PR #24
    reading "5000 is probably 5 ms" assumed one pass per unit and is superseded. Whether the 5000-unit noise
    delay explains some of the 45-55 ms report gaps in `docs/performance.md` **[U]**.
- **Resolve by:** panel read-only, two captures, no flash:
  1. Palm on the glass (more than 30 of 104 nodes): the palm path sends an empty report and pulses INT with
     `0xd516(100)` (`0x0636`). `touchprobe` level mode timestamps both INT edges; the low time is 100 units.
     Expected about 1.5 ms if the clock is 16 MHz.
  2. Finger resting, `touchprobe ... level noack counter200`: every touched frame runs the ack wait to its
     timeout; INT high → low grows from about 0.7 ms to 375 000 cycles / f (about 23 ms at 16 MHz).
  Both together give f and the delay unit; flash wait states show as a ratio different from 235 : 10.
- **Risk:** none beyond the usual unbind (panel lock).
- **Status:** open: panel read-only.

### G-TIME-4 What resets the chip when IRQ1 stops feeding?
- **Route / blocks:** B; blocking (route A inherits the mechanism).
- **Evidence:** IRQ1 writes 0 to `0x40000204` while the tick count is below 24, and stops at ≥ 24 ticks without a
  frame start (`0x0110`) **[C]**; a reset follows (the `0xD040` counter restarts, e.g. `cfg[0xb4]` = 320) **[C]**
  measured.
  Bit 5 (`0x20`) of `0x40000200` is set by `0xD109` (`0x8aa4`), cleared by the debug and streaming commands
  (`0x8afe`) and preserved by `0xb4b4` (`ands 0x20`) **[C]**; that it enables the watchdog reset is **[I]**. How
  many ticks after the last feed the reset comes **[U]**.
- **Resolve by:** panel read-only for the timing: send `0xD10E` (the flash arms the watchdog with `0xb4b4(1)`) and
  time the `0xD040` counter restart; send `0xD105`, wait 2 s, read `0xD040` (a restarted counter = the watchdog
  runs in deep sleep). Risk low to medium (state change; a reset pulse recovers). The mechanism itself needs a
  datasheet.
- **Status:** open: panel read-only (timing); open: needs datasheet (mechanism).

### G-TIME-5 What sets the conversion quantum q?
- **Route / blocks:** B; blocking for an independent scan design.
- **Evidence:** touched frames are integer multiples of q = 0.771 ms at `cfg[0xb4]` = 339 (config review §1.2,
  review 3: 0.775) **[C]** measured; q grows non-monotonically when `0x40001086` is detuned (170 → 1.146 ms, 360 →
  1.975 ms) **[C]** measured; `cfg[0x66]` does not change q **[C]** measured; `cfg[0x64]`, `0x65`, `0x67`, `0x68` were
  tested only without a finger and are untested for q **[C]**.
- **Resolve by:** static first (which ROM code waits on a conversion: `0xc0fc` / `0xcfe4` and their `wfi` and
  status bits), then flash: one of `cfg[0x64]`, `0x65`, `0x67`, `0x68` at a time ±1-2 steps with a finger capture
  measuring q.
- **Status:** open: static.

### G-TIME-6 q at `cfg[0xb4]` = 320: 3.53 or 1.76 ms?
- **Evidence:** config review §1.5: 3.53 ms; issue #7 second review: 1.7585 ms (5.49 µs per count model). One of
  the two fits is wrong **[U]**.
- **Resolve by:** static on the committed captures of series 2 (`tools/perf/captures/touchfw-sweep-2026-11-29/`,
  PR #24): fit the R→R histogram with both quanta. Not a firmware question; needed only for the `cfg[0xb4]` model.
- **Status:** open: static (captures).

### G-TIME-7 The 450-1325 ms gap in every capture
- **Evidence:** all 18 captures of series 6/7/H show one gap of 450-1325 ms (review 2 §1.2.7) **[C]** measured;
  cause **[U]** (candidates: recalibration `0xb3d0`, a `0xd516(5000)` call (73 ms, G-TIME-3, too short alone),
  the host).
- **Resolve by:** panel read-only: `touchprobe counter200` with `0xD040` reads every 20 ms through such a gap;
  frames still counting means the gap is in reporting, not in the frame loop.
- **Status:** open: panel read-only.

## Scan engine and peripherals (G-AFE)

### G-AFE-1 Physical meaning of the AFE registers
- **Route / blocks:** B; blocking for an independent design, not for a reimplementation.
- **Evidence:** writes and values are known (`touch-firmware.md` §5): `0x40001082` control, `0x40001086` =
  `cfg[0xb4]`, `0x40001088`, `0x4000108a`, `0x4000108c` per line, `0x4000106c`, `0x4000106e`, `0x4000103c/3d`,
  the pin-mode groups `0x40001010-0x4000102b` (TX select from table `0x16cc`), the result registers
  `0x40001040-0x40001067` (RX channels) **[C]** (catalogue in `touch-firmware-reference.md`); their physical
  meaning **[U]**. Measured effects per field
  are in `touch-firmware-config.md`.
- **Resolve by:** datasheet (G-HW-1). Without one, only one-field flash series with finger captures (q, signal
  amplitude in mode 6, G-I2C-2).
- **Status:** open: needs datasheet.

### G-AFE-2 Complete MMIO map
- **Route / blocks:** B; blocking.
- **Evidence:** resolved statically by `cstre.py`: `0x40000000`, `0x40000020/24/28`, `0x40000200/202/204/20a`,
  `0x40001000-0x40001009`, `0x40001036/38/3a/3c/3d`, `0x4000106c/6e`, `0x40001080-0x40001094`,
  `0x40002000/02/04/06/0c/48`, `0xe000e180`, `0xe000ed0c`, `0xe000ed10` **[C]**. Indexed accesses (TX select
  `0x40001011…`, RX `0x40001040…`) are known from the tables, not from the propagation.
- **Resolve by:** static: one row per register with every writer and reader in `touch-firmware-reference.md`.
- **Status:** open: static.

### G-AFE-3 The block at `0x40000000`
- **Route / blocks:** B; blocking (it may hold clock or power control).
- **Evidence:** bit 3 set before deep sleep (`0x048e-0x0496`); the dispatcher writes `0xD0, 0x50, 0x10` to it when
  bit 7 reads set (`0x8b04-0x8b18`) **[C]**; `0x40000020`, `0x40000024` (bits 6/7) and `0x40000028` (high nibble)
  also accessed **[C]**; meaning **[U]**.
- **Resolve by:** datasheet; static only gives the access pattern. A read window onto MMIO is not recommended:
  reading status registers can have side effects.
- **Status:** open: needs datasheet.

### G-AFE-4 Interrupt sources and NVIC set-up
- **Route / blocks:** B; blocking.
- **Evidence:** vectors: IRQ0 → `0x00f8` (spins), IRQ1 timer `0x00fa`, IRQ2 GPIO wake `0x011a`, IRQ3 scan
  `0x0136` → `0xcfe4`, IRQ4 I²C `0x014a` → `0x0d58` **[C]**; the only resolved NVIC access is ICER
  `0xe000e180` ← 4 (IRQ2 disabled) in the deep-sleep function `0x8f4a` at `0x8f8a` **[C]**; where ISER, priorities
  and the peripheral interrupt enables are set **[U]** (not through a literal base the propagation resolves).
- **Resolve by:** static.
- **Status:** open: static; an answer is drafted in `touch-firmware.md` / `touch-firmware-reference.md`
  (firmware expert, 2026-12-01); close here after the review round checks it.

### G-AFE-5 Role of the single conversion in `0xb6e6`
- **Evidence:** `0xb6e6` writes `cfg[0x69] | 0x2b` to `0x4000106c` and starts one conversion that `0xcfe4`
  neither reads nor chains (`touch-firmware.md` §5) **[C]**; purpose **[U]**.
- **Resolve by:** static (who reads its result, if anyone).
- **Status:** open: static.

### G-AFE-6 Per-line values `0x20000884` → `0x4000108c`
- **Evidence:** per line, `0x4000108c` is written from the table at `0x20000884` **[C]**; `0x025c` uses
  `8 × 0x20000884[row]` as a reference **[C]**; how the table is computed (calibration in `0xb3d0`?) **[U]**.
- **Resolve by:** static.
- **Status:** open: static.

### G-AFE-7 Why `cfg[0x9c]` = 1 produced ghost reports
- **Evidence:** `cfg[0x9c]` goes to the high byte of `0x4000108a` and switches `0x40001082` from `0x102` to
  `0x122` **[C]**; with 1, 24 interrupts in 10 s without a finger (series 5) **[C]** measured; why **[U]**.
- **Resolve by:** datasheet. Not worth a flash.
- **Status:** open: needs datasheet.

## Signal path (G-SIG)

### G-SIG-1 Baseline, reference and drift handling
- **Route / blocks:** B; route A only for tuning.
- **Evidence:** `0xd0ba` (reference − raw, common mode, threshold adaptation, row selection, parity flip),
  `0xcee8` (drift), `0xb3d0` (recalibration on flag bit 0) are identified **[C]**; their arithmetic is partly
  described (`touch-firmware-algorithms.md`) **[I]** where not.
- **Resolve by:** static.
- **Status:** open: static.

### G-SIG-2 Touch and release thresholds
- **Route / blocks:** A (tuning, false lift-offs), B; contradiction between documents.
- **Evidence:** `touch-firmware.md` §6.1: detect threshold is RAM `0x20000a1a`, seeded from `cfg[0x00]` = 37,
  adaptive, capped 80 **[C]** there. PR #24 ROM notes: `0xd0ba` compares with `2 × cfg[0x00]`, `cfg[0x01]/2`,
  `cfg[0xb2]/2`, `cfg[0x2f]` (30) and signed `cfg[0x59]` (−30) into masks `0x20000a54`/`0x20000a58` (medium-low,
  unverified). Config review: `cfg[0x2e-0x31]` = 40, 30, 60, 100 guessed as touch/release. Static readers
  (`cstre.py cfg 0 2f 59`): `cfg[0x00]` at `0x8f22` (`0x8e92`), `0xb9d8`, `0xd0da` (`0xd0ba`) **[C]**. The release
  rule and any debounce count **[U]**.
- **Resolve by:** static (settle which byte gates release), then the deferred series T (`cfg[0x2f]` 30 → 22,
  review 2) as a flash experiment.
- **Status:** open: static.

### G-SIG-3 What triggers the mains-locked extra pass?
- **Route / blocks:** B; A only through its cost (8-11 % of the rate).
- **Evidence:** in 13-20 % of touched frames the ROM repeats conversions (+3 q first repeat, +5 q further); the
  probability follows the 100 Hz mains phase in every run (extra-pass study, review 3, review 4) **[C]** measured;
  the deciding code and statistic **[U]**; the `0xd516(5000)` branch is excluded (repeat step scales with q)
  **[C]**.
- **Resolve by:** static (the repeat loop in `0xc0fc` / pass count `cfg[0x99]` / the flags `0x0e94` sets), then
  panel read-only: grounding and battery A/B with `tools/perf/mainslock.py` (no flash).
- **Status:** open: static.

### G-SIG-4 Contents of `0x200007d0` and `0x2000044c`
- **Evidence:** read by the flash noise code `0x025c` and `0x04f2`; filled by the ROM **[C]**; meaning **[U]**.
- **Resolve by:** static (`cstre.py xref 0x200007d0 --block 0xd0`; indexed writes may need manual reading).
- **Status:** open: static.

### G-SIG-5 Residual 0-3 q variation of bare frames
- **Evidence:** bare frames take 10-13 q (config review §1.2) **[C]** measured; cause **[U]**.
- **Resolve by:** static (conditional conversions in the scan path), then the captures.
- **Status:** open: static.

### G-SIG-6 What `0xD106` does besides setting flag bit 4
- **Evidence:** the dispatcher sets bit 4 (`0x10`) of `0x20000ab0` for `0xD106` (`0x8a8e-0x8a94`) **[C]**;
  `0x0470` clears it only on the sleep path **[C]**; after `0xD106` without a preceding sleep the idle period crept
  from 11.99 to 14.3 ms in 50 s (`d106-*.txt`, PR #24) **[C]** measured. Which ROM code reads bit 4 outside the
  sleep path **[U]**; the config review's "freezes the baseline tracking" is **[I]**.
- **Resolve by:** static (`cstre.py xref 0x20000ab0` and look for bit-4 tests, `lsls #27`).
- **Status:** open: static. Practical rule until then: do not send `0xD106` except right after a reset.

### G-SIG-7 Run-to-run "short-frame class" and the evening dropout shift
- **Evidence:** the share of touched frames ≤ 13 q is bimodal per run, not per image (review 4 §1.2); image A
  lost 2 of 113 corner visits before 20:20 and 20 of 41 after 21:20 (review 2) **[C]** measured; cause **[U]**
  (baseline at reset, finger contact, mains coupling).
- **Resolve by:** panel read-only: repeated runs of one image across a reset and across the day, with
  `mainslock.py`.
- **Status:** open: panel read-only.

## Detection and tracking (G-TRK)

### G-TRK-1 Origin of the (0,0) candidates; why column 7 still snaps
- **Route / blocks:** A, B; not blocking (only at `cfg[0x01]` ≥ 48).
- **Evidence:** snaps are one frame in which the tracker receives a candidate near (0,0), blended 0.594/0.589
  (config review §1.4) **[C]** measured; the S hook removes them on columns 0-6 and not on column 7 at
  `cfg[0x01]` = 127 (review 4 §1.4) **[C]** measured; H1 (edge candidate outside the 32-unit box) against H2 (another
  ROM path for an edge peak) **[U]**.
- **Resolve by:** static first (`0xa344` centroid with the edge callback `0x0aa8` through `0x20000abc` at `0xab3e`;
  the soft divide `0x1454` returning 0 for a zero divisor), then the D127 diagnostic image of review 4 §2.3.
- **Status:** open: static.

### G-TRK-2 Mechanism of the false lift-offs at node corners
- **Evidence:** 72-100 % of dropouts sit where four nodes meet; shape: 16-34 ms stall, one count-1 status-0 read,
  release report 16-46 ms later (review 2, review 4) **[C]** measured; the persistence counter `slot+0x07` reloads
  to `0x80 + cfg[0x2d]` **[C]**; why the slot is released at a corner **[U]** (G-SIG-2).
- **Resolve by:** static (release path in `0x98ac`), then panel.
- **Status:** open: static.

### G-TRK-3 Slot record layout, birth and release rules
- **Evidence:** slots at `0x2000093e + 36 × slot` (x +14, y +16, velocity +20/+22, counter +7) **[C]**; the other
  fields and the full birth/release rules **[U]**.
- **Resolve by:** static.
- **Status:** open: static.

### G-TRK-4 Event codes, pressure byte and gesture codes of the report
- **Evidence:** 5 bytes per point at `0x20000010` with `(id << 4) | (event << 1)` (`touch-firmware.md` §6.5); the
  vendor driver treats `(b0 >> 1) & 7 == 3` as pressed **[C]**; the full set of event values, the pressure source,
  `cfg[0x27]` X↔Y swap use and the gesture report of `0x9116`/`0x096c` **[U]**.
- **Resolve by:** static.
- **Status:** open: static.

### G-TRK-5 Behaviour not yet measured
- **Evidence:** all measurements are one person's single finger on the development panel (series 1-7, P, S).
  Untested: two fingers (all points logged), palm, wet finger, reset with a finger down, a 10 min idle and rest
  soak, slow corner and edge-row crossings on P/S, the sticky-hold case of the S hook (review 4 §1.3), the
  reference panel.
- **Resolve by:** panel read-only with `rawtee` (all points), protocol in `touch-controller.md` "Measurement method".
- **Status:** open: panel read-only.

## I²C interface (G-I2C)

### G-I2C-1 What the modes 1-5, A, B and C do
- **Evidence:** the dispatcher's switch (`0x8a42`, 33 cases + default) maps `D108` → mode 2, `D10A-D10D` → 1, 3,
  4, 5, `D110-D112` → C, B, A; `D100, D103, D107, D10E, D10F, D113-D118, D11B-D11F` and anything above `D120` fall
  to the default (no change) **[C]** (`cstre.py func 0x8a28`). Modes 1/4/5 are streamed by `0x887a` (veneer
  `0xdf38`) **[I]**; no code compares the mode byte with `0xA`, `0xB` or `0xC`, so those modes only take the
  generic "mode ≠ 0" paths (firmware expert's list of mode readers) **[C]**; what modes 1-5 show **[U]**.
- **Resolve by:** static (the main state machine `0x03ba` handles only modes 0 and 6; the readers of
  `0x20000ab2`), then panel read-only: send each command, watch INT and `0xD040`, return with `0xD109`. Low risk.
- **Status:** open: static; an answer is drafted in `touch-firmware.md` / `touch-firmware-reference.md`
  (firmware expert, 2026-12-01); close here after the review round checks it.

### G-I2C-2 Mode-6 raw/diff/baseline stream protocol
- **Route / blocks:** A, B; not blocking, but the cheapest way to see raw sensor data without a flash.
- **Evidence:** `D119`/`D11A`/`D120` set mode 6 and markers `0xCD`/`0xEF`/`0xAB` in `0x20000a70` **[C]**;
  `0x8452` streams, polling I²C registers `0x1214-0x1216` (`touch-firmware.md` §7) **[I]**; the read protocol **[U]**.
  The dispatcher writes only RAM and two control registers, so a reset restores normal operation **[C]**.
- **Resolve by:** static first, then panel read-only: send `D119`, read the documented window, reset.
- **Risk:** low (RAM state only; chip reset recovers; the `0x40000000` write path of these commands, G-AFE-3, is
  the unknown part).
- **Status:** open: static; an answer is drafted in `touch-firmware.md` / `touch-firmware-reference.md`
  (firmware expert, 2026-12-01); close here after the review round checks it.

### G-I2C-3 Which counter `0xD040` serves
- **Evidence:** the frame loop increments `0x2000000c` at `0x02f2`; `0x0470` increments `0x20000068` and copies it
  big-endian to `0x20000057-0x2000005a` (`0xD047-0xD04A`) **[C]**; `0x0d58` refreshes the counter on a `0xD040`
  read (`0x0e0a` reads `0x2000000c`) **[C]**. Which bytes `0xD040-0xD045` carry and how `0x20000068` differs **[U]**.
- **Resolve by:** static.
- **Status:** open: static; an answer is drafted in `touch-firmware.md` / `touch-firmware-reference.md`
  (firmware expert, 2026-12-01); close here after the review round checks it.

### G-I2C-4 Why `info` read `d204 = 01 00 00 00` on the `cfg[0xb4]` = 170 image
- **Evidence:** the 170 image differs from the vendor image only at `0x16b8-0x16b9` and the checksum
  (`cstre.py diff`) **[C]**, so the trailer was intact; one `info` read returned `01 00 00 00` for `0xD204`
  (`local/touchfw-flash-count.txt`) **[C]**; with 420 the row read normally **[C]**. Cause **[U]** (I²C read during a
  slow scan, ack timing).
- **Resolve by:** panel; only worth it if `cfg[0xb4]` is varied again.
- **Status:** open: panel read-only.

### G-I2C-5 I²C slave peripheral register map
- **Route / blocks:** B; A only if the application uses the ROM engine `0x8c44`.
- **Evidence:** `0x40002000` (+4 status masked `0xcf`, +6 data) **[C]**; `0x40002002`, `0x4000200c`, `0x40002048`
  also accessed **[C]**; slave address from `cfg[0x96] | 0x80` (`touch-firmware.md` §7) **[C]**; clock stretching,
  bus-error handling **[U]**.
- **Resolve by:** static (`0x8d80` init and both handlers), datasheet for the rest.
- **Status:** open: static; an answer is drafted in `touch-firmware.md` / `touch-firmware-reference.md`
  (firmware expert, 2026-12-01); close here after the review round checks it.

### G-I2C-6 Where data bytes after `0xD1xx`, `0xD1F0` and `0xD220` end up
- **Evidence:** the write path stores at `[base + index]` for any base (`0x0e76`) **[C]**; after `0xD1F0`/`0xD220`
  the base is a flash address **[C]**; after `0xD1xx` data lands at `0x200000e1` (PR #24) **[I]**, inside the
  probable stack area (G-MEM-2). What a store to flash does (ignored or bus fault and reset) **[U]**.
- **Rule until settled:** never send data bytes after these registers (and never to the ROM-read band `0xC000`).
- **Resolve by:** static for `0x200000e1`; the flash store needs a datasheet.
- **Status:** open: static; an answer is drafted in `touch-firmware.md` / `touch-firmware-reference.md`
  (firmware expert, 2026-12-01); close here after the review round checks it.

### G-I2C-7 Host-visible status bytes and the dead flag of `0xD104`
- **Evidence:** `init` writes `0x20000055` = 3, `0x20000056` = 2 and `0x2000005c` = `0xA8` (`0x0228-0x0236`), i.e.
  `0xD045`, `0xD046`, `0xD04C`, and nothing in flash or ROM reads them again **[C]**; `0xA8` equals the chip type in
  `0xD204` **[I]**. `0xD104` sets bit 5 (`0x20`) of `0x20000ab0` (`0x8a7c-0x8a80`) **[C]**; the firmware expert
  found no reader of that bit **[C]**, a second reading is pending.
- **Resolve by:** static (vendor and mainline drivers for the status bytes; a second reader for bit 5).
- **Status:** open: static. Not blocking.

## Power (G-PWR)

### G-PWR-1 Deep sleep and wake
- **Route / blocks:** A, B; not blocking.
- **Evidence:** `0xD105` sets flag bit 3; `0x0470` then sets `0x40001038` = 1 and bit 3 of `0x40000000`, calls
  `0x8f4a(0)`, which arms GPIO bit 0 in `0x40001006-0x40001009`, sets SLEEPDEEP (`0xe000ed10`), executes `wfi`,
  disarms and disables IRQ2 in the NVIC (`0x8f8a`); `0x0470` then raises INT and waits in a `wfi` loop for flag
  bit 4 (`0xD106`) **[C]**. IRQ1 stays enabled during the sleep, so `0x8f4a` returns on the next timer tick unless
  deep sleep stops the timer, and the tick count keeps rising in the wait loop (watchdog after 24 ticks?) **[U]**. IRQ2 `0x011a` clears the bits `cfg[0x09]` = 2 (bit 1), not bit 0 **[C]**; whether that matters (another
  pin, or a latent bug) **[U]**; whether the watchdog runs in deep sleep **[U]** (G-TIME-4); current draw **[U]**.
- **Resolve by:** panel read-only: `0xD105`, wait, `0xD106`, read `0xD040` twice: a counter that continues from
  its old value = clean resume, one that restarts near 0 = reset.
- **Risk:** low to medium (a reset pulse recovers).
- **Status:** open: panel read-only.

## Configuration (G-CFG)

### G-CFG-1 Meaning of the ROM-only configuration bytes
- **Route / blocks:** A (tuning), B.
- **Evidence:** `cstre.py cfg` finds static readers for 105 of the 200 main-table bytes; the remaining 95 have none
  through constant propagation (they may be read through a pointer argument or an index) **[C]** for the count.
  Per-byte readers, values and measured effects: `touch-firmware-config.md`.
- **Resolve by:** static, byte by byte, then single-byte flash experiments only where a byte matters.
- **Status:** open: static.

### G-CFG-2 Tables `0x1804`, `0x1824`, `0x1836`, `0x1848`, `0x1924`
- **Evidence:** `init` stores their addresses in `0x20000a98`, `0x20000a9c`, `0x20000a8c`, `0x20000a90`,
  `0x20000a94` (`0x01d8-0x01ec`) **[C]**; readers and contents **[U]**.
- **Resolve by:** static (`cstre.py xref 0x20000a8c 0x20000a90 0x20000a94 0x20000a98 0x20000a9c`).
- **Status:** open: static.

### G-CFG-3 Safe ranges beyond one panel and one finger
- **Evidence:** every "safe" value (F, P, S) rests on one finger on one panel, mostly in a ring, with mains
  coupling varying by time of day **[C]**.
- **Resolve by:** G-TRK-5 on the current image; flash only for new values.
- **Status:** open: needs flash.

## Hardware and documentation (G-HW)

### G-HW-1 No CST226SE datasheet or AFE description
- **Evidence:** the CST226SE datasheet V1.01 exists (Chinese, Scribd) with only the title page public; the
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
- **Evidence:** the mainline driver never flashes; S runs only on the development panel; the reference panel has
  the vendor image **[C]**.
- **Status:** decision (Jakub). Depends on G-BOOT-9 for route A images.

## Contradictions settled in this revision (G-DOC)

| ID | Earlier statement | Settled | Evidence |
|---|---|---|---|
| G-DOC-1 | "The application also calls ROM internals directly: `0x8690, 0x88ce, …`" (`touch-firmware.md` §2, old `touch-rom-read.md`) | only from the dead function `0x0c32` | G-ROMAPI-5 |
| G-DOC-2 | "Idle is paced by `0xdfd8(60)` at `0x0240`, 60 × 0.2 ms"; "a full touched frame fits in 7.6-9.1 ms" (config review §1.1) | `0xdfd8(60)` is the first period only; every frame restarts the timer with `cfg[0x6a]`/`cfg[0x6b]`; short R→R intervals are scan lengths | G-TIME-1 |
| G-DOC-3 | "`0xd516` unit probably µs, 5000 ≈ 5 ms" (PR #24 noise logic) | about 235 cycles per unit, ≈ 73 ms at 16 MHz | G-TIME-3 |
| G-DOC-4 | "the flash post-pass `0x10d6` calls `0x95a4` with 9" (`touch-firmware.md` §6.4) | `0x10d6` is the call site inside the post-pass at flash `0x1086` (called from the tracker at `0x13c0`) | `cstre.py xref 0x95a4` |
| G-DOC-5 | "a ROM dead band (`996c`)" (`touch-firmware.md` §6.4) | `0x996c` is a block inside `0x98ac`, not a function | `cstre.py func 0x996c` |
| G-DOC-6 | "`cfg[0xb4]` = 170 changed the `0xD204` id" (`touch-firmware.md` §10) | the image's trailer is unchanged; one `info` read returned a wrong row | G-I2C-4 |

## Gaps by status

- **Resolved (static) in this revision:** G-BOOT-4 (application side), G-ROMAPI-5, G-ROMAPI-6, G-TIME-1, G-DOC-1 to
  G-DOC-6.
- **Open, answer drafted, close after review:** G-ROMAPI-1, G-ROMAPI-2, G-ROMAPI-3, G-ROMAPI-4, G-AFE-4, G-I2C-1,
  G-I2C-2, G-I2C-3, G-I2C-5, G-I2C-6.
- **Open, can be settled statically:** G-BOOT-10, G-TIME-5, G-TIME-6 (captures), G-AFE-2, G-AFE-5, G-AFE-6,
  G-SIG-1, G-SIG-2, G-SIG-3, G-SIG-4, G-SIG-5, G-SIG-6, G-TRK-1, G-TRK-2, G-TRK-3, G-TRK-4, G-I2C-7, G-CFG-1,
  G-CFG-2.
- **Open, panel read-only:** G-BOOT-3, G-MEM-3 (first 0x30 bytes), G-TIME-3, G-TIME-4 (timing), G-TIME-7, G-SIG-7,
  G-TRK-5, G-I2C-4, G-PWR-1.
- **Open, needs a flash:** G-BOOT-1, G-BOOT-2, G-BOOT-4 (boot ROM part), G-BOOT-5, G-MEM-1, G-MEM-2, G-MEM-3 (rest),
  G-TIME-2, G-CFG-3.
- **Open, needs a datasheet or hardware:** G-BOOT-6, G-BOOT-7, G-BOOT-8, G-TIME-4 (mechanism), G-AFE-1, G-AFE-3,
  G-AFE-7, G-HW-1, G-HW-2.
- **Decision:** G-BOOT-9, G-OPS-2. **Bookkeeping:** G-OPS-1.

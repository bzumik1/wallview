# Reading the CST226SE ROM: findings and plan

Status 2026-11-30. Nothing in this document has been executed: no command was run on the
panel, nothing was flashed, nothing was read from the chip for this work. It records what
static analysis of the vendor flash image shows about the controller's non-rewritable code
memory ("ROM"), the ways that memory could be read, the risks and the way back for each, and
what we expect to find there. It builds on [touch-controller.md](touch-controller.md), which
documents the firmware image, the update protocol and the I²C map.

The goal is to document what the configuration-table bytes at flash `0x1604` do, so that the
touch report rate can be tuned on the development panel. The flash code copies only a few of
those fields into the analog front-end; the rest are consumed inside the ROM, so their meaning
cannot be recovered from the flash image alone.

## 1. What the ROM is, and why we know it exists

The controller is an ARM Cortex-M0 with two separate memories:

- rewritable flash `0x0000–0x1DFF` (7.5 KB): the application and the configuration tables, the
  part we have extracted and can re-flash;
- a separate, non-updatable code memory at about `0x8000–0xE000` (at least 24 KB): the "ROM"
  we want to read.

Evidence that the ROM is separate and lives outside the rewritable flash:

- The image covers the whole flash from the vector table at `0x0000` to `0x1DFF`, and the
  updater rewrites all 15 pages starting at page 0. No page is kept, so the code that receives
  the pages cannot be in flash.
- The application calls code that is not in the image: direct calls to `0x8690`, `0x88ce`,
  `0x8a28`, `0x8f4a`, `0x95a4`, `0x98ac`, `0x9ad0`, `0x9cb4`, `0xd516`, and 22 veneers in the
  jump table at `0xDF20–0xDFE8`. In the whole image, 24 words point into `0x8000–0xFFFF`.
- The flash I²C handler decodes only `0xD000–0xD050`, `0xD100–0xD120`, `0xD1F0–0xD213` and
  `0xD220–0xD240`; nothing in flash handles `0xA0xx`, so the bootloader lives in ROM. The
  checksum returned at `0xA008` is computed by the bootloader over the flash.

## 2. The I²C slave handler `0x0d58` (verified in the binary)

This handler is the entry point for any read of controller memory over I²C, and the place a
read-only diagnostic window would attach.

- Peripheral base `0x40002000` (literal at `0x1144`); status `[r4,#4] & 0xcf`; data byte
  `[r4,#6]`.
- State lives in RAM and is reloaded on every interrupt: base-pointer variable at
  `0x20000aec` (`[r2+0x3c]`), index variable at `0x20000a28` (`[r0+0x38]`), sentinel value
  `0xffff` (literal at `0x114c`), default base `0x20000010` (literal at `0x1150`).
- Register decode: `0xD100–0xD120` dispatch to ROM `0x8a28`; `0xD040` refreshes the frame
  counter; `reg−0xD1F0 ≤ 0x23` selects base `0x1DE0`; `reg−0xD220 ≤ 0x20` selects base
  `0x1DC0`; `reg−0xD000 ≤ 0x50` selects base `0x20000010`; anything else falls through to
  `0x0e6c`, which sets the sentinel and makes reads return `0xA5`.
- Read path `0x0d98`: `ldrb [base+index]`, `index++`, with a cap. Write path reads the data
  byte and stores `strb [base+index]` at `0x0e76`, with the same cap.
- Both caps are a fixed `0x51` (`cmp r1,#0x51` at `0x0daa` for reads and `0x0e7e` for writes),
  independent of the base, so any single transaction returns at most 81 bytes from `base+0`.
- `0x0e6c` holds `str r7,[r0,#0x38]; b 0x0e84`: the else branch, and the natural hook point. A
  hook there leaves every existing register window unchanged, because it is reached only after
  all of them have been tested and missed.
- Fault behaviour: the HardFault handler at `0x0428` issues `SYSRESETREQ` and then spins, so
  any fault resets the chip and the application restarts from valid flash.
- The linker padding `0x1970–0x1dd3` is all zero and no image word points into it at any
  alignment (verified), so it is free for trampoline code. Note `0x196c` holds `0xB4`, not
  zero; the usable zero region starts at `0x1970`.

## 3. Ways to read the ROM, lowest risk first

| # | Path | Risk | Verdict |
|---|---|---|---|
| 0 | Collect other CST226SE images and diff config tables and ROM call sites | none (no chip) | correlations only, not the ROM |
| 1a | Existing application-mode register windows | — | ruled out: every base is `0x20000010`/`0x1DE0`/`0x1DC0`, none reaches `0x8000+` |
| 1b | Undocumented `0xD1xx` commands (dispatched to ROM `0x8a28`) | medium | not recommended for this goal: a command may change state or write flash |
| 1c | Read-only scan of `0xA0xx` registers in boot mode | low | low chance a memory window exists; no writes, reset after |
| **2** | **Read-only diagnostic window added to the application firmware** | medium (one flash) | **recommended** |
| 2b | Read-only window onto the AFE config registers `0x40001080` and/or the RAM config table at `0x20000ae8` | medium | cheaper route to the actual goal (field meaning) with less ROM dependence |
| 3 | Standalone dumper replacing the application | medium–higher | fallback if the hook is not usable; touch dead while it runs |
| 4 | SWD debug port | physical | pins unknown, needs opening the panel; only if path 2 shows the ROM is read-protected |

### Recommended path 2 in outline

Attach a trampoline in the padding (`≥ 0x1970`) to the `0x0e6c` fall-through so that new
register ranges map, read-only, onto ROM (`0x8000+`) and onto flash (a self-test range that
must read back equal to the known image). The image is flashed with the existing, proven tool
and protocol (see [touch-controller.md](touch-controller.md); this controller has been
re-flashed about 86 times and recovered live once). The host then reads about 24 KB over I²C
in chunks of at most 64 bytes (roughly 384 transactions, a few seconds at 100 kHz), three
times, and compares; then the previous image is flashed back.

Constraints that any implementation must meet (established by review against the binary):

1. **Return target.** A `bl` hook at `0x0e6c` overwrites both the `str` and the `b 0x0e84`, so
   the link register after the call points at `0x0e70`, the data-write path. The trampoline
   must not return with `bx lr`; it must set base/index and then reach `0x0e84`
   (`bl 0x0e84`, or load the address and `bx`). It must preserve r4 and r5 (used by the
   `0x0e84` epilogue); r0 and r2 are the pointer variables it writes through; the stack depth
   is unchanged.
2. **Base and index.** Because the `0x51` cap is fixed regardless of base, the window must set
   `base = 0x8000 + reg` and `index = 0`, not `base = 0x8000` with `index = reg` (which would
   trip the cap after one byte).
3. **Strictly read-only.** The index is shared between the read and write paths, so forcing a
   sentinel index would break reads. The read-only guarantee comes from a second hook on the
   write path (the `strb` at `0x0e76`) that drops the store unless the base is the one window
   that is legitimately writable (`0x20000010`). As a side benefit this also closes the
   existing quirk where data written after `0xD1F0`/`0xD220` lands at a flash address.
4. **No RAM or peripheral window in the first image.** RAM is writable and peripheral reads can
   have side effects; a live RAM window (to watch ROM state while touching) belongs to a later
   step, after the read-only ROM window is proven.

What to verify before any write, without touching the chip:

- Offline emulation of the handler with scripted I²C sequences: every existing window reads
  back byte-identical, the new windows read the intended addresses, and no data write reaches
  any address through a new window.
- `cmp`/diff of the built image against the current one shows only the hook bytes, the padding
  and the checksum word changed.
- On the panel: `boot-check` first, then an independent review of the finished implementation,
  then Jakub's explicit approval of each step.

Risks and the way back:

- A bug in the hook could leave the I²C slave dead or in a reset loop. Recovery: `recover` with
  the vendor image. Bootloader entry is independent of the application (reset + `A0 01 AA`),
  which is why recovery holds for an application that no longer answers.
- A bad read raises a HardFault, which resets the chip; the application restarts from valid
  flash. No window arithmetic can reach the peripherals or the SCB (the ROM window tops out
  around `0xE04F`, the flash window around `0x1E4F`).
- Way back: flash the current image (S, checksum `0x42098f28`) or, if a revert `flash` is
  refused, `recover` with the vendor image.

Validating the dump once read: the flash self-test range must equal the known image byte for
byte; the 22 veneers at `0xDF20–0xDFE8` must decode to branches into the ROM; the direct call
targets (`0x8690`, `0x88ce`, …) must begin with a function prologue; and three independent
dumps must be identical.

## 4. What we expect to find in the ROM

- **The scan engine**: the actual mutual-capacitance scan that sets the frame time. Most of the
  configuration table at `0x1604` is consumed here. Mapping which config bytes feed which
  analog front-end register, and what the scan does with them, is the main objective.
- **The command dispatcher `0x8a28`** for `0xD100–0xD120`: what the undocumented commands do
  (sister-chip documents suggest `02` factory test, `03` gesture, `0A` sleep, `0B` reset;
  unverified).
- **The bootloader `0xA0xx`**: the full command set, including any read commands, whether it
  enforces the flash checksum before starting the application, and whether there are
  option/protection bits. This also checks the assumptions the flash tool relies on.
- **The per-frame ROM functions** the application calls: scan and processing
  (`0xdfb8 … 0xdf88`), the watchdog period (`0xdfd8`), the report builder (`0xdf40`), the delay
  `0xd516` (whose unit is unknown), the position smoothing `0x95a4` (strength is an instruction
  operand, `9`), and the tracker (`0x9cb4`, `0x98ac`).
- **The mains-locked extra scan pass**: the decision to re-convert a frame, which the timing
  analysis places in the ROM.

## 5. The main unknown

The ROM may be read-protected for application code, in which case the new window returns zeros
or garbage, or a read faults and resets the chip. This is detected immediately from the flash
self-test range: if it reads back equal to the known image the read path works, and if the ROM
range then returns garbage the ROM is protected and the only remaining route is SWD (path 4).

## 6. Review status

The design was reviewed by an independent senior embedded reviewer: GO with changes for the
design (the four constraints above), NO-GO for the on-panel step until those changes are
implemented, the offline emulation passes, a second independent review of the finished
implementation is done, and Jakub approves each step. Per the project rule for risky changes,
that pre-flash review is an independent senior embedded reviewer on Fable 5.2.

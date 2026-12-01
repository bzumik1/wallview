# CST226SE touch firmware: architecture, control flow and the ROM contract

How the firmware of the Hynitron CST226SE touch controller (Sonoff NSPanel Pro 86) is built and how it runs:
memory regions, image format, reset, the state machine and its modes, the main loop, interrupts, timers and
power states, the I²C slave and its command set, the `0xA0xx` boot loader as seen from the host, and the contract
of the ROM runtime library for a new flash application ("route A"). Revision of 2026-12-01, static analysis only;
it replaces the revision of the same morning (six reviews) and keeps its corrections. What changed is listed in
[Corrections in this revision](#corrections-in-this-revision).

Companion documents: [touch-controller.md](touch-controller.md) (entry point, hardware, tools, flashing procedure,
experiment history), [touch-firmware-reference.md](touch-firmware-reference.md) (memory map, RAM variables, MMIO
registers, function catalogue, I²C register map), [touch-firmware-algorithms.md](touch-firmware-algorithms.md)
(signal path: scan sequencing, detection, centroid, tracking, smoothing, noise), [touch-firmware-config.md](touch-firmware-config.md)
(every configuration byte), [touch-firmware-gaps.md](touch-firmware-gaps.md) (open questions, cited here as
`G-...`). The annotated disassembly is regenerated with [tools/touchfw/re/](../tools/touchfw/re/README.md).

Conventions. Addresses are absolute; flash application `0x0000-0x1DFF`, ROM runtime library `0x8000-0xDFFF`.
`cfg[n]` is the byte at flash `0x1604 + n` (file offset = address). Every statement carries its evidence and a tag:
**[C]** confirmed from instructions or measurement, **[I]** inferred, **[U]** unknown or disputed. Sources: the
vendor image `cst226se-vendor-0x03000001.bin` (sha256 `0496946b...bbf1`) and `rom.bin` (sha256 `d677c79c...eb25`),
both git-ignored in `local/firmware/hynitron/`, disassembled with capstone (Thumb, Cortex-M0); listings are not in
the repository.

## 1. How the ROM was read (executed 2026-11-30)

The application cannot reach the ROM over I²C by itself and the `0xA0xx` boot loader has no memory-read command,
so a temporary read window was added to the vendor application and flashed:

1. **Trampoline.** The flash I²C handler's fall-through branch at `0x0e6c` (`str r7,[r0,#0x38]; b 0x0e84`, reached
   only after every register window has missed) became `bl 0x1980`; a 30-byte stub in the zero padding maps
   register `0xC000 + page` (`page = 0..0x3FF`) to read base `page << 6`, index 0, so a read returns up to 64 bytes
   at absolute address `page * 64`. Only `0x0e6c-0x0e6f`, `0x1980-0x199d` and the checksum word differ from the
   vendor image (checksum `0xdf5511a8`) **[C]** (byte diff of `local/firmware/hynitron/trampoline-vendor.bin`).
   The window was **not write-protected**: the stub has no hook on the write path, so data bytes sent after a
   `0xC0xx` address would have been stored at `page * 64`; safety rested on the reader `tools/touchfw/cstrom.c`
   sending only the 2-byte address **[C]**. Tool: `tools/touchfw/cst-read-trampoline.py`.
2. **Read** with `cstrom`: a self-test reads flash through the window and compares it with the flashed image;
   every 64-byte window is read twice and accepted only if both agree; the `0xD040` frame counter is checked
   around the dump to catch a reset. `0x8000-0xDFFF` (24576 bytes) was dumped twice byte-identically, then the
   development image S (`0x42098f28`) was restored and verified by the boot loader **[C]**. History and the
   deviations from the original plan: [touch-controller.md](touch-controller.md#rom-read-2026-11-30).

Dump: `local/firmware/hynitron/rom/rom.bin`. It contains every ROM address the application references, ends in
zero padding from `0xDFF0`, and has a zero gap `0xD55E-0xDF17` before the veneer table, preceded by an 8-byte
constant table `0xD556-0xD55D` (`01 01 00 ff 00 01 01 01`, read by `0xa344`) **[C]**. No read protection was
seen **[C]**.

## 2. Memory regions

| Region | Range | Content | Evidence |
|---|---|---|---|
| Flash application | `0x0000-0x1DFF` (7680 B, 15 pages of 512 B) | vector table, application code, configuration, trailer | vendor image; boot loader programs exactly these 15 pages **[C]** |
| Unknown | `0x1E00-0x7FFF` | not referenced by any code; `0x1E00-0x1E2F` is readable through the `0xD1F0` window (section 8) | G-MEM-3 **[U]** |
| ROM runtime library | `0x8000-0xDFFF` | scan engine, touch pipeline, report builder, `0xD1xx` dispatcher, peripheral set-up, veneer table `0xDF18-0xDFEF` | dump **[C]** |
| Boot loader | not in the dump | `0xA0xx` protocol | absence: no `0xA0xx` decode, no `0x55` checksum seed, no `0x1DFC`/`0x1E00` constants in the dump **[C]**; location G-BOOT-1 **[U]** |
| SRAM | `0x20000000-0x20000AEF` used | application `0x20000000-0x2000036F` (incl. stack), ROM `0x20000370-0x20000AEF` | literal pools and the scatter table **[C]**; size G-MEM-1 **[U]** |
| Peripherals | `0x40000000` system, `0x40000200` timer, `0x40001000` GPIO, `0x40001010-0x40001094` analog front end (AFE), `0x40002000` I²C slave | | every access in [reference](touch-firmware-reference.md#mmio-register-map) **[C]** |
| Cortex-M0 system | NVIC `0xE000E100/180/400`, SCB `0xE000ED0C` (AIRCR), `0xE000ED10` (SCR) | | **[C]** |

The ROM never addresses the configuration table directly; all of its configuration reads go through the pointer at
`0x20000ae8` that the application sets **[C]** (no `0x16xx-0x19xx` literal in the ROM). The full RAM map is in the
[reference](touch-firmware-reference.md#ram-map).

## 3. Image format

### 3.1 Layout

| Range | Content | Evidence / who uses it |
|---|---|---|
| `0x0000-0x0053` | vector table: initial SP `0x2000036c`, reset `0x0435`, NMI 0, HardFault `0x0429`, `0x10-0x3F` zero (no SVCall, PendSV, SysTick), IRQ0-4 `0x00f9`, `0x00fb`, `0x011b`, `0x0137`, `0x014b` | read by the core at reset **[C]** |
| `0x0054-0x00f7` | Keil start-up (`__main 0x0054`, `__scatterload 0x005c`, copy `0x0098`, zero `0x00b4`, `__rt_entry 0x00dc`) | unreachable (3.3) **[C]** |
| `0x00f8-0x017f` | interrupt handlers (section 6) and their literal pool | **[C]** |
| `0x0180-0x15ff` | application code; `0x1454` signed divide (`__aeabi_idivmod`), `0x159a-0x15f3` more unreachable Keil library code (`_sys_exit` with `bkpt 0xab` at `0x15f0`) | **[C]** |
| `0x1600-0x1603` | `70 47 00 00` (a lone `bx lr`, unreferenced) | **[C]** |
| `0x1604-0x194f` | configuration: main table `0x1604` (`cfg[0x00..]`, pointer `0x20000ae8`), pointer tables at `cfg+0xc8/0x128/0x150/0x178/0x188` (pin and result registers), sub-tables `0x1804`, `0x1824`, `0x1836`, `0x1848`, `0x1924` (pointers stored by `init`), gesture mask word `0x17fc` | byte by byte in [touch-firmware-config.md](touch-firmware-config.md) **[C]** |
| `0x1950-0x196f` | Keil scatter-load region table (two 16-byte rows) | unused at run time (3.3) **[C]** |
| `0x1970-0x1dd3` | zero, unreferenced | free for code; S uses `0x1980-0x19a3`, the ROM-read trampoline used `0x1980-0x199d` (they collide if combined) **[C]** |
| `0x1dd4-0x1de3` | markers `5b 5a 35 35 a5 a5 ca ca 88 77 66 55 44 33 22 11` | no code reads them; host-readable through the `0xD220` window (`0xD234-0xD240`, a longer read continues) and, for the last four, `0xD1F0-0xD1F3` **[C]** |
| `0x1de4-0x1dff` | trailer: see 3.2 | |

### 3.2 Trailer and who checks it

| Offset | Bytes (vendor) | Field | I²C | Checked by |
|---|---|---|---|---|
| `0x1de4` | `0d 00 08 00` | 13 TX, 8 RX lines | `0xD1F4` | `cstfw` (identity, 20 bytes `0x1de4-0x1df7`) **[C]** |
| `0x1de8` | `e0 01 e0 01` | 480 x 480 | `0xD1F8` | `cstfw`; mainline `cst3xx` probe reads the resolution **[I]** |
| `0x1dec` | `dc 5f ca ca` | check code `0xcaca5fdc` | `0xD1FC` | `cstfw`; mainline compares the high half with `0xcaca` (`ic_chkcode 0xcaca0000` in `kernel/patches/0002-...`) **[C]** |
| `0x1df0` | `02 03 00 00` | unknown | `0xD200` | `cstfw` **[C]**; meaning **[U]** |
| `0x1df4` | `01 4b a8 00` | project `0x4b01`, chip type `0x00a8` | `0xD204` | `cstfw` **[C]** |
| `0x1df8` | `01 00 00 03` | version `0x03000001` (LE) | `0xD208` | vendor driver: no update if the chip's version is higher **[C]** |
| `0x1dfc` | `41 0e 63 99` | checksum `0x99630e41` (LE) | `0xD20C` | vendor driver (equal = no update), `cstfw --current-checksum`, boot loader result `0xA008` after programming **[C]** |

The application serves these rows from flash, never computes them; neither the application nor the ROM reads them
for its own use **[C]** (the only trailer-relative constants are the window bases `0x1de0`/`0x1dc0` built in
`0x0d58`). Whether the boot loader checks any row or the checksum before starting the application is G-BOOT-2 /
G-BOOT-5 **[U]**.

**Checksum** = `0x55` + the sum of the 1919 little-endian 32-bit words at `0x0000-0x1DFB`, modulo 2^32 **[C]**
(`tools/touchfw/cstimg.py`, `cstfw.c` `image_checksum`; the boot loader returns the same value at `0xA008`, and
before any programming it returned `0x99630e41` for the vendor content on 2026-11-27 **[C]** measured):

```python
import struct
d = open("cst226se-vendor-0x03000001.bin", "rb").read()
s = (0x55 + sum(struct.unpack("<1919I", d[:0x1dfc]))) & 0xffffffff
assert s == struct.unpack("<I", d[0x1dfc:])[0] == 0x99630e41
```

The checksum is an additive sum, not an identity: `sweep-01605-16.bin` and `sweep-01669-8.bin` share
`0x99231241`, `sweep-01668-12.bin` and `sweep-0166c-18.bin` share `0x99230e47` **[C]**. `0xD20C`, `0xA008` and
`cstfw --current-checksum` cannot tell such images apart.

### 3.3 Start-up code and the scatter table: present but never run

Keil's `__main` (`0x0054`) would run `__scatterload` over the table at `0x1950`: row 1 copies 16 bytes from
`0x1dfc` (the checksum word plus 12 bytes beyond the end of the image) to `0x20000000` with handler `0x0098`; row 2
zeroes `0xae0` bytes from `0x20000010` (to `0x20000aef`) with handler `0x00b4` **[C]** (table words; `0x005c`
reads the table pointer pair at `0x0090` relative to itself). **None of this runs**: the reset vector `0x0435`
enters `0x0434: push {r4,lr}; bl 0x03ba` (`main`) directly, and no branch, call or literal in flash or ROM refers
to `0x0054`, `0x005c` or `0x00dc` **[C]**. Consequences:

- `.bss` (`0x20000010-0x20000aef`) is **not zeroed by the application** **[C]**. Whether the boot loader clears RAM
  is G-BOOT-4 **[U]**; the vendor code works after `D102` soft resets, so either RAM is cleared or every variable
  that matters is initialised before use.
- `.data` (`0x20000000-0x2000000f`) is initialised by hand in `init` `0x01ce` (`0x0206-0x021c`: bytes 1-5, half
  word 6, word 12 to 0, half word 8 to 1000) **[C]**; byte `0x20000000` is not set there, it is zeroed by the frame
  loop at `0x0346` before its first use **[C]**.
- The stack is the region below the initial SP: `0x20000070-0x2000036b` (764 bytes), referenced by nothing else
  **[C]** for the references, **[I]** for the intended size (section 12.5).

### 3.4 Rules for a new image (route A)

- Keep the 20 trailer bytes `0x1de4-0x1df7` or `cstfw` refuses the image (identity check) **[C]**; keep or raise the
  version word as needed (the vendor Android kernel re-flashes its own image when the version is not higher and
  the checksum differs) **[C]**.
- Recompute the checksum word **[C]**. The whole 7680 bytes are programmed, so nothing survives a flash **[C]**.
- Code may use `0x0054-0x1dd3` freely; the configuration may move, because the ROM finds it only through
  `0x20000ae8` **[C]**, but the ROM reads it at fixed offsets from that pointer (section 12).

## 4. Reset, initialisation, main

Reset → `0x0434` → `main 0x03ba` → `init 0x01ce`, then the mode dispatcher **[C]**. HardFault `0x0428` writes
`0x05fa0004` to AIRCR (`SYSRESETREQ`) and spins, so any fault restarts the chip from flash **[C]**.

`init 0x01ce`, in order **[C]**:

1. `0x20000ae8` = `0x1604` (configuration pointer); `0x20000a8c..0x20000a9c` = `0x1836, 0x1848, 0x1924, 0x1804,
   0x1824`; `0x20000aec` = `0x20000010` (I²C window base).
2. Callback slots: `0x20000ab4` = `0x045d` (signed divide), `0x20000ab8` = `0x0465` (signed modulo),
   `0x20000abc` = `0x0aa9` (edge correction), `0x20000ac0` = `0x0e95` (row callback of the main scan),
   `0x20000ac4` = `0x0181` (AFE loader).
3. `.data` by hand (3.3); `0x40001036` = `0xf0` **[C]** (meaning G-AFE-1 **[U]**); I²C status bytes `0x2000005c`
   (`0xD04C`) = `0xa8`, `0x2000005b` (`0xD04B`) = 0, `0x20000056` (`0xD046`) = 2, `0x20000055` (`0xD045`) = 3.
4. ROM: `0x8e2c` (slots, mode = 0), `0x8e92` (state reset), `0xb4b4(60)` (first tick period 60 units), `0x8d80`
   (I²C slave), `0x8f8e` (clock/timer/AFE base), flash `0x0918` (INT pin output high), `0x8fbc` (NVIC, `cpsie i`),
   flash `0x09e8` (I²C status variables) **[C]**.

`main` then loops on the mode byte `0x20000ab2` **[C]**: mode 0 → frame loop `0x02d8`; mode 6 → mode-6 stream
`0x8452` (veneer `0xdf28`); any other value → spin re-reading the mode. **The frame loop itself runs while the mode
is anything but 6** (`0x03b2: cmp r0,#6; bne 0x2ee`), so after boot (mode 0) every `0xD1xx` mode except 6 keeps
scanning; `main` only spins in another mode after mode 6 has been left for a mode other than 0 **[C]**.

## 5. The frame loop (`0x02d8`)

Entry sets flag bit 0 of `0x20000ab0` (recalibration request) **[C]**. One iteration per frame **[C]**:

| Step | Address | What |
|---|---|---|
| 1 | `0x02ee` | ROM `0x8e12` (`0xdfb8`): tick byte `0x20000aa0` = 0, watchdog counter `0x40000204` = 0, timer reload with period `0x20000a1e` |
| 2 | `0x02f2` | frame counter `0x2000000c` += 1 (served at `0xD040`); if `0x2000006c` (set by `D10E`) then tick = 24 (watchdog no longer fed) |
| 3 | `0x0306` | ROM `0xb6e6` (`0xdfb0`) pre-scan AFE set-up |
| 4 | `0x030a` | if flag bit 0: `0x20000065` = `0x55` (next empty frame sends a release report) |
| 5 | `0x0314` | ROM `0xb3d0` (`0xdfa8`): recalibration, only when flag bit 0; ends in `0x8e92`, which clears **all** flag bits |
| 6 | `0x0318` | flash `0x025c` row-spread statistic → `0x20000001` |
| 7 | `0x0326` | ROM `0xca68` (`0xdfa0`) secondary scan, only if `cfg[0x21]` != 0 (vendor 0) |
| 8 | `0x032a` | if `cfg[0x21] >> 4` != 0 and `0x20000a1e` != `cfg[0x6b]`: skip to step 18 (no scan) |
| 9 | `0x0342` | ROM `0xcb88` (`0xdf98`) short baseline scan |
| 10 | `0x0346` | `0x20000000` = 0, ROM `0xc2c8` (`0xdf90`) main scan (row callback `0x0e94` per line) |
| 11 | `0x034e` | flash `0x04f2` (raised-map counter) |
| 12 | `0x0352` | ROM `0xd0ba` (`0xdf88`) reference minus raw, row selection |
| 13 | `0x0356` | flash `0x068a` noise statistics and per-line common-mode correction |
| 14 | `0x035a` | `0x20000a49` = 1; INT: mode 0 → INT high (released); mode 2 → INT low |
| 15 | `0x038c` | flash `0x09fc` proximity state (inactive unless the host wrote `0xD04B`) |
| 16 | `0x0390-0x039e` | ROM `0xcee8` baseline drift, `0x9116` touch keys, `0xb022(0x068b)` detection, `0xd49e` next period |
| 17 | `0x03a2-0x03a6` | flash tracker `0x12e0` (skipped in mode 5), flash gesture post-pass `0x096c` |
| 18 | `0x03aa` | flash publish `0x0568` |
| 19 | `0x03ae` | flash `0x0470`: wait for the tick, sleep handling, second counter |

`0xb022` receives `0x068b` and calls it from inside detection (`0xae7c`, `blx` at `0xaf1a`) after rebuilding the
difference map, once or twice per frame, so `0x068a` runs two or three times per frame **[C]** (detail for the
signal path in [algorithms](touch-firmware-algorithms.md)).

### 5.1 End of frame (`0x0470`)

1. `wfi` until the tick byte `0x20000aa0` != 0 **[C]**.
2. If flag bit 3 (`D105`): `0x40001038` = 1, `0x40000000 |= 8`, ROM `0x8f4a(0)` deep sleep; afterwards INT high,
   clear flag bit 4, `wfi` until flag bit 4 (`D106`), `0x40001038` = 0, set flag bit 0 (recalibrate) **[C]**.
3. Second frame counter `0x20000068` += 1, stored little endian at `0x20000057-0x2000005a` (`0xD047-0xD04A`) **[C]**.
4. If `0x2000006c` != 0 (`D10E`): `wfi` forever (the watchdog resets the chip) **[C]**.

### 5.2 Publish (`0x0568`)

**[C]** throughout (`0x0568-0x0688`):

1. Mode != 0: ROM `0x887a` (`0xdf38`); if it returns non-zero (modes 1, 3, 4, 5, 6) return without a report.
2. Report wanted if `0x20000a23` (touches) != 0, or `0x20000a66 >= cfg[0x28]` and bit 7 of `0x20000a60` (key
   event), and the gesture state `0x20000a71` == 0.
3. No report wanted: if `0x20000065 == 0x55`, or `0x20000064 == 0x55` and `0x20000a1d == 6`, write a release
   report (`D000` = 0, `D005` = 0, `D006` = `0xAB`), clear both markers and pull INT low in mode 0 (high in other
   modes). Otherwise nothing.
4. Report wanted: `0x20000064` = `0x55`. While the palm hold-off `0x20000002` != 0 (mode 0) only its values 59
   and 1 produce an empty report (`D000 = 0xAB`, `D001-D005 = 0`, `D006 = 0xAB`) with an INT low pulse of
   `0xd516(100)`. Otherwise wait for the host's acknowledge (`D000 == 0xAB`) for at most 37500 passes
   (`0x064c`, literal `0x0888`), set `0x20000aec` = `0x20000010`, build the report with ROM `0x894c`, pull INT low
   in mode 0 (high in other modes).

The report format is in section 8.4.

## 6. Interrupts

| IRQ | Vector | Handler | Source | Enabled by | Priority | What the handler does |
|---|---|---|---|---|---|---|
| HardFault | `0x0c` | `0x0428` | core | always | fixed | `SYSRESETREQ`, spin **[C]** |
| 0 | `0x40` | `0x00f8` | unknown | never | — | branch to self **[C]** |
| 1 | `0x44` | `0x00fa` | timer `0x40000200` | `0x8fbc` | 0 (highest) | ack (read `0x40000202`, write it back); tick `0x20000aa0` += 1 (saturating at 255); while tick < 24 write 0 to `0x40000204` (feed) **[C]** |
| 2 | `0x48` | `0x011a` | GPIO `0x40001000` | only inside `0x8f4a` | 0 | `0x40001006 &= ~cfg[9]`, `0x40001009 = cfg[9]`, tick = 1 **[C]**; see G-PWR-1 |
| 3 | `0x4c` | `0x0136` | AFE `0x40001080` | `0x8fbc` | `0x80` | `0x40001084 |= 0x80`, then ROM `0xcfe4` via `0xdf20`: if a scan is active (`0x20000aca`), read the line's results, mark it done in `0x20000aa8`, start the next requested line **[C]** |
| 4 | `0x50` | `0x014a` | I²C slave `0x40002000` | `0x8fbc` | `0x40` | if flag bit 6 (polled mode): set flag bit 7, clear bit 7 of `0x40002002` (mask the IRQ), return; else the slave handler `0x0d58` **[C]** |

Priorities: `0x8fbc` calls `0x8d44(4,1)` and `0x8d44(3,2)` (priority field `(p & 3) << 6`) and enables IRQ 1, 4, 3
(`0x8fe4`, ISER `0xE000E100`) before `cpsie i`; `0x8f4a` enables IRQ2 around its `wfi` and disables it through
ICER `0xE000E180` **[C]**. No SysTick, SVCall or PendSV handler exists **[C]**.

## 7. Timers, watchdog, power

**Timer `0x40000200` (tick).** `0xb4b4(n)` (veneer `0xdfd8`): `+0` = (`+0 & 0x20`) + `0x88`; `+0x0a` = `0x8000 |
(n << 5)`; read `+2`; `+0 &= ~8`; `+4` = 0 **[C]**. So the period is `n << 5` timer counts **[C]**; measured idle
and post-lift frame periods (12.07 ms at n = 12, 9.09 ms at n = 9, ratio 0.7556) give about 0.993 ms per unit plus
about 0.15 ms fixed per frame, i.e. a timer clock near 32 kHz **[I]** (G-TIME-2). The per-frame `0x8e12` restarts
the period from the frame's start, so a frame lasts at least one period; INT rising-to-rising intervals shorter than
the period (6.8-7.7 ms) are explained by scan-length differences between consecutive frames, not by shorter frames
(G-TIME-1) **[I]**. The period byte `0x20000a1e` is `cfg[0x6b]` (9) while touched and `cfg[0x6a]` (12) after
`cfg[0x8c]` (200) quiet frames (`0xd49e`), set to `cfg[0x6b]` by `0x8e92`; `init` and the recalibration `0xb3d0`
use 60 units until the next frame start **[C]**.

**Watchdog.** IRQ1 writes 0 to `0x40000204` only while the tick count is below 24; a frame that does not finish
within 24 periods (216 ms touched, 288 ms idle, about 1.4 s during recalibration) stops the feed, and the chip
resets **[C]** for the code, **[C]** measured for the reset (watchdog resets with `cfg[0xb4]` = 320, issue #7),
**[I]** that `0x40000204` is the watchdog counter and **[U]** its own timeout (G-TIME-4). Bit 5 of `0x40000200`,
kept by `0xb4b4`, is set by `0x8f8e` and `D109` and cleared on entry to modes 1-6 (`0x8afe`): it is most likely the
watchdog reset enable, off while the host paces a dump **[I]**. Other places that feed: `0x068a` before its long
delay, `0x8452`, `0xb1ac`, `0xb2bc` **[C]**.

**Busy delay `0xd516(n)`.** `n` outer passes of 38 inner passes; about 233 cycles per unit on a Cortex-M0 with
zero-wait ROM **[C]** for the instruction count. With the CPU clock unknown (G-TIME-3), the measured 23.5 ms
INT-high excess that matches a timed-out acknowledge loop (10 cycles per pass, 37500 passes; issue #7 second review)
points to about 16 MHz **[I]**, making one unit about 10-15 µs (16-24 MHz): `0xd516(100)` about 1-1.5 ms (palm INT
pulse), `0xd516(40)` about 0.4-0.6 ms (proximity INT pulse), `0xd516(5000)` about 50-73 ms (noise path in
`0x068a`) **[I]**. The earlier "5000 is probably 5 ms" (PR #24 noise notes) is not compatible with the
instruction count (G-DOC-3).

**Deep sleep.** `D105` sets flag bit 3; the next `0x0470` calls `0x8f4a(0)`: NVIC enable IRQ2; GPIO bit 0 in
`0x40001008`, `0x40001007`, `0x40001006` set, `0x40001009` = 1; SCR `SLEEPDEEP` set; `wfi`; `SLEEPDEEP` cleared;
`0x40001006` bit 0 cleared, `0x40001009` = 1; IRQ2 disabled **[C]**. GPIO bit 0 is the I²C pin `cfg[0x61]` (=0),
so bus activity is the wake source **[I]**. After the wake `0x0470` waits in `wfi` for `D106` (flag bit 4) and
then requests a recalibration **[C]**. Open (G-PWR-1): the IRQ2 handler clears mask `cfg[9]` = 2 (bit 1), not bit
0; IRQ1 stays enabled during the sleep, so `0x8f4a` also returns on a timer tick; and whether the watchdog runs
while the loop waits for `D106` **[U]**. The vendor driver resets the chip on resume anyway **[C]**.

**Other power and clock writes** (meaning G-AFE-3 **[U]**): `0x40000000 |= 8` before sleep; on entry to modes 1-6,
if `0x40000000` bit 7 is set, the sequence `0xD0, 0x50, 0x10` is written to it (`0x8b08-0x8b18`); `0x8f8e`:
`0x4000103a &= ~2`, `0x40000020 = 0`, `0x40000024 |= 0x80`, `0x40000200 |= 0x20`, `0x40001090 = 0x9f`; `0x8d80` and
the polled I²C paths set `0x40000024 |= 0x40` **[C]**.

## 8. I²C slave

Address `0x5a` = `cfg[0x96]`, written as `cfg[0x96] | 0x80` to `0x40002000` by `0x8d80` **[C]**. Registers are 16 bit,
high byte first; a read is a register write followed by a read (with or without STOP in between) **[C]**.

### 8.1 Peripheral use (`0x40002000`)

| Register | Use in the code | Inferred meaning |
|---|---|---|
| `+0x00` | `cfg[0x96] | 0x80` (`0x8e0e`) | own address, bit 7 enable **[I]** |
| `+0x02` | `0xc1` at init; bit 7 cleared by IRQ4 in polled mode, set again by the polled routines | control, bit 7 interrupt enable **[I]** |
| `+0x04` | read: event `& 0xcf`: 9 address match, 1 byte received, 5 byte requested; write: `0x10` continue, `0x14` continue with data, `0x04` next data byte (polled transmit), 0 end | status / command **[C]** values, **[I]** names |
| `+0x06` | read: received byte (at address match the address byte, bit 0 = R/W); write: byte to send | data **[C]** |
| `+0x0c` | 0 at init | **[U]** |
| `+0x48` | `cfg[0x62] << 4 | cfg[0x61]` (= `0x10`) | SCL/SDA pin select **[I]** |

`0x8d80` also sets GPIO bits `cfg[0x61]`, `cfg[0x62]` in `0x40001002/01/04/03` and clears them in `0x40001005`, and
writes the pad setting `0x40000028 = (old & 0x0f) | (0xe0 / 0x10 / 0x30 for cfg[0x60] = 0 / 2 / other)` **[C]**.

### 8.2 The flash handler `0x0d58` (interrupt driven)

State: base pointer `0x20000aec`, index `0x20000a28`, byte count `0x20000a25`; sentinel index `0xffff` **[C]**.

| Event | Action |
|---|---|
| address match (9) | count = 0; for a write: answer `0x10`; for a read: send the next byte at once |
| byte received (1), count 0 | base = `0x20000010`, index = the byte (register high byte) |
| byte received, count 1 | register = `index << 8 | byte`, then decode (below) |
| byte received, count >= 2 | if index != sentinel: `[base + index] = byte`, index += 1, index >= `0x51` → sentinel |
| byte requested (5) | sentinel → send `0xA5`; else send `[base + index]`, index += 1, index >= `0x51` → sentinel |
| other | write 0 to `+4` |

Decode at count 1, in this order **[C]**: `0xD100-0xD120` → ROM `0x8a28(reg & 0xff)`, then for `0xD10E` also
`0xb4b4(1)`, tick = 24, `0x2000006c` = 1 (index stays the high byte `0xD1`); `0xD040` → index `0x40` and refresh the
counter block; `0xD1F0-0xD213` → base `0x1de0`, index `reg - 0xD1F0`; `0xD220-0xD240` → base `0x1dc0`, index
`reg - 0xD220`; `0xD000-0xD050` → index `reg - 0xD000` (base `0x20000010`); anything else → sentinel.

Consequences **[C]**:

- The cap `0x51` applies to the index whatever the base, so a long read from `0xD1F0` continues past the image end
  to `0x1e30`, and `0xD210-0xD213` read flash `0x1e00-0x1e03` (G-MEM-3).
- A read that starts without a new register write continues where the last one stopped.
- Data bytes after `0xD1xx` go to `0x20000010 + 0xd1` = `0x200000e1` (inside the stack) for one byte, then are
  dropped; after `0xD1F0`/`0xD220` they are stored to flash addresses, with unknown effect (G-I2C-6). Hosts must
  send `0xD1xx` commands as exactly two bytes.
- The trailer windows work in every mode; `D101` is not needed to read them.
- All of `0xD000-0xD050` is writable, including the status bytes `0xD040-0xD04C`.

The ROM has its own, unused slave engine `0x8c44` (veneer `0xdf18`): windows `0xD000-0xD036`, `0xD100-0xD120`,
`0xD1F0-0xD213` only, cap `0x37`, no `0xD040`, `0xD220` or `D10E` handling **[C]**.

### 8.3 Register map (application mode)

| Register | Access | Content |
|---|---|---|
| `0xD000-0xD03F` | R/W | touch report (8.4); the host acknowledges by writing `0xAB` to `0xD000` |
| `0xD040-0xD043` | R | frame counter `0x2000000c`, big endian, snapshot taken when the address `0xD040` is written **[C]** |
| `0xD044-0xD045` | R | `0xA5 + b0 + b1 + b2 + b3`, 16 bit big endian **[C]** |
| `0xD046` | R | 2 after init, no other writer **[C]**; meaning G-I2C-7 **[U]** |
| `0xD047-0xD04A` | R | second frame counter `0x20000068`, little endian, updated at every frame end **[C]** |
| `0xD04B` | R/W | proximity: 0 = off (init); host writes non-zero to enable; firmware writes `0x80`/`0x81` (`0x09fc`) **[C]** |
| `0xD04C` | R | `0xA8` (chip type, also in `0xD204`) **[C]** |
| `0xD04D-0xD050` | R/W | unused **[C]** |
| `0xD100-0xD120` | W | commands (section 9) |
| `0xD1F0-0xD213` | R | flash `0x1de0 + (reg - 0xD1F0)`: markers `0xD1F0-0xD1F3`, trailer `0xD1F4-0xD20F`, beyond the image `0xD210-0xD213` |
| `0xD220-0xD240` | R | flash `0x1dc0 + (reg - 0xD220)`: zero `0xD220-0xD233`, markers `0xD234-0xD240` |
| other | R | `0xA5` |

`0xD049` (2 bytes), which the vendor driver logs as "customer id", is bits 16-31 of the second frame counter
**[C]**.

### 8.4 Touch report

Built by ROM `0x894c` at `[0x20000aec]` (= `0xD000`) from the touch slots `0x20000930 + 0x24 * i`,
`i < cfg[0xb]` (6), taking the slots whose byte `+0x10` is 1 **[C]**:

| Bytes | Content |
|---|---|
| point 0: `D000-D004` | `(id << 4) | (event << 1)`, `X >> 4`, `Y >> 4`, `(X & 0xf) << 4 | (Y & 0xf)`, pressure (low byte of slot `+0x20`); id = slot `+0x0e`, event = slot `+0x0f`, X = slot `+0x1c`, Y = slot `+0x1e`, swapped when `cfg[0x27]` == 1 |
| `D005` | point count, bit 7 = key event (bit 7 of `0x20000a60`) |
| `D006` | `0xAB` |
| points 1..n-1 | 5 bytes each from `D007` |
| after the points | key event: 3 bytes `0x20000a60`, `0x20000a62`, `0xAB` (with no points: a 7-byte block, `0x80` at +5, `0xAB` at +6); else, n > 1: one `0xAB` |
| last 4 bytes | low bytes of `0x20000a2e`, `0x20000a2c`, then `0x20000a5d`, `0x20000a1a` (detect threshold) (`0x8690`) |

The release report (no points) and the palm empty report are written by the flash code (5.2) **[C]**. Event codes
and the meaning of the diagnostic bytes: G-TRK-4.

### 8.5 INT pin

GPIO `0x40001000` bit `cfg[0x26]` (= 2), configured by `0x0918` as an output, high **[C]**. Mode 0: low when a
report (or release report) is ready (`0x0568`), high again after the next scan (`0x0368`), so INT-low covers the wait,
the next scan and the noise statistics **[C]**. Mode 2: the opposite levels (`0x037e`, publish drives high) **[C]**.
Modes 1, 4, 5, 6: INT high while a dump is offered, low after it was sent (section 9.2) **[C]**. Modes 7, A, B, C:
publish drives INT high; mode 3 leaves it unchanged (`0x887a` returns before any INT write) **[C]**. Short low pulses: palm empty report (`0xd516(100)`), proximity change
(`0xd516(40)`) **[C]**.

## 9. Commands and modes (`0xD1xx`)

### 9.1 Command table

Dispatcher ROM `0x8a28`, a 34-entry byte switch through the Keil-style helper `0xd53c` (table at `0x8a46`,
count `0x21`) **[C]**. "Stop WD" = `0x40000200 &= ~0x20` and the `0x40000000` sequence (7).

| Cmd | Effect | Mode byte |
|---|---|---|
| `D101` | info mode | 7 |
| `D102` | `SYSRESETREQ` from inside the I²C interrupt (the host's transfer may not complete) | — |
| `D104` | flag bit 5; nothing reads it (G-I2C-7) | — |
| `D105` | flag bit 3: deep sleep at the next frame end | — |
| `D106` | flag bit 4: ends the wait after deep sleep; no other effect | — |
| `D108` | mode 2 (inverted INT), stop WD | 2 |
| `D109` | normal mode, `0x40000200 |= 0x20` (WD on) | 0 |
| `D10A` | mode 1 dump, stop WD | 1 |
| `D10B` | mode 3 (no reports), stop WD | 3 |
| `D10C` | mode 4 one-shot dump, stop WD | 4 |
| `D10D` | mode 5 dump, stop WD | 5 |
| `D10E` | ROM no-op; flash handler forces a watchdog reset (8.2) | — |
| `D110`, `D111`, `D112` | modes `0xC`, `0xB`, `0xA`; no code tests these values | C, B, A |
| `D119`, `D11A`, `D120` | mode 6 stream with frame type `0xCD`, `0xEF`, `0xAB` in `0x20000a70`, stop WD | 6 |
| others up to `D120` | no effect | — |

No command writes flash; the only persistent effect is a reset **[C]**. The vendor driver sends `D106` (probe),
`D105` (suspend), `D109` (each ESD check); `cstfw` sends `D101` and `D109` **[C]**.

### 9.2 What the modes do

| Mode | Frame loop | Report / INT | Special |
|---|---|---|---|
| 0 | full | normal report, INT active low | — |
| 1 | full | none (`0x887a` returns 1) | every third frame (`0x20000a68`) a polled dump `0x86aa(1)` |
| 2 | full | normal report, INT levels inverted | watchdog reset off |
| 3 | full | none | — |
| 4 | full | none | one dump `0x86aa(4)`, then mode 3 |
| 5 | full, flash tracker skipped (`0x12e0` → `0x13ee`) | none | every third frame `0x86aa(5)` |
| 6 | frame loop left; `0x8452` loop | none | stream frames 9.3 |
| 7 | full | report built, INT not pulled low | — |
| A, B, C | full | report built, INT not pulled low | nothing specific found (G-I2C-1) |

Polled dump protocol (modes 1, 4, 5; `0x86aa`) **[C]**: the firmware sets flag bit 6 (IRQ4 only signals), raises INT,
then waits (up to 100000 polls per event, `0x85cc`) for the host to write the two bytes `0x80 0x01`, and answers
the next read with one continuous stream (`0x8534`): mode 4: 104 bytes `0x200007d0` (compensation map), 11 bytes
AFE snapshot (`0x863e`), 8 bytes `0x20000904`, 13 bytes `0x20000884` (per-line values), 8 bytes `0x2000037a`, 8
bytes `0x20000370`; mode 1: 104 bytes `0x2000044c`, 104 zero bytes, 4 diagnostic bytes (`0x8690`), 42 bytes
`0x200008be`, 8 + 8 bytes as in mode 4; mode 5: the int16 map `0x20000668` as 104 low bytes then 104 high bytes,
4 diagnostic bytes, 42 bytes `0x20000896`, 8 + 8 bytes. Then INT low, flag bit 6 cleared. A missing host request
skips the dump (timeout) **[C]**. Meaning of the arrays: G-SIG-4.

### 9.3 Mode 6 stream (`0x8452`)

**[C]** for the sequence, **[I]** for the physical meaning (factory test style). Entry: INT low, `0xb6e6`, `0x83f6`
(all TX pins mode 1, map `0x200007d0` cleared). Per loop, while the mode is 6: timer reload, watchdog fed, tick 0,
AFE loader callback (or `0xb4d8`), `0x4000106e = (cfg[0x90] & 0x7f) * 0x201`, `0x4000108c` = 0, `cfg[0x90]` bit 7
→ `0x40001086 = 0x81`, `0x4000106c &= ~4`; frame types `0xAB`, `0xCD`: two full scans `0x82be(0)` (AFE set B into
`0x20000668`) and `0x82be(1)` (set A into `0x20000398`); type `0xAB` then stores `0x20000398 - 0x20000668` into
`0x20000668`; types `0xCD`, `0xEF`: per-channel test `0x80c6` into a stack buffer of `(cfg[3] + cfg[4] + 4) * 2`
bytes (8 instead of 4 when `cfg[7] >= 5`). Transfer `0x8b1c`: INT high, wait for the host's two bytes `0x12 0x14`
(type `0xAB`), `0x12 0x15` (`0xCD`) or `0x12 0x16` (`0xEF`), then one read stream: `0xAB`: 208 bytes (int16 map);
`0xCD`: 208 bytes `0x20000668`, 208 bytes `0x20000398`, the channel buffer; `0xEF`: the channel buffer. INT low.
Leaving: any `0xD1xx` command that sets another mode (the normal I²C handler runs between frames).

## 10. Boot loader protocol (host side)

The boot loader itself was not dumped (section 2); everything here is the vendor driver's sequence, our tool and
measurements. Sources: vendor `cst2xx_check_code` at `Image` offset `0x6342f0`, read twice independently
(`local/touchfw-second-reader.md`), and `tools/touchfw/cstfw.c` **[C]**.

| Step | Bus traffic | Timing / handling |
|---|---|---|
| reset | reset line low 10 ms, high | wait 10 ms (`cstfw`: 12 ms) |
| enter | write `A0 01 AA` | wait 6 ms |
| check | read `0xA003` (1) = `0x55` | repeat enter + check up to 30 times without a new reset |
| clear key | write `A0 06 00` | result ignored by the vendor |
| page select (15 pages) | write `A0 14 <off & 0xff> <off >> 8>`, off = `0x0000, 0x0200, ... 0x1C00` (byte offset, low byte first) | |
| data | 128 writes `<A0> <18 + 4k> d0 d1 d2 d3`, registers `0xA018 + 4k` up to `0xA214` | |
| program | write `A0 04 EE` (erase + program the page) | wait 600 ms |
| page ack | read `0xA005` (1) = `0x55` | up to 10 tries 100 ms apart |
| finish | write `A0 01 00`, write `A0 03 00` | `A0 03 00` result ignored; wait 10 ms |
| checksum | read `0xA000` (1) = `0x01`, read `0xA008` (4, LE) = image `[0x1DFC]` | vendor polls `0xA000` every 2 ms while 0 or unreadable |
| exit | write `A0 06 EE` | wait 100 ms |
| reset | reset low 10 ms, high | wait 30 ms |

Vendor handling: every transaction retried up to 5 times in the I²C helpers; a failed boot entry, page or `A0 01 00`
/ `A0 06 EE` restarts from the reset (5 outer attempts); a checksum failure ends the update without retry; the
decision before an update reads `0xD049` (logged only), `0xD20C` (equal → no update) and `0xD208` (chip version
higher → no update) **[C]**. `cstfw` sends the same bytes; differences are listed in `touch-controller.md`, "Tools"
**[C]**.

Measured on the development panel **[C]**: boot mode is reached from reset (`0xA003 = 0x55`); before any
programming `0xA000 = 0x01` and `0xA008` = the checksum of the flash content (`0x99630e41` for the vendor image), so
the boot loader computes it on demand; 86 logged programming runs, all verified, and one live `recover` after a
refused flash (2026-11-27) (`local/touchfw-flash-count.txt`, issue #7).

Why recovery works: the image covers all of `0x0000-0x1DFF` and the updater rewrites every page, so the code that
receives the pages is not in them; the application has no `0xA0xx` decode; boot entry happens before the
application runs and the vendor retries from page 0 after a failed page **[C]**. Open: how long after reset `A0 01
AA` is accepted (G-BOOT-3), whether a bad checksum stops the application from starting (G-BOOT-2), the meaning of
`A0 06 00/EE`, `A0 01 00`, `A0 03 00` (G-BOOT-6), endurance (G-BOOT-7), boot loader location (G-BOOT-1).

## 11. Signal pipeline (structure only)

Per frame: short baseline scan `0xcb88` → main scan `0xc2c8` (IRQ3-chained line conversions, row callback
`0x0e94` per line, `cfg[0x99]` passes) → `0xd0ba` reference minus raw in `0x20000668` → `0x068a` noise statistics
and per-line correction → `0xcee8` drift → `0xb022` detection (`0xae7c` → `0xad54` local maxima → `0xa344`
centroid and pixels, with `0x068a` again as hook) → `0xd49e` period → flash tracker `0x12e0` (ROM `0x9cb4` cost,
`0x9ad0` assignment, `0x98ac` update, `0x95a4` smoothing) → `0x894c` report. The algorithms, constants and
measured effects are in [touch-firmware-algorithms.md](touch-firmware-algorithms.md), the configuration bytes in
[touch-firmware-config.md](touch-firmware-config.md), the AFE registers in the
[reference](touch-firmware-reference.md#mmio-register-map).

## 12. Route A: the ROM contract

What a new flash application must provide and may call. "Args" are r0-r3 (AAPCS); every listed function returns
with `pop {..., pc}` and preserves r4-r7 **[C]**. RAM addresses are the ROM's own unless stated.

### 12.1 What the application must provide

| Item | Requirement | Evidence |
|---|---|---|
| `0x20000ae8` | pointer to a configuration table laid out like `0x1604` (offsets up to `cfg+0x1fb` are read, including the pointer tables at `cfg+0xc8..0x1a7`) | every ROM cfg read goes through it **[C]** |
| `0x20000aec` | report/I²C base, set to the report buffer before `0x894c` | `0x0568` sets it, `0x894c` writes through it **[C]** |
| `0x20000ab4` | `int div(int a, int b)`, signed quotient | called (`blx`) by `0x929e`, `0x95a4`, `0x9cb4`, `0xa14c`, `0xa2f6`, `0xa344`, `0xb9d0`, `0xbd70`, `0xc438`, `0xd0ba` **[C]** |
| `0x20000ab8` | `int mod(int a, int b)`, signed remainder | `0x9fb0`, `0xa344`, `0xcee8` **[C]** |
| `0x20000abc` | edge correction `int edge(?, r1, r2 = int16 *, r3 = int16 *, [sp] , [sp+4])`, returns 0..256 | `0xa344` (`blx r5` at `0xab3e`); vendor `0x0aa8` reads `cfg[0x5b..0x5e]` **[C]** signature from the vendor callback, **[I]** semantics |
| `0x20000ac0` | row callback `void row(int16 *samples, int line, uint64_t *next_mask, ?)`; 0 → ROM default `0xbd70` | `0xc20e`, `blx r3` at `0xc27c` **[C]** |
| `0x20000ac4` | AFE loader `void afe(void)`; 0 → ROM `0xb4d8` (which writes `0x40001082 = 0x202/0x222` instead of `0x102/0x122`) | `0x8490`, `0xb3e4` **[C]** |
| IRQ1 | increment `0x20000aa0`; feed `0x40000204` while it is below 24; ack `0x40000202` | `0x00fa` **[C]** |
| IRQ3 | `0x40001084 |= 0x80`, then `0xcfe4` | `0x0136` **[C]** |
| IRQ4 | if bit 6 of `0x20000ab0`: set bit 7 and clear bit 7 of `0x40002002`; else own slave handler | `0x014a`; the polled routines `0x8534`/`0x85cc` wait on bit 7 **[C]** |
| RAM | do not place data in `0x20000370-0x20000aef`; keep the stack below `0x20000370` | every ROM RAM literal lies in that range **[C]** |
| init order | as `0x01ce`: pointers and callbacks, then `0x8e2c`, `0x8e92`, `0xb4b4(60)`, `0x8d80`, `0x8f8e`, INT pin, `0x8fbc` | **[C]** vendor order; other orders untested |

### 12.2 Functions the vendor application calls

| Function (veneer) | Args → return | Reads / writes (RAM) | Peripherals | Callbacks | Notes |
|---|---|---|---|---|---|
| `0x8e2c` (`0xdfe8`) | — | writes slots `0x20000930+`, `0x20000a60`, `0x20000a66`, `0x20000a71`, mode `0x20000ab2` = 0 | — | — | init **[C]** |
| `0x8e92` (`0xdfe0`) | — | clears flags `0x20000ab0` (all bits), `0x20000ab1` bits 0-2; resets `0x20000a1a` = `cfg[0]`, `0x20000a1b` = 1, `0x20000a1e` = `cfg[0x6b]`, tick = 1, others 0 | — | — | init; end of every recalibration **[C]** |
| `0xb4b4` (`0xdfd8`) | r0 = period units | — | timer `+0`, `+2`, `+4`, `+0x0a` | — | **[C]** |
| `0x8d80` (`0xdfd0`) | — | — | `0x40000024/28`, GPIO `+1..+5`, I²C `+0`, `+2`, `+0x0c`, `+0x48` | — | I²C slave set-up **[C]** |
| `0x8f8e` (`0xdfc8`) | — | — | `0x40000020/24`, `0x40000200`, `0x4000103a`, `0x40001090` | — | **[C]** writes |
| `0x8fbc` (`0xdfc0`) | — | — | NVIC | — | enables interrupts **[C]** |
| `0x8e12` (`0xdfb8`) | — | tick = 0 | timer, watchdog | — | frame start **[C]** |
| `0xb6e6` (`0xdfb0`) | — | — | AFE `0x103c/3d/6c/80/84/88`, RX pins | — | **[C]** |
| `0xb3d0` (`0xdfa8`) | — (acts only if flag bit 0) | via `0x8e92` as above; `0x20000a21`, `0x20000aca`; per-node/line offsets | timer (60 units), AFE | `+0x14` | **[C]** |
| `0xca68` (`0xdfa0`) | — | `0x20000896-0x20000904`, `0x20000a1d/1e/31/4c/50/67`, tick | AFE | `+0x04` | vendor: not called (`cfg[0x21]` = 0) **[C]** |
| `0xcb88` (`0xdf98`) | — | `0x20000a24`, `0x20000ab1` | AFE incl. `0x40001094` | — | **[C]** |
| `0xc2c8` (`0xdf90`) | — | raw `0x20000668`, masks `0x20000a38-0x20000a44`, `0x20000aa8`, `0x20000aca`, `0x20000a1b` | AFE, pins | `+0x10` (row), `+0x04` | needs IRQ3 enabled **[C]** |
| `0xd0ba` (`0xdf88`) | — | `0x20000668` in place, `0x20000a16/18/1a/2c/2e/30/31/40/44/54/58`, parity bit `0x20000ab1` | — | `+0x04` | **[C]** |
| `0xcee8` (`0xdf80`) | — | `0x20000a16/18` and the reference | — | `+0x08` | **[C]** |
| `0x9116` (`0xdf68`) | — | `0x20000a60-0x20000a66` | — | — | returns at once when `cfg[7]` = 0 **[C]** |
| `0xb022` (`0xdf60`) | r0 = hook `void (*)(void)` or 0 | flag bits 1/2, `0x20000a1d/1f/20/22/5d/60`, slots | — | `+0x04`, `+0x08`, `+0x0c`, hook | stack 496 bytes **[C]** |
| `0xd49e` (`0xdf58`) | — | `0x20000a1d/1e/31`, tick | — | — | **[C]** |
| `0x9378` (`0xdf48`) | — → `0xff`, `0xfe`, 0 or a gesture code | `0x20000a71-0x20000a8a` | — | `+0x04` | `0x096c`: `0xff` → idle period and slot ids reset; a code whose bit is set in the mask word `cfg+0x1f8` → `0x20000a71` = 0 (report) **[C]**; gesture names **[U]** |
| `0x894c` (`0xdf40`) | — | writes the report at `[0x20000aec]` | — | — | **[C]** |
| `0x887a` (`0xdf38`) | — → 1 = suppress report | `0x20000a68`, mode (4 → 3) | polled I²C, INT | — | blocks up to the poll timeouts **[C]** |
| `0x8452` (`0xdf28`) | — (returns when mode != 6) | see 9.3 | AFE, timer, I²C, INT | `+0x14` | **[C]** |
| `0xcfe4` (`0xdf20`) | — (IRQ3 only) | `0x20000a1c`, `0x20000aa8/ac`, `0x20000ab1` bit 0 | AFE | — | **[C]** |
| `0x8a28` (direct) | r0 = low byte of `0xD1xx` | flags, mode, `0x20000a70` | timer, `0x40000000`, AIRCR | — | **[C]** |
| `0x8f4a` (direct; also `0xdf30`) | r0 = GPIO bit | — | GPIO `+6..+9`, SCR, NVIC | — | **[C]** |
| `0x95a4`, `0x98ac`, `0x9ad0`, `0x9cb4` (direct) | tracker pieces (signatures in the [algorithms](touch-firmware-algorithms.md)) | slots `0x2000093e+` and stack | — | `+0x04` | **[C]** |
| `0xd516` (direct; also `0xdf78`) | r0 = units | — | — | — | busy loop, interrupts stay enabled **[C]** |

Unused by the vendor application: `0xdf18` → `0x8c44` (ROM I²C engine), `0xdf50` → `0x9e9c` (ROM tracker; the flash
tracker `0x12e0` replaces it), `0xdf70` → `0xcdf4` (sets the recalibration flag from masks `0x20000a4c-0x20000a58`;
purpose **[U]**) **[C]**. `0x8690` and `0x88ce` are called only from the dead flash function `0x0c32` (G-DOC-1)
**[C]**. The complete function list with callers is in the [reference](touch-firmware-reference.md#function-catalogue).

### 12.3 RAM the ROM depends on

All ROM RAM literals lie in `0x20000370-0x20000aef` **[C]**; the ROM also writes through `0x20000aec` and reads
through `0x20000ae8`. Large blocks: `0x20000398`, `0x2000044c`, `0x200005b4` (13 x 8 byte maps), `0x20000668`
(int16 13 x 8), `0x200007d0`, `0x20000884`, `0x20000890+` (statistics), `0x20000930+` (slots), `0x200009f0-0x20000aef`
(state). Which of them the ROM reads before writing is part of G-BOOT-4 / G-ROMAPI-2; the safe rule is to zero
`0x20000370-0x20000aef` before `0x8e2c` **[I]**.

### 12.4 Preconditions

- Interrupts: the main scan waits with `wfi` for IRQ3 (`0xc24e`); `0x0470`-style waits need IRQ1; the polled I²C
  routines need IRQ4 to set flag bit 7 **[C]**.
- Mode byte `0x20000ab2` must be valid; `0xc0fc` aborts a scan when it becomes 6 **[C]**.
- The configuration pointer tables must point at the right pin and result registers (`cfg+0xc8` TX, `cfg+0x128`
  RX, `cfg+0x150` RX results/offsets, `cfg+0x178`/`cfg+0x188` keys) **[C]**; a wrong pointer makes the ROM write
  arbitrary MMIO.

### 12.5 Stack

Initial SP `0x2000036c`, nothing references `0x20000070-0x2000036b` **[C]**. Static worst path from `main`: 544
bytes (`0x03ba` 8, `0x02d8` 24, `0xdf60` 8, `0xb022` 16, `0xae7c` 104, `0xa344` 352, `0xa2f6` 24, divide
callback 8) **[C]** frame sizes from `push`/`sub sp`, **[I]** that this is the worst. Exceptions add 32 bytes per
level plus the handlers (IRQ3 about 108, IRQ4 about 84); IRQ3 does not occur during detection, so the realistic
peak is about 660 of 764 bytes **[I]** (G-MEM-2).

## 13. Report rate

The first draft's recommendation ("halve `cfg[0xb4]`") was wrong and must not be acted on **[C]** measured:
`cfg[0xb4]` = 170 made reporting slower (median interrupt interval about 17.8 → 26.4 ms) and the panel nearly
unusable; on that image `info` read `0xD204` as `01 00 00 00` although its trailer is unchanged (the image differs
from the vendor image only at `0x16b8-0x16b9` and the checksum word), so `cstfw flash` refused and `recover` was used
(G-I2C-4); `cfg[0xb4]` = 320 produced watchdog resets (issue #7). What the code says about the rate **[C]**: a frame
lasts at least `0x20000a1e` periods from its start (section 7), i.e. about 9.1 ms while touched with the vendor
`cfg[0x6b]` = 9, so about 110 reports/s is the ceiling, matching the 110 frames/s measured after every lift; 120 Hz
needs `cfg[0x6b]` <= 8 and shortens the watchdog window (24 periods). The measured rates, the configuration series
and the development image S are in [touch-controller.md](touch-controller.md); changes are driven by measurement,
one small step at a time.

## Corrections in this revision

Against the revision of 2026-12-01 morning (and older documents), each settled from the binaries:

| Was | Is | Evidence |
|---|---|---|
| "the application also calls ROM internals directly: `0x8690, 0x88ce, ...`" | live direct calls are `0x8a28`, `0x8f4a`, `0x95a4`, `0x98ac`, `0x9ad0`, `0x9cb4`, `0xd516`; `0x8690`/`0x88ce` only from dead `0x0c32` | callers in the listing **[C]** |
| `0xdf68 → 9116` "gesture" | touch-key handler (returns when `cfg[7]` = 0); gesture is `0x9378` (`0xdf48`) | `0x911c` **[C]** |
| `0xdfd8 → b4b4` "AFE/timer loader" | tick/watchdog timer reload only | `0xb4b4` touches only `0x40000200-0x4000020a` **[C]** |
| "mode 0 → per-frame loop; mode 6 → stream" (as the whole state machine) | the frame loop runs in every mode but 6; modes 1-5, 7, A-C differ only in publish, INT and dumps | `0x03b2`, `0x887a` **[C]** |
| frame loop order without `0x025c`; `0x068a` once per frame | `0x025c` every frame; `0x068a` two or three times (hook inside detection) | `0x0318`, `0xaf1a` **[C]** |
| "the first five frames scan all lines" | frames since the last `0x8e92` (init or recalibration) | `0x8f20`, `0xc11a` **[C]** |
| `0x172c` table "8 RX channels" read at `+2` | `cfg+0x128` (`0x172c`) are the RX pin registers; results come from `cfg+0x150` (`0x1754`) pointers `0x40001064, 0x40001040...` at `+2` | `0xb75a`, `0xb81a` **[C]** |
| `D10E` "arms the watchdog" | also sets `0x2000006c`, which stops the frame loop in `wfi` | `0x0df4`, `0x04ec` **[C]** |
| `0xd516` "absolute time unknown"; elsewhere "5000 ≈ 5 ms" | 233 cycles per unit; 5000 ≈ 50-73 ms at 16-24 MHz | instruction count **[C]**, clock **[I]** |
| `0xD040`: "6 bytes counter + 16-bit sum + `0xA5`" | 4 counter bytes and the 16-bit sum `0xA5 + b0..b3`; snapshot at address write | `0x0dfc` **[C]** |
| `0xD049` "customer id" | bits 16-31 of the second frame counter | `0x04d6` **[C]** |
| ROM-read window "stateless" | stateless and not write-protected | trampoline bytes **[C]** |
| "`cfg[0xb4]=170` changed the `0xD204` id" | the trailer was unchanged; one `info` read returned `01 00 00 00` | byte diff, flash log **[C]** |
| scatter table described as part of start-up | never executed; `.bss` not zeroed by the application | `0x0434` **[C]** |

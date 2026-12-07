# CST226SE touch firmware: architecture, control flow and the ROM contract

How the firmware of the Hynitron CST226SE touch controller (Sonoff NSPanel Pro 86) is built and how it runs:
memory regions, image format, reset, the state machine and its modes, the main loop, interrupts, timers and
power states, the I²C slave and its command set, the `0xA0xx` boot loader as seen from the host, and the contract
of the ROM runtime library for a new flash application ("route A"). Revision of 2026-12-01, static analysis plus the read-only panel session of 2026-12-01 (PR #45);
it replaces the revision of the same morning (six reviews) and keeps its corrections. What changed is listed in
[Corrections in this revision](#corrections-in-this-revision).

Vendor sources used below (public, none of their files is in this repository; every statement taken from them is
tagged **[I]** "vendor-documented" unless the binary confirms it): the current Hynitron driver `hyn_cst226se.c`
([source](https://github.com/erd-yunmu/ubuntu-ebf-rk3588/blob/22.04-panfrost/kernel-6.1/drivers/input/touchscreen/hyn/hyn_chips/hyn_cst226se.c), the same file ships in several BSPs), the Hynitron porting manual "海栎创触摸芯片移植手册 v3.5" (Hynitron touch chip porting manual)
(2022-07-01, Chinese; [PDF in the SensorLib history](https://github.com/lewisxhe/SensorLib/blob/e9de09593f2aa4af2acd6bd6dc5b46e31d7b6e4c/datasheet/%E6%B5%B7%E6%A0%8E%E5%88%9B%E8%A7%A6%E6%91%B8%E8%8A%AF%E7%89%87%E7%A7%BB%E6%A4%8D%E6%89%8B%E5%86%8C-v3.5-20220701(1).pdf)), the Hynitron V3.x multi-chip framework
([source](https://github.com/radxa/allwinner-bsp/tree/cubie-aiot-v1.4.6/drivers/input/ctp/hynitron)) and the older Rockchip `hyn_cst2xx.c` ([source](https://github.com/rockchip-linux/kernel/blob/develop-6.1/drivers/input/touchscreen/hyn_cst2xx/hyn_cst2xx.c)).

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
   only after every register window has missed) became `bl 0x1980`; a 32-byte stub in the zero padding
   (`0x1980-0x199f`, pool word `0x00000e85` at `0x199c`; 28 of its bytes differ from the padding, all within `0x1980-0x199d`; `0x198e`, `0x1998`, `0x199e`, `0x199f` are zero in the stub too)
   maps register `0xC000 + page` (`page = 0..0x3FF`) to read base `page << 6`, index 0, so a read returns up to 64
   bytes at absolute address `page * 64`. Only `0x0e6c-0x0e6f`, `0x1980-0x199d` and the checksum word differ from the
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
| Unknown | `0x1E00-0x7FFF` | not referenced by any code; `0x1E00-0x1E30` (49 bytes) is readable through the `0xD1F0` window with an 81-byte read (8.2). Read on 2026-12-01 **[C, measured 2026-12-01, PR #45]**: the word `0x200009fc`, the word `0x00000055`, then Thumb code from `0x1E08` that sums words read through a controller (`str r0, [r2, #8]; ldr r4, [r2]`) starting from `0x55` and sets a status byte to 1 when the sum equals the word at the end: the boot loader's checksum routine (`0xA000`/`0xA008`), so the boot loader lives in flash above the application **[I]** | G-MEM-3 **[U]** |
| ROM runtime library | `0x8000-0xDFFF` | scan engine, touch pipeline, report builder, `0xD1xx` dispatcher, peripheral set-up, veneer table `0xDF18-0xDFEF` | dump **[C]** |
| Boot loader | not in the dump | `0xA0xx` protocol | absence: no `0xA0xx` decode, no `0x55` checksum seed, no `0x1DFC`/`0x1E00` constants in the dump **[C]**; location: probably flash from `0x1E00` (a checksum loop seeded with `0x55` found there on 2026-12-01, see the row below) **[I]**, the rest G-BOOT-1 **[U]** |
| SRAM | `0x20000000-0x20000AEF` used | application `0x20000000-0x2000036F` (incl. stack), ROM `0x20000370-0x20000AEF` | literal pools and the scatter table **[C]**; size G-MEM-1 **[U]** |
| Peripherals | `0x40000000` system, `0x40000200` timer, `0x40001000` GPIO, `0x40001010-0x40001094` analog front end (AFE), `0x40002000` I²C slave | | every access in [reference](touch-firmware-reference.md#mmio-register-map) **[C]** |
| Cortex-M0 system | NVIC `0xE000E100/180/400`, SCB `0xE000ED0C` (AIRCR), `0xE000ED10` (SCR) | | **[C]** |

The ROM never addresses the configuration table directly; its reads of the main table go through the pointer at
`0x20000ae8` and its reads of the five sub-tables through the pointers `0x20000a8c-0x20000a9c`, all set by the
application **[C]** (no `0x16xx-0x19xx` literal in the ROM). The full RAM map is in the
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
| `0x1604-0x194f` | configuration: main table `0x1604` (`cfg[0x00..]`, pointer `0x20000ae8`), pointer tables at `cfg+0xc8/0x128/0x150/0x178/0x188` (pin and result registers), sub-tables `0x1804`, `0x1824`, `0x1836`, `0x1848`, `0x1924` (pointers stored by `app_init` `0x01ce`), gesture mask word `0x17fc` | byte by byte in [touch-firmware-config.md](touch-firmware-config.md) **[C]** |
| `0x1950-0x196f` | Keil scatter-load region table (two 16-byte rows) | unused at run time (3.3) **[C]** |
| `0x1970-0x1dd3` | zero, unreferenced | free for code; S uses `0x1980-0x19a3`, the ROM-read trampoline used `0x1980-0x199d` (they collide if combined) **[C]** |
| `0x1dd4-0x1de3` | markers `5b 5a 35 35 a5 a5 ca ca 88 77 66 55 44 33 22 11` | no code reads them; host-readable through the `0xD220` window (`0xD234-0xD240`, a longer read continues) and, for the last four, `0xD1F0-0xD1F3` **[C]** |
| `0x1de4-0x1dff` | trailer: see 3.2 | |

### 3.2 Trailer and who checks it

| Offset | Bytes (vendor) | Field (vendor names from the porting manual and `hyn_cst226se.c` **[I]**) | I²C | Checked by |
|---|---|---|---|---|
| `0x1de4` | `0d 00 08 00` | 13 TX, 8 RX lines: `0xD1F4` NTX, `0xD1F6` NRX, `0xD1F7` key count (0); `0xD1F5` unnamed (0) | `0xD1F4` | `cstfw` (identity, 20 bytes `0x1de4-0x1df7`) **[C]** |
| `0x1de8` | `e0 01 e0 01` | 480 x 480: u16 resX at `0xD1F8`, u16 resY at `0xD1FA` | `0xD1F8` | `cstfw`; mainline `cst3xx` probe reads the resolution **[I]** |
| `0x1dec` | `dc 5f ca ca` | check code `0xcaca5fdc`. The manual documents `0xD1FC` as `0xCACA << 16 \| BOOT_TIMER` ("boot-loader time") **[I]**; in this firmware the low half is the constant `0x5fdc` from flash, not a timer, because the `0xD1F0` window serves flash bytes **[C]** (`0x0d58`, 8.2) | `0xD1FC` | `cstfw`; mainline compares the high half with `0xcaca` (`ic_chkcode 0xcaca0000` in `kernel/patches/0002-...`) **[C]** |
| `0x1df0` | `02 03 00 00` | unknown; vendor drivers do not use `0xD200` either **[I]** | `0xD200` | `cstfw` **[C]**; meaning **[U]** |
| `0x1df4` | `01 4b a8 00` | u16 project id `0x4b01`, u16 chip type `0x00a8` (the vendor driver's trailer at `0x1DF4`: `project_id`, `ic_type` = `0x00A8`, `fw_version`, checksum **[I]**, matching this image **[C]**; `0xA8` = 168 is the CST226SE chip type of the old Rockchip driver **[I]**) | `0xD204` | `cstfw` **[C]** |
| `0x1df8` | `01 00 00 03` | version `0x03000001` (LE); `0xA5A5A5A5` means "no firmware" in the vendor driver **[I]** | `0xD208` | vendor driver: no update if the chip's version is higher **[C]** |
| `0x1dfc` | `41 0e 63 99` | checksum `0x99630e41` (LE) | `0xD20C` | vendor driver (equal = no update), `cstfw --current-checksum`, boot loader result `0xA008` after programming **[C]** |

The application serves these rows from flash, never computes them; neither the application nor the ROM reads them
for its own use **[C]** (the only trailer-relative constants are the window bases `0x1de0`/`0x1dc0` built in
`0x0d58`). Whether the boot loader checks any row or the checksum before starting the application is G-BOOT-2 /
G-BOOT-5 **[U]**.

**Checksum** = `0x55` + the sum of the 1919 little-endian 32-bit words at `0x0000-0x1DFB` (the first 7676 bytes),
modulo 2^32 **[C]** (`tools/touchfw/cstimg.py` `checksum`, `cstfw.c` `image_checksum`, both checked against the
vendor image again on 2026-12-01; the vendor driver computes the same, `hyn_sum32(0x55, fw, (len - 4) / 4)`
**[I]**, and it also matches the sample image `cst226se_fw.h` shipped with that driver (checked 2026-12-01, touch-controller.md "Public vendor sources"); the boot loader returns the same value at `0xA008`, and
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
- `.data` (`0x20000000-0x2000000f`) is initialised by hand in `app_init` `0x01ce` (`0x0206-0x021c`: bytes 1-5, half
  word 6, word 12 to 0, half word 8 to 1000) **[C]**; byte `0x20000000` is not set there, it is zeroed by the frame
  loop at `0x0346` before its first use **[C]**.
- The stack is the region below the initial SP: `0x20000070-0x2000036b` (764 bytes), referenced by nothing else
  **[C]** for the references, **[I]** for the intended size (section 12.5).

### 3.4 Rules for a new image (route A)

- Keep the 20 trailer bytes `0x1de4-0x1df7` or `cstfw` refuses the image (identity check) **[C]**; keep or raise the
  version word as needed (the vendor Android kernel re-flashes its own image when the version is not higher and
  the checksum differs) **[C]**.
- Recompute the checksum word **[C]**. The whole 7680 bytes are programmed, so nothing survives a flash **[C]**.
- Code may use `0x0054-0x1dd3` freely. The configuration may move: the ROM finds the main table only through
  `0x20000ae8` and the five sub-tables only through the pointers `0x20000a8c-0x20000a9c` **[C]** (no
  `0x16xx-0x19xx` literal in the ROM), so both must be set to the moved addresses (12.1); within the main table
  the ROM reads fixed offsets from `0x20000ae8` (section 12).

## 4. Reset, initialisation, main

Reset → `reset_handler` `0x0434` → `main` `0x03ba` → `app_init` `0x01ce`, then the mode dispatcher **[C]**. HardFault `0x0428` writes
`0x05fa0004` to AIRCR (`SYSRESETREQ`) and spins, so any fault restarts the chip from flash **[C]**.

`app_init` `0x01ce`, in order **[C]**:

1. `0x20000ae8` = `0x1604` (configuration pointer); `0x20000a8c..0x20000a9c` = `0x1836, 0x1848, 0x1924, 0x1804,
   0x1824`; `0x20000aec` = `0x20000010` (I²C window base).
2. Callback slots: `0x20000ab4` = `0x045d` (signed divide), `0x20000ab8` = `0x0465` (signed modulo),
   `0x20000abc` = `0x0aa9` (edge correction), `0x20000ac0` = `0x0e95` (row callback of the main scan),
   `0x20000ac4` = `0x0181` (AFE loader).
3. `.data` by hand (3.3); `0x40001036` = `0xf0` **[C]** (meaning G-AFE-1 **[U]**); I²C status bytes `0x2000005c`
   (`0xD04C`) = `0xa8`, `0x2000005b` (`0xD04B`) = 0, `0x20000056` (`0xD046`) = 2, `0x20000055` (`0xD045`) = 3;
   the last is only an initial value: `0xD045` is the low byte of the `0xD040` check sum and is overwritten at the
   first `0xD040` address write (`0x0e32`).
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
| 1 | `0x02ee` | `frame_start` `0x8e12` (`0xdfb8`): tick byte `0x20000aa0` = 0, watchdog counter `0x40000204` = 0, timer reload with period `0x20000a1e` |
| 2 | `0x02f2` | frame counter `0x2000000c` += 1 (served at `0xD040`); if `0x2000006c` (set by `D10E`) then tick = 24 (watchdog no longer fed) |
| 3 | `0x0306` | `prescan_setup` `0xb6e6` (`0xdfb0`): per-frame AFE set-up and one conversion |
| 4 | `0x030a` | if flag bit 0: `0x20000065` = `0x55` (next empty frame sends a release report) |
| 5 | `0x0314` | `recal` `0xb3d0` (`0xdfa8`): calibration, only when flag bit 0; ends in `state_reset` `0x8e92`, which clears **all** flag bits |
| 6 | `0x0318` | flash `row_spread_stat` `0x025c` → `0x20000001` |
| 7 | `0x0326` | `secondary_scan` `0xca68` (`0xdfa0`), only if `cfg[0x21]` != 0 (vendor 0) |
| 8 | `0x032a` | if `cfg[0x21] >> 4` != 0 and `0x20000a1e` != `cfg[0x6b]`: skip to step 18 (no scan); with `cfg[0x21]` bit 4 set this skips every frame but one in 33 while idle (5.3) |
| 9 | `0x0342` | `noise_listen` `0xcb88` (`0xdf98`): `cfg[0x10]` (8) conversions with the TX drive bits cleared, per-column min/max for `noise_classify` `0xb9d0` (algorithms 3) |
| 10 | `0x0346` | `0x20000000` = 0, `main_scan` `0xc2c8` (`0xdf90`): pass 0 runs `noise_classify` `0xb9d0`, the row callback `cb_row` `0x0e94` runs per converted row |
| 11 | `0x034e` | flash `raised_map_counter` `0x04f2` |
| 12 | `0x0352` | `ref_minus_raw` `0xd0ba` (`0xdf88`): difference `ref - raw`, forced rows, row common mode, threshold adaptation |
| 13 | `0x0356` | flash `noise_stat_cm` `0x068a`: noise statistics and per-row common-mode correction |
| 14 | `0x035a` | `0x20000a49` = 1; INT: mode 0 → INT high (released); mode 2 → INT low |
| 15 | `0x038c` | flash `proximity` `0x09fc` (inactive unless the host wrote `0xD04B`) |
| 16 | `0x0390-0x039e` | `baseline_drift` `0xcee8`, `key_handler` `0x9116`, `detect` `0xb022(0x068b)`, `frame_period` `0xd49e` |
| 17 | `0x03a2-0x03a6` | flash `tracker` `0x12e0` (skipped in mode 5), flash `gesture_post` `0x096c` (does nothing while `0x20000a71` = 0, see 9.2) |
| 18 | `0x03aa` | flash `publish` `0x0568` |
| 19 | `0x03ae` | flash `frame_wait` `0x0470`: wait for the tick, sleep handling, second counter |

`0xb022` passes `0x068b` on to `0xae7c` as a hook, but `0xae7c` calls it (`blx` at `0xaf1a`, skipped when the hook
is 0: `0xae80: mov lr, r1` and `0xaf14-0xaf18: mov r0, lr; cmp r0, #0; beq 0xaf1c`) only in its second mode: with its first argument 0 it branches past the map rebuild and the hook (`0xaec8: ldr r0,[sp,#0x4c]; cmp r0,#0;
beq 0xaf44`). `0xb022` calls `0xae7c(0, hook)` every frame (`0xb05c`) and `0xae7c(1, hook)` only when `0x20000a5d >=
10` (`0xb062-0xb06e`); `0x20000a5d` is written only by `0x8e92` (0) and `0xa23e`, which `0xb022` calls only when
`cfg[0x22]` != 0 (`0xb072-0xb07c`, vendor 0). So in the vendor configuration `0x068a` runs once per frame, from
`0x0356` **[C]** (found by the touch-panel expert; round 1 of this document said two or three times, which was
wrong). Consequences: the palm hold-off `0x20000002` counts down once per frame (about 60 frames), and the
correction of `0x068a` is applied once, before detection. Detail in [algorithms](touch-firmware-algorithms.md) 7.3,
7.4 and 10 (G-SIG-9).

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
   report (`D000` = 0, then `D006` = `0xAB`, then `D005` = 0; the store order **[C, step-5 behaviour review
   2026-12-07]**), clear both markers and pull INT low in mode 0 (high in other
   modes). Otherwise nothing. `0x20000a1d` (`quiet_frames`) counts frames without a detected touch, so with the
   track hold of `cfg[0x2d]` - 1 frames the count-0 release follows two frames after the frame that reports the
   point with event 0 (algorithms 12.5, 16) **[C]** arithmetic.
4. Report wanted: `0x20000064` = `0x55`. While the palm hold-off `0x20000002` != 0 (mode 0) only its values 59
   and 1 produce an empty report (`D000 = 0xAB`, `D001-D005 = 0`, `D006 = 0xAB`) with an INT low pulse of
   `0xd516(100)`. Otherwise wait for the host's acknowledge (`D000 == 0xAB`) for at most 37500 passes
   (`0x064c`, literal `0x0888`), set `0x20000aec` = `0x20000010`, build the report with ROM `0x894c`, pull INT low
   in mode 0 (high in other modes).

The report format is in section 8.4.

### 5.3 Idle scan skipping with `cfg[0x21]` bit 4 (vendor off)

With `cfg[0x21]` = 0 (vendor) none of this runs. With bit 4 set (for example `0x10`) the frame loop scans only one
frame in 33 while nothing wakes it **[C]** read, matching behaviour runs on both images, which show a full frame
(scan, `detect`, `frame_period`) at frames 32, 65, 98, ... counted from the first `frame_start` as 0:

1. Frame 0: `recal` ends in `state_reset` `0x8e92`, which sets the period `0x20000a1e` = `cfg[0x6b]` (`0x8f18`),
   `quiet_frames` `0x20000a1d` = 0, `period_hold` `0x20000a31` = 0 and `frames_since_reset` `0x20000a1b` = 1
   (`0x8f20`).
2. `secondary_scan` `0xca68` (step 7), while `0x20000a1b` = 1, sets `0x20000a1e` = `cfg[0x6a]` (idle period, 12;
   `0xcb12-0xcb42`). `0x20000a1b` is incremented only by `main_scan` (`0xc30c-0xc314`), so it stays 1 through every
   skipped frame.
3. `secondary_scan` ends with `sec_helper_a` `0xc318` (`0xcb7a`). Only with `cfg[0x21]` bit 4 (`lsls r0, r0, #0x1b;
   bpl` at `0xc322`) and `0x20000a1e` = `cfg[0x6a]` (`0xc32c-0xc332`) it counts: with `0x20000a31` != 2, if
   `0x20000a50` and `0x20000a4c` (wake masks of `sec_helper_b` `0xc38c`) are 0 and the old `0x20000a1d` != 32, it
   stores `0x20000a1d` + 1 (`0xc354-0xc362`, `0xc374`); otherwise it sets `0x20000a1e` = `cfg[0x6b]`, the tick
   `0x20000aa0` = 1 (the frame does not wait at its end) and `0x20000a31` = 1, leaving `0x20000a1d` as it is
   (`0xc364-0xc370`). With `0x20000a31` = 2 (set by `gesture_post` `0x096c`) it counts to 10 and then clears
   `0x20000a31` instead (`0xc342-0xc352`). While the period is still `cfg[0x6a]` it then idles the AFE
   (`rx_comp_load(0, 0)`, `afe_idle`, `0xc376-0xc386`).
4. Step 8 then skips to `publish` whenever `0x20000a1e` != `cfg[0x6b]`, so frames 0-31 are skipped (they raise
   `0x20000a1d` from 0 to 32), and frame 32, which sees 32, sets the period to `cfg[0x6b]` and runs in full.
5. In that full frame `frame_period` `0xd49e`, with no touch, increments `0x20000a1d` and, because `0x20000a31` = 1,
   sets `0x20000a1e` = `cfg[0x6a]`, `0x20000a1d` = 0 and `0x20000a31` = 0 (`0xd4e6-0xd508`). Frame 33 starts the
   count again from 0 (step 2 no longer writes the period, `0x20000a1b` is now 2, but `frame_period` already did),
   so the next full frame is 65, then 98: one full frame in 33.
6. A touch seen in a full frame (flag bit 2 of `0x20000ab0`, or bit 7 of `0x20000a60`) makes `frame_period` set
   `0x20000a1e` = `cfg[0x6b]` (`0xd4ce-0xd4e2`), and the scan runs every frame until it goes idle again; a wake
   mask from `sec_helper_b` ends the count early.

`0x20000a1e` = `cfg[0x6a]` is what gates the count, so with `cfg[0x6a]` = `cfg[0x6b]` step 8 never skips. With
`cfg[0x21]` bits 5-7 set but bit 4 clear, step 8 skips while nothing restores `cfg[0x6b]` (`sec_helper_a` does
nothing and `frame_period` is not reached in a skipped frame), so the scan would stop after frame 0 **[C]** read,
not run.

## 6. Interrupts

| IRQ | Vector | Handler | Source | Enabled by | Priority | What the handler does |
|---|---|---|---|---|---|---|
| HardFault | `0x0c` | `0x0428` | core | always | fixed | `SYSRESETREQ`, spin **[C]** |
| 0 | `0x40` | `0x00f8` | unknown | never | — | branch to self **[C]** |
| 1 | `0x44` | `0x00fa` | timer `0x40000200` | `0x8fbc` | 0 (highest) | ack (read `0x40000202`, write it back); tick `0x20000aa0` += 1 (saturating at 255); while tick < 24 write 0 to `0x40000204` (feed) **[C]** |
| 2 | `0x48` | `0x011a` | GPIO `0x40001000` | only inside `0x8f4a` | 0 | `0x40001006 &= ~cfg[9]`, `0x40001009 = cfg[9]`, tick = 1 **[C]**; see G-PWR-1 |
| 3 | `0x4c` | `0x0136` | AFE `0x40001080` | `0x8fbc` | `0x80` | `0x40001084 \|= 0x80`, then ROM `0xcfe4` via `0xdf20`: if a scan is active (`0x20000aca`), read the line's results, mark it done in `0x20000aa8`, start the next requested line **[C]** |
| 4 | `0x50` | `0x014a` | I²C slave `0x40002000` | `0x8fbc` | `0x40` | if flag bit 6 (polled mode): set flag bit 7, clear bit 7 of `0x40002002` (mask the IRQ), return; else the slave handler `0x0d58` **[C]** |

Priorities: `0x8fbc` calls `0x8d44(4,1)` and `0x8d44(3,2)` (priority field `(p & 3) << 6`) and enables IRQ 1, 4, 3
(`0x8fe4`, ISER `0xE000E100`) before `cpsie i`; `0x8f4a` enables IRQ2 around its `wfi` and disables it through
ICER `0xE000E180` **[C]**. No SysTick, SVCall or PendSV handler exists **[C]**.

## 7. Timers, watchdog, power

**Timer `0x40000200` (tick).** `timer_load` `0xb4b4(n)` (veneer `0xdfd8`): `0x40000200` = (`0x40000200 & 0x20`) +
`0x88`; `0x4000020a` = `0x8000 | (n << 5)`; read `0x40000202`; `0x40000200 &= ~8`; `0x40000204` = 0 **[C]**. So
the period is `n << 5` timer counts **[C]**; measured idle
and post-lift frame periods (12.07 ms at n = 12, 9.09 ms at n = 9, ratio 0.7556) give about 0.993 ms per unit plus
about 0.15 ms fixed per frame, i.e. a timer clock near 32 kHz **[I]** (G-TIME-2). `frame_start` `0x8e12` rewrites
the reload at every frame start and clears the tick byte **[C]**; that this restarts the period from the frame's
start, so that a frame lasts at least one period, is what the measurements require **[I]** (G-TIME-1). INT
rising-to-rising intervals shorter than the period (6.8-7.7 ms) are explained by scan-length differences between
consecutive frames, not by shorter frames (G-TIME-1) **[I]**.

The period byte `0x20000a1e` **[C]** (`frame_period` `0xd49e`, algorithms 17): `state_reset` `0x8e92` sets
`cfg[0x6b]` (9); a frame with a detected touch (flag bit 2) or a key event (bit 7 of `0x20000a60`) sets
`quiet_frames` `0x20000a1d` = 0 and, if the period was the idle `cfg[0x6a]` (12), switches it to `cfg[0x6b]`; any
other frame increments `quiet_frames`, and when it reaches `cfg[0x8c]` (200) while the period is `cfg[0x6b]`, the
period returns to `cfg[0x6a]` and `quiet_frames` restarts at 0 (`0xd4e6-0xd508`; the same switch happens earlier
when `period_hold` `0x20000a31` is 1, a handshake with `0xd0ba`, algorithms 17). So the 9-unit period
(110 frames/s) holds for 200 frames after the last touch, about 1.8 s. `quiet_frames` is also reset
to 0 by `noise_stat_cm` `0x068a` when a difference node exceeds 60 (`0x0822-0x082a`) and set to `cfg[0x8c]` - 1 by
`detect_core` `0xae7c` when the centroid rejects a large object (`0xafea-0xaff2`); both move the end of the
110 frames/s phase. `app_init` and `recal` `0xb3d0` use 60 units until the next frame start.

Two frames do not wait for the tick at all **[C]**: the first touched frame after idle (`0xd49e` sets the tick byte
to 1 when it switches the period, `0xd4de-0xd4e2`) and the calibration frame itself (`recal` `0xb3d0` runs after
`frame_start` and ends in `state_reset` `0x8e92`, which sets the tick byte to 1 at `0x8f0e`); `frame_wait` `0x0470`
then finds the tick already non-zero. The first frame after `app_init` does wait: `app_init`'s `state_reset` also
sets the tick to 1, but `frame_start` clears it at the start of that frame (`0x8e1e`).

**Watchdog.** IRQ1 writes 0 to `0x40000204` only while the tick count is below 24; a frame that does not finish
within 24 periods (216 ms touched, 288 ms idle, about 1.4 s during recalibration) stops the feed, and the chip
resets **[C]** for the code; **[C]** measured: counter restarts with `cfg[0xb4]` = 320 (issue #7: 6 restarts in
about 28 s with a finger in the second review, a step back by 23 in review 3). The watchdog's own timeout is short
**[C, measured 2026-12-01, PR #45]**: after `D1 0E`, which only loads a 1-unit timer period and sets the tick to 24 (8.2), `0xD040` still
answers 0.6-0.7 ms later and the chip is in reset 1.3-2.5 ms after the command (read-only probes 80, 81, 90,
`docs/touch-readonly-probes.md` §12). So the reset comes one or two timer periods after the last feed
**[I]**, i.e. a frame is reset about 25-26 periods after its start; that `0x40000204` is the watchdog counter and
the exact count stay **[I]** / **[U]** (G-TIME-4). Bit 5 of `0x40000200`,
kept by `0xb4b4`, is set by `0x8f8e` and `D109` and cleared on entry to modes 1-6 (`0x8afe`): it is most likely the
watchdog reset enable, off while the host paces a dump **[I]**. Other places that feed: `0x068a` before its long
delay, `0x8452`, `0xb1ac`, `0xb2bc` **[C]**.

**CPU clock**: the INT-high time is **[C, measured 2026-12-01, PR #45]**, the clock derived from it **[I]**: in mode 1 every third frame offers a dump and, without a host request, waits
100 000 passes of the ROM loop `0x85e0-0x85e8` (`ldrb, lsrs, bne, subs, bne`, 8 cycles at zero wait states) with
INT high (`0x873a` to `0x8866`). The median INT high time over 130 offers was 33.069 ms, i.e. **24.19 MHz** at 8
cycles per pass (a lower bound: ROM wait states would make it higher). Caveat: measured in mode 1, after the dispatcher's `0x40000000` write sequence (7, "Other power and
clock writes"); the mode-0 frame period was unchanged afterwards (12.044 ms), so the timer is not clocked by
whatever that sequence changes, but whether mode 0 runs the CPU at the same clock is not measured (G-TIME-3).

**Busy delay `0xd516(n)`.** `n` outer passes of 38 inner passes; about 233 cycles per unit on a Cortex-M0 with
zero-wait ROM **[C]** for the instruction count. At 24.19 MHz one unit is 9.63 µs; because `0xd516` runs from ROM
like the calibrated loop, that holds even with ROM wait states as long as both loops suffer them alike **[I]**:
`0xd516(100)` about 0.96 ms (palm INT pulse), `0xd516(40)` about 0.39 ms (proximity INT pulse), `0xd516(5000)` about
48 ms (noise path in `0x068a`). Contradiction **[U]**: the host-ack wait `0x0650-0x065c` (flash, 10 cycles per pass,
37500 passes = 375 000 cycles) would take 15.5 ms at 24.19 MHz, but the INT-high excess of issue #7 (second review)
that was read as its timeout is 23.5 ms. Either that excess is not this loop timing out, or flash runs with wait
states (factor about 1.5), or mode 0 runs at a lower clock (G-TIME-3). The earlier 16 MHz estimate rested on that
excess and is withdrawn; "5000 is probably 5 ms" (PR #24 noise notes) stays wrong (G-DOC-3).

**Deep sleep.** `D105` sets flag bit 3; the next `0x0470` calls `0x8f4a(0)`: NVIC enable IRQ2; GPIO bit 0 in
`0x40001008`, `0x40001007`, `0x40001006` set, `0x40001009` = 1; SCR `SLEEPDEEP` set; `wfi`; `SLEEPDEEP` cleared;
`0x40001006` bit 0 cleared, `0x40001009` = 1; IRQ2 disabled **[C]**. GPIO bit 0 is the I²C pin `cfg[0x61]` (=0),
so bus activity is the wake source **[I]**. After the wake `0x0470` waits in `wfi` for `D106` (flag bit 4) and
then requests a recalibration **[C]**. Measured **[C, measured 2026-12-01, PR #45]**: the frame counter freezes about three frames
after `D105`; it stays frozen through 3 s and 30 s without bus traffic and through 5 s of `0xD040` reads after the
wake; `D106` sent 5 s after the waking read (after 3 s or 30 s of sleep), or right after it, resumes counting from the frozen value, and the
post-calibration INT pulse follows. So there is **no watchdog reset in deep sleep or in the wait for `D106`**, while
the watchdog fires within a few ms of a missed feed otherwise: the timer that clocks it does not run from the sleep
entry until the frame loop reloads it after `D106` **[I]**, and `0x8f4a` does not return early on a timer tick.
Still open (G-PWR-1): the IRQ2 handler clears mask `cfg[9]` = 2 (bit 1), not bit 0; current draw. The vendor driver
resets the chip on resume anyway **[C]**.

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
| `+0x00` | `cfg[0x96] \| 0x80` (`0x8e0e`) | own address, bit 7 enable **[I]** |
| `+0x02` | `0xc1` at init; bit 7 cleared by IRQ4 in polled mode, set again by the polled routines | control, bit 7 interrupt enable **[I]** |
| `+0x04` | read: event `& 0xcf`: 9 address match, 1 byte received, 5 byte requested; write: `0x10` continue, `0x14` continue with data, `0x04` next data byte (polled transmit), 0 end | status / command **[C]** values, **[I]** names |
| `+0x06` | read: received byte (at address match the address byte, bit 0 = R/W); write: byte to send | data **[C]** |
| `+0x0c` | 0 at init | **[U]** |
| `+0x48` | `cfg[0x62] << 4 \| cfg[0x61]` (= `0x10`) | SCL/SDA pin select **[I]** |

`0x8d80` also sets GPIO bits `cfg[0x61]`, `cfg[0x62]` in `0x40001002/01/04/03` and clears them in `0x40001005`, and
writes the pad setting `0x40000028 = (old & 0x0f) | (0xe0 / 0x10 / 0x30 for cfg[0x60] = 0 / 2 / other)` **[C]**.

### 8.2 The flash handler `0x0d58` (interrupt driven)

`i2c_slave` `0x0d58` runs inside IRQ4 (`irq4_i2c` `0x014a`, priority `0x40`, section 6), once per event the
peripheral signals, and returns after a single write to the command register `0x40002004`. It keeps three variables
in the ROM's RAM block: the window base `i2c_base` `0x20000aec` (32 bit, a byte pointer), the index
`i2c_index` `0x20000a28` (32 bit, `0xffff` = sentinel: reads return `0xA5`, writes are dropped) and the byte count
`i2c_byte_count` `0x20000a25` (8 bit, bytes received since the last address match). Every statement in the table is
**[C]** from the instructions; the order, width and value of every access in it are checked event by event by
`tools/touchfw/re/emu/check_i2c.py` (below); what the peripheral does between two events is not visible in the code
(end of this section).

**Entry, every event** (`0x0d58-0x0d88`): read `0x40002004` as 16 bit (`0x0d5c`) and keep `status & 0xcf`
(`0x0d5e-0x0d60`, so bits 4, 5 and 8-15 are ignored); read `i2c_base` (`0x0d78`) and `i2c_index` (`0x0d7a`); branch on
the masked status: 1 → `0x0db6`, 5 → `0x0d98`, 9 → `0x0d8a`, anything else → `0x0e6a` → `0x0e90`.

| Event (masked status) | Accesses in program order (instruction) | Value written to `0x40002004` | Notes |
|---|---|---|---|
| 9, address match, master writes (data bit 0 = 0) | W8 `i2c_byte_count` = 0 (`0x0d8a`); R16 `0x40002006` = the address byte (`0x0d8c`), only bit 0 is tested (`0x0d8e`) | `0x10` (`0x0d94`) | index and base are not touched |
| 9, address match, master reads (data bit 0 = 1) | W8 `i2c_byte_count` = 0; R16 `0x40002006`; then the "byte requested" row below in the same interrupt (`0x0d90` → `0x0d98`) | `0x14` | the first byte goes out from the index left by the previous transaction; the count stays 0 |
| 5, byte requested, index = `0xffff` | W16 `0x40002006` = `0x00a5` (`0x0d9e`) | `0x14` (`0x0db2`) | filler; index unchanged |
| 5, byte requested, index < `0xffff` | R8 `[i2c_base + index]` (`0x0da2`); W16 `0x40002006` = that byte (`0x0da4`); W32 `i2c_index` = index + 1 (`0x0da8`); if index + 1 >= `0x51` (unsigned, `0x0daa`): W32 `i2c_index` = `0xffff` (`0x0dae`) | `0x14` | auto-increment; the cap `0x51` is the same for every base, so at most `0x51 - index` real bytes, then `0xA5`; the count is not changed |
| 1, byte received, count >= 2 (data) | R8 `i2c_byte_count` (`0x0db6`); if index = `0xffff`: nothing (`0x0e70-0x0e72`), **the data register is not read**; else R16 `0x40002006` (`0x0e74`), W8 `[i2c_base + index]` = its low byte (`0x0e76`), R32 `i2c_index` (`0x0e78`), W32 `i2c_index` = +1 (`0x0e7c`), if >= `0x51`: W32 = `0xffff` (`0x0e82`); then the common tail | `0x10` | the host acknowledge `D0 00 AB` is this row with index 0: `0x20000010` = `0xAB`; no window is write-protected (G-I2C-6) |
| 1, byte received, count 0 (register high byte) | R8 count; W32 `i2c_base` = `0x20000010` (`0x0dc2`); R16 `0x40002006` (`0x0dc4`); W32 `i2c_index` = the 16-bit value read (`0x0dc6`; the byte, if bits 8-15 read 0, G-I2C-9); common tail | `0x10` | every write transaction starts back on the report buffer |
| 1, byte received, count 1 (register low byte) | R8 count; R16 `0x40002006` (`0x0dca`); `reg = (uint16_t)((index << 8) + byte)` (`0x0dcc-0x0dd0`); decode, in this order: | `0x10` after the decode | |
| decode `0xD100-0xD120` (`reg - 0xd100 <= 0x20`, `0x0dd2-0x0dda`) | `bl 0x8a28` with r0 = `reg & 0xff` (`0x0dde`); for `0xD10E` only (`0x0de2-0x0de6`): `bl 0xdfd8` → `timer_load(1)` (`0x0dea`), W8 `tick` `0x20000aa0` = 24 (`0x0df2`), W8 `halt_flag` `0x2000006c` = 1 (`0x0df8`); common tail | `0x10`, written only after the ROM call returns | index stays `0xd1`, base `0x20000010`: one data byte after the command is stored at `0x200000e1`, after which the index is the sentinel (a read returns `0xA5`); a read after the bare command returns one byte from `0x200000e1` (stack content), then `0xA5`. `D102` writes `SYSRESETREQ` inside `0x8a28` (`0x8a74`) and never returns, so its `0x10` is never written (G-I2C-9) |
| decode `0xD040` (`0x0dfc-0x0e02`) | W32 `i2c_index` = `0x40` (`0x0e06`); R32 `frame_counter` `0x2000000c` (`0x0e0a`); W8 `0x20000050-0x20000053` = its bytes, most significant first (`0x0e12-0x0e1c`); R8 the four bytes back (`0x0e1e-0x0e26`); W8 `0x20000054` = `(b0 + b1 + b2 + b3 + 0xa5) >> 8` (`0x0e30`), W8 `0x20000055` = the low byte (`0x0e32`); common tail | `0x10` | the snapshot is taken when the address is written, not when it is read; a read that reaches `0xD040` from a lower start address gets the old block |
| decode `0xD1F0-0xD213` (`reg - 0xd1f0 <= 0x23`, `0x0e36-0x0e3c`) | W32 `i2c_index` = `reg - 0xd1f0` (`0x0e3e`); W32 `i2c_base` = `0x1de0` (`0x0e44`); common tail | `0x10` | the same cap: a read can run to flash `0x1e30` |
| decode `0xD220-0xD240` (`0x0e48-0x0e50`) | W32 `i2c_index` = `reg - 0xd220` (`0x0e52`); W32 `i2c_base` = `0x1dc0` (`0x0e58`); common tail | `0x10` | |
| decode `0xD000-0xD050` (`0x0e5c-0x0e64`) | W32 `i2c_index` = `reg - 0xd000` (`0x0e66`); common tail | `0x10` | `0xD040` itself was taken above |
| decode, anything else (`0x0e6c`) | W32 `i2c_index` = `0xffff`; common tail | `0x10` | out of window: reads `0xA5`, data dropped (application-mode `A0 01 AA` is acknowledged and `0xA003` reads `0xA5`, measured 2026-12-01, `touch-readonly-probes.md` 6.2) |
| common tail of every "byte received" row (`0x0e84-0x0e8e`) | R8 `i2c_byte_count`, W8 count + 1 (8 bit, wraps after 255) | `0x10` (`0x0e8c`) | every received byte, stored, dropped or decoded, is answered with `0x10` |
| any other status (`0x0e90`) | none | `0` | stop, NACK or error conditions are not told apart (G-I2C-9) |

**IRQ4 wrapper** `0x014a` (before all of the above): read `flags` `0x20000ab0` (`0x0150`); if bit 6 is set (polled
mode of the dump and stream routines, section 9.2), read it again, set bit 7 (`0x0156-0x015c`), clear bit 7 of
`0x40002002` (`0x0160-0x0164`; interrupt enable **[I]**, 8.1) and return without touching `0x40002004` or
`0x40002006` **[C]**. The polled receive `0x85cc` then reads status and data itself (`0x8602`, `0x860c`); the polled
transmit `0x8534` never reads `0x40002004`: it waits for flag bit 7, writes the next byte to `0x40002006` and
`0x14` (first byte) or `0x04` to `0x40002004`, and sets bit 7 of `0x40002002` again (`0x8580-0x8592`), i.e. it
answers every event as a byte request **[C]**.

Consequences. At event level they follow from the table and are **[C]**; where a sentence says what a host sees on
the bus it also depends on which events the peripheral raises for STOP, NACK and repeated start, which the code does
not show (G-I2C-9), and that part is **[I]**:

- A register address is two bytes; the low byte completes the decode, and the third and later bytes are data
  **[C]**. After a single address byte `b` the index is `b` and the base `0x20000010`: the byte-request events that
  follow return `0x20000010 + b` onwards until the index reaches `0x51`, i.e. the `0x51 - b` bytes up to
  `0x20000060` for `b` < `0x51`, or the one byte `0x20000010 + b` (RAM up to `0x2000010f`, for example the stack)
  for `b` >= `0x51`; then `0xA5` **[C]**.
- The address-match event resets only the byte count, never the index or the base, so the next byte-request event
  continues from the index left by the last one **[C]**. On the bus **[I]** (G-I2C-9): a read without a new address
  continues where the last read stopped, provided the peripheral raises no byte-request event for a byte the master
  does not take (if it prefetches one, the next read skips it); and write-then-read behaves the same with a
  repeated start and with a STOP in between, provided a STOP yields a status other than 1, 5 and 9 (any such status
  is answered with 0 and changes nothing).
- The count is 8 bit: byte `n` of a write enters with count `n - 1` modulo 256, so in a write of 255 or more data
  bytes the 257th byte of the transaction (the 255th data byte) is taken as a new register high byte, the next as
  the low byte, and the decode runs again **[C]**. No host sends that.
- The cap `0x51` applies to the index whatever the base, so a long read from `0xD1F0` continues past the image end
  to `0x1e30`, and `0xD210-0xD213` read flash `0x1e00-0x1e03` (measured: `fc 09 00 20`, G-MEM-3) **[C]**.
- One data byte after a `0xD1xx` command goes to `0x200000e1` (index `0xd1` on the base `0x20000010`), after which
  the index is the sentinel: a read after `D1 xx dd` returns only `0xA5`. A read after the bare 2-byte command
  returns one byte from `0x200000e1`, which is whatever the stack (or an earlier stray data byte) left there, then
  `0xA5` **[C]**. After `0xD1F0`/`0xD220` data bytes are stored to flash addresses, with unknown effect (G-I2C-6).
  Hosts must send `0xD1xx` commands as exactly two bytes.
- The trailer windows work in every mode; `D101` is not needed to read them **[C]**.
- All of `0xD000-0xD050` is writable, including the status bytes `0xD040-0xD04C` **[C]**.
- `D10E` contains no reset write (the only `SYSRESETREQ` writers are HardFault `0x042c` and `D102` `0x8a74`): the
  1-unit timer period with the tick count at 24 stops the watchdog feed, and the chip resets 1.3-2.5 ms after the
  command (section 7; `touch-readonly-probes.md` 6.8-6.9) **[C]** code, **[C]** measured 2026-12-01. Whether the
  frame loop reaches its halt on `halt_flag` first depends on where in the frame `D10E` lands, not on the code: early
  in a frame the reset comes first, near the end of a frame the loop reaches the halt first, and the reset comes at
  the same time after the command either way **[C, sim 2026-12-07]** (route A step-6 `i2c` and `watchdog` scenarios,
  touch-firmware-app.md). The handler calls `timer_load(1)`, which writes the watchdog counter
  `0x40000204` = 0, before it sets the tick count to 24 (`0x0dea` before `0x0df2`); IRQ1 (priority 0) can preempt
  IRQ4 between the two.
- The `0xD1xx` dispatcher, and for `D10E` the timer reload, run inside the interrupt before the low address byte
  is answered with `0x10` **[C]**. The 2-byte writes `D1 05`, `D1 06`, `D1 09`, `D1 0A` and `D1 0E` were acknowledged
  by the chip on the panel (`touch-readonly-probes.md` 6.7-6.10) **[C]** measured.
- The handler and the report builder share the base pointer `0x20000aec`. `publish` stores `0x20000010` at
  `0x065e`, and `report_build` `0x894c` reads it back at `0x899a`, with interrupts enabled in between; a host
  transaction that addresses `0xD1F0` or `0xD220` in that window moves the base to flash (`0x0e44`, `0x0e58`), and
  `0x894c` then writes the report to flash addresses (effect G-I2C-6). In the other direction, `publish` resets the
  base under a host that is reading a trailer window, which then reads RAM **[C]** code. The vendor hosts read the
  report only after INT, so neither has been seen.

`check_i2c.py` runs the event sequences behind the first eight bullets (two-byte addresses, single address bytes,
reads without a new address, the 8-bit wrap, reads past the cap, data after `0xD1xx` and after the trailer windows,
window reads, writes to `0xD000-0xD050`, `D10E` with the order of its accesses); the measured timing and
acknowledges and the `publish` interleaving are not part of it.

**Left to the peripheral** **[U]** (G-I2C-9): whether the bus is held (clock stretching) from the event until the
write to `0x40002004`, and whether that write is what acknowledges a received byte or releases a transmitted one;
if the bus is not held, how long the handler may take from the event to its `0x40002006`/`0x40002004` writes before
the master clocks the next bit; what `0x10`, `0x14`, `0x04` (polled transmit, `0x8534`) and `0` mean bit by bit;
which status values a STOP, a master NACK after the last read byte, a repeated start or an overrun produce (the
handler gives all of them, and any status other than 1, 5 and 9 after masking, the same `0` answer); whether a
byte-request event can come for a byte the master then does not take; whether the data register is double-buffered
(a dropped data byte is never read from `0x40002006`); what the registers return in bits 8-15; and what the master
sees when `D102` resets the chip before the second address byte is answered.

A route-A handler that reproduces the vendor sequence (8.2 table, C in 14.5) works with every host in use without
these answers **[I]**, on two conditions that cover the timing side: the access sequence is the same (checked by
`check_i2c.py`), and the latency from the event to the answer is no worse than the vendor's. The vendor gets the
latter from its interrupt set-up, which a route-A application keeps: IRQ4 at priority `0x40` (`0x8fbc`), preempted
only by IRQ1 and IRQ2 at priority 0 (section 6), whose handlers are a few instructions (`0x00fa`, `0x011a`); no
code masks interrupts (there is no `cpsid` in flash or ROM; the only `cpsie` is at `0x8fe0`); and a handler path of
similar length (vendor `0x0d58-0x0e92`, 316 bytes; `i2c_slave` of 14.5 built by clang `-Os`, 356 bytes; neither
has a loop) **[C]** set-up, **[I]** sufficiency.

**Emulation check** **[C]**: `tools/touchfw/re/emu/check_i2c.py` runs `irq4_i2c` `0x014a` with `0x0d58` in unicorn
on the vendor image, with a model of the peripheral (reads of `0x40002004`/`0x40002006` return the scripted event,
16-bit values with bits 8-15 set in a share of events), and drives random but valid bus sequences: register writes
with 0 to about 300 data bytes, write-then-read, reads past the cap, out-of-window and window-edge addresses,
`0xD040` snapshots, `D0 00 AB` acknowledges, `0xD1xx` commands, other status codes, status values with bits 4-5 or
8-15 set, and the polled-mode branch. After every event it compares, with the Python transcription of the C in
14.5: one ordered log of every access to the peripherals (`0x40000000-0x4000ffff`, `0xe000e000-0xe000efff`) and of
every RAM and flash access by the handler code, each with its address, width and written value, plus the calls into
the ROM with their argument in the same log; that the handler returned (the return address reached within 200 000
instructions, the stack pointer restored, r4-r11 preserved); and all of RAM `0x20000000-0x20000fff` (the
emulator's stack is mapped elsewhere). After every case it compares all of `0x0000-0xffff`. With `--rom-dispatch`
it runs the real ROM `0x8a28` and `timer_load` `0xb4b4` against a model of them (section 9.1), including the
`D102` reset write, and calls `timer_load` directly with random arguments. With `--c` it builds `irq4_i2c` and
`i2c_slave` from the C block of 14.5 with clang and runs them instead of the vendor code. Not compared: the RAM
accesses that the ROM code itself makes inside `0x8a28`/`0xb4b4` (only their result, in the RAM snapshot), and
timing. Results and runtime: [tools/touchfw/re/README.md](../tools/touchfw/re/README.md).

The ROM has its own, unused slave engine `0x8c44` (veneer `0xdf18`): windows `0xD000-0xD036`, `0xD100-0xD120`,
`0xD1F0-0xD213` only, cap `0x37`, no `0xD040`, `0xD220` or `D10E` handling **[C]**.

### 8.3 Register map (application mode)

The register map is kept in one place, the [reference](touch-firmware-reference.md#i2c-register-map-application-mode):
the report `0xD000-0xD03F` (8.4), the frame counter block `0xD040-0xD045`, the status bytes `0xD046-0xD04C`
(second frame counter `0xD047-0xD04A`, whose bytes `0xD049-0xD04A` the vendor driver logs as "customer id",
proximity `0xD04B`, chip type `0xD04C`), the commands `0xD100-0xD120` (section 9) and the flash windows
`0xD1F0-0xD213` and `0xD220-0xD240` **[C]**.

### 8.4 Touch report

Built by `report_build` `0x894c` (`point_encode` `0x88ce` per point) at `[0x20000aec]` (= `0xD000`) from the
touch slots `0x20000930 + 0x24 * i`, `i < cfg[0xb]` (6), taking the slots whose byte `+0x10` is 1 **[C]**. The report
code's base `0x20000930` is the tracker's slot base `0x2000093e` minus 14, so its offsets are 14 larger; the record
layout is owned by [algorithms 12.1](touch-firmware-algorithms.md#121-slot-record-0x2000093e--36--i-i--cfg0x0b--6-c).

| Bytes | Content |
|---|---|
| point 0: `D000-D004` | `(id << 4) \| (event << 1)`, `X >> 4`, `Y >> 4`, `(X & 0xf) << 4 \| (Y & 0xf)`, pressure (low byte of slot `+0x20`); id = slot `+0x0e`, event = slot `+0x0f`, X = slot `+0x1c`, Y = slot `+0x1e`, swapped when `cfg[0x27]` == 1 |
| `D005` | point count, bit 7 = key event (bit 7 of `0x20000a60`) |
| `D006` | `0xAB` |
| points 1..n-1 | 5 bytes each from `D007` |
| after the points | key event: 3 bytes `0x20000a60`, `0x20000a62`, `0xAB` (with no points: a 7-byte block, `0x80` at +5, `0xAB` at +6); else, n > 1: one `0xAB` |
| last 4 bytes | low bytes of `0x20000a2e`, `0x20000a2c`, then `0x20000a5d`, `0x20000a1a` (detect threshold) (`0x8690`); with `cfg[0x22]` = 0 (vendor) the first three are always 0 (`0xd3e6`, `0xd48c-0xd490`; `0x20000a5d` written only by the off path `0xa23e`), so only the threshold carries information |

The release report (no points) and the palm empty report are written by the flash code (5.2) **[C]**. The event
code is bits 0-1 of the slot's flags byte (`+0x0f` here, `+1` in the tracker's view): 3 while the track lives,
giving `0x06` ("pressed") in byte 0, and 0 in the one frame in which the track dies, which is still listed once
("released"); the next frame the point is gone and the count-0 release report follows (5.2) **[C]** (algorithms 12.5,
16; G-TRK-4).

### 8.5 INT pin

GPIO `0x40001000` bit `cfg[0x26]` (= 2), configured by `0x0918` as an output, high **[C]**. Mode 0: low when a
report (or release report) is ready (`0x0568`), high again after the next scan (`0x0368`), so INT-low covers the wait,
the next scan and the noise statistics **[C]**. Mode 2: the opposite levels (`0x037e`, publish drives high) **[C]**.
Modes 1, 4, 5, 6: INT high while a dump is offered, low after it was sent (section 9.2) **[C]**. Modes 7, A, B, C:
publish drives INT high; mode 3 leaves it unchanged (`0x887a` returns before any INT write) **[C]**. Short low pulses: palm empty report (`0xd516(100)`), proximity change
(`0xd516(40)`) **[C]**.

## 9. Commands and modes (`0xD1xx`)

### 9.1 Command table

Dispatcher `d1xx_dispatch` `0x8a28`, a byte switch through the Keil-style helper `switch8` `0xd53c` with 33 cases
plus default (table at `0x8a46`, count `0x21`; indexes >= `0x21` take entry `0x21`) **[C]**. "Stop WD" =
`0x40000200 &= ~0x20` and the `0x40000000` sequence (7).

The "Vendor name" column is from the porting manual v3.5 table and `hyn_cst226se.c` **[I]** (sources at the top);
"agrees" means this firmware does what the name says **[C]**.

| Cmd | Effect in this firmware **[C]** | Mode byte | Vendor name **[I]** |
|---|---|---|---|
| `D101` | info mode | 7 | `ENUM_MODE_DEBUG_INFO`, read the info block from `0xD1F4`: agrees |
| `D102` | `SYSRESETREQ` from inside the I²C interrupt (the host's transfer may not complete) | — | `System_Reset`: agrees |
| `D104` | flag bit 5; nothing reads it (G-I2C-7) | — | `Redo_Calibration`: **not implemented here** (no reader of bit 5; calibration is requested only by flag bit 0) |
| `D105` | flag bit 3: deep sleep at the next frame end | — | `Deepsleep`: agrees |
| `D106` | flag bit 4: ends the wait after deep sleep; no other effect. The measured creep of the idle period after a `D106` sent while awake (11.99 → 14.3 ms over 50 s, `tools/perf/captures/touch-2026-11-28/d106-*.txt` on PR #24) is not explained by the code; re-measured 2026-12-01: three 60 s idle runs after a reset, with and without `D106`, flat at 12.02-12.08 ms, so the creep had another cause (G-SIG-6) | — | not documented; drivers send it as the I²C presence check and after resume |
| `D108` | mode 2 (inverted INT), stop WD | 2 | `ENUM_MODE_DEBUG_POINTS` (the old Rockchip driver sends it to leave raw/diff mode) |
| `D109` | normal mode, `0x40000200 \|= 0x20` (WD on) | 0 | `ENUM_MODE_NORMAL`: agrees |
| `D10A` | mode 1 dump, stop WD | 1 | `DEBUG_RAWDATA`, data read from register `0x8001`: agrees (the dump starts on the host's 2-byte request `80 01`, 9.2) |
| `D10B` | mode 3 (no reports), stop WD | 3 | `ENUM_MODE_DEBUG_WRITE` (manual) or "soft rst" (driver comment); neither matches mode 3 here |
| `D10C` | mode 4 one-shot dump, stop WD | 4 | `DEBUG_CALIBRATION`: agrees (the mode-4 dump is the compensation map and `line_cal`) |
| `D10D` | mode 5 dump, stop WD | 5 | `DEBUG_DIFF`, data at `0x8001`: agrees (the mode-5 dump is the difference map) |
| `D10E` | ROM no-op; the flash handler loads a 1-unit timer period and stops the feed, and the watchdog resets the chip 1.3-2.5 ms later **[C, measured 2026-12-01, PR #45]**; after that reset the boot window is open 5.8-7.0 ms after the command (8.2, 10) | — | software watchdog reset (V3.x framework, `HYN_RESET_SOFTWARE`; vendor drivers without a reset pin send it before boot entry): agrees |
| `D110`, `D111`, `D112` | modes `0xC`, `0xB`, `0xA`; no code tests these values | C, B, A | `D110`/`D111`: boot entry of the older non-SE CST2xx protocol |
| `D119`, `D11A`, `D120` | mode 6 stream with frame type `0xCD`, `0xEF`, `0xAB` in `0x20000a70`, stop WD | 6 | `D119` `ENUM_MODE_FACTORY`, test data at `0x1215`: agrees (type `0xCD` answers the host request `12 15`, 9.3); `D120` `DEBUG_FACTORY_MODE_2` (define only) |
| others up to `D120` | no effect | — | |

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

**Gesture mode is unreachable in this firmware** **[C]**: `0x9378` is called only from flash `0x0986` inside `0x096c`,
which returns at once while `0x20000a71` is 0 (`0x0972-0x0976`); `0x20000a71` is written only by `0x8e2c` (0 at
init), flash `0x09e4` (0) and `0x9378` itself, and it lies outside the I²C window, so no host command can set it.
Whether `D104` (flag bit 5, never read) was meant to switch it on is not visible in the code (G-I2C-7) **[U]**.

Polled dump protocol (modes 1, 4, 5; `0x86aa`) **[C]**: the firmware sets flag bit 6 (IRQ4 only signals), raises INT,
then waits (up to 100000 polls per event, `0x85cc`) for the host to write the two bytes `0x80 0x01`, and answers
the next read with one continuous stream (`0x8534`): mode 4: 104 bytes `comp_map` `0x200007d0` (compensation codes
and blob flags), 11 bytes AFE snapshot (`0x863e`), 8 bytes `0x20000904`, 13 bytes `line_cal` `0x20000884` (per-row
`0x4000108c` values), 8 bytes `listen_noise` `0x2000037a`, 8 bytes `listen_mean` `0x20000370`; mode 1: 104 bytes
`map_hist1` `0x2000044c` (last raw sample of each node), 104 zero bytes, 4 diagnostic bytes (`0x8690`), 42 bytes
`0x200008be`, 8 + 8 bytes as in mode 4; mode 5: the difference map `raw_diff` `0x20000668` (s16) as 104 low bytes
then 104 high bytes, 4 diagnostic bytes, 42 bytes `0x20000896`, 8 + 8 bytes. Then INT low, flag bit 6 cleared. A
missing host request skips the dump (timeout) **[C]**. Array meanings: [reference RAM map](touch-firmware-reference.md#ram-map)
(G-SIG-4); the reference itself (`ref_map` `0x20000398`) is not dumped in modes 1, 4, 5.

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
| clear key | write `A0 06 00` | result ignored by the vendor; sent only by the older drivers (`hyn_cst2xx.c`, the R128 copy), not by the 2025 `hyn_cst226se.c` **[I]** |
| page select (15 pages) | write `A0 14 <off & 0xff> <off >> 8>`, off = 512 x page, page 0..14 (byte offset, low byte first) | |
| data | either one write `A0 18` + 512 bytes, or (`HYN_IIC_TRANSFER_LIMIT` variant, used here) 128 writes `<(0xA018 + 4k) >> 8> <(0xA018 + 4k) & 0xff> d0 d1 d2 d3`, k = 0..127, registers `0xA018` up to `0xA214` (the high byte becomes `0xA1` from k = 58 and `0xA2` from k = 122; `cstfw.c` `reg = 0xa018 + 4 * k`, sent high byte first) | |
| program | write `A0 04 EE` (commit the page; the CST226SE path has no separate erase command, so the erase is implicit in this step **[I]**) | wait 600 ms (other vendor driver versions: 100 or 300 ms **[I]**) |
| page ack | read `0xA005` (1) = `0x55` | up to 10 tries 100 ms apart |
| finish | write `A0 01 00`, write `A0 03 00` | `A0 03 00` result ignored; wait 10 ms |
| checksum | read `0xA000` (1) = `0x01`, read `0xA008` (4, LE) = image `[0x1DFC]` | vendor polls `0xA000` every 2 ms while 0 or unreadable |
| exit | write `A0 06 EE` ("exit program" in the vendor source **[I]**) | wait 100 ms |
| reset | reset low 10 ms, high | wait 30 ms |

Vendor handling: every transaction retried up to 5 times in the I²C helpers; a failed boot entry, page or `A0 01 00`
/ `A0 06 EE` restarts from the reset (5 outer attempts); a checksum failure ends the update without retry; the
decision before an update reads `0xD049` (logged only), `0xD20C` (equal → no update) and `0xD208` (chip version
higher → no update) **[C]**. `cstfw` sends the same bytes; differences are listed in `touch-controller.md`, "Tools"
**[C]**.

**Boot window** **[C, measured 2026-12-01, PR #45]** (read-only probes on image S, `docs/touch-readonly-probes.md` §12, raw
files git-ignored): after reset release the chip does not acknowledge its address until about 5.6-6.1 ms; from the
first acknowledge until about 27.9 ms `A0 01 AA` enters boot mode (`0xA003 = 0x55`; edges reproducible within the
0.5-0.8 ms transfer brackets over 35 entries); from about 28.1 ms the application answers (`0xA003 = 0xA5`, the
sentinel of 8.2). `A0 01 AA` sent while the application runs is dropped (three tries). After `D1 0E` the chip resets
within 1.3-2.5 ms and the boot loader accepts `A0 01 AA` 5.8-7.0 ms after the command: a second way in, without the
reset line, while an application that handles `D1 0E` runs. The vendor's "5-20 ms, only a 15 ms window" (porting
manual v3.5) **[I]** is roughly right; the window is about 22 ms. `cstfw`'s `enter_boot` tries at 12 ms and then
about every 6.5 ms (about 18.5 and 25 ms) without a new reset, so three tries fall inside the window; the vendor's
6-16 ms sweep with a reset before each try lies inside it as well. The vendor
`cst226se_init` reads `0xA000`/`0xA008` right after boot entry, i.e. the boot loader reports the checksum without
programming, which matches the measurement below. Related chips (CST3xx, CST6xx) use `A0 02 00` as "erase main
area" and `0xA002` as the program-mode check; the CST226SE path uses neither.

Measured on the development panel **[C]**: boot mode is reached from reset (`0xA003 = 0x55`); before any
programming `0xA000 = 0x01` and `0xA008` = the checksum of the flash content (`0x99630e41` for the vendor image), so
the boot loader computes it on demand; 86 logged programming runs, all verified, and one live `recover` after a
refused flash (2026-11-27) (`local/touchfw-flash-count.txt`, issue #7).

Why recovery works: the image covers all of `0x0000-0x1DFF` and the updater rewrites every page, so the code that
receives the pages is not in them; the application has no `0xA0xx` decode; boot entry happens before the
application runs and the vendor retries from page 0 after a failed page **[C]**; the window closes when the
application starts, about 28 ms after reset release, so no application code runs before it **[C]** measured. The
code at flash `0x1E08` read through the `0xD1F0` window looks like the boot loader's checksum routine (2), which puts
the boot loader in flash above the application **[I]** (G-BOOT-1). Open: whether a bad checksum stops the
application from starting (G-BOOT-2), the meaning of `A0 06 00/EE`, `A0 01 00`, `A0 03 00` beyond the vendor comments
(G-BOOT-6), endurance (G-BOOT-7), the rest of the boot loader (G-BOOT-1).

## 11. Signal pipeline (structure only)

Per frame (each step reimplementable from the algorithms document; the centroid's region walk is in algorithms 11,
G-TRK-7): `noise_listen` `0xcb88` (`cfg[0x10]` conversions with the TX drive off, per-column min/max) →
`main_scan` `0xc2c8` (pass loop `scan_passes` `0xc0fc`: pass 0 runs `noise_classify` `0xb9d0`, which sets the noise
level, the pass count of the next frame and the detection threshold base; IRQ3-chained row conversions; row
callback `cb_row` `0x0e94` per row; `cfg[0x99]` or `cfg[0x99] >> 1` passes) → `ref_minus_raw` `0xd0ba` (difference
`ref - raw` in `0x20000668`) → `noise_stat_cm` `0x068a` (noise statistics and per-row correction) →
`baseline_drift` `0xcee8` → `detect` `0xb022` (`detect_core` `0xae7c` → `local_max` `0xad54` → `centroid`
`0xa344`, then `drop_weak_cands` `0xa14c` and `ref2_update` `0x9fb0`; the `0x068b` hook is reached only in the
second detection pass, off with `cfg[0x22]` = 0) → `frame_period` `0xd49e` → flash `tracker` `0x12e0` (ROM
`trk_cost` `0x9cb4`, `trk_assign` `0x9ad0`, `trk_update` `0x98ac`, flash `trk_rule` `0x1222`, post-pass
`trk_smooth_post` flash `0x1086` with `smooth` `0x95a4`) → `report_build` `0x894c`. The algorithms, constants and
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
| `0x20000a8c-0x20000a9c` | five pointers to the configuration sub-tables, set before the first frame: `0x20000a8c` → gesture table `0x1836` (`cfg+0x232`), `0x20000a90` → `0x1848` (`cfg+0x244`), `0x20000a94` → `0x1924` (`cfg+0x320`), `0x20000a98` → Y linearity table `0x1804` (`cfg+0x200`, s8 per row), `0x20000a9c` → X linearity table `0x1824` (`cfg+0x220`, s8 per column). The centroid `0xa344` reads the last two every frame (`0xaaf2`, `0xaad4`, `ldrsb` at `0xaaf4`, `0xaad6`); the gesture helpers `0x929e`, `0x91e8`, `0x915c` read the first three (unreachable in this firmware, 9.2). Left at 0 (for example after zeroing the ROM block) the centroid reads vector-table bytes as offsets and reports wrong coordinates without any fault | `app_init` `0x01d8-0x01ec`; `cstre.py func 0xa344` **[C]** |
| `0x20000aec` | report/I²C base, set to the report buffer before `0x894c` | `0x0568` sets it, `0x894c` writes through it **[C]** |
| `0x20000ab4` | `int div(int a, int b)`, signed quotient; must return 0 for `b == 0` like the vendor (14.4) | called (`blx`) by `0x929e`, `0x95a4`, `0x9cb4`, `0xa14c`, `0xa2f6`, `0xa344`, `0xb9d0`, `0xbd70`, `0xc438`, `0xd0ba` **[C]** |
| `0x20000ab8` | `int mod(int a, int b)`, signed remainder; the vendor returns `a` for `b == 0` (14.4) | `0x9fb0`, `0xa344`, `0xcee8` **[C]** |
| `0x20000abc` | edge sub-position `uint32_t edge(uint32_t off_u8, uint32_t axis, const int16_t *peak, const int16_t *inner, uint32_t row, uint32_t col)`, returns 0..256; exact contract in 14.4. Effectively required: the ROM default `0xa2f6` used when the slot is 0 adds the offset unsigned and breaks the vendor's negative far-edge offsets | `0xa344` (`0xab16-0xab3e`), vendor `0x0aa8`, ROM `0xa2f6` **[C]** |
| `0x20000ac0` | row callback `void row(int16 *samples, int line, uint64_t *next_mask)`, three arguments (r3 holds the callback's own address); 0 → ROM default `0xbd70`; contract in 14.4 | `0xc20e`, `0xc274-0xc27c` (`blx r3`) **[C]** |
| `0x20000ac4` | AFE loader `void afe(void)`; 0 → ROM `0xb4d8` (which writes 514 or 546, hex 202 or 222, to `0x40001082` where the flash loader writes hex 102 or 122) | `0x8490`, `0xb3e4` **[C]** |
| IRQ1 | increment `0x20000aa0`; feed `0x40000204` while it is below 24; ack `0x40000202` | `0x00fa` **[C]** |
| IRQ3 | `0x40001084 \|= 0x80`, then `0xcfe4` | `0x0136` **[C]** |
| IRQ4 | if bit 6 of `0x20000ab0`: set bit 7 and clear bit 7 of `0x40002002`; else own slave handler | `0x014a`; the polled routines `0x8534`/`0x85cc` wait on bit 7 **[C]** |
| RAM | do not place data in `0x20000370-0x20000aef`; keep the stack below `0x20000370`; in that block the application writes the shared variables of this table (`0x20000a8c-0x20000a9c`, `0x20000ab4-0x20000ac4`, `0x20000ae8`, `0x20000aec`) and, like the vendor flash code, the state its own functions own or update (tick `0x20000aa0`, flags `0x20000ab0`, `young_limit` `0x20000a49`, the slot records and `touch_count` `0x20000a23` of the flash tracker, ...); the flash writers of every variable are in the [reference RAM map](touch-firmware-reference.md#ram-map) | every ROM RAM literal lies in that range **[C]** |
| init order | (zero the ROM block first if you do, 14.3), then as `0x01ce`: configuration and table pointers and callbacks, then `0x8e2c`, `0x8e92`, `0xb4b4(60)`, `0x8d80`, `0x8f8e`, INT pin, `0x8fbc` | **[C]** vendor order; other orders untested |

### 12.2 Functions the vendor application calls

| Function (veneer) | Args → return | Reads / writes (RAM) | Peripherals | Callbacks | Notes |
|---|---|---|---|---|---|
| `slots_init` `0x8e2c` (`0xdfe8`) | — | for each of the `cfg[0xb]` slots (`0x8e3c-0x8e60`, tracker offsets of `0x2000093e + 36i`): id `+0` = `0x0f` (free), flags `+1`, report state `+2`, hold `+7`, output X/Y `+0x0e`/`+0x10` (u16) = 0; `cand_peaks` `0x2000090e + 2i`: both bytes `0xff` (`0x8e6c-0x8e80`); mode `0x20000ab2`, `key_count` `0x20000a66`, `key_state` `0x20000a60`, `gesture_state` `0x20000a71` = 0 | — | — | init **[C]** |
| `state_reset` `0x8e92` (`0xdfe0`) | — | the complete list (`0x8e92-0x8f48`): flags `0x20000ab0` bits 0-7 and `flags2` `0x20000ab1` bits 0-2 cleared; = 0: `key_select` `0x20000a21`, `neg_count` `0x20000a30`, `cand_count` `0x20000a1f`, `touch_count` `0x20000a23`, `drift_block` `0x20000a5c`, u16 `0x20000a5e`, `0x20000ac9`, `diag_c` `0x20000a5d`, `quiet_frames` `0x20000a1d`, `period_hold` `0x20000a31`, `noise_hold` `0x20000a4a`, words `noise_mask` `0x20000adc` and `0x20000ae0`, bytes `0x20000ae5`, `0x20000ae6`; = 1: tick `0x20000aa0` (`0x8f0e`), `noise_level` `0x20000ac8` (`0x8f1c`), `frames_since_reset` `0x20000a1b`; `tick_period` `0x20000a1e` = `cfg[0x6b]`; `detect_thr` `0x20000a1a` = `cfg[0]` | — | — | init; end of every calibration **[C]** |
| `timer_load` `0xb4b4` (`0xdfd8`) | r0 = period units | — | `0x40000200`, `0x40000202` (read), `0x40000204`, `0x4000020a` | — | **[C]** |
| `i2c_init` `0x8d80` (`0xdfd0`) | — | — | `0x40000024`, `0x40000028`, GPIO `0x40001001-0x40001005`, I²C `0x40002000`, `0x40002002`, `0x4000200c`, `0x40002048` | — | I²C slave set-up (8.1) **[C]** |
| `clock_afe_init` `0x8f8e` (`0xdfc8`) | — | — | `0x40000020`, `0x40000024`, `0x40000200`, `0x4000103a`, `0x40001090` | — | **[C]** writes |
| `nvic_init` `0x8fbc` (`0xdfc0`) | — | — | NVIC `0xE000E100`, `0xE000E400-0xE000E41F` | — | enables interrupts **[C]** |
| `frame_start` `0x8e12` (`0xdfb8`) | — | tick = 0 | `0x40000200`, `0x40000204`, `0x4000020a` (through `0xb4b4`) | — | frame start **[C]** |
| `prescan_setup` `0xb6e6` (`0xdfb0`) | — | — | `0x4000103c`, `0x4000103d`, `0x4000106c`, `0x40001080` (= 5, one conversion), `0x40001084` (= 8); RX channel registers `0x40001040-0x40001064` = `0xf00` through `rx_comp_load` `0xb660(1, 0)`; RX pin modes through `0xb524(2)`. Not `0x40001088` (only `0xb660(2, row)` writes it) | — | **[C]** |
| `recal` `0xb3d0` (`0xdfa8`) | — (acts only if flag bit 0) | writes `line_cal` `0x20000884` (`cal_line_gain` `0xb2bc`, `cal_nodes` `0xb1ac`), `comp_map` `0x200007d0` (`cal_node_sar` `0xb0a0`), `0x20000a21`, `0x20000aca`, then `0x8e92` as above | `0x40000200-0x4000020a` (60 units), `0x40000204` (feed), AFE incl. `0x4000103c`, `0x4000108c`, pins | `+0x14` | algorithms 9 **[C]** |
| `secondary_scan` `0xca68` (`0xdfa0`) | — | `0x20000896-0x20000904`, `0x20000a1d/1e/31/4c/50/67`, tick | AFE | `+0x04` | vendor: not called (`cfg[0x21]` = 0) **[C]** |
| `noise_listen` `0xcb88` (`0xdf98`) | — | writes `listen_min` `0x20000688`, `listen_max` `0x20000698`, `listen_sample` `0x200006a8` (in the `0x20000668` slots of rows 2-4), `listen_gain` `0x20000a24` (frame 1), `0x20000ab1` bit 0; reads `0x20000884[0]`, `0x20000a1b` | `0x4000103c` (`&= ~6` during the listen, `0xcc0e-0xcc14`), `0x4000106e`, `0x40001080` (`\|= 0x103`), `0x40001084`, `0x40001086` (`0x11`, restored), `0x40001088` and the RX channel registers `0x40001040-0x40001064` (row 0 set-up through `0xb660(2, 0)`, `0xcbdc`), `0x4000108c`, `0x40001094` (`\|= 2`, restored) | — | algorithms 3 **[C]** |
| `main_scan` `0xc2c8` (`0xdf90`) | — | writes raw rows into `0x20000668` (through IRQ3), `0x20000a38-0x20000a44`, `0x20000aa8`, `0x20000aca`, `0x20000a1b` (cap 200), `0x20000a1c`, `0x20000a21`; through `noise_classify` `0xb9d0`: `0x20000370-0x2000038f`, `0x20000a1a`, `0x20000a48`, `0x20000a49`, `0x20000a4a`, `0x20000ac8-0x20000adf` (and the counts after it); reads `0x200007d0`, `0x20000884`, `0x20000a40`, the listen min/max | `0x4000103c`, `0x4000103d`, `0x4000106c`, `0x40001080` (`\|= 0x102`), `0x40001084`, `0x40001086`, `0x40001088`, `0x4000108c`, pin registers `0x40001010-0x4000102b`, RX channel registers `0x40001040-0x40001067` | `+0x10` (row), `+0x04` | needs IRQ3 enabled; row callback called once per converted row and pass with r0 = `0x20000668 + 16 * row` (raw u16 values <= 255, modified in place), r1 = row, r2 = pointer to the u64 mark mask (only the marks of pass 0 are used, `0xc2a0`), no fourth argument (`0xc274-0xc27c`); algorithms 2.3, 4, 5 **[C]** |
| `ref_minus_raw` `0xd0ba` (`0xdf88`) | — | `0x20000668` in place (difference `ref - raw`; rows not converted this frame zeroed, `0xd392-0xd3aa`); while `0x20000a1b` <= 5 also writes `ref_map` `0x20000398` and `ref2` `0x20000500` from the raw rows and zeroes `0x20000a16/18` (`0xd1c4-0xd1f2`); `0x20000a1a/2c/2e/30/31/40/44/54/58`, parity bit 2 of `0x20000ab1`; reads `0x20000a38/3c` | — | `+0x04` | algorithms 6 **[C]** |
| `baseline_drift` `0xcee8` (`0xdf80`) | — | `ref_map` `0x20000398` (drift), `0x20000a16/18`; reads `0x20000668`, `0x20000a1d` | — | `+0x08` | algorithms 8 **[C]** |
| `key_handler` `0x9116` (`0xdf68`) | — | `0x20000a60-0x20000a66` | — | — | returns at once when `cfg[7]` = 0 **[C]** |
| `detect` `0xb022` (`0xdf60`) | r0 = hook `void (*)(void)` or 0; `0xae7c` calls it only in the second detection pass (`0x20000a5d >= 10`, needs `cfg[0x22]` != 0, never in the vendor configuration) | writes the candidates `0x2000091a + 6i` and `0x2000090e + 2i`, `0x20000a1f`, flag bits 1/2 of `0x20000ab0`, the blob flag bits 6-7 of `0x200007d0`, `0x20000a1d` (large object), `0x20000a20/22/5d/60`; `ref2_update` `0x9fb0` copies `0x2000044c` into `0x20000500` every 30th quiet frame; reads `0x20000668`, `0x20000a1a`, `0x20000ad0`. It writes no slot (slots are written by `0x98ac` and the flash tracker) | — | `+0x04`, `+0x08`, `+0x0c`, hook | stack 496 bytes; algorithms 10, 11 **[C]** |
| `frame_period` `0xd49e` (`0xdf58`) | — | `0x20000a1d/1e/31`, tick (= 1 on the idle → touched switch) | — | — | section 7 **[C]** |
| `gesture` `0x9378` (`0xdf48`) | — → `0xff`, `0xfe`, 0 or a gesture code | `0x20000a71-0x20000a8a` | — | `+0x04` | `0x096c`: `0xff` → idle period and slot ids reset; a code whose bit is set in the mask word `cfg+0x1f8` → `0x20000a71` = 0 (report) **[C]**; gesture names **[U]** |
| `report_build` `0x894c` (`0xdf40`) | — | writes the report at `[0x20000aec]` | — | — | **[C]** |
| `publish_hook` `0x887a` (`0xdf38`) | — → 1 = suppress report | `0x20000a68`, mode (4 → 3) | polled I²C, INT | — | blocks up to the poll timeouts **[C]** |
| `mode6_stream` `0x8452` (`0xdf28`) | — (returns when mode != 6) | see 9.3 | AFE, timer, I²C, INT | `+0x14` | **[C]** |
| `irq3_line_done` `0xcfe4` (`0xdf20`) | — (IRQ3 only) | `0x20000668` (row results), `0x20000a1c`, `0x20000aa8/ac`, `0x20000ab1` bit 0 | AFE | — | **[C]** |
| `d1xx_dispatch` `0x8a28` (direct) | r0 = low byte of `0xD1xx` | flags, mode, `0x20000a70` | `0x40000200`, `0x40000000`, AIRCR `0xE000ED0C` | — | **[C]** |
| `deep_sleep` `0x8f4a` (direct; also `0xdf30`) | r0 = GPIO bit | — | GPIO `0x40001006-0x40001009`, SCR `0xE000ED10`, NVIC | — | **[C]** |
| `trk_cost` `0x9cb4`, `trk_assign` `0x9ad0`, `trk_update` `0x98ac`, `smooth` `0x95a4` (direct) | `u8 trk_cost(u16 *cost, u8 *k, u8 *s2c)`: k = number of live slots, returns 0 / 1 / max(k, n); `void trk_assign(const u16 *cost, u8 *c2s, u8 k, u8 n)`: minimum total cost, `c2s[j]` = position in `s2c` or `0xff`; `void trk_update(u8 is_new, u8 s, u8 j)`; `void smooth(u8 *slot, u8 k)` with r0 = `&slot_records[s]` (a pointer, not an index; flash `0x10d2-0x10d6`). Semantics in [algorithms](touch-firmware-algorithms.md) 12.2, 12.4, 13 | slots `0x2000093e+`, the candidates; the vendor tracker passes `cost` = `0x20000674`, `s2c` = `0x20000668`, `c2s` = `0x2000066e` (literal `0x143c`, flash `0x12f0-0x12f8`, `0x1328-0x132e`, `0x1376-0x1380`), so they overwrite the first 84 bytes of `raw_diff` after detection | — | `+0x04` | **[C]** call sites; types from algorithms 12.2 |
| `delay` `0xd516` (direct; also `0xdf78`) | r0 = units | — | — | — | busy loop, interrupts stay enabled **[C]** |

The `slots_init` and `state_reset` rows are complete write lists (for route B, G-ROMAPI-7); the pin modes of
`0xb75a`/`0xb524` are in the [reference](touch-firmware-reference.md#analog-front-end-0x40001010-0x40001094).

Unused by the vendor application: `0xdf18` → `0x8c44` (ROM I²C engine), `0xdf50` → `0x9e9c` (ROM tracker; the flash
tracker `0x12e0` replaces it), `0xdf70` → `0xcdf4` (sets the recalibration flag from masks `0x20000a4c-0x20000a58`;
purpose **[U]**) **[C]**. `0x8690` and `0x88ce` are called only from the dead flash function `0x0c32` (G-DOC-1)
**[C]**. The complete function list with callers is in the [reference](touch-firmware-reference.md#function-catalogue).

### 12.3 RAM the ROM depends on

All ROM RAM literals lie in `0x20000370-0x20000aef` **[C]**; the ROM also writes through `0x20000aec` and reads
through `0x20000ae8`. Large blocks: `0x20000398`, `0x2000044c`, `0x200005b4` (13 x 8 byte maps), `0x20000668`
(int16 13 x 8), `0x200007d0`, `0x20000884`, `0x20000890+` (statistics), `0x20000930+` (slots), `0x200009f0-0x20000aef`
(state). Which of them the ROM reads before writing is part of G-BOOT-4 / G-ROMAPI-2; the safe rule is to zero
`0x20000370-0x20000aef` before the application stores its shared pointers and callbacks (12.1) and before `0x8e2c`
**[I]**; zeroing afterwards would wipe the configuration pointer, the table pointers and the callback slots.

### 12.4 Preconditions

- Interrupts: the main scan waits with `wfi` for IRQ3 (`0xc24e`); `0x0470`-style waits need IRQ1; the polled I²C
  routines need IRQ4 to set flag bit 7 **[C]**.
- Mode byte `0x20000ab2` must be valid; `0xc0fc` aborts a scan when it becomes 6 **[C]**.
- The configuration pointer tables must point at the right pin and result registers (`cfg+0xc8` TX, `cfg+0x128`
  RX, `cfg+0x150` RX results/offsets, `cfg+0x178`/`cfg+0x188` keys) **[C]**; a wrong pointer makes the ROM write
  arbitrary MMIO.

### 12.5 Stack

Initial SP `0x2000036c`, nothing references `0x20000070-0x2000036b` **[C]**. Static worst path from `main`, with the
vendor edge callback: 552 bytes = `main` `0x03ba` 8 + `frame_loop` `0x02d8` 24 + veneer `0xdf60` 8 + `detect`
`0xb022` 16 + `detect_core` `0xae7c` 104 + `centroid` `0xa344` 352 + `cb_edge` `0x0aa8` 24 + `cb_div` `0x045c` 8
+ `aeabi_idivmod` `0x1454` 8 (only on its divide-by-zero exit, `push {r0, lr}` at `0x1590`) **[C]** frame sizes from
`push`/`sub sp`; the vendor `cb_edge` reaches `cb_div` through the slot `0x20000ab4` (`blx r2` at `0x0aee`), as
`rom_edge_default` does (`0xa314`), so on this path the divide's depth is that of whatever function the slot holds
**[C]**; **[I]** that this is the deepest path (the ROM default `rom_edge_default` `0xa2f6`, which the
vendor never calls, has the same 24-byte frame). Interrupts on top, each with a 32-byte exception frame: IRQ4
(priority `0x40`) can preempt detection: `irq4_i2c` `0x014a` 8 + `i2c_slave` `0x0d58` 24 + `d1xx_dispatch`
`0x8a28` 20 + `switch8` `0xd53c` 8 (it pops before it branches) = 60, so 92; IRQ1 (priority 0, highest) can preempt
IRQ4: `irq1_tick` `0x00fa` pushes nothing, so 32; IRQ3 (priority `0x80`) does not occur during detection (all
conversions are done). Peak 552 + 92 + 32 = 676 of 764 bytes, 88 bytes of margin **[I]** (G-MEM-2). During the scan
the main path is shallower: 280 bytes through `noise_classify` (`0x03ba` 8, `0x02d8` 24, veneer 8, `main_scan` 24,
`scan_passes` `0xc0fc` 88, `noise_classify` `0xb9d0` 112, which runs while the first row converts, divide 16;
the path through `cb_row` `0x0e94`, 88 instead of 112, is 256), and IRQ3 (32 + 76) can be preempted by IRQ4 and
IRQ1: 280 + 108 + 92 + 32 = 512.

## 13. Report rate

The first draft's recommendation ("halve `cfg[0xb4]`") was wrong and must not be acted on **[C]** measured:
`cfg[0xb4]` = 170 made reporting slower (median interrupt interval about 17.8 → 26.4 ms) and the panel nearly
unusable; on that image `info` read `0xD204` as `01 00 00 00` although its trailer is unchanged (the image differs
from the vendor image only at `0x16b8-0x16b9` and the checksum word), so `cstfw flash` refused and `recover` was used
(G-I2C-4); `cfg[0xb4]` = 320 produced counter restarts, most likely watchdog resets (issue #7; section 7). What the
code says about the rate: every frame waits for the tick and reloads the timer with `0x20000a1e` units **[C]**;
that the period restarts at the frame start, so that a frame lasts at least one period, is **[I]** (G-TIME-1). That
gives about 9.1 ms while touched with the vendor `cfg[0x6b]` = 9, so about 110 reports/s is the ceiling, matching
the 110 frames/s measured after every lift **[I]**; 120 Hz needs `cfg[0x6b]` <= 8 and shortens the watchdog window
(24 periods) **[C]**. The measured rates, the configuration series
and the development image S are in [touch-controller.md](touch-controller.md); changes are driven by measurement,
one small step at a time.

## 14. Writing a replacement application (route A)

A practical recipe for a new flash application that keeps using the ROM library and behaves like the vendor
application. Nothing here has been built or flashed; it follows from sections 3-12. Every flash of such an image
needs Jakub's explicit approval and the review and procedure in [touch-controller.md](touch-controller.md#flashing-procedure).

### 14.1 Toolchain

What is needed: a bare-metal ARMv6-M compiler and binutils, for example the GNU Arm toolchain `arm-none-eabi-gcc`
or `clang --target=armv6m-none-eabi` with `ld.lld`, plus `objcopy` to produce a raw binary **[C]** (Cortex-M0,
Thumb only, no FPU, no hardware divide). The panel's Buildroot toolchain in the Lima VM targets aarch64 Linux and is
not one of them **[C]** (`aarch64-none-linux-gnu-gcc` in `touch-controller.md`). Flags:

```
-mcpu=cortex-m0 -mthumb -mfloat-abi=soft -Os -ffreestanding -fno-common -fno-builtin
-ffunction-sections -fdata-sections -fno-unwind-tables -fno-asynchronous-unwind-tables
-nostdlib -nostartfiles -fno-tree-loop-distribute-patterns -Wl,--gc-sections -Wl,-T,cst226se.ld -lgcc
```

GCC may turn copy and zero loops (the skeleton's `reset_handler`, 14.5) into calls of `memcpy`/`memset` even with
`-ffreestanding`; with `-nostdlib` that fails to link, and a hand-written `memset` could be compiled into a call to
itself. `-fno-tree-loop-distribute-patterns` stops that; otherwise supply `memcpy`, `memmove`, `memset` and
`memcmp` (GCC requires them in a freestanding build) **[C]** (GCC documentation, "Standards").

`-lgcc` supplies `__aeabi_idiv`/`__aeabi_idivmod`. **Division by zero.** The ROM relies on the vendor result for
`b == 0`: quotient 0 and remainder `a` (14.4). The vendor's `0x1454` is instruction for instruction libgcc's ARMv6-M
`__aeabi_idivmod` (`THUMB1_Div_Negative` with `rev` and the 6-bit steps at `0x14d4-0x1512`, `Ldivbyzero_negative`
at `0x1588-0x158e`, and the `THUMB_LDIV0` exit `push {r0, lr}; movs r0, #0; ...; pop {r1, pc}` at `0x1590-0x1598`,
whose `bl __aeabi_idiv0` is two `mov r8, r8` here) **[C]** bytes, **[I]** that it was built from libgcc. In
current libgcc (`libgcc/config/arm/lib1funcs.S`, macros `THUMB_LDIV0` for `NOT_ISA_TARGET_32BIT` and `L_dvmd_tls`,
gcc master read 2026-12-01) a zero divisor on ARMv6-M calls `__aeabi_idiv0` with r0 = 0 and returns what it
returns, with the dividend in r1; the default `__aeabi_idiv0` is a weak `bx lr`, so the result is quotient 0,
remainder `a`, like the vendor. The saturated quotient (`0x7fffffff` / `0x80000000`) is only the Thumb-2 and ARM
code path **[C]** for the source text, untested on a built binary. The result therefore depends on which
`__aeabi_idiv0` gets linked (newlib, a C library or an RTOS may trap or abort). Safe option: test `b == 0` in the
callbacks themselves (14.5: `return b ? a / b : 0;` and `return b ? a % b : a;`) so that no library divide ever
sees a zero divisor. Cortex-M0 faults on unaligned
half-word and word accesses, and a fault resets the chip through the HardFault handler **[C]** (architecture;
`0x0428`); keep `-mno-unaligned-access` (the default for `armv6m`) and do not cast byte pointers to wider types.

### 14.2 Memory layout

| Region | Range | Rule | Evidence |
|---|---|---|---|
| vectors | `0x0000-0x0053` | 21 words: SP, reset, NMI, HardFault, 7 reserved/zero, SVCall, 2 zero, PendSV, SysTick, IRQ0-4 | 3.1 **[C]** |
| code, read-only data | `0x0054-0x1dd3` | anything; keep clear of `0x1dd4` | 3.4 **[C]** |
| configuration | anywhere in flash, 4-byte aligned, with the vendor layout up to `cfg+0x1fb` plus the sub-tables at `cfg+0x200..0x347` | the ROM reads the main table only through `0x20000ae8` and the sub-tables only through `0x20000a8c-0x20000a9c`; keeping it at `0x1604` lets `cstimg.py set` edit it unchanged | 2, 3.4, 12.1 **[C]** |
| markers and trailer | `0x1dd4-0x1dff` | keep `0x1dd4-0x1dfb` byte for byte as in the vendor image: no code reads the markers, but whether the boot loader checks any of them is unknown (G-BOOT-5); `0x1de4-0x1df7` must equal the vendor rows for `cstfw` anyway; version at `0x1df8` (raise it only knowingly, 3.4); checksum at `0x1dfc` | 3.2 **[C]**, G-BOOT-5 **[U]** |
| image | `0x0000-0x1dff` | exactly 7680 bytes, zero padded | 3.1 **[C]** |
| application RAM | `0x20000000-0x2000036f` | `0x20000000-0x2000006f`: the skeleton's handler-visible variables at the vendor addresses (`rowcb_last_line` `0x20000000`, `palm_holdoff` `0x20000002`, `frame_counter` `0x2000000c`, `report` `0x20000010`, `report_sent` `0x20000064`, `recal_mark` `0x20000065`, `frame_counter2` `0x20000068`, `halt_flag` `0x2000006c`), absolute symbols in the linker script; `0x20000070-0x2000036f`: `.data`, `.bss` and the stack | 3.3, 12.3 **[C]** |
| report buffer | 81 bytes at `0x20000010` | `0x20000aec` must point at it when `0x894c` runs. Keep it at the vendor address while the vendor-identical `i2c_slave` (14.5) is used: that handler stores one data byte after a `0xD1xx` command at `report + 0xd1` and lets a one-address-byte read return `report + b` for `b` up to `0xff`; with `report` at `0x20000010` these are the deep stack bytes `0x20000010-0x2000010f`, as on the vendor image (8.2), elsewhere they could be live variables | 8.2, 8.4 **[C]** |
| stack | top `0x20000370` (vendor `0x2000036c`) | at least 700 bytes free below it | 12.5 **[I]** (G-MEM-2) |
| ROM RAM | `0x20000370-0x20000aef` | never allocate; access only the documented shared variables | 12.3 **[C]** |
| above `0x20000aef` | | do not use until G-MEM-1 is settled | **[U]** |

The configuration table: [touch-firmware-config.md](touch-firmware-config.md) gives every configuration value
with its meaning (Jakub's decision, 2026-12-01: documented parameters are documentation, not vendor code). What is
never committed is the binary: the vendor image, dumps of its regions, and code (CLAUDE.md). A new application
therefore builds its configuration table either from the documented values (a source file written from
touch-firmware-config.md) or by copying the block `0x1604-0x194f` from the local, git-ignored vendor or S image
(`local/firmware/hynitron/`) at build time; the generated binary section is not committed in either case. A linker script in outline (no comments allowed in repository scripts, so the structure is
explained here: vectors first, then code, the configuration at its fixed address, the trailer at `0x1dd4`; RAM
sections stop below the ROM's block; the shared ROM variables are absolute symbols):

```
MEMORY
{
  FLASH (rx)  : ORIGIN = 0x00000000, LENGTH = 0x1dd4
  TRAILER (r) : ORIGIN = 0x00001dd4, LENGTH = 0x2c
  RAM (rwx)   : ORIGIN = 0x20000070, LENGTH = 0x300
}
SECTIONS
{
  .vectors 0x0 : { KEEP(*(.vectors)) } > FLASH
  .text : { *(.text*) *(.rodata*) } > FLASH
  .cfg 0x1604 : { KEEP(*(.cfg)) } > FLASH
  .data : { _data_start = .; *(.data*) _data_end = .; } > RAM AT > FLASH
  _data_load = LOADADDR(.data);
  .bss (NOLOAD) : { _bss_start = .; *(.bss*) *(COMMON) _bss_end = .; } > RAM
  .trailer : { KEEP(*(.trailer)) } > TRAILER
  _stack_top = 0x20000370;
  rowcb_last_line = 0x20000000;
  palm_holdoff = 0x20000002;
  frame_counter = 0x2000000c;
  report = 0x20000010;
  report_sent = 0x20000064;
  recal_mark = 0x20000065;
  frame_counter2 = 0x20000068;
  halt_flag = 0x2000006c;
  rom_flags = 0x20000ab0;
  rom_callbacks = 0x20000ab4;
  rom_cfg_ptr = 0x20000ae8;
  rom_i2c_base = 0x20000aec;
}
```

Check after linking that `.text` ends below `0x1604` if the configuration stays there, and that `.bss` ends at or
below `_stack_top - 700` (so `.data` and `.bss` together get at most 68 bytes from `0x20000070`, as on the vendor
image, whose variables all live below `0x20000070`); `reset_handler` (14.5) zeroes `0x20000000-0x2000006f`
itself, because those variables are not in `.bss`.

### 14.3 Start-up

The vendor reset handler does no RAM initialisation (3.3), and whether the boot loader clears RAM is open
(G-BOOT-4), so a new application should do it itself **[I]**, in this order: copy `.data`, zero `.bss`, zero
`0x20000370-0x20000aef`, and only then `app_init`, which stores the configuration pointer, the five table pointers
and the callbacks into that block and calls the ROM (the vendor relies on `0x8e2c`/`0x8e92` and on what was in RAM;
zeroing first is the safe superset; zeroing after `app_init` would wipe the pointers, 12.1). The reset handler and
the vector table are in the skeleton (14.5); every handler entry in the vector table must have the Thumb bit set
(odd address, as the vendor's `0x0435`, `0x0429`, `0x00f9`...), which the compiler and linker do for function
symbols. The watchdog state at reset is not known (G-TIME-4); keep start-up short (the vendor reaches the first
frame in well under one 60-unit tick) **[I]**.

### 14.4 Callbacks (exact register contract)

All callbacks are called with `blx` from the ROM, must follow the AAPCS (r4-r7 preserved, result in r0) and must
not fault **[C]** (the ROM keeps live values in r4-r7 across the calls, for example the line number in r4 around
`0xc27c`).

```c
int32_t cb_div(int32_t a, int32_t b);
int32_t cb_mod(int32_t a, int32_t b);
uint32_t cb_edge(uint32_t off_u8, uint32_t axis, const int16_t *peak, const int16_t *inner, uint32_t row, uint32_t col);
void cb_row(int16_t *line_samples, uint32_t line, uint64_t *next_mask);
void cb_afe(void);
void detect_hook(void);
```

| Slot | Contract | Default when 0 | Evidence |
|---|---|---|---|
| `0x20000ab4` `cb_div` | signed quotient, truncating toward zero; for `b == 0` the vendor returns 0 (`0x1454` → `0x1588-0x1598`: `movs r0, #0`) and the ROM depends on it (for example a zero-sum centroid); test `b == 0` yourself (14.1) | none, the ROM calls the slot blindly | `0x045c` **[C]** |
| `0x20000ab8` `cb_mod` | signed remainder with the sign of `a`; for `b == 0` the vendor returns `a` (`0x0464` returns r1, and the zero-divisor exit `pop {r1, pc}` at `0x1598` puts the pushed dividend in r1) | none | `0x0464`, `0x1590-0x1598` **[C]** |
| `0x20000abc` `cb_edge` | Called by `centroid` `0xa344` for a candidate whose peak lies on the first or last column (axis 0) or row (axis 1), once per axis (`0xaaac-0xab48`, axis in `[sp,#0xb4]`). r0 = the edge-offset byte loaded **unsigned** (`ldrb` at `0xab24`/`0xab38`) from `cfg[0x5b]` (X, first column), `cfg[0x5c]` (X, last), `cfg[0x5d]` (Y, first row), `cfg[0x5e]` (Y, last); r1 = axis, 0 = X, 1 = Y; r2 = pointer to the peak's s16 value, r3 = pointer to its inner neighbour along that axis (`0xab06-0xab14`); `[sp]` = the peak row, `[sp+4]` = the peak column (`0xab30-0xab36`). Vendor `0x0aa8`: ignores r0 and reads the offset itself, signed (`ldrsb` `0x0ac2-0x0ad8`), choosing it by the index alone: the far byte (`cfg[0x5c]`/`0x5e`) when the column (axis 0) or row (axis 1) is != 0, else the near byte; `x = min(\|*inner\| << 7 / *peak, 127)` through `cb_div`, mirrored `x = 256 - x` when (axis 1 and row != 0) or (axis 0 and col != 0), i.e. at the last row or column, then `x + offset` clamped to 0..256 (`0x0ada-0x0b1c`). Exact widths: `*inner` and `*peak` are loaded with `ldrsh` (sign-extended to 32 bits), `\|*inner\|` is the 32-bit `rsbs` (so -32768 gives 32768, shifted to `0x400000`), and the divide is `cb_div(\|inner\| << 7, *peak)` called through the slot `0x20000ab4` (`ldr r2, [r2, #4]; blx r2` at `0x0aea-0x0aee`), not directly; the cap is a signed compare (`cmp r0, #0x7f; ble` at `0x0af0`), so a negative quotient (negative peak) is kept, and the mirror and the clamp then act on it (far edge: 256 - x > 256, so 256 unless the offset brings it back; near edge: x + offset, clamped at 0); a zero peak gives x = `cb_div`'s zero-divisor result, 0 with the vendor `cb_div` (far edge 256 + offset, near edge 0 + offset, both clamped). On an axis of length 1 (index 0 is also the last) the ROM passes the far byte in r0 and the inner pointer one step back (`0xaaf6-0xab0e`, `idx == len - 1` is tested first), but the vendor callback sees index 0 and uses the near byte without the mirror; `rom_edge_default` adds the far byte r0, also without the mirror; the vendor configuration (8 columns, 13 rows) never has such an axis. The ROM adds `ldrsb` of the X or Y linearity table (`0x20000a9c` / `0x20000a98`) to the result (`0xab40`); off the edges it uses `table + 0x80` without calling the slot (`0xab44`) | ROM `rom_edge_default` `0xa2f6`: the same arithmetic, but it adds r0 as passed, unsigned (`adds r0, r0, r5` at `0xa332`). With the vendor offsets `cfg[0x5b..0x5e]` = `0a f6 0a f6` the far-edge offset -10 becomes +246 and every far-edge sub-position clamps to 256 (the vendor gives `246 - x`, x = 0..127), i.e. 10-137 Q8 units further out: 2.3-32 X units on column 7 and 1.4-19.8 Y units on row 12 (algorithms 11), and the inner/peak ratio no longer matters there, so leaving the slot at 0 is **not** equivalent to the vendor callback; supply a callback, or use only non-negative offsets | `0xaaac-0xab48`, `0x0aa8-0x0b1c`, `0xa2f6-0xa342`, configuration bytes **[C]** |
| `0x20000ac0` `cb_row` | called once per converted row and pass from `scan_passes` `0xc0fc` with r0 = that row's 8 samples at `0x20000668 + 16 * row` (raw u16 values <= 255, filter them in place), r1 = row, r2 = the u64 mask of rows to convert again (OR bits into it; only pass 0's marks are used, `0xc2a0`); no fourth argument (r3 holds the callback's own address) | ROM `0xbd70` | `0xc206-0xc27c` **[C]**; vendor behaviour in algorithms 4 |
| `0x20000ac4` `cb_afe` | loads the AFE set-up registers; the vendor `0x0180`, in this order: `0x4000108a` = `cfg[0x9c] << 8 \| cfg[0x65]`; `0x40001082` = `0x122` if `cfg[0x9c]` != 0, else `0x102`; `0x40001086` = `cfg16(0xb4)`; `0x40001088` = `cfg[0x66] << 8 \| cfg[0x64]`; `0x4000106e` = `cfg[0x68] << 8 \| cfg[0x67]` (`0x0180-0x01cc`); the skeleton's `cb_afe` (14.5) is this function | ROM `0xb4d8` (different `0x40001082` values) | `0x0180`, `0xb3e4`, `0x8490` **[C]** |
| `0xb022` r0 | hook, called by `detect_core` `0xae7c` only in the second detection pass (`0x20000a5d >= 10`, never with `cfg[0x22]` = 0); the vendor passes `noise_stat_cm` `0x068b`, which runs once per frame from the frame loop anyway | 0 allowed with any `cfg[0x22]`: `detect_core` keeps the hook in lr (`0xae80`) and skips the `blx` when it is 0 (`0xaf14-0xaf18`: `mov r0, lr; cmp r0, #0; beq 0xaf1c`), so 0 never branches to address 0. With `cfg[0x22]` = 0 a hook of 0 behaves exactly like the vendor's; with `cfg[0x22]` != 0 and `0x20000a5d >= 10` it differs in that `noise_stat_cm` does not run a second time inside detection | section 5, `0xae7c-0xaf1c` **[C]** |

### 14.5 Initialisation and the frame loop in C

A skeleton that reproduces the vendor order step by step (sections 4-5). `cb_afe` is given in full (14.4). The
signal functions the vendor implements in flash (`row_spread_stat`, `raised_map_counter`, `noise_stat_cm`, `proximity`, `tracker`,
`gesture_post`) are specified in [touch-firmware-algorithms.md](touch-firmware-algorithms.md) and only declared
here; the I²C handler `i2c_slave` is given in full, as a transcription of `0x0d58` (section 8.2) that
`tools/touchfw/re/emu/check_i2c.py` compares with the vendor code event by event. Addresses are those of this ROM dump **[C]**; a ROM of another revision
may differ (G-BOOT-9).

```c
#include <stdint.h>

#define R8(a) (*(volatile uint8_t *)(a))
#define R16(a) (*(volatile uint16_t *)(a))
#define R32(a) (*(volatile uint32_t *)(a))
#define ROMFN(a, t) ((t)((uint32_t)(a) | 1u))

typedef void (*vfn)(void);
typedef void (*u32fn)(uint32_t);
typedef uint32_t (*rfn)(void);

#define FLAGS R8(0x20000ab0)
#define MODE R8(0x20000ab2)
#define TICK R8(0x20000aa0)
#define PERIOD R8(0x20000a1e)
#define TOUCHES R8(0x20000a23)
#define KEY_STATE R8(0x20000a60)
#define KEY_COUNT R8(0x20000a66)
#define GESTURE R8(0x20000a71)
#define QUIET R8(0x20000a1d)
#define I2C_BASE R32(0x20000aec)
#define I2C_INDEX R32(0x20000a28)
#define I2C_COUNT R8(0x20000a25)
#define I2C_SENTINEL 0xffffu
#define I2C_CAP 0x51u

extern const uint8_t cfg[];
extern volatile uint8_t report[0x51];
extern volatile uint8_t rowcb_last_line;
extern volatile uint8_t halt_flag;
extern volatile uint8_t report_sent;
extern volatile uint8_t recal_mark;
extern volatile uint8_t palm_holdoff;
extern volatile uint32_t frame_counter;
extern volatile uint32_t frame_counter2;

uint32_t cb_edge(uint32_t off_u8, uint32_t axis, const int16_t *peak, const int16_t *inner, uint32_t row, uint32_t col);
void cb_row(int16_t *line_samples, uint32_t line, uint64_t *next_mask);
void row_spread_stat(void);
void raised_map_counter(void);
void noise_stat_cm(void);
void proximity(void);
void tracker(void);
void gesture_post(void);

int32_t cb_div(int32_t a, int32_t b)
{
    return b != 0 ? a / b : 0;
}

int32_t cb_mod(int32_t a, int32_t b)
{
    return b != 0 ? a % b : a;
}

void cb_afe(void)
{
    R16(0x4000108a) = (uint16_t)(cfg[0x9c] << 8 | cfg[0x65]);
    R16(0x40001082) = cfg[0x9c] ? 0x122 : 0x102;
    R16(0x40001086) = (uint16_t)(cfg[0xb5] << 8 | cfg[0xb4]);
    R16(0x40001088) = (uint16_t)(cfg[0x66] << 8 | cfg[0x64]);
    R16(0x4000106e) = (uint16_t)(cfg[0x68] << 8 | cfg[0x67]);
}

static void int_level(int high)
{
    uint8_t m = (uint8_t)(1u << cfg[0x26]);

    if (high)
        R8(0x40001000) |= m;
    else
        R8(0x40001000) &= (uint8_t)~m;
}

static void int_pin_init(void)
{
    uint8_t m = (uint8_t)(1u << cfg[0x26]);

    R8(0x40001002) &= (uint8_t)~m;
    R8(0x40001001) &= (uint8_t)~m;
    R8(0x40001000) |= m;
    R8(0x40001004) |= m;
    R8(0x40001005) &= (uint8_t)~m;
    R8(0x40001003) |= m;
}

static void app_init(void)
{
    R32(0x20000ae8) = (uint32_t)cfg;
    R32(0x20000a8c) = (uint32_t)&cfg[0x232];
    R32(0x20000a90) = (uint32_t)&cfg[0x244];
    R32(0x20000a94) = (uint32_t)&cfg[0x320];
    R32(0x20000a98) = (uint32_t)&cfg[0x200];
    R32(0x20000a9c) = (uint32_t)&cfg[0x220];
    R32(0x20000aec) = (uint32_t)report;
    R32(0x20000ab4) = (uint32_t)cb_div;
    R32(0x20000ab8) = (uint32_t)cb_mod;
    R32(0x20000abc) = (uint32_t)cb_edge;
    R32(0x20000ac0) = (uint32_t)cb_row;
    R32(0x20000ac4) = (uint32_t)cb_afe;
    R8(0x40001036) = 0xf0;
    report[0x4c] = 0xa8;
    report[0x4b] = 0;
    report[0x46] = 2;
    report[0x45] = 3;
    ROMFN(0xdfe8, vfn)();
    ROMFN(0xdfe0, vfn)();
    ROMFN(0xdfd8, u32fn)(60);
    ROMFN(0xdfd0, vfn)();
    ROMFN(0xdfc8, vfn)();
    int_pin_init();
    ROMFN(0xdfc0, vfn)();
}

static void publish(void)
{
    int want;

    if (MODE != 0 && ROMFN(0xdf38, rfn)() != 0)
        return;
    want = (TOUCHES != 0 || (KEY_COUNT >= cfg[0x28] && (KEY_STATE & 0x80))) && GESTURE == 0;
    if (!want) {
        if (recal_mark == 0x55 || (report_sent == 0x55 && QUIET == 6)) {
            report_sent = 0;
            recal_mark = 0;
            report[0] = 0;
            report[6] = 0xab;
            report[5] = 0;
            int_level(MODE != 0);
        }
        return;
    }
    report_sent = 0x55;
    if (palm_holdoff != 0 && MODE == 0) {
        if (palm_holdoff == 59 || palm_holdoff == 1) {
            report[0] = 0xab;
            for (int i = 1; i <= 5; i++)
                report[i] = 0;
            report[6] = 0xab;
            int_level(0);
            ROMFN(0xd516, u32fn)(100);
            int_level(1);
        }
        return;
    }
    for (uint32_t n = 0; n < 37500 && report[0] != 0xab; n++)
        ;
    R32(0x20000aec) = (uint32_t)report;
    ROMFN(0xdf40, vfn)();
    int_level(MODE != 0);
}

static void frame_wait(void)
{
    while (TICK == 0)
        __asm volatile("wfi");
    if (FLAGS & 0x08) {
        R8(0x40001038) = 1;
        R32(0x40000000) |= 8;
        ROMFN(0x8f4a, u32fn)(0);
        int_level(1);
        FLAGS &= (uint8_t)~0x10;
        while (!(FLAGS & 0x10))
            __asm volatile("wfi");
        R8(0x40001038) = 0;
        FLAGS |= 0x01;
    }
    frame_counter2++;
    report[0x47] = (uint8_t)frame_counter2;
    report[0x48] = (uint8_t)(frame_counter2 >> 8);
    report[0x49] = (uint8_t)(frame_counter2 >> 16);
    report[0x4a] = (uint8_t)(frame_counter2 >> 24);
    if (halt_flag)
        for (;;)
            __asm volatile("wfi");
}

static void frame_loop(void)
{
    FLAGS |= 0x01;
    while (MODE != 6) {
        ROMFN(0xdfb8, vfn)();
        frame_counter++;
        if (halt_flag)
            TICK = 24;
        ROMFN(0xdfb0, vfn)();
        if (FLAGS & 0x01)
            recal_mark = 0x55;
        ROMFN(0xdfa8, vfn)();
        row_spread_stat();
        if (cfg[0x21] != 0)
            ROMFN(0xdfa0, vfn)();
        if (!((cfg[0x21] >> 4) != 0 && PERIOD != cfg[0x6b])) {
            ROMFN(0xdf98, vfn)();
            rowcb_last_line = 0;
            ROMFN(0xdf90, vfn)();
            raised_map_counter();
            ROMFN(0xdf88, vfn)();
            noise_stat_cm();
            R8(0x20000a49) = 1;
            if (MODE == 0)
                int_level(1);
            else if (MODE == 2)
                int_level(0);
            proximity();
            ROMFN(0xdf80, vfn)();
            ROMFN(0xdf68, vfn)();
            ROMFN(0xdf60, u32fn)((uint32_t)noise_stat_cm);
            ROMFN(0xdf58, vfn)();
            tracker();
            gesture_post();
        }
        publish();
        frame_wait();
    }
}

void i2c_slave(void)
{
    uint32_t status = R16(0x40002004) & 0xcfu;
    volatile uint8_t *base = (volatile uint8_t *)I2C_BASE;
    uint32_t index = I2C_INDEX;
    uint32_t reg, counter, sum;
    uint8_t count;

    if (status == 9) {
        I2C_COUNT = 0;
        if (!(R16(0x40002006) & 1u)) {
            R16(0x40002004) = 0x10;
            return;
        }
        status = 5;
    }
    if (status == 5) {
        if (index == I2C_SENTINEL) {
            R16(0x40002006) = 0xa5;
        } else {
            R16(0x40002006) = base[index];
            I2C_INDEX = ++index;
            if (index >= I2C_CAP)
                I2C_INDEX = I2C_SENTINEL;
        }
        R16(0x40002004) = 0x14;
        return;
    }
    if (status != 1) {
        R16(0x40002004) = 0;
        return;
    }
    count = I2C_COUNT;
    if (count >= 2) {
        if (index != I2C_SENTINEL) {
            base[index] = (uint8_t)R16(0x40002006);
            index = I2C_INDEX + 1;
            I2C_INDEX = index;
            if (index >= I2C_CAP)
                I2C_INDEX = I2C_SENTINEL;
        }
    } else if (count == 0) {
        I2C_BASE = (uint32_t)report;
        I2C_INDEX = R16(0x40002006);
    } else {
        reg = (uint16_t)((index << 8) + R16(0x40002006));
        if (reg - 0xd100u <= 0x20u) {
            ROMFN(0x8a28, u32fn)(reg & 0xffu);
            if (reg == 0xd10e) {
                ROMFN(0xdfd8, u32fn)(1);
                TICK = 24;
                halt_flag = 1;
            }
        } else if (reg == 0xd040) {
            I2C_INDEX = 0x40;
            counter = frame_counter;
            report[0x40] = (uint8_t)(counter >> 24);
            report[0x41] = (uint8_t)(counter >> 16);
            report[0x42] = (uint8_t)(counter >> 8);
            report[0x43] = (uint8_t)counter;
            sum = report[0x40] + report[0x41] + report[0x42] + report[0x43] + 0xa5u;
            report[0x44] = (uint8_t)(sum >> 8);
            report[0x45] = (uint8_t)sum;
        } else if (reg - 0xd1f0u <= 0x23u) {
            I2C_INDEX = reg - 0xd1f0u;
            I2C_BASE = 0x1de0;
        } else if (reg - 0xd220u <= 0x20u) {
            I2C_INDEX = reg - 0xd220u;
            I2C_BASE = 0x1dc0;
        } else if (reg - 0xd000u <= 0x50u) {
            I2C_INDEX = reg - 0xd000u;
        } else {
            I2C_INDEX = I2C_SENTINEL;
        }
    }
    I2C_COUNT = (uint8_t)(I2C_COUNT + 1);
    R16(0x40002004) = 0x10;
}

int main(void)
{
    app_init();
    for (;;) {
        if (MODE == 0)
            frame_loop();
        else if (MODE == 6)
            ROMFN(0xdf28, vfn)();
    }
}

void irq1_tick(void)
{
    R16(0x40000202) = R16(0x40000202);
    if (TICK < 0xff)
        TICK++;
    if (TICK < 24)
        R16(0x40000204) = 0;
}

void irq2_gpio(void)
{
    R8(0x40001006) &= (uint8_t)~cfg[9];
    R8(0x40001009) = cfg[9];
    TICK = 1;
}

void irq3_afe(void)
{
    R16(0x40001084) |= 0x80;
    ROMFN(0xdf20, vfn)();
}

void irq4_i2c(void)
{
    if (FLAGS & 0x40) {
        FLAGS |= 0x80;
        R16(0x40002002) &= (uint16_t)~0x80;
        return;
    }
    i2c_slave();
}

void hardfault(void)
{
    R32(0xe000ed0c) = 0x05fa0004;
    for (;;)
        ;
}

void irq_unused(void)
{
    for (;;)
        ;
}

extern uint8_t _data_start[], _data_end[], _bss_start[], _bss_end[];
extern const uint8_t _data_load[];
extern uint32_t _stack_top[];

void reset_handler(void)
{
    const uint8_t *src = _data_load;
    uint8_t *dst;
    volatile uint32_t *word;

    for (dst = _data_start; dst < _data_end; dst++)
        *dst = *src++;
    for (dst = _bss_start; dst < _bss_end; dst++)
        *dst = 0;
    for (word = (volatile uint32_t *)0x20000000; word < (volatile uint32_t *)0x20000070; word++)
        *word = 0;
    for (word = (volatile uint32_t *)0x20000370; word < (volatile uint32_t *)0x20000af0; word++)
        *word = 0;
    main();
    for (;;)
        ;
}

__attribute__((section(".vectors"), used))
void (*const vectors[21])(void) = {
    (void (*)(void))_stack_top, reset_handler, 0, hardfault,
    0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0,
    irq_unused, irq1_tick, irq2_gpio, irq3_afe, irq4_i2c,
};
```

Notes on the skeleton **[C]** unless marked: the variables `rowcb_last_line`, `palm_holdoff`, `frame_counter`,
`report`, `report_sent`, `recal_mark`, `frame_counter2` and `halt_flag` sit at the vendor addresses
(`0x20000000-0x2000006c`, linker symbols in 14.2); nothing in the ROM reads them, so for the frame loop their
placement would be free, but the vendor-identical `i2c_slave` makes `report`'s position visible on the bus (14.2,
report buffer row), so the plan keeps the vendor layout. `report[]` must be the buffer `0x20000aec` points at;
`0x8a28` (`D1xx`) and `0x8f4a` have no veneer in use and are called directly (`0x0dde`, `0x049a`). The
`0x40000000 |= 8` before sleep and the GPIO bits are copied without knowing their meaning (G-AFE-3, G-PWR-1).

`i2c_slave` and `irq4_i2c` are the vendor's handler, transcribed: they keep the vendor's variables `0x20000aec`,
`0x20000a28` and `0x20000a25`, make every peripheral and RAM access of the 8.2 table in the same order and width,
and reproduce the vendor's stray accesses on purpose (one data byte after `0xD1xx` goes to `report + 0xd1`, data
after `0xD1F0`/`0xD220` to flash, reads run to `0x1e30`). `check_i2c.py --c` builds exactly these two functions
from this block with clang and compares them with the vendor code event by event (8.2). **The plan is one handler
for stage 1: this vendor-identical one** (14.7). A hardened handler (its own window base in application RAM instead
of the shared `0x20000aec`, which only `report_build` `0x894c` reads among the code in use, so `publish` could set
it right before the `0xdf40` call; per-window caps; no stores to the flash windows; no stray byte at `report +
0xd1`) is a later variant: it changes what a host sees in the corner cases of 8.2, needs its own model in
`check_i2c.py`, and is not needed by the hosts in use **[I]**.

The configuration sub-table pointers are derived from `cfg` (`&cfg[0x200]`, `&cfg[0x220]`, `&cfg[0x232]`,
`&cfg[0x244]`, `&cfg[0x320]`: the vendor offsets of `0x1804`, `0x1824`, `0x1836`, `0x1848`, `0x1924` from `0x1604`), so the configuration
block `0x1604-0x194f`, built from the documented values or copied from the local vendor or S image (14.2), may sit
anywhere (3.4). `cb_div` and
`cb_mod` reproduce the vendor's zero-divisor results without relying on the library (14.1); the compiler's `/` and
`%` become `__aeabi_idiv`/`__aeabi_idivmod` calls only with a non-zero divisor. `reset_handler` follows 14.3:
initialise RAM (`.data`, `.bss`, the vendor-layout variables `0x20000000-0x2000006f`), zero the ROM block, then
`main` (which calls `app_init`); the vector table matches 3.1 with
`irq_unused` for IRQ0 like the vendor's branch-to-self `0x00f8`.

### 14.6 Packaging

One flow, with the linker script of 14.2:

1. At build time, generate the `.cfg` section from the documented configuration values (touch-firmware-config.md)
   or from the block `0x1604-0x194f` of the local vendor or S image (14.2), and the `.trailer` section with the
   bytes of `0x1dd4-0x1dfb` byte for byte (markers, the 20 identity bytes `0d 00 08 00 e0 01 e0 01 dc 5f ca ca 02 03 00 00 01 4b a8 00` at `0x1de4`, the
   version word at `0x1df8`; G-BOOT-5), followed by a zero checksum word at `0x1dfc`. `cstfw` compares the identity
   bytes with the chip's `0xD1F4-0xD207` before flashing and with the new application's answer after flashing
   **[C]** (`tools/touchfw/cstfw.c` `ident`, `load_image`, `flash`).
2. Link, then `objcopy -O binary --gap-fill 0` **[C]** (binutils): the output runs from `0x0000` to the end of
   `.trailer` and must be exactly `0x1e00` = 7680 bytes; any other size is a layout error.
3. Patch the checksum word at `0x1dfc`: `0x55` plus the sum of the 1919 little-endian words `0x0000-0x1dfb`, the
   Python snippet in 3.2. `cstimg.py set` only edits an image whose checksum already matches, so the first
   checksum is written by the build; then `cstimg.py show <image>` must print the expected version and checksum
   **[C]** (`cstimg.py load`), and `cmp` of `0x1dd4-0x1dfb` against the source image must show no difference.
4. The new application must answer `D101`, serve `0xD1F0-0xD20F` from flash and accept `D109`, or the
   post-flash check of `cstfw` (three `info` reads, about 1 s) fails with rc 4 and the next `flash` is refused,
   leaving only `recover` **[C]** (`cstfw.c` `flash`). Keep the `0xD040` counter and its check value: the
   vendor kernel's ESD check and `touchprobe counter` (PR #24; main's `touchprobe` has no frame counter) read it **[C]**.
5. Never ship such an image into a build that can boot the vendor Android kernel: its driver re-flashes the vendor
   image when the version is not higher **[C]**.

### 14.7 Staged test plan (each flash needs Jakub's approval)

Every stage uses the existing procedure in [touch-controller.md](touch-controller.md#flashing-procedure) unchanged:
panel lock, `Start`/`Done` in issue #7, review of the image by the senior embedded reviewer on Fable 5.2 before it
is flashed, `boot-check` first, `flash` with the current checksum from `info`, the 60 s no-touch gate, the flash
log, and the way back (flash S `0x42098f28` with the new image's checksum as `--current-checksum`, or `recover`
with the vendor image when the application no longer answers). The only addition is a read-only measurement before
stage 1.

**Precondition of stage 1: G-BOOT-3 (met on 2026-12-01).** The read-only measurement (a) below ran on image S
**[C, measured 2026-12-01, PR #45]**: boot window 6.1-27.9 ms after reset release, closing when the application starts; no entry while the
application runs; a second way in 5.8-7.0 ms after `D1 0E` (section 10). For recovery this means **[I]**: a new application
should not be able to shorten or block the window, because none of its code runs before about 28 ms; `cstfw`'s entry (tries at
12, about 18.5 and 25 ms after a 10 ms reset pulse) falls inside it; and `D1 0E` gives a way in without the reset
line, but only while an application that handles it runs. What stays unproven is entry against an application that
faults at start, which only a flash could show (not proposed). Precondition (b) stays: in the stage-0 review, confirm that the image does not touch the I²C pins `cfg[0x61]`/`cfg[0x62]` or their GPIO and pad registers (`0x40001001-0x40001005`, `0x40000028`) before `i2c_init` `0x8d80`, and that its start-up before the first frame is as short as the vendor's (14.3). Boot entry against an application that faults at start can only be shown
by flashing one, which is the risk itself; it is not proposed (G-BOOT-3; the same rule in
[touch-controller.md](touch-controller.md#flashing-an-application-that-is-not-vendor-code)).

| Stage | Image | Pass criterion (read-only measurements already in use) | Risk |
|---|---|---|---|
| 0 | none | offline: image size 7680, `cstimg.py show` passes, `0x1dd4-0x1dfb` identical to the vendor image, map file shows `.bss` and stack below `0x20000370`, review of the start-up against precondition (b) above; G-BOOT-3 measured (a): done 2026-12-01 | none |
| 1 | minimal: init, the vendor-identical I²C handler `irq4_i2c`/`i2c_slave` of 14.5 with the vendor RAM layout of 14.2, trailer windows, `D040` counter in a timer-paced loop, no scanning. Gate before the review: the built 7680-byte image itself, `check_i2c.py --flash <stage-1 image> --entry vector` and the same with `--rom-dispatch` (the image's own IRQ4 vector, handler and RAM layout run against the model), 0 mismatches | `cstfw` rc 0 with `done and verified`; `info` rows; `touchprobe counter` (PR #24) shows about 83 frames/s (our route A step-0 image: about 110 frames/s, see [touch-firmware-app.md](touch-firmware-app.md) 7); no INT | low for the AFE (none active); the real risk is a first image that does not run: `recover` was shown once, against a running vendor-derived application (2026-11-27), never against one that faults or holds the bus, hence the G-BOOT-3 precondition |
| 2 | full vendor-order frame loop (14.5) with the vendor configuration | same as 1 plus idle 12.07 ms frames, post-lift 9.09 ms, the 60 s gate, `touchprobe` capture compared with the vendor image's captures | medium: ghost touches; kiosk paused per the procedure |
| 3 | stage 2 with the S configuration | compare with S captures (series method in `touch-controller.md`) | medium |

Open points that can change this plan: G-BOOT-3 (boot-entry window after reset; precondition (a) met, above),
G-BOOT-2 (bad checksum handling), G-BOOT-4 (RAM at reset), G-BOOT-5 (trailer checks; kept byte for byte),
G-TIME-4 (watchdog at reset), G-MEM-1 (RAM size), G-BOOT-9 (ROM revision on other panels).

## Corrections in this revision

Against the revision of 2026-12-01 morning (and older documents), each settled from the binaries:

| Was | Is | Evidence |
|---|---|---|
| "the application also calls ROM internals directly: `0x8690, 0x88ce, ...`" | live direct calls are `0x8a28`, `0x8f4a`, `0x95a4`, `0x98ac`, `0x9ad0`, `0x9cb4`, `0xd516`; `0x8690`/`0x88ce` only from dead `0x0c32` | callers in the listing **[C]** |
| `0xdf68 → 9116` "gesture" | touch-key handler (returns when `cfg[7]` = 0); gesture is `0x9378` (`0xdf48`) | `0x911c` **[C]** |
| `0xdfd8 → b4b4` "AFE/timer loader" | tick/watchdog timer reload only | `0xb4b4` touches only `0x40000200-0x4000020a` **[C]** |
| "mode 0 → per-frame loop; mode 6 → stream" (as the whole state machine) | the frame loop runs in every mode but 6; modes 1-5, 7, A-C differ only in publish, INT and dumps | `0x03b2`, `0x887a` **[C]** |
| frame loop order without `0x025c` | `0x025c` every frame; `0x068a` once per frame from `0x0356`; its hook path in detection is off in the vendor configuration (round 1 wrongly said two or three times) | `0x0318`, `0xaec8-0xaed0`, `0xb062-0xb07c` **[C]** |
| "the first five frames scan all lines" | frames since the last `0x8e92` (init or recalibration) | `0x8f20`, `0xc11a` **[C]** |
| `0x172c` table "8 RX channels" read at `+2` | `cfg+0x128` (`0x172c`) are the RX pin registers; results come from `cfg+0x150` (`0x1754`) pointers `0x40001064, 0x40001040...` at `+2` | `0xb75a`, `0xb81a` **[C]** |
| `D10E` "arms the watchdog" | also sets `0x2000006c`, which stops the frame loop in `wfi`; measured 2026-12-01: the watchdog resets the chip 1.3-2.5 ms after the command, before the halt is reached | `0x0df4`, `0x04ec` **[C]** |
| `0xd516` "absolute time unknown"; elsewhere "5000 ≈ 5 ms" | 233 cycles per unit; 5000 ≈ 48 ms at the 24.19 MHz of mode 1 (G-TIME-3) | instruction count **[C]**, clock **[I]** |
| `0xD040`: "6 bytes counter + 16-bit sum + `0xA5`" | 4 counter bytes and the 16-bit sum `0xA5 + b0..b3`; snapshot at address write | `0x0dfc` **[C]** |
| `0xD049` "customer id" | bits 16-31 of the second frame counter | `0x04d6` **[C]** |
| ROM-read window "stateless" | stateless and not write-protected | trampoline bytes **[C]** |
| "`cfg[0xb4]=170` changed the `0xD204` id" | the trailer was unchanged; one `info` read returned `01 00 00 00` | byte diff, flash log **[C]** |
| scatter table described as part of start-up | never executed; `.bss` not zeroed by the application | `0x0434` **[C]** |
| `0xcb88` "short baseline scan" | noise listen: `cfg[0x10]` conversions with the TX drive bits cleared, per-column min/max for `0xb9d0`; feeds no reference | `0xcc0e-0xcc14`, algorithms 3 **[C]** |
| `0xb9d0` "pass-0 line selection preparation" | noise classification: column masks, level, pass count of the next frame, detection threshold base; selects no rows | `0xbd5c-0xbd68`, `0xc160`, algorithms 5 **[C]** |
| `0xb022` writes "slots"; `0xb6e6` writes `0x40001088` | `0xb022` writes the candidates and the blob flags of `0x200007d0`; `0xb6e6` sets the RX channel registers to `0xf00` through `0xb660(1, 0)` and does not touch `0x40001088` | `0xb72c`, `0xb68e-0xb6a8`, algorithms 10, 11 **[C]** |
| reference: `0x20000398` and `0x2000044c` meanings, calibration helpers `0xb0a0-0xb2bc` **[I]** | the reference (baseline), the last raw sample, and the calibration steps, all **[C]** | `0xd232-0xd23c`, `0x0ee8`, algorithms 4, 9 **[C]** |
| `0x8a28` "34-entry byte switch" (and "33-case" elsewhere) | 33 cases plus default, count `0x21` | `0xd53c-0xd554` **[C]** |
| ROM-read stub "30 bytes" | 32 bytes, 28 of them differ from the padding, within `0x1980-0x199d` | `tools/touchfw/cst-read-trampoline.py`, byte diff of `trampoline-vendor.bin` **[C]** |
| watchdog resets with `cfg[0xb4]` = 320 "measured" | counter restarts measured; the watchdog as their cause inferred | issue #7 **[C]** / **[I]** |
| route-A contract without the table pointers; skeleton with absolute table addresses | `0x20000a8c-0x20000a9c` are required (the centroid reads the linearity tables through them every frame); the skeleton derives them from `cfg` | `0xaad4`, `0xaaf2`, `0x01d8-0x01ec` **[C]** |
| `cb_edge` r0 "a node byte, unused by the vendor"; ROM default as a fallback | r0 = the edge-offset byte `cfg[0x5b..0x5e]` loaded unsigned, r1 = axis, stack words = peak row and column; the ROM default adds r0 unsigned, so negative offsets break | `0xab24`, `0xab38`, `0xa332`, `0x0ac2-0x0ad8` **[C]** |
| `cb_mod` contract silent on `b == 0`; `-lgcc` divide taken as is | vendor: quotient 0, remainder `a`; libgcc on ARMv6-M gives the same through the default `__aeabi_idiv0`, but the callbacks should test `b == 0` themselves | `0x1588-0x1598`; `lib1funcs.S` **[C]** |
| `state_reset` "`0x20000ac8` and others 0" | `0x20000ac8` = 1; the full list in 12.2 | `0x8f1c` **[C]** |
| stack worst path through `0xa2f6`, 544 bytes, "about 660" peak | through the vendor `0x0aa8`, 552 bytes; peak 676 with IRQ4 and IRQ1 nested | frame sizes **[C]**, path **[I]** |
| boot-loader data rows `<A0> <18 + 4k>` | `(0xA018 + 4k) >> 8`, `& 0xff`; the high byte changes from k = 58 | `cstfw.c` **[C]** |
| markers "optional" | kept byte for byte (G-BOOT-5) | G-BOOT-5 **[U]** |
| `trk_smooth_post` "un-reports a single touch from the first missed frame" (reference) | the `0x20` marker is cleared in every pass (`0x11b2`): a single touch is silent on missed frames 1-2, reported pressed at the extrapolated position on missed frame 3, with event 0 on frame 4 | `0x1194-0x11b4`, `0x10c2-0x1114`; round-4 review emulation **[C]** |
| "the first frame after `app_init` does not wait" | only the calibration frame does not wait; `frame_start` clears the tick that `app_init` set | `0x8e1e`, `0x8f0e` **[C]** |
| `0x1E00-0x1E2F` through the `0xD1F0` window | `0x1E00-0x1E30` (index `0x50` passes the cap) | `0x0daa` **[C]** |
| scan-phase stack 256 / 488 | 280 / 512 (through `noise_classify`) | frame sizes **[C]** |
| ROM-read stub "30 bytes differ" | 28 | byte diff **[C]** |
| configuration "vendor data, never committed" | documented values stay in touch-firmware-config.md; only binaries, region dumps and code are never committed | Jakub, 2026-12-01 |
| "`D1 0E` halts the frame loop until the watchdog resets the chip, after an unknown time" | the chip resets 1.3-2.5 ms after `D1 0E`; the watchdog fires one or two timer periods after the last feed | read-only probes 80, 81, 90 **[C, measured 2026-12-01, PR #45]** |
| CPU clock about 16 MHz (from the 23.5 ms ack-wait excess) | 24.19 MHz in mode 1, derived from a measured loop time **[I]**; the ack-wait reading conflicts with it | probes 70, 71 **[C, measured 2026-12-01, PR #45]** |
| "whether the watchdog runs while the loop waits for `D106`" open | it does not reset the chip in deep sleep or in the wait for `D106` (35 s) | probes 100-102 **[C, measured 2026-12-01, PR #45]** |

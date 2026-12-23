# Touch controller (Hynitron CST226SE)

Entry point for everything about the panel's touch controller: how it is wired, which documents describe its firmware, what the development panel runs today, the tools and the only safe way to flash it, the complete history of the on-panel experiments of 2026-11-25 to 2026-12-01, and the measurement method. State as of 2026-12-01.

Confidence tags as in [touch-firmware.md](touch-firmware.md): **[C]** confirmed from instructions, bytes or a measurement; **[I]** inferred; **[U]** unknown or disputed. Times are UTC unless marked "local" (the panel and Jakub are on UTC+1; capture file names carry local time).

## Reading order

| Document | Read it for |
|---|---|
| this file | hardware and wiring, current state, tools and flashing procedure, experiment history, measurement method |
| [touch-firmware.md](touch-firmware.md) | architecture and control flow: memory regions, boot and reset, image format (vector table, scatter-load, configuration area, trailer, checksum), main loop and modes, interrupts, timer and watchdog, I²C slave and `0xD1xx` commands, the `0xA0xx` boot loader protocol, the ROM-library contract, how the ROM was read |
| [touch-firmware-reference.md](touch-firmware-reference.md) | tables: memory map, RAM variables, MMIO registers, function catalogue (flash and ROM), I²C register map |
| [touch-firmware-algorithms.md](touch-firmware-algorithms.md) | the signal path as reimplementable specification: scan sequencing, AFE programming, baseline, noise handling and the mains-locked extra pass, row marking, detection, centroid, tracking, smoothing and dead band, report and acknowledge |
| [touch-firmware-config.md](touch-firmware-config.md) | every byte of the configuration area `0x1604-0x194f` (followed by the unused scatter-load table `0x1950-0x196f`): readers, meaning, vendor value, value in S, measured effect of changes |
| [touch-firmware-gaps.md](touch-firmware-gaps.md) | register of open questions with the experiment that settles each |
| [touch-readonly-probes.md](touch-readonly-probes.md) | plan, safety argument and results of the read-only panel session of 2026-12-01 |
| [performance.md](performance.md#touch-controller-report-rate-2026-11-27) | host side: what the browser receives, `wallview-touch` resampling |
| [test-log.md](test-log.md) | dated hardware test entries |

Paths through the set:

- Operating or flashing the controller: this file only ("Current state", "Tools", "Flashing procedure").
- Writing a new flash application on top of the factory ROM (route A): touch-firmware.md, then the reference, config and gaps documents, and the flash-side functions the application must provide, which are specified in touch-firmware-algorithms.md: section 4 (`cb_row`), section 7 (`noise_stat_cm`, `row_spread_stat`, `raised_map_counter`), section 11 (the edge callback `cb_edge`, `0x0aa8`), section 12 (`tracker`, `trk_rule`, `trk_smooth_post`), section 14 (flash dead band), section 15 (`proximity`, `gesture_post` `0x096c`) and section 16 (`publish` and the acknowledge), and the I²C slave handler `i2c_slave` (`0x0d58`) with its IRQ4 wrapper `irq4_i2c` (`0x014a`): per-event register table in touch-firmware.md section 8.2, C transcription in section 14.5, both checked against the vendor code by `tools/touchfw/re/emu/check_i2c.py` (issue #46); what the peripheral itself does between events is open (G-I2C-9); a handler that reproduces the vendor sequence, with IRQ4 at the vendor priority and no interrupt-masked code, should not need it [I]. The AFE callback `cb_afe_loader` (flash `0x0180`) is specified in touch-firmware.md section 14.4 (row `0x20000ac4`) and in the section 14.5 skeleton, with its register values in algorithms section 2.1. Before the first flash of such an image, read "Flashing an application that is not vendor code" below.
- Writing firmware without the ROM library (route B): additionally all of touch-firmware-algorithms.md and the MMIO tables of the reference. Route B is not fully specified yet; what is missing is listed under "Blocking items" in [touch-firmware-gaps.md](touch-firmware-gaps.md#can-we-write-our-own-firmware-today).
- Planning a new experiment: "Measurement method" and "Experiment history" below, then the gaps register.

## Hardware

| Item | Value | Evidence |
|---|---|---|
| Chip | Hynitron CST226SE, ARM Cortex-M0, on the back side of the main board; answers on I²C even with the touch panel cable unplugged | [phase0-findings.md](phase0-findings.md), [test-log.md](test-log.md) 2026-11-25 [C] |
| Rewritable flash | `0x0000-0x1DFF`, 7680 bytes, 15 pages of 512 bytes: the application and its configuration area | vendor update routine writes exactly this [C] |
| ROM runtime library | `0x8000-0xDFFF`, 24576 bytes, outside what the update protocol writes (mask ROM or protected flash is unknown); dumped 2026-11-30 | [touch-firmware.md](touch-firmware.md) section 1 [C] |
| Boot loader (`0xA0xx` protocol) | not in the dumped ROM window; location unknown | touch-firmware.md sections 2 and 10 [C] absence, [I] placement (G-BOOT-1) |
| I²C | bus `i2c1` (`/dev/i2c-1`), address `0x5a`, no `clock-frequency` in the device tree, so 100 kHz; a 28-byte report read plus acknowledge takes 3.5-3.7 ms | `kernel/dts/px30-itead-nspanel-pro.dts`, [performance.md](performance.md#touch-controller-report-rate-2026-11-27) [C] |
| INT | GPIO0_B5 = `gpiochip0` line 13, falling edge; controller pin is GPIO bit `cfg[0x26]` = 2 of its port `0x40001000` | device tree; touch-firmware.md section 8.5 [C] |
| Reset | GPIO0_B4 = `gpiochip0` line 12, active low | device tree; vendor DT `wake-gpio` [C] |
| Sensor | 13 TX rows x 8 RX columns = 104 nodes (trailer row `0xD1F4` = `0d 00 08 00`) | image trailer [C] |
| Coordinates | 0-480 on both axes (`0xD1F8` = `e0 01 e0 01`). Raw X is the RX axis: 8 columns of 60 units, boundaries at 60, 120 ... 420. Raw Y is the TX axis: 13 rows of 480/13 = 36.92 units | touch-firmware-algorithms.md section 11 [C]; measured row/column effects in the history [C] |
| Orientation | the device tree sets `touchscreen-swapped-x-y`: screen horizontal is raw Y (across the rows), screen vertical is raw X | [test-log.md](test-log.md) 2026-11-26 [C] |
| Physical scale | about 0.16 mm per unit (provisional, never measured with a caliper); column pitch about 9-10 mm, row pitch about 5.5-6 mm | measurement protocol draft on PR #24 [I]; a ruler or caliper measurement on the panel is listed with the other unmeasured items under G-TRK-5 |
| Vendor Android device tree | declares both `cst226se@5a` (`HYN,CST226SE`) and `cst226@1a` (`HYN,CST226`, another chip, not fitted on this unit) | `reference/vendor/px30-evb-ddr3-v10-nspanel-pro-86-vendor.dts` [C] |

Identification rows (`cstfw info`, registers `0xD1F4-0xD20F`, served from the flash trailer `0x1DE4-0x1DFF` in any mode):

| Row | Vendor image | Image S | Meaning |
|---|---|---|---|
| `d1f4` | `0d 00 08 00` | same | 13 TX, 8 RX |
| `d1f8` | `e0 01 e0 01` | same | 480 x 480 |
| `d1fc` | `dc 5f ca ca` | same | check code `0xcaca5fdc` (patch 0002 sets the driver's `ic_chkcode` to `0xcaca0000`) |
| `d200` | `02 03 00 00` | same | unknown: no public driver reads it, and the other public CST226SE image has the same bytes ("Public vendor sources") [C bytes, U meaning]; whether the boot loader checks it belongs to G-BOOT-5 |
| `d204` | `01 4b a8 00` | same | project `0x4b01`, chip type `0x00a8` |
| `d208` | `01 00 00 03` | same | version `0x03000001` (no modified image changes it) |
| `d20c` | `41 0e 63 99` | `28 8f 09 42` | trailer checksum, little endian: `0x99630e41` / `0x42098f28` |

`d20c` is read from the trailer, not computed; only the boot loader's `0xA008` is computed over the flash content (`cstfw boot-checksum`). The checksum is a 32-bit additive sum, so two different images can share it (for example `sweep-01605-16.bin` and `sweep-01669-8.bin`, both `0x99231241`) [C]. Identify images by sha256 on the Mac, not by checksum alone.

## Host software

### Kernel driver

The mainline `hynitron_cstxxx` driver binds as `Hynitron-TS`, device `1-005a`, input device "Hynitron cst3xx Touchscreen". Our patches on main:

- `kernel/patches/0002-input-hynitron-cstxxx-add-cst226se.patch`: `hynitron,cst226se` with 5 slots, check code `0xcaca0000` and a no-op `bootloader_enter`, because the chip does not answer the CST3xx boot check (the CST3xx boot-check register, I²C `A0 02`, reads 0; this chip's own boot check is I²C `0xA003 == 0x55`) [C].
- `kernel/patches/0004-input-hynitron-cstxxx-ack-failed-reads.patch`: acknowledge a touch read even when its check byte is wrong, as the vendor driver does [C].

The mainline driver never writes the controller's flash: its chip data has no update hook (`firmware_info`, `bootloader_enter`, `init_input`, `report_touch` only) [I; confirm with `grep -n request_firmware drivers/input/touchscreen/hynitron_cstxxx.c`]. Whatever image is in the chip stays there across reboots and kernel updates.

Not on main: PR #22 (`claude/project-thread-brfduo`) adds `kernel/patches/0006-input-hynitron-cstxxx-keep-contact-across-unpressed-reports.patch`, which keeps a contact across one unpressed read. Its number collides with main's `0006-thermal-rockchip-...` and must be renumbered before a merge. The host review of 2026-11-29 showed it bridges only the single-read pattern: the driver registers slots with `INPUT_MT_DROP_UNUSED`, so the controller's count-0 release report drops a kept slot (with F/H timing it bridged 28 of 123 dropouts) [C from source and replay]. It ran on the development panel only as a kexec trial (2026-11-28 to 2026-11-30); the panel's installed kernel does not have it.

### Vendor Android driver

The vendor kernel in `extract/boot.img` (Linux 4.4.138) carries the CST226SE image and updates it at probe and resume: it reads `0xD20C` and `0xD208` (at probe after `D1 06`), and re-flashes its built-in image when the checksum differs and the chip version is not higher [C]. Booting the vendor kernel would therefore put the vendor image back on any panel whose controller holds a modified image with version `0x03000001`, if the update completes (see [Open decision](#open-decision-shipping-a-modified-image)); the re-flash comes from the vendor kernel in `boot` at probe, not from `system` [I, static; never tried]. Other behaviour [C, static]: a lift is reported on the first frame with no pressed point (no debounce); interrupt rising edge, oneshot; an ESD work every 1.0 s (300 jiffies at `CONFIG_HZ=300`) sends `D1 09` and reads `0xD040` up to five times, resetting the chip when the counter check fails; `D1 05` at suspend; no factory-test, raw or difference path (`D1 01`, `D1 02` never sent). The update protocol is in [touch-firmware.md](touch-firmware.md); an independent second reading of the vendor routine (2026-11-27, `local/touchfw-second-reader.md`, git-ignored) matched `cstfw.c` byte for byte.

### Host stack (resampling and false-lift bridging)

The controller reports at an irregular interval (vendor configuration: new coordinates 13-75 ms apart; S: 80.9 and 82.2 delivered reports/s while moving in the two series-S runs, 78.7 over whole runs; `metrics/compare-P-vs-S-seriesS.txt` on PR #24) and with short false lift-offs, so `wallview-touch` (`buildroot/board/wallview/touch/wallview-touch.c`, started by `S35wallview-touch` unless `/data/wallview/touch-resampling` is `off`) grabs the device and feeds the browser a virtual touchscreen at 120 Hz with interpolation and prediction ([performance.md](performance.md#touch-controller-report-rate-2026-11-27)). The version on main only resamples (`WALLVIEW_TOUCH_RATE`, `LATENCY_MS`, `PREDICTION_MS`, `MAX_GAP_MS`). Lift bridging (hold, rejoin, coast, gap blend) is on PR #22 (0ce6512, run as a trial from `/tmp/lab` 2026-11-29/30); a path-based hold with a touch slop (279104b) exists only on the local branch `claude/touch-dropout-hold` on the Mac. The host reviews on PR #24 (`docs/touch-host-review-2026-11-29.md`, three rounds, the last for Chromium) replayed the real daemon on the H, P and S captures: with 279104b and `GAP_BLEND_MIN_MS=20 REJOIN_PX=100` no false lift reached userspace on S or P, at the cost of every drag release arriving 150-175 ms after the finger left; for Chromium they recommend `HOLD_MAX_PX_PER_S=700 LIFT_MS=120 COAST_MS=400 SLOP=1`, because Chromium drops fling velocity when the up comes 80 ms or more after the last move. None of this is decided or on main; the controller-side numbers below are what the host has to work with.

## Current state (2026-12-01)

### Development panel

| Item | State | Evidence |
|---|---|---|
| Controller image | **S** (`snap-P.bin`), version `0x03000001`, checksum `0x42098f28`, sha256 `d2ddc8840897da5a1360681c99a0ec9f74a983dffa41be745bbcdecf8ee1ded7` | boot-loader verified after the last write, 2026-11-30 (issue #7; `local/touchfw-flash-count.txt` line 86) [C]; read again on 2026-12-01 in the read-only probe session (`boot-checksum` `0x42098f28` before, at the checkpoint and at the end; the S info rows in every `info` block; issue #7 Done of 11:37 UTC) [C] |
| What S is | vendor image + `cfg[0xae]` = 0 (dead band off, `0x16b2`) + `cfg[0xb2]` = -40 (`0x16b6`: `f4 ff` -> `d8 ff`) + neighbour-row marking off (`0x0f70` `09 d0` -> `09 e0`, `0x0f8a` `0b d2` -> `0b e0`) + the (0,0)-candidate hook (`0x126a` `0e 27 0e 88` -> `00 f0 89 fb`, 36 bytes at `0x1980-0x19a3`) + checksum | byte diff against the vendor image, 2026-12-01 [C] |
| Rebuild | `cstimg.py set <vendor> F.bin 0x16b2=0:u16 0x16b6=65496:u16` (F, `0x99070e41`), then `series/mkpatch.py F.bin P.bin tools/touchfw` (P, `0xa7071e41`), then `snapfix/mkpatch-snap.py P.bin S.bin tools/touchfw` (S): reproduces `snap-P.bin` byte for byte (run offline 2026-12-01). The two `mkpatch` scripts are on PR #24 only. | [C] |
| History of the default | vendor -> A (2026-11-29 16:42) -> H (21:12) -> F (21:48) -> P (22:29) -> S (23:45; 00:45 local on 2026-11-30) -> ROM-read trampoline and back to S (2026-11-30, evening) | flash log [C] |
| Writes to this chip | 86 programming runs in `local/touchfw-flash-count.txt`, every one rc 0 and verified by the boot loader. Issue #7 and the PR #24 test log number S as write 86 (88 after the ROM read): two runs before 2026-11-29 16:14 are missing from the file or double-counted in the numbering, which one is not known (G-OPS-1). Flash endurance of the chip is unknown (G-BOOT-7). The read-only probe session of 2026-12-01 sent no programming command and adds no write; it did enter boot mode many times (`A0 01 AA` only, left by a reset pulse). | [C] count, [U] the two |
| Host side | installed primary slot: kernel without the keep-contact patch, `wallview-touch` from main, WebKit kiosk (after the T3 DRAM test of 2026-11-30 ended the kexec and Chromium trials) | issue #7 comments of 2026-11-30 [C] |
| Failed-flash marker | none expected: the last programming run ended verified, driver rebound, touch working (issue #7, 2026-11-30); the read-only session of 2026-12-01 required the absence of the failed-flash marker as a start condition and passed it (plan step `00-state`, PR #45 `docs/touch-readonly-probes.md` section 5.3), ran without the flash runner that writes it, and ended with the driver rebound and `wallview-touch` running | [I] |

### Other units

The development panel is the only working unit; there is no separate reference panel to compare against (Jakub, 2026-12-01). The first unit has not booted since 2026-11-11 (the vendor U-Boot hangs on a mainline DTB written to `recovery` with a boot-recovery request in `misc`) and has no network, ADB or ssh; its touch controller cannot be reached until the unit is recovered over UART or MaskROM. The ROM has therefore been read from one chip only (G-BOOT-9).

### What survives a reboot

| Survives reboot and power cycle | Gone after a reboot |
|---|---|
| the controller's flash image (S) | the panel lock and a runner's hold on it |
| `/data/wallview/cstfw-failed` (failed-flash marker; while it exists only `recover` may touch the chip) | `/tmp/cstfw.run/` (run directory), `/tmp/cstfw.agent-pids` |
| `/data/wallview/cstfw-candidate` (the manifest of the candidate on the chip) | a SIGSTOP of `wallview-agent` by the runner, the reboot hold |
| `/data/wallview/cstfw-recovery/` (writer, script and vendor image for `recover`), `cstfw-writes.log`, `cstfw-logs/` | the release of a candidate: after a reboot the driver is bound whether or not `release` was run |
| `/data/wallview/cstfw-current` (checksum bookkeeping of `sweep.sh`, PR #24; only as correct as the last sweep left it, so trust `info` instead) | kexec trial kernels and anything run from `/tmp` (the PR #22 daemon, the touch lab) |

After a reboot the kernel binds the driver again. If a flash had failed, the marker is still there and touch must not be used until `recover` succeeded. With a candidate on the chip, the candidate is also in use after a reboot; `session-begin` unbinds the driver and pauses the agent again.

### Open decision: shipping a modified image

Only the development panel runs S, and it got it by hand. Nothing ships it. Facts for the decision (Jakub's; G-OPS-2):

- S is a modification of vendor firmware and may not be committed or distributed (repository rule). An installer would have to build S on the user's side from the user's own vendor image (from their `boot.img` backup), as the rebuild row above does, and flash it with `cstfw`.
- The mainline driver never flashes, so every panel keeps the vendor image unless a tool flashes it. Booting Android (`wallview-boot android`) would flash the vendor image back [I, from the vendor update rule; never tried]. The re-flash comes from the vendor kernel in `boot` at probe, so it would also run when `system` holds no Android [I, static; never tried]. Android itself starts only while `system` still holds it; `system` has not held Android on the development panel since 2026-11-27, and since the A/B migration it holds slot B ([OTA migration](ota.md#migration-of-the-development-panel)). There the vendor boot does not come back by itself (a boot loop per the [OTA failure table](ota.md#power-cut-or-failure-at-each-step), or a stop in Loader mode once Android's init fails to mount `system`) [I, never tried] until the BOOT button or USB, with the panel opened, brings WallView back. Whether the vendor update (about 9 s or more, [boot loader protocol](touch-firmware.md#10-boot-loader-protocol-host-side)) finishes before that boot fails depends on whether the vendor driver runs it inside probe or in a worker; the vendor kernel has not been read for that yet, and an interrupted update leaves a partly written flash.
- A field flash is the risk class of a kernel or boot change (CLAUDE.md): recovery depends on the boot loader, which has been reliable in 86 runs on one chip, every one started from a running vendor-derived application. Its entry window has been measured (6.1-27.9 ms after reset, G-BOOT-3), but the boot loader itself is neither documented nor dumped (G-BOOT-1).
- What S has and has not been tested for is in "Experiment history" and in review 4: no soak, no two-finger test, no wet finger, no palm, no second panel, no blind comparison with enough runs (G-TRK-5).

### Way back from S

In a session ([flashing procedure](#flashing-procedure)): `tools/touchfw/panel-cstfw.sh root@PANEL flash <vendor image> 0x42098f28 --erase-and-program` for the vendor image (`0x99630e41`), or `flash <manifest> 0x42098f28 --erase-and-program` for P (`0xa7071e41`), F (`0x99070e41`) or A (`0x99230e41`), each with its own [manifest](#candidate-manifest). On rc 3 or a failed flash: `recover` with the vendor image.

## Tools

### Inventory

| Tool | Where | Runs on | Purpose |
|---|---|---|---|
| `tools/touchfw/cstfw.c` | main | panel | `info`, `boot-check`, `boot-checksum`, `flash`, `flash --recover` |
| `tools/touchfw/cstfw.c` with the read-only subcommands `reset`, `boot-probe`, `watch`, `peek`, and the session plan `docs/touch-readonly-probes.md` | main (PR #45, merged 2026-12-01) | panel | reset, boot-window and watchdog-entry probes, INT and frame-counter watch, window reads; used once, 2026-12-01 (see below) |
| `tools/touchfw/panel-cstfw.sh` | main | Mac | builds and pins the writer, checks manifests and images, uploads, starts the commands of `cstfw-run.sh` on the panel, keeps the log of this machine |
| `tools/touchfw/cstfw-run.sh` | main | panel | every check and state change on the panel, and the detached runner of a write; also usable by hand |
| `tools/touchfw/cstimg.py` | main | Mac | `show` an image's front-end fields, `set` bytes of the main table `0x1604-0x16cb` into a new file with a new checksum |
| `tools/touchfw/cst-read-trampoline.py` | main | Mac | builds the ROM-read image (vendor + read window at `0xC000`, checksum `0xdf5511a8`) |
| `tools/touchfw/cstrom.c` | main | panel | reads memory through that window: `selftest`, `probe`, `dump` |
| `tools/perf/touchprobe.c`, `touchprobe.py`, `panel-touchprobe.sh` | main (without the frame counter) | panel / Mac | raw reads with the driver unbound: INT edges, `0xD000` reads, acknowledge |
| `touchprobe.c` and `panel-touchprobe.sh` with `counter<ms>`, `level`/`poll<ms>`, `mode06`/`mode09` (`touchprobe.py` is unchanged) | PR #24 | | frame counter `0xD040` and one optional mode command |
| `tools/touchfw/sweep.sh`, `sweep-summary.py` | PR #24 | Mac | one image per field: build, flash from the recorded checksum, no-finger gate, capture, summary |
| `tools/perf/captures/touchfw-sweep-2026-11-29/series/*.sh`, `mkpatch.py` | PR #24 | Mac | the series scripts and the P patch builder |
| `tools/touchfw/snapfix/` (`mkpatch-snap.py`, `tramp.s`, `wallview-touch-snap.patch`) | PR #24 | Mac | the S hook builder and an unmerged host snap filter |
| `tools/perf/touchmetrics.py` | PR #24 | Mac | the shared metrics (definitions under "Measurement method"; its help text points to a `metrics.md` that does not exist) and a bootstrap comparison over runs (`--a <files> --b <files>`, `--resamples`) |
| `tools/perf/rawtee.c` | PR #24 | panel | grabs the touchscreen, forwards through a uinput clone ("Hynitron tee"), logs raw events with CLOCK_MONOTONIC |
| `tools/perf/mainslock.py` | PR #24 | Mac | extra-pass share and 100 Hz phase lock of a capture |
| `tools/touchfw/re/cstre.py` | main (PR #43) | Mac | annotated disassembly of the flash image and the ROM dump, cross-references, `cfg` readers, image diffs, `check-docs` for the addresses and gap IDs in `docs/touch-*.md`, `check-symbols` for `symbols.tsv` ([README](../tools/touchfw/re/README.md)) |
| `tools/touchfw/re/emu/` | main (PR #43) | Mac | unicorn emulation checks that run ROM and flash functions next to the transcriptions in `touch-firmware-algorithms.md`: `check_detect.py`, `check_cost.py` and `check_assign.py` for detection, centroid, `trk_cost` and `trk_assign` (§10-§12.2), and `check_signal.py` with 18 checks over the rest of the signal path (noise listen, conversion and pin helpers, row callback, noise classification, difference image, flash statistics, baseline drift, weak-candidate drop, second reference, tracker and post-pass, smoothing, proximity, report, frame period). `--fault` plants a known error in each model, so you can see every check fail ([README](../tools/touchfw/re/README.md#emulation-checks-emu)) |
| `tools/touchfw/re/rr_combs.py` | main (PR #43) | Mac | splits the INT rising-edge intervals of `touchprobe` captures into back-to-back and timer-paced combs (G-SIG-5) ([README](../tools/touchfw/re/README.md#bare-frame-combs-rr_combspy)) |
| `tools/perf/touch-lab/` (`server.py`, `lab-panel.sh`, `index.html`, `lab.js`, `analyze.py`, `sweep.html`) | PR #24 (`protocol.html` on PR #22) | Mac and panel browser | guided and blind touch sessions, guided capture pages |
| `tools/perf/touch-tests/` (with `ha/*.yaml`, a Home Assistant test dashboard), `tools/perf/touch-draw.html`, `buildroot/board/wallview/touch/wallview-touch-replay.c` and `wallview-touch-test.c` | PR #22 | browser / VM | host-side test pages and offline replay of captures through the daemon |

Until PR #24 and PR #22 are merged, the tools marked with them exist only on those branches.

### `cstfw` (on the panel)

Refuses while the kernel driver is bound. Uses the reset line only if `/dev/gpiochip0` is `gpio0` and line 12 is free. Reads are write + STOP + read like the vendor driver; every programming transaction is retried up to 5 times like the vendor helpers; from the first reset on, HUP, INT, TERM, QUIT and PIPE are ignored.

- `info`: the seven identification rows.
- `boot-check`: reset, `A0 01 AA`, `0xA003 == 0x55`, reset. No erase, page or data command.
- `boot-checksum`: as `boot-check` plus `0xA000`/`0xA008`. Measured 2026-11-27: before any programming the boot loader answers `0xA000 = 01` and `0xA008` = checksum of the flash content [C].
- `flash <image> --current-checksum <0x...> --erase-and-program`: refuses with rc 2, before the chip is touched, unless the image is a 7680-byte CST226SE 13x8 480x480 project `0x4b01` image with a valid checksum; refuses with rc 3 unless the chip's identification `0xD1F4-0xD207` equals the image's and `0xD20C` equals `--current-checksum`. Then the vendor sequence, up to 5 attempts from page 0, boot-loader checksum compare, and a check that the new application answers with the image's checksum.
- `flash <vendor image> --recover --erase-and-program`: the same without reading the chip first; only the vendor image (`0x99630e41`) is accepted.
- `info` wraps its reads in `D1 01` ... `D1 09`; the trailer rows are readable in every mode, so `D1 01` is not required (touch-firmware.md section 8.2).

Read-only subcommands (PR #45, merged 2026-12-01; plan, byte-level traffic and the argument why none of them can program the flash: [touch-readonly-probes.md](touch-readonly-probes.md) sections 2 and 2.1). They refuse while the driver is bound, like the others:

- `reset`: a reset pulse, 60 ms, then `info`.
- `boot-probe <0-1000>` / `noreset` / `poll` / `wdt`: one `A0 01 AA` at a given delay after reset release, or without a reset, or repeated about every 1.5 ms until boot mode answers, or after a `D1 0E`. Each reads `0xA003` (`55` boot mode, `a5` application, or no acknowledge), then ends with a reset and `info`. The only boot-mode bytes sent are `A0 01 AA` and the read address `A0 03`, as in `boot-check`; signals are ignored until the closing reset.
- `watch <ms> <s> [cmd]`: polls the INT line (line 13 as input, no line event) and optionally reads `0xD040-0xD04A` every period. It can send one of `D1 05`, `D1 06`, `D1 09`, `D1 0A`, `D1 0E`, only after a `0xD040` read with a matching sum.
- `peek <reg> <1-81>`: reads from one window, `0xD000-0xD050`, `0xD1F0-0xD213` or `0xD220-0xD240`, within the handler's `0x51` cap.

A trailer-window read (`info`, `peek 0xd1f0`, `peek 0xd220`) while a touch is tracked can make the firmware store a report into flash addresses (G-I2C-6), so these subcommands run only with nobody touching the panel (plan section 2.2). With this source, `boot-checksum` passed three times in the read-only session of 2026-12-01; the flash path has not run with it yet, so run `boot-check` once more before the next real flash (precondition 1 of the flashing procedure).

Differences from the vendor sequence (none in the bytes of a successful flash; `tools/touchfw/cstfw.c`, `local/touchfw-second-reader.md`): 12 ms after reset instead of `msleep(10)`; 6 ms after each `A0 01 AA` try, acknowledged or not (vendor 1 ms); `0xA000` polled every 4 ms until it reads exactly `0x01`; a checksum mismatch starts a new attempt (the vendor gives up); an unacknowledged `A0 06 EE` is only reported; runs under SCHED_FIFO 50 with `mlockall`; before programming it checks identification and current checksum, after programming it reads the info rows again (60, 200 and 500 ms, with resets) until the new checksum answers.

| Exit code | Meaning | What to do |
|---|---|---|
| 0 | done, prints `cstfw: done and verified` | nothing |
| 2 | refused before touching the chip | fix the arguments or unbind |
| 3 | refused after reading the chip, nothing written | wrong `--current-checksum` or identification differs: check with `info`; if the identification row reads wrong (2026-11-27, image `cfg[0xb4]` = 170) use `recover` |
| 5 | boot mode never reached, nothing written | retry later; check the reset line |
| 1 | `flash`: programming failed after 5 attempts, flash may be partly written. `info`, `boot-check`, `boot-checksum`: a read failed or boot mode was not reached, nothing written | after `flash`: do not power off, do not bind the driver, `recover`; otherwise: check the bus and retry |
| 4 | programmed, the new application does not answer as expected (checked three times over about 1 s) | `recover` |
| 6 (runner) | rc 0 without the `done and verified` line | treated as a failure: `recover` |

### `panel-cstfw.sh` (on the Mac)

`panel-cstfw.sh build`, or `panel-cstfw.sh root@<panel>` with one of:

| Command | What it does |
|---|---|
| `session-begin <vendor image>` | takes the panel lock and a reboot hold, stores the recovery files on the panel. Refuses while an update or a slot write runs or waits for its restart, on a slot on trial, on a test boot, and when `/data` is not writable. Safe to repeat |
| `info`, `boot-check`, `boot-checksum` | reads the chip with the stored writer; unbinds the driver for the read and binds it again if it was bound |
| `watch <0-1000 ms> <1-120 s> [0xd105]` | watches the interrupt line with the driver unbound; with 0 ms nothing is sent to the chip. The only command it can send first is `D1 05` (deep sleep); the driver then stays unbound, because binding it would wake the chip |
| `flash <vendor image or manifest> <current checksum> --erase-and-program` | writes the vendor image or a candidate |
| `release` | binds the driver to a verified candidate |
| `return <manifest> --erase-and-program` | writes the return image of the manifest over the candidate, or after a `recover` |
| `recover <vendor image> --erase-and-program [--override-limit]` | writes the vendor image without reading the chip first |
| `session-end` | proves what is on the chip, then restores normal operation and gives up hold and lock |
| `touch-lost` | the end when recovery has finally failed |
| `rehearse fail\|hang\|die`, `rehearse clear` | runs a write without a writer: it fails, hangs, or its runner dies. No I2C device is opened and no writer is in the run directory |
| `follow`, `state` | only read; `state` ends with the next command to use |

**The writer.** `build` compiles `cstfw` in the Lima VM into `local/touchfw/cstfw` (another directory: `WALLVIEW_TOUCHFW_DIR`) and prints its sha256. The compiler is Arm GNU Toolchain 14.2.Rel1 (the external toolchain of the Buildroot configuration); `WALLVIEW_TOUCHFW_CC` names it by a path below the VM's home directory when it is not in `build/br/host/bin`. The VM sees only the main checkout and the folders below it, so `build` does not work in a worktree elsewhere. After a review that sha256 is committed in `tools/touchfw/cstfw.sha256`; every other command uses only a file with that sha256 and never builds. Without a pin, `session-begin`, `flash` and `return` refuse. A `build` with another source or compiler replaces the pinned file and the tool then refuses, so do not run `build` during a session. The binary is never committed.

**Session.** The lock owner is `touch controller flash · <name>`. The name comes from `WALLVIEW_AGENT`, which every command needs except `build`, `recover`, `follow` and `state`. Other names cannot use the session, except for `recover`, which says and logs whose session it takes over. The commands do not call `tools/panel-lock.sh`; do not take the lock with it first. The hold is 4 hours, renewed by every command and during a write. Other tools can remove the hold: `wallview-boot install`, `promote` and `release`, and the agent at the end of its own updates. It comes back only during a write or with the next command, so nobody installs anything while a session is open. `panel-touchprobe.sh` accepts a session with its own `WALLVIEW_AGENT` and leaves the lock to it. Losing the Mac or the connection neither starts a write nor gives up the lock: a write that has started ends by itself, and `follow` shows it.

**A write.** The runner is detached from the connection. It sets the hold, writes the marker `/data/wallview/cstfw-failed`, for a candidate also `/data/wallview/cstfw-candidate`, pauses `wallview-agent` (SIGSTOP), unbinds the driver, checks once more that no update has started (not for `recover`), checks the sha256 of image and writer, for a candidate also the recovery files, and only then starts the writer. A live run holds a file lock on `/tmp/cstfw.alive` that the kernel frees when the runner and the writer are both gone. No second command that writes or reads the chip starts before that.

**Logs.** `/data/wallview/cstfw-writes.log` on the panel and `local/touchfw/writes.log` on the Mac are only appended to. The full log of every run is kept in `/data/wallview/cstfw-logs/` and `local/touchfw/logs/`. A log that cannot be written stops every image except the vendor image, and never a `recover`. If `/tmp` fills up during a write, the success line or the result can be lost. A good write is then reported as failed (rc 6 or 98) and the panel stays blocked: free some space, then `recover`.

#### Candidate manifest

Every image except the vendor image needs a manifest, a file with one `key=value` per line, kept under `local/`. A new image needs a new manifest and no change of the tools. Image paths are absolute or relative to the manifest. Example, not real data:

```
name=example-1
image=example-1.bin
sha256=1111111111111111111111111111111111111111111111111111111111111111
checksum=0x11111111
predecessors=0x99630e41 0x22222222
return_name=example-0
return_image=example-0.bin
return_sha256=2222222222222222222222222222222222222222222222222222222222222222
return_checksum=0x22222222
review=where the review of exactly this sha256 is
approval=where the owner approved these writes
approved_writes=1
return_review=where the review of the return image is
return_approval=where the owner approved the return image for normal use
return_approved_writes=2
```

`predecessors` are the checksums that the image may be written over. The three `return_` fields at the end are needed only when the return image is not the vendor image: after `return` it stays on the chip in normal use. `approved_writes` and `return_approved_writes` are compared with all writes of that sha256 on this panel that may have changed the chip, as a candidate or as a return image, interrupted runs included. The count comes from `/data/wallview/cstfw-writes.log`, so writes from before this tool are not in it: the approval of an image that was written before, such as S, states these earlier writes. `flash` also refuses when no write of the return image is left. The tools check that review and approval are filled in, not what they say.

#### States

| State | How it is detected | Allowed | Forbidden | Way back |
|---|---|---|---|---|
| No session | `state`: lock free, no marks | `session-begin`, `recover` | every other command | nothing to do |
| Session open, chip proven | lock is ours, no marks | everything except `release` and `touch-lost`; `return` only after a verified `recover` or when the candidate of the manifest has been written | restart of the panel, updates | `session-end` |
| Write in progress | `state` returns 5 and says "write in progress" | `follow`, `state` | everything else; cutting the power | wait; when it [hangs](#a-run-that-hangs), the command that `state` prints, then `recover` |
| Chip in use by a read | `state` returns 5 and says "chip in use" | `state` | everything else | wait; when it [hangs](#a-run-that-hangs), the command that `state` prints, then `state` |
| Failed or interrupted write | marker `cstfw-failed`, `state` returns 1; driver unbound, agent paused, lock and hold kept | `recover`, and `touch-lost` after a failed `recover` | power-off, restart, binding the driver, any other command that touches the chip | `recover` |
| Candidate on the chip | `cstfw-candidate`, `state` returns 4; driver unbound, agent paused, lock and hold kept. A later run that ends with rc 2, 3 or 5 changes none of this | `info`, `boot-check`, `boot-checksum`, `watch`, `release`, `return`, `recover`, `flash` of a next candidate, `touch-lost` after a failed `recover` | `session-end`, rehearsals | `return`; `recover` when it does not answer |
| Candidate released | as above, driver bound | the same | the same | the same |
| After a restart with a failed write or a candidate | the marks are still there, lock, hold and pause are gone, the driver is bound | `recover`, or `session-begin`, which unbinds and pauses again | use of touch after a failed write | [below](#after-a-restart-or-a-lost-connection-with-a-candidate) |
| Rehearsal | marker text starts with `REHEARSAL` | `rehearse clear`, `recover` | the rest | `rehearse clear`; after a restart `session-begin` first |
| Touch lost | marker text starts with `TOUCH LOST`; driver unbound, agent running, lock free | `recover` | binding the driver | `recover`, then the fallbacks in [way back by hand](#way-back-by-hand) |

`recover` starts from every state in which no writer runs. It needs no mark, log, manifest or earlier session, no writable `/data` and no Lima VM: without the pinned writer on the Mac it uses the files stored on the panel, also when they hold an older writer than the one pinned now. It takes over the lock of a session or of a dead run. It refuses only:

- a live run, writer or read (rc 75): `state` shows it;
- a lock of someone else (rc 75): ask its holder;
- an image or writer with another sha256;
- a panel that does not answer over ssh (rc 255): its state is unknown, try again;
- a full `/tmp`: free some space;
- a reached limit, see below.

A running slot write and a slot on trial are only warnings for `recover`. Do not restart the panel until the slot write has finished; `session-end` then leaves the hold of that write in place. A slot on trial may restart the panel by itself: run `state` afterwards and `recover` again if it did.

`session-end` ends with an error and keeps lock and hold when the driver cannot be bound. Repeat it; if that does not help, a restart with the owner's consent binds the driver. A restart may not cut the power of the touch controller: a chip that stays silent needs a power cycle, also with the owner's consent.

With a read-only `/data` and no recovery files stored on the panel, a session cannot be closed after a good `recover`: `session-end` asks for `session-begin`, and `session-begin` refuses. The chip is fine, only the lock and the hold stay. When `recover` has returned 0, restart the panel with the owner's consent and run `state`.

`return` never starts a second write. When it fails or the candidate does not answer (rc 3), it prints the `recover` command to use.

#### A run that hangs

A write hangs when its log has not grown for 5 minutes. `state` shows how long ago it last grew. The time follows from `cstfw.c`, if the I²C driver gives up on a transfer after 1 s [I]:

- Every write and read is tried 5 times, 2 ms apart: about 5 s on a bus that does not answer.
- The longest silence with such a bus is the wait for one page: 0.6 s plus 10 polls of 5 s and 0.1 s, about 52 s. The wait for the checksum takes about 50 s. The boot mode entry writes a line about every second.
- If in addition each of the 128 data words of the page needs one repeat, it is about 3 minutes.

So the age of a run says nothing: five attempts can take longer than 5 minutes. A read takes less than a minute, a `watch` as long as asked; after 5 minutes it hangs. For a command that has no read directory `/tmp/cstfw.query`, such as a hanging `session-end` or touch probe, `state` always says "has run for 0 s". Take the time from your own clock then; the printed `kill -9` command is right.

`state` prints one `kill -9` command for everything to end: the writer or the read, otherwise the runner and its children. After it, run `state` again. If it still shows a process, that process waits inside the kernel and cannot be ended. Then only a restart helps: ask the owner, restart, then `recover`.

#### After a restart or a lost connection with a candidate

After a restart, the lock, the hold, the pause of the agent and the harmless page are all gone, and the kernel has bound the driver to the candidate. Ghost touches can reach Home Assistant, and another agent can take the lock. Therefore:

1. Stay at the panel as long as a candidate is on the chip. Never leave it unattended.
2. After any restart or lost connection run `state`.
3. Run `session-begin` at once. It unbinds the driver and pauses the agent.
4. Then `return`, or `recover` when the candidate does not answer.

#### Limits

| What | Limit | After it |
|---|---|---|
| `recover` that failed after it may have written (rc 1, 4, 6 or no result) | 2 since the last verified write | independent review of the logs and the owner's decision, then `--override-limit` |
| `recover` that did not reach the boot loader (rc 5) | 3 | check reset line and bus, power-cycle with the owner's consent, then `--override-limit` for two more; after 5 review and the owner's decision |
| writes of an image other than the vendor image | `approved_writes`, or `return_approved_writes` when it is the return image | a new approval in the manifest |

After a `recover` that failed and may have written, one repeat is allowed, and only after its log has been read (`local/touchfw/logs/`, or `/data/wallview/cstfw-logs/` on the panel). A third run needs an independent review and the owner's decision.

`state` shows the counts of `recover`. A verified write sets them back to zero. With `--override-limit` every further `recover` still runs.

#### Touch lost

When recovery has finally failed, `touch-lost` gives the rest of the panel back: the driver stays unbound, the marker stays, the agent runs again, hold and lock are gone. The panel then works without touch. After a restart the kernel tries to bind the driver again. A later `recover` is still possible; after it, `session-end` closes the session. `touch-lost` needs at least one `recover` that has failed since the last verified write.

#### Why a paused agent does not restart the panel

- The hardware watchdog is fed by `wallview-guard` or the BusyBox daemon, not by the agent.
- The health supervisor restarts no services while the panel lock is held. Its only restart in that state is for Wi-Fi that has been down for 2 hours; it goes through `wallview-boot reboot`, which waits for the hold. Its own deadman watches the supervisor, not the agent, and also respects the hold. `tests/health/test-health.sh` covers a paused agent for 4 hours.
- The agent itself restarts the panel without asking for the hold (an update, a restart or a setting from Home Assistant). This is why it is paused. An order sent during the pause may run as soon as the agent runs again.
- A slot on trial and a test boot restart by themselves whatever the hold says, so `session-begin` refuses both.

The hold is not renewed between commands: in a session with more than 4 hours without a command, repeat `session-begin` in time. It renews the hold in every state except during a write, which renews it itself.

### `cstimg.py`

`cstimg.py show <image>` prints version, checksum, whether it is the vendor image, sha256 and the front-end fields `0x1668`, `0x1669`, `0x166a`, `0x166b`, `0x166c`, `0x16a0`, `0x16b8`. `cstimg.py set <in> <out> <offset>=<value>[:u16] ...` writes a new file (never the input or an existing file) with bytes of `0x1604-0x16cb` changed and the checksum recomputed; the version stays `0x03000001`. It refuses any other offset, so code patches (P, S, the ROM-read trampoline) are built by their own scripts, each of which checks the bytes it replaces.

### Way back by hand

Everything needed is on the panel after the first `session-begin`; the Mac, its tools and the Lima VM are not used. On the panel:

1. `sh /data/wallview/cstfw-recovery/cstfw-run.sh state`. If a write is in progress, wait for it with `follow` in place of `state`. When it [hangs](#a-run-that-hangs), use the `kill -9` command that `state` prints.
2. `sh /data/wallview/cstfw-recovery/cstfw-run.sh recover`, then `sh /data/wallview/cstfw-recovery/cstfw-run.sh follow` until it returns. It checks the stored files itself. If the directory is missing, use `cstfw-recovery.old` or `cstfw-recovery.new` beside it.
3. After `cstfw: done and verified`: the same script with `session-end`. If recovery has finally failed: with `touch-lost`.

If the script itself does not run, type its work in this order. The first command must print nothing, and `sha256sum` must print `OK` three times; otherwise stop.

```
pidof cstfw
wallview-boot hold 14400
kill -STOP $(pidof wallview-agent)
echo 1-005a > /sys/bus/i2c/drivers/Hynitron-TS/unbind
cd /data/wallview/cstfw-recovery && sha256sum -c SHA256SUMS
setsid ./cstfw flash image.bin --recover --erase-and-program > /tmp/recover.log 2>&1 < /dev/null &
cat /tmp/recover.log
```

Repeat the last command until the log ends. Bind the driver and resume the agent only after `cstfw: done and verified`.

Further fallbacks, in order: on the legacy layout, while `system` still holds Android, and only after `recover` failed ([recovery](recovery.md#touch-not-working)): `wallview-boot android` and a reboot, so the vendor kernel in `boot` re-flashes at probe [I, static; never tried] (needs the chip to acknowledge at `0x5a` after reset). Android then restores its stock `recovery`, and coming back to WallView needs USB Loader mode with the panel opened, which Jakub keeps as the last resort. It does not apply to a panel whose `system` no longer holds Android: the development panel since PR #18 wrote a Chromium root into `system` on 2026-11-27, and every panel after the A/B migration, where `system` holds slot B. There the vendor kernel would still re-flash, but the vendor boot does not come back by itself and whether the update finishes first is not known (see [Open decision](#open-decision-shipping-a-modified-image)) [I, never tried]. Stop if Android is absent or uncertain. The current legacy commands refuse A/B, including `wallview-boot linux` without the loader's SHA-256. See [recovery](recovery.md#safety-first).

## Flashing procedure

Flashing can leave the controller without a working application, and so the panel without touch. The way back then depends on the controller's boot loader, which is neither documented nor dumped (G-BOOT-1) and has only been shown to work from a running vendor-derived application ([Flashing an application that is not vendor code](#flashing-an-application-that-is-not-vendor-code)). Flash only with all preconditions below met, in particular a passed `boot-check` with the same `cstfw` build and a successful no-op re-flash of the vendor image on that panel, with a written way back, and with a second reader's review of any modified image or code patch. After a failed flash only `panel-cstfw.sh ... recover` with the vendor image may touch the chip ([Way back by hand](#way-back-by-hand); the further fallbacks there come only after `recover` has failed). Contributors to this repository also follow the approval rules in [CLAUDE.md](../CLAUDE.md).

Preconditions that were established once and must still hold (all met on the development panel since 2026-11-27 [C]; precondition 1 for the current `cstfw` source: see the read-only subcommands under `cstfw`):

1. `boot-check` passed on this panel with the same `cstfw` build and `info` shows the seven expected rows.
2. The vendor image exists in two places and its sha256 (`0496946b4abe9cf9ad1760011570614d2612c88614cd72fdc75b92b5ac4cbbf1`) is checked right before flashing.
3. The boot loader's checksum is available before programming (`boot-checksum` gives `0xA000 = 01` and the flash checksum).
4. Page-select encoding (`A0 14 00 <offset >> 8>`) and data registers `0xA018 + 4k` checked against the vendor disassembly by a second reader.
5. Two no-op re-flashes of the vendor image succeeded (2026-11-27), and `recover` has succeeded once live (2026-11-27, against a running application; for images that are not vendor code see "Flashing an application that is not vendor code").
6. Stable power; nothing else using the touchscreen or `/dev/i2c-1` address `0x5a`.

Per flash:

1. Build the image offline. Check it: `cstimg.py show <image>` and `cmp -l <base image> <image>` show only the intended bytes and the checksum word. For a code patch, the review sees the bytes and the disassembly of the patched region.
2. Note the chip's current checksum from `info` (not from memory).
3. Stop the kiosk browser or show a harmless page: ghost touches must not reach Home Assistant. Pausing the kiosk loop with SIGSTOP keeps the Home Assistant session; killing the browser can bring up a sign-in screen.
4. Write the [manifest](#candidate-manifest) with the review and the approval. `session-begin <vendor image>`, then `boot-check`. For an application that is not vendor code, the vendor image is the first write of the same session.
5. `flash <manifest> <current checksum> --erase-and-program`; on a lost connection `follow`. The driver stays unbound. Then at once `info`, `boot-check` and, 5 s later, `watch 0 60`: any line that starts with `F` is a report without a finger, `return` at once. `release` binds the driver, as a separate decision after `boot-checksum` and the checks of the review. The agent stays paused until the session ends, so touches may reach the browser but no restart order runs.
6. Second gate, after `release`: no interrupts without a finger for 60 s (`grep "Hynitron Touch Int" /proc/interrupts` 60 s apart; `sweep.sh` does the same after its own flash, for 60 s only with `IDLE_SECONDS=60` set; its default is 10 s; the series P and S scripts set 60 for the patched images and 10 for the others). Any report without a finger: `return` at once.
7. `return <manifest>`, or `recover` when it does not answer; then `session-end`. A candidate cannot stay on the chip after a session: an image that is to stay is the return image of the manifest. Append the writes to `local/touchfw-flash-count.txt` (time, image, checksum, rc) and record the image now on the chip.

### First flash of our own application on a panel

These eight steps prove the tool, the loader entry and the recovery on the panel before the first image of our own stays on the chip. Each step is announced in #7. After a stop, nothing of a later step runs.

Before step 1:

- the writer is built with `tools/touchfw/panel-cstfw.sh build`, reviewed, and its sha256 is committed in `tools/touchfw/cstfw.sha256`;
- the manifest is written, and its images are reviewed;
- the risk of step 2 is reviewed;
- a person is at the panel and stays there until step 8 is finished.

Type once, in the repository:

```
export WALLVIEW_AGENT="<your name>"
PANEL=root@<panel>
TOOL=tools/touchfw/panel-cstfw.sh
VENDOR=local/firmware/hynitron/cst226se-vendor-0x03000001.bin
MANIFEST=local/touchfw/<new>.manifest
```

<a id="results-of-a-write"></a>**Results of a write.** Steps 4, 5, 7 and 8 stop at every result except 0. The next command is:

| Result of `flash`, `return` or `recover` | What it means | Next command |
|---|---|---|
| 0, but a later check of the step fails | written and verified | steps 4 and 5, and step 8 after `return`: repeat the check once, then `recover`. Step 7, and step 8 before `return`: `return`, or `recover` when the candidate does not answer |
| 97 or 255 | no result yet, the write may still run | `follow`, again as long as it returns 97 or 255; then `state`, and this table with the result of `follow`. 0 there means that the step goes on. The first `runner:` line of the log names the start time in UTC and the kind (`vendor`, `candidate`, `return`, `recover`); if they are not those of this write, it is an earlier run and this write did not start: `state`, then repeat the command |
| 96 from `follow` | no run on the panel, nothing was started | `state`, then repeat the command |
| 75 | another command uses the chip, or the lock belongs to someone else; nothing was started | `state`; wait, or ask the holder of the lock |
| 2, 3 or 5 | nothing was written | `flash` in steps 5 and 7: `session-end`; `return` would be refused. `return` in step 8, the candidate is still on the chip: after 2 correct the printed reason and repeat, or `recover`; after 3 or 5 `recover`. `recover`: after 2 correct the printed reason and repeat; after 5 [Limits](#limits) |
| 1 with "nothing started" | the upload failed | `state`, then repeat the command |
| every other one (1, 4, 6, 98, 137) | the chip may be partly written | only `recover`, within the [Limits](#limits); `return` is refused |

**Step 1: state, hashes and reads. No write.**

```
$TOOL $PANEL state
shasum -a 256 $VENDOR local/touchfw/cstfw
$TOOL $PANEL session-begin $VENDOR
$TOOL $PANEL info
$TOOL $PANEL boot-check
$TOOL $PANEL boot-checksum
```

Stop if `state` shows a mark or a lock, a hash differs from its pinned value, a command returns anything but 0, `info` does not show its seven rows, `boot-check` does not say `entered (0xA003 = 0x55)`, or the checksum is not the one of the image that should be on the chip. Way back: `session-end`.

**Step 2: boot loader entry while the application sleeps. No write.**

```
$TOOL $PANEL watch 0 1 0xd105
$TOOL $PANEL boot-check
```

Stop if the first command does not print `d105 sent`, or `boot-check` does not enter the boot loader. The driver stays unbound until `rehearse clear` in step 3 or `session-end`. Way back: `boot-check` ends with a reset of the chip, then `session-end`.

If the chip stays silent (`boot-check` returns 1), nothing has been written and no mark is set. `state` returns 0 and names only `session-end`. The full order is:

1. `boot-check` once more. If it enters the boot loader: `session-end`, and stop.
2. `session-end`. It returns 1 and keeps the lock when the driver cannot be bound; go on in both cases.
3. Power cycle with the owner's consent: cut the supply of the panel. A restart is not enough, because it may not cut the power of the chip. The power cycle also clears the lock and the session.
4. `state`, `session-begin $VENDOR`, `boot-check`, `session-end`.

If `boot-check` still fails in point 4, stop there: the next move needs an independent review and the owner's decision. `recover` is a flash. It is not part of this step and not covered by its approval.

**Step 3: a fake writer that fails, dies, is killed and is cut by a restart. No write.**

```
$TOOL $PANEL rehearse fail
$TOOL $PANEL rehearse clear
$TOOL $PANEL rehearse die
$TOOL $PANEL rehearse clear
$TOOL $PANEL rehearse hang
```

`fail` ends with rc 1, `die` with rc 98. `hang` does not end: press Ctrl-C after `run ... started`. `state` then prints the `kill -9` command. Type it with the printed number:

```
$TOOL $PANEL state
ssh $PANEL kill -9 <number>
$TOOL $PANEL follow
$TOOL $PANEL rehearse clear
```

`follow` ends with rc 137. Then the restart; press Ctrl-C again after `run ... started`:

```
$TOOL $PANEL rehearse hang
$TOOL $PANEL state
ssh $PANEL 'wallview-boot reboot --force "touch flash rehearsal"'
```

This is the only exception to the rule that a panel with a mark is not restarted. It holds only while `state` shows a mark that starts with `REHEARSAL` and no candidate, since a rehearsal writes nothing and step 1 has shown a good image on the chip. `--force` is needed because of the hold of the session. When the panel is back:

```
$TOOL $PANEL state
$TOOL $PANEL session-begin $VENDOR
$TOOL $PANEL rehearse clear
$TOOL $PANEL boot-checksum
```

Stop if a run ends with another rc, `state` does not show the `REHEARSAL` mark after a run or after the restart, `rehearse clear` returns anything but 0, or the checksum has changed. Way back: `rehearse clear`, then `session-end`.

**Step 4: a real `recover` from a failure state. Write 1.** Steps 4 to 8 need the owner's approval of the four writes and of the recovery runs.

```
$TOOL $PANEL rehearse fail
$TOOL $PANEL recover $VENDOR --erase-and-program
$TOOL $PANEL boot-checksum
```

Stop if `recover` returns anything but 0, or the checksum is not `0x99630e41`. Way back: [results of a write](#results-of-a-write).

**Step 5: an ordinary write of the vendor image over itself. Write 2.**

```
$TOOL $PANEL flash $VENDOR 0x99630e41 --erase-and-program
$TOOL $PANEL boot-checksum
```

Stop as in step 4. Way back: [results of a write](#results-of-a-write). The approval covers one ordinary write of the vendor image. A second one needs a new approval: the tool logs vendor writes but does not limit them.

**Step 6: baseline with the vendor image. No write.**

```
tools/perf/panel-touchprobe.sh $PANEL 60 <name of the capture>
```

Stop if it returns anything but 0 or prints `DRIVER NOT BOUND`. Way back: `session-end`.

**Step 7: the candidate. Write 3.** Show the harmless page first.

```
$TOOL $PANEL flash $MANIFEST 0x99630e41 --erase-and-program
$TOOL $PANEL info
$TOOL $PANEL boot-check
sleep 5
$TOOL $PANEL watch 0 60
```

Nobody touches the panel during `watch`. The five seconds are for the one low pulse of the interrupt line about 0.3 s after every reset. Stop if a command returns anything but 0 or `watch` prints a line that starts with `F`. After a failed `flash`, the way back is in [results of a write](#results-of-a-write). When the candidate is on the chip, it is `return`, or `recover` when the candidate does not answer:

```
$TOOL $PANEL return $MANIFEST --erase-and-program
$TOOL $PANEL recover $VENDOR --erase-and-program
```

After a restart or a lost connection in this step: [with a candidate](#after-a-restart-or-a-lost-connection-with-a-candidate).

**Step 8: measure and return. Write 4.** `release` is a separate decision after the results of step 7.

```
$TOOL $PANEL release
ssh $PANEL 'grep "Hynitron Touch Int" /proc/interrupts; sleep 60; grep "Hynitron Touch Int" /proc/interrupts'
tools/perf/panel-touchprobe.sh $PANEL 60 <name of the capture>
$TOOL $PANEL return $MANIFEST --erase-and-program
$TOOL $PANEL boot-checksum
$TOOL $PANEL session-end
```

Stop measuring and `return` at once if the interrupt counts differ or anything is touched on the page without a finger. If `return` does not end with 0: [results of a write](#results-of-a-write), then `session-end`. After a restart or a lost connection before `return` has succeeded: [with a candidate](#after-a-restart-or-a-lost-connection-with-a-candidate).

### Flashing an application that is not vendor code

The procedure above has only been proven with vendor-derived images. Any image that is not a configuration variant or a small patch of the vendor application (a new route-A application, [touch-firmware.md](touch-firmware.md) section 14.7, or anything built from scratch) adds a risk that no run so far has tested:

- Every one of the 86 programming runs started from a running vendor-derived application (the vendor image, a configuration change of it, or P, S or the ROM-read trampoline), and `recover` has succeeded exactly once, on 2026-11-27 against the `cfg[0xb4]` = 170 image, which was running and answering I²C (`local/touchfw-flash-count.txt` line 6) [C]. Recovery from an application that does not run properly has never been shown [U]. The likely first failure of a new image is that kind of state: a reset loop through HardFault or the watchdog, a wedged I²C slave holding the bus, or wrongly configured pins.
- Recovery from such a state depends entirely on the boot loader accepting `A0 01 AA` after a reset pulse, before the application runs. The boot loader is entered before the application runs: the application has no `0xA0xx` decode [C] (touch-firmware.md section 10, "Why recovery works"). The window was measured on 2026-12-01 in the read-only probe session (G-BOOT-3, [touch-readonly-probes.md](touch-readonly-probes.md) section 12; S running) [C]:
  - after reset release the chip does not acknowledge at all until 5.6-6.1 ms;
  - `A0 01 AA` enters boot mode (`0xA003` = `55`) when sent 6.1-27.9 ms after release;
  - from 28.1 ms on, the application answers instead (`a5`);
  - the edges were reproducible within the transfer brackets (about 0.5-0.8 ms) over 29 sweep delays and 3 × 10 edge delays (35 boot entries in this step, 41 in the session);
  - `A0 01 AA` without a reset pulse gives `a5`: no entry while the application runs.

  `cstfw` sends the first `A0 01 AA` 12 ms after release and retries every 6 ms plus the bus time (`enter_boot` in `tools/touchfw/cstfw.c`). So its first try and the next one or two fall inside the window, and a reset is needed again only if all of those fail. The vendor driver's 10-20 ms and the Hynitron driver's 6-16 ms also fall inside. Since the application starts answering only when the window has closed, the window is spent in the boot code before the application runs. A broken application should therefore not be able to shorten it, as long as the reset line works [I, strong; not shown with a faulting application].
- `D1 0E` (watchdog reset from the bus) puts the chip into reset 1.3-2.5 ms after the command, and `A0 01 AA` then enters boot mode 5.8-7.0 ms after the `D1 0E`, without the reset line [C, same session]. This needs an application that still decodes `D1 0E`, so it is a second way in for a running image, not for a broken one.
- The vendor Android re-flash (the fallback in "Way back by hand") uses the same boot entry, so it is not an independent way back. Beyond it remain only SWD (pins unknown, the panel must be opened) or a replacement controller.

Preconditions for the first flash of such an image, in addition to the procedure above (the same rule as touch-firmware.md section 14.7):

1. G-BOOT-3 measured read-only on the current image S. **Done on 2026-12-01**: window 6.1-27.9 ms after reset release (above; [touch-firmware-gaps.md](touch-firmware-gaps.md), G-BOOT-3). It was measured with `cstfw boot-probe` (PR #45): no erase, no programming, risk as `boot-check`. After the window the application answers `0xA5`, as the code predicts: the address `0xA001` lies outside every register window of `i2c_slave` (`0x0d58`), so the index becomes `0xffff`, the `AA` data byte is dropped (`0x0e6c`, `0x0e70-0x0e72`), and a read returns the filler `0xA5` (`0x0d98-0x0d9e`) [C]. The Hynitron porting manual's "5-20 ms" [I] is narrower than the measured window. Repeat the measurement only if the chip, the ROM or the reset wiring changes (another unit: G-BOOT-9).
2. A start-up review of the image: before `i2c_init` (`0x8d80`) it must not touch the I²C pins `cfg[0x61]`/`cfg[0x62]` or their GPIO and pad registers (`0x40001001-0x40001005`, `0x40000028`), and its start-up before the first frame must be as short as the vendor's (touch-firmware.md section 14.3).
3. `0x1dd4-0x1dfb` (markers, identification rows, version) identical to the vendor image, byte for byte. No code reads the markers, but whether the boot loader checks any of them is unknown (G-BOOT-5) [U], and `cstfw` refuses an image whose `0xD1F4-0xD207` rows differ from the chip's [C].

Showing boot entry against an application that faults at start would need flashing one, which is the risk itself; it is not proposed. Any exception to these preconditions is Jakub's decision.

## Where the firmware is

The vendor kernel (`extract/boot.img` -> uncompressed arm64 `Image`) has `CONFIG_KALLSYMS_ALL`. With `vmlinux-to-elf`'s `kallsyms-finder Image` (base `0xffffff8008080000`) two Hynitron drivers show up, each with a static `fwbin` array: `cst2xx` (`HYN,CST226`, `0x1a`, 6168 bytes at `0xffffff800926c358`, another chip, not Cortex-M code) and `cst226se` (`HYN,CST226SE`, `0x5a`, 7680 bytes at `0xffffff800926dde0`, our chip, updated inline in `cst2xx_check_code` at `0xffffff80086b42f0`). File offset = address - `0xffffff8008080000`, so `dd if=Image bs=1 skip=$((0x11EDDE0)) count=7680`. No Hynitron firmware file was looked for in `system.img`/`vendor.img`/`oem.img`; the driver uses only the static array [C].

All images are vendor material and stay in the git-ignored `local/firmware/hynitron/`: the vendor image `cst226se-vendor-0x03000001.bin`, every try image of the history below, `snap-P.bin` (S), `snap-P-01-127.bin`, `trampoline-vendor.bin`, `try-P-01-24.bin` and `try-P-01-32.bin` (built, never flashed), `rom/rom.bin` (ROM dump, sha256 `d677c79c8aa0ce3113d5f4ff7a9e3a92afc4ff5a5f84ac9276a7e8e7488deb25`) and `cst226-addr1a-vendor.bin` (the other chip). The manifest on PR #24 (`tools/perf/captures/touchfw-sweep-2026-11-29/manifest.tsv`) lists every sweep image by fields and checksum so it can be rebuilt with `cstimg.py`.

## Public vendor sources

Web research of 2026-12-01; the research notes were not kept, so every claim below names its source. Anything taken from these sources is [I] "vendor-documented" unless the binary or a measurement confirms it. No file from them is committed: the drivers are quoted only in short, and the sample firmware image shipped with the current driver is vendor material, like our own image. If it is ever needed, it goes to the git-ignored `local/`.

| Source | Reliability | Gives |
|---|---|---|
| Hynitron `hyn_cst226se.c` (2025), [source](https://github.com/erd-yunmu/ubuntu-ebf-rk3588/blob/22.04-panfrost/kernel-6.1/drivers/input/touchscreen/hyn/hyn_chips/hyn_cst226se.c), with the sample image `cst226se_fw.h` in the same directory; the same file ships in several BSPs | vendor driver (Hynitron copyright) | boot entry, flashing, checksum, work modes, ESD check, info block, raw data |
| Hynitron porting manual "海栎创触摸芯片移植手册 v3.5" (Hynitron touch chip porting manual) (2022-07-01, Chinese, 22 pages), [PDF in the SensorLib history](https://github.com/lewisxhe/SensorLib/blob/e9de09593f2aa4af2acd6bd6dc5b46e31d7b6e4c/datasheet/%E6%B5%B7%E6%A0%8E%E5%88%9B%E8%A7%A6%E6%91%B8%E8%8A%AF%E7%89%87%E7%A7%BB%E6%A4%8D%E6%89%8B%E5%86%8C-v3.5-20220701(1).pdf) | official doc | `0xD1xx` command table, info block, boot window. An English rewrite in another project (`coyotegd/t4-s3_hal_bsp-lvgl`, `docs/cst226se.md`) is third party and partly wrong; do not use it |
| Hynitron V3.x multi-chip framework, [source](https://github.com/radxa/allwinner-bsp/tree/cubie-aiot-v1.4.6/drivers/input/ctp/hynitron) | vendor driver | the CST1xxSE/2xxSE/3xxSE flashing path, `D10E` software watchdog reset, the CST3xx boot variants |
| Rockchip `hyn_cst2xx.c` (2015), [source](https://github.com/rockchip-linux/kernel/blob/develop-6.1/drivers/input/touchscreen/hyn_cst2xx/hyn_cst2xx.c) | vendor driver | the older CST2xx/CST226SE driver: boot entry after `D1 0E` without a reset line, `A0 06 00` after entry |
| Allwinner R128 `cst226se.c`, [source](https://github.com/aloncpp/r128_sdk/blob/main/lichee/rtos/drivers/drv/input/tp/cst226se/cst226se.c) | vendor-derived driver | a standalone flash routine with timings |
| CST226SE datasheet V1.01 (8 pages): full text on Scribd behind a paywall, feature list reposted at [16rd 604040](https://bbs.16rd.com/thread-604040-1-1.html) and [16rd 654982](https://bbs.16rd.com/thread-654982-1-1.html) | official content, third-party repost | features only |
| Mainline `hynitron_cstxxx.c` | third party | written without a datasheet (its own comment); CST3xx only |

What they add to this documentation set:

- **Boot-loader programming** [I]: `cst226se_updata_fw` in `hyn_cst226se.c` sends the same sequence as `cstfw` and the vendor Android driver (touch-firmware.md section 10), except that it sends no `A0 06 00` (clear key) after entry; `cstfw`, the vendor Android driver and the older `hyn_cst2xx.c` do:
  - enter with `A0 01 AA`, check that `0xA003` reads `0x55`;
  - for each 512-byte page: `A0 14 <lo> <hi>` with address = page x 512, the data at `0xA018`, the commit `A0 04 EE`, then poll `0xA005` for `0x55` (10 x 100 ms). The data goes as one 514-byte write there; the framework's transfer-limit variant and our tools use 128 writes to `0xA018 + 4k`;
  - after the last page: `A0 01 00` and `A0 03 00`, then `0xA000` = `0x01` and the checksum at `0xA008`;
  - exit with `A0 06 EE`.

  The wait after each commit is 300 ms there, 100-600 ms across driver versions and 600 ms in the vendor Android driver. No SE-family path sends an erase command. The sequence and the timings were checked in the driver source on 2026-12-01.
- **Boot window** [I]: the porting manual gives it as "5-20 ms after reset" and also says "only a 15 ms window". It lists power-off, the reset pin and a watchdog reset as ways to reach it. `cst226se_enter_boot` holds reset low for 10 ms, then waits 6, 7, ... 16 ms (one more on each of its 11 tries) before `A0 01 AA`. The measurement of 2026-12-01 found a wider window: 6.1-27.9 ms after reset release [C] (G-BOOT-3; "Flashing an application that is not vendor code"). The Rockchip driver enters boot mode after `D1 0E` without any reset line; in this firmware `D10E` stops feeding the watchdog (touch-firmware.md section 9.1). The same session confirmed that route: the chip is in reset 1.3-2.5 ms after the `D1 0E`, and boot entry 5.8-7.0 ms after the `D1 0E` [C]. It works only while the application runs.
- **I²C commands** [I, vendor-documented]: the manual names `D1 02` System_Reset, `D1 04` Redo_Calibration, `D1 05` deep sleep, `D1 0A` raw data and `D1 0D` difference data (both read from `0x8001`), `D1 0E` software watchdog reset, `D1 19` factory mode (test data at `0x1215`). For the info block it gives `0xD1F6` = RX count and `0xD1FC` = `0xCACA << 16 | BOOT_TIMER`. touch-firmware.md section 9.1 compares each name with the code [C]. Most agree; `D104` is not implemented in this firmware (flag bit 5 has no reader), the low half of `0xD1FC` is a constant from flash here, and the vendor driver's "customer id" `0xD049` is the second frame counter (touch-firmware.md section 8.3).
- **A second public CST226SE image** [C for the bytes]: `cst226se_fw.h` holds a 7680-byte application for another product: 12 TX x 10 RX, 480 x 800, project `0x1811`, version `0x01000001`, check code `0xcaca2fee`. Checked on 2026-12-01 in a temporary directory and not kept, it has:
  - the same checksum rule (`0x55` + word sum = `0x8acafee5` = the stored word);
  - the same marker bytes at `0x1dd4-0x1de3` and the same `0xD200` row `02 03 00 00`;
  - the same initial stack pointer `0x2000036c`;
  - the I²C slave block `0x40002000` three times among its literals, like ours (literal at flash `0x1144`, used by `i2c_slave` `0x0d58`).

  Only 1857 of the 7680 bytes are equal at the same offset, so it is a different build, not a variant of ours.
- **Datasheet** [I]: no CPU, memory map, register, clock or AFE detail; nothing for G-HW-1. Features: mutual capacitance with a DSP block, built-in watchdog, I²C master and slave, up to 26 channels, typical refresh 80 Hz, 8 V TX drive (the second repost says 0.5-20 pF per node at 7 V drive).

## Experiment history, 2026-11-25 to 2026-12-01

All on the development panel ("panel 2" in the test log), driver unbound during measurements, Jakub's finger unless noted. Rates in the tables of 2026-11-29 up to series 7 are the `0xD040` frame counter ("frames/s"), which overstates what is delivered (review 2); from series P on they are delivered pressed reports per second (`touchmetrics.py`).

### Timeline

| Date (UTC) | What | Result |
|---|---|---|
| 2026-11-25 | mainline driver + patch 0002 probe | chip answers CST3xx protocol, check code `0xcaca`, version `0x03000001`, 480 x 480; not the CST3xx boot check |
| 2026-11-26 | touch with the driver; axes | multi-touch works; X and Y swapped, `touchscreen-swapped-x-y` added |
| 2026-11-27 | static analysis of the vendor kernel and image; tools written and reviewed in several rounds (PR #17) | image, checksum and update protocol reconstructed |
| 2026-11-27 (re-flashes ~14:15) | `info`, `boot-check`, `boot-checksum`, two no-op re-flashes of the vendor image | all rc 0; chip held `0x03000001` / `0x99630e41`; boot loader gives the checksum before programming |
| 2026-11-27 14:30-20:17 | first configuration tries: `cfg[0x66]` 10, `cfg[0xb4]` 170 and 420, each reverted | all slower; first live `recover` |
| 2026-11-27 | raw captures `touch-raw-2026-11-27*.txt`; frame counter `0xD040` found and added to `touchprobe` | false lift-offs characterised; idle 83 frames/s, touched 38-53 |
| 2026-11-28 | static reading of the noise logic; host I²C read test; `0xD106` test | see "2026-11-28" below |
| 2026-11-29 afternoon | blind touch-lab session on the vendor image (`wallview-touch` presets) | `rawtee` shows the controller holding positions up to 1.4 s |
| 2026-11-29 16:14-16:42 | dead band `cfg[0xae]` 64 -> 32 -> 16 -> 0 with the touch lab | 0 kept (image A) |
| 2026-11-29 17:02-19:38 | series 1-5 (`sweep.sh`), 43 writes | `cfg[0x01]` >= 48 fast but snaps; no other field helps; `cfg[0x9c]` = 1 ghosts |
| 2026-11-29 ~20:17 | configuration review (review 1) | idle rate is a 12 ms timer; second mark threshold `cfg[0xb2]` |
| 2026-11-29 20:20-21:04 | series 6 (`cfg[0xb2]`) and 7 (F against H) | F first safe speed-up; H faster still |
| 2026-11-29 21:12 / 21:48 | H, then F as default | review 2 and the host review: H has 1.5-3x the false lift-offs |
| 2026-11-29 22:04-22:29 | series P (code patch on F) | +32 % delivered; P default |
| 2026-11-29 23:18-23:40 (flashes 23:21-23:37), default 23:45 | series S (the (0,0) hook) | snaps gone on columns 0-6 at `cfg[0x01]` 127; S default |
| 2026-11-29 22:40 to 2026-11-30 00:32 | review 3, extra-pass study, review 4, host reviews 2 and 3 | extra pass locked to mains; S's dropout claim not supported |
| 2026-11-30 evening | passive stylus against finger on S (no flash) | stylus good for rest and rate, bad for dropouts |
| 2026-11-30 evening | ROM read: trampoline image, dump, back to S | ROM `0x8000-0xDFFF` dumped twice identically |
| 2026-11-30 / 12-01 | first ROM notes, then the full analysis (PR #40, six reviews) | [touch-firmware.md](touch-firmware.md) |
| 2026-12-01 11:27-11:37 | read-only probe session (PR #45 `cstfw` subcommands; no flash, no finger) | boot window 6.1-27.9 ms after reset; `D1 0E` opens it without the reset line; CPU clock about 24.2 MHz in mode 1; `D1 06` has no effect at idle; image S unchanged |

### Image catalogue

Every image that was flashed, plus the ones built for later. "+ A" means on top of the vendor image with `cfg[0xae]` = 0. Field meanings: [touch-firmware-config.md](touch-firmware-config.md).

| Name | Content | Checksum | Flashed | Verdict |
|---|---|---|---|---|
| vendor | factory image `0x03000001` | `0x99630e41` | 2026-11-27 (no-op x2, reverts) | baseline; idle 83, touched 38-53 frames/s |
| try-166a-10 | `cfg[0x66]` 20 -> 10 | `0x99590e41` | 2026-11-27 | no gain while moving |
| try-16b8-170 | `cfg[0xb4]` 339 -> 170 | `0x99630d98` | 2026-11-27 | insensitive, unusable; revert refused (rc 3), `recover` |
| try-16b8-420 | `cfg[0xb4]` 339 -> 420 | `0x99630e92` | 2026-11-27 | slower (about 38-40 INT/s) |
| try-16b2-32 / -16 | `cfg[0xae]` 64 -> 32 / 16 | `0x99430e41` / `0x99330e41` | 2026-11-29 | dead band smaller |
| A (`try-16b2-0`, `sweep-016b2-0-u16`) | `cfg[0xae]` 64 -> 0 | `0x99230e41` | 2026-11-29, baseline of series 1-6 | kept: holds gone, rest jitter about 1 x 0.5 mm |
| series 1-5 images | one field each + A (list in the series table) | see manifest | 2026-11-29 | no keeper |
| B | + A, `cfg[0x01]` 48, `cfg[0x98]` 1 | `0x99233240` | series 2-3 | about 70 frames/s moving, snaps |
| C / D | + A, `cfg[0x01]` 40 / 32, `cfg[0x98]` 1 | `0x99232a40` / `0x99232240` | series 4 | no reliable gain |
| E | + A, `cfg[0xb2]` -12 -> -24 | `0x99170e41` | series 6 | slight gain |
| F | + A, `cfg[0xb2]` -40 | `0x99070e41` | series 6-7, P | first safe speed-up; default 21:48-22:29 |
| G | + A, `cfg[0xb2]` -128 | `0x98af0e41` | series 6 | no faster than F, more jitter |
| H | F + `cfg[0x01]` 32 | `0x99072241` | series 7; default 21:12-21:48 | faster, 1.5-3x false lifts; not kept |
| P (`try-F-noneighbour`) | F + neighbour-row marking off (`0x0f70`, `0x0f8a`) | `0xa7071e41` | series P, S; default 22:29-23:45 | +32 % delivered over F |
| S (`snap-P`) | P + (0,0) hook (`0x126a`, `0x1980-0x19a3`) | `0x42098f28` | series S; **default since 23:45** | as P; snaps gone where they occur |
| S127 (`snap-P-01-127`) | S + `cfg[0x01]` 127 | `0x420a0228` | series S, once | diagnostic only |
| trampoline-vendor | vendor + ROM-read window (`0x0e6c` hook, `0x1980-0x199f`) | `0xdf5511a8` | 2026-11-30, ROM read only | read the ROM; never a default |
| try-P-01-24 / -32 | P + `cfg[0x01]` 24 / 32 | `0xa7072a41` / `0xa7073241` | never | prepared, not approved |
| proposed only: H1, P10, P1, S16-S24, D127 | see the reviews below | expected values in the reviews | never | not built or not approved |

### 2026-11-27: first configuration tries

Measured with `panel-touchprobe.sh` (INT falling-edge interval, i.e. reports, while circling), vendor and try image in separate captures:

| Image | Median INT interval while circling | Notes |
|---|---|---|
| vendor | 14.8-17.8 ms (separate captures) | |
| `cfg[0x66]` = 10 | 19.4 ms | finger still: 16.4 against 22.5 ms; position spread 1-2 px; capture short |
| `cfg[0xb4]` = 170 | 26.4 ms | no touch detected at rest, first touch 3 s late, position froze 15 s; `info` read `d204 = 01 00 00 00` although the trailer was unchanged, so the revert `flash` refused (rc 3) and `recover` wrote the vendor image |
| `cfg[0xb4]` = 420 | about 25 ms (38-40 INT/s from `/proc/interrupts`) | three captures missed the finger |

Belief then: "every change made the controller slower; `cfg[0xb4]` is a drive frequency tuned to this sensor". Later corrections: report intervals depend strongly on finger motion and the baselines were not interleaved (test-log weaknesses, 2026-11-29); `cfg[0xb4]` changes the conversion time q of every frame (review 1, 1.5). The first static draft's recommendation to halve `cfg[0xb4]` for a higher rate was wrong (see touch-firmware.md section 13). Why the 170 image read `d204 = 01 00 00 00` is G-I2C-4.

Same day, raw capture `touch-raw-2026-11-27.txt` (vendor image): every real lift is one read with point count 1 and status 0, then point count 0; while circling the finger was lost 21 times in 27 s for 60-146 ms, 16 of them as a single unpressed read; about 0.7 false lifts per second, never at rest. New coordinates mostly 15-75 ms apart.

Frame counter (`0xD040-0xD045`: `frame_counter` `0x2000000c`, incremented once per main-loop iteration at `frame_count_inc` `0x02f2`, big endian, then the 16-bit big-endian sum `0xA5 + b0 + b1 + b2 + b3`; a snapshot taken when the host writes the register address `0xD040`, so a read that starts at another address returns a stale block; no mode command needed; touch-firmware.md section 8.3):

| State | Frames/s | Reports (INT)/s |
|---|---|---|
| no touch | 83 (12 ms), steady | 0 |
| one finger resting | about 38 | about 38 |
| slow circles | 48-53 | 42-44 |

### 2026-11-28: noise logic, host I²C read, `0xD106`

- Static reading of the flash noise path (`row_spread_stat` `0x025c`, `raised_map_counter` `0x04f2`, `noise_stat_cm` `0x068a`, `proximity` `0x09fc`, the report path `publish` `0x0568` with its acknowledge wait `ack_wait` `0x064c`): no configuration byte changes it and it costs too little to explain the extra time of touched frames. Details belong to [touch-firmware-algorithms.md](touch-firmware-algorithms.md).
- No finger, `0xD000` read and acknowledged every 12 ms: 83.5 frames/s, same as the counter-only control. Conclusion then: "the host's I²C read does not slow the scan". **Corrected by review 1:** the idle rate is a 12 ms timer, so an idle test cannot see a slower scan below 12 ms. The extra-pass study later showed that a second I²C transaction during a touched frame does not change the extra-pass rate either (P and F).
- One `D1 06` (the vendor driver's probe command) with no finger: no speed-up; the idle period crept from 11.99 to 14.3 ms in 50 s; rebinding the driver (chip reset) restored it (`tools/perf/captures/touch-2026-11-28/` on PR #24) [C data]. Code reading (2026-12-01): `0xD106` only sets bit 4 of `flags` (`0x20000ab0`), which only the deep-sleep wait in `frame_wait` (`0x0470`) tests, so outside deep sleep the command has no effect in code and the creep has another, unknown cause (G-SIG-6) [C code, U cause]. Measured on 2026-12-01 (read-only session below): three 60 s idle runs after a reset, with and without `D1 06`, all flat at 12.05 ms per frame, so `D1 06` changes nothing at idle [C]. The creep of this capture had another cause, which is not known.

### 2026-11-29: movement dead band `cfg[0xae]`

Slow small drags felt imprecise in every browser and with every `wallview-touch` setting. `rawtee` showed the controller holding a position for up to 1.4 s during a slow 1 cm drag while `ABS_MT_TOUCH_MAJOR` changed, then jumping about 20 units. Belief then: the flash post-pass, flash `0x1086` (`trk_smooth_post`), restores the old X/Y when `|dx| + |dy| < cfg[0xae] >> 2` (u16 at `0x16b2`, vendor 64, a 16-unit band). Corrected by the static analysis of 2026-12-01: that flash band acts only on a track's third missed frame; the band that holds a moving finger is in the ROM track update `trk_update` (`0x98ac`): 64 units (L1) until the first move, then `cfg[0xae] >> cfg[0x91]` = 8 (touch-firmware-algorithms.md sections 12.4 and 14) [C]. Both read `cfg[0xae]`, so the measurement below stands. One image per value, touch lab round each, ratings 1-5 by Jakub:

| `cfg[0xae]` (band) | Checksum | Holds > 300 ms per 100 moves | Gap between position updates p50 / p90 | Missed scroll frames per flick | Rating |
|---|---|---|---|---|---|
| 64 (16, vendor) | `0x99630e41` | 8.8 | 50 / 260 ms | 0.77 | 3 |
| 32 (8) | `0x99430e41` | 1.6 | 33 / 125 ms | 0.50 | 4 |
| 16 (4) | `0x99330e41` | 0.6 | 28 / 86 ms | 0.84 | 3 |
| 0 (off) | `0x99230e41` | 0.5 | 22 / 65 ms | 0.14 | 4 |

The 64/32/16 rounds ran `wallview-touch` 0ce6512 without prediction; the worse scrolling at 16 most likely came from that. With the band off a resting finger moves within 6 x 3 units; no reports without a finger at any value. Kept: A.

### 2026-11-29: scan-rate study, series 1-5

`sweep.sh` built one image per setting (A plus the field), flashed it from the recorded checksum after Jakub's approval, checked 10 s without a finger (0 interrupts required), recorded 20 s of idle frame counter and a 60 s guided finger capture (`sweep.html`: 5 s nothing, 20 s resting in a ring, 20 s slow circles, 15 s nothing). Series 3 interleaved B with A because two A runs the same day differed by 10 frames/s.

| Image (A plus) | Checksum | Runs | Moving frames/s | INT period p50 | Snaps per run |
|---|---|---|---|---|---|
| nothing (A) | `0x99230e41` | 7 | 51.2, 41.3, 43.5, 43.1, 46.9, 48.8, 50.0 | 18.7-22.5 ms | 0 |
| `cfg[0x66]` 10 / 15 / 30 | `0x99190e41` / `0x991e0e41` / `0x992d0e41` | 1 each | 40.9 / 45.8 / 47.5 | 19.4-20.9 ms | 0 |
| `cfg[0x98]` 0 / 1 | `0x99230e3f` / `0x99230e40` | 1 each | 50.0 / 50.6 | 18.5 / 17.9 ms | 0 |
| `cfg[0xb4]` 320 / 360 | `0x99230e2e` / `0x99230e56` | 1 each | 10.0 / 15.0 | 104 / 62 ms | 0 |
| `cfg[0x01]` 16 / 20 / 24 / 32 | `0x99231241` / `0x99231641` / `0x99231a41` / `0x99232241` | 1 each | 41.2 / 43.8 / 47.1 / 55.0 | 22.4-17.2 ms | 0 |
| D: `cfg[0x01]` 32, `cfg[0x98]` 1 | `0x99232240` | 3 | 55.0, 41.3, 47.6 | 17.0-20.1 ms | 0 |
| C: `cfg[0x01]` 40, `cfg[0x98]` 1 | `0x99232a40` | 3 | 64.0, 46.3, 47.5 | 15.3-19.4 ms | 0 |
| `cfg[0x01]` 48 | `0x99233241` | 1 | 67.5 | 17.0 ms | 1 |
| B: `cfg[0x01]` 48, `cfg[0x98]` 1 | `0x99233240` | 4 | 66.3, 71.2, 70.1, 75.2 | 12.5-15.3 ms | 1, 6, 5, 0 |
| `cfg[0x01]` 64, `cfg[0x98]` 1 | `0x99234240` | 1 | 67.0 | 12.6 ms | 3 |
| `cfg[0x01]` 127 | `0x99238141` | 2 | 88.9, 75.7 | 9.7 / 12.4 ms | 139, 219 |

Series 5 (no finger only): `cfg[0x64]` 6 -> 3 / 12, `cfg[0x65]` 4 -> 2 / 8, `cfg[0x67]` 10 -> 5 / 15, `cfg[0x68]` 12 -> 6 / 18 left the idle counter at 82.5 frames/s with no interrupts; `cfg[0x9c]` 0 -> 1 gave 24 interrupts in 10 s without a finger, so the series stopped there and returned to A.

**Snaps.** With `cfg[0x01]` >= 48 a resting or moving finger is reported for one frame, without a lift, at about 0.59 x its X and Y, then converges back over about 100 ms (at 127 also 0.39 x). In the UI that is a phantom swipe over a third of the screen and back. None in any A run or with `cfg[0x01]` <= 40. Belief then: "a centroid over a five-row window of which only three were scanned". **Corrected (review 1, 1.4):** both axes scale by the same factor with zero intercept, independent of position: one frame in which the tracker gets a candidate at the (0,0) corner, blended by the position filter; 0.39 x is the second consecutive bad frame. Code explanation (2026-12-01) [I]: `cfg[0x01]` is also the centroid inclusion threshold (ROM `centroid` `0xa344`, compare at `0xa854`); a detected peak below it leaves the centroid sum empty, the divide returns 0, and the candidate lands at about x = 30, y = 18, which the smoothing blends at 41 % (touch-firmware-algorithms.md section 11). That explains no snaps at <= 40 (the peak always exceeds the threshold) and snaps from 48 on.

Conclusions then: `cfg[0x01]` gives no safe speed-up (speed-up and snaps start together between 40 and 48); `cfg[0x66]` has no effect; `cfg[0x98]` changes a few frames/s within the spread; any `cfg[0xb4]` change slows sharply. **Corrected (review 1, 1.1):** the idle 83 frames/s is a 12 ms timer period, so series 5 shows only that the scan stayed below 12 ms; the four front-end fields are untested for conversion time. `cfg[0x66]` has no effect because the per-row byte `cfg[0x6f + row]` overwrites it before every row conversion (touch-firmware-config.md section 2.4) [C]; why `cfg[0x9c]` = 1 gives ghost interrupts is G-AFE-7. Also corrected: `cfg[0xb4]` = 320 reset the controller with a finger (6 counter restarts in about 28 s, issue #7 review of 2026-11-29; review 3 1.3); do not step `cfg[0xb4]` by more than 1-2 counts.

### Review 1: configuration review (2026-11-29)

`docs/touch-config-review-2026-11-29.md` on PR #24 (read-only, from the disassembly and the captures). What it established and what still stands:

- Idle frames are paced by a timer (12.07 ms +- 0.05 for every image); touched frames are made of conversion quanta q = 0.771 ms. Frame model: about 7.6 ms + 2 q per row that the flash row callback `cb_row` (`0x0e94`) marked for re-scan; the callback marks a row and both neighbours when `C - sample >= 2 x cfg[0x01]` or `<= cfg[0xb2]` (s16 at `0x16b6`, vendor -12), on a single unfiltered conversion. The vendor image never shows fewer than 4 marked rows. [C for the code, I for the cost model]
- `cfg[0xb2]` = -12 had never been tried and was predicted to remove the extra row groups (proved in series 6).
- Snaps are the (0,0) candidate (above).
- `cfg[0xb4]` changes q itself (339 -> 0.771 ms, 170 -> 1.146, 360 -> 1.975, 320 -> 3.53); the issue #7 review of the same evening gives 1.144, 1.971 and 1.7585 ms for 170, 360 and 320. Settled 2026-12-01 by one refit of the 320 capture (`sweep-016b8-320-u16-finger-182754.txt.gz`, PR #24): 320 -> 3.50 ms comb period, 1.76 ms is its half-period; whether that is one 3.5 ms conversion or pairs of 1.75 ms ones is open (G-TIME-6) [C data, I pairing].
- A map of every configuration byte (now in [touch-firmware-config.md](touch-firmware-config.md)). Readings of that map that do not stand [C, from the readers in touch-firmware-config.md]: `0x16c5` (60) is the high byte of the X scale `cfg[0xc0]` = 15360, not an idle period, so the proposed 60 -> 50 test must not be run (G-DOC-7); `cfg[0x90]` and `cfg[0x91]` are two separate bytes, not a u16 900 (section 2.5 there); `0x1836` and `0x1924` are gesture tables, not detection kernels (G-CFG-2).
- Its reading of the idle period as `veneer_timer_load` `0xdfd8(60)` x 0.2 ms (the `movs r0,#60` at flash `0x0240`) is superseded: that 60 is the period until the first frame; every frame restarts the timer with `cfg[0x6a]` (12, idle) or `cfg[0x6b]` (9, touched), and INT intervals of 6.8-7.7 ms are scan lengths, not frame periods (G-TIME-1, resolved statically; touch-firmware.md section 7).

### 2026-11-29: series 6 (`cfg[0xb2]`) and series 7 (F against H)

Reviewed beforehand (Fable 5.2: GO). Series 6 order E, F, G, A, F, A, F, A:

| `cfg[0xb2]` | Image | Checksum | Runs | Moving frames/s | Resting frames/s | INT period p50 | Rest spread p50 | Snaps |
|---|---|---|---|---|---|---|---|---|
| -12 | A | `0x99230e41` | 3 | 55.0, 55.0, 53.7 | 47.6, 50.0, 48.7 | 17.9-18.5 ms | 2-4 | 0 |
| -24 | E | `0x99170e41` | 1 | 56.9 | 53.7 | 16.3 ms | 2 | 0 |
| -40 | F | `0x99070e41` | 3 | 66.6, 62.6, 61.5 | 63.1, 58.7, 55.0 | 14.8-15.6 ms | 2-3 | 0 |
| -128 | G | `0x98af0e41` | 1 | 66.4 | 56.3 | 14.8 ms | 5 | 0 |

Every F run was faster than every A run of the session (moving +16 %, resting +21 %), with no snaps and the same rest jitter: the first safe speed-up. The extra-pass study later showed what F removed: negative-threshold marks triggered by mains noise, i.e. F bought noise margin, not a different scan. `cfg[0xb2]` also feeds the negative-node count that raises the detection threshold, so F lowered that increase too (touch-firmware-algorithms.md section 6) [C].

Series 7 (90 s guide adding light drags and laps along the edges and into the corners), order F, H, F, H, F, H, F, then H as default and three more H runs:

| Image | Runs | Moving frames/s | Resting frames/s | INT period p50 | Rest spread p50 | Snaps |
|---|---|---|---|---|---|---|
| F | 4 | 66.3, 66.7, 64.0, 66.9 | 56.3, 55.0, 57.5, 62.3 | 14.7-15.5 ms | 2-4 | 0 |
| H (F + `cfg[0x01]` 32) | 6 | 75.0, 71.9, 70.7, 75.6, 76.9, 76.3 | 73.3, 71.3, 68.9, 72.5, 75.1, 71.5 | 13.1-13.4 ms | 3-6 | 0 |

Jakub: H "much better, usable now". Against the vendor image of the morning (about 44 moving, 38 resting frames/s) H was counted 65 % faster. **Corrected the same evening:**

- Delivered reports: H gains 23 % at rest but only about 10 % while circling over F (counter +15 %), because 34 % of H's bare frames produce no report (review 2, 1.2.4). Issue #7 third review: circles +4-7 %, not significant.
- False lift-offs: F 18, 2, 4, 0; H 25, 16, 18, 12, 11, 15 per 90 s run. The belief that the keep-contact patch bridged them was wrong (host review): it bridged 28 of 123; about 8.5 per run still reached the browser with H. H raises the false lift-off rate 1.5-3 x; the excess comes with frames in which no row was marked ("bare" frames, 7.6 % of H's circle frames; after a bare frame the next report is a lift 10 x more often).
- The "finger that bounced" reading of H's steps above 40 units is wrong: they are these dropouts.
- Decision: F back as the default (21:48), H not kept.

### Review 2: series 6/7 and the false lift-offs (2026-11-29)

`docs/touch-controller-review2-2026-11-29.md` on PR #24:

- Dropouts sit on the sensor grid: 72-100 % at a four-node corner (within 15 units of a column boundary and 9 of a row boundary), in A, F and H alike: signal split over four nodes falls under the release threshold. A vendor-tuning property, not caused by the series. Issue #7 third review: 131 of 133 false lifts span an electrode cell boundary, all 79 X-dominant ones within 8 units of a column boundary. Code explanation (2026-12-01, corrected after the round-4 review) [C code path, I link to the dropouts]: with `cfg[0x2d]` = 5, a single touch whose track gets no candidate goes through this sequence:
  - missed frames 1 and 2: not reported (silent frames on the bus);
  - missed frame 3: the position is extrapolated and the touch is reported pressed once more. With the vendor dead band this report stays at the old position unless the extrapolation moves it by 16 units or more; with S's `cfg[0xae]` = 0 it is always at the extrapolated position;
  - missed frame 4: the track dies and is listed once with event 0;
  - two frames later: the count-0 release follows, about 18 ms with 9 ms frames and about 46 ms with vendor frames, as measured.

  The first version of this explanation said the touch stays unreported from its first missed frame on. That was wrong: `trk_smooth_post` (flash `0x1086`) sets the stop-reporting marker (state `0x20`, `0x1114`), but in the same pass its search loop writes state 0 to every slot it passes (`0x11b2`, loop `0x1194-0x11b4`). The marker therefore never survives into the next frame. On the third missed frame the extrapolation branch (`0x10c2-0x110c`) skips the marker store, so the slot is listed as pressed. The round-4 review confirmed this sequence by emulating `tracker` `0x12e0` on the vendor image (touch-firmware-algorithms.md sections 12.5 and 16). Why the candidate is missing at a corner is G-TRK-2.
- The baseline moved during the day: the same image A lost 2 of 113 corner visits before about 20:20 local and 20 of 41 after 21:20 local; cause unknown (supply, grounding, cable, pressure, temperature). Hence every comparison must be interleaved.
- The unexplained 450-1325 ms gap at the rest-to-circles change of every guided capture. Review 3 (point 5) answered it with data: the frame loop keeps running during the gap, at 110 frames/s (22 counts per 200 ms), so it is not a stall. That rate is the no-touch period after a lift (`cfg[0x6b]` held for `cfg[0x8c]` frames, see review 3 below), so the controller detected no touch, and the point comes back 35-40 units further along the circle [C data]. That the finger really left the glass, rather than staying undetected, is [I]: the gap comes exactly at the phase change in every capture, and it was longer with P than with F (751-1066 against 418-659 ms, interleaved, 3 against 4 runs), which an operator effect alone does not explain (G-TIME-7, open).
- `sweep-summary.py` undercounts dropouts (it saw only the pressed / one unpressed / pressed pattern, 60-70 % are two reads) and censors rest spread at 6; replaced by `touchmetrics.py`.
- Ranked next steps; recommended F.
- Correction (2026-12-01): reviews 2 and 3 read the `cfg[0x98]` filter as trailing the input by two to three frames and built their corner-dropout explanation on it; the filter works within one frame over the conversions of a marked row, an unmarked row is a single unfiltered conversion (touch-firmware-algorithms.md section 4) [C].
- Issue #7 third review (same evening) proposed a bridging rule for the host or kernel: release at once when the count-0 report follows the unpressed read within 21 ms (a real lift), otherwise hold up to 400 ms; on the captures it bridged 46 of 50 F lifts with no tap delay but failed on H. Not implemented; the threshold has to be re-measured with the real driver timing.

### 2026-11-29: series P (neighbour-row patch on F)

Two branches in the row-mark callback made unconditional so that only the touched row is marked for re-scan (`0x0f70` `beq` -> `b`, `0x0f8a` `bcs` -> `b`; built by `series/mkpatch.py`), reviewed beforehand (Fable 5.2: GO; `boot-check` before the first flash; 60 s no-finger check after each P flash). Order F, P, F, P, F, P, F, 105 s guide with slow horizontal drags (across the 13 rows). `touchmetrics.py`, delivered pressed reports per second:

| | F (4 runs) | P (3 runs) | P - F |
|---|---|---|---|
| delivered, all | 56.7 | 74.6 | +32 % |
| moving | 58.3 | 77.0 | +32 % |
| rest | 51.8 | 67.1 | +30 % |
| dropouts per corner crossing | 0.091 | 0.100 | n.s. |
| rest jitter RMS (units) | 0.83 | 1.02 | +0.19 |
| snaps | 0 | 0 | - |

No row-pitch ripple in Y (0.3-0.7 units peak to peak against 0.5-0.9 for F). P became the default at 22:29.

### Review 3: series P (2026-11-29)

`docs/touch-controller-review3-2026-11-29.md` on PR #24:

- Confirms +29-33 % in every phase; the gain is delivered (unlike H); every P run beats every F run (permutation p = 1/35, issue #7 P review).
- Rest jitter increase is in Y only; rest was measured only at a row centre.
- "P does not raise false lift-offs" holds for the total only: slow circles P 9 in 55 corner visits against F 3 in 57; row 12 seven against two; fast strokes fewer. With 3 against 4 runs nothing is established or excluded.
- After every lift the counter runs at 110 frames/s (9.09 ms) for about 1.8 s, ratio to the idle period 0.7556 +- 0.0007, in every image with `cfg[0xb4]` = 339. Review 3 read it as the bare scan; corrected (2026-12-01): it is the touched period `cfg[0x6b]` = 9 held for `cfg[0x8c]` = 200 frames after the last touch (200 x 9.09 ms = 1.82 s), and the touched report rate is capped near 110/s by that period (G-TIME-1, touch-firmware.md section 7, touch-firmware-algorithms.md section 17) [I, strong]. The bare scan length stays unmeasured.
- P's alternation of 16 q and 18 q frames at rest and its Y-only jitter increase: without neighbour marking, a row next to the finger whose difference stays below 37 is converted only in frames of its parity and is zero in the difference image in between (touch-firmware-algorithms.md sections 4 and 6) [I].
- Budget: touched frame = 10 q + 2 q per marked row + an extra pass in 13-20 % of frames; 120 Hz (8.3 ms) is below the bare frame; a clean configuration ends at about 85-92 reports/s.
- Test list before P (or a successor) is trusted: soak, two fingers, slow corner and edge crossings, slow drags across rows, rest at a boundary and a corner, taps, wet finger, reset with a finger down, a day of real use.

### Extra-pass study (2026-11-29)

`docs/touch-extra-pass-2026-11-29.md` on PR #24: in 13-20 % of touched frames the ROM repeats a conversion (first repeat +3 q per finger row, each further repeat +5 q, roughly geometric). Its probability swings between 0.02-0.08 and 0.24-0.34 over the 10 ms half-period of the 50 Hz mains in every F, H and P capture; the fitted frequency follows mains (99.94-100.04 Hz) and its phase drifts, so it is not a panel clock. Host read timing, a second I²C transaction, position, time since touch-down and the image make no difference. Reading [I]: mains-synchronous noise coupled through the touching body makes the ROM re-convert. Code explanation (2026-12-01) [I, strong]: before every scan the ROM listens with the drive off (8 short conversions, `noise_listen` `0xcb88`); when a column's smoothed noise reaches 8 counts (`noise_classify` `0xb9d0`), the next frame converts each marked row 6 instead of 3 times, which gives the +3 q per marked row and +5 q per further marked row (touch-firmware-algorithms.md sections 2.5, 3 and 5). What decides it on the panel stays G-SIG-3. Proposed and not run: grounding and battery A/B (`mainslock.py`). The issue #7 review of the same evening also found frame length depends on the finger's X modulo 60 (column pitch) [C data].

### Series S: the (0,0) hook (2026-11-29 23:18-23:40 UTC)

Prepared as two fixes (`docs/touch-snap-fix-2026-11-29.md` on PR #24): firmware option A, a 36-byte hook at `0x1980` called from `0x126a` in the tracker continuation rule `trk_rule` (`0x1222`) that replaces a candidate inside the first 32 units of both axes with the slot's own position when the slot's x + y is at least `cfg[0x1c]` (150); host option B, a snap filter in `wallview-touch` (`SNAP_PX`, off by default). Option A verified offline (clang for thumbv6m, a Thumb-1 interpreter on 40 000 random states), reviewed (Fable 5.2: GO), `boot-check` passed, approved. Order P, S, P, S, S127, P, 120 s guide with a top-left corner phase; 60 s no-finger check after each patched flash: 0 interrupts.

| | P (3 runs) | S (2 runs) |
|---|---|---|
| delivered reports/s | 75.4 | 78.7 |
| dropouts per run | 16, 14, 11 | 7, 3 |
| snaps | 0 | 0 |

S127 against the two unpatched `cfg[0x01]` = 127 runs: 27 snap steps in 120 s against 100 and 157 in 60 s; 98.7 reports/s (106 at rest); 37 dropouts, so 127 stays unusable.

Belief then: "the hook cuts false lift-offs by two thirds at normal `cfg[0x01]`". **Corrected by review 4:** not established. The exact permutation p for 2 against 3 runs is about 0.10 and the bootstrap interval was invalid; the same P image an hour earlier gave 13, 3 and 8; the difference sits in the light-drag phase and follows a per-run share of short frames better than the image; the same table shows S 4 % faster, which a tracker hook cannot cause (built-in negative control). No mechanism links the hook to dropouts at `cfg[0x01]` = 12. What holds: S is not worse than P; at 127 the hook removes the snaps on RX columns 0-6 completely (0 in 75 s) and has no effect on column 7 (x >= 420, 2.1 per second). The corner test never reached the hook's condition (largest step 36 units, the hook needs 88), so its one functional risk is untested: a slot alive far from the corner while a real touch is in the 5 mm corner box is held at the old place until it lifts. Code explanation (2026-12-01) [I, strong]: the hook only acts on the zero-sum candidates of the centroid, which do not occur at `cfg[0x01]` = 12; on the last column the edge correction puts them at x of about 23-53, mostly outside the hook's 32-unit box, so column 7 keeps its snaps (review 4's hypothesis H1; touch-firmware-algorithms.md section 11, touch-firmware-config.md section 5.2). G-TRK-1 is resolved statically; a fix for column 7 needs code that separates the centroid threshold from `cfg[0x01]` (G-TRK-6).

S was flashed as the default at 23:45 (00:45 local) after the series. `touch-snap-fix-2026-11-29.md` still says "Panel left on P": that was the state between the series and the default flash.

### Review 4 (2026-11-30) and the parallel reviews in issue #7

`docs/touch-controller-review4-2026-11-30.md` on PR #24, plus data-only reviews posted in issue #7 on 2026-11-29/30 (second, third, series P and series S reviews). Conclusions that still stand:

- Comparisons need at least six interleaved runs per arm with the operator blind to the image, exact permutation tests over runs, never a bootstrap over fewer than five, and a control metric the change cannot move.
- A diagnostic image D127 (a wider hook condition, bytes in review 4 section 2.3) was proposed to separate H1 from H2 for column 7; the code explanation above favours H1 without it (touch-firmware-config.md section 5.3). Not built, not reviewed.
- Next steps without a flash, ranked: sticky-hold and two-finger tests on S, soak, grounding/battery A/B for the extra pass; then S + `cfg[0x01]` 16/20/24 (expected +2-8 %, checksum `0x42098f28 + ((N - 12) << 8)`).
- Honest ceiling: about 85-88 reports/s clean with the extra pass removed and `cfg[0x01]` about 24; 90-100 needs `cfg[0x01]` >= 48 with a working hook on every column and host bridging.
- A release-threshold series ("series T"; review 2 proposed `cfg[0x2f]` 30 -> 22, then `cfg[0x2e]` 40 -> 32) was deferred by Jakub on 2026-11-30. Corrected (2026-12-01): neither byte is a release threshold. `cfg[0x2f]` only builds a column mask whose sole reader is never called, `cfg[0x2e]` is read only by the disabled secondary scan; the firmware has one adaptive detection threshold and ends a touch through the track hold `cfg[0x2d]` (touch-firmware-config.md section 2.1, touch-firmware-algorithms.md section 12.5) [C]. Series T would change nothing; `cfg[0x2d]` is the lever (G-SIG-2, G-TRK-2).

### 2026-11-30: passive stylus against finger (S, no flash)

Six guided captures of 72 s (`sweep.html` mode `stylus`: 30 s at rest in the centre ring, 20 s of slow horizontal strokes along a ruler). Stylus at rest: 86.0-90.2 delivered reports/s in four runs (finger 64.3-65.9), jitter alike (about 1 unit RMS): the thin tip marks fewer rows and repeats well. Moving: the stylus drops out 4, 0, 22, 37 times per run (finger 0 and 0): its signal sits near the threshold. Use a stylus for rest and rate comparisons, a finger for dropouts. Data: `tools/perf/captures/touchfw-sweep-2026-11-29/stylus-2026-11-30/` on PR #24.

### ROM read (2026-11-30)

Goal: the meaning of the configuration bytes consumed by the ROM. The plan (reviewed, then executed with changes) was a read-only window added to the application through its I²C handler's unused else branch at `0x0e6c`. Other ways considered: existing register windows (none reaches `0x8000`), undocumented `0xD1xx` commands (unknown side effects), a scan of `0xA0xx` boot-mode registers (no memory window expected), a standalone dumper replacing the application (fallback, not needed), SWD (pins unknown, needs opening the panel; only if the ROM had been read-protected).

Executed: `cst-read-trampoline.py` builds the vendor image with `bl 0x1980` at `0x0e6c` and a 32-byte stub at `0x1980-0x199f` (its last two bytes equal the zero padding, so a byte diff shows the span `0x1980-0x199d`, in which 28 bytes differ: `0x198e` and `0x1998` are zero in the stub too; `cmp -l` of `trampoline-vendor.bin` against the vendor image, 2026-12-01; checksum `0xdf5511a8`); reading register `0xC000 + page` (page 0-0x3FF) sets the handler's base to `page << 6` and its index to 0, so one read returns 64 bytes from that address. Reviewed three times (SAFE-TO-FLASH) plus a reader re-check. On the panel: flash, `cstrom selftest` (reads the flash through the window and compares with the image: PASS), `cstrom dump 0x8000 0xe000` twice, byte-identical, with the `0xD040` counter advancing (no reset), then S flashed back and verified (`0x42098f28`). Dump: `local/firmware/hynitron/rom/rom.bin`.

Deviations from the earlier design (the plan in the former `touch-rom-read.md`, design-reviewed on 2026-11-30), to know before repeating it: the plan put the window at `0x8000 + reg` and required a second hook on the write path so the window could not be written through; the executed stub has no write-path hook, so data bytes sent to the `0xC000` band would be stored at `page x 64`. Safety rested on `cstrom` sending only the 2-byte register address and on the 64-aligned, below-`0x10000` address check (a wrong computation can leave the band and hit `0xD10E` watchdog reset or `0xD105` sleep). The window base can be reset by the main loop when it publishes a report the unbound host never acknowledges, which is why every window is read twice and the panel must not be touched during a dump.

Results: the 2026-11-30 notes (`docs/touch-rom-notes-2026-11-30.md` on PR #24, stopped partway) and the full analysis with six reviews (PR #40, [touch-firmware.md](touch-firmware.md)). The boot loader is not in the dump.

### 2026-12-01: read-only probe session (no flash, no finger)

Goal: the open questions that need the panel but neither a flash nor a finger.
- **Plan and tool:** `docs/touch-readonly-probes.md` and the new `cstfw` subcommands of PR #45 (commit `3db5a91`, merged to main on 2026-12-01; the source and binary sha256 are in the Start comment). Reviewed on Fable 5.2 (GO with changes, then a delta review). Jakub approved the session, and nobody touched the panel: a tracked touch would open the report-to-flash path of G-I2C-6.
- **Run:** issue #7 Start at 11:27 UTC, Done at 11:37 UTC, under the panel lock, with the touch driver unbound. The chip was reset many times and briefly put into mode 1, through `D1 0E` and into deep sleep.
- **Safety:** no flash command was sent. `boot-checksum` read `0x42098f28` before, at the checkpoint and at the end, and every `info` block showed the S rows. At the end the driver was rebound, `wallview-touch` was running, and `dmesg` showed no touch errors. One pause criterion fired, on a post-reset INT pulse, and cleared with a clean `watch 20 10`.
- **Raw files:** on the Mac under `local/`, not committed.

Results ([touch-readonly-probes.md](touch-readonly-probes.md) section 12, recomputed from the raw files; issue #7 Done comment) [C measurement unless marked]:

| Gap | Result |
|---|---|
| G-BOOT-3 | after reset release no acknowledge until 5.6-6.1 ms; `A0 01 AA` enters boot mode from 6.1 to 27.9 ms; from 28.1 ms the application answers `a5`; edges reproducible within the 0.5-0.8 ms transfer brackets (35 boot entries). `A0 01 AA` without a reset: `a5`, no entry while the application runs |
| G-TIME-4, G-BOOT-3 | `D1 0E`: the chip is in reset 1.3-2.5 ms after the command; boot entry without the reset line 5.8-7.0 ms after the `D1 0E` |
| G-TIME-3 | in mode 1 (`D1 0A`) the dump offer keeps INT high for 33.07 ms (median of 130 offers) when the host does not ask for the dump. With the ROM wait loop at 8 cycles per pass and 100000 passes, that is a CPU clock of 24.19 MHz in mode 1 [I for the cycle count and for mode 0]; the plan's 16 MHz prediction (50 ms) was wrong. The mode-0 idle period was unchanged after mode 1 (12.044 ms) |
| G-SIG-6, G-TIME-7 (idle part) | three 60 s idle runs with and without `D1 06`: a flat 12.05 ms per frame after the first ~5 s, no stall of 400 ms or more. `D1 06` changes nothing; the idle-period creep of 2026-11-28 had another cause |
| G-PWR-1 | `D1 05` freezes the frame counter; it stays frozen through 3 s and 30 s of sleep plus 5 s of reads (no watchdog reset in deep sleep or while waiting for `D1 06`); `D1 06` resumes counting from the frozen value, whether sent late or promptly |
| G-MEM-3 | flash `0x1E00-0x1E30` reads through the trailer window without a fault and is not part of the application: a word `0x200009fc`, `0x55`, then Thumb code (`push {r4, lr}` ...). Not read further |
| (new) | every reset is followed by one INT low pulse of 10.2-11.4 ms, about 0.3 s after reset release (302.6 ms after `D1 0E`; 0.21 s after the start of a `watch` that follows `cstfw reset`), and the same after a wake by `D1 06` |

Dropped from the plan: G-SIG-7 and the G-I2C-4 reproduction (both need a touch), and current draw in sleep (needs an instrument).

### Corrections at a glance

| Believed | Replaced by | Source |
|---|---|---|
| nothing was written to the controller, flashing parked (old version of this file) | 86 writes since 2026-11-27; the development panel runs S | flash log |
| halving `cfg[0xb4]` raises the report rate (first ROM draft) | any `cfg[0xb4]` change slows the conversion; 170 insensitive, 320 resets | 2026-11-27, series 1, touch-firmware.md section 13 |
| idle 83 frames/s is the scan length | 12 ms timer period; no-finger tests blind below 12 ms | review 1 |
| front-end fields `cfg[0x64/65/67/68]` have no effect | untested for conversion time | review 1 |
| host I²C read does not slow the scan | not shown by an idle test; a second transaction does not change the extra pass | review 1, extra-pass study |
| snaps are a 3-of-5-row centroid | a (0,0) candidate blended by the filter | review 1, issue #7 |
| the flash noise logic causes the long touched frames | ROM re-scans: marked rows and the mains-locked extra pass | static reading 2026-11-28, review 1, extra-pass study |
| H is 65 % faster and its lifts are bridged by the keep-contact patch | +10 % delivered while moving, 1.5-3x false lifts, patch bridges a quarter | review 2, host review |
| P does not raise false lifts | holds for the total only; slow corner and row-12 crossings unresolved | review 3 |
| S removes two thirds of the false lifts | not established; hook effective only for snaps, columns 0-6 | review 4 |
| the 110 frames/s after a lift is the bare scan | the touched period `cfg[0x6b]` held for `cfg[0x8c]` frames; reports are capped near 110/s | G-TIME-1, touch-firmware.md section 7 |
| the `cfg[0x98]` filter trails the input by two to three frames | in-frame filter over the conversions of a marked row | touch-firmware-algorithms.md section 4 |
| `cfg[0x2f]` / `cfg[0x2e]` are release thresholds (series T) | no effect on detection or release; the track hold `cfg[0x2d]` ends a touch | touch-firmware-config.md section 2.1 |
| flash `0x1086` (post-pass) is the dead band of a moving finger | ROM band in `0x98ac`; the flash band acts only on a missed frame | touch-firmware-algorithms.md sections 12.4, 14 |
| `cfg[0x66]` is a front-end timing lever (pulse count or integration) | overwritten by `cfg[0x6f + row]` before every row conversion | touch-firmware-config.md section 2.4 |
| "customer id" at `0xD049` (vendor driver log) | bits 16-31 of a second frame counter | touch-firmware.md section 8.3 |
| the ROM can only be read through SWD or not at all | read over I²C with a temporary application window | ROM read |
| `D1 06` makes the idle period creep (2026-11-28) | no effect at idle in three 60 s runs; the creep had another cause | read-only session 2026-12-01 |
| boot window unknown; "5-20 ms after reset" (porting manual) | 6.1-27.9 ms after reset release, measured | read-only session 2026-12-01 |

## Measurement method

### Capture tools and formats

`tools/perf/panel-touchprobe.sh root@PANEL <seconds 1-120> <name> [counter<ms> [level|poll<ms> [mode06|mode09]]]` (the optional arguments on PR #24) builds `touchprobe` in the VM, takes the panel lock (or uses the open flash session of the same `WALLVIEW_AGENT`), refuses while a flash command runs, a failed-flash marker or a flash run exists, unbinds the driver, runs, and rebinds through a trap; output in `local/touchprobe/<name>.txt`. The PR #24 wrapper always passes `ack` and accepts `level`/`poll<ms>` only after `counter<ms>`, so a capture without acknowledge (`noack`, needed to time the 37500-pass acknowledge wait in mode 0 and so cross-check the mode-1 CPU clock of 2026-12-01, G-TIME-3) has to run `touchprobe` directly on the panel with the same lock, unbind and rebind steps by hand, or needs a new wrapper option. Do not request a GPIO line event on line 13 (it leaves the interrupt mapped as both-edge and the driver then fails to bind with `irq: type mismatch`; a falling-edge-only line event requested once repairs it); `touchprobe` polls the line through a line handle about 5000 times a second.

Line format of a capture:

- `F <ns>` INT falling edge, `R <ns>` rising edge (CLOCK_MONOTONIC).
- `D <read start ns> <read end ns> <points> <status> <x> <y> <check>`: one read of `0xD000` (28 bytes read, only the first point and no pressure byte logged, so two-finger tests need `rawtee` or an extended `touchprobe`); `points` = byte 5 & 0x7f, `status` = (byte 0 & 0x0f) >> 1 (3 = pressed), `check` = byte 6 (171 = `0xAB`). Pressed read = points > 0 and status 3.
- `C <ns> <count> <ok>` frame counter (`ok` 1 when the check matches; 0 = torn read, discard), `CE <ns>` failed counter read, `M <ns> <cmd> <ok>` mode command sent, `E <ns>` read error.

In level mode a read starts within 0.2 ms of INT low and read plus acknowledge take 3.6 ms; the acknowledge (`0xD000 = 0xAB`) must follow every read or the firmware's report path waits for it (up to 37500 passes at `0x064c`).

For driver-bound tests `rawtee` (PR #24) records evdev events through a uinput clone; the touch lab (`tools/perf/touch-lab/`) serves guided and blind pages to the panel's browser, switches `wallview-touch` presets per round in a hidden random order and logs markers on the panel clock.

### Guided capture

A person at the panel follows a page, never chat prompts (they arrive late and mix up captures). `sweep.html` modes, phases in seconds:

| Mode | Phases |
|---|---|
| default (60 s) | 5 nothing, 20 resting in a ring, 20 slow circles, 15 nothing |
| `extended` (90 s) | + 15 light drags, 15 light laps along the edges and into the corners |
| `extended-y` (105-120 s) | + 15 slow horizontal drags (across the rows), + 15 top-left corner phase (tap, hold, flick, one finger in the corner and one in the middle) |
| `stylus` (72 s) | 30 rest, 20 horizontal strokes along a ruler |
| `rest` (40 s) | 5 nothing, 30 resting in the centre ring (a finger, or a coin held down with one finger), 5 nothing |

Known artefacts: the rest-to-circles change produces a gap of 0.4-1.3 s with no touch detected in every capture, most likely a real lift (review 3; G-TIME-7); the circle path crosses the same four-node corners every lap, so dropouts cluster there.

### Metrics (`tools/perf/touchmetrics.py`, PR #24)

One definition per metric for every capture:

- Contact: consecutive pressed reads; one or more unpressed reads between two pressed reads less than 400 ms apart are a **dropout** (false lift-off); a silent gap under 1.5 s stays in the contact; anything else is a lift. Reproduces the review counts (F 18, 2, 4, 0; H 25, 16, 18, 12, 11, 15).
- Phase per read: rest when the speed between the medians of the 250 ms before and after is below 10 units/s, else moving; rest runs under 500 ms count as moving.
- Delivered rate: pressed-to-pressed intervals inside contacts / their summed duration, per phase. The frame counter is reported next to it as a diagnostic; their ratio is the delivery ratio.
- Rest jitter: radius to the mean of each 1 s window of rest, pooled RMS and p95, nothing censored.
- Grid: four-node corner = within 15 units of a column boundary and 9 units of a row boundary; corner crossings counted along the interpolated path; dropouts per corner crossing and per 100 mm of movement.
- Snap: a step without an unpressed read where both coordinates scale by 0.59 +- 0.03 or 0.39 +- 0.03, or a jump above 150 units.
- Frame-time histogram in units of q (INT rising to rising): minimum, share of bare frames (<= 12.5 q for vendor-like marking, <= 10 q for P and S), cluster positions, extra-pass share. Report it next to every rate: frames/s alone hides which term moved. Method, not yet in `touchmetrics.py`: only the extra-pass share is computed, by `mainslock.py` (defaults q = 0.7793 ms, threshold 23 q, the value for P).

### Design and statistics

- Interleave the arms in one session (ABBA, ABBAABBA for small effects, never AABB) and end on the reference; the session baseline drifts (20-fold change in corner dropouts between afternoon and evening of 2026-11-29).
- Six runs per arm at least, operator not told which image runs; exact permutation tests over runs; no bootstrap over fewer than five runs (method from review 4, not yet in the tool: `touchmetrics.py --a ... --b ...` only bootstraps over runs and does not refuse small arms; review 4's `touchmetrics.py compare` is that option, there is no `compare` subcommand); count events per exposure (corner crossings, mm of path), never per run alone; finger counts are over-dispersed (F: 0-11 per circle phase).
- Include a control metric the change cannot move (frame-time histogram for a tracker patch). If it "changes", the series is confounded.
- Record per run: image checksum before and after, power and cables (Mac cable, charger), mounting, time, backlight, the 100 Hz extra-pass statistic and the short-frame share. Mains coupling adds about 10 % to rate comparisons.
- Frame-counter reads during touched frames have side effects on timing: in 2.7 % of frames a `counter200` read coincided with a 23-24 ms INT-high (issue #7 review of 2026-11-29), and frames that contain a counter read look 1-2.6 q longer mostly by length-biased sampling (review 3, 1.2.7). Read the counter in idle gaps when timing matters.
- Gates for every new image: 0 interrupts in 60 s without a finger after the flash (start counting after the driver has bound: every reset is followed by one INT pulse of about 11 ms about 0.3 s later, measured 2026-12-01); no snap; no dropout at rest; frame counter monotonic (a step back or a 1 s standstill is a reset).
- Stimulus: a finger for dropouts; a passive stylus or a grounded metal slug for rest and rate comparisons. The fuller protocol draft (artificial fingers, jigs, latency to photon, power estimates, acceptance limits) is `docs/touch-measurement-protocol.md` on PR #24; nothing of its fixtures has been built.

## Open questions

The register with experiments is [touch-firmware-gaps.md](touch-firmware-gaps.md). Open from the on-panel work, with their IDs:

| Question | Gap |
|---|---|
| why a touch loses its candidate at a node corner (false lift-offs); lift debounce `cfg[0x2d]` never varied (thresholds themselves settled statically, G-SIG-2) | G-TRK-2 |
| a column-7 snap fix: separate the centroid threshold from `cfg[0x01]` in code (origin of the (0,0) candidates settled statically, G-TRK-1, touch-firmware-algorithms.md section 11) | G-TRK-6 |
| panel confirmation of the mains-locked extra pass (mechanism read from the code); grounding and battery A/B; `cfg[0x99]` (passes) never varied | G-SIG-3 |
| what sets the conversion time q (q at `cfg[0xb4]` = 320 is settled: 3.50 ms, 1.76 ms is the half-period, G-TIME-6) | G-TIME-5 |
| frame pacing and the 110 frames/s after a lift (resolved statically; optional panel confirmation) | G-TIME-1 |
| P and S at slow corner and edge-row crossings, two fingers, palm, water, soak, sticky hold of the S hook | G-TRK-5 |
| run-to-run short-frame class and the evening dropout shift | G-SIG-7 |
| the 0.4-1.3 s no-touch gap at the rest-to-circles change: real lift or a finger that is not detected | G-TIME-7 |
| whether other chips carry the same ROM (only one chip read, no second working unit) | G-BOOT-9 |
| boot loader location; whether it refuses an application with a bad checksum | G-BOOT-1, G-BOOT-2 |
| recovery from an application that does not run has never been shown (the boot window itself was measured on 2026-12-01: 6.1-27.9 ms after reset release) | G-BOOT-3 |
| flash endurance | G-BOOT-7 |
| the two writes missing from `local/touchfw-flash-count.txt` | G-OPS-1 |
| why `info` read `d204 = 01 00 00 00` on the `cfg[0xb4]` = 170 image | G-I2C-4 |
| how a modified image is shipped and checked on every panel (Jakub) | G-OPS-2 |

Levers the code shows and no experiment has tried (touch-firmware-algorithms.md section 20): `cfg[0x2d]` (track hold, lift debounce), `cfg[0x99]` (passes per frame), and logging the detection threshold from the last four bytes of every report.

## References

- Vendor kernel functions (addresses in the vendor `Image`): `cst2xx_check_code` `0xffffff80086b42f0`, `hard_reset_chip` `0xffffff80086b39fc`, `cst3xx_esd_check_func` `0xffffff80086b3f34`, `hyn_ts_probe` `0xffffff80086b4a10`.
- Sister-chip documents read 2026-11-27 (kept on the Mac in `local/`, not committed): CST3240 Application Manual (same `0xD000`/`0xD1xx`/info-row protocol and boot loader sequence; "noise listening" and "frequency hopping"; nothing on report rate or front-end parameters), CST340 DataSheet V2.3 (typical refresh 100 Hz, dynamic and monitor modes, TX drive up to 350 kHz; different register protocol), CST328 datasheet. The CST226SE datasheet V1.01 (Chinese, 8 pages, on Scribd behind a paywall) has only a feature list, which is reposted publicly; the vendor drivers and the porting manual found on 2026-12-01 are under "Public vendor sources".
- Captures on PR #24: `tools/perf/captures/` (`touch-raw-2026-11-27*.txt`, `touch-counter-*.txt`, `touchfw-2026-11-27/`, `touch-2026-11-28/`, `touch-lab-2026-11-29/`, `touchfw-sweep-2026-11-29/` with `manifest.tsv`, `results.txt`, `flash/flashes.txt`, `series/`, `metrics/`, `stylus-2026-11-30/`) and their `README.md`.
- Branch documents on PR #24 consolidated here: `touch-config-review-2026-11-29.md`, `touch-controller-review2-2026-11-29.md`, `touch-controller-review3-2026-11-29.md`, `touch-controller-review4-2026-11-30.md`, `touch-extra-pass-2026-11-29.md`, `touch-snap-fix-2026-11-29.md`, `touch-host-review-2026-11-29.md`, `touch-measurement-protocol.md`, `touch-review-loop.md`, `touch-rom-notes-2026-11-30.md`, `touch-audit-mac-2026-11-28.md`, `android-reference.md`.
- Local, git-ignored: `local/touchfw-flash-count.txt` (every write), `local/touchfw-second-reader.md` (independent reading of the vendor update routine), `local/touchprobe/` (captures of 2026-11-27).

# DRAM at 666 MHz on every start

Phase 2 of [DRAM at 666 MHz with an open boot chain](dram-666-open.md) (#292). Status 2026-12-10: built and host-tested, nothing of it has run on the panel. It may be written only after the trial of #293 (E0-E4) has passed. This PR merges after that trial too, because it replaces the trial's scripts and changes `obc-stage.sh`.

**Not ready: the Opus review of 0a5be736 is a NO-GO.** Until these are fixed, do not run this plan or write this image:
- A panic, `sysrq-b`, `reboot -f` or thermal emergency reboot in Linux goes through the RK809 ([logging](logging.md)), so the next start looks like a power-on and trains at 666 MHz again, without limit. The claims in "The fallback" and in section 5 that a panic comes back at 333 MHz are wrong.
- The TPL's RK809 read sets the read bit together with a register address, which no reference driver does. The image changes, so its hashes do too.
- P2 borrows E3's failure table, whose plug cycle leads to 666 MHz here; and `s2` followed by `arm` in section 5 stops, because `arm` needs sector 64 zero.

Labels: **[P]** proven on this panel, **[S]** stated by source code or a data sheet, **[A]** assumed.

## 1. What it does

| Start | `CRU_GLB_RST_ST` bits 5:0 | DRAM |
|---|---|---|
| plug cycle, or a planned `reboot` (an RK809 restart) | zero [P, S4 of the write procedure] | **666 MHz** |
| watchdog, thermal or any other SoC reset | not zero [P for the watchdog] | 333 MHz |
| any start with the try counter not at 1 | any | 333 MHz |
| `vdd_log` cannot be read or raised | zero | 333 MHz |

Before it trains at 666 MHz, the TPL reads `vdd_log` from the RK809 and raises it to 1.125 V if it is lower. After training it checks the geometry and runs a data test. The result stays in three registers:

| Register | Value |
|---|---|
| `OS_REG4` (`0xff010210`) | `0x5742bbaa`: RK809 `0xbb` before and after; `ff` means not read |
| `OS_REG5` (`0xff010214`) | `0x57444Dss`: `01` attempt, `02` trained and tested, `03` init failed, `04` other geometry, `05` data test failed, `14` no `vdd_log`, trained at 333 MHz |
| `OS_REG6` (`0xff010218`) | the four gate bytes of the rank trained last |

A start after an SoC reset writes none of them, so they still tell how the 666 MHz start before it ended. `tools/obc/dram-666.sh read` prints them, and `read 666` or `read 333` also judges the start.

## 2. Decisions

### Voltage on a cold start

**Decision: the TPL reads RK809 BUCK1 (`0xbb`, `vdd_log`) over I2C0 and writes `0x32` (1.125 V) only if the value is lower.** After a power-on the value is the RK809's OTP default, which nobody has seen: Linux reads the register only after it has set it. The design does not need to know it. `OS_REG4` records it on the first start.

- `0x32` is what Linux runs on today and what the trial trains at. The vendor's minimum for 666 MHz is 1.1 V.
- The write is followed by a read-back and 500 µs. The ramp is 6.3 mV/µs (`0xba` = `0x64` [P, vendor chain]), so even a step from 0.5 V takes 100 µs.
- Only `0x32` to `0x44` (1.125-1.35 V, the DT limit) is accepted. A NAK, a timeout, a failed stop, a bus stuck at `0xff` or a wrong read-back means 333 MHz with `14`. All waits together stay under 100 ms, and the watchdog already runs.
- I2C0 runs from the 24 MHz crystal at 100 kHz, so it does not depend on the PLLs. Its clock select is put back afterwards: U-Boot's PX30 clock driver ignores the mux and would otherwise run the RK809's bus about 50 times too slowly.
- The I2C0 clock gates are open after a cold start: U-Boot proper, which does not open them, reached the RK809 on the plug cycle of S4 [P].

### DDR3 power-up time

**Decision: `INIT1` of the 666 MHz table goes from 2 to `0x44`, which holds RESET# low for 209 µs. `INIT0` and `INIT5` already fit.** From JESD79-3F (July 2012):

| Requirement | Text or limit | At 666 MHz |
|---|---|---|
| RESET# low, power stable (3.3.1 step 1) | "RESET# needs to be maintained for minimum 200 us with stable power" | `INIT1` 68 × 3.075 µs = 209 µs (before: 6.15 µs) |
| RESET# high to CKE high (step 2) | "wait for another 500 us until CKE becomes active" | `INIT0` `pre_cke` 510 µs |
| clock stable before CKE (step 3) | max(10 ns, 5 tCK) | the clock runs through those 510 µs |
| CKE high to the first MRS (step 5, tXPR) | max(5 nCK, tRFC + 10 ns), so 270 ns for a 4 Gb die | `INIT0` `post_cke` 6.15 µs |
| ZQCL (step 11, tZQinit) | max(512 nCK, 640 ns) | `INIT5` 576 nCK = 865 ns |

`check-dram-666.py` computes all but the clock row from the patch. The 333 MHz table keeps mainline's `INIT1` (12.3 µs, below the JEDEC value). It is the fallback, and it has trained as it is after five `reboot`s and a plug cycle [P, S4]; a change would make the fallback itself unproven.

### The fallback

**Decision: the fallback is a watchdog reset into a 333 MHz start, never a second DRAM init within one start.**

- If training or the test fails, the TPL stores the reason and enters download mode, and the watchdog resets it (about 21 s). A hang ends the same way. The next start is an SoC reset, so it trains at 333 MHz.
- This is the path that E2a and E2b run eleven times: a 333 MHz init after a reset out of 666 MHz. A second init in the same start would be new and untested code for the controller, the PHY and the PLL.
- Two independent conditions stop a loop: the reset cause and the try counter. The RK809 restart clears the counter as well, but nothing in the chain restarts the RK809 after a failure.
- It also covers service: a hang, a panic or a thermal reset at 666 MHz comes back at 333 MHz and stays there until the next `reboot` or plug cycle.
- A failed 666 MHz start costs one of the three tries before the SPL's guard.

Not built: a way to hold the panel at 333 MHz without a loader write. Linux could do it by ending every planned restart with a watchdog reset.

### Room in the TPL

**Decision: the trial harness and the TPL's debug UART go out.** The request, the train-only mode and the 1 MiB test are not needed on every start. The closed panel has no reachable UART, and `OS_REG4`-`6` carry what matters. `0015` makes U-Boot's debug UART functions empty in a TPL without `TPL_SERIAL`; SPL and U-Boot proper keep theirs.

| | #293 | this PR |
|---|---|---|
| TPL file | 10087 bytes | 9927 bytes |
| `.bss` ends at byte | 10168 | 10008 |
| free of the 10240 bytes the BootROM loads | 72 | **232** |

The limit is 20 sectors of `init_size`. `tpl-sram-check.py` reads them from the built image and proves that the TPL and `.bss` lie inside and that 4088 bytes stay free below the deepest stack. The linker's `TPL_MAX_SIZE` enforces the same limit.

### The data test

29 windows of 4 KiB, one at every power of two from 4 bytes to 1 GiB. A hash of the address is written and read, then its inverse. That covers every address bit and every data line in both polarities. It makes 475 KB of accesses, about a ninth of the trial's test, whose time E1b and E3 measure. It proves that the DRAM answers correctly, not its margin.

### Loader writes

**Decision: two `idbloader.img` writes and one `smatek` write remain, in this order. #293's ruling on separate writes stands.**

| # | Write | New on the panel | Can it lose the panel |
|---|---|---|---|
| 1 | #293's `idbloader.img` with the proven `u-boot.itb` (E1a) | trial TPL | yes (R2) |
| 2 | #295's `u-boot.itb` alone, after the trial has ended | BOOT key | no, the SPL's guard covers it |
| 3 | this PR's `idbloader.img`, with the `u-boot.itb` that is on the panel (P1) | phase 2 TPL | yes (R2) |

- The TPL runs from the ID block and cannot read the eMMC, so its policy can change only with a write of `idbloader.img`. One image for both phases would need a flag that the SPL reads and hands back through a reset. That changes the proven SPL and puts I2C, the cold timing and the trial into the one write that can lose the panel.
- Phase 2 depends on the trial: without E2b there is no proven fallback, without E4 no reason for it. Skipping the trial would save write 1 and put every unknown into write 3.
- Write 3 goes last because #295 does not depend on the DRAM rate. If the trial fails, write 3 does not happen.
- The SPL in write 3 is byte-identical to the one that runs today (`dfa27d85…`). Only the TPL and an unread size field differ.

## 3. What the trial must show first

The readings are listed in [#292](https://github.com/bzumik1/wallview/issues/292#issuecomment-7587762612). What they decide:

| From | Condition for phase 2 | Otherwise |
|---|---|---|
| E0 | `OS_REG4`-`6` survive a watchdog reset | other registers, new build |
| every `arm` | `0xbb` reads `0x32` each time | the TPL's target follows the value the trials trained at |
| E2a, E2b | 11 of 11 passed, and start 2 came back after two watchdog windows and a boot | **phase 2 stops**: its fallback is not proven |
| E2b | gate bytes within ±2 of their median, cold and hot | **phase 2 stops** |
| E1b against E3 | the trial's data test takes under 4.5 s, so this one under 0.5 s | fewer or smaller windows, new build |
| E3, E4 | PASS | **phase 2 stops** |
| every start | `CRU_GLB_RST_ST` bits 5:0 zero after `reboot` and the plug, not zero after the watchdog | another reset test, new build |

## 4. Run plan

Dev panel only, closed. Opening it is rescue and no step here. Conventions, files, the panel lock, the kit in `/tmp/obc` and the sysrq guard are those of the [trial's stages](dram-666-open.md#stages).

**Gates before P1:**
1. Every condition of section 3, and #295's write finished and judged.
2. #293 and #295 merged, this branch updated on top of them, CI green with `PIN OK`, and the Lima VM build with both pinned hashes.
3. `obc-stage.sh` of that tree takes this `idbloader.img`, and its `s2` also takes #295's `u-boot.itb` (section 6). The run sheet pins the script's SHA-256.
4. Fable GO on the final head, the coordinator's GO, and Jakub's own sentence.
5. State B4: vendor chain from copy 2, sector 64 zero, `verify` clean against the backup.

Images (`$N`): `idbloader.img` `c914f84672b631f4d852c02ea1dbdbf0e9d3807172402c4bd15c959a14f0921e`, with the `u-boot.itb` on the panel (`$T`). `$B` is the backup. Each file is followed by its full SHA-256.

| Stage | What | Time | Loader writes |
|---|---|---|---|
| P1 | new TPL at 333 MHz, guard first | 30 min | copy 1, `smatek` (same bytes), marker |
| P2 | first 666 MHz start from power-on | 2 h | marker, copy 1 header |
| P3 | 20 power-on starts, 2 forced fallbacks | 3 h and one night | marker |
| P4 | soak in normal use | 24 h | none |

### P1: the new TPL at 333 MHz

`s2 $B $N $T`, `verify $B $N $T`, `sync`, then **kill the guard** (`kill -KILL "$(pidof wallview-guard)"`) instead of `reboot`. The watchdog reset makes the new TPL take its 333 MHz path, the one that has run before, and the marker `WTRY` makes the SPL's guard return to copy 2. So the first run of the new TPL has no I2C, no new timing and no 666 MHz in it.

- PASS: SSH back within 6 min on the vendor chain, header `zero`, copy 2 `valid`, marker `zero`, `OS_REG7` `0x57564702`, `OS_REG4`-`6` `0`, `CRU_GLB_RST_ST` bit 3 set.
- If the panel has not reset 150 s after the kill: `s1 $B` and `reboot`, so the vendor chain starts and the new TPL does not. Stop and find the cause.
- Way back: from Linux on the vendor chain `way-back $B`, or leave it parked.
- **No way back** if the new TPL never reaches the SPL at 333 MHz (R2): the panel is lost until it is opened.

### P2: the first 666 MHz start from power-on

At 333 MHz first note the hash of the last 33 sectors (backup GPT). Then `arm $B $N $T`, `sync`, `reboot`. After SSH is back and `confirm_chain` has cleared `OS_REG7`: lock, kit, hashes.

1. `dram-666.sh read 666`, and write down `OS_REG4`: its third byte is the RK809's OTP value, or shows that `reboot` keeps Linux's.
2. `dump` and `extra`, compared on the Mac with `dram-regs-diff.py MODEL-666 VENDOR 666 DUMP` and `dram-regs-diff.py MODEL-666 VENDOR_EXTRA extra EXTRA`.
3. E3's steps 3 to 5: hash test, `memtester 1200M 1` to its end, then the eMMC check with `--no-sync`.

- PASS: `PASS: a 666 MHz start`, 0 `BAD` lines in both comparisons, both tests clean, the eMMC check clean.
- `read 666` fails, but SSH is back: the panel is on 333 MHz or on the vendor chain, and `OS_REG5` tells why. Stop and analyse, no second try. `14` means I2C or the voltage, `03`-`05` training; both need a new build.
- A failed test or eMMC check: the FAIL rules and the table of E3.
- No SSH after 10 min: one plug cycle. With `WTRY` written the guard takes copy 2. Without it the start tries 666 MHz again and falls back by itself.
- Way back: `s1 $B`, `reboot` (vendor chain), only after a clean eMMC check.

### P3: many power-on starts

Before each restart `sync`; after each start wait for `confirm_chain`, then `read 666` and log `OS_REG4`-`6`, the SoC temperature and how the panel was started.

1. **Armed, 10 starts** (`rearm $B` before each): 5 `reboot` and 5 plug cycles with 15 s, 15 s, 1 min, 10 min and 30 min off.
2. **Fallback, twice:** `rearm $B`, `sync`, kill the guard. `read 333` passes, `OS_REG5` still `02`. Then `rearm $B`, `reboot`, and `read 666` passes again.
3. `verify $B $N $T` clean, then `disarm`. From here no start writes the loader area.
4. **As in service, 10 starts** with the marker zero: 5 `reboot`, one of them right after 20 min of load, and 5 plug cycles, the last after a night off.
5. The eMMC check.

- PASS: 20 of 20 `read 666`, 2 of 2 `read 333`, each gate byte within ±2 of its median, `OS_REG4` the same after every plug cycle and the same after every `reboot`, eMMC check clean.
- FAIL: one start that does not pass. The panel has already fallen back; stop and analyse, no repeat.
- Way back: as P2.

20 clean starts exclude, at 95 %, only a failure rate above about 14 %. The fallback covers the rest: a failed start costs about 21 s and runs at 333 MHz.

### P4: soak

24 h of normal use, with 2 h of E4's combined load in it, under a #7 `Reservation`: no install, promote or restart. Then hash test, eMMC check, one `reboot`, `read 666`.

- PASS: the same `boot_id` until that `reboot`, no memtester, I/O, MMC or file system error, `read 666` before and after.
- FAIL and way back: as P2.
- After a PASS the loader stays. Only then are OTA installs and `wallview-boot promote` allowed at 666 MHz.

## 5. Ways back, and what has none

| State | Way back, closed panel |
|---|---|
| 666 MHz start fails in the TPL | automatic, 333 MHz |
| hang or panic at 666 MHz, in the SPL, U-Boot or Linux | watchdog; armed: guard and vendor copy 2, marker zero: 333 MHz |
| 666 MHz runs, but is not wanted | `s1` and `reboot`, then `way-back`, or `s2` and `arm` with `7952d03a…`, which runs at 333 MHz without a trial request |
| three starts without a confirmation | guard, vendor copy 2 |

**Not recoverable without opening the panel:**
- The new TPL does not reach the SPL at 333 MHz (P1, R2).
- 666 MHz corrupts silently and a wrong block write hits copy 2 or the partition table while copy 1 cannot start. E3, E4 and the eMMC checks make that unlikely, not impossible.
- DRAM init fails four times in a row: download mode without a watchdog. A plug cycle helps if it was not permanent.

**Not proven by any stage:** the margin (no eye training, no oscilloscope), DRAM chip temperature, ageing, other panels, a room far colder than the test nights, and a brown-out that resets the SoC but leaves the RK809 running.

## 6. Merging with #295

Checked on 2026-12-10 with #295 at 39c3187c: all patches apply in number order (`0014` is #295's). The combined build gives this PR's TPL and SPL and #295's pinned `u-boot.itb` (`a8d8fe02…`); its `idbloader.img` differs only in the two bytes of the unread size field.

`obc-stage.sh` changes in both. After the merge its list of `idbloader.img` pins must hold this one, and `s2` must also take `a8d8fe02…`. #295 refuses that so that a new `idbloader.img` never brings a new `u-boot.itb`; once #295's two starts have passed, that file is no longer new. Otherwise P1 would put the older `u-boot.itb` back, and #295 would have to be written again.

The BOOT key uses `OS_REG0`, `8` and `9`, this PR `OS_REG4`-`6`.

## 7. Tests

| Test | What |
|---|---|
| `test-dram-666.sh` | the board code against a fake I2C0 and RK809: every reset cause with every try counter, every register value with eight bus faults, every geometry bit, address, data and single-read faults. With a built tree also the I2C constants against U-Boot's header |
| `check-dram-666.py` | the 666 MHz table against the vendor read-out, JEDEC and the PHY |
| `test-dram-panel.sh` | `dram-666.sh` against a fake panel; with a built tree also the register model and its comparison |
| `tpl-sram-check.py`, `idb-pin-check.py` | size, stack, and that CI's build is the pinned image |

## 8. Open

- The RK809's OTP value for `vdd_log` (P2 reads it) and whether `reboot` restores it.
- Nothing reports a panel that stays at 333 MHz after an SoC reset. `dram-666.sh read` shows it; an entity or a log line would be a separate issue.
- The rescue loader `wallview-ramboot.bin` contains the same TPL, so a USB rescue after a power-on also tries 666 MHz first.

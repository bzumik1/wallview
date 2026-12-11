# DRAM at 666 MHz on every start

Phase 2 of [DRAM at 666 MHz with an open boot chain](dram-666-open.md) (#292). Status 2026-12-11: built and host-tested, nothing of it has run on the panel. It may be written only after the trial of #293 (E0-E4, [passed](dram-666-open.md#results-2026-12-10)) and after the two gate stages [P0](#p0-the-fallback-of-u-boot-proper-before-write-3) and [the vendor's DLL status](#the-vendors-dll-status) (passed 2026-12-11). This PR merges after that trial too, because it replaces the trial's scripts and changes `obc-stage.sh`. Its branch holds #293 (e4ce6e86), #295 (39c3187c) and `main` (7f9a6068), so it is the one tree of the combined loader write.

Labels: **[P]** proven on this panel, **[S]** stated by source code or a data sheet, **[A]** assumed.

## 1. What it does

| Start | `CRU_GLB_RST_ST` bits 5:0 | DRAM |
|---|---|---|
| plug cycle, or a planned `reboot` (an RK809 restart) | zero [P, S4 of the write procedure] | **666 MHz** |
| watchdog, thermal or any other SoC reset | not zero [P for the watchdog] | 333 MHz |
| any start with the try counter not at 1 | any | 333 MHz |
| the start after a panic, `sysrq-b`, `reboot -f`, a thermal emergency or a supervisor reboot | not zero, because Linux keeps these away from the RK809 | 333 MHz |
| a power-on after a start that was never confirmed | zero, then U-Boot proper ends it in a watchdog reset | 666 MHz up to U-Boot proper, then 333 MHz |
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

**Decision: one failed 666 MHz start is enough. The next start trains at 333 MHz and the panel stays there until the next planned `reboot`, OTA or plug cycle.** The TPL's rule stays: 333 MHz after any SoC reset. What was missing is that a failure in Linux restarted the RK809, which the TPL cannot tell from a power-on. Two parts close that, and neither needs a write of its own:

1. **U-Boot proper judges the start before** (`0016`). The loader kernel adds 1 to `WALLVIEW-TRIES` (`misc` sector 2046) on every start, and Linux writes 0 once the start is confirmed. If this start trained at 666 MHz (`OS_REG5` `0x57444d02`, `OS_REG7` `0x57565401`) and the sector is not exactly `WALLVIEW-TRIES=0`, the last start was not confirmed, or cannot be read. U-Boot then sets the watchdog to its shortest time, and the TPL trains at 333 MHz. It writes nothing to the eMMC. `OS_REG5` keeps its value over SoC resets and Linux clears `OS_REG7`, so a 333 MHz start after a confirmed 666 MHz one matches as well; with an open try it costs one more reset and one count. After that reset the counter in `OS_REG7` is 2, so it cannot fire twice.
2. **Linux keeps the RK809 for planned restarts.** With `reboot_mode` at `warm`, the RK809 restart handler stands back (kernel patch `0011`) and PSCI resets the SoC. `/init` sets `warm` as its first step when `OS_REG7` says the open chain started it; under the vendor chain nothing changes. Only init's shutdown action and a manual `wallview-boot reboot` in the rescue system set `cold`, and not when the health supervisor asked or the kernel logged `HARDWARE PROTECTION`. Whatever ends without a plan is therefore an SoC reset by default.

U-Boot also removes `rockchip,system-power-controller` from the device tree it gives the loader kernel. That kernel comes from `recovery`, which no update writes, and a panic there before it counts the start would otherwise loop at 666 MHz.

Inside the TPL nothing changed: if training or the data test fails, it stores the reason and waits in download mode for the watchdog (about 21 s); a hang ends the same way. A second DRAM init within one start stays ruled out: it would be untested code, while a 333 MHz init after a reset out of 666 MHz is what E2a and E2b run eleven times.

| 666 MHz start ends in | Reset | Next start |
|---|---|---|
| failed training or data test, hang in TPL, SPL, TF-A or U-Boot | watchdog | 333 MHz |
| U-Boot exception or `reset` | CRU soft reset (M3 [P]) | 333 MHz |
| loader kernel: panic (`panic=5`), `reboot -f`, hang | CRU soft reset by TF-A [S, first run: [the PSCI reset](#the-psci-reset-of-tf-a)], or watchdog | 333 MHz |
| slot kernel before its RK809 driver | PSCI or watchdog | 333 MHz |
| slot kernel between its RK809 driver and `/init` | RK809 | U-Boot proper sees the open try: 333 MHz |
| Linux: panic, `sysrq-b`, `reboot -f`, thermal emergency, supervisor | CRU soft reset by TF-A [S] | 333 MHz |
| Linux hangs | watchdog | 333 MHz |
| power lost before the start is confirmed (60 s) | power-on | U-Boot proper: 333 MHz |
| power lost later, planned `reboot`, OTA | RK809 or power-on | 666 MHz |

**What each option covers**

The SoC resets keep `OS_REG7`, where an RK809 restart cleared it. So a failed OTA trial (two starts) and golden's repair restart would reach the SPL guard's fourth start and drop the open chain. The rescue system therefore clears the counter itself once it has run for about 60 s, and before its repair restart: an open chain that got that far is not what failed.

| | a. Linux ends in an SoC reset | b. U-Boot proper reads the try counter | c. a flag in the RK809 or PMU |
|---|---|---|---|
| Not covered | starts that die before `/init`; slots or golden with an older image | a failure after the start was confirmed | nothing, if the flag survives |
| New way to lose the panel | a reset that leaves the panel in Maskrom until a plug cycle is possible, not a permanent loss: after `reboot -f` or a supervisor restart the eMMC was shut down but stays powered (section 8). If PSCI hangs, the watchdog ends it, but possibly only after about 18 min ([the PSCI reset](#the-psci-reset-of-tf-a)) | none: a fault in the script leaves U-Boot at its prompt, the watchdog resets it and the SPL's guard takes vendor copy 2 after three | the flag's write runs in the TPL |
| Writes | slot images by OTA | `u-boot.itb`, in the same write as #295 | `idbloader.img`, plus Linux |
| Verdict | **built** | **built** | not built |

Option c has no documented source: `OS_REG0`-`11` are cleared by the RK809 restart (M1), and no RK809 document we have says which of its registers keep their value over `DEV_RST`. `BUCK4_CMIN` surviving shows that some do, not that a free one does.

The vendor chain has no fallback at all: its TPL trains the same way on every start, Linux asks for 666 MHz again (`px30_dram_rate.boot_mhz=666`), and a panic loop only moves from the boot copy to golden.

**Not covered:**
- Errors that never end in a reset: a crashed program, wrong data on the eMMC. Nothing judges them; E3, E4 and P4 look for them.
- A slot image older than this change that panics after its start was confirmed: it loops at 666 MHz, one confirmed start at a time. Both slots must carry the change before P2, and a later install of an older image opens the gap again.
- An older golden image: its repair restart goes through the RK809, so one 333 MHz session may return to 666 MHz unplanned.
- A panel that fails only after every planned restart falls back every time, but each planned restart costs one failed start.
- A panic during the last seconds of a planned `reboot`, after init's shutdown action: the next start tries 666 MHz once more, as planned.

**Costs.** A power cut in the first 60 s, and `wallview-boot rescue` (tries 99), make the next start run at 333 MHz. A planned `reboot` or plug cycle after a confirmed start brings 666 MHz back. A failed start costs one of the three tries before the SPL's guard.

### Room in the TPL

**Decision: the trial harness and the TPL's debug UART go out.** The request, the train-only mode and the 1 MiB test are not needed on every start. The closed panel has no reachable UART, and `OS_REG4`-`6` carry what matters. `0015` makes U-Boot's debug UART functions empty in a TPL without `TPL_SERIAL`; SPL and U-Boot proper keep theirs.

| | #293 | this PR |
|---|---|---|
| TPL file | 10087 bytes | 9935 bytes |
| `.bss` ends at byte | 10168 | 10016 |
| free of the 10240 bytes the BootROM loads | 72 | **224** |

The limit is 20 sectors of `init_size`. `tpl-sram-check.py` reads them from the built image and proves that the TPL and `.bss` lie inside and that 4080 bytes stay free below the deepest stack. The linker's `TPL_MAX_SIZE` enforces the same limit.

### The data test

29 windows of 4 KiB, one at every power of two from 4 bytes to 1 GiB. A hash of the address is written and read, then its inverse. That covers every address bit and every data line in both polarities. It makes 475 KB of accesses, about a ninth of the trial's test, whose time E1b and E3 measure. It proves that the DRAM answers correctly, not its margin.

### Loader writes

**Decision: two `idbloader.img` writes and one new `u-boot.itb` remain, in this order. The fallback adds none. #293's ruling on separate writes stands.**

| # | Write | New on the panel | Can it lose the panel |
|---|---|---|---|
| 1 | #293's `idbloader.img` with the proven `u-boot.itb` (E1a) | trial TPL | yes (R2) |
| 2 | one `u-boot.itb` with #295 and `0016` of this PR, after the trial has ended | BOOT key, judging the start before | no, the SPL's guard covers it |
| 3 | this PR's `idbloader.img`, with the `u-boot.itb` that is on the panel (P1) | phase 2 TPL | yes (R2) |

- The TPL runs from the ID block and cannot read the eMMC, so its policy can change only with a write of `idbloader.img`. One image for both phases would need a flag that the SPL reads and hands back through a reset. That changes the proven SPL and puts I2C, the cold timing and the trial into the one write that can lose the panel.
- Phase 2 depends on the trial: without E2b there is no proven fallback, without E4 no reason for it. Skipping the trial would save write 1 and put every unknown into write 3.
- `s2` of write 3 writes the `u-boot.itb` that is already there once more, with the same bytes. Write 1 does the same, so `smatek` is written three times and changes once.
- The fallback of `0016` does not act by itself until write 3: it looks only at starts that the TPL trained at 666 MHz, and before write 3 such a start needs a request. [P0](#p0-the-fallback-of-u-boot-proper-before-write-3) makes that request once, on purpose. **Its other part acts on every start from write 2 on**, at any DRAM rate: the loader kernel gets a device tree without the RK809 restart handler, so a restart by that kernel goes through the PSCI reset of TF-A v2.15, which has never run on the panel. The test below runs it before write 2.
- Write 3 goes last because #295 does not depend on the DRAM rate. If the trial fails, write 3 does not happen.
- The SPL in write 3 is byte-identical to the one that runs today (`dfa27d85…`). Only the TPL and an unread size field differ.

### The PSCI reset of TF-A

Who uses it, and since when:

| Caller | Since | When |
|---|---|---|
| loader kernel: panic, or `reboot -f` when no slot loads | write 2 (`0016`) | only after a failure |
| slot or golden with kernel patch `0011` on the open chain: panic, `reboot -f`, `sysrq-b`, thermal emergency, supervisor | the install of such an image, also with the proven `u-boot.itb` | only after a failure before P3 |
| a planned `reboot` that hangs before init's shutdown action has set `cold`: the `sysrq-b` of the sysrq guard or of `wallview-boot reboot` | the same | only then |

Without a test of its own, the first planned run would be P3 step 4, after both writes. The first unplanned one could be any failed start after write 2.

**What is known.** `psci_system_reset` in TF-A puts GPLL, CPLL, NPLL and APLL into slow mode and writes `0xfdb9` to `CRU_GLB_SRST_FST` [S]. M3 wrote the same value to the same register from Linux: the panel started again, `CRU_GLB_RST_ST` bit 0 set, `OS_REG7` kept [P, vendor chain]. New are the call through TF-A v2.15 and the BootROM reading an eMMC that Linux has shut down without cutting its supply. TF-A for this chip has no `SYSTEM_RESET2`, so `reboot_mode=warm` and the loader kernel's default take the same path [S].

**If it hangs.** The watchdog stays on, but its clock comes from GPLL through a divider. With GPLL in slow mode it runs at about 2 MHz instead of 100 MHz, so the reset comes after up to about 18 min instead of 21 s [S, calculated]. If the reset itself works and the BootROM finds no eMMC, the panel waits in Maskrom without a watchdog. One plug cycle ends both.

**It can be tested before write 2, and must be.** The proven `u-boot.itb` and `cbc9332a…` hold byte-identical TF-A images (compared with `dumpimage`), so the reset that runs today is the one the write relies on. The test needs only a slot image with kernel patch `0011`, which the way to P1 needs anyway, and it writes nothing but the marker. Three runs, first without and then with the eMMC shut down. Steps, pass value and way out are in [section 3 of the write's plan](open-boot-chain-boot-key-write.md#the-psci-reset-before-the-write). Not covered: the call by the loader kernel itself. It uses the same PSCI node and the same kernel code [S], and only a failure of the loader kernel would run it.

If the test fails, write 2 does not happen with this file, and neither does write 3: every unplanned restart would need a person at the plug.

## 3. What the trial must show first

The readings are listed in [#292](https://github.com/bzumik1/wallview/issues/292#issuecomment-7587762612). What they decide:

| From | Condition for phase 2 | Otherwise |
|---|---|---|
| E0 | `OS_REG4`-`6` survive a watchdog reset | other registers, new build |
| every `arm` | `0xbb` reads `0x32` each time | the TPL's target follows the value the trials trained at |
| E2a, E2b | 11 of 11 passed, and start 2 came back after two watchdog windows and a boot | **phase 2 stops**: its fallback is not proven |
| E2b | gate bytes within ±2 of their median, cold and hot | **phase 2 stops** |
| E1b against E3 | the trial's data test takes under 4.5 s, so this one under 0.5 s | fewer or smaller windows, new build |
| E3, E4 | PASS (both passed, 2026-12-10 and 11) | **phase 2 stops** |
| every start | `CRU_GLB_RST_ST` bits 5:0 zero after `reboot` and the plug, not zero after the watchdog | another reset test, new build |

## 4. Run plan

Dev panel only, closed. Opening it is rescue and no step here. Conventions, files, the panel lock, the kit in `/tmp/obc` and the sysrq guard are those of the [trial's stages](dram-666-open.md#stages).

**Gates before P1:**
1. Every condition of section 3, the [PSCI reset](#the-psci-reset-of-tf-a) passed, the `u-boot.itb` write (#295 with `0016`) finished and judged, and after it [P0](#p0-the-fallback-of-u-boot-proper-before-write-3) passed. **Not #295's pinned `a8d8fe02…`**: that image has no fallback.
2. #293, #295 and this PR merged in this order, back to back, each with "Create a merge commit". Then, on an up-to-date checkout:
   - `git rev-parse 'origin/main^{tree}'` prints the same hash as `git rev-parse 'HEAD^{tree}'` on the final head of this PR. That head is the one the last review names;
   - `git show origin/main:tools/obc/obc-stage.sh | shasum -a 256` prints `d33ea26d7b5f75d8f93f689ecd7cbad1d3a4309db962cf076e75262e572ffdc2`.

   If either differs, for example after a squash merge or another merge in between, the review does not cover `main`, and nothing is written from it. Nothing is written either from a `main` that holds only #293 and #295: its `obc-stage.sh` pins `a8d8fe02…`. Then CI green on `main` with `PIN OK`, and the Lima VM build with both pinned hashes.
3. `obc-stage.sh` of that tree takes this `idbloader.img`, and its `s2` takes the `u-boot.itb` of write 2 because `smatek` already holds it (section 6). `s2` and `arm` refuse this `idbloader.img` with the proven `u-boot.itb`, which has no fallback. The run sheet pins the script's SHA-256.
4. Fable GO on the final head, the coordinator's GO, and Jakub's own sentence.
5. **Both slots and golden run an image with kernel patch `0011`** and the matching initramfs: after a start of each slot on the open chain, `cat /sys/kernel/reboot/mode` reads `warm`. For golden, `golden_sha256` in `wallview-state status` equals the SHA-256 of an image built with both (`backup` is larger than the image, so do not hash the partition). Until then no 666 MHz start.
6. State B4: vendor chain from copy 2, sector 64 zero, `verify` clean against the backup.
7. [The vendor's DLL status](#the-vendors-dll-status) measured and passed: **PASS**, 2026-12-11.

Files, named as in [the plan of the `u-boot.itb` write](open-boot-chain-boot-key-write.md#the-two-files-together-and-the-way-back-from-each-state): `$F` is the merged build's `idbloader.img` `6c9de3f4712a0edd65ab5d1b894d15310a3a14cf6110c7a74fdc0fb7a22564ec` (section 6), `$N` the `u-boot.itb` with the fallback, `cbc9332a…`, which is on the panel since write 2, and `$B` the backup. Each file is followed by its full SHA-256.

| Stage | What | Time | Loader writes |
|---|---|---|---|
| P0 | the fallback of U-Boot proper, with the trial's TPL that is on the panel | 45 min | marker (`disarm`; `arm` from the parked state; `rearm` if it stays on the open chain), header of copy 1 (`arm` from the parked state; `s1` at the end) |
| P1 | new TPL at 333 MHz, guard first | 30 min | copy 1, `smatek` (same bytes), marker |
| P2 | first 666 MHz start from power-on | 2 h | marker, copy 1 header |
| P3 | 20 power-on starts, 9 forced fallbacks | 3 h and one night | marker |
| P4 | soak in normal use | 24 h | none |

### P0: the fallback of U-Boot proper, before write 3

**Why here.** `wv_fallback` of `0016` has never run on hardware. P3 step 4 would run it first with the marker zero and the phase 2 TPL. If the reset out of U-Boot then did not come back, a plug cycle would train at 666 MHz again, `tries` would still be 1, and U-Boot would take the same path on every power-on: the panel would be lost until it is opened. With the trial's TPL `7952d03a…` a 666 MHz start exists only while `OS_REG4` holds the request, and a plug cycle clears it [P]. So this one start runs between write 2 and write 3, where the plug cycle leads back to 333 MHz.

**What runs.** On the open chain at 333 MHz, with a confirmed start and the marker zero: `tries` set to 1, the request for one full trial start, the guard killed. The watchdog starts the trial's TPL, which trains at 666 MHz and clears the request. U-Boot proper (`$N`) finds `OS_REG5` `02`, the counter at 1 and an open try, and resets through a shortened watchdog. The second start trains at 333 MHz, the loader kernel raises `tries` from 1 to 2 and boots the slot, and `confirm_chain` sets it to 0.

**Which script.** [`tools/obc/dram-fallback-gate.sh`](../tools/obc/dram-fallback-gate.sh), from merged `main`. The trial's `dram-trial.sh` (#293 at e4ce6e86, SHA-256 `d00ccc0c…b1a216`) cannot do it: it refuses `tries` other than 0 and any marker but `TRIL`. With `TRIL` the SPL of the 666 MHz start would also write `WTRY`, and the second start would be the SPL's guard with vendor copy 2 instead of the open chain. The new script takes over the trial's checks and changes three of them: the marker must be zero, `smatek` must hold `$N`, and the GPU must have exactly one rate, so there is no governor to write. It sets `tries` itself, after every check has passed. Variables for its tests are refused with the eMMC.

| Command | What it does |
|---|---|
| `check` | the conditions, read-only |
| `run` | the same conditions, then `OS_REG5`, `6`, `8` and `9` to 0, `tries` 1, `sync`, the request, the kill. No reset within 150 s, or a signal: request and `tries` back to 0, `STOP` |
| `judge SECONDS` | every pass value below, read-only; `SECONDS` is the kernel start after the kill |

**Before it**
- Write 2 has passed both starts and section 5 of [its plan](open-boot-chain-boot-key-write.md) and has released the lock. Nothing else of it is pending.
- The coordinator's GO, Jakub's sentence for write 2, which names this start, and the smart plug at hand.
- The open chain at 333 MHz with `$I` = `7952d03a…` and `$N`, the last start confirmed. Parked: `arm $B $I $N`, `reboot`, and section 5 of that plan.
- The booted slot runs the image that was installed for [the PSCI stage](open-boot-chain-boot-key-write.md#the-psci-reset-before-the-write), built from merged `main`. `judge` reads `tries` from the boot record of the slot image, not from anything in the kit. `wallview-log boot-record` writes the field `tries=` since e1a933a6 (#87, 2026-12-03), and the loader kernel's `/init` counts `tries` before it starts the slot **[S]**. An older image prints nothing there, and P0 would end as a FAIL with nothing wrong on the panel. Block 2 proves the field on the start before the run.
- The expected time is in the sheet and keeps its distance: [below](#the-expected-time).
- No reset cause but the watchdog's in `CRU_GLB_RST_ST` (bits 5:0 `0x00` or `0x08`). The causes add up until the RK809 clears them, so an older soft reset would spoil the judgement. `check` refuses then: one planned `reboot` first.
- `$I`, `$N`, `$B` with their SHA-256 as in that plan. Its conventions apply: detached `--write`, hashes compared, sysrq guard for each planned `reboot`.

#### The expected time

Only the time tells the shortened watchdog from the long one, so the value is computed and written into the sheet before the run, from what run 1 of the PSCI stage has noted: `R`, reset to kernel of a 333 MHz start, and `L`, the uptime of the loader kernel at its log.

| | Seconds after the kill | Made of |
|---|---|---|
| Expected, lower end | 21.5 + `R` | the killed guard's watchdog, then the 333 MHz start |
| Expected, upper end | 21.5 + (`R` - `L`) + `R` | the same, and the way of the 666 MHz start to U-Boot's script. `R` - `L` is too long for it, because it also holds the jump to the loader kernel and the load of the slot |
| Limit | 55 | fixed in the script |
| Long watchdog | 43 + `R` | two full watchdog windows, then the 333 MHz start. From the trial alone it is about 56.5: the 35 s of E3 and one window of 21.5 s, without the 333 MHz training |

**Rule:** P0 runs only if the upper end is at most 52 s and the long case at least 58 s, so 3 s on either side of the limit. They also cover the error of `R`, which can be about 2 s too high. Anything else: P0 waits for a decision, and the limit is not moved in the run. The margin is thin: against the bare 56.5 s it is only 1.5 s, and the rule holds only with `R` of at least 15 s and 2 `R` - `L` of at most 30.5 s.

For that decision: a train-only start of E2 ended through the TPL's long watchdog and then trained at 333 MHz, and its kernel started 70 to 71 s after the kill **[P]**. With `R` well under 27 s this means that the window the TPL arms is longer than 21.5 s, so the long case would be later than the table says.

**Blocks**

1. #7 `Start` with the way back and the loader writes of this stage (`disarm`, `s1` at the end, `arm` if it started parked), panel lock, kit (`obc-stage.sh`, `dram-666.sh`, `dram-fallback-gate.sh`, `$B`, `$I`, `$N`) to `/tmp/obc`, hashes compared. Nothing is changed yet.
2. On the Mac, with `E` as the evidence folder. First the boot record of the current start, read-only:

   ```sh
   panel() { ssh -o BatchMode=yes -o ConnectTimeout=5 -o ServerAliveInterval=5 -o ServerAliveCountMax=3 root@PANEL "$@"; }
   panel 'id=$(cut -d- -f1 /proc/sys/kernel/random/boot_id); grep "^boot=$id " /data/wallview/log/boots' | tee "$E/record-before.txt"
   ```

   Expected: exactly one line, with ` tries=1 `, because the loader kernel counted this start from 0 to 1. Anything else (no line, no field, `-`, another number): P0 does not start and nothing is changed. First decide how `tries` of the second start is read, for example from the loader kernel's own log `loader-tries-2` in `misc`.

   Then `disarm` if the marker is not zero. It is allowed here because both starts of write 2 have passed.

   Then the state before the run. The output has no `STOP` and reaches the `uptime` line of `read`; `verify` shows sector 64 `idbloader`, the body `idbloader`, the other ranges `backup`, `smatek: u-boot.itb`, the marker `zero`:

   ```sh
   panel "cd /tmp/obc && sh obc-stage.sh verify $B $I $N && sh dram-fallback-gate.sh check && sh dram-666.sh read" | tee "$E/before.txt"
   panel 'cat /proc/sys/kernel/random/boot_id' | tee "$E/boot-id-before.txt"
   panel 'dd if=/dev/mmcblk0 bs=512 skip=15269855 count=33 iflag=direct 2>/dev/null | sha256sum' | tee "$E/gpt-before.txt"
   ```

   The last line is the hash of the backup GPT. Only the ending at 1332 MHz needs it, and then it is too late to take it. It must equal the trial's.
3. The start:

   ```sh
   panel 'sh /tmp/obc/dram-fallback-gate.sh run' 2>&1 | while IFS= read -r l; do echo "$(date +%s) $l"; done | tee "$E/run.txt"
   KILL=$(sed -n 's/^\([0-9]*\) armed: .*/\1/p' "$E/run.txt")
   ```

   A `STOP` without an `armed` line: nothing was started, find the cause. That is not a run. Neither `STOP` nor `armed`, because the connection broke: see the endings.
4. Wait for SSH with another `boot_id`, for 10 min at most. Before anything else:

   ```sh
   panel 'cat /proc/sys/kernel/random/boot_id; grep -w dpll /sys/kernel/debug/clk/clk_summary; devmem 0xff010214 32; devmem 0xff01021c 32; devmem 0xff2b00b4 32' | tee "$E/first.txt"
   ```

   `dpll` 1332 MHz: go to the table of endings, no `sync`.
5. Wait for the line `boot chain confirmed` in `/run/wallview/health.log` (about 60 s after the kernel start, at most 15 min). Then panel lock, kit and hashes again, because `/tmp` is empty.
6. The judgement. The kernel start is computed from the Mac's clock, as in the trial; repeat the first line until it took 3 s at most, so the value is at most 4 s too high. It can be too low only by the time the `armed` line took to the Mac, well under 1 s on a working connection:

   ```sh
   a=$(date +%s); up=$(panel 'cut -d. -f1 /proc/uptime'); b=$(date +%s); echo "$((b - a)) s"
   panel "sh /tmp/obc/dram-fallback-gate.sh judge $((b - up - KILL))" | tee "$E/judge.txt"
   panel "cd /tmp/obc && sh dram-666.sh read 333 && sh obc-stage.sh verify $B $I $N; dmesg | grep -i mmc | tail -20" | tee "$E/after.txt"
   ```

**Pass values, set before the run.** All of:

| What | Value | Why |
|---|---|---|
| SSH | back by itself within 10 min, new `boot_id` | |
| `judge`: kernel start | at most 55 s after the kill | it tells U-Boot's shortened watchdog from the long one. A full start without a second reset took 34 and 35 s (E4, E3). P0 adds the way from the reset to U-Boot's script and the 333 MHz training. [The expected value](#the-expected-time) is in the sheet before the run. If the script hangs instead, the long watchdog ends the start: at least about 56.5 s. A value of 50 to 55 s is a PASS; the report says then that it lies near the limit, and how far it is from the expected value and from the long case |
| `judge`: `OS_REG5`, gates | `0x57444D02`, each byte within 4 of the vendor's | the first start trained at 666 MHz and was the one U-Boot looks for |
| `judge`: `OS_REG4` | 0 | the TPL took the request |
| `judge`: `CRU_GLB_RST_ST` | bits 5:0 exactly `0x08` | only watchdog resets since the last RK809 restart; all 11 runs of E2 read that after two of them. Bit 3 alone would prove nothing, because the killed guard sets it. Another bit next to it means that a soft reset ended the 666 MHz start: a U-Boot exception, or a panic of the loader kernel |
| `judge`: confirmed start | exactly `OS_REG7 was 0x57565402, now 0` | one further start, and the SPL's guard did not run |
| `judge`: `tries` in the boot record | 2 | the loader kernel counted once, so the 666 MHz start ended before it |
| `judge`: now | `tries` 0, the slot `good`, DPLL 664 MHz, copy 1 `7952d03a…`, `smatek` `cbc9332a…`, marker zero | the state before the run |
| `read 333`, `verify` | `PASS: a 333 MHz start`; as in block 2 | |
| `dmesg` | no new eMMC error | |

Noted, not judged: the time to SSH; an extra line `reason=unrecorded` in the boot record; `OS_REG8` and `9`, expected 0, because U-Boot takes no key sample after a watchdog reset. Another value does not fail P0. It is explained before the BOOT key is relied on.

A PASS of `judge` is valid only for this one start. P0 is not repeated to get a better value.

**Endings and their way out**

| What is seen | What happened | Way out |
|---|---|---|
| all pass values | U-Boot's fallback works on hardware | end, below |
| kernel start above 55 s, the rest as a PASS | the long watchdog ended the start: U-Boot or the script hung, or the short timeout did not act | **FAIL.** The panel runs the open chain at 333 MHz: park |
| `CRU_GLB_RST_ST` bits 5:0 other than `0x08`, the rest as a PASS | a soft reset ended the 666 MHz start, not the fallback | **FAIL**, park |
| `dpll` 1332 MHz, `was 0x57565401` | U-Boot did not end the start | **FAIL.** This runs at 666 MHz: no `sync`, no write. E3's [eMMC check](dram-666-open.md#stages) with `--no-sync`; the backup GPT must equal block 2's hash and the marker must read `zero` here, not `WTRY`. Clean: one plug cycle (15 s off), which starts the open chain at 333 MHz, then park. Not clean: E3's table, where a step `disarm` is done already and needs no write; a damaged `smatek` is the row for "any other marker" |
| `OS_REG5` `0x57444D11` to `13` | the TPL refused the request, no 666 MHz start | not a run of the fallback. Find the cause, then start again at block 1 |
| open chain at 333 MHz, `OS_REG5` 0 | a power-on or an RK809 restart came instead of the watchdog | not a run. Start again at block 1 |
| `OS_REG5` `01`, `03`, `04` or `05` | training at 666 MHz failed, against E2b to E4 | **FAIL** of the trial's result: stop, park, no write 3 |
| `was 0x57565403` | one more start failed in between | **FAIL**, park |
| golden or the rescue system | `tries` reached 3 | **FAIL.** Golden repairs and restarts through the RK809, at 333 MHz: wait for it, then park |
| vendor chain, header zero, `OS_REG7` `0x57564701` | the SPL's guard by count after three starts | **FAIL**, already parked |
| `STOP: no reset within 150 s` | the watchdog did not fire | the script has taken the request and `tries` back: `reboot`, 333 MHz. **FAIL**, find the cause |
| `STOP: the gate ended before a reset` after `armed` | a signal or a lost connection; the guard is dead | the watchdog starts the panel at 333 MHz within about 30 s, or `reboot`. Not a run, start again at block 1 |
| neither `STOP` nor `armed` in `run.txt` | the connection broke during `run` | the script takes the request and `tries` back when it notices; if it was cut off before that, they are still set. If SSH answers on the old boot: one planned `reboot`, which clears the request, and the confirmed start clears `tries`. If the panel has restarted: `KILL` is missing, so nothing can be judged. Not a run in either case, start again at block 1 |
| no SSH after 10 min | the reset out of U-Boot did not come back, or a later start hangs | one plug cycle (15 s off). It clears the request, `OS_REG5` and the counter, so the TPL takes 333 MHz and U-Boot does not act; `tries` goes to 2 or 3 and the slot or golden starts. **FAIL**, park |
| no SSH 10 min after that | unknown | stop, no further cycle, tell Jakub |

After any FAIL write 3 does not happen until the cause is known and reviewed. `$N` may stay: its fallback acts only after a 666 MHz start, and without a request there is none. "Park" is `s1 $B`, `reboot`.

**A power cut at every step.** Every cut clears `OS_REG4` to `9`, so every next start trains at 333 MHz. No step before the end writes copy 1, and none writes copy 2 or `smatek`.

| Cut | `tries` and marker on the eMMC | Next start | Then |
|---|---|---|---|
| before `disarm` | 0, as write 2 left it | `TRIL` or zero: the open chain. `WTRY`: the guard, vendor copy 2 | block 1, parked: the entry |
| during or after `disarm` | 0, old or zero | as above | block 1 |
| after `run` has set `tries`, before the reset | 1, zero | the open chain; the loader counts 2 and boots the slot, confirmed, `tries` 0 | not a run, block 1 |
| during the 666 MHz start, up to U-Boot's reset | 1, zero | as above | not a run, block 1 |
| during the second start, before the loader counts | 1, zero | as above | `OS_REG5` and the counter are lost: not a run, block 1 |
| after the loader has counted, before the start is confirmed | 2, zero | the loader counts 3 and boots golden, which repairs and restarts | wait for the slot, block 1 |
| after the start is confirmed, before `judge` | 0, zero | the open chain | not judged, block 1 |
| during the end (`s1`) | 0, zero | the open chain or vendor copy 2 | [the table of write 2](open-boot-chain-boot-key-write.md#a-power-cut-at-every-point) |

A run that a cut ended may be started again, once.

**End.** PASS: park with `s1 $B`, `reboot`, because P1 needs B4; or, if the run GO names it, stay on the open chain armed with `rearm $B`. Then the lock released, #7 `Done`, and the result goes into section 7 of [the write's plan](open-boot-chain-boot-key-write.md#7-what-this-write-does-not-prove).

### The vendor's DLL status

**PASS, 2026-12-11: the open chain and the vendor chain behave the same.**

`phy 0x3e4` is in no source we have. At 333 MHz, with the DLL bypassed, it reads `0x0`. At 666 MHz it behaves like a delay code of the running DLL: it sits at `0x5` and moves one step either way, and the shares move with the temperature **[A]**. A DLL that lost lock would walk over many codes, saturate or read as bypassed. A single read therefore cannot show lock; a narrow distribution over many reads together with `phy 0x3e8` = `0x60` does.

**How the rule came about.** The first rule, after 200 reads, allowed only `0x4` and `0x5`. The 2000 reads on the open chain at the end of E4 broke it: `0x6` came twice. The reviewer (Fable) then amended it. So on the open side the rule was amended **after** the 2000-read sample had shown `0x6`. The two samples of 10000 reads below were judged blind: every threshold was fixed before the first of them was taken and not changed since.

Both samples: 666 MHz (`dpll` 1332 MHz), kiosk stopped, panel idle, the vendor's SoC temperature at `before` within 5 °C of the open one's. It only reads; the panel lock keeps the panel quiet. `phy-dll-raw.sh` runs with `ssh root@PANEL sh -s < phy-dll-raw.sh > FILE` and takes about 2.5 min:

```sh
#!/bin/sh
look() { echo "# $1: $(date '+%F %T'), uptime $(cut -d' ' -f1 /proc/uptime) s, SoC $(cat /sys/class/thermal/thermal_zone*/temp | tr '\n' ' ')m°C"; }
echo "# $(grep -w dpll /sys/kernel/debug/clk/clk_summary)"
echo "# OS_REG5 $(devmem 0xff010214 32), OS_REG7 $(devmem 0xff01021c 32)"
look before
i=0
while [ "$i" -lt 10000 ]; do
	echo "$(devmem 0xff2a03e4 32) $(devmem 0xff2a03e8 32)"
	i=$((i + 1))
	if [ $((i % 1000)) -eq 0 ]; then look "$i"; fi
done
look after
```

`phy-dll-count.sh FILE` counts on the Mac and prints every read other than `0x4` and `0x5` with its place in the order:

```sh
#!/bin/sh
awk '!/^#/{n++;a[$1]++;b[$2]++;if(p!=""&&p!=$1)t[p">"$1]++;if($1!~/0x0000000[45]$/)print "odd",n,p,$1;p=$1} END{for(v in a)print "3e4",v,a[v];for(v in b)print "3e8",v,b[v];for(v in t)print "step",v,t[v];print "reads",n}' "$1"
```

| 10000 reads | Open chain (E4, 10:32 CET) | Vendor chain (B4, 10:39 CET) |
|---|---|---|
| SoC before, after | 50.8 / 51.7 °C, 53.8 / 52.9 °C | 50.4 / 52.1 °C, 54.6 / 54.2 °C |
| `0x3e4` = `0x4` | 720 | 418 |
| `0x3e4` = `0x5` | 9248 | 9567 |
| `0x3e4` = `0x6` | 32, all single and spread over the sample | 15, all single and spread over the sample |
| `0x3e8` = `0x60` | 10000 | 10000 |

| Rule | Result |
|---|---|
| On either chain: `0x3e8` always `0x60`, `0x3e4` never `0x3` or below and never `0x7` or above. One such read is enough to fail | PASS on both |
| On either chain: `0x5` at least 7500 times, `0x6` at most 100 times | PASS on both |
| The vendor chain shows `0x4`, and its count is within a factor of 3 of the open chain's. Outside it: one repetition nearer to the open chain's temperature. Never `0x4`: different | PASS, factor 1.7, no repetition |
| `0x6` on both chains, or only on the open one, is the same behaviour, except: at least 7 on the open chain, none on the vendor's, and the vendor's `0x4` not above the open chain's. Then the open chain's DLL is the noisier one | PASS, the exception does not apply |

"Different" would have blocked P1 until explained and reviewed again, not write 2 and P0.

### P1: the new TPL at 333 MHz

`s2 $B $F $N`, `verify $B $F $N`, `sync`, then **kill the guard** (`kill -KILL "$(pidof wallview-guard)"`) instead of `reboot`. The watchdog reset makes the new TPL take its 333 MHz path, the one that has run before, and the marker `WTRY` makes the SPL's guard return to copy 2. So the first run of the new TPL has no I2C, no new timing and no 666 MHz in it.

One thing is new: it is the first start of an open TPL by a watchdog reset straight from vendor Linux (S2 and E1a came from `reboot`). The vendor's BL31 leaves `GRF 0x534` bits 13:0 set for DDR standby. A first global reset should clear them **[A]**; if they survive, the 333 MHz training runs with them set, which has never happened. A hang there ends in the plug cycle below, a clean power-on start. Bits 5:0 of `CRU_GLB_RST_ST` go into the evidence: they show which global reset the watchdog took.

- PASS: SSH back within 6 min on the vendor chain, header `zero`, copy 2 `valid`, marker `zero`, `OS_REG7` `0x57564702`, `OS_REG4`-`6` `0`, `CRU_GLB_RST_ST` bit 3 set.
- No SSH after 10 min: one plug cycle. The new TPL then starts from power-on, so it trains at 666 MHz; with `WTRY` the SPL's guard takes vendor copy 2 before U-Boot. Still no SSH after another 10 min: stop, no further cycle, tell Jakub (R2).
- If the panel has not reset 150 s after the kill: `s1 $B` and `reboot`, so the vendor chain starts and the new TPL does not. Stop and find the cause.
- Way back: from Linux on the vendor chain `way-back $B`, or leave it parked.
- **No way back** if the new TPL never reaches the SPL at 333 MHz (R2): the panel is lost until it is opened.

### P2: the first 666 MHz start from power-on

P1 leaves the panel on the vendor chain, which runs at 666 MHz from the vendor's own training. Note the hash of the last 33 sectors (backup GPT) there, and check that `wallview-state tries` prints 0: with an open try U-Boot would reset, and the marker would send that start to the vendor chain. Then `arm $B $F $N`, `sync`, `reboot`. After SSH is back and `confirm_chain` has cleared `OS_REG7`: lock, kit, hashes.

1. `dram-666.sh read 666`, and write down `OS_REG4`: its third byte is the RK809's OTP value, or shows that `reboot` keeps Linux's.
2. `dump` and `extra`, compared on the Mac with `dram-regs-diff.py MODEL-666 VENDOR 666 DUMP` and `dram-regs-diff.py MODEL-666 VENDOR_EXTRA extra EXTRA`. The models come from `dram-regs.sh` on the tree of this PR. The rule is that of [E3 and E4](dram-666-open.md#register-comparison-with-the-vendor-2026-12-10), now built into the tool:
   - `grf 0x534` bits 13:0 must read `0` (vendor `0x3FFF`, DDR standby set by the vendor's BL31): printed as `allowed`. Any other value there is `BAD`, also the vendor's, because nothing in this chain writes it;
   - `phy 0x3e4` must read `0x4`, `0x5` or `0x6` and `phy 0x3e8` `0x60` (DLL status; [the vendor's values](#the-vendors-dll-status)): printed as `allowed`, anything else is `BAD`. Only a comparison at rate 333, where the DLL is bypassed, prints them as `reported` and does not count them;
   - everything else that differs is `BAD`, also `msch 0x1000`.
3. E3's steps 3 to 5: hash test, `memtester 1200M 1` to its end, then the eMMC check with `--no-sync`.

- PASS: `PASS: a 666 MHz start`, 0 `BAD` lines in both comparisons, both tests clean, the eMMC check clean. The `allowed` lines go into the evidence.
- `read 666` fails, but SSH is back: the panel is on 333 MHz or on the vendor chain, and `OS_REG5` tells why. Stop and analyse, no second try. `14` means I2C or the voltage, `03`-`05` training; both need a new build.
- Way back after a clean eMMC check: `s1 $B`, `reboot` (vendor chain).
- A failed test or eMMC check: the FAIL rules, the table and the supervisor steps 1-4 of [E3](dram-666-open.md#stages), with every `obc-stage.sh` command under `--no-sync`, and **one change: wherever E3 says plug cycle, kill the guard instead** (`kill -KILL "$(pidof wallview-guard)"`, no `sync` before it, reset within about 30 s). In E3 a plug cycle leads to 333 MHz; here a plug cycle and `reboot` both train at 666 MHz again. A watchdog reset gives 333 MHz and, like the plug cycle, does not flush the page cache.

| What is seen | Next step | What starts |
|---|---|---|
| eMMC check clean | kill the guard | 333 MHz, the SPL's guard (`WTRY`), vendor copy 2 |
| a row of E3's table that allows a restart | its write and its check after the write, then kill the guard | what E3's row says, at 333 MHz |
| a row of E3's table without a restart | E3's supervisor steps, tell Jakub | nothing |
| the panel has not reset 150 s after the kill | nothing more, tell Jakub | nothing; a plug cycle would train at 666 MHz again |
| no SSH after 10 min | one plug cycle | `WTRY`: 666 MHz in the TPL, then the SPL's guard zeroes sector 64 at 666 MHz and vendor copy 2 starts. Marker still `TRIL`: the same 666 MHz start again |
| no SSH 10 min after that | stop, tell Jakub | nothing |

After the restart, and before any further write: on the open chain `dram-666.sh read 333` must pass; on the vendor chain `state` must show the header `zero` and copy 2 `valid`.

### P3: many power-on starts

Before each restart `sync`; after each start wait for `confirm_chain`, then `read 666` and log `OS_REG4`-`6`, the SoC temperature and how the panel was started.

1. **Armed, 10 starts** (`rearm $B` before each): 5 `reboot` and 5 plug cycles with 15 s, 15 s, 1 min, 10 min and 30 min off.
2. **Fallback by a hang, twice:** `rearm $B`, `sync`, kill the guard. `read 333` passes, `OS_REG5` still `02`. Then `rearm $B`, `reboot`, and `read 666` passes again.
3. `verify $B $F $N` clean, then `disarm`. From here no start writes the loader area.
4. **Fallback with the marker zero**, each from a confirmed 666 MHz start, after `sync`, with the smart plug at hand. `reboot -f` goes first: it is the PSCI reset after the kernel has shut the eMMC down, which so far has run only at 333 MHz ([the test before write 2](#the-psci-reset-of-tf-a)). After each: `read 333` passes, `CRU_GLB_RST_ST` and the time to SSH noted, then `reboot` and `read 666`.
   - `reboot -f`;
   - a supervisor restart: `wallview-boot reboot --force --health 0 test`;
   - a panic: `echo c > /proc/sysrq-trigger`;
   - `echo b > /proc/sysrq-trigger`;
   - an open try: `wallview-state tries --admin 1`, then `reboot`. U-Boot proper has to end this start, as it did in [P0](#p0-the-fallback-of-u-boot-proper-before-write-3), now after a power-on;
   - the same with a plug cycle instead of `reboot`.
   - a failed OTA trial, with both installs done by the coordinator. Nothing is installed at 666 MHz before P4, so install from the 333 MHz session of the case before, without its `reboot`. The image carries kernel patch `0011` and the matching initramfs but cannot pass its health check; the planned restart of the OTA starts it at 666 MHz. `OS_REG7` never reads above `0x57565403`, golden repairs, the good slot comes back at 333 MHz and sector 64 stays `idbloader`. Golden has marked the trial slot bad, so reinstall a good image into it from that same 333 MHz session and let it pass its trial: gate 5 must hold again before step 5.

   No SSH after 10 min: one plug cycle (off 15 s). With the marker zero it starts the open chain, at 666 MHz if the start before was confirmed. That is a FAIL of this case as well.

   A start that comes back at 666 MHz instead is a FAIL of the fallback: way back, no repeat.
5. **As in service, 10 starts** with the marker zero: 5 `reboot`, one of them right after 20 min of load, and 5 plug cycles, the last after a night off.
6. The eMMC check.

- PASS: 20 of 20 `read 666`, 9 of 9 `read 333`, each gate byte within ±2 of its median, `OS_REG4` the same after every plug cycle and the same after every `reboot`, eMMC check clean.
- FAIL: one start that does not pass. The panel has already fallen back; stop and analyse, no repeat.
- Way back: as P2. With the marker zero, a killed guard starts the open chain at 333 MHz, not vendor copy 2.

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
| hang, panic or forced restart at 666 MHz, in the SPL, U-Boot or Linux | SoC reset, or U-Boot proper sees the open try; armed: guard and vendor copy 2, marker zero: 333 MHz |
| 666 MHz runs, but is not wanted | to the vendor chain: `s1`, `reboot`, then `way-back`. To the open chain at 333 MHz: `s1`, `reboot`, `s2` with `7952d03a…`, `verify`, `reboot` (the guard zeroes sector 64, vendor chain), then `arm` with `7952d03a…` and `reboot`; that image trains at 333 MHz without a trial request. It is one more `idbloader.img` write. `s2` then `arm` without the restart between them stops, because `arm` needs sector 64 zero |
| three starts without a confirmation | guard, vendor copy 2 |
| this `idbloader.img` on the panel and `smatek` without the fallback, damaged or cut off | [the table of the pairs](open-boot-chain-boot-key-write.md#the-two-files-together-and-the-way-back-from-each-state) |

**Not recoverable without opening the panel:**
- The new TPL does not reach the SPL at 333 MHz (P1, R2).
- 666 MHz corrupts silently and a wrong block write hits copy 2 or the partition table while copy 1 cannot start. E3, E4 and the eMMC checks make that unlikely, not impossible.
- DRAM init fails four times in a row: download mode without a watchdog. A plug cycle helps if it was not permanent.

**Not proven by any stage:** the margin (no eye training, no oscilloscope), DRAM chip temperature, ageing, other panels, a room far colder than the test nights, and a brown-out that resets the SoC but leaves the RK809 running.

## 6. Merging with #295

Checked on 2026-12-10 with #295 at 39c3187c: all patches apply in number order (`0014` is #295's). `u-boot.itb` now differs in every combination, because `0016` changes its environment:

| Build | `u-boot.itb` | `idbloader.img` |
|---|---|---|
| this PR alone | `6d4e6c91c15b93e3197debef1a67ad79a9ee672023dd82172238c20a2eaa90e5` | `f600cb6e0cc99c8d1895e1257a206b19cec3867271f8b70a369bbb3d3cc97b90` |
| **with #295, the one to write** | `cbc9332a75665ce3411e6841dfdeb1bf11648b356a1b5c0e7f17421a998f9b32` | `6c9de3f4712a0edd65ab5d1b894d15310a3a14cf6110c7a74fdc0fb7a22564ec` |

Both `idbloader.img` hold the same TPL (`d7117295…`) and SPL (`dfa27d85…`) and differ in the two bytes of the unread size field.

**The `u-boot.itb` write waits for both PRs.** `obc-stage.sh` takes `cbc9332a…` in place of #295's `a8d8fe02…`, and `6c9de3f4…` in place of `f600cb6e…`. `s2` takes that `u-boot.itb` only if `smatek` holds it whole, so P1 cannot bring it in, and does not have to put the proven one back, which has neither the BOOT key nor the fallback.

**The pair is checked.** `s2` and `arm` refuse `6c9de3f4…` unless the `u-boot.itb` they are given is `cbc9332a…`. Both also compare that file with `smatek`, so the header of this `idbloader.img` can reach sector 64 only over a `smatek` that holds the fallback. `smatek`, `s1` and `way-back` stay open in every state, and `s2` with the older pair as well. `smatek` may put the proven file under the body of this `idbloader.img`: sector 64 is zero then, and `arm` refuses that pair.

The write itself is [its own plan](open-boot-chain-boot-key-write.md); its review has to look at `0016` as well.

The BOOT key uses `OS_REG0`, `8` and `9`, this PR `OS_REG4`-`6`.

## 7. Tests

| Test | What |
|---|---|
| `test-dram-666.sh` | the board code against a fake I2C0 and RK809: its answers follow Linux's `i2c-rk3x.c` and `rk8xx` drivers; every reset cause with every try counter, every register value with eight bus faults, every geometry bit, address, data and single-read faults. With a built tree also the I2C constants against U-Boot's header |
| `test-dram-fallback.sh` | the boot script of the built `u-boot.itb` in U-Boot's sandbox: which starts it ends, for every form of the try sector, and the loader's device tree |
| `test-boot.sh`, `test-init-ab.sh` | which restarts Linux sends to the RK809 |
| `check-dram-666.py` | the 666 MHz table against the vendor read-out, JEDEC and the PHY |
| `test-dram-panel.sh` | `dram-666.sh` against a fake panel, and the rule for the two DLL status registers; with a built tree also the register model, its comparison and the whole rule of P2 |
| `test-dram-fallback-gate.sh` | `dram-fallback-gate.sh` of P0 against a fake panel: every refusal, the order of its writes, the timeout, the signals, every pass value with a wrong one, and that its test variables are refused with the eMMC |
| `test-obc-stage.sh`, `test-obc-stage-mutants.sh` | the refused pairs, and both ways back from every state of this `idbloader.img` with each marker |
| `tpl-sram-check.py`, `idb-pin-check.py` | size, stack, and that CI's build is the pinned image |

## 8. Open

- The BootROM reading an eMMC that Linux has shut down (power-off notification or sleep) while its supply stays on. M3 and `sysrq b` never shut it down, an RK809 restart cuts the supply. If it fails, the panel waits in Maskrom for a plug cycle. The test before write 2 runs it first.
- Not run anywhere yet: the PSCI reset under TF-A v2.15 (the test before write 2, then P3), the shortened watchdog from U-Boot proper (P0, then P3), and whether the PSCI reset keeps the crash records in DRAM (P3, the panic).
- How long a hang inside the PSCI reset lasts: 18 min is calculated from the clock tree, the block below reads the rates.
- A panel on the vendor chain that was reached by an SoC reset with a stale `0x575654nn` in `OS_REG7` would make `/init` set `warm`. That is harmless there: its restarts then go through the PSCI reset of the vendor's BL31, which that chain always used.
- The RK809's OTP value for `vdd_log` (P2 reads it) and whether `reboot` restores it.
- Nothing reports a panel that stays at 333 MHz after an SoC reset. `dram-666.sh read` shows it; an entity or a log line would be a separate issue.
- The rescue loader `wallview-ramboot.bin` contains the same TPL, so a USB rescue after a power-on also tries 666 MHz first.

## 9. What the plan assumes about the panel

Every command of the `u-boot.itb` write and of P1 to P4 was checked against the kernel config, the busybox config and the sources, after the trial had to stop on a GPU governor that the panel's kernel does not have (#293). Result:
- Nothing in `obc-stage.sh` or `dram-666.sh` writes a governor or another sysfs setting. The tools both use (`dd` with `iflag=direct`, `od`, `devmem`, `cmp`, `sha256sum`, `cut`, `sed`, `mktemp`) ran on the panel in the trial, and so did `s2`, `arm`, `rearm`, `verify` and `state` [P]. New commands are only `smatek` and the two refusals, made of the same parts.
- `kill -KILL "$(pidof wallview-guard)"`, the watchdog reset after it and the wait for `confirm_chain` ran in E0 and E2 [P].
- `dram-fallback-gate.sh` uses the trial's checks and commands, which ran on the panel [P]. New in it are `wallview-state tries --admin 1` and `od`, both also used elsewhere, and the read of `/data/wallview/log/boots`.
- `wallview-state tries --admin 1`, `golden_sha256` in `wallview-state status` and `wallview-boot reboot --force --health 0 test` match the sources [S]; they have not run on the panel in this form.

Only the panel can answer the rest. This block is read-only and needs no lock. It runs once after the trial, before the run sheet is written, on the open chain at 333 MHz. The trial ends parked, so it belongs to the first open start after that, for example the one before the PSCI test:

```sh
uname -r
tr ' ' '\n' < /proc/cmdline | grep -E '^(panic|reboot|watchdog\.|dw_wdt\.|px30_dram_rate\.)'
cat /proc/sys/kernel/panic /proc/sys/kernel/sysrq
ls -l /sys/kernel/reboot/
cat /sys/kernel/reboot/mode
readlink -f "$(command -v reboot)"
cat /sys/block/mmcblk0/queue/write_cache
pidof wallview-guard
wallview-state status | grep -E 'tries|version|status|booted|golden'
for r in 0xff010210 0xff010214 0xff010218 0xff01021c 0xff010220 0xff010224 0xff2b00b4 0xff1e0000 0xff1e0004; do echo "$r $(devmem "$r" 32)"; done
grep -wE 'gpll|cpll|dpll|aclk_bus_src|pclk_bus_pre|pclk_wdt_ns' /sys/kernel/debug/clk/clk_summary
```

| Line | The plan expects | Otherwise |
|---|---|---|
| `panic` | 5 | a panic does not restart by itself: the panic case of P3 waits for the watchdog |
| `reboot=` | no such line | it would set the restart mode before `/init` does: gate 5 and the PSCI test need another check |
| `sysrq` | 1 | the `sysrq` cases of P3 need it set first |
| `/sys/kernel/reboot/mode` | exists; `cold` before an image with `0011` and its initramfs, `warm` after it on the open chain | gate 5 and the PSCI test need another check |
| `reboot` | busybox | `reboot -f` may not mean the forced restart |
| `write_cache` | `write back` | nothing to change, the flush of `obc-stage.sh` is then not needed |
| `wallview-guard` | exactly one PID | the kill of P1 to P3 needs each one |
| `golden_sha256` | present | gate 5 needs another way to know golden's image |
| `OS_REG4`-`9`, `CRU_GLB_RST_ST` | 0 in `OS_REG4`-`7`, bits 5:0 zero after a `reboot` | find out who writes them |
| `0xff1e0000`, `0xff1e0004`, `gpll`, `pclk_wdt_ns` | `0x9` (on, reset mode), low four bits `0xf` (the longest timeout), 1200 MHz and 100 MHz | the 18 min are calculated again |

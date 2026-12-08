# DRAM at 666 MHz with an open boot chain

Research for #133 (2026-12-04); the closed-panel plan and build of 2026-12-08 are in the last sections. The question: with the full open chain (mainline TPL → SPL → TF-A → U-Boot), can the PX30 DRAM run at 666 MHz as it does today, or how close can it get? Today 666 MHz comes from the vendor BL31 through kernel patch `0005` ([WallView OS](wallview-os.md#dram-rate), [performance](performance.md#dram-at-666-mhz-2026-11-27)). No panel state was changed for this research. The only panel access was read-only register reads over SSH.

## Short answer

Probably yes, with no closed code left, but nothing has been tested yet. The open TPL could train the DRAM directly at 666 MHz:
- Mainline U-Boot's PX30 DRAM driver shares its controller and PHY code with the RK3328 (`sdram_pctl_px30.c`, `sdram_phy_px30.c`), and the RK3328 TPL already trains at 800 MHz in mainline.
- What the PX30 lacks is a timing table above 333 MHz. That table can be built from the controller registers that the vendor BL31 programmed on this panel, read back while it runs at 666 MHz. The exception is the power-up timing `INIT0`, which the vendor only ever used at 333 MHz and which is too short at 666 MHz; `INIT1` and `INIT5` were checked and hold at 666 MHz.

The open TPL would train once at boot and never change rate. That is what WallView does today anyway, since patch `0005` switches once and never lowers the rate.

Mainline trains only the read gate. It does no write leveling and no read or write eye training, so the margin at 666 MHz rests on the static vendor de-skew table. The vendor BL31 uses the same table.

Two things were unknown and could only be tested on a desk unit:
- the `vdd_log` voltage the RK809 gives at power-up. The vendor ran 666 MHz on this panel only at 1.1 V or more (its `vdd_logic` minimum), so the TPL must set at least 1.1 V before training;
- the margin of a TPL-trained 666 MHz under stress and heat.

**Recommendation:** option A below (open TPL at 666 MHz with a 333 MHz fallback). Keep option B (open TPL at 333 MHz plus the vendor BL31) as the comparison and the fallback if A fails its stress tests. Since there is no desk unit, option A is built as a one-shot trial on the closed panel ([plan](#plan-for-option-a-on-the-closed-panel-2026-12-08)): a 666 MHz start only when Linux asks for it, after a watchdog reset that keeps Linux's `vdd_log`, and 333 MHz on every other start.

## What the board has

Read on the development panel (2026-12-04, kernel running at 666 MHz, read-only):

| Item | Value | Source |
|---|---|---|
| DRAM | DDR3, one channel, 32-bit bus, 2 ranks, x16 dies, 15 row / 10 column / 8 bank bits, 2 GiB | PMUGRF `os_reg2` = `0x00006AA1`, `os_reg3` = `0x20000001` (the encoding of `sdram_org_config`) |
| DPLL | 1332 MHz, `clk_ddrphy1x` 333 MHz (Inno PHY: DPLL = 2 × DRAM clock, DFI 1:2) | `clk_summary` |
| `vdd_log` | 1.125 V (our DT: 1.1–1.35 V) | `regulator_summary` |
| Vendor 666 MHz OPP | 1.05 V (`opp-microvolt-L0`), 1.0/0.975/0.95 V for better PVTM bins. The `vdd_logic` regulator's minimum of 1.1 V overrides all of them, so the vendor never ran 666 MHz below 1.1 V. 786 MHz is in the table but disabled (`status` of the OPP) | vendor DT |
| Vendor BL31 | TF-A `v1.3(debug):1b8f3f9`, Rockchip fork with `ddr_set_rate_handler` and `fiq_dfs` | strings of the panel's `trust` |

## What the open sources have

- **U-Boot (master of 2026-12-04, same as v2026.10 for these files):**
  - PX30 has only `sdram-px30-{ddr3,ddr4,lpddr2,lpddr3}-detect-333.inc`, one DRAM type per build (the SRAM holds only one).
  - `rkclk_set_dpll` handles 1332 MHz (postdiv 2, fbdiv 111, VCO 2664 MHz, exact).
  - `sdram_phy_px30.c` turns the DLL bypass off above 400 MHz and sets the DQS DLL for ≤ 801 MHz. Those are exactly the values the vendor left at 666 MHz (PHY `0xa4` = 0, `0x28` = 2).
  - RK3328 uses the same `sdram_pctl_px30.c` and `sdram_phy_px30.c` (`drivers/ram/rockchip/Makefile`):
    - `rk3328-sdram-lpddr3-1600.dtsi` (rock64) and `rk3328-sdram-ddr4-1600.dtsi` (roc-cc) train at 800 MHz.
    - The `*-666.dtsi` files are misnamed: their `ddr_freq` field is 333.
    - Simon South's 2019 ROCK64 series fixed the frequency units in that shared PHY code: https://lore.kernel.org/all/cover.1570376078.git.simon@simonsouth.net/T/
  - RV1126 has DDR3 tables at 664 MHz (`sdram-rv1126-ddr3-detect-664.inc`) for the same controller (uMCTL2) with a different PHY. They are a cross-check for controller timings, not for the PHY.
- **Rockchip's vendor U-Boot (`next-dev`):** the PX30 likewise has only 333 MHz tables and no frequency change. `rockchip_dmc.c` and `dmc_fsp.c` only hand timings to BL31.
- **TF-A (master of 2026-11-26):** `plat/rockchip/px30` has no DRAM code. The only open Rockchip DRAM frequency code is RK3399's (`plat/rockchip/rk3399/drivers/dram`, Denali controller, M0 coprocessor), which does not fit the PX30. RV1126B's `dmc` is suspend only.
- **rkbin:**
  - Only `px30_ddr_333MHz_v2.12.bin` and `px30_bl31_v1.37.elf`. The v1.37 notes: "Fix DDR frequency scaling issues ... occasionally causes kernel panic".
  - `ddrbin_tool` marks the PX30 as not frequency-configurable (`tools/ddrbin_tool_user_guide.txt`).
- **Others:**
  - ROCKNIX (RK3326) reaches 666 MHz the same way we do: rkbin DDR blob and BL31 v1.37, plus kernel patches `036-px30-dmc-devfreq` and `037-px30-dmc-pass-dram-settings-to-bl31`. The latter notes that an empty share page leaves BL31 on the loader's 333 MHz setup and "corrupts memory at 666 MHz on some boards"; patch `0005` fills it.
  - No open PX30/RK3326 TPL above 333 MHz and no mainline Linux PX30 DMC driver were found (U-Boot and kernel lists searched by web search; barebox and coreboot not searched).

## The vendor's 666 MHz register set

Read from the uMCTL2 (`0xff600000`), the memory scheduler (`0xff530000`) and the PHY (`0xff2a0000`) while the panel ran at 666 MHz. These are the values an open 666 MHz table starts from. The right column is mainline's DDR3 333 MHz table.

| Register | Vendor 666 MHz | Mainline 333 MHz | Meaning |
|---|---|---|---|
| MSTR | `0x83040001` | `0x43041001` | DDR3, BL8. The `.inc` keeps the half-bus template: after detection, `pctl_remodify_sdram_params` rewrites die width (31:30), ranks (25:24) and bus width (13:12), which gives exactly the vendor value for this board |
| RFSHTMG | `0x00510057` | `0x0028003b` | tREFI, tRFC |
| INIT0 | `0x00020053` | `0x00020053` | `pre_cke_x1024` = 83: about 510 µs at 333 MHz, but only about 255 µs at 666 MHz, below the 500 µs DDR3 needs. Recompute it for 666 MHz. `INIT1` and `INIT5` are equal on both sides and hold at 666 MHz (reset held about 6 µs; `dev_zqinit` 576 clocks ≥ 512) |
| INIT3 | `0x0B600040` | `0x03200000` | MR0 CL 10, WR 10; MR1 40 Ω drive, RTT_NOM 120 Ω |
| INIT4 | `0x00100000` | `0x00000000` | MR2 CWL 7 |
| DRAMTMG0–5, 8 | `0x0A11160C` `0x00080212` `0x04050508` `0x00202006` `0x05020306` `0x04040302` `0x11031104` | `0x07090b06` `0x00050209` `0x03030407` `0x00202006` `0x03020204` `0x03030202` `0x00000903` | core timings |
| ZQCTL0 | `0x80800020` | `0x00800020` | in effect the same: `pctl_cfg` sets bit 31 (`dis_auto_zq`) itself |
| DFITMG0 | `0x07030002` | `0x07010001` | PHY write latency and read enable |
| ODTCFG / ODTMAP | `0x0600060C` / `0x00000201` | `0x06000604` / `0x00000201` | `rd_odt_delay` 3 vs 1 (follows CL − CWL); the DRAM's ODT itself is `RTT_NOM` in `INIT3` |
| MSCH ddrtiminga0, b0, c0, devtodev0 | `0x80120E12` `0x11020802` `0x2` `0x1111` | `0x290b0609` `0x08020401` `0x2` `0x1111` | NoC timings |
| MSCH ddrmode, ddr4timing, agingx0 | `0x4c` `0x0` `0x7` | `0x0c` `0x222` `0xff` | `ddrmode` differs in `mwrsize`, which depends on bus width and which mainline never adjusts |
| PHY `0x0a`/`0x0c` | `0x0a` / `0x07` | `0x06` / `0x05` | CL / CWL in the PHY |
| PHY drive and ODT (`0x11`, `0x16`, `0x18`, per byte `0x20`/`0x21`) | `0x15`, `0x12`, `0x12`, `0x15`/`0x02` | same (`sdram_phy_set_ds_odt`) | 34 Ω CA/DQ, 45 Ω CK, 225 Ω ODT |
| PHY de-skew `0x70`–`0x9b`, `0xb0`–`0xeb` | the vendor DT `ddr_timing` table (as in patch `0005`) | `sdram-px30-ddr_skew.inc` (different) | |
| PHY gate training result `0xfb`–`0xfe` | `0x33` `0x34` `0x34` `0x34` | trained at boot | of whichever rank was trained last; compare per rank on the desk unit |

The PHY drive strengths and ODT that mainline already uses for DDR3 are the vendor's values at 666 MHz. The controller and NoC timings, the mode registers and the de-skew table differ. These registers are equal on both sides or differ only in form: `RANKCTL` (`0x12F` vs `0x000f012f`), `INIT2`, `DFILPCFG0`, `DFIUPD0` and `SCHED`. `PCTRL_0` was not read. The full read-out is not committed; it can be repeated with `busybox devmem` reads of the ranges above.

## Options

| | A. Open TPL trained at 666 MHz | B. Open TPL at 333 MHz + vendor BL31 | C. Open TPL at 333 MHz + open frequency change later | D. Stay as today |
|---|---|---|---|---|
| Stays closed | nothing (BootROM, Wi-Fi/BT firmware as always) | BL31 (`px30_bl31_v1.37.elf` or the panel's own) | nothing | DDR blob, miniloader, BL31, vendor U-Boot |
| Work | 3–5 days: 666 table, `vdd_log` write in TPL, 333 MHz fallback, build in CI | about a day beyond #133 | weeks: self-refresh, DPLL and timing change from SRAM in TF-A or U-Boot, display sync; no PX30 reference code | none |
| Upstream | likely acceptable (a new `.inc` and a Kconfig choice) | n/a | TF-A port unlikely to be accepted without Rockchip | n/a |
| Patch `0005` | not needed; with open TF-A its SiP calls fail and it stops cleanly (to be checked) | kept | replaced | kept |
| Main risk | marginal training (gate training only, static de-skew): silent corruption under heat or load | BL31 compatibility with a mainline TPL and SPL handoff unknown (ROCKNIX uses mainline SPL with the rkbin DDR blob, not mainline TPL) | large new code in the most fragile place | none new |

**Why not C:** a frequency change while DRAM is in use is the hard part: code in SRAM, self-refresh, DPLL change, retiming and retraining, the display and other masters held off. The vendor does it in a closed BL31, and the only open equivalent (RK3399) is for another controller. Since WallView never changes the rate after boot, training once at the final rate (A) gets the same result with none of that.

**Porting from a related SoC** is part of A, not a separate option:
- RK3328's shared code runs the PHY above 400 MHz with the DLL bypass off.
- It does not prove the PX30's exact path. The code branches on `CONFIG_ROCKCHIP_RK3328`: the DQS DLL threshold is 680 vs 801 MHz, and only the PX30 clears the CS-select bits (`0x30`) of PHY register 2 in gate training. RK3328 at 800 MHz uses DQS DLL mode 1. The PX30 at 666 MHz uses mode 2, which no mainline board runs above 400 MHz. The vendor's PHY at 666 MHz is in mode 2 too (PHY `0x28` = 2).
- RV1126's 664 MHz DDR3 table cross-checks the controller timings.

## Plan for option A on the closed panel (2026-12-08)

There is no desk unit ([incident](incident-2026-11-11-recovery-boot.md)) and the development panel stays closed, so there is no USB, Maskrom or UART ([no USB](open-boot-chain-no-usb.md)). The desk-unit plan of 2026-12-04 (RAM boot, 50 cold boots, a 1.05 V margin probe) is dropped. This plan replaces it with a **one-shot trial**: the open TPL trains at 666 MHz only on the one start that Linux asked for, and every other start trains at 333 MHz exactly as the S2-S5 chain does. A failed trial falls back by a reset into the 333 MHz path that S2-S5 proved, never by a second DRAM init within the same start.

It runs after S2-S5 ([open boot chain write](open-boot-chain-write.md), S2-S5 PASS on 2026-12-08, end state B4: vendor chain from copy 2, sector 64 zero).

### What is built (PR for #133)

| Patch | What it does |
|---|---|
| `0011` | `sdram_px30.c` compiles out the DDR4, LPDDR2 and LPDDR3 branches when the TPL is built for DDR3 (`px30_dram_is()`). Saves 1293 bytes; without it the TPL does not fit. |
| `0012` | `sdram-px30-ddr3-detect-666.inc` (the 333 MHz table with the vendor's rate-dependent values above and `INIT0` recomputed), `sdram-px30-ddr3-666-skew.inc` (the vendor de-skew, the same 103 values as kernel patch `0005`), Kconfig `TPL_RAM_PX30_DDR3_666`, and a weak hook `px30_sdram_use_666()` in `get_default_sdram_config()`. |
| `0013` | The board's trial policy (`dram_trial.c`) and a weak `tpl_board_dram_check()` after `sdram_init()` in the PX30 TPL. |

`INIT0` at 666 MHz: `pre_cke_x1024` = `0xa6` (166 × 1024 cycles of the 333 MHz DFI clock = 510 µs, DDR3 needs 500 µs), `post_cke_x1024` = 2 (6.15 µs, more than tXPR). `INIT1` and `INIT5` keep their values (checked above). Everything else rate-dependent is the vendor's read-out taken verbatim; uMCTL2 in 1:2 mode does not round up, so no field is re-derived.

**The trial.** The TPL's counter (`OS_REG7`, patch `0003`) has already counted the start when `get_default_sdram_config()` asks the hook. The hook reads PMUGRF `OS_REG4` (`0xff010210`), clears it if it is not zero, and attempts 666 MHz only if all three hold: `OS_REG4` was `0x57563636` (`WV66`), the counter reads 1 (the previous start was confirmed or not ours), and `CRU_GLB_RST_ST` bits 5:0 show a warm reset (a watchdog or soft reset; an RK809 restart or a power-on leaves them zero). It records the outcome in `OS_REG5` (`0xff010214`) as `0x57444dss`:

| `ss` | Meaning | What the TPL does next |
|---|---|---|
| `01` | attempt started, no result | (the start hung or crashed before the check: the watchdog resets, see below) |
| `02` | trained at 666 MHz, geometry as at 333 MHz (`OS_REG2` `0x10006AA1`, `OS_REG3` `0x20000001`) | boots on at 666 MHz |
| `03` | `sdram_init()` failed at 666 MHz | download mode, the watchdog resets |
| `04` | trained, but another geometry | download mode, the watchdog resets |
| `11` | `OS_REG4` held another value | 333 MHz |
| `12` | counter not 1 | 333 MHz |
| `13` | no warm reset | 333 MHz |

With `OS_REG4` zero the TPL writes nothing and runs the 333 MHz path unchanged; `tpl_board_dram_check()` then returns the result of `sdram_init()` without touching a register. The TPL watchdog (`0004`) is armed before DRAM init on starts 1-3, so on a trial start (always start 1) a hang anywhere from training to Linux's `wallview-guard` is reset after one watchdog window (about 21.5 s). The next start is start 2: no request (it was cleared), so 333 MHz, and then whatever the marker says, as in S2-S5. A `panic` or `reboot` at 666 MHz is an RK809 restart: `OS_REG4` and the counter are cleared, so 333 MHz.

**Build** (Lima VM, v2026.10 with `0001`-`0013`, the same tree as the pinned S2-S5 images):

| File | SHA-256 | Note |
|---|---|---|
| `idbloader.img` | `21fbfff9af686ae4592e52925527b5b5526f02803df0aad124496d630142e097` | 104448 bytes, 204 sectors, as the pinned image |
| `tpl/u-boot-tpl.bin` | `b8dd21a4e9a534085b4b5ae3a8c468c44d02383cdc99ae5ebf1d85d06b13709d` | 9807 bytes of 10240 (the pinned TPL: 9860) |
| `u-boot.itb`, `u-boot.bin`, `spl/u-boot-spl.bin` | equal to the pins in [open boot chain write](open-boot-chain-write.md) | |

Against the pinned `idbloader.img` (`6c00ce4e…`) only sectors 4-23 (the TPL) and sector 185 differ. Sector 185 holds the binman symbol `_binman_u_boot_spl_any_prop_image_pos` at `0x14308` (`0x26cc` → `0x2697`), which no SPL instruction reads: the SPL's `spl_get_image_pos` reads only the magic (`0x142f8`) and `u_boot_any`'s `image_pos` (`0x14318`). The default build of this branch is the 666-capable image; the pinned 333 MHz image stays reproducible from `ce8e84d4` and is the way-back image below.

**Host and CI tests** (`.github/workflows/bootloader.yml`):
- `tools/obc/test-dram-trial.sh` compiles `boot_guard.c` and `dram_trial.c` from the patches against fake registers and checks every request value class, every counter value 0-255 and all `CRU_GLB_RST_ST` patterns: the decision, that the request is cleared exactly when it was set, that `OS_REG5` is written only for a request, that a second call refuses, the init and geometry failures (every single bit flip of `OS_REG2`/`OS_REG3`) and the constants (222932 checks).
- `tools/obc/check-dram-666.py` parses the added `.inc` files from `0012` and checks: the rate-dependent values equal the vendor read-out and the rest the mainline 333 MHz table; `INIT0` 500-520 µs and `post_cke`; the mode registers (CL = PHY CL = 10, CWL = PHY CWL = 7, tAA, tWR, RTT_NOM, drive); `rd_odt_delay` = CL − CWL; tREFI ≤ 7.8 µs and tRFC ≥ 260 ns; tRAS, tFAW, tRC, tRP, tRRD and tRCD against JEDEC DDR3-1333 within 1 nCK; the de-skew equal to kernel patch `0005`.
- The CI build checks that the TPL has `px30_sdram_use_666`, `tpl_board_dram_check` and `sdram_configs_666`, that neither the SPL nor U-Boot proper has them, and that the TPL is at most 10240 bytes.

### The unknowns without a desk unit

| Unknown | How it is settled | Residual risk |
|---|---|---|
| `vdd_log` ≥ 1.1 V before training | Not by the TPL. A trial start always follows a watchdog reset, which resets the SoC but not the RK809 ([P]: `BUCK4_CMIN` bits survive it, S2), so BUCK1 keeps the voltage Linux set. Before the trigger Linux pins the GPU devfreq to its highest OPP and checks `vdd_log` ≥ 1100000 µV and RK809 register `0xbb` (BUCK1 `ON_VSEL`, 0.5 V + 12.5 mV × value) ≥ `0x30`. | [A] that a watchdog reset leaves BUCK1's `ON_VSEL` as it is (the RK809 is not reset, but no register of BUCK1 has been read across one). Phase 2 needs the TPL to set it, see below. |
| `INIT0` at 666 MHz | Recomputed (`0xa6`, 510 µs), checked on the host. | None known; DDR3 needs at least 500 µs. |
| Margin under stress and heat | Only in situ: E2b-E4 below, on single 666 MHz starts. | Seasonal heat beyond the test's; silent corruption during a trial start. No 1.05 V probe. |
| How the 333 MHz fallback is detected and taken | Taken by the reset: a failed or hung 666 MHz start ends in a watchdog reset (start 2, no request, 333 MHz). Detected afterwards from `OS_REG5` (`01`, `03` or `04` stays: start 2 writes nothing), the `boot chain confirmed: OS_REG7 was 0x575654nn` line (`nn` 02 or more) and the DPLL rate in `clk_summary`. | Download mode with the watchdog running is from the code, not measured ([open boot chain write](open-boot-chain-write.md), rescue timing). If the BootROM stopped it, the plug cycle recovers: it clears the request. |
| How the guard catches a failed 666 MHz start | Unchanged guard (`0003`, `0004`, `0008`): the trial uses start 1 of the counter; a start that hangs counts up as in S4/S5, the guard by count takes vendor copy 2 after 3, the marker stays as the stage sets it. | As for S2-S5 (R1, R2, R4); the trial adds no new path to the guard. |

### Stages

Files and conventions as in the S2-S5 run sheet (`/tmp/obc` with `obc-stage.sh`, the backup and its SHA-256, the sysrq guard for planned `reboot`s, `ssh -o IPQoS=none`, evidence to `local/`). `obc-stage.sh` takes the new image by `OBC_IDB_PIN=21fbfff9af686ae4592e52925527b5b5526f02803df0aad124496d630142e097` in the environment of its `s2`, `arm` and `verify` calls; the script itself is unchanged. Each stage is under the panel lock with its own #7 `Start` and `Done`. During every start at 666 MHz: no `obc-stage.sh --write`, no OTA install, no `wallview-boot promote`, no Home Assistant update of the panel; `sync` before the trigger.

**Gates (all before E1):** Jakub's sentence below; a `risk-reviewer` (Fable 5.2) GO with the parallel Neon review on this plan and the PR's patches; the PR's CI green and its `idbloader.img` equal to `21fbfff9…`; the coordinator's run GO; start state B4 (from any other state, E1 of the S2-S5 sheet first, which parks to B4).

**The trigger** (E2a, E2b, E3, E4), on the open chain at 333 MHz after a confirmed start (`OS_REG7` `0x00000000`):
1. GPU devfreq `governor` to `performance`; `vdd_log` `microvolts` ≥ `1100000` and RK809 `0xbb` ≥ `0x30` in `/sys/kernel/debug/regmap/0-0020/registers`; otherwise stop.
2. `devmem 0xff010214 32 0`, then `devmem 0xff010210 32 0x57563636`; both read back.
3. `sync`; uptime ≥ 120 s; `kill -KILL` of the one `wallview-guard` by its PID. The watchdog resets within its window.

**E0 — `OS_REG4`/`OS_REG5` across the resets (vendor chain, B4; about 15 min).** `devmem 0xff010210 32 0x5756aa55`, `devmem 0xff010214 32 0x57444dff`, then the guard kill (no request value, so no TPL of ours could act on it; at B4 the BootROM runs vendor copy 2). PASS: both values read back unchanged after the watchdog reset, then both `0` after one `reboot` (an RK809 restart). That proves that the vendor chain leaves them, that a watchdog reset keeps them and that a restart clears them. Not PASS: either value changed after the watchdog reset: stop, report (the trial's result register needs another `os_reg`, a new build and review). Risk: two vendor-chain starts, as in S4/S5; no write to the eMMC.

**E1a — the new TPL, guard first (as S2; about 30 min).** `s2` with the new image, `verify`, `reboot`. PASS: S2's PASS list (header zero, copy 2 valid, marker zero, `OS_REG7` `0x57564702`, `CRU_GLB_RST_ST` bit 3, `BUCK4_CMIN` `04`, `332 MHz -> 666 MHz`), plus `OS_REG5` `0`. It proves that the new TPL's 333 MHz path trains and hands over to the SPL. Not PASS and way back: as S2 (E1 park, E2 way back of the S2-S5 sheet). Risk: **R2 again for the new TPL code.** A deterministic stop of the new TPL before the SPL's guard decision loses the panel until it is opened. It is smaller than S2's R2: the 333 MHz path ran 9 starts in S2-S5, and the new code on it is compile-time pruning (`0011`) and two hooks that read one register and return. But no test without USB can prove it first.

**E1b — first open start with the new TPL (as S3; about 55 min).** `arm` with the new image, `reboot`. PASS: S3's PASS list and its DRAM checks (`OS_REG2` `0x10006AA1`, `OS_REG3` `0x20000001`, `MemTotal` 1994872 kB, memtester 1200 MB for 30 min with the kiosk stopped, 0 failures), plus `OS_REG4` and `OS_REG5` `0`. Not PASS: as S3 (E1 at once). Risk: as S3.

**E2a — training only (about 15 min).** From E1b with the marker `WTRY` (no `rearm`): the trigger. The TPL trains at 666 MHz, the SPL sees `WTRY` and takes vendor copy 2 by the guard, so nothing after the SPL runs on the trial's DRAM. PASS: vendor chain, header zero, `OS_REG7` `0x57564702`, `OS_REG4` `0`, `OS_REG5` `0x57444d02`. Not PASS but safe: `OS_REG5` `03` or `04` (training failed; the start was reset and ran at 333 MHz) or `01` (a hang; reset): stop, report, the panel is at B4 with the new body. Risk: the SPL's one write (sector 64 to zero) runs from the 666 MHz-trained DRAM. A failure reaches the counter and the guard as in S4/S5.

**E2b — one open start at 666 MHz (about 70 min).** `arm` with the new image and `reboot` (one confirmed open start at 333 MHz), `rearm` (marker `TRIL`), the trigger. PASS, all of these:
- `OS_REG5` `0x57444d02` and `OS_REG4` `0`;
- `boot chain confirmed: OS_REG7 was 0x57565401, now 0`;
- `clk_summary` `dpll` 1332 MHz;
- `MemTotal` 1994872 kB;
- the PHY gate results (`devmem 0xff2a03ec`-`0xff2a03f8`) recorded, against the vendor's `0x33`/`0x34`;
- the 200 MB hash test of 2026-11-27 ([performance](performance.md#dram-at-666-mhz-2026-11-27)) and memtester 1200 MB for 30 min with the kiosk stopped, both clean;
- the same slot `good`, `tries=0`.

Then `reboot`: an RK809 restart, so 333 MHz; the marker is `WTRY`, so the guard takes vendor copy 2 (B4). Not PASS: any memtester or hash failure, or `OS_REG5` other than `02`: `reboot` at once (it trains at 333 MHz), no writes before it, stop, report. Risk: Linux runs about an hour on DRAM trained by the mainline TPL at 666 MHz. Silent corruption is possible on `/data` and in what the kiosk writes. The boot areas are not written during that start.

**E3 — soak (one 666 MHz start, about 14 h, at a time the coordinator reserves).** As E2b, then 2 h warm (memtester 1200 MB, four busy loops and the kiosk; the SoC temperature from `/sys/class/thermal` logged every minute, up to the vendor's thermal limit) and 12 h of normal kiosk service, then the hash test again. PASS: no failure, no reset (the same `boot_id`), `OS_REG5` still `02`. Exit as E2b. Risk: as E2b for 14 h.

**E4 — repeated trials (10 starts, about 3 h).** Ten times: `arm` and `reboot` if the header is zero, `rearm`, the trigger, a 5-minute memtester and the gate results. Three of them right after E3's warm block. PASS: 10 of 10 `0x57444d02`, the gate results within ±2 of their median per byte, no failures. Any failed training: stop, report (the margin is not enough for phase 2). Risk: as E2b, ten short times.

**Way back:**
- From a 666 MHz start: `reboot` or the plug cycle (`switch.zasuvka`). Both clear the request and the counter, so the next start is at 333 MHz.
- From the new TPL in copy 1: E1 park (`s1`: sector 64 to zero, then the vendor chain from copy 2) or E2 way back (copy 1 from the backup) of the S2-S5 sheet. Or, from park, `s2`/`arm` with the pinned 333 MHz image (`6c00ce4e…`, the default pin of `obc-stage.sh`).
- From a deterministic stop of the new TPL in E1a: none without opening the panel (R2).

**Stopping points:** B4 after E0, after E1a, after E2a and after every E2b/E4 start's `reboot` (vendor chain, sector 64 zero). E1b and the starts between `arm` and the trigger are not stopping points: park first.

### What Jakub decides

One sentence: "I accept that writing the 666 MHz-capable TPL to copy 1 (E1a) repeats the R2 risk of S2 for the new TPL code: if it stops on this board before the SPL's guard, the panel is lost until it is opened. I accept that the trial starts (E2b-E4) run Linux on DRAM trained by the mainline TPL at 666 MHz, which can silently corrupt data on `/data`. Run E0-E4."

### Not in this plan: 666 MHz in service (phase 2)

Every start at 666 MHz needs these, each with its own review after E4:
- the TPL reads and raises RK809 BUCK1 over I2C0 before training, since after a power-on the voltage is the RK809's OTP default, not Linux's;
- the power-up value of that register logged once;
- a fallback within the same start, or the reset fallback above made the policy for every start.

Until then the open chain runs at 333 MHz, and only trial starts run at 666 MHz.

786 MHz is out of scope. The vendor disabled it, so it would be overclocking beyond what was tested, which needs `risk-reviewer` and Jakub's decision.

## Open questions

- RK809 BUCK1 at power-up (phase 2).
- Does `px30_bl31_v1.37.elf` accept `DRAM_INIT` after a mainline TPL (option B only)?
- Answered 2026-12-08 (S3): patch `0005` stops cleanly with open TF-A (`px30-dram-rate: firmware without DRAM rate support`).
- Answered 2026-12-08: the 666 MHz table fits the TPL with `0011` (9807 of 10240 bytes).

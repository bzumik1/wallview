# DRAM at 666 MHz with an open boot chain

Research for #133 (2026-12-04); the closed-panel plan and build of 2026-12-08 are in the last sections. The question: with the full open chain (mainline TPL → SPL → TF-A → U-Boot), can the PX30 DRAM run at 666 MHz as it does today, or how close can it get? Today 666 MHz comes from the vendor BL31 through kernel patch `0005` ([WallView OS](wallview-os.md#dram-rate), [performance](performance.md#dram-at-666-mhz-2026-11-27)). No panel state was changed for this research. The only panel access was read-only register reads over SSH.

## Short answer

Yes, with no closed code left: the open TPL has trained the DRAM at 666 MHz on this panel 13 times, and Linux has run on it ([results](#results-2026-12-10)), the second time for 15 h with a 12 h soak. The assessment of 2026-12-04, before any test, was:
- Mainline U-Boot's PX30 DRAM driver shares its controller and PHY code with the RK3328 (`sdram_pctl_px30.c`, `sdram_phy_px30.c`), and the RK3328 TPL already trains at 800 MHz in mainline.
- What the PX30 lacks is a timing table above 333 MHz. That table can be built from the controller registers that the vendor BL31 programmed on this panel, read back while it runs at 666 MHz. The exception is the power-up timing `INIT0`, which the vendor only ever used at 333 MHz and which is too short at 666 MHz; `INIT1` and `INIT5` were checked and hold at 666 MHz, `INIT1` only for a warm reset.

The open TPL would train once at boot and never change rate. That is what WallView does today anyway, since patch `0005` switches once and never lowers the rate.

Mainline trains only the read gate. It does no write leveling and no read or write eye training, so the margin at 666 MHz rests on the static vendor de-skew table. The vendor BL31 uses the same table.

Two things were unknown and could only be tested on a desk unit:
- the `vdd_log` voltage the RK809 gives at power-up. The vendor ran 666 MHz on this panel only at 1.1 V or more (its `vdd_logic` minimum), so the TPL must set at least 1.1 V before training;
- the margin of a TPL-trained 666 MHz under stress and heat.

**Recommendation:** option A below (open TPL at 666 MHz with a 333 MHz fallback). Keep option B (open TPL at 333 MHz plus the vendor BL31) as the comparison and the fallback if A fails its stress tests. Since there is no desk unit, option A is built as a one-shot trial on the closed panel ([plan](#plan-for-option-a-on-the-closed-panel-2026-12-08)): a 666 MHz start only when Linux asks for it, after a watchdog reset that should keep Linux's `vdd_log`, and 333 MHz on every other start.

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
| INIT0 | `0x00020053` | `0x00020053` | `pre_cke_x1024` = 83: about 510 µs at 333 MHz, but only about 255 µs at 666 MHz, below the 500 µs DDR3 needs. Recompute it for 666 MHz. `INIT1` and `INIT5` are equal on both sides. `INIT5` holds at 666 MHz (`dev_zqinit` 576 clocks ≥ 512). `INIT1` holds `RESET#` for 6.15 µs at 666 MHz: enough for a warm reset, which every trial is (DDR3 needs 100 ns), but not for a power-up (200 µs), see phase 2 |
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

**Results: [E0 to E4 passed, 2026-12-10 and 11](#results-2026-12-10). The trial is over.**

There is no desk unit ([incident](incident-2026-11-11-recovery-boot.md)) and the development panel stays closed, so there is no USB, Maskrom or UART ([no USB](open-boot-chain-no-usb.md)). The desk-unit plan of 2026-12-04 (RAM boot, 50 cold boots, a 1.05 V margin probe) is dropped. This plan replaces it with a **one-shot trial**: the open TPL trains at 666 MHz only on the one start that Linux asked for, and every other start trains at 333 MHz exactly as the S2-S5 chain does. A failed trial falls back by a reset into the 333 MHz path that S2-S5 proved, never by a second DRAM init within the same start.

It runs after S2-S5 ([open boot chain write](open-boot-chain-write.md), S2-S5 PASS on 2026-12-08, end state B4: vendor chain from copy 2, sector 64 zero).

### What is built (PR #293)

| Patch | What it does |
|---|---|
| `0011` | `sdram_px30.c` compiles out the DDR4, LPDDR2 and LPDDR3 branches when the TPL is built for DDR3 (`px30_dram_is()`). Saves 1293 bytes. |
| `0012` | `sdram-px30-ddr3-detect-666.inc` (the 333 MHz table with the vendor's rate-dependent values above `INIT0` recomputed and no automatic self-refresh above 400 MHz), `sdram-px30-ddr3-666-skew.inc` (the vendor de-skew, the same 103 values as kernel patch `0005`), Kconfig `TPL_RAM_PX30_DDR3_666`, and a weak hook `px30_sdram_use_666()` in `get_default_sdram_config()`. |
| `0013` | The board's trial policy (`dram_trial.c`) and a weak `tpl_board_dram_check()` after `sdram_init()` in the PX30 TPL. |

`INIT0` at 666 MHz: `pre_cke_x1024` = `0xa6` (166 × 1024 cycles of the 333 MHz DFI clock = 510 µs, DDR3 needs 500 µs), `post_cke_x1024` = 2 (6.15 µs, more than tXPR). `INIT1` and `INIT5` keep their values (checked above). Everything else rate-dependent is the vendor's read-out taken verbatim; uMCTL2 in 1:2 mode does not round up, so no field is re-derived.

**The trial.** The TPL's counter (`OS_REG7`, patch `0003`) has already counted the start when `get_default_sdram_config()` asks the hook. The hook reads PMUGRF `OS_REG4` (`0xff010210`), clears it if it is not zero, and attempts 666 MHz only if all three hold: `OS_REG4` was `0x57563636` (`WV66`, a full start) or `0x57563654` (`WV6T`, train-only), the counter reads 1 (the previous start was confirmed or not ours), and `CRU_GLB_RST_ST` bit 3 (`0x8`) shows that the watchdog reset the SoC. A soft reset, a thermal reset, an RK809 restart and a power-on do not set it. Whether a soft reset clears an older bit 3 was not measured; a trial after one would be harmless, since it keeps `vdd_log` as a watchdog reset does. It records the outcome in `OS_REG5` (`0xff010214`) as `0x57444Dss`:

| `ss` | Meaning | What the TPL does next |
|---|---|---|
| `01` | full attempt started, no result | (the start hung or crashed before the check: the watchdog resets, see below) |
| `02` | full: trained at 666 MHz, geometry as at 333 MHz (`OS_REG2` `0x10006AA1`, `OS_REG3` `0x20000001`), data test passed | boots on at 666 MHz |
| `03` | `sdram_init()` failed at 666 MHz | download mode, the watchdog resets |
| `04` | trained, but another geometry | download mode, the watchdog resets |
| `05` | the data test failed | download mode, the watchdog resets |
| `06` | train-only: trained, geometry and data test passed | download mode, the watchdog resets |
| `07` | train-only attempt started, no result | (as `01`) |
| `11` | `OS_REG4` held another value | 333 MHz |
| `12` | counter not 1 | 333 MHz |
| `13` | no watchdog reset | 333 MHz |

With `OS_REG4` zero the TPL writes nothing and runs the 333 MHz path unchanged; `tpl_board_dram_check()` then returns the result of `sdram_init()` without touching a register. The TPL watchdog (`0003`, `0007`) is armed before DRAM init on starts 1-3, so on a trial start (always start 1) a hang anywhere from training to Linux's `wallview-guard` is reset after one watchdog window (about 21.5 s). The next start is start 2: no request (it was cleared), so 333 MHz, and then whatever the marker says, as in S2-S5. A `panic` or `reboot` at 666 MHz is an RK809 restart: `OS_REG4` and the counter are cleared, so 333 MHz.

The data test has two parts. First one word at address 0 and at every power of two from 4 bytes to 1 GiB (address bits 2-30): all are written, then all are read, so a stuck or shorted address bit shows. Then 256 KiB at `0x0`, `0x3FF00000`, `0x40000000` and `0x7FF00000` (both ranks), a hash of the word address and its complement, so every data line toggles. The caches are off, so the speed of one access is not known. The test fits the watchdog window if one access takes less than about 20 µs, about 490 cycles at 24 MHz. It does not kick the watchdog, so a test that is too slow ends as `07` or `01`, not as a hang. The PHY gate results `0xfb`-`0xfe` go to `OS_REG6` (`0xff010218`), `0xfb` in the low byte.

**Build** (Lima VM, v2026.10 with `0001`-`0013`, 2026-12-10):

| File | SHA-256 | Note |
|---|---|---|
| `idbloader.img` | `7952d03aeec66387d2a93462e2d7e02d06c01278b6b7a36ad7fc43863984954b` | 104448 bytes, 204 sectors, as the pinned image |
| `tpl/u-boot-tpl.bin` | `090e85994f3142571e96dcb8ef6b803fe09544db809df8d02b55469aaaed1be3` | 10087 bytes of 10240 (the pinned TPL: 9860) |
| `u-boot.itb`, `u-boot.bin`, `spl/u-boot-spl.bin` | equal to the pins in [open boot chain write](open-boot-chain-write.md) | |

Against the pinned `idbloader.img` (`6c00ce4e…`) only sectors 4-23 (the TPL) and sector 185 differ. Sector 185 holds the binman symbol `_binman_u_boot_spl_any_prop_image_pos` at `0x14308`, which no SPL instruction reads: the SPL's `spl_get_image_pos` reads only the magic (`0x142f8`) and `u_boot_any`'s `image_pos` (`0x14318`). The default build of this branch is the 666-capable image. The pinned 333 MHz image stays reproducible from `ce8e84d4` and is the way-back image below.

**CI's image is not the pin.** CI's `idbloader.img` differs from the Lima VM's in one field: `_binman_u_boot_any_prop_size` at `0x17310` (`0x14310` in the SPL), the size of U-Boot proper, which no SPL instruction reads. U-Boot proper is 16 bytes larger in CI because it contains the compiler's name (`aarch64-linux-gnu-gcc`, in the VM `gcc`). `tools/obc/idb-pin-check.py` proves in every CI run that nothing else differs: the TPL's SHA-256 equals the pin above, and CI's image with the pinned size in that field has exactly the pinned SHA-256. Then it prints `PIN OK`. With the pinned compiler version anything else fails the run; with another compiler it prints a warning and no `PIN OK`. Only the VM-built `idbloader.img` is ever written.

**SRAM.** The size limit covers the file, not `.bss` and the stack, so `tools/obc/tpl-sram-check.py` checks them from the ELF, its disassembly, `.config` and the built `idbloader.img` (CI, and the pinned build):

| Address | What |
|---|---|
| `0xff0e1000`-`0xff0e3768` | code and data (`CONFIG_TPL_TEXT_BASE`) |
| `0xff0e3768`-`0xff0e37b8` | `.bss`, 80 bytes |
| `0xff0e3800` | end of the 10240 bytes the BootROM loads (`init_size` in `header0`, 20 sectors) |
| `0xff0e48c0` | start of the stack, which grows down |
| `0xff0e48c0`-`0xff0e4ff0` | early malloc (1536 bytes) and global data (304 bytes), under `CONFIG_TPL_STACK` `0xff0e4fff` |

- Between `.bss` and the start of the stack are 4360 bytes. The deepest call path needs 432 bytes (`sdram_init` down to `udelay`), so **3928 bytes stay free**. The TPL has no indirect calls and no recursion, so the call graph is complete. The check fails under 1024 bytes.
- The stack starts at the same address as in the TPL that ran in S2-S5, and the check fails if that changes. Only the end of `.bss` moved, from `0xff0e36d0` to `0xff0e37b8`.
- Nothing clears `.bss` in this TPL: `CONFIG_TPL_FRAMEWORK` is off, and `crt0_64.S` goes from `board_init_f` straight to the BootROM. `.bss` is still zero, because it lies within the bytes the BootROM loads and the image is padded with zeros there. `mkimage` pads the TPL only to the next 2048 bytes, so the loaded length is `init_size` × 512: 10240 bytes here, but 8192 for a TPL of at most 8192 bytes. The check reads `init_size` from `header0`, and fails if `.bss` ends beyond it or does not lie in zeros. `tools/obc/test-tpl-sram-check.py` proves with a synthetic image that a TPL of 8160 bytes fails. In CI it also proves the rounding with the real `mkimage`: `init_size` is 8192 for 8160 bytes, and the check then refuses this build's `.bss`.

**Host and CI tests** (`.github/workflows/bootloader.yml`):
- `tools/obc/test-dram-trial.sh` compiles `boot_guard.c` and `dram_trial.c` from the patches against fake registers and checks every request value class, every counter value 0-255 and all `CRU_GLB_RST_ST` patterns: the decision, that the request is cleared exactly when it was set, that `OS_REG5` is written only for a request, that a second call refuses, the init and geometry failures (every single bit flip of `OS_REG2`/`OS_REG3`), the data test (a stuck data line, a stuck address bit 2-30) and the constants (452718 checks).
- `tools/obc/check-dram-666.py` parses the added `.inc` files from `0012` and checks: the rate-dependent values equal the vendor read-out and the rest the mainline 333 MHz table; `INIT0` 500-520 µs and `post_cke`; the mode registers (CL = PHY CL = 10, CWL = PHY CWL = 7, tAA, tWR, RTT_NOM, drive); `rd_odt_delay` = CL − CWL; tREFI ≤ 7.8 µs and tRFC ≥ 260 ns; tRAS, tFAW, tRC, tRP, tRRD and tRCD against JEDEC DDR3-1333 within 1 nCK; the de-skew equal to kernel patch `0005`.
- `tools/obc/test-dram-panel.sh` runs `dram-trial.sh` against a fake panel: every refusal, the request, the timeout, the signals, the GPU governor put back, the gate verdict and the dumps. With a built tree it also runs the register model and checks that `dram-regs-diff.py` finds changed registers.
- `tools/obc/test-obc-stage.sh` runs `obc-stage.sh` on loop disks: all S1-S5 commands as before, the two pinned images, and that `--no-sync` never calls `sync`.
- The CI build checks that the TPL has `px30_sdram_use_666`, `tpl_board_dram_check` and `sdram_configs_666`, that neither the SPL nor U-Boot proper has them, and that the TPL is at most 10240 bytes. It runs the SRAM and the pin check above.

### The unknowns without a desk unit

| Unknown | How it is settled | Residual risk |
|---|---|---|
| `vdd_log` ≥ 1.1 V before training | Not by the TPL. A trial start always follows a watchdog reset, which resets the SoC but not the RK809 ([P]: `BUCK4_CMIN` bits survive it, S2), so BUCK1 keeps the voltage Linux set. Before the trigger Linux pins the GPU devfreq to its highest OPP and checks `vdd_log` ≥ 1100000 µV and RK809 register `0xbb` (BUCK1 `ON_VSEL`, 0.5 V + 12.5 mV × value) ≥ `0x30`. | [A] that a watchdog reset leaves BUCK1's `ON_VSEL` as it is (the RK809 is not reset, but no register of BUCK1 has been read across one). Phase 2 needs the TPL to set it, see below. |
| `INIT0` at 666 MHz | Recomputed (`0xa6`, 510 µs), checked on the host. | None known; DDR3 needs at least 500 µs. |
| Margin under stress and heat | Only in situ: E2a-E4 below, training first, then single 666 MHz starts. | Seasonal heat beyond the test's; silent corruption during a trial start. No 1.05 V probe. |
| How the 333 MHz fallback is detected and taken | Taken by the reset: a failed or hung 666 MHz start ends in a watchdog reset (start 2, no request, 333 MHz). Detected afterwards from `OS_REG5` (`01` to `07` stays: start 2 writes nothing), the `boot chain confirmed: OS_REG7 was 0x575654nn` line (`nn` 02 or more) and the DPLL rate in `clk_summary`. | Download mode with the watchdog running is from the code, not measured ([open boot chain write](open-boot-chain-write.md), rescue timing). If the BootROM stopped it, the plug cycle recovers: it clears the request. |
| How the guard catches a failed 666 MHz start | Unchanged guard (`0003`, `0004`, `0008`): the trial uses start 1 of the counter; a start that hangs counts up as in S4/S5, the guard by count takes vendor copy 2 after 3, the marker stays as the stage sets it. | As for S2-S5 (R1, R2, R4); the trial adds no new path to the guard. |

### Register comparison with the vendor (2026-12-10)

The vendor chain's registers were read on 2026-12-08 at 666 MHz: uMCTL2, MSCH and PHY, 355 registers, read-only. The dump stays in `local/`. What the open TPL programs comes from a host model: `tools/obc/dram-regs.sh` compiles the patched U-Boot driver files against fake registers and a simulated DRAM of this board's geometry, runs `sdram_init()` and prints every register with the bits the driver sets. The model detects `OS_REG2` `0x10006AA1` and `OS_REG3` `0x20000001`, the values the open chain read on the panel in S3. `tools/obc/dram-regs-diff.py` compares.

| Result | Registers |
|---|---|
| Equal to the vendor | 177, among them all timings, the mode registers, `PWRTMG`, the address map, PHY `0x02`-`0x28` where written, and all 103 de-skew values in PHY `0x70`-`0x9b` and `0xb0`-`0xeb` |
| Equal in the bits the TPL sets; it leaves the other bits at their reset value | 18 |
| Different on purpose: `INIT0` `0x000200A6` against `0x00020053` | The power-up delay for 666 MHz. The controller uses it only before the first DRAM command. The vendor powers up at 333 MHz. |
| Different in form: `RANKCTL` `0x000F012F` against `0x0000012F` | Mainline writes bits 19:16 at every rate, so this already ran at 333 MHz in S3-S5. The rank gaps in bits 11:0 are equal. E1b shows what the register reads back. |
| Not written by the TPL | 146, among them `DFITMG1`, `DRAMTMG6`, `7` and `9`-`14`, `DFIUPD1`/`2` and the port registers. They keep their reset values. The vendor's values could differ only if its code writes them; E1b settles it with a dump of the open chain. |

The comparison found four values that did not match. All are fixed in `0012`:
- `PWRCTL` was `0xb`; the vendor has `0xa`. The TPL turned on automatic self-refresh, which the vendor keeps off at 666 MHz. The TPL now enables it only up to 400 MHz.
- MSCH `ddrmode` was `0x0c`; now `0x4c` (`mwrsize` 2).
- MSCH `ddr4timing` was `0x222`; now `0`. It has no meaning for DDR3.
- MSCH `agingx0` was `0xff`; now `7`. The other four aging registers stay at `0xff`, as in every PX30 table.

The values at 333 MHz did not change: the model prints the same registers as for the pinned build.

Not compared yet: the CRU (DPLL `con0`-`con4`, the mode register and `clksel_con2`, the DDR clock select), the DDR GRF (`con0`, `con1`, `LP_CON`) and `soc_noc_con1`, which are not in the dump. E0 reads them with `extra` under the vendor chain, E1b and E3 under the open one, and `dram-regs-diff.py MODEL VENDOR_EXTRA extra OPEN_EXTRA` compares them with the model and with E0. The open TPL writes the same DDR GRF values at both rates. The order of the steps also differs: the vendor enters 666 MHz from self-refresh, the TPL initialises the DRAM at 666 MHz.

**Rule for E3 and E4**, set after E1b and before any 666 MHz start. "0 bad" in both comparisons with the 666 MHz model means:
- `grf 0x534` bits 13:0 = `0x0000` (vendor `0x3FFF`) is allowed, the only exception. The vendor's BL31 writes these bits for DDR standby after training (`trust.img` 0x8224). Our TF-A never does, and 0 is the conservative state. Any other value there is a FAIL.
- `phy 0x3e4` and `phy 0x3e8` were reported, not counted, in E3 and E4. They are DLL status registers that nobody writes; at 333 MHz the DLL is bypassed. That reason does not cover 666 MHz, where the DLL runs, and E4 read `0x3e4` once as `0x4` (vendor `0x5`). **The rule at 666 MHz is now: `phy 0x3e4` is `0x4`, `0x5` or `0x6` and `phy 0x3e8` is `0x60`, anything else is a FAIL**; only at 333 MHz they stay reported. E3 and E4 pass it as well. The reason: `0x3e4` behaves like a delay code of the running DLL that sits at `0x5` and moves one step either way, `0x4` some percent of the reads and `0x6` some tenths of a percent or less; the shares move with the temperature. A single read cannot show that the DLL is locked, the [sample of 10000 reads](dram-666-every-start.md#the-vendors-dll-status) does. `0x6` was added on 2026-12-11, after a sample had shown it; that section says how.
- `msch 0x1000`, which E1b showed at 333 MHz, must not appear: the field has 3 bits, the 333 MHz table writes `0xff` and the 666 MHz model `7`.
- Every other `BAD` line is a FAIL.

### The trial tools

`tools/obc/dram-trial.sh` runs on the panel. It, `test-dram-trial.sh` and patch `0013` belong to the trial's tree (#293 at e4ce6e86); the tree with [phase 2](dram-666-every-start.md) replaces them with `dram-666.sh`, `test-dram-666.sh` and its own `0013`.
- `arm train` or `arm full` is the trigger. It refuses unless all of this holds:
  - the start is confirmed (`OS_REG7` 0), no request is set, and the DPLL is at 664 MHz (the open chain at 333 MHz);
  - copy 1 on the eMMC is the pinned image of this trial (built into the script) and the marker is `TRIL`, so the SPL does not run its guard from the trial's DRAM;
  - the booted slot is good, `tries` is 0 and the uptime is at least 120 s;
  - exactly one `wallview-guard` runs;
  - the SoC is below 70 °C, so the GPU is not throttled;
  - the GPU can only run at its highest rate, so nothing lowers `vdd_log` during the trial: with the governor set to `performance`, or, when the kernel does not offer that governor, only if the GPU has exactly one rate and it is also the minimum, maximum and current rate. The governor is not written then. This is the case on the panel (6.18.63: 480 MHz, `userspace` and `simple_ondemand`);
  - `vdd_log` is at least 1.1 V and RK809 `0xbb` at least `0x30`.

  It clears `OS_REG5` and `OS_REG6`, writes the request, reads it back and kills the guard. If the panel has not reset after 150 s, or the script gets HUP, INT or TERM, it clears the request and prints `STOP`. Then `reboot`. Every refusal and every `STOP` puts the GPU governor back if it was changed.
- `disarm` clears the request.
- `read` prints the status registers, the meaning of the result, whether every gate byte is within ±4 of the vendor's (`0x33 0x34 0x34 0x34`), the DPLL rate and `vdd_log`.
- `dump` reads the 355 registers of the vendor dump and no others. `extra` reads the 11 CRU, DDR GRF and GRF registers named above. Only their low 16 bits count: the high 16 are write masks.

The script refuses `OBC_IDB_PIN` on the eMMC, as `obc-stage.sh` does.

`obc-stage.sh` takes two images for `s2`, `arm` and `verify`: the S2-S5 pin and this one. With `--no-sync`, `state`, `verify`, `s1` and `disarm` never call `sync`, so a check from DRAM that cannot be trusted does not flush the mounted file systems. The reads are direct in both modes.

If the script is killed with KILL between the request and the reset, the request stays. The next reset is then either the watchdog's, which is the trial itself, or a `reboot` or plug cycle, which clears it.

### How a trial falls back by itself

A train-only start never leaves the TPL. It writes its result and enters download mode, and the watchdog resets it. A full start boots on only after the geometry and data test pass. In both cases the request was cleared before training, so every later start trains at 333 MHz, whatever happened.

| `OS_REG5` | Chain and `OS_REG7` afterwards | What happened |
|---|---|---|
| `06` | open, `confirmed: OS_REG7 was 0x57565402` | train-only passed |
| `07` | same | train-only stopped in training or the data test; the watchdog reset it |
| `03`, `04`, `05` | same | init, geometry or data test failed |
| `02` | open, DPLL 1332 MHz, `was 0x57565401` | the full start is running at 666 MHz |
| `02` | open, DPLL 664 MHz, `was 0x57565402` | trained, then the SPL stopped at 666 MHz before it wrote the marker; start 2 is at 333 MHz |
| `02` | vendor, `0x57564702` | trained, then something from the SPL's marker write to Linux stopped at 666 MHz; start 2 found `WTRY` and took the guard |
| `0` | vendor | trained, then a panic or restart at 666 MHz cleared the registers; the marker `WTRY` took the guard |
| `01` | open, `was 0x57565402` | the full start stopped in training or the data test |
| `11`, `12`, `13` | open | refused, trained at 333 MHz |
| `0` | any | no request reached the TPL, or a restart or power cycle cleared the register |

### Stages

Files and conventions as in the S2-S5 run sheet (`/tmp/obc` with `obc-stage.sh` and `dram-trial.sh`, the backup and its SHA-256, the sysrq guard for planned `reboot`s, `ssh -o IPQoS=none`, evidence to `local/`). Each stage has its own panel lock and its own #7 `Start` and `Done`. Every reset empties `/tmp`, so after each start:
1. on an open start, wait until `confirm_chain` has cleared `OS_REG7`. On a vendor start it leaves the guard evidence `0x575647nn` (E1a: `0x57564702`) as it is, so wait only for the slot `good` and `tries` 0;
2. take the panel lock again first: the reset removed it, and without it the health supervisor is not paused and could reboot when the kiosk stops;
3. copy the kit again and compare every SHA-256 on the panel with the Mac's.

The scripts of this plan, checked in step 3 and before every `--write` or `arm`:

| File | SHA-256 |
|---|---|
| `tools/obc/obc-stage.sh` | `2e5c13fd8535159ffd8b62a8f3ae97a201aeb3b29e75af39713078dc719a356d` |
| `tools/obc/dram-trial.sh` | `d00ccc0cae14efc350b7b5cb79e38a18a670ae5dff5b08d5742ea5a5bbb1a216` |

This plan writes one new image, `idbloader.img`. `u-boot.itb` stays the one S2-S5 ran (`7239bcde…`). No OTA install, no `wallview-boot promote` and no `obc-stage.sh --write` during a 666 MHz start.

**Gates, all before E1a:** Jakub's sentence; a Fable 5.2 GO and the Neon review of this plan and the patches; green CI on the head of this PR with `PIN OK` in its log; the VM-built `idbloader.img` with the pinned SHA-256; the coordinator's GO; start state B4. After run 6R of S2-S5 the panel is not in B4 but runs the open chain from copy 1 with the marker zero, so it must be parked first (`s1`, `reboot`): `s2` refuses to run with a header in sector 64.

| Stage | What | Time | Writes |
|---|---|---|---|
| E0 | do `OS_REG4`-`6` survive a watchdog reset | 15 min | none |
| E1a | new TPL at 333 MHz, guard first | 30 min | copy 1, `smatek` |
| E1b | first open start, register dump at 333 MHz | 90 min | marker, copy 1 header |
| E2a | one train-only start | 10 min | marker |
| E2b | ten train-only starts, three of them hot | 75 min | marker |
| E3 | first full start at 666 MHz | 90 min | marker |
| E4 | soak | 15 h | marker |

**E0.** On B4: write `0x5756AA55` to `OS_REG4`, `0x57444DFF` to `OS_REG5`, `0xA55A3C96` to `OS_REG6`, then kill the guard.
- PASS: all three unchanged after the watchdog reset, and all three `0` after one `reboot`.
- FAIL: anything else. Stop; the trial needs other registers and a new build.
- Last, `dram-trial.sh extra`: the vendor's CRU, DDR GRF and GRF values at 666 MHz, for the comparisons in E1b and E3. If a read hangs, the watchdog resets into the vendor chain.
- Way back: `reboot`. If it fails, the plug cycle.

**E1a.** `s2` with the new image, `verify`, `reboot`. As S2: the TPL trains at 333 MHz, the SPL's guard takes vendor copy 2.
- PASS: the S2 list (header zero, copy 2 valid, marker zero, `OS_REG7` `0x57564702`, `CRU_GLB_RST_ST` bit 3, `BUCK4_CMIN` `04`, `332 MHz -> 666 MHz`), and `OS_REG4`-`6` `0`.
- Way back: S2-S5 sheet, `way-back` from Linux on the vendor chain.
- **No way back** if the new TPL stops before the SPL's guard (R2): the panel is then lost until it is opened.

**E1b.** `arm` with the new image, `reboot`.
- PASS: the S3 list with its DRAM checks (kiosk stopped, `memtester 1200M 1`: one full loop, about 40 min at 333 MHz by estimate, S3 cut it after 30 min), `dpll` **664 MHz** (333 MHz asks for 666, the integer divider gives 664), `OS_REG4`-`6` `0`, and 0 bad from both `dram-regs-diff.py MODEL-333 VENDOR 333 DUMP` and `dram-regs-diff.py MODEL-333 VENDOR_EXTRA extra EXTRA`. That also proves that the registers the TPL never writes hold the vendor's values.
- A `BAD` line is not a panel fault. PHY status registers (`0x29`-`0x2d`, `0xec`-`0xfa`) may well show one. The run stops before E2a, the working thread classifies each line offline, and the Fable reviewer confirms it before E2a.
- `dump` and `extra` on the open chain are new. If a read hangs, the watchdog resets. The marker is still `WTRY`, so the TPL trains at 333 MHz and the SPL's guard then takes vendor copy 2 (B4).
- Way back: park (`s1`, `reboot`), then `way-back`.

**E2a.** `rearm` (marker `TRIL`), `dram-trial.sh arm train`. Start 2 is the first 333 MHz init by the open TPL after a reset out of 666 MHz; S2-S5 never tested that. If it fails three times, start 4 stays in download mode without a watchdog, and only the plug cycle helps. Two watchdog windows, then start 2 boots the open chain at 333 MHz.
- PASS: SSH back within 6 min, `OS_REG5` `0x57444D06`, `OS_REG4` `0`, `gates: within 4 of the vendor` (`OS_REG6`, the gate result of the rank trained last, each byte within ±4 of `0x33 0x34 0x34 0x34`), `confirmed: OS_REG7 was 0x57565402, now 0`, `dpll` 664 MHz, marker `WTRY`, the same slot good.
- FAIL: any `OS_REG5` other than `06`, also `0` and `11`-`13`, or a gate byte outside ±4. The panel is already back at 333 MHz. Stop and analyse: gates that train repeatably at another value are a finding for the reviewers, not a reason to widen the limit during the run.
- If SSH is not back after 10 min: one plug cycle. The register is then cleared, the start is at 333 MHz, and the cause is either that BootROM download mode stops the watchdog, or the warm 333 MHz init above. Stop and report; both need a new build.
- Nothing is written to the eMMC from DRAM trained at 666 MHz.

**E2b.** Ten times E2a. Runs 5-7 after 20 min of load (four busy loops and the kiosk), at 60-69 °C. Stop the four busy loops right before `arm`: it refuses at 70 °C or with a throttled GPU.
- PASS: 10 of 10 as E2a, and each gate byte within ±2 of its median.
- FAIL: one failure or a wider spread ends the trial. A refusal of `arm` before the trigger is not a run: fix its cause and start that run again. There is no repeat and no E3.
- Way back: none needed; each run ends at 333 MHz.

**E3.** Only after E2b. Before the trigger, at 333 MHz: the hash of the last 33 sectors (the backup GPT), kept on the Mac. Then `rearm`, `dram-trial.sh arm full`. After the first SSH, in this order:
1. Wait for `confirm_chain`, then take the panel lock and only then copy the kit (the list above).
2. `read`, `dump`, `extra`, and on the Mac `dram-regs-diff.py MODEL-666 VENDOR 666 DUMP` and `dram-regs-diff.py MODEL-666 VENDOR_EXTRA extra EXTRA`.
3. Stop the kiosk. The **hash test**: 200 MB from `/dev/urandom` into a file in `/tmp` (tmpfs, so it stays in DRAM), its SHA-256, then ten times copy it to a second file, hash both and delete the copy. All 21 hashes are equal. Delete both files, or `memtester` in step 4 leaves too little memory and an OOM kill looks like a DRAM fault.
4. `memtester 1200M 1`: one full loop, however long it takes. Do not cut it: the last tests (bit flip, walking ones and zeroes, 8- and 16-bit writes) stress the data eye and the byte masks most.
5. Always before any restart, the **eMMC check**: `obc-stage.sh --no-sync verify` (it covers the GPT and copy 2) and the hash of the last 33 sectors read with `dd … iflag=direct`, against the value from before the trigger. No `sync` and no `drop_caches`: they would force the page cache from suspect DRAM out to `/data` and `/userdata`. This does not protect them: the kernel writes dirty pages back by itself within about 30 s. All reads are direct, so they show the eMMC, not the cache.

- PASS: `OS_REG5` `02`, `was 0x57565401`, `dpll` 1332 MHz, marker `WTRY`, `MemTotal` 1994872 kB, the comparison with 0 bad by the rule for E3 and E4 above (gate bytes within ±4 of the vendor's), both tests clean.
- FAIL: any difference or error. Run the eMMC check at once. If it is clean: the plug cycle, not `reboot`, because `reboot` would flush the page cache from suspect DRAM.
- On a FAIL every `obc-stage.sh` command below runs with `--no-sync`.
- **Check after a write:** every `s1` or `disarm` below is a write from suspect DRAM and may land elsewhere, so repeat the whole eMMC check before the plug cycle: `verify` and the backup GPT's hash, or the read-out to the Mac if `verify` stops. The row says what it must show. If `s1` or `disarm` stops, or one value differs: no restart, tell Jakub.
- If the eMMC check is not clean, repeat it once. Still not clean: **do not restart** before the matching step below is done. The marker is `WTRY`, so the next start would zero copy 1 and rely on copy 2. `verify` prints only the region states; they decide, first match from the top:

  | `verify` shows | Do | The next start then runs |
  |---|---|---|
  | a `STOP` and no region states, twice | The kit in `/tmp` lies in the same DRAM and may itself be damaged. No restart. Copy it again, compare its SHA-256, run `verify` again. If it still stops, read sectors 0-16383, `smatek` with the marker and the last 33 sectors with `dd … iflag=direct` straight to the Mac over SSH, compare them there, and go on with the rows below; if nothing differs, it is the clean case above. If `s1` or `disarm` stops too: no restart, tell Jakub. Never write a sector by hand with `dd`. | What the row found with the read-out says; none before that |
  | sectors 0-63 and 268-1087 `DIFFERS`, or the backup GPT's hash changed | No restart. Leave the panel running and tell Jakub. | None until Jakub decides |
  | sectors 1088-16383 `DIFFERS` and at least one of these: sector 64 not `idbloader`, 65-267 not `idbloader`, `smatek` not `u-boot.itb` | No restart. Both ways to start are damaged. Tell Jakub. | None until Jakub decides |
  | sectors 1088-16383 `DIFFERS`, sector 64 and 65-267 `idbloader`, `smatek` `u-boot.itb` | `disarm`, then the check after a write: the marker `zero`, sector 64 and 65-267 still `idbloader`, `smatek` still `u-boot.itb`, sectors 0-63 and 268-1087 still `backup`, the backup GPT's hash unchanged. If one of them is not, the write went wrong: no restart, tell Jakub. If all are, plug cycle. On the open chain, without `--no-sync`, `copy2` from the backup, and `verify` again. What still differs goes to Jakub. | The open chain at 333 MHz from copy 1 and `smatek`. With the marker zero the guard runs only after three failed starts or if `u-boot.itb` does not load |
  | sector 64 or 65-267 not `idbloader`, sectors 1088-16383 `backup` | `s1` (it checks copy 2 before its write, not after), then the check after a write: sector 64 `zero`, sectors 0-63 and 268-1087 still `backup`, sectors 1088-16383 still `backup`, the backup GPT's hash unchanged. If one of them is not, copy 2 may be gone as well: no restart, tell Jakub. If all are, plug cycle. **Never `disarm` here**: the next start would run a damaged TPL or SPL. | Vendor copy 2, straight from the BootROM. Nothing of the open chain runs |
  | only `smatek` differs, whatever the marker | Marker `WTRY`: plug cycle. Any other marker: the next start would load the damaged `u-boot.itb`, so first `s1` and the check after a write as in the row above, then the plug cycle. | `WTRY`: our TPL at 333 MHz and the SPL's guard, which zeroes sector 64 before anything reads `smatek`, then vendor copy 2. After `s1`: vendor copy 2, straight from the BootROM |
  | only the marker is not `WTRY` | A FAIL as well, but copy 1, copy 2 and `smatek` are good. Plug cycle. | The open chain at 333 MHz from copy 1 and `smatek`. The SPL reads only the first word: if `verify` prints `other` but that word is still `WTRY`, the guard and vendor copy 2 |

  In every "no restart" outcome above, in any row or after a write, the panel keeps running at 666 MHz while waiting for Jakub. The order matters: a stopped kiosk or a missing network could make the health supervisor reboot into the damage.
  1. `touch /data/wallview/health-off /run/wallview/health-off-persistent`, as in step 1 of the stop procedure in [open boot chain write](open-boot-chain-write.md), which also has the undo for afterwards. The panel lock alone is not enough: with it the supervisor still reboots after 2 h without Wi-Fi.
  2. A minute later `test -e /run/wallview/health-off-persistent` must succeed. If not, `wallview-boot hold 86400`, repeated before each day ends.
  3. Only then stop the kiosk, if it still runs.
  4. `mount -o remount,ro` `/data` and `/userdata`. The remount itself writes the dirty pages out once; after it nothing more is written. It fails with "busy" while a service still has a file open for writing. Then leave it: steps 1 and 2 already keep the supervisor from restarting the panel, but the kernel goes on writing dirty pages.

- **SSH is not back.** Wait 10 min. Every branch that recovers by itself needs at most about 6 (two watchdog windows and a boot). Then one plug cycle: the marker `WTRY` makes the guard take copy 2 at 333 MHz. If `WTRY` was not written yet, the open chain starts at 333 MHz. The plug cycle clears `OS_REG5` and `6`, so the evidence is lost. The trial ends there; no second full start without a new review.
- A hang or panic at 666 MHz gives no chance for this check. Then the guard relies on copy 2 unseen. That residual risk is in Jakub's sentence.
- End, only with a clean eMMC check: `reboot`. The marker is `WTRY`, so the guard returns to B4 at 333 MHz and then the vendor chain. `verify`: the boot area equals the backup except the parts of this plan. Any other change is a FAIL.
- Way back: the plug cycle, after the eMMC check. It clears the request and the counter.

**E4.** From B4: `arm`, `reboot`, and at 333 MHz the backup GPT's hash again: it must equal E3's, and it stays the value to compare with. If it differs: stop before `rearm` and tell Jakub. Then E3 from `rearm` to the eMMC check in its step 5, without E3's final `reboot`. Then:
- Start the kiosk again (E3 step 3 stopped it). 2 h of combined load: the kiosk in use, `memtester 400M` in a loop and two busy loops, temperature logged every minute, 65-75 °C for at least 1 h. More busy loops if it stays colder, fewer above 75 °C.
- 12 h of normal use without the panel lock, but with a #7 `Reservation` so that nobody installs, promotes or restarts.
- Take the panel lock again, stop the kiosk, the hash test again with a new file, the eMMC check, and only then E3's final `reboot`.
- PASS: the same `boot_id`, `OS_REG5` still `02`, memtester without an error, `dmesg` without an oops, I/O, MMC or file system error, no restart of the kiosk or of a service that nobody asked for, and after the end `verify` as in E3.
- FAIL and way back: as E3.

**Stopping points:** B4 after E0, E1a, E3 and E4 (E4 ends with `reboot` into B4). After E1b, E2a and E2b park first (`s1`, `reboot`), or leave the open chain at 333 MHz armed with `rearm`.

### Results (2026-12-10)

Development panel, closed, with the `idbloader.img` `7952d03a…` and the proven `u-boot.itb`. Times are counted from the trigger: the kill of the guard or the `reboot`. `dram-trial.sh` changed once, before E2a (its GPU check); E2 to E4 run `d00ccc0c…` of e4ce6e86, as in the table above. `obc-stage.sh` and both images stayed the same.

| Stage | Result | What was measured |
|---|---|---|
| E0 | **PASS** | `OS_REG4`-`6` unchanged over the watchdog reset (SSH after 62 s, `CRU_GLB_RST_ST` `0x00DD0008`), all three 0 after `reboot` |
| E1a | **PASS** | vendor copy 2 after 61 s, `OS_REG7` `0x57564702`, `CRU_GLB_RST_ST` `0x00330008`, `BUCK4_CMIN` `04`, 332 → 666 MHz, `OS_REG4`-`6` 0. Deviation: the plug cycle before it was only about 1 s long |
| E1b | **PASS** | open chain after 39 s, DPLL 664 MHz, `OS_REG2` `0x10006AA1`, `OS_REG3` `0x20000001`, `MemTotal` 1994872 kB. Four `BAD` lines: `msch 0x1000`, `phy 0x3e4` = 0, `phy 0x3e8` = `0x40`, `grf 0x534` = 0; classified and confirmed by the Fable reviewer, the rule above comes from them. `memtester 1200M 1`: one full loop in 41 min, no error. RK809 `0xbb` `0x32` |
| E2a | **PASS** | refused once before the trigger, because the kernel has no `performance` governor (fixed in e4ce6e86). Then SSH after 76 s, `OS_REG5` `06` |
| E2b | **PASS**, 10 of 10 | gate bytes `0x33 0x34 0x34 0x34`, the vendor's values, in all 11 runs with E2a. SSH after 76-99 s, kernel start after 70-71 s. Runs 5-7 triggered at 69.2, 65.0 and 65.8 °C after 77-83 °C under load. Two refusals for temperature before run 6, which are not runs |
| E3 | **PASS** | SSH after 53 s, kernel start after 35 s, `OS_REG5` `02`, 1332 MHz, the vendor's gate bytes. 355 registers with 0 `BAD`; in the extra 11 only the allowed `grf 0x534`. 21 of 21 hashes equal (200 MiB), `memtester 1200M 1` clean in about 35 min, eMMC check clean, back on B4 after 62 s |
| E4 | **PASS** | second full start, 2 h of combined load and 12 h of normal use at 666 MHz in one boot of 15 h, no error; back on B4 after 60 s. The table of its parts is below |

What E2 and E3 show for phase 2: the way back from 666 MHz (a failed or ended start, the watchdog, training at 333 MHz) worked in 11 of 11 runs, and the margin of the gates did not move with the temperature.

E4, 2026-12-10 19:28 to 2026-12-11 10:50 CET:

| Part | Result |
|---|---|
| second full start | passed, kernel start after 34 s; `phy 0x3e4` read `0x4` in the dump, then `0x5` in 195 and `0x4` in 5 of 200 further reads, `phy 0x3e8` always `0x60` |
| hash test, `memtester 1200M 1`, eMMC check | clean |
| 2 h of combined load | clean: 11 of 11 loops of `memtester 400M`, 70-82 °C, mean 75.1 °C, 63 min of it at 65-75 °C |
| 12 h soak, from 22:16 CET | clean: the same `boot_id`, `OS_REG5` `02`. The log has one line per minute without a gap, 848 with the load before it; in the soak 45-62 °C, mean 48.9 °C, `vdd_log` always 1.125 V, the kiosk never restarted, `dmesg` without an error |
| closing hash test, eMMC check | 21 of 21 hashes equal (200 MiB, new file), eMMC check clean, backup GPT unchanged |
| `phy 0x3e4`, kiosk stopped | 2000 reads gave `0x5` 1843, `0x4` 155 and, for the first time, `0x6` 2 times. E4 stopped there for a review. Then [10000 reads](dram-666-every-start.md#the-vendors-dll-status): `0x5` 9248, `0x4` 720, `0x6` 32; `phy 0x3e8` always `0x60` |
| final `reboot` | B4 as after E1a and E3: vendor copy 2 after 60 s, header and marker zero, `OS_REG7` `0x57564702`, `OS_REG4`-`6` 0, 332 → 666 MHz, slot A good, backup GPT unchanged |
| `phy 0x3e4` on the vendor chain | 10000 reads: `0x5` 9567, `0x4` 418, `0x6` 15; `phy 0x3e8` always `0x60`. The same behaviour by the rule |
| **Verdict** | **PASS** |

### The BOOT key (#295) is a second, separate write

**Superseded (2026-12-10) by [its own plan](open-boot-chain-boot-key-write.md):** the second write is the combined `u-boot.itb` `cbc9332a…` with #295 and the fallback of #297, after the trial has ended. Its gates, its first starts and the merge rule are there and in [phase 2](dram-666-every-start.md#4-run-plan). #295's own image `a8d8fe02…` is not written, and the window between E1b and E2a was not used.

What still holds from the decision of Fable and Neon (2026-12-10): **first this PR's `idbloader.img` with the `u-boot.itb` that S2-S5 ran, later the new `u-boot.itb` alone.** Only the `idbloader.img` write can lose the panel (R2), so it carries one unknown. The other writes only `smatek`, which the SPL's guard protects. Each write keeps a way back to a pair that has run.

The two changes do not disturb each other at run time. The gesture is read only after a power-on (`CRU_GLB_RST_ST` bits 5:0 zero), a trial runs only after a watchdog reset. The gesture uses `OS_REG0`, `8` and `9`, the trial `OS_REG4`-`6`.

### What stays unproven without opening the panel

Answered by the trial ([results](#results-2026-12-10)): the new TPL reaches the SPL at 333 MHz (E1a); BootROM download mode keeps the watchdog running after it, and it trains at 333 MHz after a reset out of 666 MHz (E2, 11 of 11); its data test fits the watchdog window. Still open:
- That the BootROM loads all 20 sectors of `init_size`, the zero padding included, on cold and warm starts. `.bss` depends on it. It is inferred from S2-S5, whose `.bss` lay in the same 20th sector, not read from the BootROM's code.
- That copy 2 is intact when a 666 MHz start hangs or panics. The guard then zeroes copy 1 before anyone can check.
- That the watchdog reset keeps `vdd_log`. No register of BUCK1 has been read before Linux sets it again; 13 good trainings only suggest it.
- The margin. The TPL trains only the read gate, there is no write or read eye, no 1.05 V probe and no oscilloscope. Passing tests show that it works, not by how much.
- The gate training of rank 0. `OS_REG6` holds only the rank trained last, rank 1.
- The temperature of the DRAM chips. Only the SoC has a sensor. `tREFI` 7.78 µs and the normal refresh mode are right up to 85 °C at the chip.
- Registers outside the 355 of the dump and the 11 of `extra`.
- Heat beyond the test and ageing.
- A 666 MHz start from power-on. All trials are warm (phase 2).
- The middle of the DRAM before Linux runs. The TPL tests 1 MiB and one word per address bit; memtester covers 1200 MB, but only when Linux already runs at 666 MHz.
- That no silent corruption happened on `/data` or `/userdata` during E3 and E4, in the slots, or in `misc`, `uboot`, `trust`, `recovery` and `backup` (golden). `verify` covers only the boot area.
- Other panels. Everything here is one unit.

### What Jakub decides

The sentence has to accept, per stage:
- **E1a:** R2 for the new TPL code, as in S2.
- **E1b-E4:** the repeated `arm`, `rearm` and guard writes, each as in S2-S5, and three assumptions that only the runs can prove: the watchdog runs on in download mode, `vdd_log` survives the watchdog reset, and the open TPL trains at 333 MHz after a reset out of 666 MHz.
- **E2a, E2b:** eleven extra starts, with `rearm` writes from Linux at 333 MHz. No write from 666 MHz DRAM.
- **E3, E4:** the SPL writes the marker, and Linux runs, from DRAM at 666 MHz that the TPL trained. A wrong bit can corrupt `/data` and `/userdata`, and in the worst case send a block write anywhere on the eMMC: to vendor copy 2, the partition table or a slot. Damage on `/data` and `/userdata` can stay unnoticed. If copy 2 is hit and the start then hangs, the guard zeroes copy 1 and the panel is lost until it is opened.

#295's write is not part of this sentence; it needs its own.

The Czech text for Jakub is with the coordinator.

### Not in this plan: 666 MHz in service (phase 2)

Designed and built in [DRAM at 666 MHz on every start](dram-666-every-start.md), which replaces this trial's scripts (`dram-trial.sh`, `test-dram-trial.sh`) and patch `0013`. The trial runs from the tree of #293.

Every start at 666 MHz needs these, each with its own review after E4:
- the TPL reads and raises RK809 BUCK1 over I2C0 before training, since after a power-on the voltage is the RK809's OTP default, not Linux's;
- the power-up value of that register logged once;
- `INIT1` recomputed for a power-up: at 666 MHz it holds `RESET#` for 6.15 µs, DDR3 needs 200 µs;
- a fallback within the same start, or the reset fallback above made the policy for every start;
- room in the TPL: 72 bytes are free (`.bss` ends 10168 bytes into the 10240 the BootROM loads), so I2C0 and the RK809 write fit only once the trial harness or the 333 MHz table is gone, or the size limit is proven to be larger.

Until then the open chain runs at 333 MHz, and only trial starts run at 666 MHz.

786 MHz is out of scope. The vendor disabled it, so it would be overclocking beyond what was tested, which needs `risk-reviewer` and Jakub's decision.

## Open questions

- RK809 BUCK1 at power-up (phase 2).
- Does `px30_bl31_v1.37.elf` accept `DRAM_INIT` after a mainline TPL (option B only)?
- Answered 2026-12-08 (S3): patch `0005` stops cleanly with open TF-A (`px30-dram-rate: firmware without DRAM rate support`).
- Answered 2026-12-08: the 666 MHz table fits the TPL with `0011` (10087 of 10240 bytes).

# DRAM at 666 MHz with an open boot chain

Research for #133 (2026-12-04). The question: with the full open chain (mainline TPL → SPL → TF-A → U-Boot), can the PX30 DRAM run at 666 MHz as it does today, or how close can it get? Today 666 MHz comes from the vendor BL31 through kernel patch `0005` ([WallView OS](wallview-os.md#dram-rate), [performance](performance.md#dram-at-666-mhz-2026-11-27)). No panel state was changed for this research. The only panel access was read-only register reads over SSH.

## Short answer

Probably yes, with no closed code left, but nothing has been tested yet. The open TPL could train the DRAM directly at 666 MHz:
- Mainline U-Boot's PX30 DRAM driver shares its controller and PHY code with the RK3328 (`sdram_pctl_px30.c`, `sdram_phy_px30.c`), and the RK3328 TPL already trains at 800 MHz in mainline.
- What the PX30 lacks is a timing table above 333 MHz. That table can be built from the controller registers that the vendor BL31 programmed on this panel, read back while it runs at 666 MHz. The exception is the power-up timing `INIT0`, which the vendor only ever used at 333 MHz and which is too short at 666 MHz; `INIT1` and `INIT5` were checked and hold at 666 MHz.

The open TPL would train once at boot and never change rate. That is what WallView does today anyway, since patch `0005` switches once and never lowers the rate.

Mainline trains only the read gate. It does no write leveling and no read or write eye training, so the margin at 666 MHz rests on the static vendor de-skew table. The vendor BL31 uses the same table.

Two things are unknown and can only be tested on a desk unit:
- the `vdd_log` voltage the RK809 gives at power-up. The vendor ran 666 MHz on this panel only at 1.1 V or more (its `vdd_logic` minimum), so the TPL must set at least 1.1 V before training;
- the margin of a TPL-trained 666 MHz under stress and heat.

**Recommendation:** option A below (open TPL at 666 MHz with a 333 MHz fallback). Validate it on the desk unit from RAM. Keep option B (open TPL at 333 MHz plus the vendor BL31) as the comparison and the fallback if A fails its stress tests.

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

## Plan for option A

1. **Table.** `sdram-px30-ddr3-detect-666.inc` with `.ddr_freq = 666`. It takes the vendor's runtime timings above, with these exceptions:
   - `MSTR` stays the half-bus template `0x43041001`;
   - `INIT0` is recomputed for 666 MHz;
   - the de-skew table comes from the vendor DT.

   A Kconfig choice selects 333 or 666 (default 333, so other boards do not change). Cross-check each DRAMTMG field against JEDEC DDR3-1333 and the RV1126 664 MHz table, and DFIMISC against the vendor read-out.
2. **Voltage.** Before training, the TPL writes RK809 DCDC1 (`vdd_log`) to 1.1 V over I2C0, the lowest level the vendor ran 666 MHz at. It is a register-level write, because the PX30 TPL has no driver model. The TPL first logs the power-up value on the desk unit.
3. **Fallback.** Today a bad gate result cannot fall back:
   - `sdram_px30.c` retries `redo_cs*_training` without limit while `check_rd_gate` fails;
   - `tpl.c` calls `hang()` on an error.

   The port therefore caps those retries and replaces `hang()`. If training or capacity detection fails at 666 MHz, the TPL re-initializes at 333 MHz and records the rate in a PMUGRF `os_reg` for the kernel to log. The second controller and NoC table is about 300 bytes, still to be checked against the SRAM limit. If even 333 MHz fails, the TPL returns to the BootROM in download mode, as #133's rules for an own first stage require.
4. **Build.** CI and the Lima VM build TPL, SPL, TF-A v2.15 and U-Boot, and compare TPL size against the SRAM limit.

## Testing

All on the desk unit (#133 step 3). Nothing goes onto the wall panel before the decision in #133 step 4.

1. Boot from RAM (`rkdeveloptool db` with `rockchip-ramboot.config`) with the UART at 1.5 Mbaud. Log the DCDC1 power-up value, the training results (compare gate values with `0x33`/`0x34` above) and the detected size.
2. In the running kernel: `stressapptest` for 12 h at room temperature and for 2 h warmed to the vendor's thermal limit, plus `memtester` on 1.5 GiB and the 200 MB hash test of 2026-11-27. The same tests at 333 MHz (open) and through the vendor path (option B) serve as baselines.
3. 50 cold boots by the smart plug, each with a short memory test, at room temperature and warm.
4. `vdd_log` margin probe: repeat step 2 at 1.05 V. This is below anything the vendor ran, so it measures margin; it is not validation. If 666 MHz fails at 1.05 V, the margin to the shipped 1.1 V is thin, and Jakub decides.
5. Only after that, write `idbloader.img` on the desk unit as #133 prescribes, and repeat steps 3 and 2 from eMMC.

**Way back on the desk unit:** MaskROM over USB is always available, and the RAM boots write nothing.

**Failure modes:**
- Training fails: the fallback to 333 MHz (needs the capped retries of plan step 3), then download mode.
- Marginal timing (passes training, corrupts later): caught only by the stress tests, hence their length and the warm runs.
- Wrong voltage: the margin test in step 4.

786 MHz is out of scope. The vendor disabled it, so it would be overclocking beyond what was tested, which needs `risk-reviewer` and Jakub's decision.

## Open questions

- RK809 DCDC1 voltage at power-up (desk unit, step 1).
- Does `px30_bl31_v1.37.elf` accept `DRAM_INIT` after a mainline TPL (option B only)?
- Does patch `0005` stop cleanly with open TF-A (unknown SiP calls return `SMC_UNK`)?
- Does the 333 MHz fallback table fit the TPL's SRAM budget?

# The BOOT key in the open boot chain

Status 2026-12-10: built and host-tested (patch `0014`, issue #294, PR #295), not run on a panel. Nothing in this document writes the panel. What stays unproven on the hardware, and why, is in section 7: the button sits under the cover, and no test here opens the panel.

Jakub's decision of 2026-12-08: the BOOT key must work, as on the vendor chain (held at power-on it leads to download mode), but a normal start must never depend on it, and a misread, stuck or floating key must never trap the panel. The production chain of [the write procedure](open-boot-chain-write.md) had no BOOT key read at all (section 4a there): the former TPL read was dropped because a misread forced download mode on every start.

Labels as in [no USB](open-boot-chain-no-usb.md): **[P]** proven on this panel, **[S]** stated by source code, **[A]** assumed.

## 1. Evidence (read-only)

- The BOOT key is an ADC key on SARADC channel 2: the vendor device tree's `adc-keys` (`io-channels = <&saradc 2>`), whose "volume up" entry (press threshold 17 mV, key-up 1.8 V) is what the vendor U-Boot treats as the download key; it reads it in `board_late_init` and, with a PC on micro-USB, enters rockusb ([phase 0](phase0-findings.md#vendor-u-boot-behaviour)). The line idles at 1.7 V by multimeter at pad C below the button ([board](board-nspanel-pro-86.md)) [P].
- Linux on the dev panel, 2026-12-08, `in_voltage*_raw` of `ff288000.saradc` (read-only, scale 1.7578 mV per step): channel 2 reads 1020-1022 with the key released (about 1.79 V); channel 1 reads about 570 (1.0 V); channel 0 about 1021 [P]. The pressed level cannot be read with the panel closed; the vendor threshold puts it below 17 mV, that is a raw value of at most 9.
- Upstream U-Boot's download key check (`rockchip_dnl_key_pressed` in `arch/arm/mach-rockchip/boot_mode.c`, v2026.10) reads channel 1 and calls 0-30 pressed [S]. On this board channel 1 sits mid-scale, so the upstream default would never fire; the board must override it.

## 2. Where the key can be read

| | (a) U-Boot proper | (b) SPL | (c) TPL |
|---|---|---|---|
| How it reads | the SARADC driver through driver model, after the clock driver, the reset controller and the RK809 regulator (`vref-supply`) are up | the same driver would need `SPL_ADC`, the SARADC clock in the SPL clock driver, and I2C plus the RK809 for `vref-supply` (or a DT value instead) | raw SARADC registers at whatever clock, gate and reset state the CRU holds after a reset (the dropped former `0002`) |
| Failures it still reaches | everything from `board_late_init` of U-Boot proper on: `wv_boot` failures, the loader kernel, the slots, RK809 restart loops (`reboot` or panic) that clear the try counter, a Linux that boots but is unreachable while `confirm_chain` keeps clearing the counter, and the marker path that boots on after a failed guard write | in addition TF-A and U-Boot proper before `board_late_init` | in addition the SPL and a DRAM init that hangs outside its bounded waits |
| Misread risk | lowest: the same driver Linux uses, at its intended clock; a probe or read error counts as not pressed | low with the driver, but new code paths in the SPL | highest (R5 of the write procedure): an unclocked or held-in-reset SARADC can read 0, which is the pressed level |
| A hang in the key code | the watchdog resets; the next start is a watchdog reset, on which the key is not read | the same, but before the guard decision unless placed after it | before DRAM init: R2, the class that cannot be recovered without opening |
| Images that change | `u-boot.itb` only (section 3) | `idbloader.img`: a new SPL, so a new first-stage write | `idbloader.img`: a new TPL, in the same stage the DRAM 666 work changes |

Every failure that (b) and (c) reach beyond (a) is already ended by the try counter or the marker: they are watchdog or soft resets, the SPL guard zeroes copy 1 after three of them, and the vendor chain from copy 2 boots, where the vendor U-Boot reads BOOT itself. What (a) adds is exactly what the counter and the marker do not end. What only (c) could add (a hang in the TPL, the DRAM init or the SPL before the guard decision) is R2, and it would add new code that runs before DRAM init on every start, the code whose failure is not recoverable. **Choice: (a).**

## 3. Design

Patch `0014-board-itead-nspanel-pro-86-boot-key-download-gesture.patch` and `CONFIG_BOARD_LATE_INIT=y`. `board_late_init` (upstream, `arch/arm/mach-rockchip/board.c`) calls `setup_boot_mode`, which calls `rockchip_dnl_key_pressed()`. The board overrides that weak function in `board/itead/nspanel_pro_86/boot_key.c`, built only into U-Boot proper (`ifndef CONFIG_XPL_BUILD`):

1. **Only on a start from power-on or an RK809 restart**: `CRU_GLB_RST_ST` (`0xff2b00b4`) bits 5:0 are zero, and OS_REG7 reads `0x57565401` (the first start the TPL counted). A watchdog reset (bit 3), a CRU soft reset (bits 0 and 1) or any later start (`0x575654nn` with `nn` > 1, or guard evidence `0x575647rr`) skips the key: no SARADC probe, no sample. S3-S5 on this panel, 2026-12-08, read bits 5:0 zero after `reboot` and after the plug cycle, bit 3 after the watchdog reset, and OS_REG7 `0x57565401` on each confirmed first start ([results](https://github.com/bzumik1/wallview/issues/133#issuecomment-7531490207)) [P].
2. **The gesture**: channel 2 sampled about every 10 ms, four steps, each a level that stays unbroken for its time: **held** (raw ≤ 30, about 53 mV) from the first sample for 1 s, **released** (≥ 768, about 1.35 V) for 50 ms, **pressed** for 50 ms, **released** for 1 s. All of it within 8 s of the first sample, by the system timer, so slow samples do not stretch the window. A first sample that is not pressed ends the check at once, so a normal start costs one conversion; so does any other level during the first 1 s. Values between the two thresholds count as neither.
3. **Download mode**: on the gesture `rockchip_dnl_mode_check` writes `BOOT_BROM_DOWNLOAD` (`0xEF08A53C`) to OS_REG0 and resets (`do_reset`, the CRU first global soft reset `0xfdb9`). The TPL's upstream `check_back_to_brom_dnl_flag` in `save_boot_params`, which the production TPL already has, clears OS_REG0 and returns to the BootROM in download mode before `tpl_board_init`, so before the counter and the watchdog [S]. The TPL and SPL are not changed.
4. **The result is visible from Linux**: a failed SARADC probe and a released key both boot on, so without a trace a dead key read would go unnoticed. A start that reads the key leaves two words in free PMU GRF registers:
   - OS_REG8 (`0xff010220`): `0x574b0000 | outcome << 12 | raw value of the first sample`; outcome 0 started (left over: the key code hung), 1 not held, 2 ADC error, 3 window over (stuck key, or a gesture not finished), 4 download. A released key on this panel should read about `0x574b13fd`.
   - OS_REG9 (`0xff010224`): bits 15:0 the U-Boot timer in ms at the first sample (TF-A restarts the secure timer behind it, `secure_timer_init` in `plat/rockchip/px30/drivers/secure/secure.c`, so it counts from TF-A and leaves out the BootROM, the TPL and the SPL [S]), 23:16 the step reached, 31:24 the error number.

   These registers have no reset value: OS_REG8-11 held arbitrary values on this panel and kept them over a soft reset and a whole vendor boot (M3, 2026-12-06), so the vendor chain does not use them [P]; nor do U-Boot and TF-A v2.15, and the [DRAM 666 trial](https://github.com/bzumik1/wallview/pull/293) takes OS_REG4-6 [S]. So OS_REG8 without `0x574b` in its upper half was not written, and a check must first write 0 to it from Linux to tell a new result from an old one.
5. Without the gesture `setup_boot_mode` writes `BOOT_NORMAL` (`0x5242C300`) to OS_REG0 and returns; `fastboot` and `ums` are not built, so its other cases do nothing. Nothing else changes: U-Boot proper still has no eMMC write code, no watchdog driver and no USB function (CI refuses their symbols), and the key code itself writes only OS_REG8 and OS_REG9. Through the drivers it also sets the SARADC clock divider, pulses the SARADC reset, and writes the RK809 enable bit of `vcc1v8_soc` (LDO2, the SARADC reference and the eMMC `vqmmc`) over I2C before every sample. That rail is always on and U-Boot proper already enables it when its regulators are probed, so the write changes nothing [S]; an I2C error ends the check as an ADC error.

**Why this gesture.** A held key alone (the vendor gesture) cannot tell a person from a stuck or shorted key or an ADC that reads 0, which is also the pressed level. A hold and one release would pass a line whose pull-up has failed and which drifts up once after power-on. The second press rules out both. The unbroken 1 s at each end rules out a chattering contact (an intermittent short) that changes faster than once a second. What remains is a fault that imitates a person: low for at least 1 s from the first sample, high, low again, then high for at least 1 s, all within 8 s of power-on. Such a panel would wait in Maskrom until the next power cycle; this residual risk is accepted here as far smaller than that of any one-level check. The alternative that needs no gesture, a USB host check before download mode, was not chosen: it needs the DWC2 gadget and the inno USB2 PHY driver in U-Boot proper, which have never run on the PX30 (the PHY binds through its RK3328 fallback, whose `phy_sus` bits differ from Linux's), and their state could then be left for the BootROM's own USB.

**Images.** Against the pinned build (source 7e55b9f7): `u-boot-tpl.bin`, `u-boot-spl.bin` and the SPL DTB are byte-identical; `u-boot.bin` and `u-boot.itb` change. `idbloader.img` differs in 2 bytes: binman writes U-Boot proper's size into the SPL symbol `_binman_u_boot_any_prop_size` (`0x14310`). No SPL instruction reads it (checked in the disassembly: the only access to that page's binman words is `spl_get_image_pos`, which reads `0x14318` and is called only by `spl_ram_load_image`, the USB RAM boot). So the `idbloader.img` on the panel works with the new `u-boot.itb` unchanged, and the BOOT key is deployed by writing `u-boot.itb` to `smatek` alone, a write the counter and the marker guard (a broken U-Boot proper ends in vendor copy 2, as in section 6 of the write procedure). `obc-stage.sh` has no command that writes only `u-boot.itb`; the deployment is a procedure for the coordinator (section 7). This build, from the branch of this PR, 2026-12-10: `u-boot.itb` `e85cdda4…20d3`, `u-boot.bin` `80bfe929…a8a3`. A build of this branch merged with the DRAM 666 branch (#293, head 62e9d50b) gives the same `u-boot.itb` and `u-boot.bin`, byte for byte: DRAM 666 changes `idbloader.img` only, this patch `u-boot.itb` only (and the 2 bytes above), so one loader write can carry either or both.

## 4. Behaviour

| Case | What happens | Delay of the start |
|---|---|---|
| Normal power-on, key released | one conversion, not pressed, boots on | well under 1 ms plus the SARADC probe |
| Watchdog reset, soft reset or any start but the first | key not read | none |
| Key stuck pressed, or the ADC reads 0 | never released, boots on after 8 s | 8 s, on power-on and `reboot` starts only |
| ADC probe or read error, or a mid-scale (floating) input | not pressed, boots on | none |
| Slow drift from 0 to full scale | at most one release, boots on after 8 s | 8 s |
| Chattering contact, each level shorter than 1 s | boots on | under 1 s if it starts low, 8 s if it starts chattering after a hold |
| The key code hangs | the watchdog resets (it runs from the TPL, U-Boot proper does not feed it); the next start is a watchdog reset and does not read the key | one watchdog window, counter +1 |
| The 8 s window plus the rest of the start exceed the watchdog window | the same: a watchdog reset, then a start without the key | as above |
| The gesture | Maskrom, waiting for USB; see below | — |

In download mode the TPL's watchdog is not armed, because the flag is honoured before `tpl_board_init`. Whether the CRU first global soft reset also resets a running `dw_wdt` is **[A]**: if it does, Maskrom stays until USB or a power cycle; if it does not, the watchdog of the previous start ends it within its window, and the next start is a watchdog reset, which boots normally and ignores the key. Both are safe. Whether the BootROM's USB download then works is **[A]**, as for every download path of this chain; this one is entered earliest, after `start.S` of the TPL only, before its clocks or DRAM. If Maskrom is entered by mistake, a power cycle clears OS_REG0 and the next start needs the gesture again.

A stuck key therefore costs 8 s on starts from power-on or an RK809 restart, and nothing on others; it never stops a start.

**Do the 8 s fit in the watchdog window?** The SPL restarts the watchdog last before it loads the FIT, and the loader kernel takes it over. In trial 7b the loader was jumped to at least 4.0 s after the last watchdog restart (trial 5, without the longer hash of 7b) and the slot kernel started at 15.7 s, so U-Boot proper, the loader kernel and its userspace together take at most about 12 s [P for the times], and the loader kernel probes `dw_wdt` well before their end [A]. With 8 s added, even the slot kernel would start at about 20 s plus the SPL's FIT load (not measured), against a window of about 21.5 s. In S3 and S4 the slot kernel started 23-25.5 s after the `reboot` command, shutdown included (from the saved logs of that run) [P]. So the 8 s should fit; a stuck key has never been run on the panel **[A]**. The safety does not rest on it: if they did not fit, the watchdog would reset, the next start would not read the key and would boot normally, counted as start 2 of 3 and confirmed by Linux.

## 5. Guard, counter, marker and option (d)

- The key is read after TF-A and the SPL guard have run, so it changes no guard decision. The gesture start is the first counted start (OS_REG7 `0x57565401`); the soft reset into download mode is not counted, because the TPL returns to the BootROM before `tpl_board_init` increments OS_REG7.
- If the marker is `TRIL` (an armed trial start) and a stuck key did push the start over the watchdog window, the SPL would find `WTRY` on the next start and run the guard: the vendor chain from copy 2 boots. The trial fails, the panel does not. With the marker zero (after `disarm`) only the counter applies.
- The marker is not touched by the key code. After a rescue that zeroes sector 64 (`zero64` of the [rescue](open-boot-chain-rescue.md)), the vendor chain from copy 2 boots; under it `confirm_chain` clears the left `0x57565401`.
- Option (d) and the other download paths of the SPL are unchanged.
- After `disarm` (the marker zero), an RK809 restart loop is covered only by the loader's tries (section 6 of the write procedure); each of those starts is a first start, so the gesture works in such a loop.
- The vendor chain's own BOOT handling (from copy 2, after any guard) is unchanged.

## 6. Using it

The button is under the cover, so this is for a rescue that has already become necessary ([rescue](open-boot-chain-rescue.md)), never for a test. Start `obc-rescue.sh --run` first, as its procedure says, with `zero64` (plan for one watchdog window, section 4). Then:

1. Hold BOOT and connect micro-USB to the Mac (the board runs from it). **Keep holding for 5 s.**
2. Release for about half a second, press BOOT again for about half a second, release, and leave it alone.

The hold must cover the first sample and 1 s after it, and everything must end within 8 s of the first sample. With a 5 s hold and about 1 s for the second press that works for any first sample up to 4 s after power-on. When it comes has not been measured **[A]**; OS_REG9 will give the part from TF-A on without opening anything; the BootROM, the TPL's DRAM init and the SPL's FIT load before it stay an estimate (1-2 s), which the 4 s leave room for. There is no feedback except the Maskrom device on the Mac; if the panel boots instead, unplug and try again.

## 7. Tests

- `tools/obc/test-boot-key.sh` (CI, step "Test the BOOT key gesture"): the real `boot_key.c` from the patch against a simulated SARADC, timer, OS_REG7-9 and `CRU_GLB_RST_ST`, 430 checks. Among the cases: the released key (one sample, no delay), the stuck key and the ADC reading 0 (normal start after the window, also with slow samples), an ADC error, a mid-scale input, a slow drift, a contact chattering with 10 to 990 ms per level from the start or after a hold, a hold and one release, a third press, a gesture finished after the window, bounces, every start other than the first, and the two result words. It fails for each of nine mutants: no start check, a short hold, a short last release, no early exit, a longer window, a level that need not be unbroken, channel 1, an inverted key and no "started" word.
- `tools/obc/test-boot-key.sh U-BOOT-TREE` (CI, after the build) also checks the constants against the built `u-boot.dtb` (the SARADC node by name, enabled, with `vref-supply`; the channel of `adc-keys`; the thresholds between those of the vendor's key entries), then compiles upstream `boot_mode.c` from the built tree and runs `setup_boot_mode()` itself: a stuck key returns with OS_REG0 `BOOT_NORMAL` and no reset, so the normal start follows; the gesture sets `BOOT_BROM_DOWNLOAD` and resets.
- CI, ELF checks: U-Boot proper has `board_late_init`, `setup_boot_mode`, `rockchip_dnl_key_pressed` and `wv_key_gesture`, and still no eMMC write, watchdog, rockusb, fastboot, UMS or gadget registration symbol; the TPL and SPL have no `wv_key_*` and no ADC symbol.
- The patches apply, build and pass these tests together with those of the DRAM 666 branch (#293), in one tree: section 3.

**Unproven on the hardware.** With the panel closed, these can be shown later from Linux, on the first starts that any deployment of the new `u-boot.itb` needs anyway (write 0 to OS_REG8, `reboot`, read; then the plug cycle): the SARADC works in U-Boot proper, channel 2 reads released, the start boots on, and the time from TF-A to the first sample. The deployment passes only with outcome 1 and a raw value of at least 768; any other outcome means that the key does not work, and the way back follows. These cannot be shown without pressing the button, so they stay **[A]** until a rescue needs them:

- the level of a held key in U-Boot proper (vendor device tree: below 17 mV);
- the gesture on the real button, its bounce and its timing after power-on (the part before TF-A is not measured at all);
- the delay of a stuck key on a real start, shown only in the simulation;
- the soft reset into Maskrom and a USB download from it.

If the gesture does not work on the hardware, nothing is worse than in the chain without a key: the panel boots on, and the recovery is the automatic one of the write procedure (watchdog, try counter, marker, vendor copy 2, where the vendor U-Boot reads BOOT itself).

A `kexec` trial of the new `u-boot.bin` as in [trial 7](open-boot-chain-write.md#3a-trial-7-the-production-u-bootbin-by-kexec) is possible before a write, but proves less: U-Boot would run on the clock gates Linux left, and a SARADC access with its bus clock gated can hang the CPU, so the shim would also have to open the two SARADC gates, and OS_REG7 would have to be set to `0x57565401` first. Any panel step needs Jakub's sentence and a Fable GO through the coordinator.

Way back after a deployment: write the previous `u-boot.itb` (`7239bcde…a904`) to `smatek`, or the way back of the write procedure to the vendor chain.

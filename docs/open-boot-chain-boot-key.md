# The BOOT key in the open boot chain

Status 2026-12-08: built and host-tested (patch `0014`, issue and PR below), not run on a panel. Nothing in this document writes the panel.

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

1. **Only on a start from power-on or an RK809 restart**: `CRU_GLB_RST_ST` (`0xff2b00b4`) bits 5:0 are zero, and OS_REG7 reads `0x57565401` (the first start the TPL counted). A watchdog reset (bit 3), a CRU soft reset (bits 0 and 1) or any later start (`0x575654nn` with `nn` > 1, or guard evidence `0x575647rr`) skips the key: no SARADC probe, no sample. Both values are the ones S2-S5 read on this panel after `reboot`, the plug cycle and the watchdog reset [P].
2. **The gesture**: channel 2 sampled every 10 ms, each level counted only after 5 consecutive samples (50 ms debounce): held at the first sample (≤ 30, about 53 mV), then released (≥ 768, about 1.35 V), pressed again, released again, all within 8 s of the first sample. A first sample that is not pressed ends the check at once, so a normal start costs one conversion. Values between the two thresholds count as neither.
3. **Download mode**: on the gesture `rockchip_dnl_mode_check` writes `BOOT_BROM_DOWNLOAD` (`0xEF08A53C`) to OS_REG0 and resets (`do_reset`, the CRU first global soft reset `0xfdb9`). The TPL's upstream `check_back_to_brom_dnl_flag` in `save_boot_params`, which the production TPL already has, clears OS_REG0 and returns to the BootROM in download mode before `tpl_board_init`, so before the counter and the watchdog [S]. The TPL and SPL are not changed.
4. Without the gesture `setup_boot_mode` writes `BOOT_NORMAL` (`0x5242C300`) to OS_REG0 and returns; `fastboot` and `ums` are not built, so its other cases do nothing. Nothing else changes: U-Boot proper still has no eMMC write code, no watchdog driver and no USB function (CI refuses their symbols), and it reads nothing but the SARADC and the two registers.

**Why a second press.** A held key alone (the vendor gesture) cannot tell a person from a stuck key or an ADC that reads 0, which is also the pressed level. A hold and one release would pass a line whose pull-up has failed and which drifts up once after power-on. Two clean transitions each way, each 50 ms long and in the outer bands, are what a person makes, and what no stuck, constant, mid-scale or slowly drifting input does. The alternative that needs no gesture, a USB host check before download mode, was not chosen: it needs the DWC2 gadget and the inno USB2 PHY driver in U-Boot proper, which have never run on the PX30 (the PHY binds through its RK3328 fallback, whose `phy_sus` bits differ from Linux's), and their state could then be left for the BootROM's own USB.

**Images.** Against the pinned build (source 7e55b9f7): `u-boot-tpl.bin`, `u-boot-spl.bin` and the SPL DTB are byte-identical; `u-boot.bin` and `u-boot.itb` change. `idbloader.img` differs in 2 bytes: binman writes U-Boot proper's size into the SPL symbol `_binman_u_boot_any_prop_size` (`0x14310`). No SPL instruction reads it (checked in the disassembly: the only access to that page's binman words is `spl_get_image_pos`, which reads `0x14318` and is called only by `spl_ram_load_image`, the USB RAM boot). So the `idbloader.img` on the panel works with the new `u-boot.itb` unchanged, and the BOOT key is deployed by writing `u-boot.itb` to `smatek` alone, a write the counter and the marker guard (a broken U-Boot proper ends in vendor copy 2, as in section 6 of the write procedure). `obc-stage.sh` has no command that writes only `u-boot.itb`; the deployment is a procedure for the coordinator (section 7). This build, from the branch of this PR: `u-boot.itb` `b2c8e424…2dcc`, `u-boot.bin` `40033a15…85e9`.

## 4. Behaviour

| Case | What happens | Delay of the start |
|---|---|---|
| Normal power-on, key released | one conversion, not pressed, boots on | well under 1 ms plus the SARADC probe |
| Watchdog reset, soft reset or any start but the first | key not read | none |
| Key stuck pressed, or the ADC reads 0 | never released, boots on after 8 s | 8 s, on power-on and `reboot` starts only |
| ADC probe or read error, or a mid-scale (floating) input | not pressed, boots on | none |
| Slow drift from 0 to full scale | at most one release, boots on after 8 s | 8 s |
| The key code hangs | the watchdog resets (it runs from the TPL, U-Boot proper does not feed it); the next start is a watchdog reset and does not read the key | one watchdog window, counter +1 |
| The 8 s window plus the rest of the start exceed the watchdog window | the same: a watchdog reset, then a start without the key | as above |
| The gesture | Maskrom, waiting for USB; see below | — |

In download mode the TPL's watchdog is not armed, because the flag is honoured before `tpl_board_init`. Whether the CRU first global soft reset also resets a running `dw_wdt` is **[A]**: if it does, Maskrom stays until USB or a power cycle; if it does not, the watchdog of the previous start ends it within its window, and the next start is a watchdog reset, which boots normally and ignores the key. Both are safe. Whether the BootROM's USB download then works is **[A]**, as for every download path of this chain; this one is entered earliest, after `start.S` of the TPL only, before its clocks or DRAM. If Maskrom is entered by mistake, a power cycle clears OS_REG0 and the next start needs the gesture again.

A stuck key therefore costs 8 s on starts from power-on or an RK809 restart, and nothing on others; it never stops a start. The counter is not raised by the 8 s.

## 5. Guard, counter, marker and option (d)

- The key is read after TF-A and the SPL guard have run, so it changes no guard decision. The gesture start is the first counted start (OS_REG7 `0x57565401`); the soft reset into download mode is not counted, because the TPL returns to the BootROM before `tpl_board_init` increments OS_REG7.
- The marker is not touched. After a rescue that zeroes sector 64 (`zero64` of the [rescue](open-boot-chain-rescue.md)), the vendor chain from copy 2 boots; under it `confirm_chain` clears the left `0x57565401`.
- Option (d) and the other download paths of the SPL are unchanged.
- After `disarm` (the marker zero), an RK809 restart loop is covered only by the loader's tries (section 6 of the write procedure); each of those starts is a first start, so the gesture works in such a loop.
- The vendor chain's own BOOT handling (from copy 2, after any guard) is unchanged.

## 6. Using it

Only with the panel opened, which is never planned ([rescue](open-boot-chain-rescue.md)): hold BOOT, then connect micro-USB to the Mac (the board runs from it); keep holding about 3 s, release, press BOOT once more for about half a second, release. Everything after the first press must happen within about 8 s of U-Boot proper's first sample, which comes about 1-2 s after power-on **[A]**, not measured: a start from power-on to U-Boot proper has never been timed on this panel. Start `obc-rescue.sh --run` before plugging in, as its procedure says; with no watchdog in Maskrom, `copy1` and `head` work as well as `zero64`. If the panel boots instead, the gesture was missed: unplug and try again.

## 7. Tests

- `tools/obc/test-boot-key.sh` (CI, step "Test the BOOT key gesture"): the real `boot_key.c` from the patch against a simulated SARADC, OS_REG7, `CRU_GLB_RST_ST` and clock; 23 cases, among them the released key (one sample, no delay), the stuck key and the ADC reading 0 (normal start after the window), an ADC error, a mid-scale input, a slow drift, a hold and one release, a gesture finished after the window, bounces, and every start other than the first. Shown to fail when the start check, the early exit or the second press is removed.
- `tools/obc/test-boot-key.sh U-BOOT-TREE` (CI, after the build) also compiles upstream `boot_mode.c` from the built tree and runs `setup_boot_mode()` itself: a stuck key returns with OS_REG0 `BOOT_NORMAL` and no reset, so the normal start follows; the gesture sets `BOOT_BROM_DOWNLOAD` and resets.
- CI, ELF checks: U-Boot proper has `board_late_init`, `setup_boot_mode`, `rockchip_dnl_key_pressed` and `wv_key_gesture`, and still no eMMC write, watchdog, rockusb, fastboot, UMS or gadget registration symbol; the TPL and SPL have no `wv_key_*` and no ADC symbol.
- Not tested on hardware: the SARADC read in U-Boot proper, the gesture, the soft reset into Maskrom, the timing of the start. Without opening the panel, only the released path can be shown: a `kexec` trial of the new `u-boot.bin` as in [trial 7](open-boot-chain-write.md#3a-trial-7-the-production-u-bootbin-by-kexec), with OS_REG7 set to `0x57565401` beforehand (a volatile register) so that the key is read, would show the SARADC probe and one sample in U-Boot proper and a start that boots on. That and the `smatek` write are panel steps: they need Jakub's sentence and a Fable GO through the coordinator.

Way back after a deployment: write the previous `u-boot.itb` (`7239bcde…a904`) to `smatek`, or the way back of the write procedure to the vendor chain.

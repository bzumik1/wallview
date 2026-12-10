# Writing the BOOT key's `u-boot.itb` to the dev panel

Status 2026-12-10: the command is built and host-tested (PR #295), nothing is written. This is the plan for one write alone: the `u-boot.itb` with the [BOOT key](open-boot-chain-boot-key.md) to `smatek`. The marker, the header of copy 1 and the way back are those of the [write procedure](open-boot-chain-write.md), whose conventions apply (detached `--write`, pinned hashes, panel lock, sysrq guard for planned reboots, plug `switch.zasuvka` always back on). Dev panel only.

Labels: **[P]** proven on this panel, **[S]** stated by source code, **[A]** assumed.

## 1. What gets written

| Where | What | Command |
|---|---|---|
| sector 64 | zero, later the header of the same `idbloader.img` again | `s1`, `arm` |
| `smatek`, 1259 sectors from 5850112 | the new `u-boot.itb`, `a8d8fe020c2aeac06aa31eed1682fe2745911d97a0ea80315b417e41cd101108` (644608 bytes) | `smatek` |
| last sector of `smatek` | the marker `TRIL` | `arm`, `rearm` |

The proven `u-boot.itb` is `7239bcde182e3f456c96467d3b8918bc911a052f42e94a292f4ec858085da904` (1256 sectors). The idbloader body (sectors 65 and up) and ID block copies 2-5 are not written. After a return to the proven file the last 3 sectors of the new one stay behind it; the FIT's own size ends before them, so nothing reads them.

`obc-stage.sh smatek BACKUP SHA IDB SHA ITB SHA` writes `u-boot.itb` and nothing else. It stops before the write unless the file has one of the two pinned hashes, copy 2 equals the backup, sector 64 is zero and the body on disk is that of a pinned `idbloader.img`. It says whether `smatek` held this file before, so a write that was cut off is reported and can be run again. `arm` and `verify` take both files. `s2` takes only the proven one, so a guard-first start of a new `idbloader.img` never also brings a new `u-boot.itb`.

## 2. The order, and why

From the running, confirmed open chain: **`s1`, `smatek`, `verify`, `arm`, then the first restart.** No planned restart in between.

With sector 64 zero the BootROM boots vendor copy 2 [P, S1, S2 and S5], and the vendor chain reads neither `smatek` nor the marker. So during the whole write of `smatek` no start can load it. The other order, writing `smatek` under a live header, would need the SPL to find the damage and its guard to act for reason 3 (a FIT that does not load), a path that has never run on the panel. Both orders end in copy 2, so this one only removes a step that could fail.

The price: from `s1` to the end of `arm` copy 2 is the only ID block that starts. The open chain has the same dependency in every guard, and each of the three commands compares copy 2 with the backup before it writes. The time is minutes.

### A power cut at every point

The body and copies 2-5 are the same in every row: body whole, copies intact, so the vendor chain from copy 2 is whole in every row. The kernel most likely writes the block device in 4 KiB blocks, so a write of sector 64 also rewrites sectors 65-71 with the bytes they hold **[A]**. That was the same in every `s1` and `arm` so far.

| Cut | Sector 64 (copy 1) | Marker | `smatek` | Next start | Then |
|---|---|---|---|---|---|
| before `s1` | header | `zero`, `TRIL` or `WTRY` | proven | open chain with the proven file; with `WTRY` the guard and vendor copy 2 | from the start |
| during the write of sector 64 in `s1` | old or zero; a sector torn in itself is not expected from an eMMC **[A]** | as before | proven | as the row above or below | `state` |
| after `s1` | zero | as before | proven | vendor copy 2 | go on with `smatek` |
| during `smatek` | zero | as before | part new, part old | vendor copy 2, which does not read it | `smatek` again |
| after `smatek`, during `verify` | zero | as before | new | vendor copy 2 | go on with `verify` |
| in `arm`, after the marker | zero | `TRIL` | new, compared with the pinned file | vendor copy 2 | `arm` again |
| in `arm`, during the header | zero or whole | `TRIL` | new, compared | vendor copy 2, or the first open start as planned | `state` |
| after `arm`, before the first restart | header | `TRIL` | new, compared | the first open start, but OS_REG8 and 9 may not hold 0 from step 6 | judge the chain as in section 5, then `rearm` and step 6 again |
| first start, before the SPL writes the marker | header | `TRIL` | new | the first open start again | section 5 |
| first start, after the SPL writes the marker, up to `rearm` | header | `WTRY` | new | the guard zeroes sector 64 and the marker, vendor copy 2 | parked; `arm` again only after the cause is known |
| after `rearm` | header | `TRIL` | new | open chain with the new file | section 5 |

After any unplanned start first read `state` and `verify` with both `u-boot.itb` files, then go on from the row that fits. The later steps run the same way from Linux on the vendor chain. `/tmp` is empty then, so copy the kit again and compare its hashes.

### A write error in the middle

`smatek` stops with `write of … failed` or `read-back of … differs`, keeps its reboot hold, and has changed only `smatek`. Sector 64 is zero, so the next start is vendor copy 2.
1. No restart. `state` must show header `zero`, copy 2 `valid`; read `dmesg` for MMC errors.
2. Copy 2 valid and no MMC error: `smatek` again, once.
3. A second error, or an MMC error in `dmesg`: stop, do not `arm`. The panel is in a state that starts (vendor copy 2). Report; the choice between the proven file and the vendor chain (section 6) is the coordinator's.
4. Copy 2 not valid: the stop procedure "Copy 2 is bad" of the write procedure. No restart.

An error in `s1` or `arm`: `state` first. Header `zero`: go on or `arm` again. Header `invalid`: `s1` again, then `state`; no restart while it reads `invalid`. Header `idbloader` after `arm` stopped, or a log without `EXIT`: the panel is armed. `verify $B $I $N` must read exactly as in step 6 (sector 64 and the body `idbloader`, the other ranges `backup`, `smatek: u-boot.itb`, marker `TRIL`); then go on at step 6. Anything else: `s1`, then `state`.

### Can the header be armed over a file that was not checked?

A header gets to sector 64 only through `arm`, `s2` or `way-back`.
- `arm` hashes the file it was given and compares it with the pins, then reads `smatek` with `O_DIRECT` after a flush and compares every sector with that file, and writes the marker and the header only if both match. It does this in its own process, whatever `smatek` reported. The host test damages the first, a middle and the last sector and cuts the write at four points; `arm` refuses each, with the new and with the proven file.
- `s2` writes and reads back the proven file itself before the header. `way-back` writes the vendor's body before the vendor's header.
- `smatek` ends with `fsync`, which flushes the eMMC's volatile cache when the kernel reports one (step 1 reads it).

What stays is a change of `smatek` after `arm` has read it. Nothing else writes there under the panel lock. If the flash loses a sector later, the SPL refuses the FIT, whose five images each carry a SHA-256 that the SPL checks [S], and takes the guard for reason 3 (not proven on the panel). If the SPL then hangs instead, the marker `WTRY` or the try counter leads to the guard.

## 3. Conditions before the write

1. Jakub's own sentence for this write, which accepts the residual fault of the BOOT key ([section 3](open-boot-chain-boot-key.md#3-design)): a contact that imitates the gesture leaves the panel in Maskrom until a power cycle.
2. Fable 5.2 GO and the Neon review of this plan, and the coordinator's run GO.
3. #135 and #295 merged, CI green on `main`, and the `u-boot.itb` of a build of merged `main` (Lima VM) has the pinned hash. Another hash: new pin, new review.
4. The proven `u-boot.itb`, the `idbloader.img` that is on the panel and the backup, with their hashes, on the Mac.
5. One of these entry states, read with `state` and `verify` before the lock. In both the panel runs the open chain with a confirmed start, or it is parked after one: vendor chain from copy 2, sector 64 zero, the body and the proven `u-boot.itb` on disk (B4 of the S2-S5 run). Parked, `s1` in step 4 writes the zero again and changes nothing.
   - **A**, before the DRAM 666 trial: the open chain at 333 MHz with `idbloader.img` `6c00ce4e…8b6f`. The trial's E1a then writes the proven `u-boot.itb` back with `s2`, so the BOOT key is gone until `smatek` runs again after the trial.
   - **B**, after E1b has passed with every `BAD` line classified and before E2a, or after the trial has ended: `idbloader.img` `7952d03a…954b` ([DRAM 666](https://github.com/bzumik1/wallview/pull/293)). From then on every `arm` and `verify` of the trial takes the new `u-boot.itb`; with the proven one they stop, and `smatek` with the proven one would remove the key. Before E2a the trial's plan needs that change and the new hash of `obc-stage.sh`, with a delta review.
   - Never between E2a and the end of E4, and never with a trial request pending: `OS_REG4` (`0xff010210`) reads 0.
6. `obc-stage.sh` is the one of merged `main`, and the run sheet pins its SHA-256 only after CI is green on that commit. State B needs the script merged with #293, the only one that takes both `idbloader.img` pins.
7. On the open chain the last start is confirmed (OS_REG7 0 and its `boot chain confirmed` line); in every case the slot `good`, `tries=0`, no install or other panel work, nobody in need of the panel for about 60 min.

Nothing here presses the button or opens the panel. The BOOT gesture is not a tested way back and must not be planned as one.

## 4. Steps

`$B`, `$I`, `$N` and `$P` stand for the backup, the `idbloader.img` on the panel, the new and the proven `u-boot.itb`, each followed by its full SHA-256. Every `--write` runs detached, its log must end with `EXIT 0` and have no `STOP` or `WARNING`. Before each one `sha256sum obc-stage.sh` must print the hash that the run sheet pins (condition 6).

| # | Do | Must show |
|---|---|---|
| 1 | Read-only, no lock: `state $I`, `verify $B $I $P`, `cat /sys/block/mmcblk0/queue/write_cache`, OS_REG4, OS_REG7, both slots, the plug | header `idbloader`, copy 2 `valid`, body `idbloader`, the other ranges `backup`, `smatek: u-boot.itb`; `write back`; both registers 0 (parked: header `zero`, and OS_REG7 may hold guard evidence `0x575647rr`); the marker is noted (it decides step 11) |
| 2 | #7 `Start`, panel lock, kit to the panel, hashes compared | every hash as on the Mac |
| 3 | dry runs of `s1 $B` and `smatek $B $I $N` | no `STOP`; `smatek` says sector 64 is not zero yet (parked: no such line), and 1259 sectors to 5850112-5851370 |
| 4 | `s1 $B`, then `smatek $B $I $N` | `wrote zero to sector 64 … read back`; `smatek before: NOT this u-boot.itb`; `wrote u-boot.itb to smatek: 1259 sectors … read back` |
| 5 | `verify $B $I $N`, then `arm $B $I $N` dry and with `--write` | sector 64 `zero`, body `idbloader`, other ranges `backup`, `smatek: u-boot.itb`; then `wrote marker TRIL`, `wrote idbloader header` |
| 6 | `verify $B $I $N`; write 0 to OS_REG8 (`0xff010220`) and OS_REG9 (`0xff010224`) and read them back | sector 64 `idbloader`, marker `TRIL`; both registers `0x00000000` |
| 7 | `reboot` with the sysrq guard | SSH within 10 min |
| 8 | lock, kit, hashes again; judge by section 5 | every line of section 5 |
| 9 | `rearm $B`; `verify $B $I $N`; OS_REG8 and OS_REG9 to 0 and read back | marker `TRIL`; both `0x00000000` |
| 10 | `sync`, plug off for at least 15 s, plug on; then as step 8 | every line of section 5, and `RK809 BUCK4_CMIN` `64` |
| 11 | End state: on an open chain that ran with the marker `zero` at step 1, `disarm`; otherwise `rearm $B`, or park (`s1 $B`, `reboot`) where the trial's plan wants it. `verify`, lock released, #7 `Done` | marker as chosen |

Never `disarm` before both starts have passed. While the marker is armed, a false gesture or a hang costs one power cycle and ends in vendor copy 2. With the marker zero, a fault that imitates the gesture on every power-on would stop in Maskrom every time.

## 5. Pass of a start

All of:
- SSH back within 10 min without a plug cycle that the step does not name; a new `boot_id`.
- `OS_REG8` is `0x574b1nnn` with `nnn` at least `0x300` (raw 768): the key code ran, outcome 1, and read the key as released. Expected about `0x574b13fd`.
- `OS_REG9` bits 31:24 (error) and 23:16 (step) are 0; bits 15:0, the time from TF-A in ms, are noted.
- Header `idbloader`, marker `WTRY`, copy 2 `valid`, `smatek: u-boot.itb` with `$N`.
- `CRU_GLB_RST_ST` bits 5:0 zero, and one line `boot chain confirmed: OS_REG7 was 0x57565401, now 0`.
- The slot `good`, `tries=0` within 15 min, no new error in `dmesg` from the eMMC.

Any other result, also a raw value below 768, outcome 0, 2, 3, 4 or 5, or an unwritten OS_REG8, means that the key does not work as built: section 6, no second try.

**No SSH after 10 min:** one plug cycle (off 15 s). If the SPL had written `WTRY`, the guard takes vendor copy 2; a start that stopped in Maskrom by a false gesture ends the same way. Still nothing after 10 more minutes: stop and tell Jakub. The TPL and SPL are the ones that have already run, so this write adds no new code before the guard.

## 6. Way back

- **To the proven `u-boot.itb`:** `s1 $B`, `smatek $B $I $P`, `verify $B $I $P`, `arm $B $I $P`, `reboot`, and the S3 pass list of the write procedure (OS_REG8 stays as it was written, the old file does not touch it). That start leaves the marker `WTRY`, so `rearm $B`, or `disarm` if the marker was `zero` at step 1; without it the next start takes the guard. If the panel came back on vendor copy 2, sector 64 is already zero: start with `smatek`.
- **To the vendor chain:** `way-back $B`, as in the write procedure. From the open chain first `s1 $B` and `reboot`.

## 7. What this write does not prove

The level of a pressed key, the gesture on the real button, the 8 s delay of a stuck key on a real start, Maskrom after the gesture and a USB download from it ([section 7](open-boot-chain-boot-key.md#7-tests)). Two starts show that the key reads released; they say nothing about how often a contact fault could imitate the gesture over the years.

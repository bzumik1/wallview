# Writing the BOOT key's `u-boot.itb` to the dev panel

Status 2026-12-10: the command is built and host-tested (PR #295), nothing is written. This is the plan for one write alone: the `u-boot.itb` with the [BOOT key](open-boot-chain-boot-key.md) and the 666 MHz fallback `0016` ([DRAM at 666 MHz on every start](dram-666-every-start.md), PR #297) to `smatek`. The marker, the header of copy 1 and the way back are those of the [write procedure](open-boot-chain-write.md), whose conventions apply (detached `--write`, pinned hashes, panel lock, sysrq guard for planned reboots, plug `switch.zasuvka` always back on). Dev panel only.

**When: after the DRAM 666 trial ([#293](https://github.com/bzumik1/wallview/pull/293)) has ended, and #295 merges only then** (coordinator, 2026-12-10). The trial runs #293's `obc-stage.sh` with its SHA-256 pinned and compares `smatek` with the proven `u-boot.itb` in every `arm` and `verify`; #295 changes the script, and this write changes the file. So the earlier windows, before the trial or between its stages E1b and E2a, are not used, also where the trial's plan still names one.

Labels: **[P]** proven on this panel, **[S]** stated by source code, **[A]** assumed.

## 1. What gets written

| Where | What | Command |
|---|---|---|
| sector 64 | zero, later the header of the same `idbloader.img` again | `s1`, `arm` |
| `smatek`, 1260 sectors from 5850112 | the new `u-boot.itb`, `cbc9332a75665ce3411e6841dfdeb1bf11648b356a1b5c0e7f17421a998f9b32` (645120 bytes) | `smatek` |
| last sector of `smatek` | the marker `TRIL` | `arm`, `rearm` |

The proven `u-boot.itb` is `7239bcde182e3f456c96467d3b8918bc911a052f42e94a292f4ec858085da904` (1256 sectors). The idbloader body (sectors 65 and up) and ID block copies 2-5 are not written. After a return to the proven file the last 4 sectors of the new one stay behind it; the FIT's own size ends before them, so nothing reads them.

`obc-stage.sh smatek BACKUP SHA IDB SHA ITB SHA` writes `u-boot.itb` and nothing else. It stops before the write unless the file has one of the two pinned hashes, copy 2 equals the backup, sector 64 is zero and the body on disk is that of a pinned `idbloader.img`. Like every command it first copies its input files into its own private directory, hashes the copies and from then on uses only them, so a file that changes or is cut short in `/tmp` while the command runs cannot reach the eMMC. It says whether `smatek` held this file before, so a write that was cut off is reported and can be run again. `arm` and `verify` take both files. `s2` takes the new one only if `smatek` already holds it whole, so a guard-first start of a new `idbloader.img` never also brings a new `u-boot.itb`. `s2` and `arm` refuse the `idbloader.img` that trains at 666 MHz on every start (`6c9de3f4…`) with the proven `u-boot.itb`, which lacks the fallback of `0016`. That file is written only after this plan; here the rule changes nothing.

## 2. The order, and why

From either entry state (section 3): **`s1`, `smatek`, `verify`, `arm`, then the first restart.** No planned restart in between.

With sector 64 zero the BootROM boots vendor copy 2 [P, S1, S2 and S5], and the vendor chain reads neither `smatek` nor the marker. So during the whole write of `smatek` no start can load it. The other order, writing `smatek` under a live header, would need the SPL to find the damage and its guard to act for reason 3 (a FIT that does not load), a path that has never run on the panel. Both orders end in copy 2, so this one only removes a step that could fail.

The price: from `s1` to the end of `arm` copy 2 is the only ID block that starts. The open chain has the same dependency in every guard, and each of the three commands compares copy 2 with the backup before it writes. The time is minutes.

### A power cut at every point

The body and copies 2-5 are the same in every row: body whole, copies intact, so the vendor chain from copy 2 is whole in every row. The kernel most likely writes the block device in 4 KiB blocks, so a write of sector 64 also rewrites sectors 65-71 with the bytes they hold **[A]**. That was the same in every `s1` and `arm` so far.

| Cut | Sector 64 (copy 1) | Marker | `smatek` | Next start | Then |
|---|---|---|---|---|---|
| before `s1` | header (parked: zero) | `zero`, `TRIL` or `WTRY` | proven | open chain with the proven file; with `WTRY` the guard and vendor copy 2 (parked: vendor copy 2) | from the start |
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

### The two files together, and the way back from each state

This table also covers the time after the later write of the 666 MHz `idbloader.img` (P1 of [DRAM at 666 MHz on every start](dram-666-every-start.md#4-run-plan)). Names: `$I` the older `idbloader.img` that trains at 333 MHz (`7952d03a…` or `6c00ce4e…`), `$F` the 666 MHz one, `$N` the `u-boot.itb` with the fallback, `$P` the proven one.

| Body on disk | `smatek` | How it gets there | `arm` takes | To the open chain at 333 MHz | To the vendor chain |
|---|---|---|---|---|---|
| `$I` | `$P` | today, after the trial | `$I $P` | it is that chain | `way-back` |
| `$I` | part of `$N` or `$P` | a cut in `smatek` | nothing | `smatek $I` with either file, `arm` | `way-back` |
| `$I` | `$N` | this write | `$I $N` | it is that chain; or `smatek $I $P`, `arm` | `way-back` |
| part of `$F` | `$N` | a cut in `s2 $F $N` | nothing | `s2 $I $N` or `s2 $I $P` | `way-back` |
| `$F` | `$N` | P1 and later | `$F $N` | `s2 $I $N` or `s2 $I $P` | `way-back` |
| `$F` | part of `$N` or `$P` | a cut in `smatek` under that body | nothing | `s2 $I $P` | `way-back` |
| `$F` | `$P` | only `smatek $F $P`, which no plan names | **nothing**: without the fallback `$F` is refused | `smatek $F $N` and `arm $F $N` back to 666 MHz, or `s2 $I $P` | `way-back` |
| part of `$I` | `$P` or `$N` | a cut in `s2 $I …` | nothing | the same `s2` again | `way-back` |
| the vendor's, whole or part | any | `way-back`, also cut off | nothing, `smatek` refuses too | `s2 $I $P`; if copy 1 is the whole vendor image, its header is live: `s1` first | `way-back` (again) |

- `s2`, `smatek` and `arm` need sector 64 zero, `way-back` zeroes it itself. **From a live header of `$F` first `s1` and `reboot`, then the row from the vendor chain**, so that nothing is written from a Linux whose DRAM rate may be the fault. From a live `$I`, at 333 MHz, `s1` alone is enough. `s1` depends on neither file. After a failed test at 666 MHz the FAIL rules of [P2](dram-666-every-start.md#p2-the-first-666-mhz-start-from-power-on) go first.
- In every row with sector 64 zero the next start is vendor copy 2, so each row can wait.
- `s2` ends with the marker `WTRY`: the next start runs the guard and returns to vendor copy 2, and `arm` with the same pair then starts the open chain.
- `s2 $I $P` is the row that works from everywhere, because it writes both files whole. `s2 $I $N` needs `smatek` to hold `$N` whole.
- `test-obc-stage.sh` runs `s2 $I $P` with `arm` and `way-back` from six states of `$F`: live, parked, without the fallback, `smatek` cut, body cut over `$N` and over `$P`, each with the marker zero, `TRIL` and `WTRY`. Where `smatek` holds `$N` it runs `s2 $I $N` with `arm` as well.

### A write error in the middle

`smatek` stops with `write of … failed` or `read-back of … differs`, keeps its reboot hold, and has changed only `smatek`. Sector 64 is zero, so the next start is vendor copy 2.
1. No restart. `state` must show header `zero`, copy 2 `valid`; read `dmesg` for MMC errors.
2. Copy 2 valid and no MMC error: `smatek` again, once.
3. A second error, or an MMC error in `dmesg`: stop, do not `arm`. The panel is in a state that starts (vendor copy 2). Report; the choice between the proven file and the vendor chain (section 6) is the coordinator's.
4. Copy 2 not valid: the stop procedure "Copy 2 is bad" of the write procedure. No restart.

### A write error in `s1`, `arm` or `rearm`

This is for steps 4, 5, 9, 11 and section 6, when the log has `write of … failed`, `read-back of … differs`, a `STOP` after a `wrote …` line, or no `EXIT`. The command keeps its reboot hold (900 s). Any other `STOP` came before the first write: find the cause, nothing has changed.

1. No restart, no plug cycle, no further write to the boot area. Read `state` and `dmesg`.
2. Copy 2 not `valid`: the stop procedure "Copy 2 is bad" of the write procedure. It starts with the health supervisor switched to logging only.
3. An MMC error in `dmesg`: no second try. Stop as below.
4. Otherwise the first row that fits, and each command is repeated at most once:

| Stopped | `state` shows | Do |
|---|---|---|
| `s1` | header `zero` | `verify` must show sector 64 `zero` and sectors 1088-16383 `backup` (`state` reads only the first sector of copy 2, and the next command may be `reboot`); then go on with the next command. Anything else: stop as below |
| `s1` | any other header | `s1` again |
| `arm` | header `zero` | `arm` again, whatever the marker |
| `arm` | header `idbloader` | the panel is armed: `verify $B $I` with the file that `arm` got must read exactly as in step 6, with the marker `TRIL`; then go on at step 6. Anything else: `s1`, then `state` |
| `arm` | header `invalid` or `other-valid` | `s1`, then `state`; with header `zero`, `arm` again |
| `rearm` | marker `TRIL` | `verify $B $I` with the file that is in `smatek` must read as in step 9; then go on where the command stood |
| `rearm` | marker `WTRY`, `zero` or `other` | `rearm` again. No `reboot` and no plug cycle before `verify` shows `TRIL`: with `WTRY` the next start takes the guard, with `zero` only the try counter would protect it, and `other` can be either of these or `TRIL` for the SPL, which reads only the first word |

**Stop** (an MMC error, a second error, or a state that no row names): no restart. With the header `zero` the next start is vendor copy 2, so the panel may wait as it is. With any other header switch the supervisor to logging only before the 900 s end, because the hold expires by itself: step 1 of "Copy 2 is bad" in the write procedure (`touch /data/wallview/health-off /run/wallview/health-off-persistent`, the check a minute later, and how to undo it). This matters most while the header reads `invalid`: what the BootROM does with it has never been tried **[A]**. Then report; what follows is the coordinator's decision, with Jakub if the header is `invalid`.

### Can the header be armed over a file that was not checked?

A header gets to sector 64 only through `arm`, `s2` or `way-back`.
- `arm` copies the files it was given into its private directory, hashes the copies and compares them with the pins, then reads `smatek` with `O_DIRECT` after a flush and compares every sector with that copy, and writes the marker and the header only if both match. It does this in its own process, whatever `smatek` reported. The host test damages the first, a middle and the last sector and cuts the write at four points; `arm` refuses each, with the new and with the proven file. It also changes the backup, the `idbloader.img` and the `u-boot.itb` right after their hash, which changes nothing on disk, and cuts each copy short, which stops `arm` and `smatek`.
- `s2` writes and reads back the `u-boot.itb` it was given before the header, and takes the new one only if `smatek` holds it already. `way-back` writes the vendor's body before the vendor's header.
- `smatek` ends with `fsync`, which flushes the eMMC's volatile cache when the kernel reports one (step 1 reads it).

What stays is a change of `smatek` after `arm` has read it. Nothing else writes there under the panel lock. If the flash loses a sector later, the SPL refuses the FIT, whose five images each carry a SHA-256 that the SPL checks [S], and takes the guard for reason 3 (not proven on the panel). If the SPL then hangs instead, the marker `WTRY` or the try counter leads to the guard.

## 3. Conditions before the write

1. Jakub's own sentence for this write, which names the file `cbc9332a…9b32` with both changes, the BOOT key and `0016`, and accepts the residual fault of the BOOT key ([section 3](open-boot-chain-boot-key.md#3-design)): a contact that imitates the gesture leaves the panel in Maskrom until a power cycle. The same sentence names [P0](dram-666-every-start.md#p0-the-fallback-of-u-boot-proper-before-write-3), the one start at 666 MHz after this write that is meant to fail and to fall back.
2. Fable 5.2 GO and the Neon review of this plan, both also for `0016` and for the changed `s2` and pins of `obc-stage.sh`, and the coordinator's run GO.
3. The DRAM 666 trial has ended: its #7 `Done` after E4, or after the FAIL that ended it, and nothing of it is pending (`OS_REG4`, `0xff010210`, reads 0). Then #135, #293, #295 and #297 are merged and the tree of `main` is the reviewed one ([gate 2](dram-666-every-start.md#4-run-plan) has the rule and the two checks); CI green on `main`, and the `u-boot.itb` of a build of merged `main` (Lima VM) has the pinned hash. Another hash: new pin, new review.
4. On the Mac, with their hashes: the new and the proven `u-boot.itb`, the `idbloader.img` that is on the panel, and the backup.
   The [PSCI reset](#the-psci-reset-before-the-write) has passed: from this write on every restart by the loader kernel depends on it.
5. The `idbloader.img` on the panel is a pinned one that has had a confirmed open start with the proven `u-boot.itb`: `7952d03a…954b` after a PASS of the trial's E1b, or `6c00ce4e…8b6f` (S3). A trial that ended before that leaves an `idbloader.img` this write must not build on: first back to `6c00ce4e…8b6f` with `s2` and an open start, or no write. One of these entry states, read with `state` and `verify` before the lock:
   - **Parked** (B4, how the trial ends): the vendor chain from copy 2, sector 64 zero, the body of that `idbloader.img` and the proven `u-boot.itb` on disk. `s1` in step 4 then writes the zero again and changes nothing. A marker that reads `zero` here was cleared by the guard; it does not mean that the panel had been disarmed.
   - **Running**: the open chain at 333 MHz with a confirmed start, if the coordinator has brought the panel back to it after the trial.
6. `obc-stage.sh` is the one of merged `main`, and the run sheet pins its SHA-256 only after CI is green on that commit. No script of an earlier commit takes this `u-boot.itb`.
7. On the open chain the last start is confirmed (OS_REG7 0 and its `boot chain confirmed` line); in every case the slot `good`, `tries=0`, no install or other panel work, nobody in need of the panel for about 60 min.

Nothing here presses the button or opens the panel. The BOOT gesture is not a tested way back and must not be planned as one.

### The PSCI reset before the write

`0016` acts on every start: it takes the RK809 restart handler out of the loader kernel's device tree, so a panic or `reboot -f` of that kernel goes through the PSCI reset of TF-A v2.15. That path has never run on the panel ([why, and what is known](dram-666-every-start.md#the-psci-reset-of-tf-a)). The proven `u-boot.itb` holds the same TF-A, byte for byte, so the test comes first, as a stage with its own panel lock, #7 `Start` and `Done`. It writes nothing but the marker.

**Before it:** the open chain at 333 MHz with `$I` and `$P` and a confirmed start (parked: `arm $B $I $P`, `reboot`, the S3 pass list), from a `reboot` or a plug cycle, so that `CRU_GLB_RST_ST` bits 5:0 read zero before run 1 (later runs may start from `0x01`; a watchdog would add bit 3, the RK809 clears all). The booted slot runs an image with kernel patch `0011` and the matching initramfs, installed by the coordinator from merged `main`, `good`, `tries=0`; the other slot is good as well. The same image writes the field `tries=` into the boot record (since e1a933a6, #87), which [P0](dram-666-every-start.md#p0-the-fallback-of-u-boot-proper-before-write-3) reads, so it stays in the booted slot until P0 has run. `OS_REG7` reads 0.

1. Lock, kit, hashes. `cat /sys/kernel/reboot/mode` reads `warm`. Another word: stop, the image is not the one meant. Before run 1 note the marker: step 11 of section 4 needs that one.
2. `rearm $B`, then `verify $B $I $P`: sector 64 `idbloader`, marker `TRIL`. Note `boot_id`.
3. `sync`, then the restart of the run. Judge it, and go back to step 1 for the next run.

| Run | Restart | New in it |
|---|---|---|
| 1 | `echo b > /proc/sysrq-trigger` | the PSCI call through TF-A v2.15; the eMMC is not shut down, as in a panic |
| 2 and 3 | `reboot -f` | the BootROM reads an eMMC that Linux has shut down |

- **PASS of a run:** SSH back within 10 min without a plug cycle, a new `boot_id`, `CRU_GLB_RST_ST` bits 5:0 = `0x01` (the software reset alone; the watchdog would set bit 3), one line `boot chain confirmed: OS_REG7 was 0x57565401, now 0`, header `idbloader`, marker `WTRY`, copy 2 `valid`, DPLL 664 MHz (333 MHz DRAM), the slot `good` and `tries=0` within 15 min, no eMMC error in `dmesg`. Note the time to SSH, and `R` and `L` as below. The stage passes with three of three.
- **Times for P0.** Take `T=$(now)` on the Mac right before the restart command is sent. After the start, with `panel` as in P0, repeat the second line until it took 1 s at most:

  ```sh
  now() { perl -MTime::HiRes=time -e 'printf "%.1f\n", time'; }
  a=$(now); up=$(panel 'cut -d" " -f1 /proc/uptime'); b=$(now); echo "$a $b $up $T" | awk '{ printf "took %.1f s, R=%.1f\n", $2 - $1, $2 - $3 - $4 }'
  panel 'm=$(grep -l "^PARTNAME=misc$" /sys/class/block/*/uevent | cut -d/ -f5); dd if=/dev/$m bs=512 skip=2048 count=1 2>/dev/null | head -n 1'
  ```

  `R` is the time from the reset to the slot's kernel with 333 MHz training. It is too high by the time of the two connections, about 2 s at most. The last line prints `WALLVIEW-LOG stage=loader label=loader-tries-1 uptime=…`; `L` is that uptime, how long the loader kernel ran before it loaded the slot. Note both for each run. The values of run 1 go into [P0's sheet](dram-666-every-start.md#the-expected-time), because `reboot -f` first shuts the devices down. They do not judge this stage.
- **Any other result is a FAIL of the stage, no repeat:**

| What is seen | What happened | State |
|---|---|---|
| back by itself on the open chain, bit 3 set, `was 0x57565401` | PSCI hung before the SPL, the watchdog ended it | open chain, marker `WTRY` |
| back by itself on the open chain, bit 3 set, `was 0x57565402` | the reset worked, the start after it hung before the SPL wrote the marker | open chain, marker `WTRY` |
| back by itself on the vendor chain, header and marker zero, `OS_REG7` `0x575647rr` | the reset reached the SPL, so PSCI worked; the open start after it hung, the watchdog and the guard ended it | already parked, no `s1` |
| back by itself, bits 5:0 zero | the RK809 restarted, the PSCI path did not run | open chain, marker `WTRY` |
| no SSH after 10 min | a hang, or Maskrom | one plug cycle (off 15 s), no waiting for the watchdog, which may need about 18 min here |

- **What the plug cycle starts:** marker still `TRIL`, so the reset never got to the SPL: the open chain. `WTRY`: the guard and vendor copy 2. Header already zero: vendor copy 2. All three are known starts. No SSH 10 min after that: stop, no further cycle, tell Jakub. The panel is not opened.
- **After a FAIL** this write does not run with `cbc9332a…`. The images with `0011` stay usable on the vendor chain, where they restart through the RK809 as before. On the open chain an unplanned restart may then need a person at the plug, so park the panel (`s1 $B`, `reboot`; nothing to do if it is parked already) until it is decided.
- **End:** go on with step 1 of section 4, or `rearm $B`, or park, whichever the run GO names.

Not covered: the same call by the loader kernel, after `0016` has changed its device tree [S].

## 4. Steps

`$B`, `$I`, `$N` and `$P` stand for the backup, the `idbloader.img` on the panel, the new and the proven `u-boot.itb`, each followed by its full SHA-256. Every `--write` runs detached, its log must end with `EXIT 0` and have no `STOP` or `WARNING`. Before each one `sha256sum obc-stage.sh` must print the hash that the run sheet pins (condition 6).

| # | Do | Must show |
|---|---|---|
| 1 | Read-only, no lock, with `obc-stage.sh`, `$B`, `$I` and `$P` copied to `/tmp` for it and their hashes compared: `state $I`, `verify $B $I $P`, `cat /sys/block/mmcblk0/queue/write_cache`, OS_REG4, OS_REG7, both slots, the plug | header `idbloader`, copy 2 `valid`, body `idbloader`, the other ranges `backup`, `smatek: u-boot.itb`; `write back`; both registers 0 (parked: header `zero`, and OS_REG7 may hold guard evidence `0x575647rr`); the entry state and the marker are noted (both decide step 11 and the way back) |
| 2 | #7 `Start`, panel lock, the whole kit to the panel, all hashes compared, also of the files of step 1 | every hash as on the Mac |
| 3 | dry runs of `s1 $B` and `smatek $B $I $N` | no `STOP`; `smatek` says sector 64 is not zero yet (parked: no such line), and 1260 sectors to 5850112-5851371 |
| 4 | `s1 $B`, then `smatek $B $I $N` | `wrote zero to sector 64 … read back`; `smatek before: NOT this u-boot.itb`; `wrote u-boot.itb to smatek: 1260 sectors … read back` |
| 5 | `verify $B $I $N`, then `arm $B $I $N` dry and with `--write` | sector 64 `zero`, body `idbloader`, other ranges `backup`, `smatek: u-boot.itb`; then `wrote marker TRIL`, `wrote idbloader header` |
| 6 | `verify $B $I $N`; write 0 to OS_REG8 (`0xff010220`) and OS_REG9 (`0xff010224`) and read them back | sector 64 `idbloader`, marker `TRIL`; both registers `0x00000000` |
| 7 | `reboot` with the sysrq guard | SSH within 10 min |
| 8 | lock, kit, hashes again; judge by section 5 | every line of section 5 |
| 9 | `rearm $B`; `verify $B $I $N`; OS_REG8 and OS_REG9 to 0 and read back | marker `TRIL`; both `0x00000000` |
| 10 | `sync`, plug off for at least 15 s, plug on; then as step 8 | every line of section 5, and `RK809 BUCK4_CMIN` `64` |
| 11 | End state: `disarm` only if at step 1, or before run 1 of the PSCI stage if that came first, the panel ran the open chain with the marker `zero`. Otherwise, so always after a parked entry, `rearm $B` or park (`s1 $B`, `reboot`), whichever the run GO names. `verify`, lock released, #7 `Done`. Next is [P0](dram-666-every-start.md#p0-the-fallback-of-u-boot-proper-before-write-3), the one 666 MHz start that the new file has to end; it is a stage of its own | marker as chosen |

Never `disarm` before both starts have passed. While the marker is armed, a false gesture or a hang costs one power cycle and ends in vendor copy 2. With the marker zero, a fault that imitates the gesture on every power-on would stop in Maskrom every time.

## 5. Pass of a start

All of:
- SSH back within 10 min without a plug cycle that the step does not name; a new `boot_id`.
- `OS_REG8` is `0x574b1nnn` with `nnn` from `0x300` to `0x3ff` (raw 768 to 1023, the most a 10-bit converter gives): the key code ran, outcome 1, and read the key as released. Expected about `0x574b13fd`.
- `OS_REG9` bits 31:24 (error) and 23:16 (step) are 0; bits 15:0, the time from TF-A in ms, are noted.
- Header `idbloader`, marker `WTRY`, copy 2 `valid`, `smatek: u-boot.itb` with `$N`.
- `CRU_GLB_RST_ST` bits 5:0 zero, and one line `boot chain confirmed: OS_REG7 was 0x57565401, now 0`.
- The slot `good`, `tries=0` within 15 min, no new error in `dmesg` from the eMMC.

The reset bits and the `0x57565401` also show that the fallback of `0016` did not end the start: it would leave bit 3 set and the counter at 2. It looks at OS_REG5, which the RK809 restart of step 7 and the plug cycle of step 10 clear [P, M1].

One exception, after step 7 only, and only if **all** of this holds: the open chain, header `idbloader`, marker `WTRY`, `CRU_GLB_RST_ST` bits 5:0 not zero, the line `OS_REG7 was 0x57565401`, and `OS_REG8` still `0x00000000` as step 6 wrote it. Then the planned restart did not go through the RK809 (a shutdown that hung and was ended by the sysrq guard or the watchdog), and the new file skipped the key, as it must after such a reset. That says nothing about the key: find the cause of the hang, then `rearm $B` and steps 6 and 7 once more. `OS_REG8` `0x574b0nnn`, a counter above 1 or vendor copy 2 means that the new file itself hung: section 6.

Any other result, also a raw value below 768, outcome 0, 2, 3, 4 or 5, or an unwritten OS_REG8, means that the key does not work as built: section 6, no second try.

**No SSH after 10 min:** one plug cycle (off 15 s). If the SPL had written `WTRY`, the guard takes vendor copy 2; a start that stopped in Maskrom by a false gesture ends the same way. Still nothing after 10 more minutes: stop and tell Jakub. The TPL and SPL are the ones that have already run, so this write adds no new code before the guard.

## 6. Way back

- **To the proven `u-boot.itb`:** `s1 $B`, `smatek $B $I $P`, `verify $B $I $P`, `arm $B $I $P`, `reboot`, and the S3 pass list of the write procedure (OS_REG8 stays as it was written, the old file does not touch it). That start leaves the marker `WTRY`, and without another command the next start takes the guard. The end state is that of step 11: `disarm` only under the condition given there; otherwise `rearm $B` or park (`s1 $B`, `reboot`). A panel that entered parked is never disarmed here, although its marker read `zero` as well. If the panel came back on vendor copy 2, sector 64 is already zero: start with `smatek`. A panel that entered parked and is to stay parked needs no `arm`: with sector 64 zero `smatek $B $I $P` and `verify $B $I $P`; if it came back on the open chain, `s1 $B` before them and `reboot` after them.
- **To the vendor chain:** `way-back $B`, as in the write procedure. From the open chain first `s1 $B` and `reboot`.

## 7. What this write does not prove

The whole list is in [section 7 of the design](open-boot-chain-boot-key.md#7-tests). In short:
- **Only a press would show:** the level of a pressed key, the gesture on the real button, the 8 s delay of a stuck key on a real start, Maskrom after the gesture and a USB download from it.
- **The soft reset of the gesture:** whether it stops the running watchdog, and if not, whether `zero64` fits into the about 10 s that are then left.
- **The second try:** whether 15 s without power clear an OS_REG7 that is not 0. Before the plug cycle of step 10 it already reads 0.
- **The starts that skip the key:** steps 7 and 10 are both first starts. Nothing here starts the new file by a watchdog reset and reads OS_REG8 and 9 after it. [P0](dram-666-every-start.md#p0-the-fallback-of-u-boot-proper-before-write-3) does, right after this write.
- **The vendor chain after the new file:** whether it ignores what the new `u-boot.itb` leaves in OS_REG0, 8 and 9 when the guard takes copy 2 without a power cycle. No step runs that on purpose.
- **The fallback of `0016`:** it ends only a 666 MHz start after an unconfirmed one, and none happens here. [P0](dram-666-every-start.md#p0-the-fallback-of-u-boot-proper-before-write-3) runs it on the panel as the next stage, with one trial request and an open try, while a plug cycle still leads to 333 MHz; P3 repeats it after a power-on. **Result of P0: open.** After a PASS this line says so, with the date and the kernel start.
- **A restart by the loader kernel:** on every start `0016` also takes the RK809 restart handler out of the loader's device tree. A panic or `reboot` of that kernel then goes through PSCI in TF-A v2.15. [The test before the write](#the-psci-reset-before-the-write) runs that reset from a slot, not from the loader kernel. If it hangs, the watchdog ends it, after up to about 18 min [S], or a plug cycle does.
- **Other panels and other power:** one unit, on its mains supply. A rescue would run it from micro-USB.

Two starts show that the key reads released; they say nothing about how often a contact fault could imitate the gesture over the years.

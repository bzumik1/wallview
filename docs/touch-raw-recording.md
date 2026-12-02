# Touch controller: read-only recording of raw frames

Read-only recording of raw sensor frames from the development panel's Hynitron CST226SE, so that the touch firmware
simulator (issue #67, phase 1 of #66) can replay real data and be validated against the real chip. Nothing here writes
the controller's flash or talks to its boot loader; image S (checksum `0x42098f28`) is on the chip before, during and
after every batch.

Status: tool, guard and tests written and passing offline (section 6); not yet run on the panel. The plan was reviewed
in three rounds (senior embedded firmware, touch sensing, verification, licensing; all "safe after fixes", fixes
applied). The tool and the guard get their own review before any panel window. Section numbers `§n` refer to
[touch-firmware.md](touch-firmware.md); "readonly" refers to [touch-readonly-probes.md](touch-readonly-probes.md), the
model for this session. Tags: **[C]** confirmed, **[I]** inferred, **[U]** unknown.

Rules for the session: no flash write; no boot-loader traffic of any kind (no `A0` byte, no `D1 0E`, no
`boot-checksum`); nothing changed after a reset; an automatic way back that needs nobody at the panel; recordings stay
in `local/` (only the tool, this format and a manifest are committed).

## 1. What the controller provides

### 1.1 Mode entry and the polled dump

The flash handler passes `reg & 0xff` of `0xD100-0xD120` to `d1xx_dispatch` `0x8a28` (a `switch8` over 33 entries,
table `0x8a46`) **[C]**: index `0x0A` → mode 1, `0x0C` → mode 4, `0x0D` → mode 5, `0x09` → mode 0 and
`0x40000200 |= 0x20`. For modes 1-6, `0x8afe-0x8b18` clear bit 5 of `0x40000200` (watchdog reset enable **[I]**) and,
if bit 7 of `0x40000000` reads set, write `0xD0, 0x50, 0x10` to it (G-AFE-3). The dispatcher stores only to RAM,
`0x40000200`, `0x40000000` and, for `D1 02` only, AIRCR.

`publish` calls the hook `0x887a` in modes other than 0 **[C]**: modes 1 and 5 offer a dump when `dump_divider`
`0x20000a68` ≥ 2 (then 0), otherwise increment it, and return without a report; mode 4 offers once and becomes mode 3.
The divider has no initialising write, so the first offer after a reset comes after 1-3 frames **[U]** value.

The dump `0x86aa` **[C]**: flag bit 6 (IRQ4 then only flags events), INT high (`0x873a`), then `i2c_poll_cmd`
`0x85cc` waits for the two request bytes `80 01` with one budget of 100000 passes (33.07 ms measured without a host,
readonly 12.1); anything else ends the offer without a dump. On a match, `i2c_poll_tx` `0x8534` sends the stream in
six chunks, answering every bus event as a byte request (up to 200000 passes for the first event, 100000 per byte);
at the end INT goes low (`0x8866`). Every wait is bounded; an abandoned read stalls the chip at most about 231 ms. The
frame loop drives INT only in modes 0 and 2 (`0x0362-0x038a`), so in modes 1, 4, 5 INT is high only during an offer
and, after a switch from mode 0, from the switch until the first offer ends: that first offer shows no rising edge.

The host writes `80 01`, STOP, then reads the whole stream in one transfer, the bus sequence of the public Hynitron
driver (GPL-2.0; only the sequence is taken, no code) **[I]**.

### 1.2 Per mode

| | Mode 1 (`D1 0A`) | Mode 5 (`D1 0D`) | Mode 4 (`D1 0C`) | Mode 0 (after reset) |
|---|---|---|---|---|
| Content **[C]** | 270 bytes: `map_hist1` (104 nodes, last unfiltered conversion), 104 zero bytes, 4 diagnostic bytes (0, 0, 0, `detect_thr`), 42 statistics bytes from `0x200008be`, `listen_noise` 8, `listen_mean` 8 | 270 bytes: `raw_diff` low bytes (104), high bytes (104), 4 diagnostic bytes, 42 bytes from `0x20000896`, `listen_noise`, `listen_mean` | 152 bytes: `comp_map` 104, an 11-byte AFE snapshot (`b4 00 40` from the configuration, then five registers read back from the hardware), 8 bytes `0x20000904`, `line_cal` 13, `listen_noise`, `listen_mean` | the report at `0xD000` (28 bytes, as the kernel driver reads it), then `D0 00 AB` |
| Meaning | rows not converted in a frame keep the previous frame's value (parity scan) | difference after `0xd0ba` and `0x068a`; unconverted rows zeroed (`0xd392-0xd3aa`) | calibration codes and their repeatability; not the AFE transfer function | the firmware's output |
| Rate | one dump per 3 frames, 11.9 per second if the last chunk times out, up to about 19 if a final STOP raises an event (Q3) | same | once | every frame with a touch |
| Differs from mode 0 | no report; the dump frame grows by the 25 ms read (and 33 ms if the last chunk times out); watchdog reset off | as mode 1, flash tracker skipped | then mode 3 | the host's acknowledge timing |
| Not seen | frames N+1 and N+2; the pass-0 and re-conversion samples; the listen conversions; `ref_map` | the raw input | the raw data | the raw data |

No function on these paths stores to a flash address; in the whole image and ROM there is no resolved store to
`0x0000-0xDFFF` **[C]**. The handler's data store `[i2c_base + index]` (`0x0e76`) reaches flash only after a
`0xD1F0`/`0xD220` address write followed by data bytes (G-I2C-6), which the tool never sends.

### 1.3 Alternating modes 1 and 5

After a dump INT is low, so the next mode command goes out at once and the next offer, three frames later, rises
visibly. Frames N and N+3 have opposite scan parity, so an idle comparison of raw and difference is distributional
(zero-row pattern, `detect_thr`, statistics and listen bytes); node by node only for rows present in both.

### 1.4 Mode 6 is not recorded

The mode-6 stream `0x8452` leaves the frame loop, sets all TX pins to mode 1, clears `comp_map` and scans with another
AFE set-up; it shows no frame of the normal path. Q6.

## 2. Input and output in one session

No mode shows the AFE input and the report of the same frame **[C]**: modes 1, 4, 5 return before `report_build`;
mode 0 has no dump; the report window is not updated in a dump mode; `map_hist1`, `raw_diff` and the slots lie outside
the I²C window; the divider is not writable. Validation is per scenario and statistical:

1. Front half: modes 1 and 5 alternating, idle (U) and with holds and drags (F), compared as distributions.
2. Back half: the same holds page in modes 1/5 and in mode 0, in the order 15-0 (light) and 0-15 (firm); the `extended`
   guide twice in mode 0 around the dump runs, once with a counter read after every report and once every 200 ms.
3. Calibration: mode-4 snapshots after fresh resets with early entry (mode command 60 ms after release, during the
   calibration) and late entry (after the post-reset release report, at least 400 ms after release), five each; a
   snapshot at the end of every dump run.
4. Alignment: both frame counters after every dump and report, INT edges, the end time of every read, monotonic and
   wall-clock time stamps; the post-reset release report in full (its bytes `D001-D004` show the RAM content at reset,
   G-BOOT-4).
5. Held out: batch U comes before I2 and I3; frozen predictions of the simulator and signal roles exist before each
   batch.

## 3. Tool: `cstfw-rec`

### 3.1 Build target

`tools/touchfw/cstfw.c` built with `-DCSTFW_RECORD_ONLY` gives `cstfw-rec`. It has no boot-loader, flash, `boot-probe`,
`peek`, `watch` or standalone `info` code (`enter_boot`, `boot_check`, `image_checksum`, `load_image`, `flash_once`,
`flash`, `boot_probe`, `boot_poll`, `app_mode`, `peek`, `watch`, `w3`, `w3r`, `wr5`, `rd5` are compiled out), and
`main` dispatches only `reset`, `record` and `restore`; any other word returns 2 before a device is opened. The normal
build keeps every existing subcommand unchanged and gains `record` and `restore`; its `main` now dispatches
`boot-check` and `boot-checksum` by name instead of falling through into `boot_check`.

Build (as every panel tool, in the running Lima VM `wallview`, never started or stopped for it):

```sh
tests/touchfw/proof-cstfw-rec.sh
```

It feeds the committed source to `~/build/br/host/bin/aarch64-none-linux-gnu-gcc -O2 -Wall -Wextra -Werror` in the VM
(with and without `-DCSTFW_RECORD_ONLY`), writes `out/touchfw-proof/cstfw` and `cstfw-rec`, and runs the proof of 6.3.
The session uses that `cstfw-rec`; its sha256 goes into the guard call and the Start comment.

### 3.2 Subcommands

`cstfw-rec record <sched> <cap s> <max dumps> <entry>`: `sched` is `0` or `0t` (mode 0), `1`, `5`, `15` (alternating),
`4` (one snapshot) or `415` (snapshot first, then alternating); cap 1-600 s; max dumps 0 for `0`/`0t`, 1 for `4`,
1-5000 otherwise; entry `none` for `0`/`0t`, `early` or `late` otherwise. `cstfw-rec restore`: the restore of step 7
alone. `cstfw-rec reset`: reset pulse, 60 ms, the seven info rows (unchanged `reset`). All refuse while the kernel
driver is bound. HUP, INT, TERM, PIPE and QUIT are ignored, so the closing reset always runs; no real-time priority.

1. Open INT line 13 (input, line handle, no line event) and reset line 12 (output high); refuse (rc 2) otherwise.
2. Reset pulse (10 ms low). Quiet rule: no I²C before 60 ms after release, enforced in the transfer function itself
   (boot window 6.1-27.9 ms after release, readonly 12.2); INT lows before 150 ms are only logged. Then a `0xD040`
   read (up to five tries) must show the application's check sum, else restore and rc 3.
3. Entry: `early` sends the mode command at once; `late` (and `0`/`0t`) waits for the post-reset INT low pulse after
   150 ms, reads its report and acknowledges it, and sends the mode command at 400 ms after release.
4. Schedules:
   - `0`: on every INT fall read the 28-byte report, acknowledge, read `0xD040`; `0xD040` also every 100 ms without a
     report. `0t`: `0xD040` only every 200 ms.
   - `1`, `5`, `15`: the entry command (`D1 0A`, `D1 0D` for 5) meets INT high, so the tool first waits for the fall
     that ends the first, edgeless offer. Then on every rising edge: `80 01`, one read of 270 bytes, wait for INT low
     (≤ 400 ms), `0xD040`; for `15` the other mode command right after. No retry inside an offer.
   - `4` and the start of `415`: `D1 0A`, wait for the fall that ends the first mode-1 offer, then `D1 0C` (INT low),
     then on the next rising edge `80 01` and a 152-byte read. `D1 0C` is never sent while INT is high: the single
     mode-4 offer would raise an already high INT and be missed. `415` then sends `D1 0A` and continues as `15`.
   - End of `1`/`5`/`15`: after the fall that ends the last dump, the same mode-4 snapshot; skipped if INT does not
     go low within 1 s.
   - Stop at max dumps (snapshots not counted) or at the cap.
5. A mode command that an offer swallowed: an offer that starts between the tool's INT check and the command takes the
   command as a bad request (`0x85cc`) and ends at once, so INT shows at most a pulse too short to poll. The tool
   detects it from the next dump instead: every payload is classified by content (6.1), and a dump whose class
   differs from the commanded mode is labelled with its real mode and logged `V … eaten`; the loop continues from the
   real mode and sends the command again (a snapshot is retried once). The race needs about 20 ms of descheduling and
   costs at most one stalled offer **[I]**.
6. Suspected chip reset: an `ok` counter lower than the previous one, two bad check sums in a row, or a refused
   transfer → no I²C for 100 ms → one `0xD040` read; `ok` and not lower than before → go on; otherwise end with rc 8.
7. Restore (end of every run and `cstfw-rec restore`): reset pulse; quiet rule; INT edges logged for 800 ms; on the low
   pulse after 150 ms the 28-byte release report is read and acknowledged; `0xD040` at 600, 700 and 800 ms must have
   correct sums, counters below 200 and rising by at least 5 per read; rc 4 otherwise.

Bytes written by `record` and `restore`, complete: `D1 0A`, `D1 0C`, `D1 0D`, `80 01`, the read addresses `D0 40` and
`D0 00`, and `D0 00 AB`. `reset` writes `D1 01`, the read addresses `D1 F4`, `D1 F8`, `D1 FC`, `D2 00`, `D2 04`,
`D2 08`, `D2 0C`, and `D1 09`.

### 3.3 Checks on every dump

| Check | Rule | Effect |
|---|---|---|
| Class | 152 bytes: `b4 00 40` at 104 → mode 4; zeros at 104-151 → part of a mode-1 dump. 270 bytes: zeros at 208-210 → mode 1 if 104-207 are zero and fewer than 90 of the first 103 bytes lie in 0-2 or 253-255, else mode 5. The same one byte earlier → shifted dump | label of the `P` line; no class → label 0 |
| Shift | the STOP after `80 01` was the transmit's first event: byte 0 went into the void, the read holds bytes 1-269 and one byte that is not dump data | kept, counted (`shift1=`), logged once as `V shift1`; it answers the STOP question of G-I2C-9 |
| Fall time | about 0 ms from read end to INT fall goes with a shift, about 33 ms with none | disagreement logged as `V stopmodel` |
| Framing | all `a5` (no offer served) or no class | `V framing`; three in a row end the run (rc 5) |
| Value | `detect_thr` outside 37-80 | `V detect_thr` only |
| Touch | mode 0: a report with points, or an INT fall later than 800 ms after the reset; mode 5: a node with a difference of at least 37 in size; mode 1: a node 24 or more away from its median over the first ten dumps | `W` line, counted in `touch=` |
| Frame 4 | a mode-1 dump followed by a counter read of 5 (a dump in frame k is followed by k + 1) | `frame4=yes` |

### 3.4 Output format

Text on standard output, one line per event, times in nanoseconds of `CLOCK_MONOTONIC` unless named:

| Line | Meaning |
|---|---|
| `T <mono> <real> start record <sched> <cap> <max> <entry>` | start, with `CLOCK_REALTIME` |
| `T <mono> <real> end <reason> <dumps> touch=<n> shift1=<n> frame4=<yes\|no>` | reason: `cap`, `count`, `framing`, `stuck`, `misses`, `chipreset`, `notapp` |
| `T <mono> <real> restore ok\|FAIL` | result of the restore check |
| `Z <ns> reset` | reset released |
| `K <ns> d10a\|d10c\|d10d sent\|ERR` | mode command |
| `R <ns>` / `F <ns>` | INT rose / fell; the first such line gives the level at start |
| `P <mode> <req start> <req end> <read end> <fall> <len> <hex>` | one dump, printed after its INT fall (`fall` 0 if none within 400 ms); mode 0 = unclassified payload |
| `D <read start> <read end> <hex>` / `A <ns> sent\|ERR` | one 28-byte report / its acknowledge |
| `C <ns before> <ns after> <counter> ok\|BAD <0xD046> <second counter>` | one `0xD040` read |
| `M <ns>` | offer seen rising but low again before the request |
| `X <ns> <d040\|req\|read\|report> <errno>` | refused transfer |
| `U <ns> <nack\|bad\|step>` | suspected chip reset (6 of 3.2) |
| `V <ns> <check> <value>` | `eaten`, `shift1`, `stopmodel`, `framing`, `detect_thr`, `nosnap`, `norelease` |
| `W <ns> <nodes\|report> <n>` | touch detected |

Exit codes: 0 ok, 1 transfer error at start, 2 refused before the chip, 3 not the application, 4 restore check failed,
5 framing, 6 INT stuck high for 1 s in a dump mode, 7 ten missed offers in a row, 8 suspected chip reset.

## 4. Guard: `tools/touchfw/cstfw-rec.sh`

Runs on the panel (BusyBox `sh`) from a fresh run directory `/tmp/touchrec/<run id>/` holding exactly `cstfw-rec`,
`cstfw-rec.sh` and `batch`. Started detached in one SSH command that returns at once:

```sh
setsid sh /tmp/touchrec/<id>/cstfw-rec.sh run <id> '<owner>' <cstfw-rec sha256> <notouch|touch> </dev/null >/dev/null 2>&1 &
```

1. Before the lock, nothing touched: the run directory holds exactly the three files; the binary's sha256 matches; no
   `/data/wallview/cstfw-failed`; no `/tmp/cstfw.run`; driver bound; at least 50 MB free in `/tmp`; every batch line
   matches `(at <epoch> |ifnot-frame4 )?(reset|restore|record …)` with the argument rules of 3.2. `at` times are
   converted once into uptime targets. The reboot path is read from `/usr/sbin/wallview-boot` (usage text
   `reboot [--force]`). Any failure: `guard.result` = `refused …`, exit.
2. Lock: `mkdir /tmp/wallview-panel.lock` with `owner` and `since`, as `tools/panel-lock.sh` and `cstfw-run.sh` do; the
   guard takes and releases the lock itself (CLAUDE.md names `panel-lock.sh`; this is the same lock). Held: refused.
   Right after the lock the marker, the run directory and the driver state are checked again.
3. Deadline in uptime seconds: per `record` its cap + 40 s, per `reset`/`restore` 15 s, plus the longest `record`
   (one repeat) and 120 s; at most 30 min. The dead-man starts, and must be running (`/proc/<pid>/cmdline` names the run
   directory) before anything changes.
4. Logs the backlight value and the panel's UTC, unbinds the driver.
5. Per item: `cstfw-rec` as a child, killed with `KILL` past its limit or the deadline; 1 s pause after every exit or
   kill (the 60 ms rule across processes); after every `record` a `restore` (up to three); every output is searched for
   flash-path messages (`attempt `, `page … written`, `programmed and verified`, `chip before:`, `recover:`,
   `image …: version`); every `reset` must show the seven rows of image S (one re-read). In a `notouch` batch a record
   with touch is marked invalid and repeated once if the deadline allows. `ifnot-frame4` items are skipped once a
   record reported `frame4=yes`. `touch <run dir>/abort` stops at the next item.
6. Stops: rows differ from S; a flash-path message; restore failing three times; rc 5; rc 8; a second rc 6 or 7.
7. End sequence (always; idempotent; at most 90 s): driver bound → only verify; not bound → `restore`, bind, bind again
   after 5 s. Then wait for the `Hynitron` input device and `wallview-touch` (start `S35wallview-touch` if its loop is
   gone and resampling is not off), write `guard.result` and `done` (with the run id), release the lock.
8. Reboot rung, if the driver is still unbound: never with `/data/wallview/health-off` or
   `/run/wallview/health-off-persistent`; a slot-write hold (`/run/wallview/no-reboot`) is waited out within the
   guard's limit; otherwise `guard.log` is copied to `/data/wallview/touchrec-last.log` and
   `/usr/sbin/wallview-boot reboot "<reason>"` runs without `--force`; `--force` only when the 15-minute uptime floor
   is the only refusal; `/sbin/reboot -f` only when `wallview-boot` has no `reboot` subcommand. No reboot →
   `guard.result` = `fail …`, driver left as it is, lock released. Both commands are called by path, never through
   `PATH`.

Dead-man: `cstfw-rec.sh deadman <id>` checks every 5 s and exits once `done` holds its run id; at deadline + 120 s it
kills the guard and its child (only processes whose command line names the run directory) and runs the end sequence.
`cstfw-rec.sh recover <id>` does the same by hand. Worst case: back by deadline + 120 s + 90 s, then the reboot rung.

## 5. Way back

Every `record` ends with its own reset and restore check, the guard runs `restore` after every record and the end
sequence on every path, and the dead-man covers a dead guard; nothing needs the Mac or Wi-Fi after the start command.
Ladder if the controller does not answer: `restore` three times; driver bind (its probe pulses reset and its info
sequence ends with `D1 09`, which also leaves a dump mode **[I]**); bind again; reboot (rules of 4.8); a power cycle by
Jakub, the only rung independent of the reset line. No `flash`, `recover` or boot traffic.

A possible end state: with `health-off` set or a slot-write hold that outlasts the guard, the driver stays unbound
and the panel is not rebooted; touch stays off until someone binds the driver
(`echo 1-005a > /sys/bus/i2c/drivers/Hynitron-TS/bind`) or the hold ends.

## 6. Tests (run offline, before any window)

### 6.1 Fake bus

`tests/touchfw/test-cstfw.sh` compiles `cstfw.c` with `-DCSTFW_RECORD_ONLY` on the Mac against our own minimal Linux
interface headers (`tests/touchfw/fake-include/`), with `ioctl`, `open`, `access`, `clock_gettime`, `nanosleep` and
`usleep` renamed to the fakes of `tests/touchfw/fakebus.c`: a chip model on virtual time (reset and a 28 ms boot
window, calibration, scan-bound and timer-paced frames with parity-dependent scan time, modes 0, 1, 3, 4, 5, 7, the
dump divider, offers on a level INT, the polled request and transmit with and without a STOP event, the chunk
timeouts, report, release report and acknowledge, info rows), with injectable faults (refused transfers, latency
spikes, garbled payloads, stuck offers, swallowed commands, touch, unexpected resets in the boot window or mid-run).
Invariants checked on every run: written byte strings within the lists of 3.2; no transfer within 60 ms of a reset
release, none in a boot window except one exposure after an unexpected reset, none within 100 ms after a refused
transfer or a stepped counter; no mode command while the tool last saw INT high, except the entry command; no transfer
inside a dump; every exit after a mode command ends with a reset and the restore check, chip back in mode 0; the
labels of the `P` lines equal the modes the chip served.

- 48 scenarios: every schedule and entry, count and cap stop, STOP and no-STOP, frame 4 and 6, touch in each mode,
  swallowed commands in alternation and snapshot, unexpected resets, stuck INT, refused transfers, spikes, garbage,
  driver bound, reset line busy, `restore`, `reset`, every removed subcommand and bad argument (rc 2, no bus or GPIO
  call).
- 2000 seeded random sequences (random schedule, cap, entry, chip variant and faults).
- 12 mutants of `cstfw.c` (`D1 0E` for `D1 0D`; quiet 20 ms; restore without its quiet rule; no pause after a suspected
  reset; recording on after a restarted counter; no restore on exit; an `A0 01 AA` write; count ignored; snapshot
  without the mode-1 detour; shifted dump as framing failure; frame 4 from counter 4; no swallowed-command detection):
  each must fail at least one scenario or random sequence.
- Replay against the simulator twin: `tests/touchfw/twin_replay.py` drives the fake chip with the host actions of the
  twin's traces (each action anchored to the preceding chip edge or reset of the trace), and compares INT edge order
  and intervals (1 ms; 5 ms absolute drift), dump classes, counters after dumps (exact; other counters within 2 frames)
  and report bytes; RAM-dependent divider values are searched for random-RAM traces only. Traces of the final script are
  also run closed loop through the tool and compared by mode commands, dump list and restore structure. Two planted
  model faults (offers always with an edge; STOP model flipped) must produce disagreements. Every later twin run of the
  final script is replayed before its batch.

Run: `TWIN_DIR=<the simulator's trace directory> SEEDS=2000 tests/touchfw/test-cstfw.sh`.

### 6.2 Guard stub tests

`tests/touchfw/test-cstfw-rec.sh` runs the guard under `dash` and under BusyBox `ash` (in the VM) against a fake
root (`ROOT`): simulated driver binding, input devices, uptime, a stub `cstfw-rec`, stub `setsid`, `pidof`, `df`,
`date`, `wallview-boot` and `reboot`. BusyBox `ash` runs its own applets instead of stubs found through `PATH`, so
under `ash` the two cases that inject faults through the `df` and `setsid` stubs are left out (they run under
`dash`), and the `date` and `pidof` stubs have no effect there. Cases: normal batch (also the 1 s pause between tool runs), hung tool, guard killed
(dead-man), stale `done`, lock held, precondition changed between check and lock, bind failure (reboot without
`--force`), `health-off`, a slot-write hold that ends and one that does not, the uptime floor alone (`--force`), no
`reboot` subcommand (`reboot -f`), refused batch lines, end sequence run twice, an `at` item across a wall-clock step,
touch repeat in `notouch` and none in `touch`, `ifnot-frame4`, flash-path message, wrong info rows, dead-man that does
not start, wrong sha256, stops on rc 5, rc 8 and a second rc 6. Mutants: no dead-man check, no 1 s pause, an end
sequence that ignores the driver state, no re-check after the lock, `--force` always, reboot despite `health-off`,
stale run directory accepted, the record's exit status overwritten by the following restore.

No test may reach a real system command. Before any guard runs, `tests/touchfw/check_guard_commands.py` checks
the guard script statically: every command word must be a shell keyword, one of the guard's own functions, a read-only
or file tool on an allowlist, `$BIN`, or a path under `$R/` (so `wallview-boot` and `reboot` are called as
`$R/usr/sbin/wallview-boot` and `$R/sbin/reboot`); commands such as `reboot`, `poweroff`, `halt`, `wallview-boot`,
`rmmod`, `insmod`, `modprobe`, network tools, `mount`, `sudo`, `eval`, `exec` and any absolute path are refused, also
inside `$( )`, `sh -c` strings and commands passed to `setsid` or the guard's `limited`; every write redirection and
every `rm`, `mv`, `cp`, `mkdir`, `tee` argument must lie under the test root (`$R`, `$D`, `$LOG`, `$LOCK`, `$DRV`, or
variables assigned only from those); `kill` is allowed only as `kill -0`, on the guard's own children, or on a pid file
of the run directory checked by `ours` just before (its command line must name the run directory; without `/proc`,
`ps`; otherwise no kill); all path variables must start with `$R/`. A self-test plants 14 forbidden constructs into
copies of the guard (bare `reboot`, bare `wallview-boot`, `/sbin/reboot`, a write to `/sys`, an unrooted driver path,
`kill` without the check, `kill -KILL 1`, `poweroff`, `ip link`, no test-root check, `eval`, `rm` outside the root,
`reboot` in `sh -c`, `halt` in a substitution); each must be detected, otherwise no guard runs. With `ROOT` set, the
guard refuses to start unless `ROOT` is absolute and holds the marker `.cstfw-rec-test-root`; the harness creates test
roots only under its own work directory and starts the guard only through a wrapper that checks the marker. The
BusyBox `ash` run in the VM uses a temporary directory and the unprivileged user (it refuses to start as root); the
VM's unprivileged user namespaces are disabled, so a namespace sandbox was not available and the static check is the
proof.

### 6.3 Binary proof

`tests/touchfw/proof-cstfw-rec.sh` builds both variants in the VM and checks, for `cstfw-rec`, that each check is clean
and, for the normal build, that it hits (so each check can fail): the preprocessed source of `cstfw.c` itself has no
`0xa0` token and no call or definition of the compiled-out functions; `llvm-nm` lists none of them; `strings` shows
none of the tool's boot or flash messages; `llvm-objdump` shows no `mov`/`movk` immediate with low byte `0xa0`; the
usage text is `usage: cstfw-rec reset|restore`.

## 7. Safety argument

- **Host side.** The session binary contains no boot or flash code (6.3); the fake bus shows the written bytes, the
  quiet rule and the reset on every exit path on scripted and random input and kills the mutants (6.1). The guard's
  allowlist cannot express `flash`, `boot-*`, `peek`, `watch` or `info`, and the binary refuses them.
- **No boot window.** No transfer within 60 ms of a reset release in the tool (enforced in its transfer function) and
  across processes (1 s pause); the driver probe waits 60 ms after its reset. After an unexpected chip reset the tool may
  send one transfer before it notices, the same exposure as the kernel driver's and the vendor ESD check's in normal use;
  in the dump modes the watchdog reset is off and no HardFault is known. `D1 0E` cannot be sent.
- **Chip side.** The commands reach only `0x8a28` and the dump path; neither stores to flash. `80 01` outside an offer
  addresses an unknown register (index sentinel, `0x0e6c`). No data byte follows `0xD1xx`, `0xD1F0` or `0xD220`.
- **G-BOOT-8.** The one unclassified block written is `0x40000000` (three constants on a mode entry while bit 7 reads
  set); it ran in readonly runs 70-73 with the boot loader's checksum unchanged afterwards, and in every vendor tool's
  raw-data read; three constants without an address or data path cannot program a page **[I]**.
- **G-I2C-6.** Trailer windows are read only by the `info` inside `reset`, whose reads end about 90 ms after release,
  before the first `publish` at about 0.3 s, so they do not depend on whether someone touches the panel **[I]**;
  in modes 1, 4, 5 `publish` returns before `0x065e`.
- **Identity.** The `0xD20C` row (`28 8f 09 42`) and a running frame counter; no boot-loader checksum this session.
- **Single-bit errors on the bus.** `0A`/`0C` → `0E` (watchdog reset), `0A` → `02` (AIRCR reset), `0D` → `05`
  (deep-sleep flag), `0A` → `08` (mode 2), `0A` → `1A` (mode 6); `D0 00 AB` → `D2 00 AB` stores `AB` to flash address
  `0x1df0` (G-I2C-6), the kernel driver's exposure on every report. The bus carries only the controller.
- **Race at the end of an offer.** `80 01` arriving as the offer ends can reach `0x0d58` with a stale byte count and
  store `0x80` to RAM `0x200000e1`; cleared by the reset.

## 8. Procedure

### 8.1 Preconditions

- Reviews of this document, the `cstfw.c` diff, `cstfw-rec.sh` and the tests closed without findings; sources frozen
  by sha256 and committed; `cstfw-rec` built from that commit (3.1); 6.1-6.3 pass on the frozen sources.
- Frozen predictions: the signal expert's and the simulator engineer's prediction files for the batch exist and their
  sha256 values are posted in issue #67; no batch without both. Both hashes go into the Start comment.
- Jakub's go in the coordinator's thread. Batch F needs him at the panel and blocks nothing.
- Read-only checks right before each batch: issue #7; lock free; no failed-flash marker, no `/tmp/cstfw.run`; driver
  bound; panel clock within 2 s of the Mac; 50 MB free in `/tmp`. `PANEL` is set at run time and never written down.

### 8.2 Batches

U (unattended): `reset`; `record 4 10 1 early` and `record 4 10 1 late` alternating, five each; `record 1 10 300 early`
and up to two `ifnot-frame4 record 1 10 300 early`; `record 15 120 1000 late`; `record 1 200 2000 late`;
`record 0 60 0 none`; `reset`. About 11 min under the lock. I2 and I3 (later in the day): `reset`,
`record 1 120 1000 late`, `record 15 60 300 late`, `reset`; about 5 min each.

F (Jakub at the panel; guided pages on a second device, phases against fixed UTC times, "hands off" from 3 s before to
2 s after every run start and between runs; screen x = raw Y, screen y = raw X): `reset` before T0, then at T0 + 0
`record 0 20 0 none` (tap T1 three times), + 35 `record 0 20 0 none` (ten double taps at T1), + 70 `record 0 100 0 none`
(`extended`), + 185 `record 15 75 1000 late` (holds T1-T5 light), + 275 `record 0 75 0 none` (light), + 365
`record 0 75 0 none` (firm), + 455 `record 15 75 1000 late` (firm), + 545 `record 15 60 1000 late` (a metal coin of
18-20 mm pressed at its centre by one fingertip at T1-T4), + 620 `record 15 60 1000 late` (slow drags), + 695
`record 0t 100 0 none` (`extended`), + 810 `record 15 30 1000 late` (two fingers, flat palm), + 855
`record 415 25 1000 late` (finger resting at T1 through the reset, keep 3 s, lift), + 895 `reset`. About 17 min of
Jakub's time; afterwards one tap on the kiosk confirms touch end to end.

### 8.3 Steps (Mac)

1. Preconditions (8.1), both prediction hashes.
2. Upload `cstfw-rec`, `cstfw-rec.sh` and `batch` to a new `/tmp/touchrec/<id>/`, compare sha256 on both sides;
   `cstfw-rec` without arguments prints the usage and returns 2 (no lock needed for a new directory in `/tmp`).
3. Start comment in issue #7.
4. Start the guard (one SSH command, section 4).
5. Poll `status` and `guard.result` every 15 s; `refused lock held`: wait or ask, never break it; after an SSH
   `rc 255` reconnect and read the status, never start a second guard.
6. On `done`: `guard.result` begins with `ok`; lock free; driver link, input device, `wallview-touch`; `dmesg` without
   touch errors (read on the panel, not copied).
7. Copy `out/` to `local/touchrec/<id>/` and to the second copy, compare sha256, remove `/tmp/touchrec/<id>`.
8. Done comment.

Lock owners: `t3-mac · touch raw recording #67 · unattended, read-only, no flash` (U, I2, I3) and
`t3-mac · touch raw recording #67 · finger, read-only, no flash` (F).

Start comment (U; adapt duration and owner for I2, I3, F): "Start: development panel, touch controller raw-frame
recording, unattended, no finger (issue #67; `docs/touch-raw-recording.md` at <commit>; `cstfw.c` sha256 <…>,
`cstfw-rec` <…> built without boot-loader or flash code; `cstfw-rec.sh` <…>; predictions: signal <…>, simulator <…>).
Read-only: no flash write, no boot-loader traffic; debug modes `D1 0A`/`D1 0C`/`D1 0D`; every run ends with a reset
pulse. A guard on the panel takes and releases the lock itself. Touch driver unbound for about 11 min, kiosk without
touch; nobody may touch the panel until Done. Undo: the guard resets the controller, rebinds the driver and releases the
lock by itself at the latest <UTC>, also if this session or Wi-Fi drops; if the driver does not bind it reboots the
panel with `wallview-boot reboot`, never against Jakub's `health-off` switch or a slot-write hold. Possible end state:
with `health-off` set or a slot-write hold that outlasts the guard, the driver stays unbound without a reboot and touch
stays off until someone binds it. By hand: `sh /tmp/touchrec/<id>/cstfw-rec.sh recover <id>`, or reboot. Lock owner:
`<owner>`."

Done comment: "Done: raw-frame recording <U|I2|I3|F>. Items: <rc list>. Stops: <none | reason>. Controller: S info rows
(`d20c 28 8f 09 42`) before and after, restore checks <n>/<n>. Driver bound, input device, `wallview-touch` running,
dmesg clean<; touch confirmed by Jakub's tap>. Lock released by the guard <UTC>. Data in `local/` (not committed). Undo
needed: none."

## 9. Storage, manifest, licence

Recordings stay in `local/touchrec/<id>/` on the Mac (git-ignored), with a second copy on private storage of Jakub's
choice (until he names one, `local/touchrec-copy/<id>/`), never a public or shared place. The repository gets this
format and a manifest: per file the name relative to `local/touchrec/`, size, sha256 and run parameters (batch, item,
schedule, cap, count, entry, start UTC, tool and guard sha256, `d20c` row, backlight, power and mounting, display
content, frame-4 dump present, touch count and validity, dumps, misses, framing failures, share of INT-high intervals of
20 ms or more in mode 0) and derived summary numbers; no host name, address, absolute path, and no copies of
`guard.log`, `status` or kernel logs. The recordings are measurements of our own panel; the only configuration-derived
bytes in them are the snapshot's `b4` and `40`, documented in [touch-firmware-config.md](touch-firmware-config.md). Bus
sequences taken from the GPL-2.0 Hynitron and mainline drivers are protocol facts; no code was taken. The fake Linux
interface headers under `tests/touchfw/fake-include/` are our own minimal definitions.

## 10. Open questions (provisional; final gap IDs are assigned in `touch-firmware-gaps.md`)

- Q1: which frame a dump comes from relative to the counter read after it (the twin says k + 1).
- Q2: offer miss rate at normal priority with the kiosk running.
- Q3: does a final STOP raise an event (shifted dumps, INT fall at the read end) or does the last chunk time out
  (33 ms)? It also sets the dump rate (part of G-I2C-9).
- Q4: initial value of `dump_divider` after reset.
- Q5: whether bit 7 of `0x40000000` is set again after the mode-entry sequence **[U]**; early against late snapshots.
- Q6: mode 6 for the AFE model, with its own review.
- Q7: guided pages while the driver is unbound (signal expert).

## 11. Results

To be filled after the batches.

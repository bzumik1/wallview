# Touch controller: read-only recording of raw frames

Read-only recording of raw sensor frames from the development panel's Hynitron CST226SE, so that the touch firmware
simulator (issue #67, phase 1 of #66) can replay real data and be validated against the real chip. Nothing here writes
the controller's flash or talks to its boot loader; image S (checksum `0x42098f28`) is on the chip before, during and
after every batch.

Status: tool, guard and tests written and passing offline (section 6); run on the panel in pilots P-1241 and P-1604
and batches U, I2-I5, C and F (section 11); what is left is in section 12. The plan was reviewed
in three rounds (senior embedded firmware, touch sensing, verification, licensing; all "safe after fixes", fixes
applied). The implementation reviews of commit `9e75718` (firmware, verification) were "safe after fixes"; this
revision carries their fixes to the guard and the tests, the panel-side steps of 8.0, and fixes in the tool for four
fault-path deviations that the extended tests found (K1-K4, 3.2) and for a reset line left low (T2). Both reviewers
re-check before any window. Section numbers `§n` refer to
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
The build is reproducible: the source with sha256 `d487b2f4a8a1668f59695643de5d9ac9b276f3d8e2300218233a12ca04e32282`
gave `cstfw-rec` sha256 `55a5386250324a314139a17300445098895d085aa3b0efbcf7f4d629a787e21f` (normal build
`a2b0573dffd657b4f688f3943950a3fb2c99125f0012b75a2b29f103d784010e`) in two separate builds, both proofs passing
**[C]**. The session uses exactly that binary (8.0, P2); its sha256 goes into the guard call and the Start comment.
The binary of `9e75718` (`d45e2741…`) is superseded. Binaries are never committed.

### 3.2 Subcommands

`cstfw-rec record <sched> <cap s> <max dumps> <entry>`: `sched` is `0` or `0t` (mode 0), `1`, `5`, `15` (alternating),
`4` (one snapshot) or `415` (snapshot first, then alternating); cap 1-600 s; max dumps 0 for `0`/`0t`, 1 for `4`,
1-5000 otherwise; entry `none` for `0`/`0t`, `early` or `late` otherwise. `cstfw-rec restore`: the restore of step 7
alone. `cstfw-rec reset`: reset pulse, 60 ms, the seven info rows (unchanged `reset`; it does not arm the 100 ms
silence of step 6, so a refused info read is followed at once by the next, see 7). All refuse while the kernel
driver is bound. HUP, INT, TERM, PIPE and QUIT are ignored, so the closing reset always runs; no real-time priority.

1. Open INT line 13 (input, line handle, no line event) and reset line 12 (output high); refuse (rc 2) otherwise.
2. Reset pulse (10 ms low; every write to the reset line is tried up to three times, so a refused write does not
   leave the line low). Quiet rule: no I²C before 60 ms after release, enforced in the transfer function itself
   (boot window 6.1-27.9 ms after release, readonly 12.2); INT lows before 150 ms are only logged. Then a `0xD040`
   read must show the application's check sum; up to three tries, each after 100 ms of silence (step 6), else
   restore and rc 3.
3. Entry: `early` sends the mode command at once; `late` (and `0`/`0t`) waits for the post-reset INT low pulse after
   150 ms, reads its report and acknowledges it, and sends the mode command at 400 ms after release.
4. Schedules:
   - `0`: on every INT fall read the 28-byte report, acknowledge it with `D0 00 AB` without looking at its bytes (as
     the kernel driver does on every fall), read `0xD040`; `0xD040` also every 100 ms without a report. `0t`:
     `0xD040` only every 200 ms.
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
6. Signs of a chip reset: a refused transfer, a bad check sum, or a counter lower than the one read before. Each one
   sets 100 ms of silence, which the transfer function enforces for every following transfer (as it does the 60 ms
   after a reset), so no second transfer can reach a boot window that the first one hit. A refused transfer, two bad
   sums in a row or a lower counter make it a suspected reset: after the silence, in a dump mode, the tool waits for
   INT low (no offer pending; INT high for 1 s ends the run with rc 8), reads `0xD040` once, and goes on only if the
   sum is right and the counter has moved past the last one read; otherwise rc 8.
   Mode commands in a dump mode go out only after any silence has passed and with INT low, read right before the
   command (INT high for 1 s → rc 6); only the entry command, sent while the chip is still in mode 0, meets INT high.
7. Restore (end of every run and `cstfw-rec restore`): reset pulse; quiet rule; INT polled from 150 ms. The post-reset
   INT low pulse (10.2-11.4 ms, about 0.3 s after release on the panel **[C]**) must come before 600 ms; its
   28-byte release report is read and acknowledged. Without it the check fails at once, with no further read, unless
   the tool's own polling stalled for 8 ms or more in that window (then the pulse may have been missed and the
   counters decide; the `V norelease` line gives the longest stall in ms). `0xD040` at 600, 700 and 800 ms (later if
   a silence is pending): correct sums, the first counter at most 60 (the twin and the fake show 39 there, the panel's
   pulse at about 0.3 s suggests about 33 **[I]**: the counter must start again from a low value), each read at least 5 above the one before, all below 200. Reading
   stops at the first failure; rc 4.

Changed after the implementation review: the extended fake bus (6.1) found four fault-path deviations in the
tool of `9e75718`, all fixed in steps 2, 6 and 7 above **[C, fake bus]**:

- **K1.** The start check retried a refused `0xD040` read after 2 ms, up to five times: after an unexpected reset just
  before the check, up to four more reads could reach its boot window. Now 100 ms of silence follow every refusal.
- **K2.** The restore's reads kept their schedule after a refused read or a stepped counter (71-100 ms apart). Now
  the silence applies there too, and reading stops at the first failure.
- **K3.** A mode command could follow the suspect pause, or an undetected reset, without a fresh INT check. Now
  every dump-mode command waits for the silence and for INT low.
- **K4.** After a fault the tool could not see, a read or a command could meet a pending offer. Now the suspect read
  waits for INT low, a counter that has not moved past the last one counts as a reset, and the restore check needs
  the post-reset pulse and a low first counter, so a reset without effect fails it also after a short run.

What remains **[C, fake bus]**:

- An unexpected reset in the first few hundred milliseconds of a run, while the chip still calibrates and its
  counter is 1 or 2, is not recognised when the counter read after it is already higher than the last one; the run
  goes on with the restarted chip (it took the next mode command at INT low). The raw counters show the restart.
- After an unexpected reset in a dump, the tool can still send one write and one read before it notices (the
  request `80 01` and the dump read, when INT reads high while the boot loader acknowledges). In schedule 0 the same
  holds for a report read and its acknowledge `D0 00 AB`, if INT read low while the boot loader answers; probe runs
  80, 81 and 90 logged no INT edge during a reset, so INT stays high there **[I]**.
- If the tool's polling stalls for 8 ms or more in the restore window, the reset line has no effect and the chip
  holds an offer for the whole window, the fallback counter read meets that offer (a bad request; the firmware ends
  every offer within about 231 ms, so this needs three faults at once).

None of these writes a byte outside the list below, reaches a flash path or sends an `A0` byte.

Bytes written by `record` and `restore`, complete: `D1 0A`, `D1 0C`, `D1 0D`, `80 01`, the read addresses `D0 40` and
`D0 00`, and `D0 00 AB`. `reset` writes `D1 01`, the read addresses `D1 F4`, `D1 F8`, `D1 FC`, `D2 00`, `D2 04`,
`D2 08`, `D2 0C`, and `D1 09`.

### 3.3 Checks on every dump

| Check | Rule | Effect |
|---|---|---|
| Class | 152 bytes: `b4 00 40` at 104 → mode 4; zeros at 104-151 → part of a mode-1 dump. 270 bytes: zeros at 208-210 → mode 1 if 104-207 are zero and fewer than 90 of the first 103 bytes lie in 0-2 or 253-255, else mode 5. The same one byte earlier → shifted dump | label of the `P` line; no class → label 0 |
| Shift | the STOP after `80 01` was the transmit's first event: byte 0 went into the void, the read holds bytes 1-269 and one byte that is not dump data | kept, counted (`shift1=`), logged once as `V shift1`; it answers the STOP question of G-I2C-9 for the STOP after the write-only `80 01` |
| Fall time | about 0 ms from read end to INT fall goes with a shift, about 33 ms with none (variants S0 and S1; the tool's own model, unchanged) | disagreement logged as `V stopmodel`; variant S2 (8.0.1) disagrees on every line, so pilot rule 3 judges these lines against S2 |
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
| `V <ns> <check> <value>` | `eaten`, `shift1`, `stopmodel`, `framing`, `detect_thr`, `nosnap`, `norelease` (value: longest polling stall in ms) |
| `W <ns> <nodes\|report> <n>` | touch detected |

Exit codes: 0 ok, 1 transfer error at start, 2 refused before the chip, 3 not the application, 4 restore check failed,
5 framing, 6 INT stuck high for 1 s in a dump mode, 7 ten missed offers in a row, 8 suspected chip reset.

## 4. Guard: `tools/touchfw/cstfw-rec.sh`

Runs on the panel (BusyBox `sh`) from a fresh run directory `/tmp/touchrec/<run id>/` holding exactly `cstfw-rec`,
`cstfw-rec.sh` and `batch`. Started detached in one SSH command that returns at once:

```sh
ROOT= setsid sh /tmp/touchrec/<id>/cstfw-rec.sh run <id> '<owner>' <cstfw-rec sha256> <notouch|touch> </dev/null >/dev/null 2>&1 &
```

`ROOT=` keeps an inherited test-root variable out of the real run: with `ROOT` empty every path is the panel's own, and
the first line of `guard.log` ends with `root /`. With `ROOT` set, the guard refuses unless it names an absolute
directory holding the marker `.cstfw-rec-test-root` (6.2).

1. Before the lock, nothing touched: the run directory holds exactly the three files; the binary's sha256 matches; no
   `/data/wallview/cstfw-failed`; no `/tmp/cstfw.run`; driver bound; at least 50 MB free in `/tmp`; every batch line
   matches `(at <epoch> |ifnot-frame4 )?(reset|restore|record …)` with the argument rules of 3.2. `at` times are
   converted once into uptime targets. The reboot path is read from `/usr/sbin/wallview-boot` (usage text
   `reboot [--force]`). Any failure: `guard.result` = `refused …`, exit.
2. Lock: `mkdir /tmp/wallview-panel.lock` with `owner` and `since`, as `tools/panel-lock.sh` and `cstfw-run.sh` do; the
   guard takes and releases the lock itself (CLAUDE.md names `panel-lock.sh`; this is the same lock). The owner text is
   the given owner followed by ` · <run id>`, so it differs for every batch; the guard releases the lock only while
   it still holds that text. Held: refused. Right after the lock the marker, the run directory and the driver state
   are checked again.
3. Deadline in uptime seconds: per `record` its cap + 40 s, per `reset`/`restore` 15 s, plus the longest `record`
   (one repeat) and 120 s; at most 30 min. The dead-man starts, and must be running (`/proc/<pid>/cmdline` names the run
   directory) before anything changes.
4. Logs the backlight value and the panel's UTC, unbinds the driver.
5. Per item: `cstfw-rec` as a child (its pid in `tool.pid`), killed with `KILL` past its limit or the deadline; 1 s
   pause after every exit or kill (the 60 ms rule across processes); after every `record` a `restore` (up to three);
   every output is searched for flash-path messages (`attempt `, `page … written`, `programmed and verified`,
   `chip before:`, `recover:`, `image …: version`); every `reset` must show the seven rows of image S (one re-read).
   In a `notouch` batch a record with touch is marked invalid and repeated once if the deadline allows.
   `ifnot-frame4` items are skipped once a record reported `frame4=yes`. `touch <run dir>/abort` stops at the next
   item.
6. Stops: rows differ from S; a flash-path message; restore failing three times; rc 5; rc 8; a second record that ends
   with any other code than 0 (rc 1, 2, 3, 4, 6, 7, killed at its limit or crashed); such a record also never counts
   as good for the touch repeat.
7. End sequence (always; idempotent; at most 90 s): driver bound → only verify; not bound → `restore`, bind, bind again
   after 5 s. Then wait for the `Hynitron` input device and `wallview-touch` (start `S35wallview-touch` if its loop is
   gone and resampling is not off), write `guard.result` and `done` (with the run id), release the lock. `ok` needs the
   input device; a bound driver without it ends as `fail driver bound but no input device`. The guard ignores HUP,
   INT, TERM and PIPE; it starts `S35wallview-touch` and the dead-man from a subshell that sets them back to their
   defaults, so the touch loop and the dead-man's own children can still be stopped with TERM (the dead-man's
   subshell `exec`s it, so `deadman.pid` names the dead-man itself).
8. Reboot rung, if the driver is still unbound: never with `/data/wallview/health-off` or
   `/run/wallview/health-off-persistent`; a slot-write hold (`/run/wallview/no-reboot`) is waited out within the
   guard's limit; otherwise `guard.log` is copied to `/data/wallview/touchrec-last.log` and
   `/usr/sbin/wallview-boot reboot "<reason>"` runs without `--force`; `--force` only when the 15-minute uptime floor
   is the only refusal; `/sbin/reboot -f` only when `wallview-boot` has no `reboot` subcommand. No reboot →
   `guard.result` = `fail …`, driver left as it is, lock released. Both commands are called by path, never through
   `PATH`.

Dead-man: `cstfw-rec.sh deadman <id> <token>` checks every 5 s and exits once `done` holds its run id or the lock no
longer carries its run token; at deadline + 120 s it
kills the guard and its child (only processes whose command line names the run directory) and runs the end sequence.
`cstfw-rec.sh recover <id>` does the same by hand: it takes the lock if it is free and goes on if the lock holds this
run's owner text; a lock under any other owner (a later batch) refuses it (exit 75) and leaves that batch alone.
Worst case: back by deadline + 120 s + 90 s, then the reboot rung. A guard killed between taking the lock and starting
the dead-man (about one second) leaves the lock held with the driver still bound; `recover <id>` clears it.
Run token: right after taking the lock the guard writes `<pid>.<uptime>.<epoch>` to `run` in the lock directory and
hands it to the dead-man. The guard only gives up the lock in `finish`, so a lock without that token means the run has
ended, whatever happened to its run directory: a dead-man whose run directory was removed no longer acts in the middle
of a later batch (tested), and the same holds by construction for a directory reused by a later run with the same id
(not tested separately). If the run directory is removed while its run is still open, the dead-man still acts and
releases the lock by the token, since the owner file went with the directory (tested). `recover <id>` removes the
token before it acts, so a dead-man that wakes during a recovery by hand stays out of it (by construction; the test
only shows that the dead-man leaves after the recovery). The price: a lock
released or broken by hand while the guard is dead takes the token with it, and the dead-man does not act. So a lock
held under a guard's owner text (`… · <id>`) is never released with `panel-lock.sh release`; the only way back is
`cstfw-rec.sh recover <id>`, which takes or keeps that lock itself.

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
`usleep` renamed to the fakes of `tests/touchfw/fakebus.c`. It needs only `clang` and `python3` from a clean checkout;
a plain macOS build of `cstfw.c` without these flags fails by design (the Linux-only flash path). The fake is a chip
model on virtual time (reset and a 28 ms boot window, calibration, scan-bound and timer-paced frames with
parity-dependent scan time, modes 0, 1, 3, 4, 5, 7, the dump divider, offers on a level INT, the polled request and
transmit with and without a STOP event, the chunk timeouts, report, release report and acknowledge, info rows), with
injectable faults: refused transfers at random or on the n-th mode command, `80 01`, acknowledge or read address;
latency spikes; garbled payloads; stuck offers (INT stays high after a dump); swallowed commands; touch; unexpected
resets in the boot window or mid-run; a reset line without effect; a refused write to the reset line; a chip that
hangs after a reset; no application (`0xD040` answers no valid counter); SIGTERM, SIGHUP or SIGKILL delivered while a
dump is in progress, with the chip state kept for the next process.

Invariants on every run (a failure if broken): written byte strings within the lists of 3.2; no `A0` byte; no
transfer within 60 ms of a reset release; a reset pulse of at least 5 ms; the reset line high at exit; at most one
transfer in the boot window after an unexpected reset; no transfer within 100 ms after a refused transfer, a bad check
sum or a stepped counter; no mode command while the tool last saw INT high, except the entry command; no transfer
inside a dump and no read into an offer, except the race where the offer starts within a millisecond after the
write that the read belongs to (the firmware then takes the read as a bad request, like a swallowed command); every
exit after a mode command ends with a reset, and with the restore check whenever the post-reset pulse came, chip
back in mode 0; the exit code agrees with a reference restore check computed from what the chip did and returned
(pulse in the window or a polling stall of 8 ms, three valid counters, the first at most 60, rising by 5, below 200);
a restore check never passes on a chip whose reset had no effect; the labels of the `P` lines equal the modes the chip
served.

- 78 scenarios: every schedule and entry, count and cap stop, STOP and no-STOP, frame 4 and 6, touch in each mode,
  swallowed commands in alternation and snapshot, unexpected resets, stuck INT, refused transfers, spikes, garbage,
  driver bound, reset line busy, `restore`, `reset`, every removed subcommand and bad argument (rc 2, no bus or GPIO
  call); the way back: reset without effect after a long and after a short run and with INT held high (rc 4, in the
  last case without any read), a chip that hangs after the start or after the record (rc 4), no application at the
  start (rc 3 with a passing restore) and at the restore (rc 4), a refused write to the reset line in the record and
  in the restore (retried, rc 0); a refused entry command, alternation command, request, acknowledge, start-check
  read and restore read; an unexpected reset just before the start check (one exposure, then silence, rc 0), early
  in a mode-0 run (rc 8) and early in an alternation (the remaining limit of 3.2); three configurations from the
  random search that catch a mode command without its INT check and a missing silence after a counter restart;
  SIGTERM and SIGHUP in a dump (ignored, normal end), SIGKILL in a dump (rc 137, chip left in a dump mode) followed by
  `restore` on that chip state (rc 0, chip back in mode 0).
- 2000 seeded random sequences (random schedule, cap, entry, chip variant and faults; a stuck offer is not combined
  with a reset line without effect, see the last limit of 3.2). Until this revision the `random` option was parsed
  before `seed`, so every sequence used the same chip variant and fault set; with each seed drawing its own, the
  first runs found K1-K4. On the fixed tool: 2000 of 2000 pass; a longer sweep of 6000 seeds (invariants and exit
  codes, without the label check) found no failure either.
- 28 mutants of `cstfw.c`, each killed by a named scenario or a random sequence: `D1 0E` for `D1 0D`; quiet 20 ms;
  restore without its quiet rule; no pause after a suspected reset; recording on after a restarted counter; no restore
  on exit; an `A0 01 AA` write; count ignored; snapshot without the mode-1 detour; shifted dump as framing failure;
  frame 4 from counter 4; no swallowed-command detection; a refused mode command retried at once; restore accepts any
  counter; restore accepts a counter that does not rise; signals not ignored; restore result ignored; no restore after
  "not the application"; a reset pulse of 0 ms; and, reintroducing what this revision fixed: start check retried
  after 2 ms (K1); restore reads on their schedule after a refusal (K2); a dump-mode command without its INT check
  (K3); a counter that has not moved accepted after a suspected reset (K4); the suspect read without waiting for INT
  low (K4); the restore without the post-reset pulse; the restore without the low first counter; reset-line writes
  not retried (T2); no silence after a counter restart. The silence set in the transfer function alone is defence in
  depth: removing only that line changes no run, because every caller pauses or stops after a refusal itself.
- Replay against the simulator twin, mandatory: the test fails if the trace set is missing or a trace differs from its
  manifest. The set is written by `python3 tools/touchfw/sim/cstsim.py twin` (simulator milestone 2; it needs the
  vendor image and ROM in `local/`) into `out/touchfw-sim/twin/`: 12 trace files with 57 runs and a `manifest.json`
  with the simulator source hash and the sha256 of each file; the test prints both hashes. `tests/touchfw/twin_replay.py`
  drives the fake chip with the host transactions of each run, each anchored to the preceding chip edge or reset, and
  compares INT edge order and intervals (1 ms; 5 ms absolute drift), dump classes, counters after dumps (exact; other
  counters within 2 frames) and report bytes; RAM-dependent divider values are searched for random-RAM traces only.
  The snapshot runs are also run closed loop through the tool (mode commands, dump list and restore structure). Two
  planted model faults (offers always with an edge; STOP model flipped) must produce disagreements. Result on the set
  of simulator source `fc4513b9…`: 57 runs, 0 disagreements; closed loop 2 of 2; planted faults 46 and 46. The older
  E11 set (format 1) also agrees.
- What the replay shows: two models written from the same reading of the ROM agree; it is no evidence about the chip.
  Fitted, so their agreement is not independent: the fake's timing constants (calibration 225.27 ms, scan times 6.72,
  7.65 and 12.375 ms, periods 9.098 and 12.044 ms, offer timeout, the 0.175 ms early fall with a STOP) were set from
  the twin's traces, and so was the INT level during reset and boot (low in the E11 set, released to the pull-up in
  milestone 2; the fake follows the trace format). Not fitted: which events raise and drop INT and in which order,
  the dump classes and the one-byte shift, the counter that follows a dump (k + 1), the report bytes, and the tool's
  command and restore structure in the closed loop; the planted faults show that the comparison fails when that
  structure differs.

Run: `SEEDS=2000 tests/touchfw/test-cstfw.sh` (`TWIN_DIR` overrides the trace directory).

### 6.2 Guard stub tests

`tests/touchfw/test-cstfw-rec.sh` runs the guard against a fake root (`ROOT`): simulated driver binding, input
devices, uptime (written atomically: a read of the half-written file made the dead-man act early, a likely source of the
timing failures the verification review saw under load **[I]**), a stub `cstfw-rec`, stub `setsid`,
`pidof`, `df`, `date`, `wallview-boot`, `reboot` and `S35wallview-touch`. The stub tool can succeed, hang, crash
(SIGSEGV), exit 1, 3, 4, 5, 6 or 8, print a flash-path message, print wrong info rows, and fail every `restore`. The
cases are timing-sensitive and run one after another on an otherwise idle machine; the guard's poll interval is
0.2 s in the tests (`TEST_POLL`, honoured only with a test root, like the other `TEST_` values), so that the 1 s
pause after every tool exit is measurable. Each mutant runs only the case named for it and counts as killed only by a
`FAIL` line of that case.

Cases: normal batch (also the 1 s pause between tool runs), hung tool, guard and tool killed (dead-man), guard killed
with the tool still running (the dead-man kills the tool before its restore, and starts `S35wallview-touch` with TERM
at its default), stale `done`, lock held, precondition changed between check and lock, bind failure (reboot without
`--force`), `health-off`, a slot-write hold that ends and one that does not, the uptime floor alone (`--force`), no
`reboot` subcommand (`reboot -f`), refused batch lines, end sequence run twice, an `at` item across a wall-clock step,
touch repeat in `notouch` and none in `touch`, `ifnot-frame4`, flash-path message, wrong info rows, dead-man that does
not start, wrong sha256, stops on rc 5, rc 8 and a second rc 6, a second crash or rc 1, 3 or 4, restore failing three
times (stop, three more restores in the end sequence, driver bound) and with a failing bind as well (two binds,
reboot without `--force`), the abort file, the lock owner changed during the run (the lock stays), a bound driver
without input device (no `ok`), `S35wallview-touch` started with TERM at its default, and `recover` of a finished run
while a later run holds the lock (refused, no restore in the middle of the later recording), and a run directory
removed while its dead-man still sleeps, with a later batch recording when that dead-man wakes (it exits, nothing is
restored or bound, the directory is not recreated; the guard before the run token fails this case).
A run directory removed while its run is open and its guard is dead (the dead-man recovers and releases the lock by
the token), and `recover` by hand while the dead-man still waits (the recovery ends ok and the dead-man leaves without acting).

Mutants (20, all killed under `dash`): no dead-man check, no 1 s pause, an end sequence that ignores the driver
state, no re-check after the lock, `--force` always, reboot despite `health-off`, stale run directory accepted, the
record's exit status overwritten by the following restore, three failed restores ignored, no `tool.pid`, the lock
released whoever owns it, `ok` without input device, abort file ignored, rc 1, 3, 4 and crashes counted as good,
`S35wallview-touch` started with TERM ignored, the dead-man started with TERM ignored, `recover` ignoring the lock,
a lock owner text that is the same for every batch, a dead-man that ignores the run token, and a lock of a removed
open run that stays held.

No test may reach a real system command. Before any guard runs, `tests/touchfw/check_guard_commands.py` checks
the guard script statically: every command word must be a shell keyword, one of the guard's own functions, a read-only
or file tool on an allowlist, `$BIN`, or a path under `$R/` (so `wallview-boot` and `reboot` are called as
`$R/usr/sbin/wallview-boot` and `$R/sbin/reboot`); commands such as `reboot`, `poweroff`, `halt`, `wallview-boot`,
`rmmod`, `insmod`, `modprobe`, network tools, `mount`, `sudo`, `eval` and any absolute path are refused, also
inside `$( )`, `sh -c` strings and commands passed to `exec`, `setsid`, `limited` or `untrapped` (a wrapper's own
`exec "$@"` is checked where the wrapper is called); every write redirection and
every `rm`, `mv`, `cp`, `mkdir`, `tee` argument must lie under the test root (`$R`, `$D`, `$LOG`, `$LOCK`, `$DRV`, or
variables assigned only from those); `kill` is allowed only as `kill -0`, on the guard's own children, or on a pid file
of the run directory checked by `ours` just before (its command line must name the run directory; without `/proc`,
`ps`; otherwise no kill); all path variables must start with `$R/`. A self-test plants 17 forbidden constructs into
copies of the guard (bare `reboot`, bare `wallview-boot`, `/sbin/reboot`, a write to `/sys`, an unrooted driver path,
`kill` without the check, `kill -KILL 1`, `poweroff`, `ip link`, no test-root check, `eval`, `rm` outside the root,
`reboot` in `sh -c`, `halt` in a substitution, `exec` of another command, the dead-man's start replaced by
`poweroff`, `reboot` through `untrapped`); each must be
detected, otherwise no guard runs. With `ROOT` set, the guard refuses to start unless `ROOT` is absolute and holds the
marker `.cstfw-rec-test-root`; the harness creates test roots only under its own work directory and starts the guard
only through a wrapper that checks the marker. Runs in the VM use the unprivileged user (uid 501) and a temporary
directory; the VM's unprivileged user namespaces are disabled, so a namespace sandbox was not available and the static
check is the proof.

Shells and results: under `dash` on the Mac every case passes and 20 of 20 mutants are killed (2026-12-06, with the run token). Under BusyBox `ash`
1.36.1 in the VM, as uid 501 in a temporary directory, with `sh` itself resolved to BusyBox so that the dead-man and
the bind's `sh -c` also run under `ash`: 28 cases, 0 failures (the two cases that inject faults through the `df` and
`setsid` stubs are left out, because `ash` runs its own applets instead of stubs found through `PATH`; there the
`/proc/<pid>/cmdline` branch of `ours` is the one used, as on the panel). In the same run
`tests/touchfw/dryrun-cstfw-rec.sh` (normal batch, hung tool, guard killed with the tool alive) passed all 15 checks in
about a minute. It needs no Python or Perl and touches nothing outside its test root; the panel's own BusyBox gets
the same checks in the window (8.0, P1).

### 6.3 Binary proof

`tests/touchfw/proof-cstfw-rec.sh` builds both variants in the VM and checks, for `cstfw-rec`, that each check is clean
and, for the normal build, that it hits (so each check can fail): the preprocessed source of `cstfw.c` itself has no
`0xa0` token and no call or definition of the compiled-out functions; `llvm-nm` lists none of them; `strings` shows
none of the tool's boot or flash messages; `llvm-objdump` shows no `mov`/`movk` immediate with low byte `0xa0`; the
usage text is `usage: cstfw-rec reset|restore`. The last immediate check only supports the others: a boot byte in a
constant table or a computed value would not show there; the preprocessor and symbol checks and the fake bus's byte
allowlist carry the argument. Both builds of the fixed source passed every check and gave the same `cstfw-rec`
(3.1); both logs are kept with the binary.

## 7. Safety argument

- **Host side.** The session binary contains no boot or flash code (6.3); the fake bus shows the written bytes, the
  quiet rule and the reset on every exit path on scripted and random input and kills the mutants (6.1). The guard's
  allowlist cannot express `flash`, `boot-*`, `peek`, `watch` or `info`, and the binary refuses them.
- **No boot window.** No transfer within 60 ms of a reset release in the tool (enforced in its transfer function) and
  across processes (1 s pause); the driver probe waits 60 ms after its reset. After an unexpected chip reset the tool can
  send one write and one read before it notices (the request `80 01` and the dump read, when INT reads high while the
  boot loader acknowledges); after any refused transfer, bad check sum or lower counter the transfer function keeps
  100 ms of silence, so nothing further reaches that boot window (3.2 steps 2 and 6). In schedule 0 the pair is the
  report read and the acknowledge `D0 00 AB`, sent without checking the report, as the kernel driver does. None
  carries an `A0` byte; what the boot loader does with them is **[U]**, the same exposure class as the kernel
  driver's and the vendor ESD check's in normal use. The `reset` subcommand does not arm the silence: its seven info
  reads and `D1 09` run from 60 ms to about 90 ms after its own reset, so only an unexpected second reset inside
  those 30 ms could put the remaining reads into a boot window. The guard's 1 s pause after every tool exit does not
  cover that (it lies inside one run); it covers only the step to the next run, which starts with its own reset and
  60 ms quiet anyway. Accepted for the window; the flag is to be set in `reset` the next time `cstfw.c` changes. In the dump modes the watchdog reset is off and no HardFault is known. `D1 0E` cannot be
  sent.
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
- **Rest of the system.** While the panel lock exists, the health supervisor (`wallview-health`) stays in soft inhibit:
  no kiosk or agent restart and no display or Wi-Fi recovery during a run. The hardware watchdog is fed by
  `wallview-guard`, a separate process the guard never signals (it kills only processes started from its run
  directory); `cstfw-rec` runs at SCHED_FIFO 50 on one of four cores and sleeps every loop, so the feeder is not
  starved. A run starts only on a validated A/B slot (8.1), so the guard's reboot rung cannot end a slot trial before
  it is marked good.
- **Race at the end of an offer.** `80 01` arriving as the offer ends can reach `0x0d58` with a stale byte count and
  store `0x80` to RAM `0x200000e1`; cleared by the reset.

## 8. Procedure

### 8.0 First part of the window: P1-P3

They run before batch U, under our lock and inside the window's Start and Done comments in issue #7 (the Start
comment names P1-P3 and U). `PANEL` is set at run time and never written down. Any stop below ends the window: Done
comment with what was seen, nothing further on the panel.

**P1. The guard on the panel's own shell (no controller, no driver, no real lock involved).**

1. `tools/panel-lock.sh root@PANEL acquire "t3-mac · touch raw recording #67 · P1 dry run, no controller"`.
2. Upload `tools/touchfw/cstfw-rec.sh` and `tests/touchfw/dryrun-cstfw-rec.sh` from the window commit to a new
   `/tmp/touchrec-dry/`; compare sha256 on both sides. The guard's sha256 is the one `check_guard_commands.py` passed
   on the Mac.
3. `sh -n /tmp/touchrec-dry/cstfw-rec.sh` under the panel's BusyBox `ash`: no output, exit 0.
4. Read-only: `for a in setsid sha256sum pidof tr awk sed df tee sort cut grep ps; do command -v $a >/dev/null || echo "missing $a"; done`
   prints nothing; `ls -l /sbin/reboot` shows the file; `grep -c 'reboot \[--force\]' /usr/sbin/wallview-boot` is
   `1` (0 means the reboot rung would use `reboot -f`; tell the coordinator before P3); `echo "${ROOT-unset}"` prints
   `unset` in the shell that will start the guard, and the start command sets `ROOT=` anyway (4).
5. `sh /tmp/touchrec-dry/dryrun-cstfw-rec.sh /tmp/touchrec-dry/cstfw-rec.sh /tmp/trtest`: a stub `cstfw-rec`, stub
   `wallview-boot`, `reboot` and `S35wallview-touch`, a simulated driver directory and uptime, all under the marked
   test root `/tmp/trtest`; the panel's real `setsid`, `pidof`, `df`, `sha256sum`, `ps` and `/proc/<pid>/cmdline`.
   Cases: normal batch, hung tool, guard killed while the tool hangs (the dead-man acts, kills the tool first,
   recovers). It ends with `dry run: 0 failures` after about a minute. Afterwards
   `rm -rf /tmp/trtest /tmp/touchrec-dry` and release the lock.

Stop: `sh -n` fails, an applet is missing, `ROOT` is set, or any `FAIL` line of the dry run.

**P2. The binary.** Only `cstfw-rec` with sha256 `55a5386250324a314139a17300445098895d085aa3b0efbcf7f4d629a787e21f`
may be uploaded. Before the upload, on the Mac: `git show <window commit>:tools/touchfw/cstfw.c | shasum -a 256` is
`d487b2f4a8a1668f59695643de5d9ac9b276f3d8e2300218233a12ca04e32282` (the source the binary was built from twice with the
same result, 3.1), the file's own sha256 is the pinned one, and both proof logs kept with it show `RESULT: PASS` for
that source.
The pinned sha256 is the guard's sha256 argument (the guard refuses any other file) and goes into the Start comment.
No rebuild for the window; a rebuild must give the same sha256, or the binary goes back to review.

**P3. Pilot batch** under the guard as for every batch (8.3 steps 2-7; run id `P-<UTC minute>`, kind `notouch`): `reset`,
`record 0 5 0 none`, `record 1 10 5 late`; under a minute with the driver unbound. Its output is copied to the Mac and
read against the frozen predictions (`predictions-U3.json`, sha256 `3a32be71…`, frozen when that hash is posted in issue #67, which supersedes `predictions-U2.json`
(`af06d7c3…`, kept frozen) and adds variant S2, 8.0.1; entry SIM-U3-n is SIM-U2-n, and the checker still prints the
U2 names; signal `predictions-signal-v4.json`,
`39bad8fe…`, which supersedes v3 and changes only the step rule) before batch U starts. `tests/touchfw/check_pilot.py
<copied run directory> --dmesg clean|errors` checks the five criteria below mechanically and prints the
prediction-related values as results (`tests/touchfw/test-check-pilot.sh` trips each criterion on fake-bus output).
Batch U starts only if none of these holds:

1. `guard.result` does not begin with `ok; driver bound, input device yes`; the first line of `guard.log` does not end
   with `root /`; the lock is still held after `done`; `dmesg` shows touch errors.
2. A record exits with any code other than 0 (SIM-U2-12 predicts 0), or any `T … restore FAIL` (in the records' own
   output or in the guard's restores); a restore without the post-reset pulse, or whose three counters are not valid,
   the first at most 60, rising by 5.
3. Any `U`, `X` or `M` line, `V framing`, `V eaten` or `V norelease` (none is expected in a quiet minute; each means
   the chip or the bus does something the safety argument does not cover). `V stopmodel` stops unless the record file
   that holds it has S2 framing and fall timing: `shift1=0` on its end line and every `P` line with an INT fall at
   most 1.1 ms after its read end (SIM-U3-10, S2, [-0.2, 1.1] ms). A mixed file, a shifted one, a slower or a missing
   fall stops. S2 behaviour is covered by the safety argument: its framing is aligned as under S0, so classification,
   touch detection and the end checks run as tested, and its dump rate is that of S1, at most about 19 per second
   (1.2), which the frozen S1 variant and its twin runs already covered. The spacing (SIM-U3-9) is not checked here.
4. `record 0`: no `D` line of the release report (byte 6 `ab`, point count 0, SIM-U2-4), or `touch=` above 0.
5. `record 1`: not exactly five `P 1` lines of 270 bytes and one `P 4` line of 152 bytes (SIM-U2-1, -2); `shift1`
   neither 0 nor 6 (dumps and snapshot either all aligned or all shifted, SIM-U2-11); end reason other than `count`.

Not a stop: values that fit neither prediction variant (for example SIM-U2-3, -6, -9; SIM-U2-10 only beyond rule 3). They are results; they are
written into the pilot's Done note and compared before U, and U runs as planned.

#### 8.0.1 First pilot P-1241 and variant S2

The first pilot (P-1241, 2026-12-05, `predictions-U2.json` and the rule 3 above without its S2 clause) **stopped on rule
3** and batch U did not run. That FAIL stays on record; the rule was right for the predictions frozen then. Its record
file had six `V stopmodel` lines: every dump and the snapshot were aligned (`shift1=0`), and INT fell 0.02 ms after the
read end, spacing 25.01 ms. In `predictions-U2.json` S0 predicts aligned framing with a fall after 33 ms and S1 a fall
at once with every line shifted (SIM-U2-9, -10, -11), so the pilot matches S0 on framing and S1 on timing: no frozen
variant, a miss of the STOP model. A rule 3 that accepts this pattern cannot follow from S1, whose own SIM-U2-11
forbids it; accepting it under the old file would fit the rule to the pilot.

Instead a new model was written, to be frozen (its sha256 posted in issue #67) before any further recording. Variant S2: the I2C peripheral raises an event
at the STOP that ends a transfer whose last segment is a read, and none at the STOP of a write-only transfer such as
`80 01`. S2 was formed **from the pilot data**, so P-1241 is not evidence for it; only the next window can refute it or
replicate the pattern. The simulator twin of the final script (unchanged since U2) ran S2 under RAM zero and random; every value
and tolerance in `predictions-U3.json` comes from those runs and the tolerance rule of U2, none from the pilot: on the
time entries the frozen S1 value and interval moved by the simulated S2 − S1 difference (+0.1 ms). S2 predicts every
dump and snapshot aligned, read end to fall 0.1 ms [−0.2, 1.1], SIM-U3-9 25.5 ms [24.9, 26.3], and every other entry
as in U2, except that SIM-U3-10 now also covers the snapshot lines for all variants, with unchanged values (simulated under RAM zero and random; RK not simulated). The STOP question is decided on SIM-U3-9, -10 and -11
jointly; S2 is refuted by a single shifted line, a single fall outside the interval or missing, or SIM-U3-9 outside its
interval, across hundreds of dumps and about 15 snapshots in early and late entry and modes 1, 4 and 5 (the pilot had
5 dumps and 1 snapshot, late entry, mode 1). Every line counts whatever its cause; none is excluded afterwards as a
host stall. If S2 survives, the outcome is "S2 not refuted", not a confirmation: these entries separate S2 from S1 only
by framing and from S0 only by timing, the observations S2 was formed from, so batch U replicates the pattern over
more conditions but cannot tell S2 from another mechanism with the same observables (for example an event at every
STOP that the firmware clears after `80 01`), and no entry tests the "no event after `D1 xx`" part. Pilot rule 3 now accepts `V stopmodel` only for files with S2 framing and fall timing (same interval; spacing not
checked), set before recording;
`cstfw.c`, the pinned binary and its proofs are unchanged.

P-1241 also gave 4.08 ms from `K d10c` to the next rise for its end snapshot, outside the all-variants interval of
SIM-U2-3 (5.1-7.9 ms). That entry does not depend on the STOP variant and keeps its interval in U3; it is scored as a
result, not a stop.

### 8.1 Preconditions

- Reviews of this document, the `cstfw.c` diff, `cstfw-rec.sh` and the tests closed without findings; sources frozen
  by sha256 and committed; `cstfw-rec` is the pinned binary (8.0, P2); 6.1-6.3 pass on the frozen sources, 6.1 with the
  twin trace set and its manifest hash named in the Start comment; the guard cases ran one after another on an idle
  machine (a case that fails is rerun alone; if it then passes it is recorded as flaky by name, not as a pass of the
  first run).
- Frozen predictions: the signal expert's and the simulator engineer's prediction files for the batch exist and their
  sha256 values are posted in issue #67; no batch without both. Both hashes go into the Start comment.
- Jakub's go in the coordinator's thread. Batch F needs him at the panel and blocks nothing.
- Read-only checks right before each batch: issue #7; lock free; no failed-flash marker, no `/tmp/cstfw.run`; driver
  bound; the booted A/B slot validated by the health supervisor (`/run/wallview/health/validated`); panel clock
  within 2 s of the Mac; 50 MB free in `/tmp`. `PANEL` is set at run time and never written down.

### 8.2 Batches

U (unattended): `reset`; `record 4 10 1 early` and `record 4 10 1 late` alternating, five each; `record 1 10 300 early`
and up to two `ifnot-frame4 record 1 10 300 early`; `record 15 120 1000 late`; `record 1 200 2000 late`;
`record 0 60 0 none`; `reset`. About 11 min under the lock. I2 and I3 (later in the day): `reset`,
`record 1 120 1000 late`, `record 15 60 300 late`, `reset`; about 5 min each.

F (Jakub at the panel): one guarded batch per item, driven from the Mac by the batch-F kit (8.4), which shows each
step on a guide page, times the phases against the record start the guard reports, checks every item right after it
and repeats only an item that fails its check. 15 finger and control items (F00-F16 without F01 and F10) and an optional, exploratory stylus block
(S1-S4); the items, their batch lines, pass criteria and consumers are in 8.4. Two changes against the earlier
single-batch plan: the mode-15 records use `max 2000` instead of 1000, because alternating modes 1 and 5 take about
57 ms per dump and 1000 dumps would end the record at about 57 s, before the holds end; and two items are new (F13
mode-0 two fingers and palm, F14 rest then circles). About 19 min for the finger block, 5 min for
the stylus block; afterwards one tap on the kiosk confirms touch end to end. Run on 2026-12-06 (session
`F-view-20261206-1359`, 14:02-14:36 UTC, 19 items passed, scored once; section 11).

### 8.3 Steps (Mac)

1. Preconditions (8.1), both prediction hashes.
2. Upload `cstfw-rec`, `cstfw-rec.sh` and `batch` to a new `/tmp/touchrec/<id>/`, compare sha256 on both sides;
   `cstfw-rec` without arguments prints the usage and returns 2 (no lock needed for a new directory in `/tmp`).
3. Start comment in issue #7.
4. Start the guard (one SSH command with `ROOT=`, section 4).
5. Poll `status` and `guard.result` every 15 s; `refused lock held`: wait or ask, never break it; after an SSH
   `rc 255` reconnect and read the status, never start a second guard.
6. On `done`: `guard.result` begins with `ok`; the first line of `guard.log` ends with `root /`; lock free; driver
   link, input device, `wallview-touch`; `dmesg` without touch errors (read on the panel, not copied).
7. Copy `out/` to `local/touchrec/<id>/` and to the second copy, compare sha256, remove `/tmp/touchrec/<id>` only
   once its dead-man has exited (`deadman.pid` no longer names a live process whose command line names the run
   directory; it exits within 5 s of `done`). Before the run token (section 4) a dead-man whose directory was gone
   never saw `done`, waited until deadline + 120 s and then ran the end sequence in the middle of a later batch; the
   batch-F kit's offline test found it (8.4). Since the run token that dead-man exits; waiting for it stays as a second
   line of defence, and nobody removes a run directory by hand.
8. Done comment.

F runs steps 2 and 4-7 once per item through `fkit.py` (8.4), under one Start and one Done comment for the whole
session; the guard takes and releases the lock for each item, so the lock is free for a few seconds between items and
during a pause (the Reservation in issue #7 covers the session).

Lock owners, as given to the guard: `t3-mac · touch raw recording #67 · unattended, read-only, no flash` (P, U, I2,
I3) and `t3-mac · touch raw recording #67 · finger, read-only, no flash` (F); the guard appends ` · <run id>`, which
is the text `panel-lock.sh status` shows and the one to name in comments.

Start comment (U; adapt duration and owner for I2, I3, F): "Start: development panel, touch controller raw-frame
recording, unattended, no finger (issue #67; `docs/touch-raw-recording.md` at <commit>; `cstfw.c` sha256 <…>,
`cstfw-rec` <…> built without boot-loader or flash code; `cstfw-rec.sh` <…>; predictions: signal <…>, simulator <…>).
Read-only: no flash write, no boot-loader traffic; debug modes `D1 0A`/`D1 0C`/`D1 0D`; every run ends with a reset
pulse. A guard on the panel takes and releases the lock itself, under the owner `<owner> · <run id>`, which is what
`panel-lock.sh status` shows. Touch driver unbound for about 11 min, kiosk without
touch; nobody may touch the panel until Done. Undo: the guard resets the controller, rebinds the driver and releases the
lock by itself at the latest <UTC>, also if this session or Wi-Fi drops; if the driver does not bind it reboots the
panel with `wallview-boot reboot`, never against Jakub's `health-off` switch or a slot-write hold. Possible end state:
with `health-off` set or a slot-write hold that outlasts the guard, the driver stays unbound without a reboot and touch
stays off until someone binds it. By hand: `sh /tmp/touchrec/<id>/cstfw-rec.sh recover <id>` (it refuses while a
later batch holds the lock), or reboot. Lock owner: `<owner> · <id>`."

Done comment: "Done: raw-frame recording <U|I2|I3|F>. Items: <rc list>. Stops: <none | reason>. Controller: S info rows
(`d20c 28 8f 09 42`) before and after, restore checks <n>/<n>. Driver bound, input device, `wallview-touch` running,
dmesg clean<; touch confirmed by Jakub's tap>. Lock released by the guard <UTC>. Data in `local/` (not committed). Undo
needed: none."

### 8.4 Batch F kit

Jakub's requirements (issue #67): one session with nothing repeated, Czech step-by-step guidance, visible progress and
duration, every step checked at once and only a failed step redone, safe to pause and resume, the panel restored by
itself, rehearsed without him first, finger data that cover what later phases need, predictions frozen beforehand, and
an optional stylus block with its own predictions.

The kit lives in `local/touchfw-sim-scratch-20261202/touchrec/F-kit/` (not committed; Czech guide texts stay in
`local/`): `items.json` (items, targets, paths, Czech texts), `batch/*.batch` (one guard batch per item),
`fcheck.py` (checker), `fkit.py` (session), `guide.html` (guide page), `fakepanel.py` (synthetic records and a stub
`cstfw-rec`), `selftest.py` and `e2e.py` (offline tests), `predictions-stylus-draft.json`, `steps.txt` (operator
steps) and `SHA256SUMS`. It uses the pinned `cstfw-rec` and `cstfw-rec.sh` unchanged.

**Flow per item.** The guide shows the step number, title, what to do and the expected duration, with Start and
Pause. Start: "hands off" countdown; the session uploads a fresh `/tmp/touchrec/<item>-<HHMMSS>/` from a staging
directory (sha256 checked on both sides), starts the guard (kind `touch`), waits until `status` names the record and
then plays the phases against that moment: full red "hands off" screens for hands-off phases, rings at the targets, a dot
that moves along drag paths at 125 raw units/s, a countdown per phase. After `done` it fetches the run (sha256
compared), keeps a second copy, runs the checker and shows a pass screen (continues after 4 s) or the reasons and
a Repeat button. F15 is the exception: its batch line is `at <epoch> record 415 …`, so the guard unbinds the driver
before Jakub places his finger (a finger on a bound driver would press the Home Assistant page) and the guide counts
down to the reset; the "finger on T1" screen stays until the session sees the record start (up to about 4 s after the
`at` time), and the 3 s hold is timed from that moment, not from the `at` time. The guide's start time is saved per
run (`guide.json`, `guide_epoch` in `state.json`) and the checker reports `guide_gap_s`, guide start minus the record's
`T start` `CLOCK_REALTIME` (negative: the guide started first; includes the Mac-panel clock offset, at most 2 s by
preflight). A guard that refuses because the panel lock is held (for example while Jakub's pause lets another agent
work) is not fetched: the item waits and is offered again; a refusal for an `at` time already past is a redo; any other
refusal halts. State is written atomically to `state.json` after every step; a pause during a record lets the
record run to its cap and marks the item for redo; an interrupted session (Mac asleep, SSH lost, process killed) is
started again with the same command and first finishes the open run (it never starts a second guard for it), then
redoes that item; a second `fkit.py` on the same directory refuses to start (lock file `fkit.pid`), and the
session runs under `caffeinate -i`. Lost SSH while waiting for the record is ridden out up to the run's done limit;
"guard did not start" needs a successful poll that shows no `guard.log`. A halt (guard result other than `ok`,
`U`/`X` lines, a `framing`/`eaten`/`norelease` check, a record end reason other than `cap`, wrong info rows, a failed
restore, wrong root) stops the session with exit 2. Only a halt after the run's guard finished with the input device
back says on the guide that the panel restored itself; a halt while a run is open (lost contact, a timeout) says hands
off and the time by which the guard or its dead-man restores the panel at the latest (guard deadline + 120 s + 90 s),
and the end check's halt claims nothing. A started run whose directory is gone, or `/data/wallview/touchrec-last.log`
newer than the session, halts (a guard rebooted the panel); `--clear-halt` acknowledges both. The checks and ways back
for every halt (`cstfw-rec.sh recover <id>`, `/etc/init.d/S35wallview-touch start` under the panel lock) are in
`steps.txt` step 10. Remote run directories are removed only after their dead-man has exited (8.3 step 7), never by
hand. Preflight also requires `wallview-touch` running. At the end: read-only end check (driver, input device,
`wallview-touch`, lock free, dmesg), Jakub's tap, `summary.txt`.

**Items.** Times are in seconds from the record start; "lead" is a hands-off start. Holds are 10 s on, 3 s off at
T1-T5 unless stated. Targets (raw X, Y): T1 210,203; T2 240,203; T3 210,222; T4 240,222; T5 450,203; T6 210,400;
C 240,240; paths A 150,203→330,203, B 240,100→240,380, C 180,185→300,295; screen x = raw Y, screen y = raw X.

| Item | Batch line | Cap | Jakub does | Automatic pass | Used by |
|---|---|---|---|---|---|
| F00 | `reset`, `record 0 5 0 none` | 5 | nothing | info rows of image S; no pressed read; a release report | start identity |
| F02 | `record 0 20 0 none` | 20 | 10 double taps at T1, one per 1.2 s | 9-12 bursts, at least 9 within 60 units of T1 (merged double taps are not penalised) | double-tap off-time (signal plan 5.6 item 4) |
| F03 | `record 0 100 0 none` | 100 | extended guide: rest at C, circles, light drags, edges and corners | pressed in at least 40 % of the guided time, all four quadrants, 3 of 4 corners within 90 units | P-F3-1..8, G-TRK-2, simulator moving input, mapping check (quadrants and corners) |
| F04 | `record 15 70 2000 late` | 70 | light holds T1-T5 | per hold: a mode-5 centroid at difference >= 12 in at least 70 % of dumps, median within 45 units | P-F1-2, P-F1-3, replay input for S and S7 |
| F05 | `record 0 70 0 none` | 70 | light holds (mode-0 twin of F04) | per hold: pressed at least 30 % of the window, median within 45 units | report side of the same scene |
| F06 | `record 0 70 0 none` | 70 | firm holds | as F05 | report side of firm holds |
| F07 | `record 15 70 2000 late` | 70 | firm holds | as F04 | P-F1-1, P-F1-2, replay input |
| F08 | `record 15 60 2000 late` | 60 | a 1 Kč coin (20 mm, metal) at T1-T4, one fingertip on its centre | as F04 | coin against tremor (signal plan 2.3) |
| F09 | `record 15 60 2000 late` | 60 | slow drags A, B, C behind the dot, 15 s each | per drag: centroid in at least 60 % of dumps, at least 60 % of the path covered | F2 drags, simulator moving footprint, replay input |
| F11 | `record 0t 100 0 none` | 100 | extended guide again | as F03 | F3 second run, counter every 200 ms |
| F12 | `record 15 30 2000 late` | 30 | two fingers on T1 and T6 for 10 s, then a flat palm at C for 6 s | two peaks within 100 units (summed) of T1 and T6 in half the dumps; palm: at least 12 nodes at difference >= 24 in half the dumps | F4, G-TRK-5 |
| F13 | `record 0 25 0 none` | 25 | the same (new) | two points in at least 30 % of reads, near T1 and T6; palm: a palm report or a 3+ point report | G-TRK-5, palm INT pulse width (G-TIME-3 item 1) |
| F14 | `record 15 45 2000 late` | 45 | finger at C at rest 15 s, then slow circles 20 s without lifting (new) | rest: centroid within 60 units of C in 70 % of dumps; circles: centroid in half the dumps, spread >= 20 on both axes | G-TIME-7 (lift or signal under threshold) |
| F15 | `at <epoch> record 415 25 2000 late` | 25 | finger on T1 before the reset, 3 s after it, then lift | mode-4 snapshot present; the T1 node shows the finger after the lift (difference >= 12 in half the dumps, or a mode-1 step >= 12) | F5, simulator: the same nodes at two AFE settings |
| F16 | `reset` | - | nothing | info rows of image S | end identity |
| S1 | `record 15 60 2000 late` | 60 | rubber stylus: holds 6 s on, 2 s off at T1-T5, drag A 12 s | presence: median peak near the target >= 6 above idle or a centroid in half the dumps; drag: half the dumps | exploratory |
| S2 | `record 0 50 0 none` | 50 | rubber stylus: 5 taps at T1, holds 4 s on, 1.5 s off, drag A 10 s | hands-off lead only; everything else is recorded as metrics | exploratory |
| S3 | `record 15 60 2000 late` | 60 | disc stylus, as S1 | as S1 | exploratory |
| S4 | `record 0 50 0 none` | 50 | disc stylus, as S2 | as S2 | exploratory |

Every mode-0 item also fails (redo) on a pressed read inside its hands-off lead less 0.5 s (the guide starts when the
session sees `status` name the record, slightly before the tool's `T start`, so a prompt finger must not count as
early). Pass criteria deliberately do not select on
predicted quantities: presence in mode 15 uses difference 12, not the detection threshold 37; mode-0 hold and drag
coverage needs only 30 % (dropouts are what F3 measures); double taps that merge are not penalised. A stylus item is
accepted after one check-based redo (runs stopped by Pauza, interrupted or refused do not count), because its signal
strength is the quantity measured.

**Time.** Caps add up to 750 s (finger and control) and 220 s (stylus). Per item about 25 s more: about 4 s from the
guard start to the record, about 3 s of restore and 4 s of end sequence (measured in I3-2136), fetch and check about
3 s, 3 s countdown and about 8 s of reading. Finger block about 19 min, stylus block about 5 min, one or two redos
about 1.5 min each: about 27 min in all. The driver is unbound for the cap plus about 6 s per item (at most 106 s,
F03 and F11); between items and during a pause touch works normally. The rehearsal replaces the 25 s estimate with
the measured overhead.

**Decisions (2026-12-06, the kit thread; implementation details, so Jakub is not asked).**
- The guide runs on a phone or tablet (`http://<Mac>:8470/`, a 480×480 stage scaled to the screen). The kiosk URL is
  not changed, so no URL rehearsal under the panel lock and no risk to the dashboard. The price is aim: T1-T4 are
  only 30 raw units (about 5 mm) apart and cannot be hit exactly from a picture elsewhere, so the hold checks of
  F04-F08 accept a median within 45 units of the target, the guide says that a few millimetres off is fine, and the
  analysis classifies each hold by its measured centroid (node centre or column boundary for P-F1-1), never by the
  target it was meant for; a P-F1 entry with no hold in its class is "not measured".
- The idle reference of P-F1-1 and P-F1-2 comes from the same item, never from batch U or I: the common-mode level of
  mode-1 raw moves by up to 5 counts between sessions and about 1 count per 15 min within one (11, I5 correction).
  `tests/touchfw/score_batch_f.py` (test `test-score-batch-f.sh`) takes the mean of the item's mode-1 dumps in the
  hands-off lead (before 2.5 s) whose nearest mode-5 dump has no node at difference 12 or more; with fewer than 5 such
  dumps it adds the quiet mode-1 dumps of the off gaps (1.5 s after the lift to 0.5 s before the next hold), and with
  fewer than 5 in all the entry is "not measured" for that item. A hold counts when at least 70 % of its mode-5 dumps
  (1.8 s after the planned start to 0.2 s before the end) have a centroid at difference 12; its class is node centre
  (median centroid within 10 units of a column centre) or column boundary (within 10 units of a boundary between
  columns), in both cases within a quarter row pitch of a row centre; other holds are not used.
- The coin of F08 is a 1 Kč coin (20 mm, steel), the common Czech coin inside 18-20 mm.
- F01 (mapping taps) is dropped: F03's quadrant and corner checks catch swapped or mirrored axes. F10 (mode-0 drags)
  is dropped: F03 and F11 give mode-0 dropouts during drags, and F09 the raw side of the drag scene. F13 and F14 stay
  (the only data for G-TRK-5 in mode 0 with the palm INT pulse, and for G-TIME-7).
- `max 2000` stays in the record-15 lines; the cap, not the count, ends the record (checked in the rehearsal).
- The stylus block is exploratory: every entry of `predictions-stylus-draft.json` is a guess with no stylus data
  behind it, so it is not frozen; S1-S4 are recorded as metrics, nothing in them counts as a hit or a miss. The block
  stays optional and is offered once.

**What Jakub does, and what needs no person.** Only steps that need a finger remain for Jakub: F02-F09 and F11-F15,
optionally S1-S4, and one tap at the end check. F00 and F16 (identity), preflight, uploads, the guard, checks,
the end check and the panel restore run without him. Answered before his session without a person: the guard on
the panel's BusyBox, the `at` line of F15 against the panel clock, the record-15 duration with `max 2000`, the
checker on real no-touch records and the per-item overhead (rehearsal); the time-model entries for touched records
(simulator file for F, frozen before the session); the guide display question (decided above).

**Coverage.**

| Consumer | Items | Gap left |
|---|---|---|
| P-F1-1..3 (signal v4, holds) | F04, F07; mode-0 twins F05, F06 | none |
| P-F3-1..8 (counter after every report) | F03; cadence control F11 | none |
| Double-tap off-time | F02 | none |
| Coin against tremor | F08 | one coin (1 Kč, 20 mm) |
| Simulator: the same nodes at two AFE settings | F15 | none |
| Simulator: moving footprint | F09, F03, F11 | none |
| Replay input for S and S7 (front half) | F04, F07, F09 and their mode-0 twins | P-S7-* need the flash series; F records only their input |
| G-TRK-2 (false lift-offs at node corners) | F03, F11 | corner crossings are guided, not placed on node corners |
| G-TRK-5 (two fingers, palm, corners) | F12, F13, F03, F11 | water, wet finger and soak are not in F |
| G-TIME-7 (gap: lift or undetected finger) | F14 | none |
| G-TIME-3 (palm INT pulse; mode-0 clock) | F13 | the no-ack variant cannot be done with `cstfw-rec`; F gives no mode-0 clock discriminator |
| Physical scale (raw unit in mm) | none | assumed 0.16 mm per unit; F does not measure it |
| Stylus | S1-S4 | exploratory, no frozen predictions |

**Tests (offline).** `selftest.py`: the checker on synthetic records of every item under good, none, wrong-target,
early-touch and faint scenarios, plus guard stops, fail, refused lock, rc 4, `U` line, framing, a wrong root, a
prompt finger inside the lead tolerance, an end reason other than `cap`, the guide gap and the halt texts (78 cases).
`e2e.py`: five sessions against a fake root with the pinned guard under `dash`, an SSH stub and a stub
`cstfw-rec`: a full session with a failed check and its redo, a pause before an item, a pause during a record, the
session killed during a record and resumed, a faint finger and a stylus without signal; a `U` line that halts; a
foreign lock that is waited for and a guard stopped by rc 8 that halts, with the restart refused until
`--clear-halt`; a second `fkit.py` on the same directory refused, a lock taken by another agent after preflight (the
guard refuses, the item waits and then passes), an 8 s SSH outage right after the guard start (ridden out with one
guard), preflight halts without `wallview-touch` and on a new `touchrec-last.log`, a started run whose directory is
gone (halt with the hands-off text, dropped only with `--clear-halt`); a stylus item paused once and then accepted
after one check-based redo; and a full rehearsal. Each case checks that the driver is bound, the lock free, no reboot was asked,
no flash command was sent, no guard or dead-man is left running and no process binds the driver after its run
directory is gone.

**Rehearsal on the panel (before Jakub's session).** `fkit.py --rehearsal`, no finger, under the owner
`t3-mac · touch raw recording #67 · F rehearsal, no finger, read-only, no flash`; every item once, starting by itself;
about 23-25 min, the lock held by the guard for each item (about 70 % of the time). It proves what the fake root
cannot: BusyBox `sha256sum`, `tar`, `kill -0` and `/proc/<pid>/cmdline` on the panel, the `at` line of F15 against
the panel clock, the record-15 duration with `max 2000` (the cap, not the count, ends the record), the checker on real
no-touch records (F00 and F16 pass; the other items end as "rehearsed" for want of touch, never as a halt), the
dead-man wait before removal, and the real overhead per item (to replace the 25 s estimate). Way back: the guard and
its dead-man restore the panel by themselves; a halt is handled by `steps.txt` step 10.

**Rehearsal result (2026-12-06, 2026.12.1.dev42, development panel).** P1 first, under its own lock: `sh -n` clean, no
applet missing, `ROOT` unset, the `wallview-boot` reboot form present, BusyBox `date -r` works, dry run 15 ok and 0
failures. Then `fkit.py --rehearsal`: 22 min 09 s, 19 guards, every item rc 0, no halt and no stop; F00, F16, S2 and S4
pass (S2 and S4 are no-touch controls), every finger and stylus item ends as "rehearsed". Every `guard.result` reads
`ok; driver bound, input device yes, wallview-touch yes`, and each run directory was removed only after its dead-man
exited; no reboot, lock free and `/tmp/touchrec` empty at the end. The panel and Mac clocks agreed to the second, and
the F15 guard (`at` 12 s ahead, `record 415 25 2000`) took 46 s. Record 15 with `max 2000` is time-bound: 70 s gave
1235 dumps (about 57 ms each), 45 s gave 796. Measured overhead: 1329 s in all against 970 s of caps, about 19 s per
item with nobody reading (about 10 s inside each guard beyond the record, 7-8 s between guards for fetch, check and
start); with about 8 s of reading per item the 25 s estimate stands, and Jakub's session stays at about 27 min.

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
- Q3: which STOPs raise an event: none (S0, the last chunk times out after 33 ms), every one (S1, shifted dumps, INT
  fall at the read end) or only one ending a read (S2, aligned dumps, INT fall at the read end; formed from pilot
  P-1241, 8.0.1)? It also sets the dump rate (part of G-I2C-9).
- Q4: initial value of `dump_divider` after reset.
- Q5: whether bit 7 of `0x40000000` is set again after the mode-entry sequence **[U]**; early against late snapshots.
- Q6: mode 6 for the AFE model, with its own review.
- Q7: guided pages while the driver is unbound (signal expert).

## 11. Results

- P-1241 (pilot, 2026-12-05): stopped on pilot rule 3 (`V stopmodel`), batch U not run; panel left healthy; data in
  the session's local run directory. See 8.0.1.
- P-1604 (pilot again, 2026-12-05, image 2026.12.1.dev30, browser WebKit): items rc 0 0 0, pilot checker PASS
  (criteria 1-5); SIM-U2-3 4.58 ms (a result, not a stop), -6 16, -9 24.89 ms (four gaps), -10 0.02 ms.
- U-1612 (batch U, same session): 18 items, every rc 0, no stop, restore 33/33, both `ifnot-frame4` runs ran (U13a
  and U13b had `frame4=no`). Scored once against the frozen `predictions-U3.json` and `predictions-signal-v4.json`
  with `tests/touchfw/score_batch_u.py` (U3-U12 are the record 4 runs in batch order, early ones U3, U5, …, U11; then
  U13a-c, U14 record 15, U15, U16).

| Entry | Measured | Outcome |
|---|---|---|
| SIM-U3-1 | one P 4 line in every run | hit |
| SIM-U3-2 | 15/15 snapshots read back as written | hit |
| SIM-U3-3 | early record 4 11.46-11.65 ms (n 5); late record 4 6.34-6.51 ms; end snapshots 1.00-3.96 ms (n 5) | **miss** (early below [11.9, 12.6]; end snapshots below [5.1, 7.9]) |
| SIM-U3-4 | 41 post-reset D lines, D005-D006 `00 ab` | hit |
| SIM-U3-5 | D001-D004 the same four bytes in all 41 lines | RK hit; RZ, RR miss |
| SIM-U3-6 | 7 | RZ hit; RR only in its 3/256 tail; RK consistent |
| SIM-U3-7 | U13a no, U13b no, U13c yes | RZ miss; RR miss (3/256 under RR); RK not predicted |
| SIM-U3-8 | 3525/3525 steps 3 | hit |
| SIM-U3-9 | median 30.71 ms (U14), 30.72 ms (U15) | **miss** for S0, S1 and S2 |
| SIM-U3-10 | median 0.018 ms, 0.012-0.797 ms, n 3545 | S1, S2 hit; S0 miss |
| SIM-U3-11 | every line aligned, shift1 0 | S0, S2 hit; S1 miss |
| SIM-U3-12 | every rc 0 | hit |
| SIM-U3-13 | 0 falls in U16 | hit |
| M1 | request end to read end median 25.90 ms (24.75-28.89) | outside the gate |
| M2 | D read median 3.45 ms (3.09-3.60) | outside the gate |
| M3 | dump spacing 57.11 / 57.14 ms; counter 52.8 / 52.6 frames/s | outside the gate |

  Result: no STOP variant passes, so the STOP model misses. S2 is refuted by its rule (SIM-U3-9 outside
  [24.9, 26.3] ms), although it matches framing and fall timing (SIM-U3-10, -11). Of the RAM variants only RK is
  consistent. T1-T4 and H-a/b/c are not separated by any entry.
- Not scored, why SIM-U3-9 missed: the dump gap changes once the frame counter of the dumps passes about 200, about
  3.7 s after the reset, in every run: before it median 25.18 ms (24.36-25.59 ms, n 122; P-1604 saw only this part),
  after it median 30.87 ms (n 2876). The simulator shows the same change: its frozen S1 record 15 run
  (`exp/u2-s1rz.json`, 100 dumps) gives 25.0/25.9 ms before counter 200 and median 30.95 ms after it. The frozen
  value is the median of that short run, most of whose gaps lie before frame 200, while the panel's record 15 and 1
  runs lie mostly after it. The miss is in how the predicted median was formed, not in the modelled timing; it stays
  a miss.
- Not scored, why SIM-U3-3 missed (U-1612; twin runs with S2, `u3-s2rz.json` and `u4-s2rk.json`, and the frozen
  `u2-s1rz.json` for record 4). The snapshot rises at a fixed time after the start of the chip's frame, not after
  `K d10c`: `D1 0C` only sets the mode the frame publishes in. The frame starts at the INT fall that ends the previous
  offer or dump (or at the start of the next offer frame, about 25 ms later), so the quantity "K d10c to R" contains the host's delay from that fall to
  `K d10c`.

  | Snapshot | F to K d10c | K d10c to R | F to R |
  |---|---|---|---|
  | early record 4, panel (n 5) | 0.05-0.07 ms | 11.46-11.65 ms | 11.52-11.71 ms |
  | early record 4, twin | 0.15 ms | 12.21 ms | 12.36 ms |
  | late record 4, panel (n 5) | 0.05-0.07 ms | 6.34-6.51 ms | 6.40-6.57 ms |
  | late record 4, twin | 0.15 ms | 7.54 ms | 7.69 ms (7 rows) |
  | end snapshot, panel (U13a, U13c, U14, U15) | 2.48-3.31 ms | 2.96-3.96 ms | 6.27-6.43 ms |
  | end snapshot, panel (U13b) | 30.18 ms | 1.00 ms | 31.18 ms |
  | end snapshot, twin (five runs) | 1.50-1.80 ms | 5.37-6.20 ms | 6.86 ms (6 rows), 7.56-7.76 ms (7 rows) |

  After a record 4 offer the tool sends `D1 0C` 0.06 ms after the fall, so both quantities agree. After a dump it
  first reads the counters (`C`, about 2 ms on the panel) and writes the `V` line, so `K d10c` comes 2.5-3.3 ms after
  the fall, against 1.5-1.8 ms in the twin host, and "K d10c to R" shrinks by the difference. In U13b the tool's step
  took 30 ms, the chip had started its next offer frame about 25 ms after the fall, and R came 1.0 ms after
  `K d10c`. So most of the end-snapshot miss is in the definition of the quantity. What remains is a miss of the time
  model: measured from the fall, the 9 late and end snapshots lie at 6.27-6.57 ms, below the twin's 6.86 ms (6 rows)
  and 7.56-7.76 ms (7 rows), and the early ones 0.65-0.84 ms below the twin's 12.36 ms. Against the twin's 6-row value
  (a choice: the twin's late record 4 had 7 rows) the panel takes 0.91-0.96 of the twin's time from frame start to
  publish, against its 13-row early frame 0.93-0.95: the scan frame runs about 4-9 % faster than the twin's (row
  conversion `Q_ROW_MS` 0.771 ms and the CPU time of the frame). The twin also alternates 6 and 7 rows (about 0.8 ms);
  the 9 panel values spread only 0.3 ms, so either the panel stays on one parity in these runs or the parity model is
  wrong. Neither is fitted here; recalibrating the time model is a later model (section 12). `predictions-U4.json`
  measures SIM-U4-3 from the fall instead.
- Signal v4: hit P-R1-1 (share 1.000), P-R1-2 (`line_cal` 5-6), P-R1-3 (1.000), P-R1-4 (1.000), P-R2-2 (`detect_thr`
  37 in every dump), P-R2-3 (|d| <= 2 in 0.993 of nodes in non-zero rows), P-R2-4 (0.9997), P-R2-5 (1.000, at most 3),
  P-R3-1 (0 reports); **miss** P-R2-1 (0.606 of nodes in 175..205, node means 162-197; the entry rests on the firmware's calibration target, not on fitted data). F1,
  F3, S7 and W6 entries are not measured by batch U.

- I2-1826 (batch I2, 2026-12-05, image 2026.12.1.dev31, browser Chromium): 4 items, every rc 0, no stop, S info rows
  before and after, restore 5/5. Scored once against the frozen `predictions-U4.json` and `predictions-signal-v4.json`
  with `tests/touchfw/score_batch_i.py`: S2 and RK not refuted; time-model misses below the refutation bound SIM-U4-3
  (6.552 / 6.466 ms against [6.6, 8.0]) and SIM-U4-9c for I-15 (30.618 ms); every other simulator entry hits. Signal
  v4: P-R2-2 to P-R2-5 hit, **miss** P-R2-1 (0.654 of nodes in 175..205). Posted on #67.
- I3-2136 (batch I3, 2026-12-05 21:36 UTC, more than 3 h after U-1612 and I2, image 2026.12.1.dev33, browser
  Chromium): 4 items, every rc 0, no stop, S info rows before and after, restore 5/5. Scored once against the frozen
  `predictions-U5.json` (`a3babe71…`) and `predictions-signal-v4.json`: S2 and RK not refuted; every simulator entry
  hits, no time-model miss (SIM-U5-3 6.448 / 6.578 ms, SIM-U5-9c 30.751 / 30.651 ms, parity 0.994 / 1.000). Signal v4:
  P-R2-2, P-R2-4, P-R2-5 hit, **miss** P-R2-1 (0.625 of nodes in 175..205) and **miss** P-R2-3 (|d| <= 2 in 0.9888
  of nodes in non-zero rows against >= 0.99; 0.993 in I2). Posted on #67.
- I4-0117 (batch I4, 2026-12-06 01:17 UTC, image 2026.12.1.dev43 slot A with the PDM microphone card, browser
  Chromium): 4 items, every rc 0, no stop, S info rows before and after, restore 5/5. The first out-of-sample test of
  `predictions-U6.json` (`33f77811…`, frozen on #67 before the run). Scored once against U6 and
  `predictions-signal-v4.json` (`reviewer`, no finding on the scoring): S2 and RK not refuted; all 21 simulator entries
  hit, no time-model miss. SIM-U6-3 6.311 / 6.412 ms, inside even the unrounded [6.003, 6.540]; SIM-U6-13a to 13d, the
  sharp time tests, within about 0.06 ms of their predicted values; SIM-U6-9a hits only through its wide two-mode
  interval (24.99 / 25.13 against 25.36 predicted); SIM-U6-9c 30.677 / 30.653 ms; parity 0.997 / 1.000. Signal v4:
  P-R2-2, P-R2-4, P-R2-5 hit, **miss** P-R2-1 (0.683 of nodes in 175..205); P-R2-3 hits at 0.9913 against >= 0.99, a
  margin of about 9 of 7584 nodes, after 0.993 (I2) and 0.9888 (I3): it flips around its bound and is no evidence for
  v4. The scorer reads "converted" as non-zero and the zero-rows part only as at most 7 non-zero rows; I4 has 26 dumps
  with 3 to 5 non-zero rows (5 in I3). Posted on #67.
- I5-0148 (batch I5, 2026-12-06 01:48 UTC, image 2026.12.1.dev43 slot A, development panel, unattended): 4 items, every
  rc 0, no stop, S info rows before and after, restore 5/5; binary, guard and batch as in I4. U-Boot kexec trial 5
  (#133) rebooted and power-cycled the panel between I4 and I5. The out-of-sample test of `predictions-signal-v5.json`
  (`ae8ad1d6…`), scored once together with U6 (`reviewer`, 1a to 1c recomputed from the raw files, same numbers): S2
  and RK not refuted; all 21 simulator entries hit, no time-model miss (SIM-U6-3 6.392 / 6.397 ms, SIM-U6-9c 30.682 /
  30.577 ms, parity 0.999 / 0.993). Signal v5: P-R2-1a (share 1.000 of node means in 156..201), P-R2-1c (0.663 /
  0.615), P-R2-2 to P-R2-5 hit (P-R2-3 0.9924); P-R2-1b **miss, session-confounded** (the label from the file's own
  rule, since the node offsets are fitted data of other sessions; the scorer prints `miss`). Its share part holds
  barely, `|r| <= 4` in 100 of 104 nodes (I-1) and 99 (I-15, the minimum for >= 0.95); the clause for nodes off their
  modal code fails in both items, max `|r|` 4.31 (10 nodes) and 4.35 (13 nodes) against <= 4.
  Post hoc, no evidence and no basis for retuning: the mean residual against the frozen offsets is +2.58 / +2.71
  (row 0 about +4.0) against -0.93..+0.02 per item in I2, I3 and I4 (max `|r|` 2.16 there); the off-modal nodes are no
  worse than the others and 22 of the 23 cases are one code below modal. So the nodes moved up together and the claim
  of a fixed offset per node did not hold in this session. 1a and 1c hit, but the same shift moves them. Posted on #67.
  Correction (desk analysis of every recording with mode-1 dumps, #67): an earlier version of this note singled out
  bytes 220, 238 and 241 of the mode-1 dump as different in I5. That is misleading. Bytes 215-250 hold statistics
  copied from `0x200008be`; they are constant within a session and differ between every pair of sessions, and they do
  not follow the shift: P-1241 has the same byte 220 (5) as I5 with the opposite shift, and P-1604 and U-1612 share all
  of them with shifts +3.0 and +0.1. What the I5 miss shows is a per-session common-mode level c (median residual
  against the frozen offsets): P-1241 -2.40, P-1604 +2.97, U-1612 +0.73 to +0.08, I2 -0.10 / +0.02, I3 -0.60 / -0.27,
  I4 -0.62 / -0.93, F rehearsal -0.15 to -1.16, I5 +2.58 / +2.71. v5 fitted its offsets on sessions with c in -0.93 to
  +0.79, so its 4-count tolerance held no between-session term. With c removed the alg 9 mechanism holds (per-item
  residual sd 0.19-0.38, I5 0.82). c also drifts within one boot (F rehearsal -0.15 to -1.16 in 14 min, P-1604 to
  U-1612 +2.97 to +0.7 in 8 min). Not its cause: the power cut before a session (I4 and I5 both followed one, with c
  -0.6 and +2.6), the backlight (833 / 1666 in every guard log), `line_cal` and the AFE snapshot bytes (identical in
  every session), listen noise and mean (no pattern) and the CPU temperature (HA 5-min means 47.5-52.6 °C, no relation).
  Its physical source is open; signal v6 carries c as a per-item term and batch C looks for the source.
- Batch C (2026-12-06 03:08-04:21 UTC by the segment directories, image 2026.12.1.dev47 slot A, development panel,
  unattended): segments A `CA-0308`, B `CB-0320`, C `CC-0332`, D0 `CD0-0358`, D `CD-0405` after one warm reboot (back
  on slot A, good, in about 78 s), E `CE-0414` after a 15 s power cut of the smart plug (about 71 s). All 24 probes
  scored, every guard result ok, no stop marker, maximum 70.8 °C (`soc-thermal`) in C, the load killed at S+600,
  `bl_power` restored to 0, batch driver exit 0. Scored once by `tests/touchfw/score_batch_c.py` against the frozen
  `predictions-C.json` (`b3e8b30c…`) and signal v6 (`d8d81d54…`); the verdicts below are the frozen rules' own. For
  I2 to I5 no `pilot-check.txt` was ever saved (the old `session.sh` checks could not fail); an offline re-check now
  found all four sessions complete and hash-correct, the pilot check passing when re-run, the dmesg part unverified.
  c per segment: A -0.92..+0.04 (-0.36, -0.35, +0.04, -0.19, -0.92); B -2.07..-0.97 (-0.97, -1.14, -1.83, -1.79,
  -2.07); C -1.82, -1.75, +1.63, +3.33, +4.88, +3.48; D0 -0.02, -0.09; D +0.19, -0.08, -0.70; E -1.24, -1.64, -1.33.
  Signal v6 per probe: P-R2-1a and 1c hit in all 24 (1a share 1.000, 1c 0.538..0.683); P-R2-1d hit in 22, miss in
  C probes 4 (c +3.33, share `|r| <= 3` 0.942, 16 nodes off the modal code, max `|r|` 3.36) and 6 (c +3.48, share
  0.990, 18 nodes off the modal code, max `|r|` 3.55).

  | Entry | Rule (frozen) | Result | Verdict |
  |---|---|---|---|
  | C-1 | P-R2-1d hits in every probe | 22 hit, 2 miss of 24; the beyond-3 nodes of the two misses: 6 and 1, none in row 0 | miss |
  | C-2 | P-R2-1a and 1c hit in every probe | 24 of 24 | hit |
  | C-3 | A: max - min of c <= 1.0 | 0.96 | hit |
  | C-4 | A: every consecutive step <= 0.5 | steps 0.01, 0.39, 0.23, 0.73 | miss |
  | C-5 | row-0 excess against c, reported | Pearson 0.87 over 24 probes | reported |
  | C-6 | probes with c > 3.5 have row-0 excess > 1.2 | C probe 5: c +4.88, excess +2.42 | hit |
  | A slope | least squares over the A probes | -0.641 counts per 1000 s | reported |
  | D-T | temperature: drift-corrected step under load, one sign, returns by half | delta +4.53 (drift term -0.24), same side yes, return -1.34; `soc-thermal` rise 22.7 °C, dc/dT +0.225 per °C | not supported |
  | D-D | backlight: both off differences have one sign and `|d| >= 0.5` | +0.26 and +0.16 | not supported |
  | D-B | boot or power history | C-4 is a miss | not measured |
  | D-none | D-T, D-D and D-B all measured, none supported | D-B not measured | inconclusive |

  What the numbers show: under the load c rises to +4.88 in C probe 5 with a row-0 excess of +2.42 (excess
  -0.08..+0.41 in A, B, D0, D and E; +1.30 and +2.00 in C probes 4 and 6; Pearson 0.87 with c). With the backlight
  off, c in B drifts from -0.97 to -2.07 over the segment, the off probes lying 0.26 and 0.16 away from their on
  neighbours. C probe 6 at S+900, 300 s after the load was killed, still had c +3.48; D0, at least 10 min after C, had -0.02 and -0.09.
  Neither the warm reboot (D0 last -0.09, D first +0.19) nor the power cycle (D last -0.70, E first -1.24) set c to a
  fixed value. The A step of 0.73 is the C-4 miss, and by the frozen rule it leaves D-B not measured.
  Not tested: ambient, the cover glass. Posted on #67.

### Batch F (2026-12-06)

Session `F-view-20261206-1359`, development panel, 2026-12-06 14:02-14:36 UTC, the batch-F kit (8.4) with Jakub at the
panel. The guide pages were shown on the panel's own display (the kit's `view` switch), not on a phone or tablet as
decided in 8.4. 19 items passed: F00, F02-F09, F11-F15, F16 and the stylus items S1-S4. F08 and F15 needed one redo
each (the later run is the accepted one: F08-141735 after F08-141515, F15-142746 after F15-142625). Read-only: no
flash, no boot-loader traffic, no Home Assistant change. Scored once by `tests/touchfw/score_batch_f2.py` against the
frozen `predictions-signal-v6.json` (`d8d81d54…`) and `predictions-F-sim.json` (`ff77d1cd…`); the verdicts are the
frozen rules' own. The scorer was reviewed; the stylus metrics (`tests/touchfw/stylus_metrics_f.py`) and the
common-mode analysis (`tests/touchfw/analyze_common_mode.py`) are exploratory and carry no predictions. Output in
`local/f-analysis/` (`score-F.txt`, `stylus-F.txt`, `common-mode.txt`; not committed).

| Entry | Predicted (frozen) | Measured | Outcome |
|---|---|---|---|
| P-F1-1b | boundary / node-centre raw ratio 0.45..0.75 (F07) | one node-centre hold (hold 1, centre 217,209: raw 124.4, post 118.5), no column-boundary hold | not measured |
| P-F1-2b | post / raw: light boundary 0.60..0.85, firm centre >= 0.95 | light boundary: no hold in the class; firm centre 0.953 over 1 hold | hit, light clause not measured |
| P-F1-3 | share of dumps without a candidate at T4 >= T1 + 0.20 (F04) | holds 1-5 centroids 210,207 / 270,210 / 210,232 / 262,232 / 450,203, all node centre; 0 of 59, 3 of 61, 0 of 57, 2 of 62, 1 of 55 dumps without a candidate; no hold in the T4 class | not measured |
| P-F3-1 | no resolved step above 3 inside a contact (F03) | 13 contacts, 2757 resolved steps; 5 steps of 4, all with counter difference <= 3 and dt 48.22-55.05 ms; 4 unresolved steps with counter difference 4 (dt 70.83-76.42 ms) | **miss** |
| P-F3-2 | event-0 read 1 frame after a pressed read that is 3 frames after the one before | 11 of 11 (3, 1) | hit |
| P-F3-3 | count-0 read in a dropout at least 2 frames after the event-0 read | 7 dropouts, 4 with a count-0 read, all at step 2 | hit |
| P-F3-4 | share of dropouts with step to the next pressed read <= 3: 0.37..0.68 | 1 of 6 resolved: 0.167 (steps 3, 4, 5, 6, 6, 12) | **miss** |
| P-F3-5 | share with step >= 4 and no count-0 read <= 0.12 | 1 of 6: 0.167 | **miss** |
| P-F3-6 | among steps <= 3, share of step 3 0.15..0.50 | one dropout with step <= 3, at step 3: 1.000 (n = 1) | **miss** |
| P-F3-7 | last 3 real reports before a corner dropout fall by >= 25 % in >= 0.60 | 7 dropouts, 6 at a four-node corner (proxy), 5 with 3 real reports and a reference: falls in 0 of 5 (changes -0.24, -0.05, +0.01, -0.07, -0.01) | **miss** |
| P-F3-8 | all 3 `detect_thr` in 37..46 before >= 0.80 of dropouts | 5 of 7 (0.714); values 46 (19), 47 (2) | **miss** |
| SIM-F-1 | H2 R to F median 0.57 [0.51, 0.63] ms | F05 0.709, F06 0.709 ms | **miss** both |
| SIM-F-2 | counter step 3 between every pair of dumps | F04 1130 of 1130, F07 980 of 980, F15 435 of 435 | hit all three |
| SIM-F-3 | read end to F -0.08 [-0.2, 1.1] ms, framing aligned, every P line | 11 runs, 8784 P lines: median 0.014, max 1.448 ms, 2 lines outside; framing aligned, `shift1` 0 | **miss**; S2 refuted by the file's rule |
| SIM-F-4 | F15 snapshots: fixed bytes; F to R even 6.33 [6.0, 6.6], odd 7.14 [6.9, 7.4] ms | bytes 2 of 2; start 12.053 ms (counter 13, odd; `K d10c` 0.050 ms after the F); end 18.462 ms (`K d10c` 18.066 ms after the F) | bytes hit; start **miss**; end not scored (late `K d10c`) |
| SIM-F-5 | (a) bytes 5-6 `00 ab`; (b) bytes 1-4 equal the last D line of the item; (c) start and restore bytes 1-4 equal | (a) 81 post-reset D lines in 21 runs; (b) unequal in 8 of 8 mode-0 runs with points; (c) equal in 11 of 11 record 15 / 415 runs | (a) hit (S2 + RK); (b) **miss** (report buffer); (c) hit (RK) |

  F03 note (reported, not in the frozen file): 2966 reads, 2945 pressed, 11 event-0, 10 count-0, no palm report; of
  991 consecutive contact reads at most 13.6 ms apart, 0 differ in the counter by other than 1.

  What the P-F1 outcomes do and do not say. Every hold was classed by its measured centroid, as 8.4 decided, and none
  fell in the boundary or corner class. The holds planned on the column boundary (T2 and T4, raw x 240) read to its
  right with the finger and with both styluses alike: the scorer's mode-5 centroids in F04 lie at x 270 and 262, and
  the gap analysis (`local/f-analysis/gap-analysis.md`) gives medians of +20 and +22 units in x for the finger and +13
  and +17 for the stylus (mode 0: +18 and +14 finger, +13 and +14 stylus), T1 and T3 within 0-8 units, and T5 on
  target in mode 15 but +21 in mode 0 for every tool. The mode-5 centroid snaps to the column centre, so the offset
  belongs to the column grid and the firmware's position mapping, not to the hand [I]; F09's drag B (planned line x =
  240) shows the same: its centroids lie 29.4 units off the line (median), and 0.97 of them within 10 units of a node
  column centre. So no hold was classed as a column boundary or a four-node corner, the boundary and corner physics of
  P-F1-1b and P-F1-3 were not tested, and F says nothing for or against the corner hypothesis of G-TRK-2 by this
  route. By the planned targets T4 - T1 would have been +0.032 against the predicted +0.20; that figure is not an
  outcome, because the holds did not land on the classes. The hit of P-F1-2b rests on one hold, 0.953 against >= 0.95.

  What the P-F3 outcomes say. The lift path of alg 12.5 holds in F03 (P-F3-2, P-F3-3). The five steps of 4 that make
  P-F3-1 a miss by the rule are an artefact of its 9.08 ms window: they have a counter difference of at most 3 and the
  touched frames take a median of 14.68 ms per counter step (14.1 ms light and 19.1 ms firm in the dc = 1 steps of the
  F05 and F06 holds, up to 47.6 ms per counted frame). What does contradict "no step above 3" is 4 steps whose counter
  difference is 4 and that the rule leaves unresolved; post hoc and not counting, the counter difference alone is
  above 3 in 4 of 2927 steps and never above 4. Dropouts came back after steps of 3 to 12 frames, not mostly within 3
  (P-F3-4 to P-F3-6; `v6` names no fit data for them, so the misses are plain misses). The amplitude of the last real
  reports did not fall before the corner dropouts (P-F3-7), and `detect_thr` was 46 or 47 where 37..46 was predicted
  (P-F3-8); the draft v7 reads the dropouts as a rejection of a candidate whose amplitude holds (P-F3-7b) and the
  raised `detect_thr` as the negative-node term the interval left out (P-DT-1) [I].

  Stylus (S1 and S3 record 15, rubber and disc; S2 and S4 record 0; exploratory, one run per tool and mode, so 1 to 2
  holds per cell, classes by target geometry, not by measured centroid):
  - Node-centre holds (T1, T5): mode-5 peak median 88 (rubber) and 90 (disc) against 106 (finger light) and 125
    (finger firm), at or above the detection threshold 37 in every dump.
  - Column-boundary holds (T2, T4): peak median 40 (rubber), 35 (disc), 72 (light), 108 (firm); peak >= 37 in 0.61 and
    0.47 of the dumps for the styluses, 1.00 for the finger. At T4 both styluses peak at 33, below 37 (0.23 and 0.29
    of the dumps at or above it).
  - Mode 0 at T2 and T4: pressed in 0.60-0.74 of the reads, 4-6 pressed episodes and 2-6 releases per hold, pressed
    reads at 15.0-18.7 per second of covered time; at T1, T3 and T5 one episode, no release, 59.6-73.9 per second
    (finger, all five targets: light 52.2-58.1, firm 35.4-46.0, no release at any target).
  - Drag A (150,203 to 330,203): the centroids cover the path (span 0.98-1.01), median 0.1-2.0 units off the line;
    mode 5 detects in 0.99-1.00 of the dumps at difference 12 and 0.89-0.96 at 37; mode 0 has 14-17 pressed episodes
    with gaps of at most 0.21 s.
  - Taps: 5 of 5 separate clusters in S2 and S4, 0.07-0.15 s each, within 0.5-8.5 units of T1.

  The weak signal at T2 and T4 and the mode-0 releases at the same targets go together; with 1 to 2 holds per cell and
  the classes taken from the targets, not from the measured centroids, they are no measurement of footprint width [I].

  Common-mode level c. The F items have c (v6 definition, from the mode-1 dumps without a finger) of +7.61 in the
  first item (F04-140637, uptime 35,013 s) rising to +16.37 in the last (S3-143339, uptime 36,635 s): +4.78 per 1000 s
  (se 0.68) over 1623 s. All earlier sessions lie between -2.30 (P-1241) and +4.88 (batch C probe 5, under load); the
  F rehearsal without a person, earlier the same day (00:29-00:46 UTC), stayed at -0.14 to -1.12. Within an item c
  moved by -0.89 to +1.37 counts from the first to the last 5 s bin. In the 39 items of the sessions without a person,
  c does not follow the hour (Pearson +0.04) or the uptime (-0.11); over all 48 items the uptime correlation is +0.93,
  so adding the nine F items changes it from -0.11 to +0.93. F differs from the earlier sessions in several ways at
  once: a person at the panel, the guide pages on the panel's display, an uptime of 35,013-36,635 s against at most
  14,300 s before (P-1241), and the afternoon; the data do not separate them. The delayed-temperature fit of batch C
  (delay about 420 s, k +0.567 counts per °C, rms 0.40 over 24 items, from one heat test) cannot be checked on F: the
  F records hold no temperature, and +8.8 counts would need a delayed rise of about 15 °C at that k (arithmetic on the
  fit, not a measurement). The spatial pattern of the residual map correlates 0.59-0.85 with the batch C fingerprint
  but is larger (standard deviation 1.77-4.17 counts after the common level, against at most 1.25 in every earlier
  item). The source of c stays open; the plan to find it is 12.1.

  What this means for P-R2-1d: it is not scored on F (the scorer takes the P-F entries and SIM-F entries only, and F
  records are touched). P-R2-1d was derived on items with c between -2.30 and +2.87 and missed in the two batch C
  probes at c +3.33 and +3.48; F's c is 2.6 to 5.7 times the largest in-sample value, so a P-R2-1d result at such a
  level would test the scalar-c reading beyond the range it was derived on [I]. For the idle-reference rule (8.4,
  decisions): the rule stands. A reference from another item would have been off by up to 8.8 counts in this session,
  7 % of the 124 raw of the firm centre hold, and a scalar c correction of such a reference would not remove the
  spatial pattern. Taken from the item's own lead, the reference is wrong by what c moves between the lead and the
  hold: in F07 +11.50 at 2 s and +11.90 at 12 s, 0.4 counts or 0.003 of 124 raw, which is the size of the 0.003
  margin of P-F1-2b (arithmetic on the numbers above).

  What changed in the model after F (drafts, nothing frozen: each is frozen only when its hash is posted on #67, and
  only data after that are tests; the in-sample labels are the files' own):
  - `predictions-signal-v7.json` (draft, sha256 `fd45dc9c…`): the step rule replaced by the v7 rule
    (`simmetrics.step_rule_v7`, option `rule` of `frame_steps`; the v6 rule stays the default): the step is the
    counter difference s when (s - 1) * 9.08 ms - 8 ms <= dt <= s * 50 ms. On F it rejects 0 of 10,241 contact steps
    (the v6 rule: 524 unresolved, 433 moved), so in practice it takes the counter difference; the bound has no
    discriminating power there (largest two-frame step 95.16 ms against 100 ms) and cannot catch a counter read that
    lands one frame late; steps of 4 (60.73-94.65 ms) rest on the counter alone. The 50 ms bound and the corner box of
    +-15 x +-9 units are fitted or chosen on F, in sample. P-F3-1, P-S7-1, P-F3-7 and P-F3-8 are retired (their F
    outcomes stay); new: P-F3-1b (no resolved step above 4; 16 steps of exactly 4 among the 10,241 contact steps in F;
    in sample), P-F3-7b (the last 3 real reports fall by >= 25 % in under 0.30 of corner dropouts, the rejection
    reading; F 0 of 5; in sample) and P-DT-1 (`detect_thr` <= 46 + below10 // 2, above 46 only with below10 >= 2; with
    -10 as the limit of the dumped difference no failure in 3744 dumps of the 9 F record-15 items, with the code's -20
    the formula fails on 114 of 182 dumps with `detect_thr` above 46; the -10 is fitted on F, in sample, and the
    reason, a second common-mode step after the counting, is unchecked [I]). P-F1-1b and P-F1-3 are carried unchanged,
    as are the other v6 entries.
  - `predictions-F2-sim.json` (draft, sha256 `239741e3…`): SIM-F2-1 (every post-reset D line after a reset with RAM
    kept: bytes 1-3 `8f 09 42`, byte 4 equal to byte 4 of the last D line before the reset, bytes 5-6 `00 ab`; fitted
    on F, 8 of 8, in sample), SIM-F2-1b (out of sample: after a reset on another image, bytes 1-3 of that image's
    trailer checksum, `0e 63 99` for the vendor image; not measured unless such a run exists) and SIM-F2-2 (counter
    step 3 in the single-finger hold items, carried from SIM-F-2). Not predicted: the touched frame period in mode 0
    (the replay of F04 and F07 through S gives dc = 1 medians of 11.3 and 13.8 ms against the panel's 14.05 ms in F05
    and 19.12 ms in F06, so the simulator is 20-30 % fast, cause not identified), event-0 reads in holds (F07 replay
    2-11 per hold, the panel's F05 and F06 none to one), H2, and the start snapshot time with the finger on before the
    reset (mechanism not identified).
  - Simulator, option `boot_residue=checksum` (default `none`) [I]: after the RAM policy at power-on and at every
    reset the trailer checksum word (flash `0x1dfc`, 4 bytes) is written to `report_buf` (`0x20000010`). Evidence:
    after every reset in F the first post-reset D line has bytes 1-3 `8f 09 42`, which are bytes 1-3 of image S's
    checksum word, and byte 4 of the last report before the reset (8 of 8) [C measurement]; the boot loader as the
    writer is inferred [I]; fitted on F, in sample; untested: the power-on case (F saw only resets with RAM kept) and
    another image (SIM-F2-1b).

  A miss stays a miss. P-F3-1, P-F3-4 to P-F3-8, SIM-F-1, SIM-F-3, SIM-F-4 (start) and SIM-F-5 (b) keep their outcomes
  whatever the drafts say; a retired entry is not turned into a hit by its replacement; P-F1-1b and P-F1-3 stay "not
  measured" and are carried to the next batch with holds on the right class; the entries added after F carry their
  in-sample labels and count for nothing on F; the draft files are never edited after their hashes are posted.

## 12. What is left for phase 1

Phase 1 of #66 (issue #67) is done when the simulator runs image S and the vendor image against recorded panel data
with a time model calibrated against the panel, and the first use (replay through S and S7) has a result. After
batch U this needs:

1. **I2 against `predictions-U4.json`** (sha256 `fbd65f6a…`, frozen when posted on #67, before the window; single
   model S2+RK, SIM-U4-3 measured from the fall, how a time-entry miss is read fixed in its `rule`). Changed
   criterion: U3 refuted S2 by the dump spacing interval, which S2 failed on U-1612; U4 refutes S2 by timing only for a
   spacing median above 45 ms (S0 58.6 ms), chosen after that failure to keep the STOP question apart from the time
   model, so timing separates S2 only from S0 and framing alone separates it from S1: replicates S2 framing and fall timing, RK
   and the counter-200 change of the dump spacing over the run lengths of I, with medians formed over the simulated
   runs of the same lengths. No new tool, guard or binary.
   Scored with `tests/touchfw/score_batch_i.py` (I-1 and I-15 are the `record 1 … late` and `record 15 … late`
   items; signal file v4 entries P-R2-1 to P-R2-5 on their mode-1 and mode-5 dumps), tested on the fake bus by
   `tests/touchfw/test-score-batch-i.sh`. Dry run on U-1612 (U15 as I-1, U14 as I-15): SIM-U4-3 misses at 6.28 and
   6.27 ms, SIM-U4-9b and 9c hit at 30.82-30.90 and 30.71-30.72 ms, every other entry hits, S2 and RK not refuted,
   as the file's provenance states; U-1612 is not evidence for U4.
2. **Frame-time correction, done** (offline, fitted on U-1612 and I2 only; `predictions-U5.json`, sha256
   `a3babe71…`, `reviewer` 2 rounds). At s = 1 every fitted gap and end-snapshot residual was a near-constant
   -0.50 to -0.61 ms, so the data fix a per-frame duration, not a clock. U5 removes it with one uniform cycle scale
   s = 1.44; that is an empirical correction, not the calibrated time model of `plan-simulator.md` 4: it breaks C2
   (offer timeout 33.07 → about 23.0 ms) and the held-out H2 (R → F about 0.38-0.40 against 0.66-0.70 ms), and it
   spends H5 (dump spacing) as calibration. New gated entries: per-run class medians (before/after counter 200 ×
   even/odd counter, SIM-U5-13a-d) and the parity rule (even counter = 6-row frame, SIM-U5-14); SIM-U5-3 has an
   even and an odd interval. A physical refit consistent with C2 and H2 (a faster clock with ROM-fetch wait states
   fixed by C2, or a fixed per-frame part of the listen conversions checked against C6) is still required before
   phase 1 closes.
   Physical refit U6 (offline, 2026-12-05): the host parts of each gap (read end
   to INT fall, INT rise to request) agree between panel and simulator in sum, so the whole -0.55 ms is chip time. The
   simulator used the measured per-row step of 0.771 ms as the conversion length and added 0.038 ms CPU per row on
   top; a conversion of 0.733 ms (step 0.771) fixes that and the 7th-row cost (simulator 0.80, panel 0.81 ms). With it
   the unmeasured `q_listen` (prior 0.06 ms) fits at about 0.0225 ms: residual mean +0.020, rms 0.044 ms over 36 class
   medians of I2, I3 and U-1612 (U5: 0.038 at s = 1.44), with C2 (33.07 ms) kept and H2 unchanged at 0.568 ms (a miss
   that predates U5, not made worse). Open: the touched comb step (simulator 0.80, panel 0.771-0.779 ms), the even end
   snapshot, and C6, which needs a touched capture (batch F).
   `predictions-U6.json` (sha256 `33f77811…`, `reviewer` 2 rounds, frozen when posted on #67) is that run: s = 1,
   `q_listen` 0.0225 and `q_row` 0.733 ms, the host constants (0.018 + 0.052 = 0.070 ms per gap) as fixed inputs, not
   patched into the simulator; same entries and rule as U5 (SIM-U6-n is SIM-U5-n), for an unattended batch I4. In-sample
   (U-1612, I2 and I3 were fitted, so not evidence): 36 gap class medians mean -0.001, rms 0.040 ms; every SIM-U6 entry
   hits on I2 and I3 with the real scorer. Risks stated at freeze: the even snapshot interval [6.0, 6.6] holds 6.552 and
   6.578 ms only through outward rounding (6.540 → 6.6); the simulated 0.14 ms snapshot difference between I-1 and I-15
   is not seen on the panel; the odd branch rests on one simulated value; C2 kept, H2 unchanged (0.567 ms, a miss).
3. **I3 against `predictions-U5.json`, done** (I3-2136, every simulator entry hits; 11): tests whether the frame-time correction replicates at another time of day
   (same batch as I2), not the time model of `plan-simulator.md` 4; with I2 also the second half of the signal role's
   V5 equivalence test (fit on U mode-1 data, test on U mode 5, I2 and I3).
4. **Batch F, done** (8.2; `F-view-20261206-1359`, scored once, section 11): the only batch with touch; it gives the
   raw frames for replay and the F-series entries of the signal file. Replay of F through S and S7 (`cfg[0x2d]` = 7,
   built locally, not flashed) is the first use.
   Simulator entries: `predictions-F-sim.json` (sha256 `ff77d1cd…`, `reviewer` 2 rounds, frozen when posted on #67;
   U6 model with synthetic touch, touched-record time entries only, no overlap with signal v4): SIM-F-1 H2 R → F 0.57
   [0.51, 0.63] ms (an expected miss, carried from U6), SIM-F-2 step 3 in F04, F07 and F15, SIM-F-3 S2 framing under
   touch, SIM-F-4 F15 snapshots even 6.33 [6.0, 6.6] / odd 7.14 [6.9, 7.4] ms, SIM-F-5 post-reset D lines (bytes 5-6
   `00 ab`; RK across the guard's reset; (b) after a touched item, bytes 1-4 repeat the item's last D line, the
   simulator's report-buffer mechanism and not part of RK). Every reset in U-1612, I2 and I3 read `8f 09 42 10` in
   bytes 1-4 21-60 min after a panel boot; no record shows whether the panel was touched in between, so those runs
   neither support nor refute (b).

   Left after F, from the results in section 11 (a replay through S7 is not reported there):
   - P-F1-1b and P-F1-3 are not measured, because no hold was classed as a column boundary or a corner by its
     measured centroid; a boundary or corner hold needs a target placed by the measured centroid response, not a
     corrected aim (12.1 B).
   - The drafts `predictions-signal-v7.json` and `predictions-F2-sim.json` are frozen only when their hashes are
     posted on #67; until then no entry in them counts.
   - The time model under touch is not calibrated: H2 R to F is 0.709 ms against 0.57 (SIM-F-1 miss), the start
     snapshot with a finger on before the reset took 12.053 ms against 6.9-7.4, and the replay of F04 and F07 through
     S gives touched frames 20-30 % shorter than the panel's (11.3 and 13.8 ms against 14.05 and 19.12 ms); no
     mechanism is chosen for any of them.
   - The source of the common-mode level c (+7.6 to +16.4 in F) is open (12.1 A).

5. Review, CI and merge of PR #73; gaps into `touch-firmware-gaps.md`.

No batch records with the vendor image on the chip (image S stays on it, no flash). The vendor image is checked only
offline, in lockstep against S on the same input; a recording with the vendor
image would need a flash and is not part of phase 1.

| Batch | Panel and lock | Jakub | Order and condition |
|---|---|---|---|
| I2 | about 5 min of batch plus P1-P2 checks, about 15 min under the lock in all | no | after `predictions-U4.json` is frozen and Jakub's go |
| I3 | the same, a later time of day than I2 | no | after `predictions-U5.json` is frozen |
| I4 | the same as I3 | no | done (I4-0117, every U6 entry hits; 11) |
| I5 | the same as I4 | no | done (I5-0148; signal v5: P-R2-1b miss, session-confounded, every other measured entry hits; 11) |
| C | about 53 min under the lock for A-D, 70-95 min in all; E adds about 10 min under the lock | no | after v6, `predictions-C.json`, the scorer and the kit hashes are posted on #67 and the coordinator's go |
| F | about 17 min under the lock plus about 10 min of setup | about 27 min at the panel: guided pages on a phone or tablet, then one tap on the kiosk | done 2026-12-06 14:02-14:36 UTC (`F-view-20261206-1359`, 19 items, guide pages on the panel's own display), scored once against `predictions-F-sim.json` (`ff77d1cd…`) and signal v6 (11) |

The signal file v4 (`39bad8fe…`) stays the signal gate for I2 and I3 unless the signal role freezes a newer one; its
miss P-R2-1 stays on record. Signal v5 (`predictions-signal-v5.json`, sha256 `ae8ad1d6…`, `reviewer` 2 rounds,
frozen when posted on #67) replaces P-R2-1 by a mechanism from algorithm 9: the coarse search keeps the largest code
with raw <= 204 and the fine steps only lower it while raw > 199, so every node ends at the largest code that reads
<= 199, one code step is about 35.9 raw, and a node's mean is its fixed offset plus 35.9 times its code. P-R2-1a (node
means in 156..201), P-R2-1b (each node within 4 of the frozen offset plus 35.9 times its code in the item's end
snapshot, every node whose code differs from its modal code included; the real test) and P-R2-1c (0.45..0.85 of nodes
in 175..205) are scored per item by `tests/touchfw/score_batch_i.py`. U-1612, I2, I3 and I4 are in sample; I5 tested
v5 (11): 1a and 1c hit, 1b is a miss, session-confounded. Signal v6 (`predictions-signal-v6.json`, frozen when
posted on #67, before batch C and the F session) carries the common-mode level c found in that miss: P-R2-1d tests
`|r_i - c| <= 3` with c the median residual of the item (reported, not gated; in sample every recording up to I5, max
2.37 over the 22 items with at least 150 dumps, 3.50 in P-1604 with 5 dumps), and P-F1-1b / P-F1-2b take their idle
reference from the same F item (8.4, decisions). 1a and 1c stay: the calibration keeps every node at or below 199 at
the reset, so only drift after the reset moves them. `score_batch_i.py` scores 1d when the signal file has it. I2 and
I3 run unattended and need only a free panel and Jakub's go. F needs Jakub's finger once; it can run on the same day as
I2 or I3, but not in the same lock.

Batch C (`predictions-C.json`, frozen with v6) looks for the source of c. The kit is in
`local/touchfw-sim-scratch-20261202/touchrec/C-kit/` (not committed) and uses the pinned `cstfw-rec` and guard; every
probe is `reset` plus `record 1 60 300 late`. Segments: A drift (5 probes, 2.5 min apart), B backlight (`bl_power` on,
off, on, off, on), C CPU heat (probes at 0, 150, 300, 450, 750 and 900 s, two busy loops from 120 to 600 s, stopped
above 75 °C on `soc-thermal` or `gpu-thermal`), D0 (2 probes at least 10 min after C), a warm reboot through
`wallview-boot reboot` without `--force`, D (3 probes) and optionally E (3 probes after a 15 s power cut, switched by the
controlling agent between two driver commands, so no script holds a Home Assistant credential). The backlight is changed
and the load run only while the guard holds the panel lock, by a script on the panel that restores `bl_power` and kills
the load by PID; nothing persistent is written. `tests/touchfw/score_batch_c.py` (test `test-score-batch-c.sh`)
computes c per probe, the entries C-1 to C-6 and the decision rules, fixed before the data: D-T (temperature: the
drift-corrected step of c under load is at least 0.8 and 3 times the drift term, has one sign at every loaded probe and
returns by half), D-D (backlight: both off probes differ from their neighbouring on probes by at least 0.5 in one
direction), D-B (boot or power history: a step of at least 1.0 plus twice the drift over the gap) and D-none. Each rule
is supported, not supported or not measured; more than one can be supported, and D-none needs all three measured.
C-6 registers an unproven lead (the row-0 excess over the other rows grows with c), so that a P-R2-1d miss from row 0
alone, 8 of 104 nodes, can be attributed.

### 12.1 Next panel slot (not before 2026-12-08 03:00 CET)

Plan of 2026-12-06 for the next free slot; nothing in it has run. Times are UTC unless marked. Everything is
read-only, flashes nothing and uses only the pinned `cstfw-rec` and its guard; the guard takes and releases the lock
itself and appends ` · <run id>` to the owner text (8.3). Before the first batch: the hashes of the drafts
`predictions-signal-v7.json` (sha256 `fd45dc9cd6649c2f7901ca15922e12f5e30d46cbbe402fcacde21ba665339290`) and
`predictions-F2-sim.json` (sha256 `239741e392379c8bee320ed836d4937d44c38b206e6b3dcdc62afd24a1d88580`, both as of
2026-12-06) posted on #67, a Start comment in issue #7, and the coordinator's go. The analysis of U-B is frozen and
its hash posted before the run, as for batch C.

**A. Unattended, in this order.**

- U-A, no-person afternoon control. Repeat the F rehearsal (the F items without any finger, `fkit.py --rehearsal`,
  same kit, no view switch) starting at about 14:00 UTC, so that c can be compared with F (+7.6 to +16.4) at the same
  time of day and, as far as the boot allows, the same uptime (F: 35,013-36,635 s). Lock text:
  `t3-mac · touch raw recording #67 · F rehearsal, no finger, read-only, no flash`. Duration: about 22-25 min (the
  rehearsal of 2026-12-06 took 22 min 09 s, 19 guards, the lock held about 70 % of the time). Way back: nothing to
  undo; the guard and its dead-man rebind the driver and free the lock, and a halt is handled by `steps.txt` step 10.
  Decides: if c stays near -1..+1 (the rehearsal of 2026-12-06 gave -0.14 to -1.12), the time of day did not raise c
  in F, and neither did the uptime if U-A's uptime lands in the F range (35,013-36,635 s); otherwise U-A rules out
  the time of day only. What remains is the person or the guide pages on the panel's display (F used the `view`
  switch); this batch alone does not separate those two. If c rises without a person, B is not needed for c. To
  separate them, repeat it as U-A2 right after, the same items without a finger but with the guide pages on the
  display (`touchview on`, its guard and deadline as in F; a halt in the browser restart rolls back by itself, so U-A2
  is run only if U-A was clean). c in U-A2 above U-A with no finger points to the display content (backlit pixels
  beside the sensor); equal c in both points to the person.
- U-B, common-mode logger. A daytime window of several hours (not 24-48 h, to limit lock cycles). Under the lock, one
  batch C probe (`reset` and `record 1 60 300 late`) every 10-20 min, about 30 s each, so 2.5-5 % of the window under
  the lock. Without the lock, a read-only sampler on the panel every 10 s: SoC and GPU temperature, uptime, load,
  backlight power and brightness, the touch interrupt count from `/proc/interrupts` and the raw SARADC channels (a
  proxy for the supply). The analysis is frozen beforehand: predict c from the batch C delayed-temperature model (k
  0.57 counts per °C, delay 420 s, the offset fitted on the first 3 probes of each boot) and read the leftover. Lock
  text: `t3-mac · touch raw recording #67 · common-mode probes, unattended, read-only, no flash`. A probe skips, and
  does not wait, when another agent holds the lock; a probe during which someone touches the panel (the touch
  interrupt count rose) is discarded. Way back: nothing to undo; the sampler writes to `/tmp` only and is stopped by
  its PID, its output is copied to the Mac and then removed.
  Decides: whether the delayed temperature carries c over hours of ordinary operation (the fit's error of 0.40 rests
  on one heat test) and what the leftover follows (backlight, load, supply proxy, boot).
- U-C, the heat test again, at night, with a long tail: 8 min of load, probes every 150 s from -5 to +50 min (0 is the
  start of the load), about 60 min under the lock. Lock text:
  `t3-mac · touch raw recording #67 · heat test and probes, unattended, read-only, no flash`. Way back as in batch C:
  the load is killed by its PID, the stop above 75 °C on `soc-thermal` or `gpu-thermal` stays (the maximum in batch C
  was 70.8 °C), nothing persistent is written. Decides: k and the delay, with a tail long enough to see the cooling.
- Desk step: a Home Assistant history read (panel CPU temperature, room sensors, weather) for every session, F
  included (its records hold no temperature). It needs the OK of Jakub or the coordinator.

**B. With a person, only if A shows c stable without one.** A short session of about 10 min. Lock text:
`t3-mac · touch raw recording #67 · finger, read-only, no flash`. Way back: the guard and its dead-man restore the
panel; the guide page on the panel's display is taken off with `sh /tmp/touchview/touchview.sh off` or a reboot.
- B1, boundary and corner holds for P-F1-1b and P-F1-3 (repeat F04 and F07). The offsets of F are not aim: finger and
  stylus both read 13-22 units to the right of the column boundary x = 240 and the mode-5 centroid snaps to the column
  centre. A hold on a boundary or a corner therefore needs a target placed by the measured centroid response, for
  example a pre-run sweep or positioning scan across the boundary, not a corrected aim. Decides P-F1-1b and P-F1-3
  (the physics test of the corner hypothesis of G-TRK-2), if the holds land in the classes.
- Options from `local/f-analysis/gap-analysis.md`, each for the same session or a later one: (1) bring back F10,
  mode-0 finger drags behind the dot on paths A and B with the firmware's reports, for the finger part of G-TRK-8 and
  the column staircase; (2) F15 again with the target on a converted row or a two-node target and a lighter finger
  (the redo held T1 at raw 182, no finger signal), plus one run at a second AFE setting for the two-AFE item; (3) the
  palm INT pulse with edge-timestamped INT or the no-ack variant (G-TIME-3 item 1), and in the same slot a mode-0 rate
  check with and without the counter read after every report, to explain 52 delivered reports/s now against about 80
  on series S.
- Drop the coin item F08 from future batches: its peak is about 38 (finger light 92), its scatter 27-47 units against
  5.8, and 35-48 % of its dumps lie below the threshold 37; it is a worse stimulus than a finger, not a tremor-free
  one.
- Optionally a few stylus positions across a node pitch.

Recommendation: B1 is the one item worth a person's time, if A shows c stable. The dropouts of F03 and F11 (9
dropouts, 8 at a four-node corner, all within 15 units of a column boundary, all while moving) do not replace it: the
corner box was chosen on F, so that count is in sample, and the P-F1-3 corner holds are the only out-of-sample test of
the corner hypothesis of G-TRK-2. The options above are the lesser use of a session with a person.

Review and reports: `touchview.sh`, the kiosk-URL switch used in F, stays local, is not in the repository and has been
reviewed only for the F session; it halted once in the rehearsal and rolled back by itself. Before U-A2 or B it needs
a `reviewer` pass of the version used (not `risk-reviewer`), and so do the new U-B sampler and probe scheduler. None
of the batches in 12.1 needs `risk-reviewer`. A `Done` comment in issue #7 follows each batch.

**C. Nothing flashes.** No `cstfw` flash, no boot-loader traffic, no change to the controller beyond the read-only
recording of the pinned tool; every batch ends with the controller reset and the driver bound.

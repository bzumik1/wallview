# Touch controller: read-only probe session (no flash, no finger)

A read-only measurement batch on the development panel, executed on 2026-12-01 (results in section 12), for the open questions of the touch
firmware documentation that need the panel but neither a flash nor a finger. Gap IDs (`G-...`) refer to
`docs/touch-firmware-gaps.md`; section numbers like `touch-firmware.md` §7 refer to that document. Nothing here writes the controller's flash: image S (checksum `0x42098f28`) is on the
chip before, during and after the session.

Status: executed 2026-12-01, results in section 12. Reviewed on Fable 5.2 (2026-12-01, "GO with changes"); the required changes
M1-M4 and the recommendations listed in section 11 are applied. The delta review (same day, "GO with changes, plan
only") froze `tools/touchfw/cstfw.c` at sha256 `8754fe7176245cab4c702e89201424dd6e29e60db08e1431bc46f292b38c1124`;
its plan changes D1-D4 and recommendations are applied (section 11). It runs only under the panel lock, as
`CLAUDE.md` requires for risky panel work.

## 1. Scope

| Gap | Question | In this session | Why / what is left |
|---|---|---|---|
| G-BOOT-3 | How long after reset is `A0 01 AA` accepted; does boot entry need the reset line | yes: polling run, delay sweep, no-reset run, after a `D1 0E` watchdog reset | new `cstfw boot-probe` |
| G-TIME-3 | CPU clock, unit of `0xd516` | yes, by a new method without a finger (6.7): the CPU clock **in mode 1** | the palm and finger methods of the gap need a finger and are dropped; see the caveat in 6.7 |
| G-TIME-4 | What resets the chip when IRQ1 stops feeding, after how long | yes: `D1 0E` halt, time to the counter restart; watchdog in deep sleep (with G-PWR-1) | the mechanism itself needs a datasheet |
| G-TIME-7 | 450-1325 ms gap in every capture | partly: idle frame-counter stalls over 3 min | the gap was seen in captures with a finger; a touched capture is not in scope |
| G-SIG-6 | What `0xD106` does | yes: three 60 s idle runs after a reset, with and without `D1 06` | |
| G-SIG-7 | Run-to-run short-frame class | **dropped** | it is a property of touched frames; needs a finger |
| G-I2C-4 | The odd `info` read (`d204 = 01 00 00 00` on the `cfg[0xb4]` = 170 image) | **dropped** as a measurement (10 `info` reads remain as a check) | the likely cause is the window-base race of `touch-firmware.md` §8.2, which needs a tracked touch (section 3.1); it cannot be reproduced at idle **[I]** |
| G-PWR-1 | Deep sleep and wake | yes: `D1 05`, quiet wait, wake by I²C, `D1 06` (late and prompt) | current draw needs an instrument; dropped |
| G-MEM-3 | What is at flash `0x1E00-0x1E30` | yes: reads through the `0xD1F0` and `0xD220` windows | `0x1E31-0x7FFF` and `0xE000-` need a flash (G-BOOT-1) |

The touch expert added no further probes for this session.

Input from the vendor sources cited at the top of `touch-firmware.md` (the Hynitron driver `hyn_cst226se.c`
and porting manual v3.5), treated as **[I]** until measured:

- boot command accepted 5-20 ms after reset ("only a 15 ms window"); the vendor driver holds reset low 10 ms and
  sweeps 6-16 ms before `A0 01 AA`; other vendor drivers use 7-11 ms or 10 ms. The sweep below covers 0-20 ms in
  1 ms steps and coarser steps to 200 ms;
- `D1 0E` is a "software watchdog reset" that also opens the boot window without the reset pin (the Rockchip
  vendor driver sends `D1 0E`, waits 5 ms, then up to 30 × `A0 01 AA` 6 ms apart). This matches the static
  reading (`touch-firmware.md` §8.2: the flash handler sets tick = 24 and the halt flag, the watchdog resets the
  chip) and is measured in 6.8 and 6.9;
- `D1 06` is used by drivers only as a presence check; `D1 05` is deep sleep; `D1 02` is a system reset; `D1 0B`
  is ambiguous (manual "debug write", driver "soft rst"). **`D1 0B` is never sent**, and `cstfw` cannot send it;
- `D1FC` is documented as `0xCACA << 16 | BOOT_TIMER`. On this firmware that is not a timer: the `0xD1F0`
  window serves flash `0x1DE0 + (reg - 0xD1F0)`, so `0xD1FC` is the trailer word at flash `0x1DEC` (`dc 5f ca ca`,
  constant) **[C]** (`0x0d58` decode, `0x0e36-0x0e44`).

## 2. The tool change (`tools/touchfw/cstfw.c`)

New subcommands; the existing ones (`info`, `boot-check`, `boot-checksum`, `flash`, `flash --recover`) and their
argument parsing are unchanged. `cstfw` with no arguments still prints `usage:` and exits 2 (the check in
`cstfw-run.sh`). Argument errors are found before `cstfw` opens the I²C device or a GPIO line; milliseconds,
seconds and lengths are decimal, register numbers and commands hexadecimal. All new subcommands refuse while the
driver is bound (unchanged check in `main`).

| Subcommand | What it does | I²C traffic (writes are listed byte for byte) | GPIO |
|---|---|---|---|
| `reset` | reset pulse, 60 ms, then `info` | `info`: `D1 01`; address writes `D1 F4`, `D1 F8`, `D1 FC`, `D2 00`, `D2 04`, `D2 08`, `D2 0C` each followed by a 4-byte read; `D1 09` | reset line 12: low 10 ms, high |
| `boot-probe <0-1000>` | ignores SIGPIPE/HUP/INT/TERM/QUIT (as `flash` does, so a dropped SSH cannot leave the chip in boot mode); reset low 10 ms, high, wait the given ms, **one** `A0 01 AA`, 6 ms, read `0xA003`; print the times from reset release to the start and the end of the write and the answer (`55` boot mode, `a5` application, no acknowledge); then reset (60 ms) and `info` | `A0 01 AA`; address `A0 03` + 1-byte read; then `info` as above | reset line |
| `boot-probe noreset` | as above without the first reset pulse: is `A0 01 AA` accepted while the application runs | same | reset line (exit only) |
| `boot-probe poll` | signals ignored; reset low 10 ms, high, then repeat {`A0 01 AA`, 1 ms, read `0xA003`} for at most 3 s, print each change of answer with its time, stop at the first `55`; then reset and `info` | `A0 01 AA` and address `A0 03` + 1-byte read, repeated about every 1.5 ms; then `info` | reset line |
| `boot-probe wdt` | signals ignored; read `0xD040` and check its sum (the application answers); send `D1 0E`; then the same polling loop timed from `D1 0E`; then reset and `info` | address `D0 40` + 6-byte read; `D1 0E`; the polling loop; `info` | reset line (exit only) |
| `watch <0-1000 ms> <1-120 s> [cmd]` | with a command: first takes the reset line (so the undo is proven available), then the `0xD040` sum check, then the command (only `0xd105`, `0xd106`, `0xd109`, `0xd10a`, `0xd10e`); then for the given seconds: poll the INT line (line 13, input) and print every edge with a monotonic ns timestamp; with a period > 0 read `0xD040-0xD04A` every period and print both frame counters (a late read does not cause a burst of catch-up reads) | with a command: address `D0 40` + 6-byte read, then the 2 bytes `D1 xx`; per period: address `D0 40` + 11-byte read. Period 0: no I²C at all after the command | INT line 13, input only, polled (no line event, which would break the driver's next bind, `touch-controller.md` "Measurement method"); reset line held high, unused, with a command |
| `peek <reg> <1-81>` | after the `0xD040` sum check, read `n` bytes from one register window: `0xD000-0xD050`, `0xD1F0-0xD213`, `0xD220-0xD240`; `reg - window start + n` must be at most `0x51` (the handler's cap) | address `D0 40` + 6-byte read; address `<reg>` (2 bytes) + n-byte read | none |

Output formats of `watch`: `T <ns> start|end`, `K <ns> d1xx sent|ERR` (command), `R <ns>` / `F <ns>` (INT rose /
fell; the first such line gives the level at the start and is not an edge), `C <ns before> <ns after> <counter
0x2000000c> ok|BAD <0xD046> <counter 0x20000068>` (one `0xD040` read; `ok` = the check sum matches), `E <ns>` (read
failed). Timestamps are `CLOCK_MONOTONIC` on the panel.

### 2.1 Why none of this can program the flash

- **Code path.** Programming is `flash_once()` (the only place that sends `A0 06 00`, `A0 14 …`, `A0 18+4k …`,
  `A0 04 EE`, `A0 01 00`, `A0 03 00`, `A0 06 EE`); it is called only from `flash()`, which `main()` reaches only
  for the argument patterns `flash <image> --current-checksum <0x…> --erase-and-program` (6 arguments) and
  `flash <image> --recover --erase-and-program` (5 arguments). The new subcommands are dispatched by
  `probe_main()`, which calls only `reset_only`, `boot_probe`, `boot_poll`, `watch` and `peek`; none of them calls
  `flash`, `flash_once`, `w3r`, `wr5` or `load_image` (check: `grep -n 'flash_once\|w3r\|wr5' tools/touchfw/cstfw.c`
  lists only lines inside `flash_once`/`flash` and the helpers' definitions). The only `0xA0` bytes the new code
  sends are `A0 01 AA` and the 2-byte read address `A0 03`, exactly what `boot-check` has sent in every run since
  2026-11-27 (86 logged flash runs and all boot-checks, never an erase). The session plan supplies no image file
  and never types `flash` or `--erase-and-program`.
- **Boot mode.** Erasing and programming need the page select `A0 14`, the data registers `A0 18…`, and the
  program command `A0 04 EE` (`touch-firmware.md` §10). None of them is sent. Boot mode, when entered, is left by
  a reset pulse, as `boot-check` does. `boot-probe` ignores SIGPIPE/HUP/INT/TERM/QUIT itself; `boot-checksum`
  (unchanged `boot_check`) does not, and gets the same protection from the `trap '' HUP INT TERM PIPE` that the
  `run` helper (5.1) puts in front of every remote command (ignored signals are inherited across `exec`, as in
  `cstfw-run.sh`). So every command that enters boot mode reaches its exit reset even if the SSH connection drops.
- **Application mode.** The flash application has no `0xA0xx` decode: `A0 01 AA` addresses an unknown register,
  the index becomes the sentinel and the data byte `AA` is dropped; reading `0xA003` returns `0xA5`
  (`touch-firmware.md` §8.2) **[C]**. `cstfw` never sends a data byte after the address `0xD1F0` or `0xD220`;
  `0xD1xx` writes are always exactly 2 bytes; no `0xD1xx` command writes flash (`touch-firmware.md` §9.1) **[C]**.
- **Allowed commands.** `watch` sends only `D1 05`, `D1 06`, `D1 09`, `D1 0A` or `D1 0E`, and only after a
  `0xD040` read whose check sum matches, i.e. never into the boot loader. `peek` cannot address `0xD100-0xD120`
  (it would be a command) and rejects every range outside the three windows. `D1 0B`, `D1 02`, `D1 08`,
  `D1 0C`, `D1 0D` and the streaming commands cannot be sent.

### 2.2 The one firmware path where a host read can become a store to flash

Not caused by `cstfw`, but every trailer-window read multiplies it (Fable review, section 2.3). `publish` stores the
RAM base `0x20000010` into `0x20000aec` at `0x065e`; `report_build` loads it back at `0x899a` and writes the report
through it. An I²C address write of `0xD1F0-0xD213` or `0xD220-0xD240` in between moves the base to the flash
trailer (`0x0e44`, `0x0e58`), and the report is then stored to flash addresses, with unknown effect (G-I2C-6)
**[C]** for the code (`touch-firmware.md` §8.2). `publish` reaches `0x065e` only while a touch is tracked
(`0x20000a23` != 0); the release and palm reports write fixed RAM addresses. **So with no touch the path does not
exist**, and no touch is a safety condition of this session (sections 3.1, 4). The reads that address a trailer
window are: every `info` (also inside `reset`, `boot-check`, `boot-checksum` and at the end of every `boot-probe`)
and `peek 0xd1f0` / `peek 0xd220`.

### 2.3 Build

The repository builds `cstfw` in the Lima VM `wallview` with the Buildroot cross compiler
(`tools/touchfw/panel-cstfw.sh`). This plan was prepared without starting or building in that VM. The change was
build-checked with GCC 14.2 for aarch64 Linux (musl, `alpine:3.22` container on the Mac's Colima Docker, Linux
uapi headers) with the same flags, `-O2 -Wall -Wextra -Werror`, and at `-O0` and `-Os`: no warnings. The unchanged
file from `origin/main` builds the same way. Argument validation was exercised there (no I²C device: every valid
command stops at `/dev/i2c-1` with rc 2, every invalid one with "bad arguments" before that).

Before the commit and the build (M5, D4): `shasum -a 256 tools/touchfw/cstfw.c` must print
`8754fe7176245cab4c702e89201424dd6e29e60db08e1431bc46f292b38c1124`, the reviewed source. Then the source is
committed on the branch, and the commit, the source sha256 and the binary's sha256 go into the Start comment. If the
file differs, or if the Buildroot cross compiler rejects it under `-Werror` (it is not the GCC 14.2 used for the
checks; the candidate is `t0` in `boot_poll`), **stop and do not patch it for the session**: any code change goes
back to review. The coordinator builds the binary from that commit, on the Mac:

```sh
cd /Users/jakub/WallView/out/wt/touch-readonly-probes
shasum -a 256 tools/touchfw/cstfw.c
git status --short tools/touchfw/cstfw.c
mkdir -p out/cstfw
B=$(mktemp "$PWD/out/cstfw/cstfw-probe.XXXXXX")
limactl shell wallview -- bash -c '~/build/br/host/bin/aarch64-none-linux-gnu-gcc -O2 -Wall -Wextra -Werror -o "$1" "$2"' _ "$B" "$PWD/tools/touchfw/cstfw.c"
test -s "$B" && shasum -a 256 "$B" && git rev-parse HEAD
```

`git status` must print nothing (the built source is the committed one). If a recovery flash were ever needed
after this session (it cannot be from this session's traffic), it uses `cstfw` built from `origin/main`, the build
proven by earlier flashes, not this one. After this change is merged, `boot-check` must pass with the merged build
before the next real flash (`touch-controller.md`, "Flashing procedure": "the same `cstfw` build").

## 3. Preconditions

- Jakub's go for the session in the coordinator's thread (no flash is involved, but the chip is reset and put
  into debug, halt and sleep states).
- Fable 5.2 review of this plan and of the `cstfw.c` diff done, delta review done (M5), findings applied.
- Issue #7 read; nobody else needs the development panel; the reference panel is not touched.
- Panel lock free (`tools/panel-lock.sh root@PANEL status`).
- No failed-flash marker (`/data/wallview/cstfw-failed`) and no flash run directory (`/tmp/cstfw.run`).
- Driver bound and touch working before the start (`/sys/bus/i2c/drivers/Hynitron-TS/1-005a` exists).
- The kiosk has no touch input for the whole session (about 35 min): the driver stays unbound. If the agent's
  session dies, the driver stays unbound (no trap as in `panel-cstfw.sh`); a reboot of the panel restores touch and
  clears the lock. Say both in the Start comment.

### 3.1 No touch: a safety condition

Nobody touches the panel during the session, not only for clean measurements but because a tracked touch opens
the store-to-flash path of 2.2. **Jakub confirms in the coordinator's thread that nobody will touch the panel for
the session** (and that nobody is near it, or that they have been asked not to touch it). The gate of 5.2 checks
it before every batch of commands that address a trailer window.

## 4. Abort and pause criteria

Stop the session at once, go to the way back (section 7) and report in issue #7 and to Jakub when:

1. Any `info` block of the session (the one at the start, the ones inside `reset`, `boot-probe` and
   `boot-checksum`, and the checkpoint) does not show the seven rows of image S: `d1f4 0d 00 08 00`,
   `d1f8 e0 01 e0 01`, `d1fc dc 5f ca ca`, `d200 02 03 00 00`, `d204 01 4b a8 00`, `d208 01 00 00 03`,
   `d20c 28 8f 09 42`. One re-read (`cstfw info`) is allowed; a difference that persists stops the session with
   nothing further sent to the chip. At the start, also `boot-checksum` must print `checksum 0x42098f28`.
2. Any `cstfw` output, except the usage text of step 01, contains a flash-path message: `attempt `, a line
   matching `page .* written`, `programmed and verified`, `chip before:`, `recover:`, or `image ` followed by
   `: version` (`grep -E 'attempt |page .* written|programmed and verified|chip before:|recover:|^image .*: version'`).
   They cannot occur with these subcommands, so they would mean a wrong binary.
3. `cstfw reset` followed by `cstfw info` fails three times in a row at any point. From then on **no boot command**
   (`boot-probe`, `boot-check`, `boot-checksum`) is sent to the chip.
4. A step that should not reset the chip shows a counter restart twice in a row (6.1-6.7, 6.11), or `0xD040` reads
   fail for more than 5 s outside the steps that expect it (6.8-6.10).
5. A result contradicts the model the safety argument rests on (stop or skip as given):
   - `boot-probe noreset` answers `55`: stop the session (the boot loader listens while the application runs);
     do not run 6.9;
   - the first 0x20 bytes of `peek 0xd1f0` or the first 0x24 bytes of `peek 0xd220` are not the predicted trailer
     and marker bytes (6.4): no further peeks;
   - `peek 0xd210 4` restarts the counter: the other two reads are limited to inside the image
     (`peek 0xd1f0 32`, `peek 0xd220 64`);
   - 6.8 shows no watchdog reset within about 2.5 s: skip 6.9.
6. At the end: the driver does not bind, no `Hynitron` input device appears, or `dmesg` shows touch errors after
   the rebind (touch not working).
7. The panel lock is lost or another agent comments that it needs the panel.

**Pause criterion (no touch, 3.1).** Scope: the gates (5.2) and every `watch` without a command on a chip in its
normal state: runs 12, 30, 32, 62, the `watch 20 2` after a `reset`, and the `watch 20 1` after a peek that did not
restart the counter. It does not apply to the `watch 20 5` of run 100 (frozen or restarting counter by design). In
scope, an INT falling edge (`F` line after the first level line) or a frame-counter rate below 60 per second pauses
all `info`, `reset`, `boot-probe` and `peek` commands until a `watch 20 10` is clean again. Run 31 (`D1 06`): only
an INT falling edge counts; a smooth decline of the rate without an INT edge is the G-SIG-6 result itself, go on to
32, which starts with a reset. The threshold 60 lies above the touched range (38-53 per second with the driver
bound; lower with it unbound, because every report waits up to about 23.5 ms for the missing acknowledge with INT
low, so INT falls every frame) and below the measured `D1 06` creep (about 70 per second). Not clean within 5
minutes: stop from the pause state without `cstfw reset`, `boot-checksum` or `info` (the chip is in its normal state
between batches, and those commands address trailer windows): bind the driver directly (run 112 alone), release the
lock only after the bind is confirmed, and write the Done comment.

## 5. Session setup (Mac)

### 5.1 Variables and helpers

`PANEL` is set at run time to `root@<address>`; the address is never written into the repository, issue #7 or
the result files.

Sections 5-8 run under **bash** (the helpers rely on word splitting of `$SSH`; zsh, the Mac's default shell, does
not split, and every `run` would fail with "command not found"). Because the coordinator's tool may start a new
shell for every call, the helpers go into one file under `local/` (git-ignored) with `OUT` and `B` written as
literal values, created once from bash with `B` set to the binary of 2.3; every later call is
`bash -c 'source <OUT>/session.sh; <commands>'`:

```sh
cd /Users/jakub/WallView/out/wt/touch-readonly-probes
OUT_NOW="$PWD/local/touchprobe/readonly-$(date +%Y%m%d-%H%M)"
mkdir -p "$OUT_NOW"
cat > "$OUT_NOW/session.sh" <<SESSION
cd /Users/jakub/WallView/out/wt/touch-readonly-probes
PANEL=root@<address found at run time>
OWNER="<agent> · touch read-only probes, no flash"
SSH="ssh -o BatchMode=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o ConnectTimeout=10 -o ServerAliveInterval=5 -o ServerAliveCountMax=3"
OUT="$OUT_NOW"
B="$B"
SESSION
cat >> "$OUT_NOW/session.sh" <<'SESSION'
run() { n=$1; shift; $SSH "$PANEL" "trap '' HUP INT TERM PIPE; $*" > "$OUT/$n.txt" 2>&1; echo "rc $?" >> "$OUT/$n.txt"; tail -4 "$OUT/$n.txt"; }
flashmsg() { grep -E 'attempt |page .* written|programmed and verified|chip before:|recover:|^image .*: version' "$OUT/$1.txt" && echo "ABORT: flash-path message in $1"; }
rows() { grep -E '^d(1f|20)[0-9a-f] ' "$OUT/$1.txt" | grep -vxE 'd1f4 0d 00 08 00|d1f8 e0 01 e0 01|d1fc dc 5f ca ca|d200 02 03 00 00|d204 01 4b a8 00|d208 01 00 00 03|d20c 28 8f 09 42' && echo "CRITERION 1 in $1"; }
gate() { run "gate-$1" '/tmp/cstfw.p watch 20 3'; awk '$1=="R"||$1=="F"{if(seen++&&$1=="F")f++} $1=="C"&&$5=="ok"{if(!n){c0=$4;t0=$2}n++;c1=$4;t1=$2} END{r=(t1>t0)?(c1-c0)*1e9/(t1-t0):0; printf "gate: %d falling edges, %.1f frames/s\n",f,r; exit !(f==0&&r>=60)}' "$OUT/gate-$1.txt"; }
SESSION
```

The address is written only into this git-ignored file. `run` puts `trap '' HUP INT TERM PIPE` in front of every
remote command, so every command of a chain, including `boot-checksum` and the closing `reset` of a
`watch …; reset` chain, runs to its end even if the SSH connection drops (D1; section 7, step 0). Check every result
file with `flashmsg <name>` (criterion 2) and, for every file without a `peek`, with `rows <name>` (criterion 1; an
`ERR` row is caught too) before the next step.

### 5.2 Gate (no touch), before every batch that addresses a trailer window

`gate` is defined in `session.sh` (5.1):

```sh
gate() { run "gate-$1" '/tmp/cstfw.p watch 20 3'; awk '$1=="R"||$1=="F"{if(seen++&&$1=="F")f++} $1=="C"&&$5=="ok"{if(!n){c0=$4;t0=$2}n++;c1=$4;t1=$2} END{r=(t1>t0)?(c1-c0)*1e9/(t1-t0):0; printf "gate: %d falling edges, %.1f frames/s\n",f,r; exit !(f==0&&r>=60)}' "$OUT/gate-$1.txt"; }
```

`gate <name>` exits 0 when the 3 s mode-0 watch shows no INT falling edge and at least 60 frames per second. If it
fails: pause criterion of section 4 (repeat `gate` until clean, at most 5 minutes). The gate itself reads only
`0xD040` (no trailer window).

### 5.3 Start

1. Comment `Start` in issue #7: "Start: development panel, touch controller read-only probes (no flash, no
   finger; plan `docs/touch-readonly-probes.md` on branch `t3-mac/touch-readonly-probes`, commit <hash>, `cstfw`
   binary sha256 <hash>). Touch driver unbound for about 35 min; the controller is reset many times and briefly put
   into debug, halt and deep-sleep states; image S stays. Nobody may touch the panel during the session. Undo:
   reset line and driver rebind; if this session dies, a reboot of the panel restores touch and clears the lock.
   Lock owner: <OWNER>."
2. `tools/panel-lock.sh "$PANEL" acquire "$OWNER"` (exit 75 = held: stop, do not break it).
3. Checks: `run 00-state '[ ! -e /data/wallview/cstfw-failed ] && [ ! -d /tmp/cstfw.run ] && [ -e /sys/bus/i2c/drivers/Hynitron-TS/1-005a ] && echo clean; dmesg | tail -5'`.
   Not `clean`: release the lock, stop.
4. Upload and verify:
   `$SSH "$PANEL" 'cat > /tmp/cstfw.p && chmod +x /tmp/cstfw.p' < "$B"`, then compare
   `$SSH "$PANEL" 'sha256sum /tmp/cstfw.p'` with `shasum -a 256 "$B"`; `run 01-usage '/tmp/cstfw.p'` must print
   `usage:` with the new lines and rc 2 (criterion 2 does not apply to this file).
5. Unbind: `run 02-unbind 'echo 1-005a > /sys/bus/i2c/drivers/Hynitron-TS/unbind; ls /sys/bus/i2c/drivers/Hynitron-TS/'`.

From here every step is `run <name> '/tmp/cstfw.p …'` and ends in a known state: application mode, mode 0,
normal frame loop, after a reset or a `D1 09`. Loops on the panel keep the full output and stop at the first
failure (`|| { echo "STOP …"; break; }`); a `STOP` line means: read the file, apply section 4.

## 6. Steps, ordered by value and risk

Order: baseline → G-BOOT-3 (the result the route-A plan waits for) → idle runs → peeks → checkpoint → mode 1 →
watchdog → boot after watchdog → deep sleep → teardown. Durations are on-panel times without SSH overhead (about
0.5 s per `run`). A split into two sessions at the checkpoint (6.6) is possible; the second session repeats 5.3.

### 6.1 Baseline and image check (risk: none; 20 s)

```sh
gate 10
run 10-info '/tmp/cstfw.p info'
run 11-bootsum '/tmp/cstfw.p boot-checksum'
run 12-idle '/tmp/cstfw.p watch 20 10'
```

Writes: `info` (`D1 01`, seven read addresses, `D1 09`); `boot-checksum` (reset; up to 30 × `A0 01 AA` with read
address `A0 03`; read addresses `A0 00`, `A0 08`; reset; `info`); `watch`: read address `D0 40` every 20 ms.
Expected: the S rows; `a008 28 8f 09 42 (checksum 0x42098f28 …)`; about 83 counter steps per second if S keeps
the vendor idle period (12.07 ms was measured for every image of series 1-5; the first 200 frames after a reset run
at about 110/s), every `C` line `ok`, no INT edge. Abort criterion 1 applies here. State left: mode 0, as after a
reset. These values are the reference for the checkpoint and the gate.

### 6.2 G-BOOT-3 with the reset line (risk: low, as `boot-check`; about 1 min)

Polling first, then one pass over the delays, then repeats only around the edges found, then the no-reset test.

```sh
gate 20
run 20-boot-poll 'for r in 1 2 3; do /tmp/cstfw.p boot-probe poll || { echo "STOP poll $r"; break; }; done'
run 21-boot-sweep 'for d in 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 22 25 30 40 50 75 100 200; do /tmp/cstfw.p boot-probe $d || { echo "STOP at $d"; break; }; done'
```

From 21, the coordinator picks the edges: the last delay without acknowledge or with `a5` before the first `55`,
and the first delay after the last `55`. Then three repeats at each edge and its two neighbours (`E` = that list,
at most 12 delays):

```sh
gate 22
run 22-boot-edges "for d in $E; do for r in 1 2 3; do /tmp/cstfw.p boot-probe \$d || { echo \"STOP at \$d\"; break 2; }; done; done"
run 23-boot-noreset 'for r in 1 2 3; do /tmp/cstfw.p boot-probe noreset || { echo "STOP noreset $r"; break; }; done'
```

Writes: per probe one `A0 01 AA` and the read address `A0 03` (poll: repeated about every 1.5 ms until `55`), then
the exit reset and `info`. Meaning:

- Poll: the first time the chip acknowledges after reset release and when it answers `55`; it cannot show the
  end of the window (it stops at `55`).
- Sweep and edges: for each delay, `0xA003 = 55` = boot mode entered (the window is open), `a5` = the application
  answers (the boot loader has already started the application), no acknowledge = nobody answers (chip still in
  reset or booting). The window is the range of delays with `55`; the vendor claim is about 5-20 ms **[I]**. Bin
  the results by the printed transfer times, not by the nominal delay (the probes run without real-time
  scheduling, so the sleep can overshoot).
- No-reset: `a5` three times = boot entry needs a reset (expected). `55` = the boot loader listens while the
  application runs: abort criterion 5 (stop, do not run 6.9), and report it (important for recovery).

Every probe ends with a reset and `info` (criterion 1 per block), so the application runs again with image S.
Boot mode is entered up to 74 times (3 + 29 + 36 + 3 + 3 probes); `boot-check` does the same and nothing was ever erased by it, because
erasing needs `A0 04 EE` (2.1).

### 6.3 G-SIG-6 and G-TIME-7 (idle part): `D1 06` and counter stalls (risk: low; 3.5 min)

```sh
gate 30
run 30-idle-a '/tmp/cstfw.p reset; /tmp/cstfw.p watch 100 60'
run 31-idle-d106 '/tmp/cstfw.p reset; /tmp/cstfw.p watch 100 60 0xd106'
run 32-idle-c '/tmp/cstfw.p reset; /tmp/cstfw.p watch 100 60'
```

Writes: `reset` (`info` traffic), the 2 bytes `D1 06` in 31 only, read address `D0 40` every 100 ms. `D1 06` outside
sleep sets flag bit 4, which only the deep-sleep wait tests (`touch-firmware.md` §9.1) **[C]**; it is the
vendor drivers' presence check **[I]**. Expected from the code: 31 behaves like 30 and 32. Meaning: the frame
period over time (counter steps per 5 s window) in 31 rising from about 12.0 to 14.3 ms while 30 and 32 stay flat
= the creep is caused by `D1 06` after all (the code reading is wrong, report it); all three flat = the creep of
the PR #24 capture had another cause (the earlier reset or the capture tool); all three creeping = it is the
idle behaviour after a reset, not `D1 06`. Any stretch of 400 ms or more without a counter step in any of the
three runs = G-TIME-7 seen without a finger (a frame-loop stall); none = the gap is either touch-related or in
reporting (the finger part stays open). The pause criterion (section 4) applies to 30 and 32 in full and to 31
only for INT falling edges. State
left: mode 0 (after a reset), flag bit 4 set in 31 until the next reset (harmless: only the deep-sleep wait reads
it).

### 6.4 G-MEM-3: flash beyond the image (risk: low, reads only; 10 s)

```sh
gate 40
run 40-peek-d210 '/tmp/cstfw.p peek 0xd210 4; /tmp/cstfw.p watch 20 1'
```

If the counter in 40 continues (no restart):

```sh
gate 41
run 41-peek-d1f0 '/tmp/cstfw.p peek 0xd1f0 81; /tmp/cstfw.p watch 20 1'
run 42-peek-d220 '/tmp/cstfw.p peek 0xd220 81; /tmp/cstfw.p watch 20 1'
```

If 40 restarted the counter (a HardFault), do not repeat the fault: use `peek 0xd1f0 32` and `peek 0xd220 64`
instead (inside the image) and record the fault as the answer.

Writes: read address `D0 40` (guard), then only the read address `D2 10`, `D1 F0` or `D2 20`; no data byte.
Meaning: `0xD1F0` + 81 bytes = flash `0x1DE0-0x1E30`, `0xD220` + 81 = `0x1DC0-0x1E10`, `0xD210` + 4 =
`0x1E00-0x1E03`. The first 0x20 bytes of `0xD1F0` (flash `0x1DE0-0x1DFF`) must be the last marker bytes
`44 33 22 11` and the trailer of S ending in `28 8f 09 42`, and the first 0x24 bytes of `0xD220`
(`0x1DC0-0x1DE3`) 20 zero bytes and the markers `5b 5a 35 35 a5 a5 ca ca 88 77 66 55 44 33 22 11`; anything else:
abort criterion 5 (no further peeks). Bytes from `0x1E00` on: data = something is mapped there (record it; all
`0xff` or all 0 are answers too). State left: unchanged (or freshly reset).

### 6.5 Info check (risk: none; 2 s)

```sh
gate 50
run 50-info10 'i=0; while [ $i -lt 10 ]; do /tmp/cstfw.p info || { echo "STOP info $i"; break; }; i=$((i+1)); done'
```

Writes: 10 × (`D1 01`, seven read addresses, `D1 09`). Every block must show the S rows (criterion 1). This is a
check, not a G-I2C-4 measurement (section 1); `d1fc` stays `dc 5f ca ca` by construction.

### 6.6 Checkpoint (risk: none; 20 s)

```sh
gate 60
run 60-bootsum '/tmp/cstfw.p boot-checksum'
run 61-info '/tmp/cstfw.p info'
run 62-idle '/tmp/cstfw.p watch 20 5'
```

Expected: the values of 6.1 (checksum `0x42098f28`, the S rows, the same counter rate). The coordinator looks at
the results so far before the state-changing steps. Stopping here and continuing in a second session is fine.

### 6.7 G-TIME-3: CPU clock from the dump timeout in mode 1 (risk: low; mode change undone by a reset; 40 s)

```sh
gate 70
run 70-mode1-a '/tmp/cstfw.p reset; /tmp/cstfw.p watch 20 2; /tmp/cstfw.p watch 0 4 0xd10a; /tmp/cstfw.p reset'
run 71-mode1-b '/tmp/cstfw.p watch 0 4 0xd10a; /tmp/cstfw.p reset'
run 72-mode1-idle '/tmp/cstfw.p watch 0 4 0xd10a; for i in 1 2 3 4 5; do /tmp/cstfw.p watch 100 10 0xd109; [ $? = 3 ] || break; done; /tmp/cstfw.p reset'
```

Writes: `reset` (`info` traffic); read address `D0 40` every 20 ms for 2 s (proves the counter runs before the
state change); read address `D0 40` (guard), the 2 bytes `D1 0A`; then **no I²C at all** for 4 s (period 0); then
`reset`. In 72, after mode 1: read address `D0 40` (guard) and `D1 09`, up to five tries (below), reads every 100 ms for
10 s, `reset`.
Mechanism **[C]** (`touch-firmware.md` §9.2, ROM `0x887a`, `0x86aa`, `0x85cc`): `D1 0A` selects mode 1; every third
frame the ROM offers a dump: it raises INT (`0x873a`), then `0x85cc` polls for the host's 2-byte request `80 01` in
a loop of `ldrb, lsrs, bne, subs, bne` (`0x85e0-0x85e8`, 2+1+1+1+3 = 8 cycles per pass on a Cortex-M0 with zero wait
states) at most 100000 times (literal `0x186a0`, loaded once); with no request it gives up, the dump is skipped and
INT falls (`0x8866`). So every INT high time in this run is 800 000 cycles plus about 60 cycles of set-up, i.e.
`f = 800000 / T_high`; use the median of the high times. The mode-0 ack-wait timeout of about 23.5 ms (375 000
cycles, issue #7, G-TIME-3) predicts 50.1 ms here: a median near 50 ms means the same clock in both modes,
another value gives the factor. With wait states on the ROM the loop is slower and `f` comes out too low by that
factor.

Caveat: on entry to modes 1-6 the dispatcher clears bit 5 of `0x40000200` (watchdog reset off, **[I]**) and, if
bit 7 of `0x40000000` is set, writes `0xD0`, `0x50`, `0x10` to `0x40000000` (`0x8b04-0x8b18`). The meaning of that
register is unknown (G-AFE-3); if it is a clock control, the clock measured here is the mode-1 clock (label the
result "CPU clock in mode 1"). 72 shows whether the idle frame period in mode 0 changes once `0x40000000` has been
rewritten (`D1 09` restores bit 5 but not `0x40000000`). The `D1 09` guard in mode 1 (delta review, section 5):
during a dump offer I²C is not blocked; `0x85cc` takes the first two written bytes and, if they are not `80 01`,
returns at once, and the caller skips the dump, clears flag bit 6 and drives INT low (`0x8602-0x862a`,
`0x8744-0x8746`, `0x884c-0x8874`) **[C]**. So the guard's own address write `D0 40` ends the offer; the read that
follows is answered by the normal handler from a stale index, the sum does not match, and `watch` refuses with
rc 3 without a retry (`rd5` retries only bus errors). A rerun right away meets the normal handler (the next offer
comes two frames later), which is why 72 retries inside the chain, before the reset; expect rc 3 on about half of
the first tries. 72 counts only if its file has `K … d109 sent` and after it no INT edge and only `ok` lines;
otherwise repeat the whole of 72 (rarely, about 0.2 %, an offer starts between the guard and the command and
consumes `D1 09`; the chip then stays in mode 1, which shows as INT edges and `BAD`/`E` lines after `K`). No hazard:
`0x85cc` only compares the two bytes, and a read never moves the trailer window base. Every run ends with a reset,
which restores bit 5 and `0x40000000`.

Undo: `cstfw reset` (the chip restarts in mode 0). If the reset does not answer: section 7.

### 6.8 G-TIME-4: watchdog after `D1 0E` (risk: low to medium; chip halts, then resets itself; 25 s)

```sh
gate 80
run 80-wdt-a '/tmp/cstfw.p reset; /tmp/cstfw.p watch 20 2; /tmp/cstfw.p watch 5 6 0xd10e; /tmp/cstfw.p reset'
run 81-wdt-b '/tmp/cstfw.p watch 20 2; /tmp/cstfw.p watch 5 6 0xd10e; /tmp/cstfw.p reset'
```

Writes: `reset`; read address `D0 40` every 20 ms for 2 s; read address `D0 40`, the 2 bytes `D1 0E`, read address
`D0 40` every 5 ms; `reset`. Mechanism **[C]** (`touch-firmware.md` §7, §8.2): the flash handler loads a 1-unit timer
period, sets the tick to 24 and the halt flag; the frame loop stops in `wfi` at the end of the current frame; IRQ1
no longer feeds `0x40000204`. Expected: the counter freezes within one frame, `0xD040` keeps answering
(interrupt-driven), then reads fail (`E`) or the counter restarts near 0. `T_wd` = time from `K` to the first failed
or restarted read, minus up to one frame (the last feed is at the last frame start). No restart within 6 s = the
watchdog is not active or slower than 6 s; then `reset` ends the halt. `D1 09` does not end the halt (the halt
flag `0x2000006c` is outside the writable window), so without the reset line only the watchdog or a power cycle
remains. Also confirms the vendor's "software watchdog reset" **[I]**.

Undo: the watchdog itself, else `cstfw reset`. If the reset does not answer: section 7.

### 6.9 G-BOOT-3 without the reset line: boot entry after `D1 0E` (risk: low to medium; 15 s)

Only if 6.8 showed a watchdog reset well inside 3 s (abort criterion 5: no reset within about 2.5 s = skip) and
6.2's no-reset test answered `a5`.

```sh
gate 90
run 90-boot-wdt 'for r in 1 2 3; do /tmp/cstfw.p boot-probe wdt || { echo "STOP wdt $r"; break; }; done'
```

Writes: read address `D0 40`, `D1 0E`, then `A0 01 AA` and read address `A0 03` about every 1.5 ms for at most 3 s;
exit reset and `info`. While the halted application runs, `A0 01 AA` is dropped and `0xA003` reads `a5`; during
the watchdog reset nobody acknowledges; in the boot window `55`. Meaning: `55` reached = recovery works without
the reset line (as the Rockchip vendor driver assumes); the printed times give `T_wd` again and the time from the
watchdog reset to the boot window. Not reached within 3 s = no watchdog reset or no window after it.

### 6.10 G-PWR-1 and the watchdog in deep sleep (risk: medium; sleep state; 45 s)

Choose `W` = 3 s, or 3 × `T_wd` from 6.8 if that is longer (at most 30 s).

```sh
gate 100
run 100-sleep-late "/tmp/cstfw.p reset; /tmp/cstfw.p watch 20 2; /tmp/cstfw.p watch 0 $W 0xd105; /tmp/cstfw.p watch 20 5; /tmp/cstfw.p watch 20 3 0xd106; /tmp/cstfw.p reset; /tmp/cstfw.p watch 20 2"
run 101-sleep-prompt '/tmp/cstfw.p reset; /tmp/cstfw.p watch 20 2; /tmp/cstfw.p watch 0 3 0xd105; /tmp/cstfw.p watch 20 3 0xd106; /tmp/cstfw.p reset; /tmp/cstfw.p watch 20 2'
```

Writes: `reset` (`info`); read address `D0 40` every 20 ms for 2 s; read address `D0 40` (guard) and `D1 05`; **no
I²C** for `W` s (only the INT line is watched); in 100: read address `D0 40` every 20 ms for 5 s (the first read
wakes the chip if it sleeps), then read address `D0 40` (guard; it passes in the wait loop, the handler is
interrupt-driven) and `D1 06`; in 101: directly the guard read (which is the wake) and `D1 06` within milliseconds;
then reads for 3 s; `reset`; reads for 2 s (the undo is proven). Mechanism **[C]** (`touch-firmware.md` §7 "Deep
sleep"): at the next frame end the firmware sets `0x40001038` = 1 and bit 3 of `0x40000000`, enters `wfi` with
SLEEPDEEP and the I²C pin as wake source, then raises INT, clears flag bit 4 and waits in `wfi` for `D1 06` (flag
bit 4); then it requests a calibration and continues. While it waits, the tick keeps rising (IRQ1 stays enabled)
and feeding stops at 24, so in 100 the chip has most likely been reset by the watchdog before the late `D1 06`;
101 answers the resume question.

Meaning of the first read after the quiet `W` s (run 100):

| First counter after the wait | Then, during the 5 s of reads | Reading |
|---|---|---|
| equal to the last value before `D1 05` | restarts after about `T_wd` | slept; timer and watchdog stopped in deep sleep; the watchdog resets the chip in the wait for `D1 06` once awake |
| equal | stays frozen for 5 s | as above, but the watchdog does not run in the wait loop either |
| restarted near 0 | counting normally | the chip reset during the sleep or the wait (watchdog runs in deep sleep, or the timer tick woke it and the wait ran into the watchdog) |
| still counting, never froze | counting | `D1 05` had no effect |

Run 101: a counter that continues from the frozen value (plus the calibration frames) after `D1 06` = clean
resume. The INT edges in the quiet window show whether INT moved (it should stay high). With the row "equal /
frozen" in 100, run 100 a second time with `W` = 30 s.

Undo: `D1 06` is part of the step; the final `reset` restores everything (`0x40001038`, `0x40000000` bit 3, the
flags), and the closing `watch 20 2` shows the counter running. If the chip does not answer after the `reset`:
section 7.

### 6.11 Final checks and teardown (risk: none; 2 min)

```sh
gate 110
run 110-final-bootsum '/tmp/cstfw.p boot-checksum'
run 111-final-info '/tmp/cstfw.p info'
run 112-bind 'echo 1-005a > /sys/bus/i2c/drivers/Hynitron-TS/bind; sleep 3; ls /sys/bus/i2c/drivers/Hynitron-TS/1-005a && grep -A4 Hynitron /proc/bus/input/devices && rm -f /tmp/cstfw.p; pidof wallview-touch && echo wallview-touch running; dmesg | tail -10'
```

Only after 112 shows the driver bound and the `Hynitron` input device (criterion 6): `tools/panel-lock.sh "$PANEL"
release "$OWNER"`. Otherwise the lock stays held and section 7 applies.

`/tmp/cstfw.p` is deleted only when the driver is bound and the input device exists; otherwise it stays for step 1
of the way back. Expected: `checksum 0x42098f28`; the S rows; driver bound, a `Hynitron` input device,
`wallview-touch` running, no touch errors in `dmesg`. If Jakub can, a tap on the screen confirms touch; otherwise
say in the Done comment that touch was checked only by the driver state. Comment `Done` in issue #7 with: steps
run, any abort, the image checksum after the session, driver state, and where the results are (the Mac path under
`local/`, not committed).

## 7. Way back (any step, any failure)

The flash is never written, so every way back ends in image S running.

0. After any `rc 255` or lost connection (D1): first wait until `$SSH "$PANEL" pidof cstfw.p` prints nothing (poll
   every few seconds, at most the length of the running command, up to 2 minutes; with the `trap` of `run` and the
   signal handling of `boot-probe`, the remote command and its loop run to their end unobserved). Then `cstfw reset`
   (step 1) is the **first** command. Never start with `gate`, `info`, `watch` or `peek`: the chip may be in boot
   mode, halted or asleep, and those commands do not take the reset line first.
1. `run 99-reset '/tmp/cstfw.p reset'`: reset line low 10 ms, then `info`. Ends every debug mode (1), the halt
   (`D1 0E`), deep sleep and the wait for `D1 06`, and restores bit 5 of `0x40000200` and `0x40000000`.
2. If it does not answer after three tries: **send no boot command any more** (`boot-probe`, `boot-check`,
   `boot-checksum`). Bind the driver (`echo 1-005a > /sys/bus/i2c/drivers/Hynitron-TS/bind`); its probe pulses the
   reset line and reads the info rows; check `dmesg`.
3. If the driver does not bind: release nothing yet, comment in issue #7, `reboot` the panel (the driver probes
   again at boot with a reset pulse). Note: the driver bind and the reboot use the same reset GPIO and the same
   I²C bus as `cstfw reset`; they help when the fault is on the host side (a GPIO handle, a stuck adapter). Whether
   a reboot removes power from the controller is not established, so a reboot is **not** a power cycle.
4. If the controller still does not answer after a reboot: ask Jakub to power-cycle the panel, the only rung
   independent of the reset line. Do not run `panel-cstfw.sh flash` or `recover` in this session: nothing was
   written, and any flash needs Jakub's approval. If a chip ever stayed in boot mode through pin resets, do not
   improvise `A0 06 EE`: power cycle, then Jakub. Any later recovery flash uses `cstfw` built from `origin/main`.
5. Always: release the lock with the same owner text (only when the panel is back or Jakub has taken over), and
   write the Done comment with the state left.

What a failed undo means per state:

| State | Normal undo | If the undo fails |
|---|---|---|
| boot mode (6.1, 6.2, 6.6, 6.9, 6.11) | exit reset in the same command (kept even if the SSH connection drops: `boot-probe` ignores the signals itself, `boot-checksum` through the `trap` of `run`) | `cstfw reset` again; the driver bind's reset; reboot; power cycle. Boot mode without further commands erases nothing |
| mode 1 (6.7) | `reset` | the chip keeps offering dumps every third frame and does not report touches; `watch 20 2 0xd109` returns to mode 0 if the reset line toggles without effect (retry it a few times: its guard's address write ends the dump offer and the guard then refuses, 6.7); it does not help when the reset line handle cannot be obtained, because `watch` with a command takes the reset line first; then the driver bind |
| halt after `D1 0E` (6.8, 6.9) | the watchdog, else `reset` | `D1 09` does not end the halt; if neither the watchdog nor the reset line works: the chip answers I²C but does not scan; driver bind (same reset line), reboot, power cycle |
| deep sleep or wait for `D1 06` (6.10) | `D1 06`, then `reset` | if the chip does not wake on I²C: reset line; driver bind; reboot; power cycle |

## 8. Analysis (Mac, after the session)

Frame period per 5 s window (`watch` output):

```sh
awk '$1=="C"&&$5=="ok"{t=$2/1e9;if(!w0){w0=t;c0=$4}if(t-w0>=5){printf "%7.1f s  %.3f ms/frame\n",t-T,(t-w0)*1000/($4-c0);w0=t;c0=$4}} $1=="T"&&$3=="start"{T=$2/1e9}' "$OUT/30-idle-a.txt"
```

Counter stalls of 400 ms or more:

```sh
awk '$1=="C"{if($4!=p){if(s&&l-s>=4e8)printf "stall %.0f ms\n",(l-s)/1e6;s=$2;p=$4}l=$2}' "$OUT/31-idle-d106.txt"
```

Watchdog time after `D1 0E` (first failed read or counter drop after the command):

```sh
awk '$1=="K"{k=$2} k&&$1=="E"&&!d{printf "first failed read %.1f ms after the command\n",($2-k)/1e6;d=1} k&&$1=="C"{if(p!=""&&$4<p&&!r){printf "counter restart %.1f ms after the command (%d -> %d)\n",($2-k)/1e6,p,$4;r=1}p=$4}' "$OUT/80-wdt-a.txt"
```

INT high times in mode 1 and the clock (take the median):

```sh
awk '$1=="K"{k=1} k&&$1=="R"{r=$2} k&&$1=="F"&&r{h=($2-r)/1e6;printf "high %.3f ms -> %.2f MHz at 8 cycles per pass\n",h,800000/h/1000;r=0}' "$OUT/70-mode1-a.txt" | sort -n -k2
```

Boot window, binned by the printed transfer time:

```sh
grep -h 'boot-probe delay' "$OUT"/21-boot-sweep.txt "$OUT"/22-boot-edges.txt | sed 's/.*transfer \([0-9.]*\)-\([0-9.]*\) ms.*0xA003 = \(..\).*/\1 \2 \3/' | sort -n
```

INT is polled in a loop without sleep in `watch 0` (one GPIO ioctl and one clock read per pass, a few µs), so one
high time has an error of a few µs; the first edge pair after `K` may be cut by the start of the watch.

## 9. Expected duration

Setup and checks 5 min, steps 6.1-6.10 about 10 min on the panel plus SSH overhead and the gates (about 3.5 s
each), final checks 2 min: about 25 min with the driver unbound; 35 min with the issue comments and the lock.

## 10. Open questions for the reviewer

Answered in the Fable 5.2 review (2026-12-01, section 4 there): the mode-1 clock is acceptable when labelled as
such (72 added); no pause is needed between boot entries (fewer entries instead: poll, one pass, edges); no known
difference between watchdog and reset-line resets for the boot loader (every probe exits by a pin reset);
`A0 01 AA` to the running application is dropped; `W` = 3 s first, plus the prompt-`D1 06` run 101; reads past
`0x1E00` have no known side effect beyond a fault, read `0xD210` first.

## 11. Review changes (Fable 5.2, 2026-12-01)

Applied: M1 (signals ignored in `boot_probe` and `boot_poll`), M2 (sweep loops keep the full output and stop at the
first failure), M3 a-d (criteria 1, 2, 3, 5; way-back additions in section 7), M4 (3.1, pause criterion, gate 5.2
before every batch that addresses a trailer window), S2 (6.5 cut to 10 reads, G-I2C-4 dropped as a measurement),
S3 (new order, checkpoint 6.6), S4 (`watch` with a command takes the reset line first; 6.7 and 6.8 start with
`reset; watch 20 2`), S5 (run 101, closing `watch 20 2`), S6 (no catch-up burst in `watch`), S7 (transfer start and
end times printed; binning by printed time; median in 6.7), S8 (binary deleted only after a good bind; Start comment
says a reboot restores touch), S9 (decimal milliseconds, seconds and lengths; one reset helper for the probes),
S10 (2.3), the review's optional mode-0 period check after mode 1 (72), and the scratch-space references replaced
by the touch firmware documents.

Not applied: S1 (dropping the exit `info` of each probe): the exit `info` is each probe's proof that the
application runs image S again (criterion 1); with the gate and no touch the race of 2.2 cannot occur, and the
new probe order cuts the probes from about 96 to at most 74 (about 100 `info` blocks in the session). S7's SCHED_FIFO for the probes: binning by the printed
times makes it unnecessary, and it would be one more change for the delta review. S11 (a build without `flash()`):
the reviewer rates the current gating as acceptable, and a second build variant would add review surface.

Delta review (Fable 5.2, 2026-12-01, "GO with changes, plan only"), applied: D1 (`trap '' HUP INT TERM PIPE` in
`run`, so `boot-checksum` and every `watch …; reset` chain reach their end after a dropped connection; section 7
step 0: after `rc 255` wait for `pidof cstfw.p` to be empty, then `cstfw reset` first), D2 (run 72 retries the
`D1 09` watch inside the chain before the reset; the guard mechanism corrected in 6.7), D3 (pause criterion scoped
to gates and normal-state watches, run 31 counts only INT edges, threshold 60, stop from the pause state by binding
the driver directly), D4 (sha256 check of the frozen source before commit and build; no patching for the session),
and the recommendations: helpers under bash in one git-ignored file with literal `OUT` and `B`; criterion 1 by
machine (`rows`); lock released only after a confirmed bind; references 6.4, 6.6/6.11 in criterion 4, "up to 74";
the mode-1 fallback needs the reset line handle. Not applied: the review's post-session code suggestions
(`ignore_signals()` in `boot_check`, a retry on a sum mismatch in `app_mode`): `cstfw.c` is frozen at the reviewed
sha256 and D1/D2 make them unnecessary for this session.

## 12. Results (2026-12-01)

Run on the development panel on 2026-12-01, 12:27-12:37 local, from commit `3db5a91` (source sha256
`8754fe71…c1124`), under the panel lock, with `Start`/`Done` in issue #7. No abort criterion fired. Image S before,
at the checkpoint and after: `boot-checksum` printed `a008 28 8f 09 42 (checksum 0x42098f28 …)` in 11, 60 and 110;
all 101 `info` blocks of the session show the seven S rows (`rows` found no deviation, `flashmsg` no flash-path
message). Driver rebound at the end, `Hynitron` input device present, `wallview-touch` running; touch was checked by
the driver state only. The raw files are on the Mac under `local/touchprobe/readonly-20261201-1227/` (git-ignored,
not committed). All numbers below were recomputed from those files with the commands of section 8 or the
equivalent one-liners named in the text.

### 12.1 Per step

| Step | What ran | Numbers | Meaning |
|---|---|---|---|
| 6.1 | gate, `info`, `boot-checksum`, `watch 20 10` | S rows; checksum `0x42098f28`; 500 reads, all `ok`; no INT edge | baseline as expected |
| 6.2 poll (20) | 3 × `boot-probe poll` | no acknowledge until try 6; `55` at 6.737, 7.171, 6.996 ms after reset release | boot loader answers from about 6-7 ms on |
| 6.2 sweep (21) | one pass, 29 delays | delays 0-5: write not acknowledged (transfers ending 0.600-5.406 ms); delays 6-25: `55` (first transfer 6.169-6.830 ms); delays 30-200: `a5` (first 30.144-30.726 ms) | window starts near 6 ms, ends between 26 and 30 ms |
| 6.2 edges (22) | 3 × each of 4, 5, 6, 7, 25, 26, 27, 28, 29, 30 ms | not acknowledged up to transfer end 5.594 ms; `55` from transfer start 6.101 ms (6 ms) to transfer end 27.862 ms (27 ms, all three); `a5` from transfer start 28.124 ms (28 ms, all three) | **boot window 6.1-27.9 ms after reset release**, edges reproducible within the transfer brackets (about 0.5-0.8 ms) |
| 6.2 no-reset (23) | 3 × `boot-probe noreset` | `A0 01 AA` acknowledged, `0xA003 = a5` three times | no boot entry while the application runs; criterion 5 not hit |
| 6.3 (30-32) | reset + 60 s idle, the middle run with `D1 06` | frame period per 5 s window: first window 11.19-11.21 ms (the 200-frame 9-unit phase after the reset), then 12.019-12.077 ms in all three runs; no stall of 400 ms or more; no `BAD`/`E` read | `D1 06` changes nothing (G-SIG-6); no idle frame-loop stall (G-TIME-7, idle part) |
| pause (33) | the post-reset INT pulse of 30 tripped the pause criterion; `watch 20 10` | clean (no INT edge, all reads `ok`) | the pulse is explained by the code (12.2); session continued |
| 6.4 (40-42) | `peek 0xd210 4`, `0xd1f0 81`, `0xd220 81` | `0xD210`: `fc 09 00 20`; `0xD1F0`: `44 33 22 11` + the S trailer, then 49 bytes from `0x1E00`; `0xD220`: 20 zero bytes, the markers, the trailer, then `0x1E00-0x1E10`; counter continued after every peek | `0x1E00-0x1E30` is readable without a fault (12.2) |
| 6.5 (50) | 10 × `info` | 10 identical S blocks | check only; G-I2C-4 not measured (section 1) |
| 6.6 (60-62) | checkpoint | checksum `0x42098f28`, S rows, 250 reads `ok` | as 6.1 |
| 6.7 (70, 71) | `reset; watch 20 2; watch 0 4 0xd10a; reset` and once more without the first reset | INT high time of the dump offer: 62 + 68 = 130 offers, median 33.069 ms (min 33.056, max 40.484); low time between offers 28.3-31.4 ms | **CPU clock in mode 1: 800 000 / 33.069 ms = 24.19 MHz** at 8 cycles per pass (12.3) |
| 6.7 (72, 73) | mode 1, then `watch 100 10 0xd109`, `reset`; 73 is a rerun of 72 | `D1 09` sent at the first try in both (no rc 3); then one INT rise 3.1-3.5 ms after the command (initial level `F`, then `R`); 100 reads `ok`; mode-0 frame period 12.044 ms | the mode-0 timer period is unchanged after the mode-1 entry (`0x40000000` sequence); the INT rise is the first mode-0 frame driving INT high (`0x035a`) after the offer left it low, not a consumed `D1 09` |
| 6.8 (80, 81) | `watch 5 6 0xd10e` | read `ok` 0.6 / 0.7 ms after `D1 0E` (counter 198 / 224); first failed read 5.8 ms; then counter 0 with a bad sum (10.7-25.7 ms), counter 1 `ok` from about 30.7 ms | **`D1 0E` resets the chip within a few ms**, not after a long halt (12.2) |
| 6.9 (90) | 3 × `boot-probe wdt` | `a5` at 0.0 ms, no acknowledge from 2.466-2.784 ms, `55` at 5.893, 5.841, 7.037 ms after `D1 0E` | the reset comes 1.3-2.5 ms after `D1 0E`; **boot entry without the reset line** 5.8-7.0 ms after it |
| 6.10 (100-102) | `D1 05`, quiet 3 s (100, 101) or 30 s (102), reads, `D1 06`, reset | counter before `D1 05` 195 / 196 / 195; after the quiet time 198 (100, 102), frozen through 5 s of reads; after `D1 06` it continues from 199 / 200 and counts on (to 473 / 474 in 3 s); no `E`/`BAD` | sleeps about three frames after `D1 05`; **no watchdog reset in deep sleep or in the wait for `D1 06`**, even after 30 s; clean resume, late or prompt |
| 6.11 (110-112) | final checks, bind | checksum `0x42098f28`; S rows; driver bound, input device present, `wallview-touch` running | session closed cleanly |

### 12.2 What the results mean

- **G-BOOT-3 (answered).** After reset release the chip does not acknowledge its address until about 5.6-6.1 ms;
  from the first acknowledge to about 27.9 ms the boot loader accepts `A0 01 AA` (`0xA003 = 55`); from about
  28.1 ms the application answers (`a5`) **[C]** measured. The window does not depend on the application: it ends
  when the application starts. `cstfw` enters with its first try at 12 ms plus about 6.5 ms per further try
  (12, about 18.5, about 25), so three tries fall inside the window; the vendor's 6-16 ms sweep lies inside it too.
  The vendor claim "5-20 ms" is roughly right, the window is longer. Precondition (a) of the route-A test plan
  (`touch-firmware.md` section 14.7) is met.
- **`D1 0E` (corrects the plan's model).** It is not "halt until a slow watchdog": `0xD040` still answers 0.6 ms
  after the command and the chip is in reset 1.3-2.5 ms after it. The flash handler only loads a 1-unit timer
  period, sets the tick to 24 and the halt flag (`0x0de8-0x0df8`, no AIRCR write) **[C]** static; so the watchdog
  fires one or two timer periods after the last feed **[I]**. After that reset the boot window opens 5.8-7.0 ms after
  the command: a second way into the boot loader without the reset line, as long as an application that handles
  `D1 0E` runs.
- **G-TIME-3.** 24.19 MHz in mode 1 (ROM loop `0x85e0-0x85e8`, 8 cycles per pass at zero wait states); the plan's
  16 MHz estimate came from the 23.5 ms ack-wait interpretation, which this contradicts (12.3).
- **G-MEM-3.** `0x1E00`: the word `0x200009fc`; `0x1E04`: `0x00000055`; from `0x1E08` Thumb code: `push {r4, lr};
  movs r0, #0; movs r1, #0x55;` a loop that writes an address to `[r2 + 8]`, reads a word from `[r2]` and adds it,
  stepping by 4 up to a limit, then stores the sum and sets a status byte to 1 if it equals the word read at the
  limit. That is the boot loader's checksum (`0x55` + sum of words, `0xA000 = 1`, `0xA008` = sum), read through a
  flash controller **[I]**: the boot loader lives in flash above the application (G-BOOT-1). Its literal pool
  (`0x1E38-0x1E40`) is beyond the window and not read.
- **G-PWR-1 / G-TIME-4.** No watchdog reset in deep sleep or in the wait for `D1 06`, while `D1 0E` shows the watchdog
  firing within a few ms once feeding stops: so the timer that clocks the watchdog does not run from the sleep entry
  until the frame loop reloads it after `D1 06` **[I]**.
- **Post-reset INT pulse.** Every reset is followed by one INT low pulse of 10.2-11.4 ms: 302.6 / 302.7 ms after
  `D1 0E` in 80/81, and 0.211-0.217 s after the start of the `watch` that follows a `reset` command in 30-32. The code
  explains it: the frame loop requests a calibration on entry, the first frame marks `0x20000065 = 0x55`, and the
  next frame without a touch sends a release report (INT low, `0x05c4`) that the next scan clears (`0x0368`), one
  frame later **[I]**; the calibration takes about 0.3 s. The same pulse follows `D1 06` (calibration after wake).

### 12.3 Clock consistency

At 24.19 MHz, cycle-counted figures become (zero wait states):

| Figure | Cycles | At 24.19 MHz | Earlier estimate |
|---|---|---|---|
| mode-1 dump offer (`0x85cc`, ROM) | 800 000 | 33.07 ms (measured) | 50 ms at 16 MHz |
| `0xd516(n)` (ROM) | 233 per unit | 9.63 µs per unit: `(40)` 0.39 ms, `(100)` 0.96 ms, `(5000)` 48 ms | 14.6 µs per unit |
| host-ack wait (`0x0650-0x065c`, flash) | 10 per pass, 375 000 | 15.5 ms | 23.5 ms "measured" (issue #7) |
| idle frame period (timer) | not CPU-clocked | 12.044-12.048 ms measured (12 units) | 12.07 ms |

`0xd516` runs from ROM like the calibrated loop, so its unit (9.6 µs) holds even if the ROM has wait states, as long
as both loops suffer them alike **[I]**. The host-ack figure does not fit: either the 23.5 ms INT-high excess of issue
#7 is not this loop timing out, or the flash runs with wait states (factor about 1.5) **[U]**. The idle frame
period does not change after mode 1, so the timer is not clocked by whatever the `0x40000000` sequence changes. The
clock is measured in mode 1 only; whether mode 0 runs at the same clock is open (caveat of 6.7).

### 12.4 Deviations from the plan

- The pause criterion fired once, on the post-reset INT pulse in 30 (a `watch` after a `reset`, in scope by D3).
  `watch 20 10` (33) was clean, and the pulse is explained by the code (12.2); the plan's pause criterion should
  exempt the first 0.5 s after a reset.
- Run 72 was repeated as 73 because of the INT rise about 3-4 ms after `D1 09`, which the D2 rule ("no INT edge
  after `K`") counts against the run. Both runs agree; the rise is the first mode-0 frame raising INT (12.1), so the
  rule was too strict. `D1 09`'s guard refused in neither run.
- G-I2C-4 was not measured (dropped in section 1). G-SIG-7 and the finger parts of G-TIME-3 and G-TIME-7 were out
  of scope.
- Probe count: 68 `boot-probe` runs (3 poll, 29 sweep, 30 edges, 3 no-reset, 3 wdt) and 3 `boot-checksum`; boot mode
  was entered 41 times (35 in 6.2, 3 in 6.9, 3 by `boot-checksum`).

### 12.5 Still open

- Whether mode 0 runs at 24 MHz (a finger capture of the palm INT pulse, `0xd516(100)` = 0.96 ms predicted, or of
  the ack-wait timeout without acknowledge, 15.5 ms predicted at zero wait states) and whether flash has wait
  states (G-TIME-3).
- The watchdog's exact timeout in timer periods and its mechanism (G-TIME-4: datasheet).
- What the boot loader code at `0x1E00` reads through (`[r2]`, `[r2 + 8]`) and the rest of the boot loader (G-BOOT-1;
  needs a flash).
- G-TIME-7 and G-SIG-7 with a finger; G-I2C-4 (needs the 170 image).

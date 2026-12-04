# Over-the-air updates

Design of phase 6 "Updates" of the [project plan](plan/plan.md): the panel updates itself from Home Assistant, safely and for years. Status: design approved by Jakub on 2026-12-01, not implemented. Nothing in this document has been written to a panel yet.

The design was reviewed before approval by independent reviewers on Fable 5.2: two rounds by an embedded Linux reviewer, then four rounds by an embedded Linux expert and a Home Assistant / ESPHome expert, who also cross-checked each other's findings, until neither had findings left. The migration was then reworked for a development panel without USB or BOOT access and reviewed by both experts again, in two rounds plus a final check, until neither had findings left.

## Decisions (2026-12-01)

| Question | Decision |
|---|---|
| Boot chain | the installed loader stays unchanged; `cache` holds a copy of the active slot's boot image ([boot chain](#boot-chain)) |
| Slots | A = `stback`, B = `system` (1 GiB each); the Chromium root of PR #18 moves; Android can no longer be started |
| A/B state | `metadata` partition; nothing new is written to `misc` |
| Update tool | RAUC with a custom bootloader backend |
| Trial | `dw_wdt` started at driver probe, then a trial on the real boot path; no kexec pre-trial |
| Release signing key | passphrase-protected key on the Mac; no release key on GitHub |
| Versions | `YYYY.MM.N`, betas `YYYY.MM.NbN`, development builds `YYYY.MM.N.devN`; channels Stable, Beta, Dev |
| Bluetooth firmware in CI images | stored on the panel from its own `vendor` partition, which is therefore not reused |
| SSH in production images | off; enabled only after a confirmation tap on the panel |
| Migration of the development panel | without USB or BOOT access: no step may leave the panel where only Loader mode helps; today's golden stays in `backup` during the migration; Jakub can cut the panel's power with the breaker ([migration](#migration-of-the-development-panel)) |

## Constraints and facts

- The vendor U-Boot boots `recovery` (BCB `boot-recovery` in `misc`). `recovery` holds our **loader**: kernel, initramfs and the vendor DTB in RSCE block 13. The vendor U-Boot hangs on a mainline DTB, and with the BCB set it reads the DTB from `recovery` before it checks the BOOT key ([incident 2026-11-11](incident-2026-11-11-recovery-boot.md)). MaskROM is not reachable on the 86 board. **This design writes neither the partition table, `uboot`, `trust`, `recovery`, nor anything new into `misc`.** `boot`, `kernel` and `resource` stay untouched too: U-Boot uses them when the BCB is cleared.
- **The installed loader is commit `402160a` (2026-11-26).** Read back from `recovery` on 2026-12-01, its `/init` is byte-identical to `402160a:initramfs/init`, and its loader stage is identical to the current one. It lacks the later `CRU_GLB_RST_CON` fix ([thermal protection](wallview-os.md#thermal-protection)). This is the frozen loader interface every A/B image has to satisfy:
  - it increments `WALLVIEW-TRIES` in `misc` sector 2046 on every run, with a buffered `dd` that rewrites the whole 4 KiB block (sectors 2040–2047);
  - tries 1–2: `cache` offset 0, then `backup`; tries ≥ 3: `backup`, then `cache`;
  - "loadable" means the `ANDROID!` magic and page size 2048 (both in sector 0) and a successful `kexec -c -l`; kernel and ramdisk are not checksummed;
  - the kernel command line is header bytes 64–575 verbatim (command line bytes 0–447 lie in sector 0) plus ` wallview.slot=primary|golden`;
  - the DTB is `boot/wallview.dtb` from the gzip newc ramdisk, else the loader's own;
  - if nothing is loadable, it clears the BCB and reboots into Android;
  - it runs on the vendor DTB without a watchdog. `dw_wdt` adopts a running watchdog but never starts one, so a slot kernel is covered only once its initramfs starts the watchdog daemon.
- Today `cache` (384 MiB) holds the boot image at 0–64 MiB, the EROFS at 64–320 MiB and `/data` at 320–384 MiB; `backup` (112 MiB) holds golden, a rescue initramfs ([bring-up guide](bring-up-guide.md#autoboot-slots-and-fallbacks)). `S95wallview-health` and the rescue path of the initramfs reset the counter for `wallview.slot=primary`.
- Development panel, read only on 2026-12-01: 2 GB RAM, 1.18 GB available while the kiosk runs; `/data` 55 MiB with 8 MiB used; kernel with `SQUASHFS=y`, `BLK_DEV_LOOP=y`, `BLK_DEV_NBD=m`, `BLK_DEV_DM=m` and no modules installed; no `rauc`, `openssl` or `curl` on the rootfs; Wi-Fi and SSH key built into the rootfs (`DEV_FILES=1`), none in `/data/wallview`.
- Partitions free since Android may be deleted (approved 2026-11-27): `system` 1536 MiB (Chromium root of PR #18), `stback` 1024 MiB, `vendor` 384 MiB (vendor Bluetooth firmware), `oem` 256 MiB, `userdata` 3558 MiB (Chromium profile of PR #18), `metadata` 16 MiB.
- Sizes today: boot image 41 MB, EROFS 177 MiB. The `rtl8723ds` Bluetooth firmware is not in linux-firmware, which has only `rtl8723d_fw.bin`.

## Boot chain

| Partition | Role |
|---|---|
| `recovery` | loader `402160a`, never written |
| `cache` 0–64 MiB | boot copy: the active slot's boot image with `rauc.slot=A` or `rauc.slot=B` prepended to its command line |
| `cache` 64–320 MiB | legacy rootfs, kept as the way back during migration, unused afterwards |
| `cache` 320–384 MiB | `/data`, unchanged (moving it to `userdata` is a separate issue) |
| `stback` | slot A: boot image at 0, EROFS at 64 MiB (rootfs up to 960 MiB) |
| `system` | slot B, same layout, first 1024 MiB |
| `backup` | golden: rescue system and boot copy repair |
| `metadata` | A/B state record, two copies in different 4 KiB blocks, written by nothing else |

`cache` cannot be a slot itself: the loader always starts `cache` offset 0, so slot A's kernel would decide for slot B, and a bad kernel in A would take B down with it.

### Slot choice

`set-primary` puts `rauc.slot=X ` at the start of the boot copy's command line, inside sector 0, so the choice of slot is atomic with the header. The loader passes it on verbatim. The slot initramfs mounts the EROFS of the slot named there, whatever the state record says, and RAUC reads `rauc.slot=` natively, also with `bootloader=custom`. A valid boot copy's `rauc.slot=` is authoritative over the state record.

### `set-primary X`

RAUC calls it after it has written slot X. It runs in the running, known-good slot Y; the slot under test never writes the boot copy.

1. Verify X and golden, and refuse otherwise. The state record holds, per slot and for golden, the boot image length and SHA-256, written when that slot or golden was written. For X, the pre-install handler records the signed manifest's image SHA-256 and size for the backend (RAUC passes the backend only its arguments); `set-primary` verifies the written slot against them and derives the boot image length and SHA-256 it stores. Golden is verified against its stored references. Both are also checked by recomputing the SHA-1 `id` in the boot image header.
2. State record: X `trial`, copy pending, repair counter and retry flag cleared.
3. If X's boot image equals the current boot copy's (a rootfs-only release): one overwrite of sector 0 with `O_DIRECT|O_DSYNC`, which is an eMMC reliable write where the card supports it; sector 0 is not zeroed first.
4. Otherwise: zero sector 0 (`O_DIRECT|O_DSYNC`), write sectors 1…n and fsync, read back with `O_DIRECT`, recompute the `id` and compare all pages except the patched command line, then write sector 0 (`O_DIRECT|O_DSYNC`) and read it back. Hard limit 64 MiB; it refuses any write that overlaps the byte range of a loop device backing `/` or `/data` (during the migration the legacy `/` is a loop at `cache` 64 MiB, and `/data` one at 320 MiB, so the boot area 0–64 MiB stays writable).
5. State: copy done. Tries 0 as the last write.

The agent then reboots; until it does, Y refuses another install. A slot that boots and finds another slot still "copy pending" marks it bad (copy interrupted) and reports the interrupted update ("Last update" = failed with a detail, no hold).

### Watchdog on the real boot path

Slot kernels built from this tree carry a small patch that starts `dw_wdt` at probe when the command line has `dw_wdt.start_at_boot=1` (patch `0009`; a command line parameter rather than a device tree property, so the DTS stays as it is and a test boot can turn it off); golden gets it when it is rebuilt (M6), and a loader rebuilt from this tree would carry the parameter but stay inert with the vendor DTB, which has no watchdog node. With `watchdog.open_timeout=60`, a hang after the probe resets by itself: a dead kernel after at most 21 s, an initramfs that never opens the watchdog about 60 s after the probe (the core stops feeding at the open deadline; it does not add the hardware timeout). `watchdog.handle_boot_enabled=0` together with `start_at_boot=1` would reset within about 21 s, so the slot command line must not set it. Two such resets reach golden without anyone cutting power. What remains is a hang before the driver probes, in the first second or so; the way back is cutting power twice. Release gate: every changed boot image first runs through the real loader path on the development panel.

### Counter writers

A/B images contain no `S95wallview-health` reset and no `write_tries` in the initramfs. Tries 0 is written only by:
- mark-good;
- `set-primary`;
- golden;
- the userspace-up reset of a slot that is already good, after reading a CRC-valid "this slot is good" record; it is one call that writes tries 0 and clears the retry flag and the repair counter;
- the record repair ([state record unreadable](#state-record-unreadable)).

No slot resets the counter before 60 s of uptime (golden and `set-primary` write tries 0 on their own schedule), so the [breaker procedure](#breaker-procedure) reaches golden from any state. CI fails if `wallview-boot reset` or `WALLVIEW-TRIES` appears in an init script of a slot image. In A/B images every write of the counter and of the state record goes through one static C tool (`O_DIRECT|O_DSYNC`, one sector, CRC); no `dd` writer remains besides the frozen loader. The tool writes exactly `WALLVIEW-TRIES=<n>` padded with NUL bytes, the only form the loader's `read_tries` accepts.

Every raw write of the A/B tooling first checks the target's `PARTNAME` and sector count against a built-in table: `recovery`, `uboot`, `trust` and `misc` (except the counter sector 2046) are refused, and `backup` is written only by the golden write. `--dry-run` prints device, offset and length without writing; every write of the migration is run that way first and the output goes into its review.

### Guard

A small static program, like `wallview-splash`, replaces the busybox watchdog daemon on every boot, so the feeder that runs during an update is the one that runs every day.
- It starts before the rootfs mount attempt. A failed mount on an A/B slot reboots at once.
- It enters trial mode only on a CRC-valid record saying that the slot named in `rauc.slot=` is on trial; otherwise it is a plain feeder and never reboots.
- In trial mode it feeds the watchdog until the deadline (10 min of uptime) unless the slot has been marked good, then calls `sync` and `reboot(2)` and stops feeding.
- It opens `metadata` before `switch_root` and keeps the descriptor. Mark-good signals it (`SIGUSR1`), and it confirms by re-reading the record.
- It ignores `SIGTERM` (busybox init sends it at shutdown), never writes the magic close character, and runs with `oom_score_adj` −1000. If it dies, the hardware resets. A magic close on `dw_wdt` without a reset line makes the kernel feed the watchdog forever, which is why `SIGTERM` to busybox `watchdog` must never be used; SIGTERM against SIGKILL is tested explicitly before the guard is used.
- With `wallview.test=1` on the command line (kexec tests from a running system) the A/B tooling is read only: nothing writes the counter, the state record or the boot copy, and golden only reports the decision it would take and verifies its source slot. The guard reboots after 15 minutes unless it receives `SIGUSR2` ("stay"), so a test system that is alive but unreachable returns to the installed one by itself. (After `switch_root` the guard still sees the initramfs as its root and cannot see files of the new system, so the signal replaces a file in `/run`.) The agent refuses install, "Previous version" and radio updates ("Last update" = refused, detail "test mode"), reports `latest_version = current_version`, and writes no hold or result and sends no result event.

**Implementation.** The guard is `wallview-state` started as `/bin/wallview-guard`, a symlink in the initramfs: the program picks its mode from the name, so the process is called `wallview-guard` and shares the record code with the tool. `init` starts it in the background right after mounting devtmpfs, instead of `watchdog -T 30 -t 5` (step 4c). Once running, it never executes another program; after `switch_root` it keeps running from the freed initramfs, as the watchdog daemon and the splash do today.

- **Start:** sets `oom_score_adj` to −1000; ignores every signal except `SIGKILL`, `SIGSTOP`, `SIGUSR1`, `SIGUSR2`, the synchronous faults (`SIGSEGV`, `SIGBUS`, `SIGILL`, `SIGFPE`, `SIGABRT`, `SIGTRAP`, `SIGSYS`), `SIGCONT` and `SIGCHLD`, so `SIGTERM`, `SIGINT`, `SIGHUP` and `SIGPIPE` among them; calls `setsid`; points stdio at `/dev/null`; keeps `/dev/kmsg` open for its log lines; locks its memory with `mlockall(MCL_CURRENT | MCL_FUTURE)` (a failure is logged, not fatal). If the `/dev/kmsg` or the watchdog descriptor lands on 0–2, it is moved above 2 with `fcntl(fd, F_DUPFD_CLOEXEC, 3)` and the low one is closed.
- **Feeding first:** it opens `/dev/watchdog` before anything else, retrying every second for 30 s when the node is missing or busy (a deferred probe, or a second guard started by mistake), then logs and exits; the bound keeps a stray guard from taking the device over after `wallview-boot reboot` killed the first one. It sets the timeout to 20 s with `WDIOC_SETTIMEOUT`, within the hardware maximum of about 21 s so the core does not bridge it, logs the timeout the call returns, that is the one the kernel actually set (`feeding /dev/watchdog, timeout <n> s, ...`), and pings with `WDIOC_KEEPALIVE` every 5 s. After the last ping, or a kill (the close pings once), the hardware resets about 21 s later. It never writes to the device, so it can never send the magic close character.
- **Never exits once feeding:** no error after the watchdog is open ends the process. Partition discovery and record reads report failure to the guard instead of exiting as the tool's commands do. It looks for `metadata` every second for up to 60 s while pinging (the eMMC partitions may appear after the guard starts); if it cannot find or read it, it is a plain feeder. Storage I/O (the metadata search and the 30 s re-reads) runs on the pinging thread; an eMMC stall longer than about 15 s starves the watchdog and resets, which fails towards rollback.
- **`wallview.deadman=1`** on the command line (kexec tests): it does not open the watchdog at all and exits, so the kernel pings only until `watchdog.open_timeout` and the hardware then resets. This replaces the test-only `init` of the earlier kexec tests. It does nothing on a kernel whose watchdog is not running (no `dw_wdt.start_at_boot=1` and not a kexec from a fed system). Neither `wallview.deadman=1` nor `wallview.test=1` may ever be in a boot image header: the loader interface test in CI refuses both.
- **Mode:** booted slot from `rauc.slot=` on `/proc/cmdline`. It opens `metadata` read only with the tool's partition checks and keeps the descriptor. It enters trial mode only when a valid record names the booted slot as trial; otherwise it is a plain feeder for good and reads nothing again.
- **Trial:** deadline 600 s of `CLOCK_BOOTTIME`. It re-reads the record (`O_DIRECT`, through the kept descriptor) on `SIGUSR1` and every 30 s. When the booted slot is good it logs that and becomes a plain feeder. A failed read keeps the trial. At the deadline it re-reads once more (a `SIGUSR1` may have been lost in the last 30 s), then logs, stops pinging, calls `sync()` and `reboot(RB_AUTOBOOT)`. If `sync()` blocks or `reboot()` returns, the hardware resets about 21 s after the last ping; that is intended.
- **`wallview.test=1`:** deadline 900 s whatever the record says; `SIGUSR2` cancels it.
- **Mode report:** when the guard leaves the search (at once without `rauc.slot=` or with `wallview.test=1`), it writes one word, `feeder`, `trial` or `test`, and a newline to `/run/wallview-guard.mode` in its own root, the initramfs, where `init` still sees it before `switch_root`. Before it exits without feeding, it writes `deadman` (`wallview.deadman=1`) or `no-watchdog` (after the 30 s of open retries, or at once on any other open error), so `init` stops waiting at once. It writes a temporary file and renames it, so the file is never seen half written. The file records the guard's decision at start and is written once; it is not the current mode: after mark-good it still says `trial`. `init` never switches root on an A/B slot before the guard has written its mode; the wait is bounded by about 90 s (the guard's 30 s of watchdog open retries plus its 60 s search). On an A/B slot, init reboots when the mode is `no-watchdog` and `wallview-state is-trial` succeeds; a good slot continues and logs it. Mark-good requires a running `wallview-guard`.
- **Coordination with the health supervisor (PR #51, merged), done in step 4c:**
  - `arm_watchdog` in `wallview-boot` and the supervisor's deadman kill the process named `watchdog` with `SIGKILL` before a reboot, so that a hang during shutdown resets. They must kill `wallview-guard` the same way, and keep killing `watchdog`: the legacy slot and today's golden run the busybox daemon until the migration.
  - In A/B images the supervisor's counter writes go through the state tool: `wallview-boot confirm` becomes `wallview-state userspace-up` (which refuses on a trial slot), and `reboot --reset-tries` is dropped, so mark-good stays the only counter reset on a trial.
  - Its `WALLVIEW-HEALTH` and `WALLVIEW-PROVEN` sectors (2045, 2044 of `misc`, in the counter's 4 KiB block) move to `/data` or into the state record in A/B images.
  - `S02wallview-health` also starts on a trial (`wallview.slot=primary` is set there too); its 900 s floor for reboots stays, so it never reboots inside the 600 s trial.
  - The health service sends `SIGUSR1` to `wallview-guard` after `wallview-state mark-good`.
  - `init` never switches root on an A/B slot before the guard has written its mode to `/run/wallview-guard.mode`; the wait is bounded by about 90 s (the guard's 30 s of watchdog open retries plus its 60 s search) (see the mode report above). On an A/B slot, init reboots when the mode is `no-watchdog` and `wallview-state is-trial` succeeds; a good slot continues and logs it. Mark-good requires a running `wallview-guard`.
- **Tests:** a test build (`-DWALLVIEW_GUARD_TEST`, used only by `tools/test-guard.sh`) replaces the watchdog device with a log of pings and `reboot(2)` with an exit status. The production binary has no hooks. Deadlines are tested in a time namespace with a boot-time offset. Cases:
  - plain feeder: legacy, no record, invalid record, a good slot;
  - pings every 5 s, never a write to the device;
  - trial deadline and reboot;
  - `SIGUSR1` after mark-good, a lost signal caught by the 30 s re-read, a failed re-read keeping the trial;
  - `SIGTERM` ignored; `SIGKILL` stopping the pings;
  - test mode with and without `SIGUSR2`;
  - `wallview.deadman=1` never opening the device;
  - a missing `/dev/watchdog`, one that appears after 5 s, and a busy one;
  - `metadata` appearing late, a wrong partition table, an unreadable `metadata`: it keeps pinging as a plain feeder in all three.

**Implementation decisions** where the specification left a choice (2026-12-02):
- The mode is picked by the base name of `argv[0]`; the guard ignores its arguments. At start it first installs its signal handling, then calls `setsid` (a failure is ignored), points stdio at `/dev/null`, opens `/dev/kmsg`, calls `mlockall` and sets `oom_score_adj` (failures of the last two are logged, not fatal). Signals the C library reserves for itself cannot be ignored and are left alone. Every log line is one write of `<14>wallview-guard: <text>` (`user.info`, as [logging](logging.md) asks of our tools). The guard writes no `wallview-reboot:` or `wallview-boot:` line yet, though [logging](logging.md) asks the OTA guard for both.
- It reads `/proc/cmdline` before it opens the watchdog, because `wallview.deadman=1` decides whether it opens it at all; a command line it cannot read counts as empty.
- `ENOENT`, `ENODEV` and `ENXIO` count as a missing node and `EBUSY` as busy; those are retried every second, the last attempt at 30 s. Any other open error is logged and the guard exits at once. Giving up exits with 1, `wallview.deadman=1` with 0. A failing `WDIOC_SETTIMEOUT` is logged and the guard feeds anyway; the log line shows the timeout the driver reports. A failing keepalive is logged when it starts failing and when it works again.
- Without `rauc.slot=` (the legacy system, today's golden) it is a plain feeder at once, and with `wallview.test=1` it starts the 900 s deadline at once; neither looks for `metadata`.
- Every search attempt runs the tool's whole discovery (all six partitions, their starts and sizes, one disk), opens `metadata` `O_RDONLY|O_DIRECT`, checks it with `fstat` and `BLKGETSIZE64` and reads both record copies. Any failure, also a wrong partition table or a read error on both copies, is retried until 60 s; then the guard logs the last reason and is a plain feeder. An attempt that reads at least one copy decides: trial if a valid record names the booted slot `trial`, otherwise a plain feeder, which closes the descriptor. `metadata` that appears after the search has ended is never looked at.
- The trial deadline is 600 s of uptime, also when the trial was found late. The periodic re-read runs 30 s after the decision and every 30 s after that. Only a valid record naming the booted slot `good` ends the trial; a read error on both copies, no valid record or any other status keeps it. Every result is logged, except a periodic re-read that still finds the slot on trial.
- `SIGUSR1` outside a trial and `SIGUSR2` outside test mode are ignored. Both only set a flag. They stay blocked except while the guard waits in `ppoll`, which unblocks them atomically, so a signal that arrives between a check and the wait is not missed. The wait's timeout is computed from `CLOCK_BOOTTIME`, the clock of every deadline.
- After the reboot decision there is no further ping. The watchdog descriptor stays open, because closing it would ping once; if `reboot()` returns, the guard logs that and waits in `pause()`.
- After `switch_root` the guard no longer sees the initramfs's `/sys` and `/dev`, so a search still running then could not succeed; this is why `init` waits for the mode report.
- The mode file is written once, at the decision; a later mark-good or `SIGUSR2` does not change it. If writing it fails, the guard logs that and keeps feeding. The open retries can add up to 30 s before the search starts, so the mode can come up to about 90 s after the guard starts; the wait in `init` (step 4c) has to allow for that.
- The test build reads two environment variables and exits with 2 without them: `WALLVIEW_GUARD_TEST_WATCHDOG` names a file that stands in for the device (open fails with `ENOENT` while it is missing; an `flock` held by another opener gives `EBUSY`, as the single-open `/dev/watchdog` does), and `WALLVIEW_GUARD_TEST_PINGS` names the log that receives `open`, `settimeout <n>`, `keepalive` and `reboot` lines with their `CLOCK_BOOTTIME` time. `reboot(2)` becomes exit status 100.

`tools/test-guard.sh` implements the test list in the build VM and in CI (`.github/workflows/state-tool.yml`, after `tools/test-state.sh`). Run it from the Mac with `limactl shell wallview -- bash <repo>/tools/test-guard.sh` (about 5 minutes, long cases run in parallel). Like `tools/test-state.sh`, it needs sudo, `dmsetup` and the six partition names free, and it cleans up after itself. Each guard runs in its own mount namespace, with `/proc/cmdline` and `/dev/kmsg` bind-mounted from files, and in a time namespace whose boot-time offset puts a deadline a few seconds ahead (591 s of uptime for a 600 s deadline). The test disk holds the six partitions of the target table. It is attached through a device-mapper linear device and, above that, a direct-I/O loop device with partition scanning, so that loading an `error` table over the `metadata` range makes the guard's reads fail with `EIO` (unreadable `metadata`, a failed re-read). The records are written with the production tool. How the cases are set up:
- the wrong partition table is a disk with `misc` 8 sectors off;
- "`metadata` appearing late" is tested both ways: found 5 s after the guard starts (the loop device is attached then; it enters the trial), and appearing after the 60 s search has ended (it stays a plain feeder);
- a missing watchdog is a missing file, a late one is created after 5 s, and a busy one is held by a second guard;
- each guard gets its own directory bind-mounted over `/run`. The test checks the word in the mode file for every mode (also `deadman`, and `no-watchdog` after a missing or busy watchdog and after another open error, a directory in place of the device), and that there is no mode file before the decision: while the watchdog is missing, during the 60 s search with a wrong partition table or unreadable `metadata`, and before late `metadata` appears;
- descriptors moved above 2 are checked with a guard started with stdio closed and a socket bind-mounted over `/dev/null`, so that `/dev/null` cannot be opened.

The test build replaces the device calls. "Never a write to the device" and the real `WDIOC_SETTIMEOUT`/`WDIOC_KEEPALIVE` path are therefore checked by code inspection, not by the test: the production code calls only `open` and those two `ioctl`s on the watchdog descriptor. The test only checks that the file standing in for the device stays empty. On the panel, the kexec tests of the migration check the real path (M3 and the M6 golden test).

Beyond the list the test covers `SIGUSR1` during a trial without mark-good, the re-read at the deadline catching a `SIGUSR1` lost in the last 30 s, a bad slot, `oom_score_adj`, locked memory, the guard's own session, stdio, its process name, the order open, timeout, ping, and further ignored signals (`SIGINT`, `SIGHUP`, `SIGPIPE`, `SIGQUIT`, `SIGALRM`, the stop signals `SIGTSTP`, `SIGTTIN` and `SIGTTOU`, and real-time signals). It also checks with `nm` that the test build contains no `reboot(2)` and that the production build contains no guard test hooks.

### `init` on a slot (step 4c)

The slot initramfs `init` (not the frozen loader) decides between the legacy layout and an A/B slot by `rauc.slot=` on the kernel command line and, for an adopted legacy image, by the state record. The A/B decisions live in `/lib/wallview/ab.sh` (`initramfs/ab.sh`), a file of shell functions that `init` sources and the tests can call one by one.

**Legacy path** (no `rauc.slot=`: the legacy primary in `cache`, today's golden, and installs of `main` into the legacy layout until the migration): everything stays as it is today, including the BusyBox `watchdog -T 30 -t 5` daemon started right after devtmpfs and the rescue path's counter reset. The guard is not started there, because the merged health supervisor arms its reboot by killing the process named `watchdog` (`arm_watchdog` in `wallview-boot`, and its deadman); with the guard holding the device, that arming would silently fail. The legacy path switches to the guard once both kill `wallview-guard` as well (the coordination list in "Guard").

Before `main` with this change is installed into the legacy primary, its boot image is started once with `kexec-panel.sh` on the legacy path (step 1 of the update procedure in the [bring-up guide](bring-up-guide.md#autoboot-slots-and-fallbacks)).

**A/B path** (`rauc.slot=A` or `rauc.slot=B`):
1. **Guard:** right after devtmpfs, and only when the device tree model is the panel's, `init` starts `/bin/wallview-guard` in the background. If the binary is missing, the start counts as failed (below); the BusyBox daemon is not a fallback here, because no mode file would ever appear.
2. **Partitions:** the partition wait loop also waits for the slot partition (`stback` for A, `system` for B, by `PARTNAME`) and `metadata`, with the same bound as today. Any other value of `rauc.slot=` counts as a failed start.
3. **Adopted legacy image:** `wallview-state status` (no lock) is read. When a valid record shows slot X without a version and `cache` holds an EROFS at 64 MiB, the slot holds an adopted legacy image (migration M2–M5): `init` logs that, runs the mode wait and the reboot rule of step 5, and then takes the legacy path with `cache` at 64 MiB (`reconcile` is skipped there on purpose: `mark-good` applies the same rule). Otherwise (an invalid record, a slot with a version, or no rootfs in `cache`) the A/B path continues; during the migration a legacy image as B then fails its start, because `system` holds no EROFS. At the end of the migration the legacy rootfs in `cache` is invalidated, so a slot that has lost its version (for example through a `repair-record` without one) still boots on the A/B path. The health service always passes the version to `repair-record`.
4. **`wallview-state reconcile`** runs once (a forced dry run under `wallview.test=1`). A failure is logged and the boot continues.
5. **Mode wait:** `init` polls `/run/wallview-guard.mode` every 0.1 s, for at most 95 s (the guard's 30 s of watchdog retries plus its 60 s search, plus a margin). Then one rule: if `wallview-state is-trial` succeeds and the mode is not `trial`, `test` or `deadman` (so `feeder`, `no-watchdog`, or no file), `init` logs and runs `reboot -f`. A trial never runs without its deadline. Otherwise the boot continues.
6. **Rootfs:** the EROFS at 64 MiB of the slot partition, checked and mounted read only as today. If the magic is missing, the mount fails or `/sbin/init` is not there, `init` saves a log to `misc` and runs `reboot -f` at once: it counts as a failed start. With `wallview.rescue=1` it stays in the rescue system instead, as today; on a trial slot the guard still reboots at 600 s (900 s with `wallview.test=1` unless it gets `SIGUSR2`).
7. Firmware copy, splash and `switch_root` are as today.
8. **No counter write in the initramfs:** the rescue path's reset 60 s after Wi-Fi is skipped when `rauc.slot=` is present.

**Failed start** means: log to `misc`, `reboot -f`. The loader has already counted the start, so two failures reach golden.

**CI:** the loader interface test also asserts that the slot's DTB has the model `Sonoff NSPanel Pro`, because both the loader/slot stage decision and the guard start depend on that exact string.

**Tests.** `tools/test-init-ab.sh` runs in the build VM and in CI. It calls the functions of `initramfs/ab.sh` in a mount namespace with stubbed `reboot` and `switch_root` and with loop devices carrying the panel's partition names. Cases:
- the slot partition chosen for A, B and an invalid value;
- the partition wait including the slot and `metadata`;
- a missing guard binary;
- the adopted legacy image as B (valid record, no version), an A/B slot with a version, an invalid record;
- the legacy path with `rauc.slot=` and no rootfs in `cache`;
- every outcome of the mode wait and the single reboot rule, including the 95 s timeout (in a time namespace);
- the reboot on a missing magic, a failed mount and a missing `/sbin/init`;
- `wallview.rescue=1` staying in rescue;
- the legacy path untouched without `rauc.slot=`, with the BusyBox daemon;
- no counter write anywhere on the A/B path;
- `reconcile` forced to a dry run under `wallview.test=1`.

**Implementation decisions** where the specification left a choice (2026-12-02):
- `ab.sh` sets its paths (`/proc/cmdline`, the device tree model, `/proc/uptime`, `/run`, `/dev`, `/newroot`, `/dev/kmsg`, the guard and the state tool) as plain assignments and does not read them from the environment, because the kernel passes unknown command line parameters to `init` as environment variables. The tests assign other paths after sourcing it and replace commands with shell functions.
- `init` reads the command line and starts the feeder where the BusyBox daemon starts today, right after the console redirection: `start_watchdog` without `rauc.slot=`, otherwise the guard. The guard starts for any `rauc.slot=` value, also an invalid one. An invalid value and a missing guard binary are only recorded there; they become a failed start once the partition wait has found `misc` for the log. `wallview.rescue=1` does not change that; it only applies to the rootfs step.
- `rauc.slot=` is read like `wallview-state` reads it: the first token that starts with it counts, and only `A` and `B` are valid (an empty value is invalid). `wallview.test=1` is an exact token, as in the tool; `wallview.rescue=1` is matched as `init` matches it today (`grep -w`).
- The partition wait is today's loop, moved into the function `wait_partitions` with one more condition, `ab_partitions_found`, which is always true on the legacy path; the bound stays 60 × 0.5 s. When the bound runs out the boot continues as today, and a missing slot partition becomes a failed start at the rootfs step.
- The adopted legacy image is recognised for the booted slot in any status. Its rootfs step is the legacy `switch_to_rootfs` (with `wallview.slot=primary`); a failed mount there falls into the rescue system as on the legacy path, not into a failed start. That is acceptable because the magic in `cache` was already checked, the rescue system is reachable over SSH on development images, the counter is not reset there with `rauc.slot=` present, so power cycles still reach golden, and a trial's guard deadline still applies. The counter reset stays skipped, because `rauc.slot=` is present.
- `reconcile` gets `--dry-run` from `init` under `wallview.test=1`, in addition to the tool forcing it.
- The 95 s of the mode wait are counted from the guard's start, where its own 30 s and 60 s begin, so the polling never lasts more than 95 s. The time is read from `/proc/uptime`, and the mode is the first line of the file. The wait also stops after 1000 polls of 0.1 s, whatever `/proc/uptime` says. Whether a guard was started is a flag of its own, set when it is started, not the time stamp. If no guard was started (the device tree is not the panel's), `init` does not wait and the mode counts as no file.
- The reboot rule logs the mode. On a slot that is not on trial, a mode of `no-watchdog` or no file is logged with the note that the boot continues.
- Every reboot of the A/B path (the reboot rule and every failed start: an invalid `rauc.slot=`, a missing guard, a rootfs that cannot be used) goes through one helper, `ab_reboot`, which never returns. It logs the reason, kills the guard with `SIGKILL` by the PID kept at its start (so the hardware resets about 21 s after the last ping even if the reboot hangs), saves the `failed-start` log, runs `reboot -f`, then `echo b > /proc/sysrq-trigger`, and then waits forever.
- On the A/B path the rootfs is the slot named by `rauc.slot=`, whatever `wallview.slot=` says. With `wallview.rescue=1` no mount is attempted, as today. `ab_reboot` saves `save_log basic failed-start` into log slot 3 of `misc` (slot 1 is overwritten by the loader at the next start); the reason is a `wallview-init:` line in the kernel log, which the saved log contains.
- `init` logs to `/dev/kmsg` with `<14>wallview-init: `. Output of the state tool in a log line is cut to 400 bytes, so a long message still fits one kernel log record.
- The second half of `switch_to_rootfs` (the `switch-root` log, splash, firmware copy, mount moves, `switch_root`) is the function `enter_rootfs`, shared by both paths and unchanged.
- The loader interface test reads the model with `fdtget` (package `device-tree-compiler`, already installed in the boot image workflow). It also lists the ramdisk with `cpio -t` and refuses an image without `init`, `lib/wallview/ab.sh`, `bin/busybox`, `bin/wallview-state` or `bin/wallview-guard`. It checks that the ramdisk's BusyBox (the host's, if the ramdisk's cannot run where the test runs) has every applet `ab.sh` uses (`awk`, `cut`, `dd`, `grep`, `head`, `kill`, `losetup`, `mkdir`, `mount`, `od`, `reboot`, `sed`, `sleep`, `tr`, `umount`). The state tool workflow checks `initramfs/init` and `initramfs/ab.sh` with `busybox sh -n`.
- `timeout` around the state tool calls was left out (optional in the review): `status` and `is-trial` take no lock, a `reconcile` that waits for the lock gives up after 120 s by itself, and a hung eMMC stops the boot with or without it.

`tools/test-init-ab.sh` implements the test list in the build VM and in CI (`.github/workflows/state-tool.yml`, after the state tool and guard tests). Run it from the Mac with `limactl shell wallview -- bash <repo>/tools/test-init-ab.sh` (about a minute). It needs sudo and the six partition names free. Each case is a BusyBox `sh` process in its own mount namespace, with `/proc/cmdline` bind-mounted from a file. It sources `ab.sh` and the real `find_partition`, `wait_partitions` and `start_watchdog` taken from `initramfs/init`. Stubbed are `reboot`, `enter_rootfs` (which runs `switch_root`), the legacy `switch_to_rootfs`, `losetup`, `mount`, `umount`, `save_log` and the BusyBox `watchdog`. The guard is a script that writes the mode file after a delay, and the records are written with the production state tool. How the cases are set up:
- the pauses of the partition wait are stubbed and counted;
- an EROFS is only its magic at 64 MiB, because the VM has no `mkfs.erofs`; `mount` decides whether the mount fails or `/sbin/init` exists;
- the 95 s timeout runs in a time namespace: the guard is taken to have started at 100 s of uptime, and the case starts at 193 s;
- the legacy feeder case gets a tmpfs over `/dev` with a `watchdog` file;
- `reboot` is a stub that returns, and the helper's last step (the endless wait) is a stub that records `halt` and ends the case. A reboot case passes only if the log, `reboot -f`, the sysrq write and `halt` came in that order and nothing after the call ran (a marker line must not appear). The guard stub keeps its PID until it is killed, so the test checks that a reboot kills it and that a boot that continues leaves it running;
- the poll cap is checked with a clock that stands still and with no readable clock, with the cap set to 5 in the test;
- "no counter write" means two checks: the counter sector in `misc` is unchanged after all A/B cases, and the only counter writes in `init` are the loader stage's and the legacy rescue reset's.

`enter_rootfs` itself and a complete run of `init` are not part of the test.

On the panel the A/B path first runs in migration step M3. Before that, M2 can only start once the health supervisor kills `wallview-guard` too, and once that change is also in the legacy rootfs in `cache`: from M2 on, a boot of the adopted legacy image as slot B starts the guard (step 1 runs before the record can be read) and then the legacy rootfs with its supervisor.

### Mark-good

All trial times are kernel uptime (`CLOCK_BOOTTIME`), the clock the guard uses: probe from 6:00, decision at 9:00 at the latest, guard deadline 10:00. The health service starts independently of `S40wallview-network`, which can block for about 48 s when `wlan0` is slow to appear.

A trial is judged on what the image is responsible for:
- the rootfs is up, the agent has run for at least 60 s, the browser is up;
- the agent's API server passes a loopback self-test with the stored key (Noise handshake, hello, device info);
- if Wi-Fi is configured: an address and the gateway reachable.

A Home Assistant API connection marks the slot good early. If none has arrived, from 6:00 the panel probes Home Assistant itself. Only a response that is Home Assistant's own counts (`GET /manifest.json` returning the frontend manifest), sent to the address the API client connected from when the install was started (port from `_home-assistant._tcp`, else 8123), falling back to the dashboard URL host and port; certificates are not verified for an https address. Any other answer (a proxy's 502, an error page) or none counts as unreachable. On the first such response the agent re-announces its mDNS record. The trial fails only if Home Assistant has answered that way continuously for 90 s and no API connection has arrived by 9:00; otherwise the self-test decides at 9:00 at the latest. A panel without an API key or without Home Assistant never needs the connection. Mark-good is the only counter reset on a trial slot.

A slot that is already good resets the counter once userspace is up, not when Wi-Fi comes up (to be agreed with the reliability work), and golden is not sticky for good slots.

### Golden

Golden starts Wi-Fi and SSH first and runs any repair in parallel, as a child with a 5-minute timeout, so a stuck or failing repair still leaves the rescue system reachable. It always writes the state before the media (mark X bad, then copy), increments a repair counter before every repair, and recomputes the boot copy's `id` before any retry. At 3 repairs it goes to rescue with a message on the screen; the counter is cleared by mark-good, by the good slot's userspace-up reset or by `set-primary`. The state record keeps the reason a slot is bad: install interrupted, copy interrupted, or trial failed. Only "trial failed" gives "Last update" = rolled back and a hold; the others give failed without a hold.

| Situation | Golden |
|---|---|
| Rescue hold (`wallview-boot rescue`, tries ≥ 90) | rescue only, no repair (`install-panel.sh` keeps working) |
| No valid state record, unknown format version, or a boot copy without `rauc.slot=` (legacy) | rescue only, as today |
| Boot copy without magic, copy pending | mark X bad (copy interrupted), copy the previous good slot (none good: rescue with a message), tries 0, reboot |
| Boot copy without magic, nothing pending | copy the slot the state calls primary, tries 0, reboot |
| Boot copy names X, X on trial | mark X bad (trial failed), copy the previous good slot (none good: rescue with a message), tries 0, reboot |
| Boot copy names a bad slot | treat as trial failed: copy the previous good slot (none good: rescue with a message), tries 0, reboot |
| Boot copy names a good slot that failed twice | `id` mismatch: copy it again from its slot; else the first time retry it (tries 0, retry flag set; cleared by the good slot's userspace-up reset, mark-good or `set-primary`), the second time copy the other good slot, then rescue with a message |
| Source slot fails verification | try the other good slot, else rescue with a message |

The rescue screen is golden's own drawing; there is no browser in golden. The legacy boot image restored during migration carries `rauc.slot=B`, which the legacy init ignores.

### State record unreadable

The initramfs boots the slot named in `rauc.slot=`, and the guard stays a plain feeder. The backend reports the booted slot as primary and good and the other one as bad, so RAUC keeps working. The health service checks the local conditions only (rootfs up, agent running for at least 60 s, browser up, API loopback self-test; network and Home Assistant are checked only in a trial), without a deadline. On success it writes a fresh record (booted slot good with its boot image references, the other slot bad) and tries 0. Until then nothing resets the counter, so a broken slot still reaches golden. The agent reports "Last update" = unknown, and "Previous version" refuses with that reason.

### State record and `wallview-state`

One static C program, `wallview-state` (`initramfs/state/wallview-state.c`), owns the state record, the loader counter and the boot copy. The initramfs (`tools/build-recovery.sh`) and the rootfs (`board/wallview/post-build.sh`) both build it from that source. Everything else (the RAUC backend `wallview-ab`, the guard, the health service, golden, the agent) calls it and never writes these areas itself. Every command that writes holds an exclusive `flock` on the `metadata` device for its whole run, including the boot copy; a caller that does not get it within 120 s exits 1 (a `set-primary` hashes the slot and copies 41 MB under the lock). `status`, `get-primary`, `get-state` and `is-trial` take no lock: a read is consistent through the CRC and the sequence number. The lock is taken on the devtmpfs node `/dev/<DEVNAME>` of `metadata`; a `flock` belongs to an inode, so anything else that takes it must open that node (a `/dev/disk/by-partlabel` link resolves to it), never a node made elsewhere with `mknod`.

**Record.** 512 bytes, little-endian, two copies in `metadata` at byte 0 and byte 4096 (different 4 KiB blocks):

| Offset | Size | Field |
|---|---|---|
| 0 | 4 | magic `WVAB` |
| 4 | 2 | format, 1 |
| 6 | 2 | minor version, 0 |
| 8 | 4 | sequence number |
| 12 | 1 | primary slot: 0 none, 1 A, 2 B |
| 13 | 1 | flags: bit 0 manual mark-good, bit 1 retry, bit 2 copy pending, bit 3 switched by golden |
| 14 | 1 | repair counter |
| 15 | 1 | reserved |
| 16 | 104 | slot A |
| 120 | 104 | slot B |
| 224 | 36 | golden: boot image length (4), boot image SHA-256 (32) |
| 260 | 248 | reserved |
| 508 | 4 | CRC-32 (IEEE 802.3) of bytes 0–507 |

A slot is 104 bytes: status (1: 0 empty, 1 installing, 2 trial, 3 good, 4 bad), bad reason (1: 0 none, 1 install interrupted, 2 copy interrupted, 3 trial failed), reserved (2), version (24, NUL-padded), boot image length (4), boot image SHA-256 (32), expected image length (8), expected image SHA-256 (32). The expected image fields hold the signed manifest's values from the pre-install handler; the boot image fields are derived from the written slot by `set-primary`, or adopted by the admin commands.

- **Read:** both copies; a copy is valid with the magic, format 1 and a matching CRC. Any minor version is accepted; reserved bytes and unknown flag bits are ignored and kept unchanged when the record is rewritten, so a newer writer never makes an older reader (golden) see an invalid record. A different format is unknown. The valid copy with the newer sequence number wins, compared in serial arithmetic (`(int32_t)(a - b) > 0`), so 0 follows 0xFFFFFFFF. The copies are read separately; a copy that cannot be read counts as invalid.
- **Write:** the new record gets the winning sequence number plus one and goes to the other copy (the older or invalid one), never over the winning copy; `O_DIRECT|O_DSYNC`, one 512-byte write, then an `O_DIRECT` read back and compare.
- **Counter:** misc sector 2046, exactly `WALLVIEW-TRIES=<n>` padded with NUL bytes to 512, `O_DIRECT|O_DSYNC`, read back.
- **Booted slot:** `rauc.slot=` on `/proc/cmdline`, else none (the legacy system and today's golden).
- **Primary** is the slot the boot copy names or is about to name: `set-primary X` sets it to X together with copy pending (step 2). The previous good slot is the other slot with status good.

**Targets.** A built-in table of partitions by `PARTNAME`, start sector and size in sectors (`docs/phase0-findings.md`): `misc` 32768/8192, `backup` 335872/229376, `cache` 573440/786432, `system` 1359872/3145728, `metadata` 4505600/32768, `stback` 5883904/2097152. Each name must exist exactly once with that start and size, all six on the same disk, or the tool refuses to run; a block device that disappears while the tool lists them is skipped. After every open of a partition the tool checks with `fstat` that the descriptor is the discovered block device and with `BLKGETSIZE64` that its size is the table's, and refuses otherwise. It writes only: `metadata` bytes 0–8191; `misc` sector 2046; `cache` bytes 0–67108863; `backup` only through `write-golden`. Before any write it refuses if the target partition is mounted, has entries under `holders/`, or if the target range overlaps a loop device: every loop device in `/sys/block` that is configured (has `loop/backing_file`) is opened as `/dev/loopN`, checked to be that device, and queried with `LOOP_GET_STATUS64` (backing device number, offset, size limit with 0 meaning the end), converted to absolute disk sectors, so a loop on the whole disk is caught too. A configured loop without such a node means refuse; `ENXIO` means the loop was detached meanwhile and is skipped; a loop whose backing file is not a block device (`lo_rdevice` 0, such as a RAUC bundle on tmpfs or a test disk image) cannot overlap and is skipped; any other error means refuse. Slots `stback` and `system` are written by RAUC, never by the tool.

**Boot images.** Android boot image v0. The tool refuses a page size other than 2048, a kernel size of 0, a length above 64 MiB, a header `id` that does not match the content, and a command line that already contains `rauc.slot=`. Length = page size × (1 + pages of kernel + ramdisk + second); `id` = SHA-1 over kernel, its length (u32), ramdisk, its length, second, its length, as `tools/mkbootimg.py` computes it. The boot copy's command line is `rauc.slot=<X> ` followed by the slot's own command line; it must fit 511 bytes with `rauc.slot=` inside bytes 0–447. The sector-0-only path of `set-primary` is taken when the current content of `cache` equals the new boot copy everywhere except bytes 64–511 (the part of the command line field in sector 0); the field's last 64 bytes lie in sector 1, and if they differ (a release that changed only the end of a long command line), the full copy runs. SHA-1, SHA-256 and CRC-32 are implemented in the program and checked against published test vectors.

**Modes.** `--dry-run` (global) prints every planned write as partition, offset and length and writes nothing; `wallview.test=1` on the kernel command line forces it. `mark-good`, `userspace-up` and `repair-record` refuse before 60 s of `CLOCK_BOOTTIME`.

**Commands for RAUC and the system.**

| Command | Effect |
|---|---|
| `status` | `key=value` lines: booted slot, primary, both slots, golden references, flags, repair counter, tries, record validity and minor version |
| `get-primary` | prints `A` or `B` (the `bootname` of `system.conf`); with no valid record the booted slot |
| `get-state <A\|B>` | prints `good` for trial and good, `bad` for empty, installing and bad; with no valid record the booted slot is `good`, the other `bad` |
| `expect <A\|B> <version> <image length> <image SHA-256>` | pre-install handler: refuses when the record is invalid, the booted slot is not good, the primary is not the booted slot (a finished boot copy awaits its reboot) or the target is the booted slot; else stores the values, status installing |
| `set-state <A\|B> bad` | refused for the primary and the booted slot; after `expect` keeps installing and the expected values; otherwise status bad |
| `set-state <A\|B> good` | as `mark-good`, for the booted slot only |
| `set-primary <A\|B> [--manual-good] [--admin]` | exits 0 without changes when the slot is already the primary, copy pending is clear and the boot copy names it (so `rauc status mark-active booted` does not turn a good slot into a trial); otherwise refused when a slot is booted and is not good (`--admin` overrides); accepts a slot that is installing with expected values that the written slot matches, on trial, or good; refuses empty and bad. Then the sequence of [`set-primary X`](#set-primary-x): verify the slot and golden; record trial, primary X, copy pending (and the manual flag); boot copy; record copy done; tries 0. The booted slot, when it is good, stays good: record (primary, copy pending cleared, and the previous primary bad with reason copy interrupted if copy pending was set), boot copy, tries 0. After exit 3 from `set-primary X` the backend immediately runs `set-primary <booted slot>` and reports the failure; from the legacy system the operator runs `set-primary B` (there is no booted slot, so no `--admin` is needed), or the M-step equivalent, and sets B good by hand |
| `reconcile` | once per boot, before the health service; refused with no booted slot. If copy pending is set and the primary is not the booted slot, the primary is marked bad (copy interrupted), the booted slot becomes primary and the flag is cleared; if the primary is the booted slot, the copy evidently completed and only the flag is cleared. Without copy pending, if the boot copy names the booted slot and the record's primary is the other slot (a cut in the recovery `set-primary <booted slot>` after its record write), the booted slot becomes primary and both statuses stay; a boot copy that names the other slot (a finished copy awaiting its reboot) is left alone |
| `mark-good` | applies the `reconcile` rule first, so an interrupted `set-primary` is resolved even if `reconcile` did not run; booted slot trial → good; clears retry, repair counter and copy pending; tries 0; refused while the manual flag is set unless `--manual` is given |
| `userspace-up` | booted slot good in a valid record: applies the `reconcile` rule, tries 0; clears retry and repair counter, skipping the record write when nothing changes. On a slot that is not good it refuses (exit 1), which the health service treats as nothing to do |
| `repair-record [<version>]` | no valid record and no copy of an unknown format (a record a newer system wrote is left alone: rescue only): booted slot good with references from the current boot copy and the version given (the health service passes `VERSION_ID` from `/etc/os-release`), other slot bad, golden adopted from `backup` when its `id` verifies, tries 0 |
| `is-trial` | exit 0 when the booted slot is on trial in a valid record, 1 otherwise (for the guard) |
| `tries` | reads the counter (writing it is the admin command `tries <n>`) |
| `manual-good <on\|off>` | sets or clears the manual mark-good flag |

**Admin commands** (migration and manual repairs only; they need `--admin`, and RAUC and the services never call them; they also work with no booted slot):

| Command | Effect |
|---|---|
| `init` | writes an empty valid record (both slots empty, primary none) |
| `expect --admin <A\|B> <version> <image length> <image SHA-256>` | `expect` without the booted-slot checks, for the migration from the legacy system; still needs a valid record |
| `tries <n>` | writes the counter |
| `slot-set <A\|B> [status=…] [reason=…] [version=…] [primary]` | sets fields of a slot by hand, for example M2 (B good) or the repair from today's golden (A bad, trial failed) |
| `slot-adopt <A\|B>` | derives the boot image references from the slot's boot image after its `id` verifies |
| `golden-adopt` | derives golden's references from `backup` (read only) after its `id` verifies |
| `clear` | invalidates both copies (the way back to the legacy layout) |

Migration M2 with these commands: `init`; `slot-adopt B` and `slot-set B status=good primary` (B holds the legacy boot image); `golden-adopt`; `expect --admin A <version> <length> <SHA-256>` with the values of the image written to `stback`. M4's `set-primary A` then runs the same verification as a real install.

Golden's decisions (`golden-decide`, `golden-repair`) and `write-golden` come with golden later in step 4; they use the same record, lock and target table.

Exit codes: 0 done, 1 refused (with the reason on stderr), 2 usage, 3 I/O or verification error after a write was started.

**Implementation decisions** where the specification left a choice (2026-12-02):
- Options may stand anywhere on the command line. An admin command without `--admin` is a usage error (2). `status` prints `booted`, `record` (`valid`, `invalid`, or `unknown-format` when a copy has the magic and a matching CRC but another format), `record_minor`, `record_sequence`, `primary`, the four flags, `repair_counter`, per slot `slot_a_status`, `_reason`, `_version`, `_boot_length`, `_boot_sha256`, `_expected_length`, `_expected_sha256` (the same for `slot_b_`), `golden_length`, `golden_sha256` and `tries`. Status and reason names are those of `slot-set`: `empty`, `installing`, `trial`, `good`, `bad`; `none`, `install-interrupted`, `copy-interrupted`, `trial-failed`.
- A record write is skipped when it would change nothing but the sequence number; `init` and `repair-record` always write. With no valid copy the new record has sequence 1 and goes to copy 0; of two valid copies with the same sequence number copy 0 wins. `clear` zeroes the older copy first, so a cut leaves the current record in place.
- `get-primary` with a valid record that names no primary (after `init`) prints the booted slot too; with neither it refuses. `reconcile` refuses without a valid record.
- `expect` also clears the target's bad reason and boot image references (`set-primary` derives them again). `set-state X bad` leaves a slot that is already bad unchanged; otherwise the reason is `none`. `mark-good` on a slot that is already good only clears the flags and writes tries 0, so `rauc status mark-good` is idempotent; `set-state X good` takes `--manual` like `mark-good`.
- `set-primary` exits 0 without changes only when copy pending is also clear: after a failed `set-primary X` in the same boot, X is on trial with copy pending, and a second `set-primary X` redoes verification and copy (resumable). A slot with expected image values is verified against them (the whole image, also for a good slot); a slot without them (adopted with `slot-adopt`) against its boot image references. For the booted good slot no copy pending is set during the copy: a cut there leaves an unloadable boot copy with nothing pending, and golden copies the primary, which is the booted slot.
- A slot's command line is its header field up to the first NUL byte; the rest of the field must be NUL bytes, or the image is refused. The `rauc.slot=X ` prefix can then be removed again exactly, which is how `repair-record` derives the booted slot's references from the boot copy (the boot copy must start with the booted slot's `rauc.slot=`).
- The full copy's read back also checks that sector 0 is still zero.
- `--dry-run` and `wallview.test=1` still take the lock and run the target checks, so a dry run refuses where the real run would; read backs are skipped. A read error before the first write exits 1; a failed write counts as started (3).
- Mounted means the partition's device number appears in `/proc/self/mountinfo`, as the mount's device or as its source. The loop check resolves only a loop's immediate backing device (partition start plus `lo_offset`); a device-mapper target on a partition shows under `holders/`, a loop stacked on another loop is not followed.
- The counter is read as the loader reads it: NUL bytes removed, anything but `WALLVIEW-TRIES=` with 0 or 1–9999 without a leading zero is 0. `tries <n>` accepts only those values.
- `set-primary` blocks `SIGTERM`, `SIGINT`, `SIGHUP` and `SIGQUIT` from its first record write to the counter write. The tool ignores `SIGPIPE` and opens `/dev/null` for any of the descriptors 0–2 that is closed; without `/dev/null` it exits 1 if one of them is closed. An output error is reported on stderr; it makes a query (`status`, `get-primary`, `get-state`, `is-trial`, `tries`) or a dry run exit 1, while a writing command keeps its own exit status, so a completed `set-primary` stays 0 when its informational line is lost.
- Peak memory is about twice the boot image plus 1 MiB: the slot's boot image together with its read back or golden, and a 1 MiB I/O buffer; about 85 MB for today's 41 MB image.

**Tests** (`tools/test-state.sh`) run in the build VM and in CI (`.github/workflows/state-tool.yml`, on every change to the tool or its tests) on a disk image with the same GPT partition names, starts and sizes, attached with `losetup -P` on a file system that supports `O_DIRECT`:
- every command, including the admin commands, and every power-cut point of `set-primary` (simulated by stopping after each write);
- a readback mismatch injected after each write;
- torn and invalid record copies, and a record with a higher minor version and non-zero reserved bytes;
- two commands at the same time;
- `repair-record` with and without a valid golden;
- refusals: wrong start sector, duplicated `PARTNAME`, a loop on a target range, a loop on the whole disk, a directly mounted target; and no refusal for unconfigured loops or a loop backed by a regular file;
- the migration sequence M2 and M4 with the admin commands, from a legacy system without `rauc.slot=`;
- `--dry-run` and `wallview.test=1` writing nothing;
- the frozen loader's `read_tries` and `load_image` reading what the tool wrote;
- a real `rauc install` in the VM with the backend, checking the call order and the resulting record.

`tools/test-state.sh` implements this list except the `rauc install`, which needs RAUC and the backend `wallview-ab` and is deferred to the RAUC step (RAUC is not installed in the VM). Run it from the Mac with `limactl shell wallview -- bash <repo>/tools/test-state.sh`, `<repo>` being the checkout's absolute path on the Mac, for example `/Users/jakub/WallView` (the VM mounts it at the same path), or a worktree below it (about 3 minutes; `LOCK_TIMEOUT_TEST=0` skips the 120 s lock timeout case). It needs sudo in the VM and the names `misc`, `backup`, `cache`, `system`, `metadata` and `stback` free in `/sys/class/block`. It builds the tool with the flags of `build-recovery.sh`, creates a sparse 7.8 GB disk image with all 20 partitions of the phase 0 table in a private directory under `/var/tmp`, attaches it with `losetup -P`, and detaches every loop device and deletes the directory on exit. Boot images are built with `tools/mkbootimg.py` from random kernels and a gzip newc ramdisk with `boot/wallview.dtb`. The frozen loader's `read_tries`, `write_tries` and `load_image` come from `git show 402160a:initramfs/init` and run with BusyBox in a private mount namespace, `kexec` stubbed, as in `tools/test-loader-abi.sh`. SHA-1, SHA-256 and CRC-32 are checked against the FIPS 180 examples and the CRC-32 check value, and against `sha1sum`, `sha256sum` and Python's `zlib` with irregular update sizes, by a harness that includes the tool's source.

The tool reads `/proc/cmdline`, the real sysfs and `/dev`; the test gives each call its own command line by bind-mounting a file over `/proc/cmdline` in a private mount namespace, and an uptime below 60 s through a time namespace with a `boottime` offset. Two environment variables exist only for the test. The tool honours them only when the disk of `metadata` is a loop device (major 7), so they are inert on the eMMC, and each only makes the tool fail as a power cut or an I/O error would:
- `WALLVIEW_STATE_TEST_CUT_AFTER_WRITE=<n>`: the tool kills itself with `SIGKILL` right after its n-th write system call (a boot copy body is written in 1 MiB writes), the power-cut points;
- `WALLVIEW_STATE_TEST_CORRUPT_READBACK=<n>`: the read back that covers the n-th write sees that write's first byte inverted, so the tool must stop with exit code 3.

After every power-cut point and every injected mismatch of a full and of a sector-0-only `set-primary`, the test checks that the record is valid and names the new slot, that the frozen loader either rejects `cache` or starts exactly the old or the new slot's kernel, DTB and command line, and that `reconcile` in the slot that would boot leaves the record the specification describes. After exit 3 at every write of `set-primary B`, `set-primary A` from the booted good slot A must leave the loader starting A, A good and primary, and B bad (copy interrupted) when copy pending was set. A cut right after the record write of that recovery, with B's complete boot copy still in `cache`, boots B on trial; its `reconcile` or `mark-good` must make B primary, after which `expect A` is accepted.

Beyond the list the test covers the refusal of `set-primary` from a booted slot that is not good, the sequence number wrap, the `reconcile` rule in `mark-good` and `userspace-up`, `repair-record` with a version and its refusal of an unknown format, a partition on another disk, a kernel size of 0, a configured loop device without a usable node, and an output error. A non-loop disk cannot be simulated in the VM without loading a kernel module such as `scsi_debug` or `nbd`, a change to the shared build VM; a harness that includes the tool's source therefore checks that the hooks stay off for the disk numbers of an eMMC (179:0) and a virtio disk (253:0), and checks the post-open device and size checks, which discovery's own `stat` check otherwise passes first. A read error on one record copy and a device that disappears during discovery are not simulated.

### Power cut or failure at each step

| Step | Result |
|---|---|
| RAUC writing X (X `installing`) | Y boots; the agent reports the interrupted install; X is unusable until the next install |
| `set-primary` before the copy starts | Y boots (its `rauc.slot` is authoritative); the update counts as interrupted |
| Copy: sector 0 zeroed, body partly written | no magic: the loader starts golden in the same boot, golden rolls back to Y |
| Copy done, state not yet "done", tries not yet 0 | X boots as a trial with one attempt fewer |
| Rootfs-only switch, sector 0 overwritten | reliable write: old or new sector 0; on a card without reliable write a torn sector has no magic, and golden rolls back |
| Trial fails in userspace | 2 × (boot + 10 min guard), then golden rolls back to Y: about 22 min |
| Trial kernel hangs after the `dw_wdt` probe | watchdog reset twice, then golden rolls back to Y |
| Trial kernel hangs before the `dw_wdt` probe | dark until power is cut twice, then golden rolls back to Y |
| Mark-good interrupted | X runs as a trial again on the next boot |
| Torn state record | the other copy (sequence number, CRC) |
| Golden unloadable and a trial fails | prevented: golden is verified before every install, and the install is refused if it fails |
| Golden and boot copy both unloadable | the loader clears the BCB and reboots into Android, which no longer exists once `system` is slot B: boot loop, Loader mode on the desk (the development panel has no USB access, so it would stay lost until it can be taken off the wall) |

### Alternatives considered

- **A new loader with native A/B** reading the state and kexecing A or B with per-slot tries: the simplest runtime, no repair in golden, but one write of `recovery` (BCB cleared first, written, verified, BCB set again; an interruption means Loader mode on the desk). Not worth it: the boot copy reaches the same safety without that write, and new panels use the same scheme.
- **A switcher kernel in `cache`**: an extra kexec on every boot.
- **A kexec pre-trial** of a new kernel from the running slot with the watchdog armed: replaced by the `dw_wdt` patch; it would add the largest piece of new state machine and cannot reproduce faults of the direct path such as the TSADC freeze of issue #31. It can be added later as its own change.

## Update mechanism: RAUC

- Bundle format `verity`, one raw slot image (boot image padded to 64 MiB, then the EROFS), compatible `wallview-nspanel-pro-86`, `[update] version` in the signed manifest. RAUC passes no compressor to `mksquashfs`, so bundles are built with `--mksquashfs-args="-comp gzip"`, the only squashfs compressor in the kernel (`kernel/config/wallview.config` pins it with loop, device mapper, dm-verity and SHA-256).
- RAUC's order: pre-install handler, `set-state X bad` (the backend records X as `installing` and never touches the boot copy), write, `set-primary X`. A failing `set-primary` fails the install. The backend `wallview-ab` implements `get-primary`, `set-primary` (idempotent and resumable), `get-state` and `set-state`; `set-state <booted slot> bad` (`rauc status mark-bad` of the running slot) is refused. `get-current` is not needed.
- Pre-install handler, using the signed manifest only:
  - the version is newer than the running one (a downgrade only over SSH with an explicit flag);
  - it equals the version the agent was told by the channel file (skipped when no hint was recorded, e.g. a manual `rauc install` over SSH);
  - the minimum version is met;
  - no finished boot copy is waiting for its reboot;
  - the running slot is not on trial;
  - golden verifies;
  - eMMC health (`EXT_CSD` life time estimate) is not critical.
- Configuration: central status file on `/data`, streaming sandbox user, CA certificates, `/dev/disk/by-partlabel` links (to be checked with eudev). Built into the kernel: `BLK_DEV_DM`, `DM_VERITY` and the bundle's squashfs compressor; `BLK_DEV_NBD` only once streaming is used. No CRL at first (an expired CRL would block every install of a panel that was offline for long). The rootfs grows by about 5 MB (RAUC, OpenSSL, libcurl).
- **Download into RAM for every source**: a dedicated tmpfs with an explicit size, free memory checked first, a hard byte cap enforced by the downloader independently of the manifest and `Content-Length`. Cross-host https redirects are allowed (GitHub Releases redirect to another host), redirects to another scheme are not. Then `rauc install` from the file; the bundle is deleted before the reboot. RAUC's HTTP streaming keeps the redirect target for all later range requests, and GitHub's asset URLs are short-lived, so streaming comes later and only from sources without expiring redirects.
- Alternatives: SWUpdate (its A/B logic assumes a bootloader environment, so the same backend would be needed) or an own client in the agent (we would own the security-critical code). RAUC is maintained (1.15.1 in January 2026), packaged in Buildroot and named in the plan.

### Integration (step 5)

- **Buildroot (rootfs):** `BR2_PACKAGE_RAUC=y` (1.15.2 in Buildroot 2026.02.3) with `BR2_PACKAGE_RAUC_DBUS=y`; the D-Bus service is started on demand by D-Bus activation through the system bus that BlueZ already uses, so no init script. No `RAUC_NETWORK`, `RAUC_STREAMING` or `RAUC_GPT` (the agent downloads into RAM, the slots are raw; streaming comes later). `BR2_PACKAGE_RAUC_JSON=y` for `rauc status --output-format=json`, which the agent reads. The defconfig change rebuilds the rootfs in CI in full once.
- **`/etc/rauc/system.conf`:**
  ```
  [system]
  compatible=wallview-nspanel-pro-86
  bootloader=custom
  mountprefix=/run/rauc
  statusfile=/data/rauc/status
  bundle-formats=-plain

  [keyring]
  path=/etc/rauc/keyring.pem
  use-bundle-signing-time=true

  [handlers]
  bootloader-custom-backend=/usr/lib/wallview/wallview-ab
  pre-install=/usr/lib/wallview/rauc-pre-install

  [slot.system.0]
  device=/dev/disk/by-partlabel/stback
  type=raw
  bootname=A

  [slot.system.1]
  device=/dev/disk/by-partlabel/system
  type=raw
  bootname=B
  ```
  `mountprefix` is needed because the default `/mnt/rauc` is on the read-only rootfs. RAUC finds the booted slot from `rauc.slot=` on the command line. `/dev/disk/by-partlabel/*` exist on the panel (eudev, checked read only on 2026-12-02). `/data/rauc` is created where `/data` is mounted (`S05wallview-data`, coordinated with the owner of #36) and again by the pre-install handler.
- **`wallview-ab`** (shell, `buildroot/board/wallview/rootfs-overlay/usr/lib/wallview/wallview-ab`) maps RAUC's calls one to one onto `wallview-state`: `get-primary`, `set-primary <A|B>`, `get-state <A|B>`, `set-state <A|B> <good|bad>`, passing output and exit status through (RAUC only distinguishes zero from non-zero). After any exit status of `set-primary X` other than 0, 1 and 2 (an I/O error after a write, or a kill by a signal), it immediately runs `wallview-state set-primary <booted slot>`, logs both results, and exits non-zero, so RAUC reports the failed install.
- **`rauc-pre-install`** (shell, same directory) runs after RAUC has verified the signature and mounted the bundle, and before RAUC's own compatible and version checks and before any write. RAUC passes a pre-install handler no compatible or version, so it reads the bundle's compatible and version from `manifest.raucm` under `RAUC_BUNDLE_MOUNT_POINT` (authenticated by the signature or by dm-verity), and the system's compatible from `RAUC_SYSTEM_CONFIG`. From RAUC it takes the target slot's bootname (`RAUC_TARGET_SLOTS`, `RAUC_SLOT_BOOTNAME_<n>`), the target slot's device (`RAUC_SLOT_DEVICE_<n>`), the image (`RAUC_IMAGE_NAME_<n>`) and its digest (`RAUC_IMAGE_DIGEST_<n>`); the size is read from the image file under `RAUC_BUNDLE_MOUNT_POINT`, since a pre-install handler gets no size variable. In this order it:
  - refuses unless the bundle's compatible equals the system's;
  - refuses a version longer than 24 characters;
  - refuses unless `wallview-agent compare-versions` says the version is newer than the running one; a failing comparison refuses too. `/run/wallview/allow-downgrade` (created by hand over SSH, removed by the handler) overrides both;
  - refuses on a critical eMMC health estimate (`pre_eol_info` 0x03, or a `life_time` value of 0x0b); an unreadable health file does not block;
  - holds reboots of the health supervisor for the whole install with `wallview-boot hold <seconds>` (the format of `/run/wallview/no-reboot`, which `wallview-boot` already uses for its own slot writes; the `hold` and `release` commands are added with the reliability thread). The agent releases the hold when the install ends; the hold also expires by itself;
  - runs `wallview-state expect <slot> <version> <size> <sha256>` as its very last step. It refuses on an invalid record, a booted slot that is not good, a pending boot copy, or the booted slot as target. From here on, a later refusal by RAUC or a failed write leaves the slot "installing" (install interrupted), which is right once anything may have been written.
  Each refusal is printed as a `<< error <reason>` line, which RAUC turns into a user-visible message, and written to `/run/wallview/update-refusal`, which the agent reads (the D-Bus error only says that the handler failed). The minimum version comes with the bundle format in step 6 (`[meta.wallview] min-version`, exported to handlers as `RAUC_META_WALLVIEW_MIN_VERSION`). Golden is verified later by `set-primary`.
- **Bundle identity:** the agent calls `InspectBundle`, checks that the signed version equals the channel file's hint, and passes the returned manifest hash to `InstallBundle` as `require-manifest-hash`. RAUC then installs exactly the bundle that was inspected; no hint file is needed. A manual `rauc install` over SSH has no hint.
- **Version ordering:** a subcommand of the agent, `wallview-agent compare-versions <a> <b>`, prints `lt`, `eq` or `gt` with `awesomeversion`'s ordering. The pre-install handler and the agent share it, and CI checks it against a vector file generated with `awesomeversion`.
- **Keyrings:** `/etc/rauc/keyring.pem` in the rootfs overlay holds the release root once it exists. Until then a production rootfs has none: the service starts and refuses every bundle (RAUC does not check the keyring path when it loads the configuration; tested). `DEV_FILES=1` (`tools/build-slot.sh`) appends the development root, so development images trust both roots. The development root CA and its CI signing certificate are generated in step 6.
- **Bundles** are squashfs with gzip, the only compressor in the kernel (step 6).
- **Mark-good:** the health service runs `wallview-state mark-good` and then sends `SIGUSR1` to `wallview-guard` (the reliability thread's part, see "Guard").
- **Tests** (`tools/test-rauc.sh`, VM and CI): a host RAUC built by Buildroot in the test's own output directory installs a development-signed verity bundle into loop partitions with the panel's names, using `wallview-ab`, `rauc-pre-install` and `wallview-state`, with `mountprefix` on a writable path and a read-only `/mnt`. Cases:
  - the call order and the resulting record;
  - a refused other compatible (with the record unchanged), a refused older version, a refused version longer than 24 characters, a refused install while on trial;
  - the allow-downgrade override;
  - a corrupt bundle refused before any write;
  - a failing `set-primary` (exit 3 and a kill) followed by the recovery to the booted slot;
  - the reboot hold set and released;
  - no keyring: the service starts and refuses the bundle;
  - the frozen loader starting the new boot copy.
  The host RAUC has no D-Bus service (`-Dservice=false`). D-Bus activation is first checked on the panel in M3 (`rauc status` answers over D-Bus on the kexec'd slot).

**Implementation decisions** where the specification left a choice (2026-12-02):
- **Variables RAUC really passes.** RAUC 1.15.2 gives a pre-install handler neither `RAUC_MF_COMPATIBLE`, `RAUC_MF_VERSION` nor `RAUC_SYSTEM_COMPATIBLE`; those exist only for bundle hooks (RAUC's handler reference and `src/install.c`).
  - The handler therefore reads the bundle's compatible and version from `manifest.raucm` under `RAUC_BUNDLE_MOUNT_POINT`. That copy is authenticated: through the signature over the whole squashfs in a plain bundle, and through dm-verity, whose root hash is in the signed manifest, in a verity bundle.
  - It reads the system's compatible from `RAUC_SYSTEM_CONFIG`.
  - `RAUC_TARGET_SLOTS`, `RAUC_SLOT_BOOTNAME_<n>`, `RAUC_IMAGE_NAME_<n>` and `RAUC_IMAGE_DIGEST_<n>` are passed as the specification says. The handler refuses unless there is exactly one target slot.
- **Running version.** The running version is `VERSION_ID` from `/etc/os-release`. Buildroot writes its own release there, `2026.02.3`. Its month has a leading zero, so it is not a version of ours: `wallview-agent compare-versions 2026.12.2 2026.02.3` exits 1 (checked), not `gt`. Until step 6 writes our version there, every comparison therefore fails, and an install needs `/run/wallview/allow-downgrade`.
- **Refusal file.** The handler removes an old `/run/wallview/update-refusal` when it starts, and writes a new one through a temporary file and a rename.
- **Allow-downgrade.** The handler notes whether `/run/wallview/allow-downgrade` exists and removes it as its very first step, next to the old refusal file, so a refusal by an earlier check cannot leave it for the next install. Its use is logged as a `<< debug` line.
- **Inputs.** Before any other check, the handler refuses with its own reason when RAUC gives zero or several target slots, an empty bootname, image name or digest, or an image that is not a file in the bundle.
- **Manifest keys.** GKeyFile takes the last of several values of a key, a simple parser might take the first. The handler therefore refuses (fails closed) when `compatible` or `version` appears more than once in `[update]`, also across repeated `[update]` groups. The occurrences are counted in `awk`, so a duplicate whose last value is empty counts too. `rauc bundle` rewrites the manifest through GKeyFile, so such a manifest only arrives in a bundle built some other way.
- **Target BusyBox.** The handler needs `stat -c %s`, and the target BusyBox had no `stat` (`# CONFIG_STAT is not set` in Buildroot's default configuration), so `busybox.fragment` adds `CONFIG_STAT` and `CONFIG_FEATURE_STAT_FORMAT`. Buildroot does not apply a changed fragment to a BusyBox that is already built in an output directory: a local build needs `make busybox-dirclean` (the local `~/build/br` also still lacks the fragment's `timeout`). The rootfs workflow's output cache key includes `busybox.fragment`, so CI rebuilds from scratch.
- **eMMC health.** The disk is derived from the target slot's device: `RAUC_SLOT_DEVICE_<n>` is resolved, then the parent of the partition in `/sys/class/block`, then its `device/` directory, where `pre_eol_info` and both values of `life_time` are read. A file that cannot be read gives a `<< debug` line and does not block. For the tests, `WALLVIEW_PRE_INSTALL_TEST_EMMC` names a directory to read instead; like the state tool's test hooks, it is honoured only when the target slot's disk is a loop device (major 7), so it is inert on the eMMC.
- **Status directory.** It is the directory of `statusfile=` in `RAUC_SYSTEM_CONFIG`, which is `/data/rauc` on the panel. A failed `mkdir` does not refuse, because RAUC only logs a failed status file write.
- **Reboot hold.** The handler holds for 900 s, the hold `wallview-boot` uses for its own slot writes, and refuses if the hold cannot be set. When `expect` refuses, the handler releases the hold itself.
  - `wallview-boot hold <seconds>` writes the uptime plus the seconds to `/run/wallview/no-reboot`, in the format the file already has; `wallview-boot release` removes the file.
  - Both commands run before `wallview-boot` looks for `misc`, and print nothing. `hold` takes a number without a leading zero (`0` is allowed); `0900` or a word gives the usage message.
  - The hold is one shared file. A `wallview-boot install` or `promote` that runs at the same time as an install shares it: the handler's hold can shorten theirs, and the handler's release after a refused `expect` removes theirs. Their own `rm` at the end removes the handler's hold too.
- **`wallview-ab`.** It takes the booted slot for the recovery from `rauc.slot=` on `/proc/cmdline` (the first token, `A` or `B`). It logs to stderr and to `/dev/kmsg` (`<14>wallview-ab: `) and exits 1 after the recovery. Any other command is a usage error (2), also `get-current`, which RAUC calls only without `rauc.slot=`. RAUC marks the written slot active with `set-primary` alone; it does not call `set-state <slot> good`. Before `set-primary` it ignores `SIGTERM`, `SIGINT`, `SIGHUP` and `SIGQUIT`, so a signal cannot skip the recovery; the state tool inherits that.
- **D-Bus activation needs nothing beyond the three options.**
  - With `BR2_PACKAGE_RAUC_DBUS=y`, Buildroot builds RAUC with `-Dservice=true`. RAUC's own `meson.build` then installs the activation file `/usr/share/dbus-1/system-services/de.pengutronix.rauc.service` (`Exec=/usr/libexec/rauc-service.sh`, `User=root`), that wrapper and the bus policy, also without systemd. An unused systemd unit is installed as well.
  - Buildroot's `dbus` package installs `dbus-daemon-launch-helper` setuid root, which activation as root needs, and BlueZ already starts the system bus.
- **`compare-versions`.**
  - It accepts exactly `YYYY.MM.N`, `YYYY.MM.NbN` and `YYYY.MM.N.devN`, with a four-digit year, a month of one or two digits and numbers without leading zeros, and orders dev < beta < release for the same `N`. Anything else exits 1; a usage error exits 2.
  - `awesomeversion` 25.8.0 orders numbers with leading zeros neither way (`2026.01.1` against `2026.1.1`). For an `N` of two digits it drops the beta modifier, so `2026.12.10b1` counts as `2026.12.10` and is neither below nor above it. Versions must therefore not be zero-padded, and betas of a release with an `N` of 10 or more should be avoided, because Home Assistant would not offer them as an update.
  - The vectors (`agent/version-vectors.txt`, 1752 pairs of 42 versions) leave out the 12 pairs `awesomeversion` cannot order. Regenerate them with `python3 -m venv /tmp/av && /tmp/av/bin/pip install awesomeversion==25.8.0 && /tmp/av/bin/python tools/version-vectors.py > agent/version-vectors.txt`.
  - A Cargo test checks every vector; `.github/workflows/rauc.yml` runs it.
- **Development root.** `tools/build-slot.sh` with `DEV_FILES=1` appends `local/keys/dev-ca.crt` to `/etc/rauc/keyring.pem` when that file exists.

`tools/test-rauc.sh` implements the test list in the build VM and in CI (`.github/workflows/rauc.yml`). Run it from the Mac with `limactl shell wallview -- bash <repo>/tools/test-rauc.sh`. It needs sudo, the six partition names free, and Buildroot (`BUILDROOT`, by default `~/src/buildroot`), also when the host RAUC comes from the cache, for the target BusyBox configuration.
- **What it builds.**
  - Host RAUC 1.15.2 with Buildroot, into a cache that is kept between runs (`RAUC_TEST_CACHE`, by default `/var/tmp/wallview-rauc-host`, downloads in its `dl`). The first build takes a while; later runs reuse it.
  - The agent (debug) and `wallview-state`.
  - A throwaway root and signing certificate, made with `openssl`.
  - Bundles of a raw slot image, made with `--mksquashfs-args="-comp gzip"`. The image is a boot image from `tools/mkbootimg.py` with a random kernel, padded to 64 MiB, followed by 512 KiB that stand in for the EROFS.
- **Setup.**
  - The disk is a loop device with the panel's partition table.
  - The test `system.conf` is the overlay's file with only paths changed: the mount prefix, the status file, the keyring, the handlers taken from the overlay, and the loop partitions.
  - `rauc install` runs as root in a mount namespace with `/proc/cmdline` (`rauc.slot=`), `/run`, `/etc/os-release` and `/dev/kmsg` bind-mounted from files, and `/mnt` read only.
  - It runs under `env -i` with only `PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin`, the value RAUC's D-Bus activation wrapper `rauc-service.sh` exports. The test's tools are bind-mounted over `/usr/local/sbin` and BusyBox applets over `/usr/local/bin`, so the handlers get exactly the environment of the service. The host RAUC has no service (`-Dservice=false`), so `rauc install` runs in-process with that environment.
  - The test builds the target BusyBox configuration from Buildroot's `package/busybox/busybox.config` with `busybox.fragment` applied (`BUSYBOX_FRAGMENT` names another fragment) and checks the scripts against it in two ways:
    - an explicit list of applets (`awk cat cut dd grep head kill mkdir mv od pidof readlink reboot rm sed sha256sum sleep stat sync tail tr wc`) and options (`ASH SH_IS_ASH ASH_ECHO ASH_PRINTF ASH_TEST FEATURE_SH_MATH FEATURE_STAT_FORMAT FEATURE_READLINK_FOLLOW FEATURE_FANCY_HEAD FEATURE_FANCY_SLEEP FEATURE_DD_IBS_OBS`) that the target must enable;
    - a scan that does not depend on command positions: every word of `rauc-pre-install`, `wallview-ab` and `wallview-boot` (any run of `[A-Za-z0-9_.-]`, also inside quotes) that is a host BusyBox applet the target does not enable fails the test.
      - Exceptions: a word directly followed by `=` (an assignment), a word that is a pattern of a case arm at the start of its line (`word)`, `a | word)`), `echo`, `printf` and `test` (ash builtins, covered by the `ASH_*` options), and an allowlist of `file:word` pairs for words that occur only as text. The allowlist is empty: under the current configuration no text word is a disabled applet.
      - Known limit: the case-arm exception does not know whether the line is inside a `case`, so an applet with no arguments alone on a line that closes a multi-line `$( … )` (`stat)`) would not be reported. None of the three scripts has such a line; write a command there with its arguments or on the line before.
      - A self-test puts a disabled applet into every position a command can take: after a line-initial `if`, `while`, `until`, `then`, `do`, `else`, after `elif`, after a case arm's `)` on the same line (with `case … in` before it and at the start of a line), after `{`, after `NAME=value`, after a leading redirection, after `command`, inside `trap '…'` and `sh -c '…'`, as an argument of `bounded`, `timeout`, `setsid` and `env`, in `$(…)` and after `|`. It checks that every one of those lines is reported, and that an assignment and the case labels `word)` and `a | word)` are not.
    - With the fragment before `stat` was added, both checks report `stat`. The scan names `rauc-pre-install:108`, the command, and also `wallview-boot:70`, where `stat` is part of the path `/proc/$child/stat`. Every other case still passes.
    - The explicit list stays, because the scan only knows applets the host BusyBox has. The list of applets in use that the earlier command-word check printed is gone, because a scan of all words cannot tell commands from text.
  - The scripts then run under BusyBox `sh` with no host tool outside BusyBox: a directory with only the target's applets is bound over `/usr/bin`, and empty directories over `/usr/sbin` and `/usr/local/bin`. This does not restrict BusyBox applets: the host BusyBox is built as a standalone shell and runs any applet it has compiled in without looking at `PATH`. The two checks above are what guard the applets.
  - A `wallview-state` wrapper logs every call. It injects a one-shot fault (`WALLVIEW_STATE_TEST_CORRUPT_READBACK` or `WALLVIEW_STATE_TEST_CUT_AFTER_WRITE`) into the `set-primary` of the target only, so the recovery call runs without it.
- **dm-verity.** Installing a verity bundle needs the kernel's dm-verity target. In the build VM it is a module that is not loaded, and the shared VM must not load modules. The test therefore uses plain bundles there, with plain bundles allowed in the test configuration, and says so. CI loads dm-verity (`RAUC_TEST_LOAD_DM_VERITY=1`) and runs the same cases with verity bundles.
- **No keyring.** "The service starts" is checked as `rauc status` answering with a configuration whose keyring file is missing, because the host RAUC has no service.
- **The handler on its own.** Cases RAUC cannot produce call the handler directly, with the same environment and a crafted bundle directory: zero and two target slots, an empty bootname, image name or digest, an image that is not a file, a duplicated `compatible` or `version` (also one whose last value is empty), a repeated `[update]` group, `pre_eol_info` 0x03 and `life_time` 0x0b through the test override, and the override set on a partition that is not on a loop device (ignored, so the handler reaches the hold).
- **Beyond the list**, the test checks:
  - that RAUC writes its status file into the directory the handler creates;
  - that slot A is untouched;
  - that `expect` gets the image's size and SHA-256;
  - that the frozen loader starts A before the install;
  - that an unreadable eMMC health gives the debug line and does not block;
  - that a failed hold refuses before `expect` and writes nothing;
  - that `allow-downgrade` is gone after a refusal by an earlier check;
  - that `wallview-boot hold` refuses `0900` and a word with its usage message.

## Signing and keys

- Every agent writes to GitHub as `bzumik1`, so approvals on GitHub protect nothing against an agent session. **No release key on GitHub.**
- **Root CA** "WallView Release Root" (EC P-384, 20 years): generated offline, stored encrypted in two places Jakub chooses, passphrase also on paper. Never in CI or in the repository.
- **Release signing key**: a passphrase-protected key on the Mac, issued by the root CA.
- **Release builds are a separate, tag-triggered variant** whose rootfs trusts only the release root; CI fails a release build if the development certificate is in the image. Jakub re-signs (`rauc resign`) only a bundle built from a tag he reviewed, after it ran on the development panel, and checks its SHA-256 against the CI run. The signature proves who released a bundle, not what CI built.
- **Development builds** from `main` are signed in CI with the development key (repository secret) and trust both the release and the development root; only development panels accept them. Development versions are `<next release>.devN`, which sort below that release; versions never contain `_` (Home Assistant drops everything after it when comparing).
- The development panel moves to the production keyring only together with a persistent SSH key in `/data`, or it stays a development panel. A release-variant image on the development panel refuses development bundles, also through `rauc install`. Way back to development builds: over SSH, write a development slot image raw into the inactive slot and run `wallview-ab set-primary`, or use `install-panel.sh` through golden. A development-keyring image is never re-signed with the release key.
- Keyrings live in the signed rootfs, never on `/data`. A new signing certificate needs no change on the panels; the root is rotated through a release that trusts both roots. Validity is checked against the signing time.
- Limit: there is no secure boot. Signatures protect the update path, not a panel someone has root access to.

## CI and releases

1. **The initramfs is built from a pinned Buildroot configuration before the first A/B release.** The first A/B release and golden carry the A/B logic for years. Today `tools/build-recovery.sh` copies unpinned Ubuntu binaries from the build VM, hardcodes `/Users/jakub/WallView`, `~/src/linux` and `~/src/firmware`, and builds Wi-Fi and SSH into the initramfs when `local/wifi` exists.
2. Kernel 6.18.63 from a pinned kernel.org tarball with its SHA-256, the patches in `kernel/patches` (including the `dw_wdt` start-at-probe patch), the configuration fragments, the DTB and `tools/mkbootimg.py`, built on the arm64 runner.
3. **A loader interface test that runs the frozen loader:** CI runs `load_image` from `402160a:initramfs/init` with busybox against a loop device holding the slot image, with `kexec` stubbed, and checks that the slot's DTB was selected, that the `Image` has the arm64 magic, that the command line is exactly the expected string, under 512 bytes, with `rauc.slot=` in bytes 0–447 and `watchdog.open_timeout` present, and that the loader's `read_tries` reads back every counter value the state tool writes.
4. **Firmware blobs:** `rtw88` comes from linux-firmware; `rtl_bt/rtl8723ds_fw.bin` and `rtl8723ds_config.bin` come from the panel's own `vendor` partition into an on-panel firmware store, because they must not be published. The tmpfs copy into `/lib/firmware` at `switch_root` must work the same from the CI initramfs. The `hynitron` test images do not belong in release images.
5. Rootfs (the existing workflow made reusable), slot image, bundle and artifact; the release variant on tags.
6. Release: Jakub re-signs on the Mac and publishes the `.raucb` and `SHA256SUMS`, and updates the channel files.
7. **Version and manifest checks (step 6):**
   - The pre-install handler reads a WallView-specific running version: `VERSION_ID` only when `ID=wallview`, or a `WALLVIEW_VERSION` field in `/etc/os-release`. When it is absent, the handler refuses with a clear reason instead of a failed comparison.
   - For every bundle it builds, CI asserts that the version and the compatible in the squashfs `manifest.raucm` equal what `rauc info` reports, the values the handler reads.

Versions `YYYY.MM.N` in `/etc/os-release`, betas `YYYY.MM.NbN`, development builds `YYYY.MM.N.devN`. Home Assistant compares with `awesomeversion`, which orders `2026.12.1.dev3` < `2026.12.1b1` < `2026.12.1` and `2026.12.1.dev3` > `2026.12.0`. The ordering is implemented once, as a subcommand of the agent binary that both the agent and the pre-install handler use, and CI runs it against a vector file checked with `awesomeversion`. The agent reports the OS version as the ESPHome `project_version` (today it reports its own Cargo version), so the device page and the update entity agree.

Channels are fixed files, `stable.json`, `beta.json` and `dev.json`, as assets of one rolling `channels` release (as Home Assistant does with `version.home-assistant.io`), not GitHub's `latest` (which skips pre-releases) or the REST API (60 requests per hour per address). Beta to Stable is a downgrade and is refused until Stable overtakes; there is no automatic downgrade.

## Agent and Home Assistant

- **Update entity** "WallView OS": an ESPHome device update entity with device class `firmware`, showing the current and latest version, title, release URL, release notes (markdown, served on demand) and progress. For ESPHome update entities Home Assistant offers install, progress and release notes only: no specific version and no backup option over this API.
- **Check** at start and every 6 h with jitter, plus a config button "Check for updates": Home Assistant does not poll ESPHome entities and sends `UPDATE_COMMAND_CHECK` only on `homeassistant.update_entity`. A switch "Check for updates automatically" (default on); when it is off there is no check at start either, only the button and `UPDATE_COMMAND_CHECK`. The check sends no MAC address, serial number or host name. A failed check keeps the last known result and is not an error in "Last update".
- **Channel**: config select "Update channel" (Stable, Beta; Dev only on development images). The update source is a base URL; the agent fetches `<base>/<channel>.json`, and the bundle URL in it may be relative to the base.
- **The channel file is a hint only:** release notes are capped at 4 kB, `release_url` is accepted only as https, and the signed version must equal the hinted one before RAUC writes anything. The channel file also carries the minimum version; the agent reports a `latest_version` only if it would accept it (newer by the shared ordering, minimum version met), otherwise `latest_version = current_version` with the reason in the notes. The signed manifest remains the authority.
- **Install** (`UPDATE_COMMAND_UPDATE`): the agent deletes `/run/wallview/update-refusal` before `InstallBundle`, because a refusal by RAUC's signature check never reaches the handler and would otherwise leave an old reason; `in_progress=true` before any slow work; progress 0–90 % for download and write; repeated commands are ignored while an install runs (RAUC also refuses a second install). After the reboot the agent reports the running version with `in_progress=true` and "Last update" = verifying until mark-good. The panel screen shows "Updating…" throughout and is never dark without text.
- **Status and errors:** the diagnostic text sensor "Last update" holds one of a fixed set of values: idle, downloading, installing, verifying, good, rolled back, failed, refused, unknown. The reason of every refusal or failure (pre-install checks, download, signature, rollback) goes into a second diagnostic text sensor "Last update detail" (under 255 characters), to the front of the release notes, and into the event `esphome.wallview_update_result` with `result`, `version`, `reason` and a `result_id`. The agent sends the current result again on every new Home Assistant connection, with the same `result_id` and `repeat: true`, so a late start of Home Assistant or of the integration loses nothing; the integration deduplicates on `result_id`. The event is meant for the integration; documentation and the blueprint trigger on the "Last update" sensor, so user automations do not repeat on every reconnect. The optional WallView integration turns a rollback into a Home Assistant repair issue and clears it on the next good update. No `persistent_notification`: it would need the permission to perform Home Assistant actions.
- **Golden switched slots:** when the running slot differs from the last one marked good because golden switched to the other good slot after repeated failed starts, "Last update" = rolled back with the detail "switched to the other slot after repeated failed starts", without a hold. A plain retry by golden changes nothing in Home Assistant.
- **Hold:** a version that failed its trial on this panel, or that the user left with "Previous version" once the previous version is marked good, is held. The agent then reports `latest_version = current_version`, and the notes say why. The hold is stored on `/data`, keyed on the signed version; a newer version is offered despite it, the held version stays refused, and "Check for updates" ends it. There is no automatic retry.
- **"Previous version"**: a config button, disabled by default. It is refused unless the other slot is good, holds an image with A/B support (a version reference in the record) and the state record is valid; the API has no per-entity availability, so "Last update" becomes refused and the reason goes to "Last update detail". It runs `set-primary` in the running slot, and the target runs a normal trial.
- **Update source URL**: a config text of at most 255 characters, http(s) only, with an IP address or DNS name (the panel does not resolve `.local`). Response bodies never appear in entity state. Plain http is acceptable because the signature is always required. A local source also serves as a cache for many panels.
- **No automatic installs in the agent.** Automatic installs are driven by Home Assistant: the project ships a blueprint that installs at night with Presence off, one panel at a time, waits for "Last update" = good before the next, stops on the first rolled back, failed or refused, and updates a Zigbee coordinator panel last.
- **Radio MG21:** a separate update entity "Radio firmware", never installed automatically, refused while a host is connected to the radio or while the OS slot is on trial, with refusals and failures reported the same way as for the OS. The OS release notes say when a new radio image is available. An OS rollback does not roll the radio back.
- Release notes state that the panel's functions (dashboard, Zigbee coordinator, Bluetooth proxy, voice) are down during an update, for up to about 22 min if a trial fails.
- `/data` rule: a release changes `/data` only in a way the previous release still reads, so a rollback keeps the settings.
- The agent never writes the eMMC itself. The manual paths stay: `rauc install` over SSH, `install-panel.sh` through golden.

### Implementation: checks (step 7a)

- **Version.** The agent reads `/etc/os-release`, else `/usr/lib/os-release`, once at start, like the pre-install handler: `VERSION_ID` only with `ID=wallview`, else `WALLVIEW_VERSION`. Without either the version is `unknown`, no update is offered and the notes say why. `WALLVIEW_VARIANT=dev` makes Dev a channel. The OS version is the ESPHome `project_version` (device info and mDNS), the "WallView version" sensor, the MQTT `sw_version` and the version on `ui.sock`; the API `server_info` and the diagnostics keep the agent's own Cargo version.
- **Entities** (keys 43–47): update "WallView OS" (device class `firmware`, config), select "Update channel", text "Update source URL", switch "Check for updates automatically", button "Check for updates". Their states are sent on every change.
- **Settings** in `/data/wallview/update` (`channel=`, `source=`, `automatic=`), written durably and only while `/data` is ready (otherwise the change is refused and Home Assistant gets the stored value back); a missing or invalid value takes the default: channel Dev on `WALLVIEW_VARIANT=dev` images, Stable otherwise; source `https://github.com/bzumik1/wallview/releases/download/channels`; automatic on. An invalid source URL is refused with a log line and Home Assistant gets the stored one back. A source must be `http://` or `https://` with an IPv4 or bracketed IPv6 address or a DNS name (not `.local`), an optional port and path, and no user, query or fragment; a trailing `/` is dropped. Loopback addresses are accepted (a source on the panel itself, and the end-to-end test); the agent never shows a response body, so such a source reveals nothing. curl runs with `--globoff`, so brackets and braces in a path are not URL patterns.
- **Schedule.** With automatic checks on, the first check runs 0–5 min after start, then every 6 h ± 30 min; a failed check is retried after 30 min ± 5 min. An automatic check waits while the system clock is unknown (TLS needs it), checking again every minute. A change of channel or source drops the last result (the entity then shows the running version) and checks at once when automatic checks are on. `UPDATE_COMMAND_CHECK` and the button check at once in any case.
- **Fetch.** `curl -q --silent --globoff --fail --location --max-redirs 5`, `--proto` and `--proto-redir` limited to the source's scheme, `--max-filesize 65536`, `--connect-timeout 15 --max-time 45`, at most 60 s and 1 MiB of output. The request carries only curl's default headers. `curl` (libcurl with OpenSSL) is in the rootfs from this step; the CA certificates were there before.
- **Channel file checks.** `format` 1, `channel` equal to the selected one, `version` and a non-null `min_version` valid for the shared ordering, `bundle` non-empty, `size` > 0, `sha256` 64 lowercase hex digits; otherwise the check fails. `title` is cut at 120 bytes, `notes` at 4096 bytes; `release_url` is kept only when it starts with `https://` and has at most 255 characters. Bundle URL, size and SHA-256 are used by step 7b.
- **`latest_version` rule.** Equal to the running version: up to date, with the release's title, notes and URL. Older (Beta to Stable): not offered, "older than the running … WallView does not downgrade". A running version below `min_version`: not offered, "needs at least …". Held: not offered, the hold's reason. Otherwise the offered version, title, notes and release URL. A refusal's reason replaces the notes.
- **Hold.** `/data/wallview/update-hold` with `version=<signed version>` and `reason=<text>` lines, written by step 7b. It refuses only the version it names, so a newer version is offered again. The button "Check for updates" removes it (durably); `UPDATE_COMMAND_CHECK` does not, so an automation that refreshes the entity cannot start a retry loop of a version that failed its trial.
- **Install** (`UPDATE_COMMAND_UPDATE`) is implemented in step 7b below.
- Tests: unit tests for os-release, channel file, rule, hold, source URL and settings; `agent/e2e/update-check.sh` runs the agent in a private namespace against aioesphomeapi and a local HTTP server: OS version as `project_version`, entities, no check while automatic checks are off, offered, older, minimum version, held, hold released by the button, failed check keeping the result, source URL validation and storing, settings stored. Run it in the build VM with `sudo sh agent/e2e/update-check.sh <agent binary> <python with aioesphomeapi>`.

### Implementation: install (step 7b)

- **Entities** (keys 48–50): text sensors "Last update" and "Last update detail" (diagnostic), button "Previous version" (config, disabled by default). The update entity reports `in_progress` and `has_progress`/`progress` while an install runs, and while the new version is verifying or waits for its restart.
- **Before anything is written.** `UPDATE_COMMAND_UPDATE` is ignored while an update or a "Previous version" runs. Otherwise the agent takes the last offer and refuses, with the reason in "Last update detail", when there is no offer, the offered version is no longer offered by the rule of step 7a (held, older, below the minimum), `/data` is not ready, `wallview-state status` does not show a valid record with the running slot good, not on trial and primary, a pending update exists, or the kernel's boot id cannot be read.
- **Bundle URL.** The channel file's `bundle` is resolved against the update source: a relative name below the source's path, `/path` below its origin, an absolute URL only with the source's scheme and host (case-insensitive) followed by `/`. `//host`, any other `://`, spaces, `?`, `#`, `@`, `%`, `\`, empty, `.` and `..` path segments and URLs over 1024 characters are refused. curl then gets `--globoff` and `--proto`/`--proto-redir` limited to the source's scheme, as for the check.
- **Size.** `size` must be at most 768 MiB, and `MemAvailable` must exceed it by 256 MiB. The bundle goes to its own tmpfs at `/run/wallview/bundle` (`size` + 1 MiB, mode 0700, `nosuid,nodev,noexec`), unmounted when the install ends; a stale mount from an earlier agent is detached first. curl runs with `--max-filesize <size>`, `--speed-limit 1024 --speed-time 120`, `--max-time 1800`.
- **Order.** Download (progress 0–45 %, from the file size); exact size and SHA-256 against the channel file, before RAUC sees the file; `InspectBundle` over D-Bus (`de.pengutronix.rauc`), whose signed `update.version` must equal the offered version; the pending record `/data/wallview/update-pending` (`kind=install`, `version=`, `from=`, `slot=` the slot that is not running, `id=` the result id, 16 random hex digits, `boot=` the first 8 hex digits of the kernel's boot id), written durably; removal of `/run/wallview/update-refusal`; `InstallBundle` with `require-manifest-hash` set to the inspected hash, so RAUC installs exactly the bundle that was checked; progress 45–90 % from RAUC's `Progress`, end on `Completed` sent by RAUC's unique bus name, failure text from `LastError`, at most 14 min so that it ends inside the pre-install handler's 15 min reboot hold. A failure after `InstallBundle` releases the reboot hold the pre-install handler set (`wallview-boot release`). If the handler left a refusal, the result is refused with its text, otherwise failed.
- **Uncertain ending.** When `InstallBundle` gets no reply, the bus connection is lost or the 14 min pass, RAUC may still be writing, or may not have started a queued call yet. The agent then keeps the pending record and shows unknown. It waits until RAUC's `Operation` is seen not `idle`, at most 4 min, and keeps the update lock meanwhile, so nothing reads the slot state before RAUC has had the chance to start. Then it follows the state as the watcher below does: while RAUC writes it renews the reboot hold (`wallview-boot hold 900`), for at most 15 min after the uncertain ending, so a hung RAUC holds back the health supervisor's reboots for at most 30 min; once RAUC is idle or gone from the bus it releases the hold, reports refused with the text if the pre-install handler left a refusal, and otherwise lets the slot state decide. While RAUC owns its bus name but does not answer, the state stays unknown and the pending record blocks installs until the next restart. A write that ends good leaves the target primary and on trial, shown as "<version> starts at the next restart"; the agent does not restart by itself then.
- curl dies with the agent (`PR_SET_PDEATHSIG`), and the watcher detaches a bundle tmpfs left by an earlier agent when it starts.
- **Restart.** After a good install the agent releases the reboot hold, waits 3 s so Home Assistant sees the state, records `wallview-log shutdown --by update "update to <version>"` and runs `reboot`. "Last update" stays installing, "<version> starts at the next restart".
- **After the restart** a watcher compares `wallview-state status` with the pending record, every 10 s while the running slot is on trial (verifying) and every 60 s while the result is not settled: target slot running, good and with the pending version → good (running the target slot otherwise → failed, interrupted before it was written); target primary and on trial → waits for the restart; target still installing → unknown while RAUC is writing in the boot the pending record names (`Operation` not `idle`, or unreadable while RAUC owns its bus name), otherwise failed, interrupted while it was written; target bad with `trial-failed` → rolled back, and an install's version is held with "it failed its trial on this panel" (a "Previous version" is not held); target bad for another reason → failed (interrupted); `switched_by_golden=1` → rolled back with the detail of the golden switch; a pending record without a readable state → unknown. Without a pending record, `switched_by_golden=1` gives rolled back with the slot golden switched to, once per switch: the slot is kept in `/data/wallview/update-switched`, which is removed when the state record is valid and the flag is cleared. The watcher holds the update lock while it reads, so it never overlaps an install.
- **Result.** `/data/wallview/update-result` (`result=`, `version=`, `reason=`, `id=`) is written durably and the pending record removed. A result that settles a pending record takes the record's id, so a crash between the two writes repeats the same id; other results get 16 random hex digits. The event `esphome.wallview_update_result` carries `result`, `version`, `reason`, `result_id` and `repeat`; it is sent to a client that subscribed to Home Assistant actions when a result is new (`repeat: false`), and a result that was present when the connection started or was read from `/data` after an agent start is sent once on that connection with `repeat: true`. A call of `replay_incidents` sends the current result again with `repeat: true`, also on a connection that sent it already, so the integration gets it after it was set up late or enabled again. A failed, refused or rolled back result also goes in front of the release notes. Failed and rolled back results are incidents `update_failed` and `update_rolled_back` (warning).
- **"Previous version".** Accepted when the state is ready for a change (as for an install) and the other slot is good with a version in the record. The agent writes the pending record (`kind=previous`), holds reboots (`wallview-boot hold 900`), runs `/usr/lib/wallview/wallview-ab set-primary <slot>` and restarts as above. If `set-primary` fails, it releases the hold, removes the pending record and reports failed. When the previous version is good, the version it left is held with "it was left with Previous version". A failed trial of the previous version is reported rolled back without a hold.
- **Not in 7b:** deduplication on `result_id` and the repair issue in the integration, and the update state for the panel's "Updating…" screen (step 7c below).
- Tests: unit tests for the bundle URL, memory check, SHA-256 check, curl reasons, state parsing and every resolution; `agent/e2e/update-install.sh` runs the agent in a private namespace with a stub RAUC on a private D-Bus bus, stub `wallview-state`, `wallview-boot`, `wallview-log`, `reboot` and `wallview-ab`: refusals for size, `..` and a foreign host, SHA-256 mismatch before `InspectBundle`, a signed version that differs, a refusal of the pre-install handler, a full install with progress, manifest hash and pending record, verifying to good with the event, its repeat on a reconnect and on `replay_incidents`, a write RAUC still runs (unknown) and one cut by a restart (failed, with the pending record's id), rollback with hold and incident, "Previous version" refused, failed and done, and a golden switch reported once, repeated after an agent start and forgotten when the flag is cleared. Run it in the build VM with `sudo sh agent/e2e/update-install.sh <agent binary> <python with aioesphomeapi>`; the stub needs `dbus-daemon` and the system `python3` with `dbus` and `gi`.

### Implementation: results (step 7c)

- **Integration.** The WallView integration listens for `esphome.wallview_update_result`, maps the event's `device_id` to the panel's entry as for incidents, and drops an event whose `result_id` is not 16 lowercase hex digits or equals the last one it handled for that panel, whatever `repeat` says. `rolled back` and `failed` raise one repair issue per panel with the version and the reason; `good` clears it; `refused` and `unknown` leave it. A new failing result replaces an ignored issue and shows again. The store `wallview.updates` keeps the last id and the open issue per panel across restarts. A result the integration could not take (it was not listening yet, or the entry was disabled) comes again when it calls `replay_incidents`. Details in [`home-assistant.md`](home-assistant.md#repair-issues).
- **Panel screen.** Jakub chose the native Update screen of [`panel-ui.md`](panel-ui.md#update) (2026-12-04). The agent puts the update state on `ui.sock` (state, target version, progress, detail, last `result_id`; [`wallview-os.md`](wallview-os.md)); the screen itself is step 11 of the panel UI work, once `wallview-ui` exists. Until then the dashboard stays on while an update downloads and writes, and the boot splash shows during the restart.
- Tests: `tests/test_updates.py` for the integration (dedup of the same id, `repeat: "true"` on first sight, a new id after a restart, raising, replacing and clearing the issue, an entry not loaded, disabled or removed); `agent/e2e/update-install.sh` and `agent/e2e/ui-socket.sh` check the update state on `ui.sock`.

## Production image and development access

- CI images contain no Wi-Fi and no SSH keys. Wi-Fi comes from Improv into `/data`.
- **SSH is off in production.** Home Assistant registers ESPHome device actions without an admin restriction, so a plain "add SSH key" action would give root on the panel to any Home Assistant user, script or LLM tool, and to the kiosk's own token. Enabling SSH therefore needs a physical confirmation on the panel:
  - the action only files a request, and is refused while no API key is provisioned;
  - a native program outside the browser shows the key fingerprint and that it grants full access; the kiosk is paused while it shows, so web content cannot imitate or cover it;
  - a tap accepts; after 60 s the request is denied; at most one request per 10 minutes is shown;
  - access is visible and revocable in Home Assistant: diagnostic binary sensor "SSH access", config button "Remove SSH keys" (the removal is fsynced);
  - keys expire at the next reboot unless "keep" is chosen on the panel. Golden accepts only "keep" keys, read only (`/data` mounted `ro,noload`); without one, rescue is the message on the screen and the desk.
- Development panel: its Wi-Fi configuration and Jakub's key are copied to `/data/wallview` as a persistent key first, and a reboot proves it. Today's golden, with its built-in credentials, stays until migration step M6.

## Migration of the development panel

The panel hangs on the wall on 230 V: there is no USB and no BOOT button, so Loader mode is not available. Jakub can cut its power with the breaker. Every step that changes the panel runs under the panel lock, with Jakub's approval and an independent review.

**Rule: no step may leave the panel in a state from which only Loader mode gets it out.** Every failure has to end either in the current primary or in today's golden. Today's golden booted through the loader on 2026-12-01 (`install-panel.sh` goes through it) and brings up Wi-Fi and SSH with built-in credentials. From the rule:
- Today's golden stays in `backup` for the whole migration. A failed trial ends in it, and the boot copy is repaired by hand over SSH; there is no automatic rollback until the new golden is written.
- The panel is never sent into an unproven golden: no `wallview-boot rescue` test of a new golden, and no test that zeroes `cache` sector 0 (with `cache` unloadable the loader starts golden on every boot, so a golden that hangs would never be left).
- A new boot image is first started by kexec from the running system with `wallview.test=1`. The hardware watchdog started by the running system resets a hang, and the loader then starts the unchanged `cache`.
- A kernel that hangs before the `dw_wdt` probe on the real path is the one case the watchdog does not cover: Jakub cuts the power twice, and today's golden starts.
- In M4 and M5 mark-good is manual. A flag in the state record, set before M4 and cleared in M6, only with the state tool over SSH, makes the health service only report; installs started from the update entity honour it as well. Mark-good is then run over SSH within the 10 minutes; an early Home Assistant connection does not mark good, "Last update" stays verifying and "Last update detail" says "health passed, waiting for manual mark-good" (or which condition fails). A slot without working SSH therefore never becomes good; its trial fails by itself and ends in today's golden.
- No automatic-install blueprint runs on the development panel before M6.

#### Breaker procedure

Switch the panel on, wait, switch it off; twice. The third start is golden (an earlier one if the counter was not 0), from any state in which golden is loadable: the loader increments the counter on every start, and no slot resets it before 60 s of uptime. It is the way out of a slot that boots but cannot be reached. The wait is measured in M1 (the time from power-on until the loader has written the counter, plus a margin, and well below the 60 s of uptime plus boot time); until then it is not relied on.

Preconditions: #36 is fixed (`S05wallview-data` runs `mke2fs` whenever `/data` fails to mount, which would wipe the credentials and the RAUC status and cause a false rollback); `backup` still has the SHA-256 it had when `install-panel.sh` last booted it.

- **M0** (read only): save `recovery`, `backup`, `cache`, `misc`, `stback`, `system`, `vendor` and `metadata` to the Mac with SHA-256. Which unit the full backup in [phase 0 findings](phase0-findings.md) came from is unclear, so this is the backup that matters.
- **M1**: copy the Wi-Fi configuration and Jakub's key to `/data/wallview` as a persistent key, reboot normally, and prove that Wi-Fi and SSH come from `/data`. Way back: delete the files. Then measure the breaker procedure's timing on the legacy system: one cycle of power on, wait, off, on, and read the counter over SSH before the 60 s reset; it must be 2. The procedure then uses the measured wait with a margin.
- **M2**: write the first A/B release into slot A (`stback`), and the legacy boot image into slot B (`system`); verify both by readback. Neither is booted. The state record is created with A installed, B good and the boot image references of today's golden: B is the current system, whose init ignores `rauc.slot=` and mounts the legacy rootfs at `cache` 64 MiB, which stays untouched. This is the first write to `system`: from here on the loader's Android fallback and `wallview-boot android` no longer lead to a working Android, so Jakub confirms this step; the way back is the M0 copy of `system`.
- **M3**: kexec smoke test of slot A from the running legacy system (`rauc.slot=A wallview.test=1`): rootfs, agent, browser, Wi-Fi, SSH, the guard in test mode (`/run/wallview-guard.mode` says `test`; it reboots at 900 s unless it gets `SIGUSR2`), and the guard's log line with the timeout the kernel actually set (`feeding /dev/watchdog, timeout <n> s`), and `rauc status` answering over D-Bus. A second kexec of slot A with `wallview.deadman=1` must end in a watchdog reset. A hang resets through the running watchdog and the loader starts the legacy system. Nothing writes the counter or the state record (the state tool is a dry run under `wallview.test=1`), but `init` still writes its own log slots in `misc`: slot 1 on the switch to the rootfs (`enter_rootfs`), slot 3 on a failed start.
- **M4**: `wallview-ab set-primary A` from the legacy system, reboot, trial on the real path. The legacy system has no `rauc.slot=`, so `wallview-ab` cannot restore a booted slot after a `set-primary` exit status of 3 or more there; the manual way back below applies. If A fails (guard or watchdog reset twice; a hang before the probe needs the power cut twice), the loader starts today's golden; over SSH the saved legacy boot image goes back into `cache` 0–64 MiB, the uploaded state tool marks A bad with reason "trial failed" (so the agent later reports rolled back and holds the version), tries 0, reboot: the panel runs exactly as today. When A is good, `cache` 0–64 MiB (A's boot copy) is read back to the Mac.
- **M5**: A is good. Then a real update from a development-signed bundle into B, followed by deliberate failures that all end in today's golden: a bundle that never becomes healthy, and a trial kernel that hangs after the watchdog probe. Way back from A before that update: `wallview-ab set-primary B`. B holds the adopted legacy image; with an `init` from step 4c on, it starts the guard, and after `set-primary B` the record shows B on trial, so the guard reboots at 600 s unless B is set good: either `wallview-state --admin slot-set B status=good` before the reboot, or `wallview-state mark-good --manual` over SSH within the 10 minutes. A legacy image from before step 4c has no guard and cannot mark itself good, so the record is set to B good by hand. The update into B overwrites the legacy boot image; from then on the way back is `set-primary` between the two A/B releases, or from today's golden over SSH: `install-panel.sh` writes A's saved boot copy (or the saved legacy image; the legacy rootfs at `cache` 64 MiB stays untouched), the uploaded state tool corrects the record, tries 0, reboot.
- **M6, the new golden**, only after M5 has passed. Golden is always a boot image that has already run as the boot copy through the loader at least 5 times (the same kernel and initramfs as a slot, so the direct boot path up to the golden branch is proven), whose golden decisions passed in the build VM for every row of the table, whose rescue branch passed a kexec test with `wallview.test=1` (Wi-Fi, SSH, the decision it would take, the guard's log line with the timeout the kernel actually set), which reset in a kexec test with `wallview.deadman=1`, and which passed a kexec test without `wallview.test=1` in the row "boot copy names a good slot" (real state and counter writes; a hang there ends in the intact primary because tries is below 3). Then it is written into `backup` like the boot copy: zero sector 0, body, readback, sector 0, only from a good slot at tries 0, with the references in the state record updated after the readback. A torn write leaves golden unloadable, and the loader falls through to `cache`. It is never sent into by force. Residual risk, accepted by Jakub on 2026-12-01: golden's copy path first runs on the real path at the first failed trial after M6. Because golden starts SSH before and in parallel with the repair, and repairs are bounded by the repair counter, a bug there ends in the rescue system over SSH; only a hang before golden's SSH starts would need Loader mode, and that part of the boot is the one proven by the 5 loader boots. The image of today's golden stays on the Mac.
- Way back from any state before M6: today's golden over SSH, then `install-panel.sh` writes the saved legacy `cache` image, the state record is cleared and tries set to 0.
- Golden is written only by a good slot through the M6 rule, never by an automatic update. Its rescue message on the screen and its reading of `/data` must therefore be right before the first release.

## Implementation order

One problem per pull request:

1. This design as `docs/ota.md`.
2. Initramfs from a pinned Buildroot configuration; release-style kernel build (pinned tarball) in CI; loader interface test.
3. Kernel: `dw_wdt` start at probe, `BLK_DEV_DM`, `DM_VERITY` and the squashfs compressor built in, `watchdog.open_timeout=60`.
4. Boot side: state tool (C), `wallview-ab`, guard, init (`rauc.slot`, legacy fallback, `wallview.test=1`), golden with repair and rescue screen; tests in the build VM on loop devices.
5. Buildroot: RAUC, `system.conf`, backend, keyrings, mark-good, removal of the legacy counter resets in A/B images.
6. CI: bundle, development signing, release variant, channel files, signing on the Mac.
7. Agent: update entity, check, download, install, progress, errors, hold, previous version, update source, version reporting.
8. Migration of the development panel.
9. Production access: SSH with confirmation on the panel, golden with Wi-Fi and "keep" keys from `/data`.

Later: kexec pre-trial (optional), the radio update entity, the Home Assistant blueprint, `/data` on `userdata`, HTTP streaming, adaptive updates, dm-verity for the rootfs.

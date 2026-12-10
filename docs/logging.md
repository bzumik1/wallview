# Logging and diagnostics

Design for issue #76. After any problem on a panel it must be possible to tell what happened: a crash, a power cut, a reset by the watchdog or the health supervisor, overheating, a stuck Wi-Fi or browser, a failed update. Significant events are visible in Home Assistant too.

Status: design merged on 2026-12-02 (PR #77) and implemented. The five implementation steps of [Pull requests](#pull-requests) are PRs #83, #87, #84, #93 and #88 (merged 2026-12-03), with Home Assistant's time (#100), the reboot requester lines (#106) and the restart counters created as 0 (#110). Checked on the development panel after the install of 2026-12-04 (issue #76): the boot records, incident delivery and the agent's entities 33–40 (the incident event and the restart, incident and counter sensors) in Home Assistant; Power cuts read `unknown` until #110 was installed and counted correctly in the power cut session later that day. Live logs and the diagnostics action were tried from the Mac through the ESPHome API (aioesphomeapi), not through Home Assistant's log subscription. Not done:
- the calibration of `sysrq-b`, `reboot -f`, a kernel panic and the thermal trip and tshut ([Calibration](#calibration); the power cut was measured on 2026-12-04, readings in #76). No PMIC or CRU rule has been switched on yet; the boot record only records those registers;
- a trial reboot by `wallview-guard` is still recorded as `manual_restart by=-` (#151);
- an incident of 2026-12-04 reached Home Assistant, but the panel did not mark it delivered and Home Assistant's Last incident read `unknown` (#76); unexplained.

Issue #76 stays open.

Decisions taken (Jakub, 2026-12-02):
- Persistent logs live on `/data`, with hard caps. A partition of their own can follow once the eMMC is repartitioned (OTA migration).
- Incidents reach Home Assistant through the ESPHome API (an event entity and diagnostic entities), so they work without the WallView integration. The integration adds a diagnostics download and repair issues.
- Live logs go to Home Assistant through the ESPHome log subscription, redacted.
- Phone notifications: a blueprint the user switches on, nothing by default.

## Done when

Each criterion names the [test matrix](#test-matrix) rows that prove it.

1. **Right reason.** Every restart and every runtime fault in the matrix ends with the expected reason on the panel and in Home Assistant, at most 3 minutes after the panel is connected again (2 minutes of that is the connection grace, see [Delivery](#delivery-to-home-assistant)). Rows T1–T16, T30.
2. **No incident lost.** An incident logged at least 5 seconds before a reboot, a power cut, a Home Assistant restart or days without Home Assistant reaches Home Assistant later. Delivery is at least once and confirmed by a ping round trip; a duplicate keeps its `incident_id`. Losses are limited to three cases, counted in the diagnostics: incidents beyond the caps (100 waiting in RAM, 100 on `/data`); runtime incidents of a boot that ends while `/data` is unavailable (the restart itself is still classified from pstore at the next boot); and the repeat count of a merge window cut short by a restart (its first incident is delivered). Rows T17–T21, T29, T33, T34.
3. **Power cut.** A power cut loses at most the last 5 minutes of ordinary log lines. A line at `warning` or above reaches `/data` within about 8 seconds (one 2-second cycle, at most 5 seconds waiting for the lock behind a rotation, then `fsync`) while the immediate-flush budget lasts (12 an hour), otherwise with the next periodic flush; in either case it also survives a warm reset in pmsg. A boot record, once written, is never lost. Rows T8, T22, T23, T33.
4. **Logging cannot take the panel down.** Hard caps in RAM and on `/data`; no step of the boot, the shutdown, the reboot path or the log daemon's own loop waits for a hung `/data`; a stopped `syslogd` or `klogd` is detected and restarted; everything works without `/data` and with `/data` full. Rows T24–T26.
5. **eMMC.** The log writes, measured from the second hour of uptime against a run with logging to `/data` switched off and from the daemon's own counters, stay under 10 MiB a day in normal operation. Row T27.
6. **No secrets, no network data leaving the panel.** No log contains a secret (list in [Privacy and security](#privacy-and-security)). Log lines, incident details, OTA details and diagnostics leave the panel only redacted. Excluded on purpose, because they exist to show these values to the panel's own Home Assistant: the IP address and Dashboard URL entities, the MAC addresses in the ESPHome device info, and the node and friendly names, which Home Assistant also puts in front of every forwarded log line. Rows T31, T32, T35 and the CI scan.
7. **One command, one download.** `wallview-diag` on the panel and the diagnostics download in Home Assistant contain every section listed under [Diagnostics](#home-assistant) and stay within 60 KiB. Row T28.

## Before the implementation

The state this design started from, checked in `main` (`df4d104`) and read-only on the development panel on 2026-12-02, before the PRs above were merged. The rest of this document is the design that replaced it; the status line above says what is not done.

- BusyBox `syslogd` and `klogd` run (Buildroot's `S01syslogd`, `S02klogd`) and write `/var/log/messages`, which is `/tmp/messages` in RAM, rotated at 200 KiB with one old file. About 50 KiB after an hour, most of it SSH logins. The kernel log reaches it through `klogd`, the supervisor of PR #51 through `/dev/kmsg`. BusyBox 1.37 here has no `syslog.conf` support, no `logread`, no `fsync` applet, no nanoseconds in `date`, second-resolution time stamps without a year, and a 256-byte receive buffer, so longer lines are cut. `syslogd` creates `/dev/log` with mode 0666 and follows a symbolic link at that path.
- Our services do not use it: the kiosk, the agent and the touch daemon append to files in `/tmp`, two of them without a cap (#58). `S40wallview-network` appends to `/data/wallview/network.log`.
- Survives a reboot: `network.log`, the supervisor's `/data/wallview/health.log` (PR #51), the crash records of PR #26 (`/data/wallview/pstore/<n>`, not after a power cut), the loader's log slots in `misc` (slot 1 is rewritten on every boot, slots 2 and 3 by every rescue boot), the counters in `misc` sectors 2044–2046.
- No RTC: until NTP the clock starts at 1970 (`Jan  1 01:00:03` in the log).
- A line written to `/dev/kmsg` without a priority prefix gets `user.warn` (the default message log level 4), so at that time every supervisor announcement reached `syslogd` as a warning. The kernel runs with `ignore_loglevel`, so every printk level reaches the console record.
- How a restart happens:
  - Mainline registers the RK809 restart handler at priority 192, above PSCI (129) and `dw_wdt` (128), and the PX30 I²C driver can transfer atomically. So `reboot`, `reboot -f`, `sysrq-b`, a panic reboot and the thermal emergency reboot all reset through the PMIC (`DEV_RST`). Under the open boot chain only planned restarts do; everything else resets the SoC ([DRAM at 666 MHz on every start](dram-666-every-start.md#the-fallback)).
  - A hardware watchdog timeout is a CRU global reset that does not touch the PMIC (unless the board routes the reset output to it, which the vendor BL31 may configure in the secure GRF).
  - A power cut is a cold start of the PMIC.
  - BusyBox init runs `rcK` before it kills any process. With a plain `reboot` the watchdog feeder keeps running, so a stop script that hangs keeps the panel hanging until the power is cut. PR #51's `wallview-boot reboot` kills the feeder first, so there the hardware watchdog resets within 30 s.
- Reset sources read on the panel after an orderly reboot by the supervisor:
  - `CRU_GLB_RST_ST` (0xff2b00b4; U-Boot decodes bit 0/1 first/second global reset, 2/3 TSADC, 4/5 watchdog, 0 = power-on reset) read `0x00AA0000`, then `0x00BB0000`. No cause bit is set, and the upper half changes at run time, so something (probably the vendor BL31) writes the register. A watchdog reset does set a bit that reaches Linux (see "Calibration").
  - RK809 `ON_SOURCE` (0xf5) = `0x02`, `OFF_SOURCE` (0xf6) = `0x00`. These only change on PMIC events, so after a watchdog reset they still show the previous PMIC restart.
- The pstore console zone (PR #26) is a 512 KiB ring: after a few weeks of uptime its first lines are overwritten.

## Overview

```
kernel ──klogd──┐
services ─logger┼─▶ syslogd ─▶ /run/wallview/log/messages (own tmpfs, ≤ 2 MiB)
kmsg lines ─────┘                  │ followed by inode and offset
                                   ├──▶ wallview-log daemon ──▶ /data/wallview/log/messages* (≤ 6 MiB)
                                   │                       └──▶ /dev/pmsg0 (warnings, RAM)
                                   └──▶ agent: live logs (redacted)
wallview-event ─▶ /run/wallview/events/ ─▶ daemon copies to /data/wallview/log/incidents/
                                            agent: incidents to Home Assistant
boot: pstore, markers, counters, PMIC, CRU ─▶ wallview-log boot-record ─▶ boots ring, incidents
```

One shell script, `/usr/sbin/wallview-log`, with the entry points `boot-id`, `daemon`, `flush`, `shutdown-begin`, `shutdown`, `boot-record` and `diag`. `wallview-event` and `wallview-diag` are links to it. It runs from three places:
- `S00wallview-log` (first `rcS` script): `start` runs `boot-id`, which writes the boot identity line; `stop` (run last by `rcK`) does nothing.
- `S07wallview-log`, after `/data` (S05) and the crash records (S06, PR #26):
  - `start` computes the boot sequence, starts `boot-record` in the background and the daemon in a restart loop (pid file, like the other loops);
  - `stop` creates `/run/wallview/stopping` and runs `wallview-log shutdown --by rcK` before `S05wallview-data` unmounts `/data`;
  - `respawn`, for the health supervisor: unless `/run/wallview/stopping` exists or the loop runs, stops a daemon that the dead loop left behind and starts the loop again, without `boot-record` and without removing `stopping`.
- `/etc/inittab`: `wallview-log shutdown-begin` is the second `::shutdown:` action, after `wallview-boot arm` and before `rcK`. `post-build.sh` inserts the line with `sed` before the `rcK` line only if it is not there yet (a cached CI target or a local rebuild runs `post-build.sh` again on an edited `inittab`) and fails the build if the `rcK` line or the inserted line is missing; an overlay copy of `inittab` would silently drop the edits Buildroot makes to the file.

Redaction lives in the agent (Rust) and is used by `wallview-diag` through `wallview-agent redact`, so there is one implementation.

## Log pipeline

### `syslogd`

`/etc/default/syslogd` is sourced by `S01syslogd` for every action. It:
- sets `umask 077`;
- mounts a tmpfs of 8 MiB with mode 0700 on `/run/wallview/log` if it is not mounted;
- links `/dev/log` to `/run/wallview/log/dev-log`, so the socket that `syslogd` creates (and sets to 0666) sits in a directory only root and the `dbus` group can enter (mode 0710, group `dbus`, because `dbus-daemon` runs as user `dbus` and logs to syslog; the log files stay 0600 root);
- writes 512 to `/proc/sys/net/unix/max_dgram_qlen` before the socket exists (the value is copied into a socket when it is created), so a short stall does not block senders;
- sets `SYSLOGD_ARGS="-O /run/wallview/log/messages -s 1024 -b 1"`: at most 2 MiB in RAM, readable by root only, never squeezed by a full `/tmp`. `/var/log/messages` becomes a link to it for habit.

Other settings:
- `busybox.fragment` raises `CONFIG_FEATURE_SYSLOGD_READ_BUFFER_SIZE` to 1024 and enables `CONFIG_FSYNC`, `CONFIG_STAT` and `CONFIG_FEATURE_STAT_FORMAT`. Without `stat`, `fsync`, `timeout`, `flock`, `awk`, `logger`, `mountpoint` or `gzip` the daemon writes one line to the kernel log and does nothing else. The fragment is part of the CI cache key, so this costs one uncached rootfs build.
- `/etc/sysctl.d/wallview-log.conf` sets `kernel.dmesg_restrict = 1`: the kernel log holds BSSIDs and the boot identity, and the unprivileged users of the Chromium design (#60) and of `wallview-ui` (#63) have no reason to read it.
- Every line our tools write to `/dev/kmsg` starts with `<14>` (`user.info`), so it does not count as a warning; `wallview-boot` and `wallview-health` (PR #51) write theirs with `<13>` (`user.notice`).

### Sources

- The kiosk, the touch daemon and the agent write into a FIFO in `/run/wallview/log-pipes/` that a long-lived `logger -t <name> -p user.notice` started by their loop reads (fixes #58). The loop waits only for the service itself, so a child that inherited the service's output (such as `udhcpc` started through Improv) cannot hold the loop up, and a `logger` that died is restarted before the next start. The kiosk's stream is stripped of URL query strings and fragments before `logger`, because cog logs every page address. stderr is not mapped to `err`: programs print errors and chatter on the same stream, and an `err` would trigger immediate flushes. Until the agent logs by itself (PR 4), a `syslogd` that stalls without dying fills the FIFO and blocks the writing service until the daemon restarts `syslogd` (at most about 64 s).
- The agent logs to `/dev/log` itself with real priorities, non-blocking (`MSG_DONTWAIT`), counting what it drops, so a stalled `syslogd` can never stop it. It reports the count once the socket accepts again and writes to stderr only when `/dev/log` does not exist. `warning` is kept for real faults, because every warning takes a token of the immediate-flush budget; retries and connection chatter are `notice` or `info`.
- Unprivileged components (Chromium, cage, `wallview-ui`) cannot reach `/dev/log`. They write to a pipe of their root parent, which logs with a fixed tag and at most `notice`. The Chromium supervisor (PR #18) logs as `wallview-kiosk`, never with URL queries or fragments.
- `network.log` stays until the network script moves to `logger`; `health.log` stays as PR #51 has it.
- **Liveness:** the heartbeat (below) is also the probe. If no new line has reached the file for 60 s, the daemon sends a probe line through `timeout 2 logger`. If the probe does not appear within two cycles, or `syslogd`'s `/proc/<pid>/stat` state is `T`, the daemon kills it with SIGKILL, starts `S01syslogd` again and logs that. If a probe arrives but the heartbeat, which travels through `/dev/kmsg` and `klogd`, does not appear within the next cycle after it was written, or `klogd`'s state is `T`, the daemon restarts `S02klogd` the same way; a new `klogd` continues where the old one stopped reading. Neither is restarted once `/run/wallview/stopping` exists. Probe lines are dropped before `/data` and before the live logs.

### Persisting

The daemon never buffers log text. It follows `syslogd`'s files by inode and offset every 2 seconds: when `syslogd` rotates `messages` to `messages.0`, it reads the rest of the old inode from `messages.0` and continues with the new `messages` at offset 0. It never renames, deletes or writes `syslogd`'s files, and it copies only up to the last newline.

New bytes are appended to `/data/wallview/log/messages`:
- **periodically,** every 300 s if there are new bytes;
- **at once,** in the cycle that sees a line whose priority field is `emerg`, `alert`, `crit`, `err` or `warning`. The match is anchored on the field: `^[A-Z][a-z]{2} [ 0-9]{2} [0-9:]{8} [^ ]+ [a-z0-9]+\.(emerg|alert|crit|err|warn) `. The kernel line `wallview-tries: reset` (matched anchored on the `kernel:` tag and the kernel time stamp) also flushes at once, without taking a token and at most once per boot, so the boot's reset of the counter (`tries=0` in the next header) reaches `/data` within seconds even after a noisy start, and a power cut soon after it cannot hide it. Other immediate flushes take a token from a bucket of 12 that refills one token every 5 minutes; an immediate flush restarts the periodic timer. A burst before a hang is flushed while tokens last;
- **on request:** `wallview-log flush`, a `critical` event (it touches `/run/wallview/log/flush-now` and does not flush itself), `wallview-log shutdown`.

Every warning line and every heartbeat is also written to `/dev/pmsg0`, the pstore zone in RAM (PR #26, 128 KiB, no writer so far). It costs no eMMC write and survives a warm reset, so warnings that were still waiting for a token, and the last sign of life, are on the next boot's record.

The daemon is the only writer: other callers ask it to flush (`wallview-log flush` waits at most 6 s for the acknowledgement), and its flush child takes a lock (`flock -n`) and gives up if another flush child still holds it. A flush writes a header line, the new bytes, then `fsync`s the file:

```
@ boot=<first 8 hex of boot_id> seq=<boot sequence> tries=<boot counter> up=<uptime> utc=<ISO time or -> time=<ntp|ha|none> ino=<source inode> to=<source offset> window=<s> today=<bytes> kiosk=<bytes> day=<synced date or ->
```

- `ino` and `to` let a restarted daemon resume where the last chunk ended, but only when the header's `boot=` is the current boot: the tmpfs is new at every boot and numbers its inodes from 1 again. Otherwise the daemon starts with `messages.0` (if any) from offset 0, then `messages`. A cut can repeat or lose at most the chunk being written; the reader skips a torn last line.
- `window` is the uptime accumulated in the current budget day and `today` the bytes appended in it. Both carry over a reboot. The day starts again at 86 400 s or when the synced date changes.
- Every new or rotated file starts with a header, so the last header is always in the current file.

### Never blocking

- Every step that touches `/data` runs as a `bounded` child (PR #51: started in the background, abandoned after its limit), because BusyBox `timeout` cannot interrupt a write stuck in uninterruptible sleep.
- While an earlier child is still stuck, the daemon starts no new one; it logs that once and keeps its other duties: heartbeat, liveness probe, pmsg, spool.
- `boot-record` runs in the background and never holds up the boot. `S07wallview-log stop` and `wallview-boot reboot` call `shutdown` through `bounded`.
- Once `/run/wallview/stopping` exists, the daemon loop is not restarted (by its own loop or by PR #51's supervisor, which uses `S07wallview-log respawn`) and `syslogd` is not restarted.

### Limits on `/data`

- `/data/wallview/log/messages` is rotated at 1 MiB: gzip into `messages.1.gz.tmp`, `fsync`, shift the older files, rename, `fsync` of the directory, then truncate `messages` and write a header. All rotated files together stay under 5 MiB.
- **Daily budget:** 3 MiB appended per budget day, of which at most 1 MiB from the kiosk's tag, so a page that floods the console cannot starve the other services. Beyond the budget only lines at `warning` or above are kept, plus one line counting what was dropped.
- **Free space:** below 8 MiB free on `/data` only `warning` and above, below 2 MiB nothing except the shutdown marker, the boot ring and incidents (each at most a few KiB). A `storage_problem` incident reports it once per boot.
- **Without `/data`** (not mounted, read-only, `/run/wallview/storage-ready` of PR #69 missing, or `/data/wallview/log-off`) nothing is kept beyond `syslogd`'s 2 MiB; the daemon resumes when `/data` returns and logs how many bytes were skipped.
- **Permissions:** `/data/wallview/log` 0700, files 0600, `/run/wallview/events` 0700, `/run/wallview/last-boot` 0600, the agent's baselines in `/run/wallview/agent` 0700 with files 0600, all root. The crash records hold the same raw lines (and now pmsg), so `S06wallview-pstore` needs `umask 077` and `/data/wallview/pstore` mode 0700 (asked of PR #26).

### eMMC budget

Ordinary operation logs about 10–20 KiB an hour (to be measured without SSH sessions). A flush costs one 4 KiB data block plus journal and metadata, about 16 KiB. Periodic and immediate flushes share the timer: at most one periodic flush per 5 minutes and 12 extra an hour beyond the refill, so 288 + 288 a day in the worst case without a storm, about 9 MiB, typically 5 MiB. The byte budget caps a storm. An incident costs a few journal commits (copy, delete, history), about 60 KiB; only the first incident of a kind and cause per 10-minute window is copied to `/data` and the history is rewritten with the periodic flush, so a crash loop cannot multiply them. The daemon counts its own bytes and `fsync`s, incident files included. The loader's three log slots in `misc` already write a few MiB on every boot; that is not changed here.

## Boot identity and heartbeat

- `S00wallview-log` writes `<14>wallview-boot: id=<first 8 hex of boot_id> slot=<slot> version=<version>` to `/dev/kmsg` as the first `rcS` action, before `/data` exists. Golden and the OTA guard are asked to write the same line (OTA thread).
- `S07wallview-log start` computes the boot sequence: one more than the highest of the last boot record, the last chunk header and the previous console record. It is written with the first chunk header and the boot record.
- Every 5 minutes the daemon writes `<14>wallview-alive: id=<8 hex> seq=<n> tries=<boot counter> up=<uptime> utc=<time or -> temp=<°C> mem=<MiB available>`. It costs no eMMC write of its own (it travels with the next periodic flush). Because every heartbeat carries the id, a console record still belongs to its boot after the ring wrapped, and the last heartbeat is the last sign of life after a warm reset.
- Only root writes `/dev/kmsg`. Every console and dump pattern is anchored as `^\[ *[0-9.]+\] <exact prefix>`, so text a user process smuggles into the kernel log (a process or file name) cannot fake a line.

## Boot record

`wallview-log boot-record` runs once per boot (marker `/run/wallview/boot-recorded`), in the background from `S07wallview-log`. It decides two things about each boot that ended since the last record: **how it ended** and **who asked for it**, and combines them into one reason.

### Inputs

| Input | Read with | Belongs to the previous boot when |
|---|---|---|
| Console record | `/sys/fs/pstore/console-ramoops-0` (S06 never deletes it) | it contains a `wallview-boot:` or `wallview-alive:` line with that boot's id. An untagged record (a boot that died before `S00`) belongs to the previous boot if no boot went unrecorded and no rescue boot or kexec came in between, marked "untagged"; if boots went unrecorded, it belongs to the last of them |
| Crash dumps | `/data/wallview/pstore/<n>` whose `saved-by-boot-id` is this boot (S06 deletes saved dumps from pstore), else `/sys/fs/pstore/dmesg-*` | the dump's text contains that boot's id. An untagged dump can only come from a boot since S06 last ran: it belongs to the last unrecorded boot if there is one, else to the previous boot |
| pmsg | `/sys/fs/pstore/pmsg-ramoops-0` | its lines carry the id |
| Shutdown marker | `/data/wallview/log/shutdown` (`boot=<id> by=<who> reason=<text> up= utc=`), renamed to `shutdown.used` after reading | its `boot=` equals the previous boot's id: from the console tag, or, without a console record and with no boot unrecorded, the `boot=` of the boot ring's last line (the previous boot wrote that line about the boot before it) |
| Requester lines | `wallview-shutdown: by=<who> reason=<text>` and PR #51's `wallview-reboot:` line, which gets the same `by=` field | in the tagged console record |
| RK809 `ON_SOURCE`, `OFF_SOURCE` | `i2cget -f -y 0 0x20 0xf5 b`, `0xf6`, read only | only values that changed since the previous record count, and only after calibration |
| `CRU_GLB_RST_ST` | `devmem 0xff2b00b4 32`, bits 5:0 | only after calibration; bits newly set since the previous record, or a bit that stayed set if calibration shows it stays set across repeated resets, the ending is a sudden reset and no other bit is newly set. Nothing writes the register |
| `CRU_GLB_RST_CON` | `devmem 0xff2b00c0 32` | recorded, because calibration holds for one reset configuration |
| Boot counter, supervisor counter, proven slot | `wallview-boot status` (`misc` 2044–2046) | see unrecorded boots below |
| Rescue boots in between | header lines of `misc` log slots 2 and 3, compared with the hashes in the previous record | shows that at least one rescue boot happened, not how many |
| Last sign of life | the last `wallview-alive` line of the boot (console, else pmsg), else its last chunk header on `/data` | |
| `/data` reset | `/data/wallview/storage-reset` (PR #69) | its boot id |
| Slot and test flag | `/proc/cmdline` | |
| OTA state (later) | the OTA state tool (`metadata`) | |

Only root-owned sources count. `/dev/log` lines never decide a reason.

**Unrecorded boots.** The loader increments the boot counter on every boot, and it is reset only 60 s after the network is up. Each boot record stores the counter it saw, the heartbeat and every chunk header carry the current counter (`tries=`), and every writer of a 0 logs `wallview-tries: reset` to `/dev/kmsg` only after the 0 has been written with `fsync` (`wallview-boot confirm`, `reset` and `reboot --reset-tries`; still asked of the rescue initramfs and the OTA state tool). The daemon reads the counter afresh for every header and heartbeat. Boots that ended without a record:
- the counter now minus 1 if the previous boot reset the counter (its last chunk header or heartbeat shows `tries=0`, or its console shows the reset), else the counter now minus the counter stored in the previous record minus 1;
- at least 1 whenever a console record or dump is tagged with an id that is neither the previous boot's nor in the boot ring;
- clamped at 0 and reported as "at least N", because a reset by an older writer can be missing; values of 90 and above (the rescue hold) are ignored.

**Without `/data`** (not mounted, or `/run/wallview/storage-ready` missing), the boot record classifies from the console record, pmsg and requester lines only (the PMIC and CRU rules need the previous record, so their raw values only go into the detail), says "history unavailable" in the detail and never uses the first-start or log-history-lost rows. It keeps the boot line and the incident in `/run` and writes them to `/data` when it returns.

### How it ended

| Ending | Evidence |
|---|---|
| kernel crash | a crash dump of that boot with a `Panic#` header, or `Oops#` together with a console record without a clean last line; else an anchored `Kernel panic - not syncing` |
| hard lockup | an anchored `Watchdog detected hard LOCKUP` |
| overheating | an anchored `critical temperature reached` or `HARDWARE PROTECTION`; a TSADC bit once calibrated |
| clean restart | an anchored `reboot: Restarting system` as the last kernel line |
| power off | an anchored `reboot: Power down` |
| kexec | an anchored `kexec_core: Starting new kernel` (tests with `wallview.test=1`; no reset happened, so the PMIC and CRU values are not read) |
| forced reset | an anchored `sysrq: Resetting` |
| sudden reset | a console record of that boot without any line above: most likely the hardware watchdog; overheating is probable when the last heartbeat showed 100 °C or more |
| cold start | no console record of that boot and no rescue boot in between. The power was cut, or the record decayed; the detail says the cause was inferred and gives the last sign of life |
| unknown | a console record that cannot be attributed and no other evidence |

Refinements once calibration has measured the patterns:
- a CRU watchdog bit together with a clean restart: the restart hung after its last line;
- a sudden reset with `ON_SOURCE` changed to the cold-start pattern: a short power cut or brownout that left the DRAM readable, so a power cut, not a watchdog reset. If calibration shows that the CRU watchdog bit reaches Linux, a sudden reset with the cold-start pattern (changed or not) and no newly set watchdog bit is a power cut too; otherwise a brownout ending a boot that itself began with a cold start reads as a watchdog reset (documented limit);
- a requester, no console record and `ON_SOURCE` showing the PMIC restart pattern: a requested restart whose record decayed, not a power cut.

### Who asked

`by=` names the requester:
- `wallview-health` (the supervisor; `wallview-boot reboot` sets it only with `--health`);
- `wallview-boot` (other callers of `wallview-boot reboot`, such as `install-panel.sh`, with their reason);
- `home-assistant` (the Restart button);
- `update`, `ota-guard`, `golden` (OTA);
- `rcK` (a plain `reboot`, from `shutdown-begin` and `S07wallview-log stop`).

### Reason

The first matching row wins:

| Reason (sensor value) | Incident kind | Rule |
|---|---|---|
| first start | — | no boot ring, no tagged console record, no `storage-reset` |
| log history lost | `storage_problem` | no boot ring, but `storage-reset` exists or a tagged console record shows an earlier boot |
| kernel crash | `kernel_crash` | ending kernel crash or hard lockup; detail: the first panic line, without addresses |
| overheating | `overheating` | ending overheating, or sudden reset with a last heartbeat of 100 °C or more ("probable") |
| PMIC power fault | `pmic_fault` | a calibrated fault pattern in `OFF_SOURCE`, changed since the previous record; until calibration the raw value only goes into the detail |
| restart hung | `hung_shutdown` | a requester, then a sudden or forced reset, or a calibrated watchdog bit with a clean restart; detail: requester and reason |
| power cut during restart | `power_loss` | a requester and a cold start |
| restart by supervisor | `supervisor_restart` | `by=wallview-health`, clean restart; detail: its reason |
| restart for update | — (OTA reports it) | `by=` `update`, `ota-guard` or `golden`, clean restart; detail: the reason (a trial failure says so) |
| restart from Home Assistant | — | `by=home-assistant`, clean restart |
| manual restart | — | `by=rcK` or `wallview-boot`, or no requester with a clean restart, a power off, or a forced reset |
| test kexec | — | ending kexec |
| watchdog reset | `watchdog_reset` | sudden reset without a requester |
| power cut | `power_loss` | cold start without a requester |
| unknown | `unknown_restart` | anything else; the detail lists the raw values |

- A rescue boot in between adds "after the rescue system" to the detail and raises a `rescue_boot` incident as well.
- Unrecorded boots add "N boots ended before they were recorded". A console record or crash dump of such a boot gets its own boot line and incident (for example the kernel crash of a boot loop that ended in golden).
- Each boot record appends to `/data/wallview/log/boots` the lines of unrecorded boots first and its own line last, one line per boot: boot id, sequence, previous boot id, reason, requester, ending, detail, raw register values, pstore summary, counters, slot, version, last sign of life, the `misc` slot hashes. The file is rewritten through a temporary file, `fsync`, rename and `fsync` of the directory, and keeps the newest 100 lines (about 20 KiB). `/run/wallview/last-boot` holds the same line for the agent.
- Two counters in `/data/wallview/log/`, written the same safe way: `fault-restarts` (kernel crash, overheating, PMIC fault, restart hung, watchdog reset, unknown) and `power-cuts`. A boot record that reaches `/data` writes a missing counter as 0, so sensors 37 and 40 read 0 rather than `unknown` before the first count. Supervisor restarts are counted by the supervisor (`misc` 2045).

### Shutdown marker

`wallview-log shutdown --by <who> <reason>`:
1. writes `<14>wallview-shutdown: by=<who> reason=<reason>` to `/dev/kmsg`, which reaches the console record even if `/data` hangs;
2. writes the marker atomically (temporary file, `fsync`, rename, `fsync` of the directory), also when less than 2 MiB is free;
3. flushes the log.

It is called through `bounded`:
- by `S07wallview-log stop` with `--by rcK`, unless a marker for this boot exists;
- by `wallview-boot reboot` (PR #51) after its refusal checks and before it arms the watchdog, so a refused reboot leaves no marker and a forced reboot keeps its requester;
- by the agent's Restart button (`--by home-assistant`) and by the OTA install (`--by update`).

`wallview-log shutdown-begin` writes `wallview-shutdown: by=rcK` to `/dev/kmsg` before any stop script runs, unless this boot already has a requester line, so a hang in the stop scripts before `S07` still has a requester. In `/etc/inittab` it comes after `wallview-boot arm` (#86, which arms the hardware watchdog for every orderly shutdown, so a hung plain `reboot` is reset) and before `rcK`. The whole shutdown must then finish within the feeder's timeout (20 s with the OTA guard), so `S07wallview-log stop` waits at most about 8 s: 3 s for the marker, 3 s for the last flush, 2 s for a running flush child.

The OTA guard's `reboot(2)` and golden's repair reboots write `wallview-reboot: by=ota-guard|golden reason=<text>` to `/dev/kmsg` (OTA thread).

### Calibration

Before the classifier uses a PMIC or CRU pattern, it is measured on the panel. After each kind of reset, record `ON_SOURCE` and `OFF_SOURCE` (read twice, to rule out clear-on-read), `CRU_GLB_RST_ST`, `CRU_GLB_RST_CON`, whether a console record of the previous boot exists and its ECC summary:
- orderly `reboot`, `wallview-boot reboot`, `sysrq-b`, `reboot -f`;
- the hardware watchdog (SIGKILL of the feeder; also the U-Boot thread's test N0.3);
- a kernel panic (`sysrq-c`; also the crash records test of PR #26);
- the critical thermal trip and a hardware tshut through `kexec` device trees with lowered limits, as in `test-log.md` 2026-11-28, only after the Fable 5.2 review that thermal tests need;
- one power cut, when Jakub is at the breaker anyway (for example the OTA breaker procedure). This is required before any PMIC rule is switched on.

Measured on the development panel on 2026-12-04 (main `db2a21f`, vendor U-Boot and BL31, `CRU_GLB_RST_CON` = `0x00000001`). `CRU_GLB_RST_ST` is the boot record's read, then a read a few seconds later:

| Reset | Boot record | `ON_SOURCE` / `OFF_SOURCE` | `CRU_GLB_RST_ST` | Console record, ECC |
|---|---|---|---|---|
| `reboot` | `manual_restart`, `by=rcK`, `clean` | `0x02` / `0x00` | `0x00FF0000`, `0x00DD0000` | yes, no errors |
| watchdog (SIGKILL of the feeder) | `watchdog_reset`, `sudden` | `0x02` / `0x00` | `0x00FF0008`, `0x00DD0008` | yes, no errors; last line `watchdog did not stop!` |
| `reboot` right after the watchdog reset | `manual_restart`, `by=rcK`, `clean` | `0x02` / `0x00` | `0x00FF0000`, `0x00770000` | yes, no errors |

- `ON_SOURCE` and `OFF_SOURCE` read the same at boot and twice afterwards, so reading does not clear them, and neither a PMIC restart nor a watchdog reset changes them. They wait for the power cut.
- A watchdog reset sets bit 3 of `CRU_GLB_RST_ST`, and the bit reaches Linux. The next PMIC restart clears it, so a set bit belongs to the reset that just happened. U-Boot's table names bit 3 the second TSADC reset, so until the thermal calibration shows which bit a hardware tshut sets, bit 3 alone does not tell a watchdog reset from a tshut. The upper half keeps changing at run time; only bits 5:0 count.
- The earlier boot records of 2026-12-03 and 2026-12-04 agree: after `rcK`, `wallview-boot reboot` and the rescue system, bits 5:0 were 0. Their ECC summaries showed 1 or 2 corrected bytes, so corrected bytes after a warm restart are not a sign of a fault.
- The panel answered SSH 62 s after the feeder was killed; a plain `reboot` takes 31–35 s.
- Still to measure: `sysrq-b`, `reboot -f`, a kernel panic, the thermal trip and tshut. The power cut was measured on 2026-12-04; its readings are in #76.

Without these patterns the classifier relies on the console record, the markers and the requester lines; the PMIC and CRU values only refine it. Patterns hold only for the current vendor firmware and `CRU_GLB_RST_CON`; a mainline U-Boot or TF-A needs a new calibration.

Known gaps:
- A hardware tshut while the loader or golden runs (they do not set `CRU_GLB_RST_CON` bit 0) keeps the panel off until the power is cut, and then reads as a power cut.
- A warm-reset marker in a PMU GRF OS register would tell a power cut from a warm reset without the console record, but the vendor firmware reads some of those registers (boot mode, DRAM configuration). It is left out; it would need its own risky-change review.
- `poweroff` followed by the breaker reads as "power cut during restart"; a wall panel has no use for `poweroff`.

## Events

### `wallview-event`

The one interface every component uses to report something significant:

```
wallview-event <kind> <info|warning|critical> <detail>
```

- **Kinds:**
  - restarts (raised by the boot record): `kernel_crash`, `overheating`, `pmic_fault`, `hung_shutdown`, `supervisor_restart`, `watchdog_reset`, `power_loss`, `rescue_boot`, `unknown_restart`;
  - runtime: `network_recovery`, `browser_recovery`, `out_of_memory`, `storage_problem`, `update_failed`, `update_rolled_back`;
  - information only, never an incident: `time_step`.

  New kinds are added here first.
- It logs `<kind>: <detail>` through `logger -t wallview-event` at the matching priority and writes `/run/wallview/events/<first 8 hex of boot_id>-<uptime in centiseconds, zero-padded to 10 digits>-<pid>` through a temporary file starting with `.` and a rename. The boot id in the name keeps files of different boots apart, because early process ids and uptimes repeat from boot to boot. The file holds `kind=`, `severity=`, `boot=`, `seq=` (`-` when unknown), `up=` (seconds with two decimals, as in `/proc/uptime`), `utc=` (`YYYY-MM-DDTHH:MM:SSZ`, or `-` while the time is unknown) and `detail=` (at most 240 bytes on one line, control characters removed). The agent's own incidents use the same format and names, written by the agent itself.
- It never fails its caller and never blocks: it does no `/data` I/O, its status is always 0, and the spool holds at most 100 files. When full, the oldest 10 and the newest 90 are kept and the rest counted.

Callers:
- `wallview-health` (PR #51): network restart and SDIO reset with their outcome (`network_recovery`), browser killed (`browser_recovery`). Its reboots are reported by the boot record from the requester, not by an event, so one restart is one incident.
- the boot record: the reason of each ended boot;
- the agent: `out_of_memory` when `oom_kill` in `/proc/vmstat` grows (baseline kept in `/run`, so an agent restart does not hide one; the victim from the kernel's anchored `Out of memory: Killed process` line in `/dev/kmsg`), `storage_problem` when the `/data` file system's `errors_count` grows, OTA results (`update_failed`, `update_rolled_back`); all without the command;
- the Chromium supervisor (`docs/chromium.md` D6), all as `browser_recovery` with a fixed detail text, one incident per episode, and nothing for restarts that `wallview-health` caused:
  - `critical`: cage failing, the fallback to WebKit;
  - `warning`: crash reload, hang kill, restart for software compositing, fresh profile, browser restart after failed starts, ready-signal episode, URL-guard episode;
- the `/data` checks (#36, #69): a failed mount, a repair from backup (`storage_problem`);
- the log daemon, when the clock steps (`time_step`, see [Time](#time)).

### Incident files

- The daemon copies each `warning` and `critical` spool file to `/data/wallview/log/incidents/` within one cycle (temporary file, `fsync`, rename, `fsync` of the directory), at most 100 files (oldest 10 and newest 90 kept). Of equal incidents (kind and cause) within 10 minutes only the first is copied; the later ones stay in RAM for the agent's merge count.
- The agent never deletes. After a confirmed delivery it moves the spool file to `/run/wallview/events/delivered/`, which counts towards the spool's cap of 100. Before the move it notes what was sent, as `sent_` lines in front of the `detail=` line (written to `.<name>.sent` in the spool and renamed over the file, so the daemon never sees a half-written file or two copies):
  - `sent_id`: the `incident_id` the file was delivered under; for a file merged into a summary, the summary's id;
  - on the file whose name is that id, also `sent_count`, `sent_severity` (the highest of a summary), `sent_utc` (`occurred_utc` as sent, `-` when empty), `sent_first_boot`, `sent_first_up` and `sent_first_utc` (the first incident of a summary).

  The daemon needs no change: the history line joins all lines, so it carries them. If the notes cannot be written, the file is moved without them. An `info` file is moved there as soon as the agent has logged it, so the daemon cleans it up too; the delivered history and the replay skip `severity=info`. The daemon, under its lock, deletes the spool file and the copy, and with the next periodic flush rewrites `/data/wallview/log/delivered`, the history of the last 24 hours (at most 100 entries, 0600). When `/data` cannot be written, it still deletes the file in `/run`; the copy on `/data` is then delivered again after the next boot, with the same `incident_id`.
- At boot, `boot-record` puts every copy left in `incidents/` back into the spool. `incident_id` is the file's name (boot id, uptime, pid), so a re-queued incident keeps its id.

### Delivery to Home Assistant

The agent reads the spool every 2 seconds. Files are decoded lossily as UTF-8 and every string is cut on a character boundary. `info` events are only logged. A `warning` or `critical` event becomes an incident:
- the event entity **Incident** fires with the kind as its event type;
- the Home Assistant event `esphome.wallview_incident` carries, in `data` (never `data_template`), all as strings: `incident_id`, `kind`, `severity`, `detail`, `occurred_utc` (empty if unknown), `occurred_uptime`, `first_utc` and `first_uptime` (the first incident of a merged summary, otherwise the same as `occurred_*`), `boot_seq`, `count` and `repeat`. `occurred_utc` is the file's `utc=`, or, for an incident of this boot written before the time was known, computed from `up=` once it is known. A kind that is not in the event entity's list (a new kind the agent does not know yet) still sends the bus event and updates the sensors, but does not fire the entity, because Home Assistant rejects an event type outside the list;
- the text sensors **Last incident detail** and **Last incident** (time) are updated.

Rules:
- **Confirmation:** after the incident's frames the agent sends two `PingRequest`s, a barrier and the confirming ping. aioesphomeapi handles messages in order and Home Assistant dispatches the event to its listeners synchronously, so the `PingResponse` means the event was dispatched (the listeners' callbacks run in the next loop iteration, so only a Home Assistant that dies within that iteration loses it). Pings carry no id, so the agent counts the pings still unanswered on the connection (including its idle pings) and takes only the response in the confirming ping's position, first in, first out. The barrier keeps a single unexpected `PingResponse` from confirming a batch early: with one extra response, the response in the confirming position is at worst Home Assistant's answer to the barrier, which also comes after the frames. Nothing else in the agent sends a `PingRequest` on an API connection. A connection that breaks before the response leads to a resend with the same `incident_id`: at least once.
- **Connection grace:** in the first 120 s of a connection no incident is sent. Automations attach their triggers only late in Home Assistant's start, after the ESPHome connection is up. Two exceptions:
  - the previous connection was lost less than 5 minutes earlier without a `DisconnectRequest` (which Home Assistant sends when it stops), and either the panel's own Wi-Fi link dropped in between (`/sys/class/net/wlan0/carrier_changes` grew, or `wlan0` was missing or has a new `ifindex`, as after the supervisor's SDIO reset) or the connection ended by a timeout on the panel's side (a link that stays associated but loses packets). Home Assistant does not ping a device that keeps sending (the agent sends sensor states every 15 s), so the agent sends its own `PingRequest` after 20 s without an incoming frame, closes the connection only after 60 s without any incoming frame (`PingResponse` included) and counts that as a timeout, as it does a write that times out after 10 s (a full send buffer on a lossy link, for example with the Bluetooth proxy on); a new connection from the same peer that subscribes to states and actions while an older subscribed one is still open also counts as the older one lost by timeout, because Home Assistant gives up after 90–110 s, long before TCP does. Short sessions that do not subscribe (config flow, encryption key management) change nothing, and the older connection is never closed because of a new one. A flapping or lossy link must not starve the backlog. A crashed Home Assistant process ends the connection with a FIN or RST from its host while the link stays up, so it keeps the grace; a Home Assistant host that loses power looks like a lossy link (documented limit, covered by the integration's replay);
  - a `replay_incidents` call on the connection (the WallView integration makes it once Home Assistant has started) ends the grace at once.
- **Stopping Home Assistant:** Home Assistant sends its `DisconnectRequest` only in the last stage of its stop, up to 160 s after `homeassistant_stop`; until then the connection stays up and incidents are delivered and confirmed, but from 60 s after the stop Home Assistant starts no automation runs. The agent cannot tell such an incident from one delivered while automations were listening, and sending every incident of the last minutes again would notify twice after an ordinary restart, so it does not. Without the integration this is a documented limit; the integration counts an incident that arrived before `EVENT_HOMEASSISTANT_STARTED` or from 55 s after `EVENT_HOMEASSISTANT_STOP` as missed (see below), which covers its own `wallview_incident` event and the blueprint, not automations on the **Incident** event entity.
- **Several connections:** incidents go to every connection that subscribed to states and actions; a confirmation from any of them counts.
- **Merging:** the first incident of a kind and cause (the detail with digits removed) is sent at once. Equal incidents in the next 10 minutes (uptime clock) are counted; if the count is above 1, one summary with `count`, the first and the last time follows at the end of the window. The summary's `incident_id` is the name of the last merged file, and its confirmation moves the merged files. Incidents of an earlier boot (re-queued from `/data`) merge on the time the agent first reads them.
- **Restart without delivery:** incidents copied to `/data` are sent after the next boot, including the restart incident of a boot that never reached Home Assistant, because the boot record raises it as a copied incident too.
- **States:** key 33 is never part of the state dump on subscription, because Home Assistant does not deduplicate event states.
- **Replay** (`replay_incidents` action, used by the WallView integration): the call ends the connection's grace, so incidents still queued go out normally (key 33 fires, `repeat: "false"`). Then the agent re-sends the bus event `esphome.wallview_incident` with `repeat: "true"` for every incident already delivered in the last 24 hours (the history on `/data` and `/run/wallview/events/delivered/`). A replay never fires key 33 and never changes sensors 38 and 39. The history is re-sent at most once per connection and per 10 minutes; further calls still end the grace and return success without re-sending it. Every call also sends the current update result again (`docs/ota.md`, "Implementation: install (step 7b)"). In detail:
  - **Answer:** the action answers success at once. Its response type is status only, so Home Assistant waits for that answer but gets no data, and the caller does not use `return_response`.
  - **Who gets the re-send:** only a connection that uses the panel's API key. A call before that connection has subscribed to Home Assistant actions is kept and runs when the subscription arrives. Home Assistant registers the panel's actions before it subscribes, so the integration's call can come first.
  - **How it is sent:** the re-send runs in a worker thread, never in the connection's loop. It first waits up to 30 s for the redaction dictionary and re-sends nothing without it, and, while the clock has no time at all, up to 3 s for the time from Home Assistant, so that `delivered_utc` can count. It reads the history on `/data` with a 5 s limit (a missing or hung history leaves only `delivered/`) and the files still in `delivered/`.
  - **What is re-sent:** only entries noted as sent under their own id (`sent_id` equal to the file's name). This skips `severity=info`, files merged into a summary, files moved without notes, and history lines written before the notes existed, so a replay never sends an `incident_id` that Home Assistant has not received before. Each id goes once, history first, and a stale line does not hide a newer one with the same id.
  - **Within 24 hours:** by `delivered_utc` when that and the current time are known (an entry more than 5 minutes in the future is skipped, as recorded under a clock that was ahead), else by `delivered_up` when `delivered_boot` is this boot. Entries of an earlier boot without a time are skipped, because their age is unknown. Files still in `delivered/` are always of this boot and are sent.
  - **The data:** the event carries the data as first sent, taken from the `sent_` lines: `count`, `severity`, the first occurrence and `occurred_utc`. The detail is redacted again with the current dictionary.
  - **The 10 minutes** count for all connections together. A re-send that fails (no dictionary, or a write error, which also closes the connection) gives them back. A connection subscribed to states and Home Assistant actions that ends with a `DisconnectRequest` (Home Assistant stopping) shortens them to 60 s after the previous replay, so a second quick restart of Home Assistant still gets its replay. A failed re-send also lets the same connection call again.

## Home Assistant

Entity keys 33–40 are reserved for this work (announced in #7), and the actions use keys 41 (`diagnostics`) and 42 (`replay_incidents`):

| Key | Entity | Type | Content |
|---|---|---|---|
| 33 | Incident | event, no entity category | event types as the incident kinds |
| 34 | Last restart reason | text sensor, diagnostic | one value of the reason table |
| 35 | Last restart detail | text sensor, diagnostic | under 255 characters |
| 36 | Last restart | text sensor, timestamp, diagnostic | boot time, ISO 8601 with offset; unknown until the time is known |
| 37 | Fault restarts | sensor, `total_increasing`, diagnostic | the `fault-restarts` counter; `unknown` (missing state) when it cannot be read, because a 0 would count as a meter reset; the first boot record that reaches `/data` writes a missing counter as 0; until then the sensor is `unknown` |
| 38 | Last incident detail | text sensor, diagnostic | |
| 39 | Last incident | text sensor, timestamp, diagnostic | when it happened; for a restart, the last sign of life of the ended boot |
| 40 | Power cuts | sensor, `total_increasing`, diagnostic | the `power-cuts` counter, same rule as 37 |

- **Event entity:** Home Assistant 2026.11 supports ESPHome event entities, and their changes show in the device's logbook and history and can trigger automations, without the WallView integration. It has no entity category, because an automation whose target is the device or an area only sees entities without a category. The entity's time is when Home Assistant received the event; key 39 and `occurred_utc` say when it happened. After every reconnect or Home Assistant restart the entity changes from `unavailable` back to its last value, and the logbook shows the last event type again. Automations use the `event.received` trigger (or `not_from: unavailable`), which ignores that.
- **Live logs:** the agent implements `SubscribeLogsRequest`/`SubscribeLogsResponse`.
  - With "Subscribe to logs from the device" switched on in the panel's ESPHome options, Home Assistant asks for the level of its own logger for `homeassistant.components.esphome` (WARNING by default, CONFIG at INFO, VERY_VERBOSE at DEBUG) and writes the lines to its log, prefixed with the entry title.
  - A new request replaces the level of the earlier one; `LOG_LEVEL_NONE` stops the stream.
  - Mapping from syslog: `emerg`–`err` → ERROR, `warning` → WARN, `notice` and `info` → INFO, `debug` → DEBUG.
  - The agent follows `/run/wallview/log/messages` by inode and offset, redacts every line, and sends at most 16 KiB a second from a bounded queue that drops the oldest lines and counts them.
  - At most two subscribed connections, and only ones with the panel's API key.
  - The same stream works from a Mac with `aioesphomeapi-logs` and the API key, without SSH.
  - Lines go out as `<tag>: <message>`: the syslog time stamp, the host and `facility.priority` are dropped, because Home Assistant adds its own time and the level carries the priority. A line without the syslog prefix goes out whole as INFO.
  - The stream starts at the end of the file when the first connection subscribes; nothing is sent from before. Without a subscriber nothing is read, and nothing is read before the redaction dictionary is in place.
  - The limit is per connection, counting each line plus 32 bytes of framing. Each connection's queue holds 32 KiB. The follower reads every 250 ms and redacts only the newest lines that fit in a queue, so a log storm costs bounded CPU. Lines dropped on the way are counted per connection and in the diagnostics, and the next free token sends a WARN line `wallview-agent: N live log lines dropped, …` to that connection.
  - A third subscribing connection gets nothing until a place is free; it is tried again every 5 s, because Home Assistant subscribes only once per connection. A connection without the panel's API key gets nothing: a plaintext one, or one with the all-zero key that a panel without a key accepts for provisioning. The agent logs a refusal once per connection at `notice`. The connection loop only takes lines that are already redacted from the queue, so following the file never blocks it, voice or the Bluetooth proxy.
  - `dump_config` adds three CONFIG lines: the agent version, the limits with this connection's drops, and the time source. As on ESPHome, they are sent only when the requested level includes CONFIG. Home Assistant never asks for them; `aioesphomeapi-logs` does.
- **Diagnostics:** an ESPHome action `diagnostics` with a JSON-object response (`SupportsResponseType` ONLY). In Home Assistant it is `esphome.wallview_xxxxxx_diagnostics` (the node name with `_` for `-`) and works from Developer Tools with `return_response` even without the integration.
  - It answers from data the agent keeps cached, within 10 s (Home Assistant waits 30 s; a quick second call on the same connection comes up to 5 s later), only on connections with the panel's API key. A call within 30 s of the previous one returns the same cached answer. In detail:
    - The connection's loop never waits: the call is answered from a worker thread. At most 4 calls are answered at once and one per connection; a further call gets an error. Answers on one connection are at least 5 s apart: a quicker call waits for its turn before it takes one of the 4 places. A worker whose answer cannot be written closes the connection, so a half-written frame never stays in the stream. The answer is one frame of up to 60 KiB; while it is written, the connection's voice and Bluetooth frames wait for it (milliseconds on a healthy link).
    - Only a connection with the panel's API key gets an answer (not the all-zero provisioning key of a panel without one).
    - An answer is built at most every 30 s, and calls that arrive while it is built share it. The RAM sources (`/proc`, `/sys`, `/run`) are read directly. `/data`, the `misc` sectors and `iw` (which can hang with the Wi-Fi driver) have bounded readers of their own, each started again only once the previous one has returned. Files are opened without following a symbolic link and without waiting on a FIFO, and only regular files are read. A section whose reader has not answered within 6 s, or whose earlier reader is still stuck, holds `{"unavailable": "<reason>"}` and is listed under `unavailable`.
    - Temperatures come from a sampler that runs every 10 s from the agent's start: the current value, the maximum and its uptime, and the seconds with a CPU cooling device active.
    - A call that gets no answer within 9 s fails with an error, as does a call before the redaction dictionary is in place and a call on a connection without the panel's API key. An answer that would still be larger than 60 KiB after trimming is refused instead of sent, because it would not fit one frame.
  - The response is at most 60 KiB, because one encrypted frame holds 65535 bytes. Sections, all redacted:
    - versions, uptime, memory, temperatures (current, maximum since boot, time throttled), `oom_kill`;
    - the last 20 boot records and the last 30 incidents, with the drop counters of the spool, `incidents/` and the live log queue;
    - pstore summaries (the first panic line and the start of the backtrace, without addresses);
    - supervisor state (classes, counters, the tail of `health.log`), the tail of `network.log`;
    - `/data` state (free space, ext4 `errors_count` with first and last error time), eMMC `life_time` and `pre_eol_info`;
    - Wi-Fi signal and reconnect count, time-step history, kernel taint, the raw `misc` counters;
    - the tail of the log as far as the size allows.

    The object keys are fixed names (a test checks them); no key comes from a file. The JSON object has `format` (1), `generated`, `versions`, `system`, `restart` (the boot line's fields from `/run/wallview/last-boot`, the sensors 34–40, the counters on `/data`), `boots`, `incidents` (`waiting` in the spool, `delivered` from the history, `data_copies` with the files in `incidents/` and the count in `/data/wallview/log/incidents-dropped` when the daemon keeps one, `dropped` for the spool, the agent's queue and the live log), `crash_records`, `supervisor` (allowlisted numeric values from `/run/wallview/health`, its flag files, the tail of `health.log`), `network` (Wi-Fi link counters and signal, the tail of `network.log`), `storage` (the `/data` file system, the log files' sizes, ext4 errors, eMMC wear), `time` (source and the last 10 `time_step` events), `misc`, `log`, `unavailable` and `truncated`. Every string is redacted.

    Over the size limit, the oldest entries go first, in this order: the log, `network.log`, `health.log`, the crash records (the newest 5, oldest first), the delivered incidents, the boot records, then the waiting incidents. After that whole sections go, least important first. Every cut section is listed under `truncated`.
  - Never included: process arguments, environments, files from `/data/wallview` other than the logs above, Wi-Fi scan results.
- **WallView integration** (one config entry per panel, unique id from the MAC):
  - "Download diagnostics" on a panel's entry calls that panel's action through its ESPHome entry. It also removes the integration's own identifiers (`unique_id`, user and token ids) with `async_redact_data`, which works on key names only; the text redaction happens on the panel.
  - It listens to `esphome.wallview_incident` from setup on and keeps, in a `Store`, every `incident_id` it has seen and whether automations could catch it when it arrived: not before `EVENT_HOMEASSISTANT_STARTED` (`async_at_started`; `hass.is_running` is already true while automations are still being attached, and a start can be stopped before it finishes), and not from 55 s after `EVENT_HOMEASSISTANT_STOP`, because Home Assistant starts no automation runs from 60 s after the stop while the ESPHome connection stays open until `EVENT_HOMEASSISTANT_CLOSE`. From the stop on it saves with `async_save` in a task, not with a delayed save: in `stopping` the store writes at `EVENT_HOMEASSISTANT_FINAL_WRITE`, from `final_write` on at once, and the final-write and close stages await the task. With `async_at_started` it calls each panel's `replay_incidents` (catching `HomeAssistantError` when a panel is offline). It then fires its own event `wallview_incident` (same data, `device_id` copied, `repeat: "false"`) once for every incident no automation could catch and for every replayed id it has never seen. A panel that connects only after the start needs no second replay: it delivers its queue after the grace, while automations listen.
  - A repair issue on three fault restarts within 24 hours (from sensor 37, window kept in a `Store`), on overheating and on a kernel crash; it clears after 7 days without one.
- **Blueprint** "WallView incident notification" (`blueprints/automation/wallview/`) for a chosen panel, with a minimum severity and a notify target:
  - triggers on `esphome.wallview_incident` with `repeat: "false"` (quoted: unquoted YAML would make it a boolean that never matches the string), and on the integration's `wallview_incident` (an incident missed during Home Assistant's start or late in its stop), so each incident notifies once, apart from the rare duplicates that at-least-once delivery allows (a connection lost before the ping response, a copy re-sent after a boot because `/data` could not be written, an incident that arrived while Home Assistant was arming its automations and reached one already armed);
  - an optional trigger notifies when the panel has been unavailable for N minutes, the only sign of a panel stuck in the rescue system. For a panel that is already down when Home Assistant starts: a `homeassistant: start` trigger, a delay of N minutes, then the condition that it is still unavailable.

## Time

- Every record carries the boot id, the boot sequence, the uptime, and UTC if known. Windows (flush rate, merging, budgets) use the uptime clock.
- **Time known** means synced by NTP (`time=ntp`) or taken from Home Assistant (`time=ha`). When NTP has not synced, the agent asks Home Assistant with `GetTimeRequest` (only on encrypted connections) and keeps the offset to the uptime clock (the boot's Unix time in whole seconds in `/run/wallview/time-ha`, see `docs/wallview-os.md`). It does not set the system clock; after a shared power cut Home Assistant's clock may be unsynced too, hence the separate marking.
- **From Home Assistant**, in detail: the request, what the agent accepts and the file `/run/wallview/time-ha` (the boot's Unix time in whole seconds, mode 0600) are described in `docs/wallview-os.md`. In addition:
  - **Unsynced** means the system clock's year is below 2026 and `/run/wallview/time-synced` does not exist. UTC is then the boot time from the file plus the uptime, labelled `ha`.
  - **Only Home Assistant's own connection** asks, the encrypted one that subscribes to states, so a tool such as `aioesphomeapi-logs` never sets the time.
  - **The log daemon** reads the same file for `time=ha`.
  - **Where it is used:** sensors 36 and 39, `occurred_utc`, `utc=` in the agent's own incidents and the diagnostics. While there is no time yet, deliveries on the connection that asked wait up to 2 s for the answer (a later answer is ignored), and the replay waits up to 3 s for a time.
- **Steps:** at every heartbeat the log daemon compares the wall clock minus the uptime with the value of the previous heartbeat. A change of more than 2 s logs a `time_step` event with the step and the uptime, and the next chunk header carries the new mapping. `/run/wallview/time-synced` is written by `wallview-time-event`, the `ntpd -S` hook of the on-panel UI work (#96), on a `step` or a `stratum` below 16.
- The boot record runs before NTP, so its times start unknown. The agent fills `Last restart` (sync time minus uptime at sync) and `occurred_utc` once the time is known. For a previous-boot incident the time is "between the last sign of life and this boot", both given in the detail.

## Privacy and security

- **Never logged:** Wi-Fi passwords and PSKs, API and Noise keys, Home Assistant tokens and authorisation codes, pairing secrets, Improv credentials, URL query strings and fragments. New log lines are reviewed against this list. The kiosk start script stops putting the pairing secret and the dashboard URL on the browser's command line; that change belongs to the Chromium and panel UI work, and diagnostics never include process arguments until then.
- **On the panel** logs are raw and readable by root only (`/run/wallview/log` 0700, `/data/wallview/log` 0700, `dmesg_restrict`), because they are needed for debugging. The panel UI gets the last restart reason and time, redacted, from the agent, not the raw boot line.
- **One choke point:** every string the agent sends to Home Assistant from logs, incident details, sensors 35 and 38, OTA details ("Last update detail", `esphome.wallview_update_result`) and diagnostics goes through the same function. It removes control and invisible formatting characters (keeping line ends), redacts, removes them again, then truncates on a character boundary. Incident details are redacted when they are sent, with the dictionary of that moment.
- **Redaction**, in this order:
  1. **The panel's own values, from a runtime dictionary:**
     - Wi-Fi and Bluetooth MAC addresses and the BSSID, in every notation (colons, dashes, dots, compact, either case, BlueZ `dev_AA_BB_…`, EUI-64 inside IPv6), and the device id and node name derived from them;
     - the SSID as text, as hex, and as `wpa_cli` prints it;
     - the panel's addresses, gateway, DNS servers and DHCP domain;
     - the Home Assistant host, as text, URL-encoded and inside base64 (the frontend's `state=` parameter);
     - the eMMC CID and its separate `serial` field (with and without `0x`), device serial numbers;
     - the API key, the stored Wi-Fi PSK (64 hex characters, either case) and the agent's own Home Assistant tokens.
  2. **URLs:** query and fragment dropped, host replaced, path segments that look like tokens (webhook ids, ingress tokens, long base64url runs) replaced.
  3. **Generic patterns:** remaining IPv4 and IPv6 addresses (with zone ids and IPv4-mapped forms), MAC addresses, `Bearer …`, JWTs, hex runs longer than 64 characters (Home Assistant refresh tokens are 128), secrets named by their key, case-insensitive, in `key=value`, `key: value` and JSON `"key": "value"` form (`token`, `refresh_token`, `access_token`, `code`, `password`, `psk`, `key`, `secret`, `pairing`), SSH key fingerprints. Shorter hex strings are kept, so SHA-256 sums and boot ids stay readable.
  4. A dictionary value cut off at the end of a line (truncated by `syslogd` or a limit) counts as a match from 3 characters at a word boundary or 6 characters anywhere (a hex value of 16 digits or more, such as the CID or a PSK, from 6), the node name from 10 (`wallview-` and one more), an address once the part contains a separator (so a line ending in an HTTP status is not taken for an IPv6 address). The rest of a value at the start of a line counts from 6 characters, the node name's last 4, both only when a word ends there (the host inside base64 from 6 characters anywhere, for wrapped base64). Dictionary values shorter than 8 characters and addresses match only as whole words; an escape (`\n`, `\xHH`, `\uHHHH`, `%HH`, `%25HH`) or a terminal colour code also ends a word. A JWT or a hex run of 32 or more characters (other than 40 or 64, the SHA-1 and SHA-256 lengths) at the end of a line is replaced too, as a token cut by a limit.

  Values are replaced by markers (`<mac>`, `<ip>`, `<ipv4>`, `<ipv6>`, `<host>`, `<domain>`, `<ssid>`, `<serial>`, `<device>`, `<secret>`, `<token>`, `<jwt>`, `<hex>`, `<fingerprint>`), which later steps leave alone, so redacting twice changes nothing. Loopback and unspecified addresses, netmasks and the all-zero and broadcast MAC addresses are kept. The dictionary is rebuilt every 30 s, and values the agent has seen stay in it for the life of the process (at most 64 of each kind), so an SDIO reset or a new Wi-Fi network does not drop the old ones. The agent keeps them in `/run/wallview/agent/redact-values` (0600), which a restarted agent and `wallview-agent redact` read too; the latter adds its own reading of the sources outside `/data` (it reads `/data` itself unless that file shows the agent has read it), filters stdin to stdout line by line and cuts lines at 64 KiB. Files on `/data` are read with a 5 s limit, so a hung `/data` keeps the known values instead of blocking. The agent sends no incident before its first dictionary is in place. Not covered: SSIDs shorter than 3 bytes, the other spelling of an internationalised host (punycode or Unicode), values from before the current boot that are no longer in their sources, the `/data` values while `/data` hangs from the agent's first start on, a 40- or 64-digit cut of a longer hex token at the end of a line without a key in front (it looks like a SHA-1 or SHA-256 sum), and the first group of a foreign IPv6 address written directly after a letter (`x2001:…` cannot be told from `src:fe80::1`). Secrets named by their key also match with a quote that a limit cut off, with digits after the key name (`wep_key0`), as `pin`, and as command line options (`--password <value>`). Keys ending in `code` are always redacted for credentials (`auth_code`, `access_code`, `passcode`, `otp_code`, `pin_code` and similar), never for harmless ones (`status_code`, `exit_code`, `opcode`, `scancode`), and a bare `code` keeps only values of 1–3 digits or a lowercase word such as `unknown_error`; a `pin` keeps 1–3 digits (GPIO numbers).
- `wallview-diag` is redacted by default through `wallview-agent redact` and refuses to run without it; `--raw` shows the raw logs. It reads only an allowlist of sources.
- **Injection:**
  - `/dev/log` sits in a root-only directory; unprivileged components log through root parents with fixed tags;
  - incidents come only from the root-only spool and the boot record;
  - console and dump patterns are anchored;
  - live log lines are plain text, rate-limited and bounded.
- **Access:** the diagnostics and replay actions can be called by any Home Assistant user or automation (ESPHome actions have no admin restriction). They return only redacted, cached data, are limited as described above, and a replay never fires the event entity. The live logs, the diagnostics, the replay's re-send and the time request need a connection with the panel's API key. Limits that remain for a holder of the key: a new connection gets the cached diagnostics without the 5 s spacing (the 4 places and the 30 s cache still bound the work); a client that stops reading holds a place for up to the 10 s write timeout, after which its connection is closed (one that reads only a trickle can hold it longer, because the timeout applies to each write); and its own replays use up the shared 10 minutes, so Home Assistant's replay at start can find them taken.
- **Allowlist of the diagnostics:** the kernel command line only gives the slot, `/etc/os-release` (a link into `/usr/lib` on Buildroot, so read without `O_NOFOLLOW`) only `VERSION_ID`, the boot line only its known fields, and the supervisor state only named numeric values. The diagnostics never contain `/run/wallview/health/ssids-*` and `config` (Wi-Fi scan results and the network configuration), `wpa_supplicant.conf`, `api.key`, `url`, `pairing`, `mqtt.conf`, or the environment and command line of any process. The redaction reads some of these files, only to know what to remove.

## Test matrix

Software only unless marked. "VM" means the agent and Home Assistant 2026.11.3 in the build VM; Home Assistant tests never use Jakub's Home Assistant, and the test Home Assistant never connects to the development panel. Fixture rows run in `tests/logging/`.

| # | Scenario | How | Expected |
|---|---|---|---|
| T1 | Orderly reboot over SSH | `reboot` | manual restart |
| T2 | Restart button | the button, agent in the VM | restart from Home Assistant |
| T3 | Supervisor reboot | `wallview-boot reboot --health 1 test` | restart by supervisor, detail `test`, one incident |
| T4 | Hardware watchdog | SIGKILL of the watchdog feeder | watchdog reset |
| T5 | `sysrq-b` | `echo b > /proc/sysrq-trigger` | manual restart (forced reset) |
| T6 | Kernel panic | `sysrq-c`, S06 running first | kernel crash with the panic line |
| T7 | Hung shutdown | `wallview-boot reboot --force test` with a hanging stop script (RAM bind mount, as PR #51 test B4) | restart hung |
| T8 | Power cut | breaker, when Jakub is there anyway; until then fixture | power cut with the time off |
| T9 | Overheating | fixtures; panel only by the thermal calibration | overheating |
| T10 | Rescue boot, rollback through golden | fixtures of `misc` slots and requester lines | rescue boot added; restart for update with trial failure |
| T11 | `/data` reformatted | fixture with `storage-reset`; fixture with a tagged console and an empty `/data` | log history lost |
| T12 | Out of memory | a memory hog with `oom_score_adj` 1000 under the lock | `out_of_memory` with the hog's name |
| T13 | Unrecorded boots | fixtures: the recorded boot confirmed (`tries=0` in its last header), then one boot that died before `S07` with a tagged console record, counter now 2; the same with an untagged record; the same ending in a power cut; the recorded boot cut off by a power cut 30 s after its counter reset, also with the token bucket empty before the reset | one unrecorded boot with its own boot line and ending; the recorded boot keeps its own reason |
| T14 | Power cut during a restart | fixture: marker matching the boot ring's last line, no console record | power cut during restart |
| T15 | Hard lockup, PMIC fault | fixtures | kernel crash; PMIC power fault only with a calibrated pattern, otherwise raw value in the detail |
| T16 | First boot after the upgrade | fixture: PR #51 counters, no boot ring, no tagged console | first start |
| T17 | Wi-Fi stuck | kill `wpa_supplicant` | `network_recovery`, delivered after Wi-Fi is back |
| T18 | Browser stuck | SIGSTOP of the browser | `browser_recovery` |
| T19 | Home Assistant offline, then back | VM: stop Home Assistant, raise incidents, start it | each incident once, after the grace |
| T20 | Incident, then a reset | VM: raise an incident, `sysrq-b` 5 s later, Home Assistant reachable after the boot | the incident delivered after the boot |
| T21 | Flapping or lossy connection, Home Assistant crash | VM: Wi-Fi link loss every 60 s with 30 s gaps; packets dropped with the link associated (connections end by the agent's 60 s timeout, or Home Assistant reconnects while the old connection is still open); Home Assistant killed and restarted within 5 minutes; an idle healthy connection for an hour; a config-flow session beside the main connection; an incident sent while an idle ping is unanswered, the connection cut before the confirming response | the backlog delivered; after the crash the grace is kept; the idle connection stays up; the session changes nothing; the incident is not marked delivered and is sent again |
| T22 | Power cut during writes | VM with `cache=none`: `sysrq-b` at random points over 50 cycles of flush, rotation, marker, boot ring and counter rewrites | every synced chunk present, files parse, no stale marker accepted, no boot record lost |
| T23 | Warning just before a hang | `logger -p user.err`, then `sysrq-b` 4 s later; and 20 warnings in a burst, then `sysrq-b` | the line on `/data`; the burst on `/data` or in the next boot's pmsg record |
| T24 | Log storm | `logger` in a loop, 10 000 lines a second for 60 s | RAM at most 2 MiB, immediate flushes within the bucket, budget kept |
| T25 | `/data` full, missing, hung | a small ext4 in RAM over `/data/wallview/log`; unmounted; `fsfreeze -f` in the VM | guards hold, boot and shutdown not delayed, the daemon keeps its heartbeat, `storage_problem` once |
| T26 | `syslogd` or `klogd` stopped | SIGSTOP of `syslogd`; SIGSTOP of `klogd` | detected and restarted within 60 s plus one cycle (`klogd`: one cycle after the next heartbeat), no service blocked, no kernel line lost |
| T27 | eMMC writes | `/sys/block/mmcblk*/stat` from hour 2 to 26, against a run with `/data/wallview/log-off` | under 10 MiB a day |
| T28 | Diagnostics | after T6, T12 and T25: the download and `wallview-diag` | every section present, at most 60 KiB, redacted |
| T29 | Home Assistant restart | VM, with and without the integration: an incident right before the restart; an incident raised while Home Assistant is stopped; a slow start (STARTED more than 120 s after the connection) | at most one duplicate with the same `incident_id`; with the integration the blueprint notifies once in every case; without it, once whenever Home Assistant started within the grace |
| T30 | NTP step and no Internet | VM: `date -s` forwards and backwards; no NTP with Home Assistant reachable | one `time_step` per step, times marked `ha` |
| T31 | Redaction | canaries end to end, in the output format of the real producers (dropbear, `wpa_supplicant`, mac80211, `udhcpc`, the browser, the agent): an adversarial SSID, a MAC, a BSSID, a CID, a 16-character pairing secret, the API key, a refresh token, a URL with port, IPv6, user info and IDN | no encoding of any canary in the live stream, diagnostics, `home-assistant.log`, the recorder, the download or `wallview-diag` |
| T32 | Truncation and UTF-8 | the redaction vectors cut at every offset; a detail with multibyte characters at the 240-byte limit | no partial canary survives; no panic, the connection stays up |
| T33 | Daemon or agent killed mid-flush; daemon start in a new boot | VM | at most the torn chunk repeated, no incident lost; a new boot's log read from its start |
| T34 | Boot without `/data` | fixture and VM: `/data` not mounted, then mounted | reason from pstore with "history unavailable", never first start; boot line and incident written when `/data` returns |
| T35 | File modes | after T6, T12 and T34 | `/run/wallview/log`, `/run/wallview/events`, `/run/wallview/last-boot`, `/data/wallview/log`, `/data/wallview/pstore` and their files readable by root only |

Shell parts get stubbed tests in `tests/logging/` like `tests/health/`: classifier fixtures for every row of the ending and reason tables (including a pattern in the middle of a line, which must not match), rotation, budgets, guards, the order S06 → `boot-record`. The agent gets Rust tests for spool parsing, merging, delivery confirmation, replay, level mapping and the redaction vectors. CI scans the whole tree and the commits of each PR for addresses other than loopback, unspecified and documentation ranges, MAC addresses that are not locally administered, and `wallview-[0-9a-f]{6}`.

## Pull requests

One problem each:
1. This design (`docs/logging.md`).
2. Log pipeline: `syslogd` settings, BusyBox options, services through `logger`, `wallview-log daemon`, `S00`/`S07wallview-log`, boot identity, heartbeat, pmsg (closes #58).
3. Boot record, shutdown marker and `shutdown-begin`, `wallview-event`, incident files, `wallview-diag`, clock-step detection; calibration on the panel before its PMIC and CRU rules are switched on.
4. Agent: redaction, entities 33–40, incidents and their delivery, `out_of_memory` and storage checks, its own non-blocking syslog writer.
5. Agent: live logs, diagnostics and replay actions, time from Home Assistant.
6. Integration: diagnostics download, replay at start, repair issues, blueprint.

## Interfaces with other work

- **Reliability (PR #51):**
  - done (#103): `wallview-boot reboot <reason>` writes `<13>wallview-reboot: by=<who> reason=<reason>` (`wallview-health` with `--health`, else `wallview-boot`; control characters removed from the reason) and then runs `bounded 5 wallview-log shutdown --by <who> "<reason>"`, after the refusal checks and before arming the watchdog; without `wallview-log` (the rescue system) it skips the call;
  - done (#103): kmsg announcements with `<13>`, so they are not warnings. `S02wallview-health`'s line about a supervisor loop that exited stays a warning, because that is a fault;
  - done (#103): `wallview-boot confirm`, `reset` and `reboot --reset-tries` log `<13>wallview-tries: reset` after the reset of the boot counter has been written with `fsync`, so the boot record can count unrecorded boots; the rescue initramfs (its reset 60 s after the network is up) and the OTA state tool are still asked to do the same;
  - `wallview-event` for network restarts, SDIO resets and killed browsers; no event for its reboots;
  - done (#103): `wallview-health` watches the log daemon's loop like the kiosk and agent loops (`S07wallview-log respawn`) and leaves it alone once `/run/wallview/stopping` exists;
  - #86 arms the hardware watchdog as the first `::shutdown:` action (`wallview-boot arm`); `shutdown-begin` follows it.
- **Crash records (PR #26):** `S06wallview-pstore` stays the only writer of `/data/wallview/pstore`. The boot record reads the saved directory of this boot and the console and pmsg records that S06 leaves in pstore. The pmsg zone gets its first writer. One change is needed: `umask 077` in S06 and `/data/wallview/pstore` with mode 0700, because the copies hold raw log lines.
- **OTA (#54):**
  - keeps its `esphome.wallview_update_result` and "Last update" sensors, whose details go through the agent's redaction;
  - rollbacks and failures also become incidents;
  - updates reboot with `--by update`; the guard and golden write `wallview-reboot: by=ota-guard|golden` and the `wallview-boot:` identity line;
  - the boot record reads the A/B state once the state tool exists;
  - golden copying pstore to a `misc` slot (suggested by PR #26) would make failed boots before golden visible too.
- **Chromium (#60):** the supervisor logs through `logger -t wallview-kiosk` without URL queries or fragments; the browser, cage and their users never reach `/dev/log` or the kernel log; crash loops and the WebKit fallback go through `wallview-event`.
- **Panel UI (#63):** gets the last restart reason and time from the agent; its own output goes through its root parent.
- **Robust `/data` (#36, #69):** the daemon waits for `/run/wallview/storage-ready`; failed mounts and repairs are `storage_problem` incidents; `storage-reset` makes the next boot "log history lost".

## Way back

- `/data/wallview/log-off` stops all writes to `/data`; logs stay in RAM.
- The agent's new entities and actions are inert without data.
- Reverting an image restores the previous behaviour.
- `/data/wallview/log/` can be deleted at any time; the next boot is then "first start".

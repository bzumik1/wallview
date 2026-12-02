# Logging and diagnostics

Design for issue #76. After any problem on a panel it must be possible to tell what happened: a crash, a power cut, a reset by the watchdog or the health supervisor, overheating, a stuck Wi-Fi or browser, a failed update. Significant events are visible in Home Assistant too.

Decisions taken (Jakub, 2026-12-02):
- Persistent logs live on `/data`, with hard caps. A partition of their own can follow once the eMMC is repartitioned (OTA migration).
- Incidents reach Home Assistant through the ESPHome API (an event entity and diagnostic entities), so they work without the WallView integration. The integration adds a diagnostics download and repair issues.
- Live logs go to Home Assistant through the ESPHome log subscription, redacted.
- Phone notifications: a blueprint the user switches on, nothing by default.

## Done when

Each criterion names the [test matrix](#test-matrix) rows that prove it.

1. **Right reason.** Every restart and every runtime fault in the matrix ends with the expected reason on the panel and in Home Assistant, at most 3 minutes after the panel is connected again (2 minutes of that is the backlog grace, see [Delivery](#delivery-to-home-assistant)). Rows T1–T22.
2. **No incident lost.** An incident that was logged at least 5 seconds before a reboot, a power cut, a Home Assistant restart or days without Home Assistant reaches Home Assistant later. Delivery is confirmed by a ping round trip; the only duplicate is a reset in the milliseconds between that confirmation and the deletion of the queued file, and it carries the same `incident_id`. Rows T13–T16, T20.
3. **Power cut.** A power cut loses at most the last 5 minutes of ordinary log lines. A line at `warning` or above reaches `/data` within 10 seconds while the immediate-flush budget lasts (12 an hour), otherwise with the next periodic flush. A boot record, once written, is never lost. Rows T8, T19, T21.
4. **Logging cannot take the panel down.** Hard caps in RAM and on `/data`; every access to `/data` from the boot, the shutdown and the reboot path is bounded and never waits for a hung file system; a stopped or hung `syslogd` is detected and restarted; everything works without `/data` and with `/data` full. Rows T17, T18, T22.
5. **eMMC.** The log writes, measured from the second hour of uptime against a run with logging to `/data` switched off and from the daemon's own counters, stay under 10 MiB a day in normal operation. Row T23.
6. **No secrets, no network data leaving the panel.** No log contains a secret (list in [Privacy and security](#privacy-and-security)). Log lines, incident details and diagnostics leave the panel only redacted. Excluded on purpose: the entities that exist to show such values to the panel's own Home Assistant (IP address, Dashboard URL, the MAC addresses in the ESPHome device info). Rows T24, T25 and the CI scan.
7. **One command, one download.** `wallview-diag` on the panel and the diagnostics download in Home Assistant give the whole picture: boot records, incidents, pstore summaries, supervisor and storage state, the tail of the log.

## Today

Checked in `main` (`df4d104`) and read-only on the development panel on 2026-12-02:
- BusyBox `syslogd` and `klogd` run (Buildroot's `S01syslogd`, `S02klogd`) and write `/var/log/messages`, which is `/tmp/messages` in RAM, rotated at 200 KiB with one old file. About 50 KiB after an hour, most of it SSH logins. The kernel log reaches it through `klogd`, the supervisor of PR #51 through `/dev/kmsg`. BusyBox 1.37 here has no `syslog.conf` support, no `logread`, no `fsync` applet, second-resolution time stamps without a year, and a 256-byte receive buffer, so longer lines are cut.
- Our services do not use it: the kiosk, the agent and the touch daemon append to files in `/tmp`, two of them without a cap (#58). `S40wallview-network` appends to `/data/wallview/network.log`.
- Survives a reboot: `network.log`, the supervisor's `/data/wallview/health.log` (PR #51), the crash records of PR #26 (`/data/wallview/pstore/<n>`, not after a power cut), the loader's log slots in `misc` (slot 1 is rewritten on every boot, slots 2 and 3 by every rescue boot), the counters in `misc` sectors 2044–2046.
- No RTC: until NTP the clock starts at 1970 (`Jan  1 01:00:03` in the log).
- How a restart happens:
  - Mainline registers the RK809 restart handler at priority 192, above PSCI (129) and `dw_wdt` (128), and the PX30 I²C driver can transfer atomically. So `reboot`, `reboot -f`, `sysrq-b`, a panic reboot and the thermal emergency reboot all reset through the PMIC (`DEV_RST`).
  - A hardware watchdog timeout is a CRU global reset that does not touch the PMIC (unless the board routes the reset output to it, which the vendor BL31 may configure in the secure GRF).
  - A power cut is a cold start of the PMIC.
- Reset sources read on the panel after an orderly reboot by the supervisor:
  - `CRU_GLB_RST_ST` (0xff2b00b4; U-Boot decodes bit 0/1 first/second global reset, 2/3 TSADC, 4/5 watchdog, 0 = power-on reset) read `0x00AA0000`, then `0x00BB0000`. No cause bit is set, and the upper half changes at run time, so something (probably the vendor BL31) writes the register. Whether a watchdog or TSADC bit ever reaches Linux is unknown.
  - RK809 `ON_SOURCE` (0xf5) = `0x02`, `OFF_SOURCE` (0xf6) = `0x00`. These only change on PMIC events, so after a watchdog reset they still show the previous PMIC restart.

## Overview

```
kernel ──klogd──┐
services ─logger┼─▶ syslogd ─▶ /run/wallview/log/messages (own tmpfs, ≤ 2 MiB)
supervisor kmsg ┘                  │ followed by offset
                                   ├──▶ wallview-log daemon ──▶ /data/wallview/log/messages* (≤ 6 MiB)
                                   └──▶ agent: live logs (redacted)
wallview-event ─▶ /run/wallview/events/ ─▶ daemon copies to /data/wallview/log/incidents/
                                            agent: incidents to Home Assistant, deletes on confirmation
boot: pstore, markers, counters, PMIC, CRU ─▶ wallview-log boot-record ─▶ boots ring, incident
```

One shell script, `/usr/sbin/wallview-log`, with the entry points `daemon`, `flush`, `shutdown <reason>`, `boot-record`, `time-step` and `diag`. `wallview-event` and `wallview-diag` are links to it. `S07wallview-log` runs after `/data` (S05) and the crash records (S06, PR #26):
- `start` writes the boot identity line, starts `boot-record` in the background and the daemon in a restart loop (pid file like the other loops);
- `stop` runs `wallview-log shutdown rcK` before `S05wallview-data` unmounts `/data`.

Redaction lives in the agent (Rust) and is used by `wallview-diag` through `wallview-agent redact`, so there is one implementation.

## Log pipeline

### `syslogd`

- `/etc/default/syslogd`, which `S01syslogd` sources, sets `umask 077`, mounts a tmpfs of 8 MiB with mode 0700 on `/run/wallview/log` if it is not mounted, and sets `SYSLOGD_ARGS="-O /run/wallview/log/messages -s 1024 -b 1"`. The RAM log is then at most 2 MiB, readable by root only, and cannot be squeezed by a full `/tmp`. `/var/log/messages` becomes a link to it for habit.
- `busybox.fragment` raises `CONFIG_FEATURE_SYSLOGD_READ_BUFFER_SIZE` to 1024 and enables `CONFIG_FSYNC`. The fragment is part of the CI cache key, so this costs one uncached rootfs build.
- `/etc/sysctl.d/wallview-log.conf` raises `net.unix.max_dgram_qlen` to 512, so a short stall of `syslogd` does not block senders on `/dev/log`.
- After every start of `syslogd` the daemon sets `/dev/log` to 0600 root: today every writer runs as root, and the unprivileged users of the Chromium design (#60) and of `wallview-ui` (#63) get no way to inject lines.

### Sources

- The kiosk, the touch daemon and the network script write through `logger -t <name> -p user.notice` instead of files in `/tmp` (fixes #58). stderr is not mapped to `err`: programs print errors and chatter on the same stream, and an `err` would trigger immediate flushes.
- The agent logs to `/dev/log` itself with real priorities, non-blocking (`MSG_DONTWAIT`), counting what it drops, so a stalled `syslogd` can never stop it.
- The Chromium supervisor (PR #18) logs its own lines through `logger -t wallview-kiosk`, never with URL queries or fragments.
- `network.log` stays until the network script moves to `logger`; `health.log` stays as PR #51 has it.
- Every `wallview-log` daemon cycle checks that `syslogd` is alive and reading: its `/proc/<pid>/stat` state is not `T`, and a probe line through `timeout 2 logger` appears in the file within the next cycle. If not, the daemon kills it with SIGKILL, starts `S01syslogd` again and logs that; blocked senders then get an error instead of waiting.

### Persisting

The daemon follows `syslogd`'s files by inode and offset (like `tail -F`), every 2 seconds. When `syslogd` rotates `messages` to `messages.0`, the daemon reads the rest of the old inode from `messages.0` and continues with the new `messages` at offset 0. It never renames, deletes or writes `syslogd`'s files.

New bytes are collected in RAM and appended to `/data/wallview/log/messages`:
- **periodically,** every 300 s if there are new bytes;
- **at once,** within one cycle of a line whose priority field is `emerg`, `alert`, `crit`, `err` or `warning`. The match is anchored on the field: `^[A-Z][a-z]{2} [ 0-9]{2} [0-9:]{8} [^ ]+ [a-z0-9]+\.(emerg|alert|crit|err|warn) `. Immediate flushes come from a token bucket of 12 that refills one token every 5 minutes. A burst of errors before a hang is flushed while tokens last, and after that the bytes wait for the periodic flush;
- **on request:** `wallview-log flush` (bounded), a `critical` event (it touches `/run/wallview/log/flush-now`, it does not flush itself), `wallview-log shutdown`.

All flushes run under one lock (`flock -n` in a short retry loop, at most 5 s). A flush writes the bytes after a header line `@ boot=<first 8 hex of boot_id> seq=<boot sequence> up=<uptime> utc=<ISO time or -> synced=<yes|no> today=<bytes appended today>`, then `fsync`s the file. A cut during a flush can lose only the chunk being written; the reader skips a torn last line. `synced` is yes once NTP or Home Assistant time is known (see [Time](#time)).

### Limits on `/data`

- `/data/wallview/log/messages` is rotated at 1 MiB: gzip into `messages.1.gz.tmp`, `fsync`, rename to `messages.1.gz` (after shifting the older ones), `fsync` of the directory, then truncate `messages`. All rotated files together stay under 5 MiB, the current file under 1 MiB.
- **Daily budget:** 3 MiB appended per day, counted from the `today=` field of the last header, so a reboot does not reset it. Beyond it only lines at `warning` or above are kept, plus one line counting what was dropped.
- **Free space:** below 8 MiB free on `/data` only `warning` and above, below 2 MiB nothing except the boot ring and incidents (each at most a few KiB). A `storage_problem` incident reports it once per boot.
- **Without `/data`** (not mounted, read-only, or `/run/wallview/storage-ready` missing once #36 adds it) nothing is collected beyond what `syslogd` keeps; the daemon resumes at the current offset when `/data` returns and logs how many bytes were skipped.
- **Never blocking:** every access to `/data` from `S07wallview-log`, from `rcK` and from `wallview-boot reboot` runs through `bounded` (PR #51: run in the background, give up after the limit), because BusyBox `timeout` cannot interrupt a write stuck in uninterruptible sleep. `boot-record` runs in the background and never holds up the boot. The daemon itself may block on a hung `/data`; the supervisor sees its loop stalled and the log stays in RAM.
- **Permissions:** `/data/wallview/log` 0700, files 0600, `/run/wallview/events` 0700, all root.

### eMMC budget

Ordinary operation logs about 10–20 KiB an hour (to be measured without SSH sessions). A flush costs one 4 KiB data block plus journal and metadata, about 16 KiB. Periodic flushes are at most 288 a day (4.6 MiB) and immediate ones at most 288 a day (4.6 MiB), so the worst case without a storm is about 9 MiB, typically 5 MiB. The byte budget caps a storm. The loader's three log slots in `misc` already write a few MiB on every boot; that is not changed here.

## Boot identity and heartbeat

- `S07wallview-log start` writes `wallview-boot: id=<boot_id> seq=<n> slot=<slot> version=<version>` to `/dev/kmsg` (`seq` is one more than the last boot record). The line lands in the pstore console record, so the next boot can tell which boot a console record belongs to.
- The daemon writes `wallview-alive: up=<uptime> utc=<time or -> temp=<°C> mem=<MiB available>` to `/dev/kmsg` every 5 minutes. It costs no eMMC write of its own (it travels with the next periodic flush) and gives the last sign of life in the console record after a warm reset.
- Only root writes `/dev/kmsg`; console lines are matched anchored after the kernel time stamp (`^\[ *[0-9.]+\] wallview-`), so a process name chosen by a user cannot fake them.

## Boot record

`wallview-log boot-record` runs once per boot (marker `/run/wallview/boot-recorded`), in the background from `S07wallview-log`. It decides two things about the previous boot: **how it ended** and **who asked for it**, and combines them into one reason.

### Inputs

| Input | Read with | Note |
|---|---|---|
| The previous boot's console record | `/sys/fs/pstore/console-ramoops-0` (S06 never deletes it) | belongs to the previous boot only if it contains that boot's `wallview-boot: id=` line |
| Crash dumps of the previous boot | `/data/wallview/pstore/<n>` whose `saved-by-boot-id` is this boot (S06 deletes the dumps from pstore after saving), else `/sys/fs/pstore/dmesg-*` if S06 could not save | |
| Shutdown marker | `/data/wallview/log/shutdown` (`boot=<id> up= utc= reason=`), renamed to `shutdown.used` after reading | valid only if `boot=` is the previous boot's id |
| Reboot reason in the console | `wallview-reboot: <reason>` (PR #51) and `wallview-shutdown: <reason>` lines | |
| RK809 `ON_SOURCE`, `OFF_SOURCE` | `i2cget -f -y 0 0x20 0xf5 b`, `0xf6`, read only | a PMIC event happened; never a watchdog reset |
| `CRU_GLB_RST_ST` | `devmem 0xff2b00b4 32`, bits 5:0 only | used only for bits proven by calibration |
| `CRU_GLB_RST_CON` | `devmem 0xff2b00c0 32` | recorded with each boot, because calibration holds only for one reset configuration |
| Boot counter, supervisor counter, proven slot | `wallview-boot status` (`misc` 2044–2046) | a counter of 2 or more means boots ended before they were recorded |
| Rescue boots in between | header lines of `misc` log slots 2 and 3, compared with the hashes stored in the previous boot record | shows that at least one rescue boot happened, not how many |
| Last sign of life | the last `wallview-alive` line in the console record, else the last chunk header on `/data` | |
| Slot and test flag | `/proc/cmdline` | |
| OTA state (later) | the OTA state tool (`metadata`) | |

Only root-owned sources count. `/dev/log` lines never decide a reason.

### How it ended

| Ending | Evidence |
|---|---|
| kernel crash | a crash dump with a `Panic#` header, or an `Oops#` header together with a console record without a clean last line; else `Kernel panic - not syncing` in the console |
| hard lockup | `Watchdog detected hard LOCKUP` in the console |
| overheating | `critical temperature reached` or `HARDWARE PROTECTION` in the console; a TSADC bit in the CRU once calibrated |
| clean restart | `reboot: Restarting system` as the last kernel line |
| power off | `reboot: Power down` |
| kexec | `kexec_core: Starting new kernel` (tests with `wallview.test=1`; no reset happened, so the PMIC and CRU values are not read) |
| forced reset | `sysrq: Resetting` (manual `sysrq-b`, the supervisor's deadman) |
| sudden reset | a console record of the previous boot without any of the lines above: most likely the hardware watchdog (a hung kernel, a killed feeder), the detail lists the last lines and the last temperature |
| PMIC power fault | `OFF_SOURCE` not zero; the raw value goes into the detail |
| cold start | no console record of the previous boot and no rescue boot in between: the power was cut (or the record decayed); the detail gives the last sign of life, so how long the panel was off |
| unknown | a console record that cannot be attributed and no other evidence; the detail lists the raw values |

### Who asked

A valid shutdown marker or a console reason line gives the requester: `wallview-health` (with its reason), `home-assistant` (the Restart button), `update`, `rcK` (a plain `reboot`), or another name.

### Reason

The first matching row wins:

| Reason (sensor value) | Incident kind | Rule |
|---|---|---|
| first start | — | no boot ring, no tagged console record, `/data` new |
| log history lost | `storage_problem` | no boot ring, but a tagged console record or a counter shows earlier boots (`/data` was reformatted) |
| kernel crash | `kernel_crash` | ending kernel crash or hard lockup; detail: the first panic line, without addresses |
| overheating | `overheating` | ending overheating |
| PMIC power fault | `pmic_fault` | ending PMIC power fault |
| restart hung | `hung_shutdown` | a requester, but the ending is not a clean restart (sudden reset, cold start); detail: requester and ending |
| restart by supervisor | `supervisor_restart` | requester `wallview-health`, clean restart; detail: its reason |
| restart from Home Assistant | — | requester `home-assistant`, clean restart |
| restart for update | — (OTA reports it) | requester `update`, clean restart |
| manual restart | — | requester `rcK` or another name, or no requester with a clean restart, power off or forced reset by `sysrq-b` from a shell |
| test kexec | — | ending kexec |
| watchdog reset | `watchdog_reset` | ending sudden reset without a requester; also forced reset by the deadman |
| power cut | `power_loss` | ending cold start without a requester |
| unknown | `unknown_restart` | anything else |

- A rescue boot in between adds "after the rescue system" to the detail and raises a `rescue_boot` incident as well.
- A counter of 2 or more adds "N boots ended before they were recorded".
- Each boot appends one line to `/data/wallview/log/boots` (rewritten through a temporary file, `fsync`, rename, `fsync` of the directory; the newest 100 lines, about 20 KiB): boot id, sequence, previous boot id, reason, requester, ending, detail, raw register values, pstore summary, counters, slot, version, last sign of life, the `misc` slot hashes. `/run/wallview/last-boot` holds the same line for the agent.
- Two counters on `/data/wallview/log/`, written the same safe way: `fault-restarts` (kernel crash, overheating, PMIC fault, restart hung, watchdog reset, unknown) and `power-cuts`. Supervisor restarts are counted by the supervisor itself (`misc` 2045).

### Shutdown marker

`wallview-log shutdown <reason>` writes `wallview-shutdown: <reason>` to `/dev/kmsg` first (that reaches the console record even if `/data` hangs), flushes, then writes the marker atomically (temporary file, `fsync`, rename, `fsync` of the directory). It is called through `bounded`:
- by `S07wallview-log stop` in `rcK`, with reason `rcK`, unless a marker for this boot exists;
- by `wallview-boot reboot <reason>` (PR #51) after its refusal checks and before it arms the watchdog, so a refused reboot leaves no marker and a forced reboot keeps its reason;
- by the agent's Restart button with reason `home-assistant` and by the OTA install with `update`.

The OTA guard's `reboot(2)` and golden's repair reboots write a `wallview-reboot: <reason>` line to `/dev/kmsg` (OTA thread); without it they end as manual or unknown.

### Calibration

Before the classifier uses a PMIC or CRU pattern, it is measured on the panel. After each kind of reset, record `ON_SOURCE` and `OFF_SOURCE` (read twice, to rule out clear-on-read), `CRU_GLB_RST_ST`, `CRU_GLB_RST_CON`, whether a console record of the previous boot exists and its ECC summary:
- orderly `reboot`, `wallview-boot reboot`, `sysrq-b`, `reboot -f`;
- the hardware watchdog (SIGKILL of the feeder; the U-Boot thread's test N0.3);
- a kernel panic (`sysrq-c`; the crash records test of PR #26);
- the critical thermal trip through a `kexec` device tree with a lowered trip, as in `test-log.md` 2026-11-28, only after the Fable 5.2 review that thermal tests need;
- one power cut, when Jakub is at the breaker anyway (for example the OTA breaker procedure).

The classifier works without these patterns: it relies on the console record and the markers, and the PMIC and CRU values only refine it. Patterns hold only for the current vendor firmware and `CRU_GLB_RST_CON`; a mainline U-Boot or TF-A needs a new calibration. Known gap: a hardware tshut while the loader or golden runs (they do not set `CRU_GLB_RST_CON` bit 0) keeps the panel off until the power is cut, and then reads as a power cut.

A warm-reset marker in a PMU GRF OS register would tell a power cut from a warm reset without the console record, but the vendor firmware reads some of those registers (boot mode, DRAM configuration). It is left out; it would need its own risky-change review.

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
- It logs `<kind>: <detail>` through `logger -t wallview-event` at the matching priority and writes `/run/wallview/events/<uptime in ns>-<pid>` through a temporary file starting with `.` and a rename. The file holds `kind=`, `severity=`, `boot=`, `seq=`, `up=`, `utc=` and `detail=`, at most 240 bytes on one line, control characters removed.
- It never fails its caller and never blocks: it does no `/data` I/O, its status is always 0, and the spool holds at most 100 files. When full, the agent drops from the middle: it keeps the oldest 10 and the newest 90 and counts the rest.
- The daemon copies each `warning` and `critical` file to `/data/wallview/log/incidents/` (temporary file, `fsync`, rename) within one cycle, so it survives a reboot or a power cut. At boot, `boot-record` puts the copies left from the previous boot back into the spool.

Callers:
- `wallview-health` (PR #51): network restart and SDIO reset with their outcome (`network_recovery`), browser killed (`browser_recovery`). Its reboots are reported by the boot record from the marker, not by an event, so one restart is one incident.
- the boot record: the reason of the previous boot;
- the agent: `out_of_memory` when `oom_kill` in `/proc/vmstat` grows (the victim from the kernel's `Killed process` line, read from `/dev/kmsg`), `storage_problem` when the `/data` file system's `errors_count` grows, OTA results (`update_failed`, `update_rolled_back`), all without the command;
- the Chromium supervisor (PR #18): a crash loop, the fallback to WebKit (`browser_recovery`);
- the `/data` checks (#36, #69): a failed mount, a repair from backup (`storage_problem`);
- `ntpd -S` (`time_step`, see [Time](#time)).

### Delivery to Home Assistant

The agent reads the spool every 2 seconds. `info` events are only logged. A `warning` or `critical` event becomes an incident:
- the event entity **Incident** fires with the kind as its event type;
- the Home Assistant event `esphome.wallview_incident` carries, in `data` (never `data_template`, and all values as strings): `incident_id` (boot id prefix and spool name), `kind`, `severity`, `detail`, `occurred_utc` (empty if unknown), `occurred_uptime`, `boot_seq`, `count` and `repeat`;
- the text sensors **Last incident detail** and **Last incident** (time) are updated.

Rules:
- **Confirmation:** after the incident's frames the agent sends a `PingRequest`. Home Assistant handles messages in order, so the `PingResponse` means the event was fired. Only then is the incident marked delivered: the spool file and its copy on `/data` are deleted.
- **Backlog grace:** incidents that were waiting when a connection opened are sent 120 s after it opened. Automations attach their triggers only late in Home Assistant's start, and the ESPHome connection comes up before that, so an immediate replay after a power cut that also restarted Home Assistant would reach nobody. Incidents raised while connected are sent at once.
- **Several connections:** incidents go to every connection that subscribed to states and actions; a confirmation from any of them counts.
- **Merging:** the first incident of a kind and cause (the detail with digits removed) is sent at once. Equal incidents in the next 10 minutes (uptime clock) are counted, and one summary with `count`, the first and the last time follows at the end of the window, so the entity fires at most twice per window.
- **`repeat`:** `true` only when the WallView integration asks for a replay (see below), as in the OTA design's `esphome.wallview_update_result`. Deduplicate on `incident_id`.
- **Restart without delivery:** incidents copied to `/data` are sent after the next boot. A boot without any connection to Home Assistant still leaves its boot record; the next delivered restart incident says how many restarts went unreported (`/data/wallview/log/reported` holds the last reported boot sequence, written once per boot).
- **States:** key 33 is never part of the state dump on subscription, because Home Assistant does not deduplicate event states.

## Home Assistant

Entity keys 33–40 are reserved for this work (announced in #7):

| Key | Entity | Type | Content |
|---|---|---|---|
| 33 | Incident | event, no entity category | event types as the incident kinds |
| 34 | Last restart reason | text sensor, diagnostic | one value of the reason table |
| 35 | Last restart detail | text sensor, diagnostic | under 255 characters |
| 36 | Last restart | text sensor, timestamp, diagnostic | boot time, ISO 8601 with offset; unknown until the time is known |
| 37 | Fault restarts | sensor, `total_increasing`, diagnostic | the `fault-restarts` counter; unavailable when it cannot be read (a 0 would count as a meter reset) |
| 38 | Last incident detail | text sensor, diagnostic | |
| 39 | Last incident | text sensor, timestamp, diagnostic | when the last incident happened, not when it was delivered |
| 40 | Power cuts | sensor, `total_increasing`, diagnostic | the `power-cuts` counter |

- **Event entity:** Home Assistant 2026.11 supports ESPHome event entities, and their changes show in the device's logbook and history and can trigger automations, without the WallView integration. It has no entity category, because an automation whose target is the device or an area only sees entities without a category. The entity's time is when Home Assistant received the event; key 39 and `occurred_utc` say when it happened. After every reconnect or Home Assistant restart the entity changes from `unavailable` back to its last value, and the logbook shows the last event type again. Automations use the `event.received` trigger (or `not_from: unavailable`), which ignores that.
- **Live logs:** the agent implements `SubscribeLogsRequest`/`SubscribeLogsResponse`.
  - With "Subscribe to logs from the device" switched on in the panel's ESPHome options, Home Assistant asks for the level of its own logger for `homeassistant.components.esphome` (WARNING by default, CONFIG at INFO, VERY_VERBOSE at DEBUG) and writes the lines to its log.
  - A new request replaces the level of the earlier one; `LOG_LEVEL_NONE` stops the stream.
  - Mapping from syslog: `emerg`–`err` → ERROR, `warning` → WARN, `notice` and `info` → INFO, `debug` → DEBUG.
  - The agent follows `/run/wallview/log/messages` by offset, redacts every line, and sends at most 16 KiB a second from a bounded queue that drops the oldest lines and counts them.
  - At most two subscribed connections, and only encrypted ones.
  - The same stream works from a Mac with `aioesphomeapi-logs` and the API key, without SSH.
- **Diagnostics:** an ESPHome action `diagnostics` with a JSON-object response (`SupportsResponseType` ONLY). In Home Assistant it is `esphome.wallview_xxxxxx_diagnostics` (the node name with `_` for `-`) and works from Developer Tools with `return_response` even without the integration.
  - It answers from data the agent keeps cached, within 10 s (Home Assistant waits 30 s), at most once per 30 s, and only on encrypted connections.
  - The response is at most 60 KiB, because one encrypted frame holds 65535 bytes. Contents, all redacted:
    - versions, uptime, memory, temperatures (current, maximum since boot, time throttled), `oom_kill`;
    - the last 20 boot records and the last 30 incidents with drop counters;
    - pstore summaries (the first panic line and the start of the backtrace, without addresses);
    - supervisor state (classes, counters, the tail of `health.log`), the tail of `network.log`;
    - `/data` state (free space, ext4 `errors_count` with first and last error time), eMMC `life_time` and `pre_eol_info`;
    - Wi-Fi signal and reconnect count, time-step history, kernel taint, the raw `misc` counters;
    - the tail of the log as far as the size allows.
  - Never included: process arguments, environments, files from `/data/wallview` other than the logs above, Wi-Fi scan results.
- **WallView integration** (one config entry per panel, unique id from the MAC):
  - "Download diagnostics" on a panel's entry calls that panel's action through its ESPHome entry. It also removes the integration's own identifiers (`unique_id`, user and token ids) with `async_redact_data`, which works on key names only; the text redaction happens on the panel.
  - At Home Assistant start (`EVENT_HOMEASSISTANT_STARTED`), it calls the panel's `replay_incidents` action. The panel then re-sends the incidents of the last 24 hours with `repeat: true`, and the integration handles each `incident_id` once (kept in a `Store`).
  - A repair issue on three fault restarts within 24 hours (from sensor 37, window kept in a `Store`), on overheating and on a kernel crash; it clears after 7 days without one.
  - The blueprint "WallView incident notification" (`blueprints/automation/wallview/`) triggers on `esphome.wallview_incident` for a chosen panel, with a minimum severity, a notify target and `repeat` ignored (`"false"` as a string). An optional second trigger notifies when the panel has been unavailable for N minutes, the only sign of a panel stuck in the rescue system.

## Time

- Every record carries the boot id, the boot sequence, the uptime, and UTC if known. Windows (flush rate, merging, budgets) use the uptime clock.
- **Time known** means synced by NTP or taken from Home Assistant. When NTP has not synced, the agent asks Home Assistant with `GetTimeRequest` and keeps the offset to the uptime clock. It does not set the system clock.
- **Steps:** `S30wallview-time` starts `ntpd` with `-S "wallview-log time-step"`. On every step the script logs a `time_step` event with the uptime and the old and new time, and the next chunk header carries the new mapping.
- The boot record runs before NTP, so its times start unknown. The agent fills `Last restart` (sync time minus uptime at sync) and `occurred_utc` once the time is known. For a previous-boot incident the time is "between the last sign of life and this boot", both given in the detail.

## Privacy and security

- **Never logged:** Wi-Fi passwords and PSKs, API and Noise keys, Home Assistant tokens and authorisation codes, pairing secrets, Improv credentials, URL query strings and fragments. New log lines are reviewed against this list. The kiosk start script stops putting the pairing secret and the dashboard URL on the browser's command line; that change belongs to the Chromium and panel UI work, and diagnostics never include process arguments until then.
- **On the panel** logs are raw and readable by root only, because they are needed for debugging.
- **One choke point:** every string the agent sends to Home Assistant from logs, incident details, sensors 35 and 38, and diagnostics goes through the same function. It redacts, then removes control characters, then truncates.
- **Redaction**, in this order:
  1. **The panel's own values, from a runtime dictionary:**
     - Wi-Fi and Bluetooth MAC addresses and the BSSID, in every notation (colons, dashes, dots, compact, either case, BlueZ `dev_AA_BB_…`, EUI-64 inside IPv6), and the device id and node name derived from them;
     - the SSID as text, as hex, and as `wpa_cli` prints it;
     - the panel's addresses, gateway, DNS servers and DHCP domain;
     - the Home Assistant host, as text, URL-encoded and inside base64 (the frontend's `state=` parameter);
     - the eMMC CID and device serial numbers;
     - the API key.
  2. **URLs:** query and fragment dropped, host replaced, path segments that look like tokens (webhook ids, ingress tokens, long base64url runs) replaced.
  3. **Generic patterns:** remaining IPv4 and IPv6 addresses (with zone ids and IPv4-mapped forms), MAC addresses, `Bearer …`, JWTs, `key=value` pairs whose key names a secret (`token`, `code`, `password`, `psk`, `key`, `secret`, `pairing`), SSH key fingerprints. Hex strings in general are kept, so SHA-256 sums and boot ids stay readable.
  4. A value of the dictionary cut off at the end of a line (truncated by `syslogd` or a limit) counts as a match.
- `wallview-diag` is redacted by default through `wallview-agent redact` and refuses to run without it; `--raw` shows the raw logs. It only reads an allowlist of sources.
- **Injection:**
  - `/dev/log` is root-only;
  - incidents come only from the root-only spool and the boot record;
  - console patterns are anchored;
  - live log lines are plain text, rate-limited and bounded.
- **Access:** the diagnostics and replay actions can be called by any Home Assistant user or automation (ESPHome actions have no admin restriction); they return only redacted, cached data and are rate-limited. The world-readable API key on `/data` is #80.

## Test matrix

Software only unless marked. "VM" means the agent and Home Assistant 2026.11.3 in the build VM; Home Assistant tests never use Jakub's Home Assistant, and the test Home Assistant never connects to the development panel.

| # | Scenario | How | Expected |
|---|---|---|---|
| T1 | Orderly reboot over SSH | `reboot` | manual restart |
| T2 | Restart button | the button, agent in the VM | restart from Home Assistant (marker) |
| T3 | Supervisor reboot | `wallview-boot reboot --health 1 test` | restart by supervisor, detail `test`, one incident |
| T4 | Hardware watchdog | SIGKILL of the watchdog feeder | watchdog reset |
| T5 | `sysrq-b` | `echo b > /proc/sysrq-trigger` | manual restart (forced reset) |
| T6 | Kernel panic | `sysrq-c` with S06 running first | kernel crash with the panic line |
| T7 | Hung shutdown | `reboot` with a hanging stop script (RAM bind mount, as PR #51 test B4) | restart hung, watchdog |
| T8 | Power cut | breaker, only when Jakub is there anyway; until then VM fixture | power cut with time off |
| T9 | Overheating | VM pstore fixtures; panel only by the thermal calibration above | overheating |
| T10 | Rescue boot | VM fixtures of `misc` slots | rescue boot added |
| T11 | `/data` reformatted | VM: empty `/data` with a tagged console fixture | log history lost |
| T12 | Out of memory | a memory hog with `oom_score_adj` 1000 under the lock | `out_of_memory` with the hog's name |
| T13 | Wi-Fi stuck | kill `wpa_supplicant` | `network_recovery`, delivered after Wi-Fi is back |
| T14 | Browser stuck | SIGSTOP of the browser | `browser_recovery` |
| T15 | Home Assistant offline, then back | VM: stop Home Assistant, raise incidents, start it | each incident once, after the backlog grace |
| T16 | Reboot with undelivered incidents | VM: raise incidents with Home Assistant stopped, reboot the agent's host, start Home Assistant | each incident once |
| T17 | Log storm | `logger` in a loop, 10 000 lines a second for 60 s | RAM at most 2 MiB, immediate flushes at most 12, budget kept |
| T18 | `/data` full, missing, hung | a small ext4 in RAM over `/data/wallview/log`; unmounted; `fsfreeze -f` in the VM | guards hold, boot and shutdown not delayed, `storage_problem` once |
| T19 | Power cut during flushes | VM with `cache=none`: `sysrq-b` at random points over 50 flush, rotation and marker cycles | every synced chunk present, files parse, no stale marker accepted |
| T20 | Home Assistant restart right after an incident | VM | at most one duplicate with the same `incident_id`, integration fires once |
| T21 | Error just before a hang | `logger -p user.err`, then `sysrq-b` 10 s later | the line is on `/data` |
| T22 | `syslogd` stopped | SIGSTOP of `syslogd` | detected and restarted within two cycles, no service blocked |
| T23 | eMMC writes | `/sys/block/mmcblk*/stat` from hour 2 to 26, against a run with `/data/wallview/log-off` | under 10 MiB a day |
| T24 | Redaction | canaries end to end: an adversarial SSID, a 16-character pairing secret, the API key, a URL with port, IPv6, user info and IDN, a refresh token | no encoding of any canary in the live stream, diagnostics, `home-assistant.log`, the recorder, the download or `wallview-diag` |
| T25 | Truncation | the redaction vectors cut at every offset | no partial canary survives |
| T26 | NTP step and no Internet | VM: `date -s` forwards and backwards; no NTP with Home Assistant reachable | `time_step` logged, times from Home Assistant |
| T27 | Agent or daemon killed mid-flush | VM | no loss, no duplicate beyond T20's window |

Shell parts get stubbed tests in `tests/log/` like `tests/health/`: classifier fixtures for every row of the reason table, rotation, budgets, guards, the order S06 → `boot-record`. The agent gets Rust tests for spool parsing, merging, delivery confirmation, level mapping and the redaction vectors. CI scans `tests/` and `docs/` for addresses outside the documentation ranges, MAC addresses that are not locally administered, and `wallview-[0-9a-f]{6}`.

## Pull requests

One problem each:
1. This design (`docs/logging.md`).
2. Log pipeline: `syslogd` settings, BusyBox options, services through `logger`, `wallview-log daemon`, `S07wallview-log`, boot identity and heartbeat (closes #58).
3. Boot record, shutdown marker, `wallview-event`, incidents copied to `/data`, `wallview-diag`; calibration on the panel before its PMIC and CRU rules are switched on.
4. Agent: redaction, entities 33–40, incidents and their delivery, `out_of_memory` and storage checks, its own non-blocking syslog writer.
5. Agent: live logs, diagnostics and replay actions, time from Home Assistant.
6. Integration: diagnostics download, replay at start, repair issues, blueprint.

## Interfaces with other work

- **Reliability (PR #51):** in `wallview-boot reboot <reason>`, `bounded 5 wallview-log shutdown "<reason>"` after the refusal checks and before arming the watchdog. `wallview-event` for network restarts, SDIO resets and killed browsers; no event for its reboots. `wallview-health` watches the log daemon's loop like the kiosk and agent loops.
- **Crash records (PR #26):** `S06wallview-pstore` stays the only writer of `/data/wallview/pstore`. The boot record reads the saved directory of this boot and the console record that S06 leaves in pstore. No change to PR #26 is needed.
- **OTA (#54):** keeps its `esphome.wallview_update_result` and "Last update" sensors; rollbacks and failures also become incidents. Updates reboot with reason `update`; the guard and golden write `wallview-reboot:` lines. The boot record reads the A/B state once the state tool exists. Golden copying pstore to a `misc` slot (suggested by PR #26) would make failed boots before golden visible too.
- **Chromium (#60):** the supervisor logs through `logger` without URL queries or fragments; `/dev/log` stays outside the browser's namespace; crash loops and the WebKit fallback go through `wallview-event`.
- **Panel UI (#63):** may show the last restart reason from `/run/wallview/last-boot`.
- **Robust `/data` (#36, #69):** the daemon waits for `/run/wallview/storage-ready` once it exists; failed mounts and repairs are `storage_problem` incidents; a reformatted `/data` is "log history lost".

## Way back

- `/data/wallview/log-off` stops all writes to `/data`; logs stay in RAM.
- The agent's new entities and actions are inert without data.
- Reverting an image restores the previous behaviour.
- `/data/wallview/log/` can be deleted at any time; the next boot is then "log history lost" or "first start".

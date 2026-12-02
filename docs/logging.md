# Logging and diagnostics

Design for issue #76. After any problem on a panel it must be possible to tell what happened: a crash, a power cut, a reset by the watchdog or the health supervisor, overheating, a stuck Wi-Fi or browser, a failed update. Significant events are visible in Home Assistant too.

Decisions taken (Jakub, 2026-12-02):
- Persistent logs live on `/data`, with hard caps. A partition of their own can follow once the eMMC is repartitioned (OTA migration).
- Incidents reach Home Assistant through the ESPHome API (an event entity and diagnostic entities), so they work without the WallView integration. The integration adds a diagnostics download and repair issues.
- Live logs go to Home Assistant through the ESPHome log subscription, redacted.
- Phone notifications: a blueprint the user switches on, nothing by default.

## Done when

1. Every fault in the [test matrix](#test-matrix) ends with the right reason on the panel and in Home Assistant, at most 2 minutes after the panel is connected again.
2. No incident is lost. Home Assistant offline, Home Assistant restarting, or the panel restarting in a loop all delay an incident; none drops it. An incident fires the event entity once.
3. A power cut loses at most the last 5 minutes of ordinary log lines, and never a boot record, a warning or an error that was logged more than 5 seconds before the cut.
4. Logging cannot take the panel down: hard caps in RAM and on `/data`, every step bounded in time, and everything works without `/data` or with `/data` full.
5. Log writes to the eMMC are measured (`/sys/block/mmcblk*/stat`) and stay under 10 MiB a day in normal operation.
6. No secrets in any log. IP addresses, MAC addresses, SSIDs and the Home Assistant URL stay on the panel; everything that leaves it is redacted, checked by tests in CI.
7. One command on the panel (`wallview-diag`) and one download in Home Assistant give the whole picture.

## Today

Checked in `main` (`df4d104`) and read-only on the development panel on 2026-12-02:
- BusyBox `syslogd` and `klogd` run (Buildroot's `S01syslogd`, `S02klogd`) and write `/var/log/messages`, which is `/tmp/messages` in RAM, rotated at 200 KiB with one old file. About 50 KiB after an hour, most of it SSH logins. The kernel log reaches it through `klogd`, the supervisor of PR #51 through `/dev/kmsg`. BusyBox has no `syslog.conf` support, no `logread` and second-resolution time stamps without a year.
- Our services do not use it: the kiosk, the agent and the touch daemon append to files in `/tmp`, two of them without a cap (#58). `S40wallview-network` appends to `/data/wallview/network.log`.
- Survives a reboot: `network.log`, the supervisor's `/data/wallview/health.log` (PR #51), the crash records of PR #26 (`/data/wallview/pstore/<n>`, not after a power cut), the loader's log slots in `misc` (slot 1 is rewritten on every boot, slots 2 and 3 by every rescue boot), the counters in `misc` sectors 2044–2046.
- No RTC: until NTP the clock starts at 1970 (`Jan  1 01:00:03` in the log).
- Reset sources read on the panel after an orderly reboot by the supervisor:
  - `CRU_GLB_RST_ST` (0xff2b00b4; bit 0/1 first/second global reset, 2/3 TSADC, 4/5 watchdog, 0 = power-on reset as U-Boot decodes it) read `0x00AA0000`, then `0x00BB0000`: no cause bit, and an undocumented upper half that changes.
  - RK809 `ON_SOURCE` (0xf5) = `0x02`, `OFF_SOURCE` (0xf6) = `0x00`.
  - Mainline registers the RK809 restart handler above PSCI, so a Linux reboot resets through the PMIC, which looks like a power-on reset to the CRU. What each source shows after each kind of reset is measured in [calibration](#calibration) before the classifier trusts it.

## Overview

```
services ──logger──▶ syslogd ──▶ /var/log/messages (RAM, ≤ 2 MiB)
kernel ──klogd──────▶    │                │
                         │                ├──▶ wallview-log daemon ──▶ /data/wallview/log/ (≤ 6 MiB)
                         │                └──▶ agent: live logs to Home Assistant (redacted)
wallview-event ──────────┴──▶ /run/wallview/events/ ──▶ agent: incidents to Home Assistant
boot: pstore, CRU, PMIC, markers, counters ──▶ wallview-log boot-record ──▶ boots ring + incident
```

One shell script, `/usr/sbin/wallview-log`, with the entry points `daemon`, `flush`, `shutdown <reason>`, `boot-record` and `diag`; `wallview-event` and `wallview-diag` are links to it. `S07wallview-log` runs `boot-record` and then the daemon after `/data` (S05) and the crash records (S06, PR #26); its `stop` runs `shutdown rcK` before `S05wallview-data` unmounts `/data`.

## Log pipeline

### Sources

- The kiosk, the agent, the touch daemon and the network script write through `logger -t <name>` instead of files in `/tmp` (fixes #58). stdout is `user.info`, stderr `user.err`. The kiosk's browser output is capped by the RAM limit below; the Chromium supervisor (PR #18) logs its own lines through `logger` and strips query strings and fragments from every URL it logs.
- `network.log` stays where it is until the network script moves to `logger`; then the daemon keeps it.
- `syslogd` runs with `-s 1024 -b 1` (`/etc/default/syslogd`): at most 2 MiB in RAM even when nothing reads it.
- If `syslogd` dies, the daemon restarts it (`S01syslogd start`) and logs that.

### Persisting

The daemon checks `/var/log/messages` every 5 s:
- **Periodic:** every 300 s if there are new lines.
- **At once:** within 5 s of a line at `warning` or higher (the daemon greps the new bytes for `\.(emerg|alert|crit|err|warn)`), at most one such flush per 30 s.
- **On request:** `wallview-log flush`, `wallview-event` with severity `critical`, and `wallview-log shutdown`.

A flush renames `messages` to `messages.flushing`. BusyBox `syslogd` reopens its file at most a second later, so after 2 s the daemon appends the renamed file, and `messages.0` first if `syslogd` rotated in the meantime, to `/data/wallview/log/messages`, calls `fsync` and deletes the copy in RAM. Each appended chunk starts with a header line: `@ boot=<first 8 hex of boot_id> up=<uptime> utc=<ISO time or -> synced=<yes|no>`. `synced` is yes once the year is at least the build year, so a reader can place lines written before NTP.

### Limits on `/data`

- `/data/wallview/log/messages` is rotated at 1 MiB into `messages.1.gz` … `messages.N.gz`; all of them together stay under 6 MiB. At typical volumes that is weeks.
- Daily budget: once 8 MiB have been appended since the boot or since the last midnight with synced time, only lines at `warning` or higher are kept, plus one line counting what was dropped.
- Free space: below 8 MiB free on `/data` only `warning` and higher are written, below 2 MiB only the boot ring. An incident `storage_problem` reports it once per boot.
- Without `/data` (not mounted, read-only, or `/run/wallview/storage-ready` missing once #36 adds it) the daemon keeps everything in RAM and retries every cycle. Nothing blocks a boot or a service: every write runs bounded (`timeout 10`), and a failed write keeps the RAM copy for the next cycle.
- Permissions: `/data/wallview/log` and `/run/wallview/events` are 0700 root.

### eMMC budget

Ordinary operation logs about 10–20 KiB an hour (measured volume without SSH sessions to follow). A periodic flush costs one 4 KiB data block plus journal and metadata, about 16 KiB: 288 a day is about 4.6 MiB, below the 10 MiB target. The loader's three log slots in `misc` already write a few MiB on every boot; that is not changed here. The test matrix measures the real number.

## Boot record

`wallview-log boot-record` runs once per boot from `S07wallview-log` (marker `/run/wallview/boot-recorded`) and decides how the previous boot ended.

### Inputs

| Input | Read with | Survives |
|---|---|---|
| Shutdown marker `/data/wallview/log/shutdown` (`boot=<id> utc= up= reason=`), written by `wallview-log shutdown <reason>` | file | everything except a cut before it was written |
| pstore: dmesg dumps (`Kernel panic`, `Oops`, lockup lines), the previous console log and its last lines: `wallview-reboot: <reason>` (written to `/dev/kmsg` by `wallview-boot reboot`), `reboot: Restarting system`, thermal lines, the supervisor's deadman lines | `/sys/fs/pstore` after S06 | warm resets, not a power cut, not a rescue boot in between |
| `CRU_GLB_RST_ST` | `devmem 0xff2b00b4 32` | resets that do not go through the PMIC, if the firmware leaves it alone |
| RK809 `ON_SOURCE`, `OFF_SOURCE` | `i2cget -f -y 0 0x20 0xf5`, `0xf6` (read only) | everything; meaning to be calibrated |
| Boot counter, supervisor counter, proven slot | `wallview-boot status` (`misc` 2044–2046) | everything |
| Slot and test flag | `/proc/cmdline` | |
| Rescue boots since the last primary boot | header lines of `misc` log slots 2 and 3, compared with the hashes stored in the previous boot record | everything |
| Last sign of life | the last chunk header in `/data/wallview/log/messages` | everything |
| OTA state (later) | the OTA state tool (`metadata`) | everything |

Only root-owned sources count. `/dev/log` is writable by every user, so nothing in `messages` decides a reason.

### Classification

The first matching row wins:

| Reason | Event type | Evidence |
|---|---|---|
| kernel crash | `kernel_crash` | a pstore dmesg dump; the detail is its first panic or oops line |
| overheating | `overheating` | thermal critical lines in the previous console log, or a TSADC bit in the CRU |
| restart by supervisor | `supervisor_restart` | `wallview-reboot:` line or shutdown marker with a reason from `wallview-health`; the detail is that reason |
| restart from Home Assistant | (none) | marker or console reason `home-assistant` |
| restart for update | (none, OTA reports it) | marker or console reason `update` |
| manual restart | (none) | marker `rcK` without another reason |
| watchdog reset | `watchdog_reset` | a watchdog bit in the CRU, or a console log that ends without a clean line after a deadman or hung-shutdown line; once calibrated, the PMIC pattern of a watchdog reset |
| power cut | `power_loss` | no marker, no console log from the previous boot, and the PMIC pattern of a cold start; the detail gives the last sign of life, so how long the panel was off |
| rescue boot | `rescue_boot` | added to any of the above when the loader started golden in between |
| unknown | `unknown_restart` | none of the above; the detail lists the raw values |
| first start | (none) | no earlier boot record |

Each boot appends one line to `/data/wallview/log/boots` (the newest 100 lines are kept, about 20 KiB): boot id, previous boot id, reason, detail, raw register values, pstore summary, counters, slot, version, last sign of life. `/run/wallview/last-boot` holds the same line for the agent. Unexpected reasons (crash, overheating, watchdog, power cut, unknown, rescue) increment `/data/wallview/log/unexpected-restarts`.

### Shutdown marker

`wallview-log shutdown <reason>` flushes, then writes the marker atomically (temporary file, `fsync`, rename, `fsync` of the directory). It runs bounded and is called by:
- `S07wallview-log stop`, as part of `rcK`, with reason `rcK`, unless a marker for this boot exists;
- `wallview-boot reboot <reason>` (PR #51) before it reboots, so supervisor and forced reboots leave a reason even if `rcK` is skipped or hangs;
- the agent's Restart button with reason `home-assistant`, and the OTA install with `update`.

### Calibration

Before the classifier uses the CRU and PMIC values, the matrix below records them after each kind of reset: orderly `reboot`, `wallview-boot reboot`, `sysrq-b`, hardware watchdog (SIGKILL of the feeder), kernel panic (`sysrq-c`), and one power cut when Jakub happens to be at the breaker. Until a pattern is measured the classifier ignores that source and says so in the detail. The crash records test (PR #26) and the U-Boot thread's watchdog test already cause some of these resets; they are asked in #7 to note the three values afterwards.

## Events

### `wallview-event`

The one interface every component uses to report something significant:

```
wallview-event <kind> <info|warning|critical> <detail>
```

- `kind` is one of: `network_recovery`, `browser_recovery`, `supervisor_restart`, `storage_problem`, `update_failed`, `update_rolled_back`, `kernel_crash`, `overheating`, `watchdog_reset`, `power_loss`, `rescue_boot`, `unknown_restart`. New kinds are added here first.
- It logs `<kind>: <detail>` through `logger -t wallview-event` at the matching priority and writes one file into `/run/wallview/events/` (`kind=`, `severity=`, `boot=`, `up=`, `utc=`, `detail=` with at most 240 bytes on one line, written to a temporary name and renamed).
- `critical` also triggers a flush.
- It never fails its caller and never blocks: exit status 0, bounded by `timeout 5`, at most 100 files in the spool (the oldest are dropped and counted).

Callers:
- `wallview-health` (PR #51): network restart and SDIO reset with their outcome (`network_recovery`), browser killed (`browser_recovery`), reboot (`supervisor_restart`, plus the shutdown marker);
- the boot record: the reason of the previous boot;
- the Chromium supervisor (PR #18): a crash loop, the fallback to WebKit;
- the `/data` checks (#36, #69): a failed mount, a repair from backup (`storage_problem`);
- the agent itself, for OTA results (`update_failed`, `update_rolled_back`), without the command.

### Delivery to Home Assistant

The agent reads the spool every 2 s. `info` events are logged only. `warning` and `critical` events become incidents:
- the event entity **Incident** fires with the kind as its event type;
- the Home Assistant event `esphome.wallview_incident` carries `incident_id` (boot id + sequence), `kind`, `severity`, `detail`, `occurred_utc`, `occurred_uptime` and `repeat`, for the blueprint and the integration;
- the text sensor **Last incident detail** takes the detail.

An incident is delivered once it was written to a Home Assistant connection that has subscribed to states and actions; until then it waits, through any number of reconnects within the boot. The agent keeps the delivered ids in `/run`, so an agent restart does not repeat them. Across a reboot the boot record speaks for the boot that ended. If the previous boot's incident never reached Home Assistant (no connection during a whole boot), the next boot record's detail says how many restarts went unreported: the agent writes the boot id it last reported to `/data/wallview/log/reported`, once per boot.

Equal incidents within 10 minutes (same kind and detail) are merged into one with a count, so a flapping Wi-Fi cannot flood the logbook.

## Home Assistant

Entity keys 33–40 are reserved for this work (announced in #7):

| Key | Entity | Type | Content |
|---|---|---|---|
| 33 | Incident | event, diagnostic | event types as the kinds above |
| 34 | Last restart reason | text sensor, diagnostic | one of the reasons of the classification table |
| 35 | Last restart detail | text sensor, diagnostic | under 255 characters |
| 36 | Last restart | text sensor, timestamp, diagnostic | boot time in UTC, unknown until the clock is synced |
| 37 | Unexpected restarts | sensor, `total_increasing`, diagnostic | the counter above; Home Assistant's statistics give restarts per day or week |
| 38 | Last incident detail | text sensor, diagnostic | |
| 39–40 | reserved | | |

- **Event entity:** Home Assistant 2026.11 supports ESPHome event entities natively. Each event shows in the device's logbook and history and can trigger automations, without the WallView integration.
- **Live logs:** the agent implements `SubscribeLogsRequest`/`SubscribeLogsResponse`. With "Subscribe to logs from the device" switched on in the panel's ESPHome options, Home Assistant asks for the level its own logger has for `homeassistant.components.esphome` (warnings by default) and writes the lines to its log. The agent follows `/var/log/messages` like `tail -F`, maps the syslog priority to the ESPHome level, redacts every line and sends at most 50 lines a second, counting what it drops. `dump_config` sends a short summary (version, slot, last restart reason, uptime). The same stream works from a Mac with `aioesphomeapi-logs` and the API key, without SSH.
- **Diagnostics:** an ESPHome action `diagnostics` with a JSON response, which Home Assistant 2026.11 supports (`esphome.<node>_diagnostics` with `return_response`). The response is at most 60 KiB, because one encrypted frame holds 65535 bytes: versions, uptime, memory, temperatures, the last 20 boot records, the last 30 incidents, supervisor and OTA state, and the tail of the log, all redacted.
- **WallView integration:**
  - "Download diagnostics" on its config entry calls that action for every WallView panel and redacts again with `async_redact_data`;
  - a repair issue on three unexpected restarts within 24 hours, on overheating and on a kernel crash; it clears after 7 days without one;
  - a blueprint "WallView incident notification" (`blueprints/automation/wallview/`), triggered by `esphome.wallview_incident` for a chosen panel, with a minimum severity and a notify target.

## Time

Every record carries the boot id, the uptime and the UTC time if the clock is synced. The boot record's `Last restart` and every unsynced time are filled in once the clock is synced: the agent computes them as sync time minus uptime at sync. In Home Assistant the event entity's time is when Home Assistant received it; `occurred_utc` in the event data is when it happened.

## Privacy and security

- **Never logged:** Wi-Fi passwords, API keys, Home Assistant tokens, pairing secrets, URL query strings and fragments. Code review checks every new log line against this list; tests grep the logs of a VM run for known test secrets.
- **On the panel** logs are raw (root only), because they are needed for debugging.
- **Redacted everywhere outside the panel** (live logs, diagnostics, `wallview-diag --redact` for pasting into an issue): IPv4 and IPv6 addresses, MAC addresses, the SSID from the Wi-Fi configuration, host names and URLs (scheme and path kept, host replaced), the device id and node name, SSH key fingerprints, anything that looks like a token (long base64 or hex strings, `Bearer`). One redaction table, shared by the agent (Rust) and `wallview-diag` (shell), with the same test vectors in CI for both.
- **Injection:** any local process can write to `/dev/log`, so syslog lines never decide a reason or create an incident; incidents come only from the root-only spool. Live log lines are sent as plain text and rate-limited.

## Test matrix

| Scenario | How (software only unless marked) | Expected |
|---|---|---|
| Orderly reboot over SSH | `reboot` | manual restart |
| Restart button | the button in the Home Assistant in the build VM | restart from Home Assistant |
| Supervisor reboot | `wallview-boot reboot --health 1 test` | restart by supervisor, detail `test` |
| Hardware watchdog | SIGKILL of the watchdog daemon | watchdog reset |
| `sysrq-b` | `echo b > /proc/sysrq-trigger` | watchdog reset or unknown, by calibration |
| Kernel panic | `sysrq-c` (with the crash records test) | kernel crash with the panic line |
| Overheating | pstore fixtures in the VM tests; no thermal trip on the panel | overheating |
| Power cut | breaker, only when Jakub is there anyway | power cut with time off |
| Rescue boot | VM fixtures of `misc` slots | rescue boot added |
| Wi-Fi stuck | kill `wpa_supplicant` | incident network recovery, delivered after Wi-Fi is back |
| Browser stuck | SIGSTOP of the browser | incident browser recovery |
| Home Assistant offline | stop Home Assistant in the build VM, cause incidents, start it again | each incident once, after the reconnect |
| Log storm | `logger` in a loop, 10 000 lines a second for 60 s | RAM at most 2 MiB, flushes rate-limited, daily budget respected |
| `/data` full or missing | a small ext4 in RAM bind-mounted over `/data/wallview/log`; unmounted | guards hold, no service blocked, `storage_problem` once |
| Power cut during a flush | VM: kill the daemon between append and `fsync`; panel: covered by the breaker test | log readable, at most the chunk lost |
| eMMC writes | `/sys/block/mmcblk2/stat` over 24 h | under 10 MiB a day |

Shell parts get stubbed tests in `tests/log/` like `tests/health/` (classifier fixtures, rotation, budgets, guards); the agent gets Rust tests (spool parsing, merging, redaction vectors, log level mapping). The Home Assistant side is tested against Home Assistant 2026.11.3 in the build VM.

## Pull requests

One problem each:
1. This design (`docs/logging.md`).
2. Log pipeline: `syslogd` limits, services through `logger`, `wallview-log daemon`, `S07wallview-log` (closes #58).
3. Boot record, shutdown marker, `wallview-event`, `wallview-diag`, after calibration.
4. Agent: entities 33–38, incidents, spool.
5. Agent: live logs and the diagnostics action.
6. Integration: diagnostics download, repair issues, blueprint.

## Interfaces with other work

- **Reliability (PR #51):** calls `wallview-event` and, in `wallview-boot reboot`, `wallview-log shutdown "<reason>"` before rebooting (bounded). Its `health.log` stays; the daemon keeps it within the same caps once it moves to `logger`. `wallview-health` restarts `S07wallview-log`'s daemon if it dies, like the other loops.
- **Crash records (PR #26):** `S06wallview-pstore` stays the only writer of `/data/wallview/pstore`; the boot record reads `/sys/fs/pstore` after it. A reason line in pmsg is not needed: `wallview-reboot:` reaches the console record through `/dev/kmsg`.
- **OTA (#54):** keeps its own `esphome.wallview_update_result` and "Last update" sensors; rollbacks and failures also become incidents (`update_rolled_back`, `update_failed`). Updates reboot with reason `update`. The boot record reads the A/B state once the state tool exists.
- **Chromium (#60):** the supervisor logs through `logger` and never logs URLs with query or fragment; crash loops and the WebKit fallback go through `wallview-event`.
- **Panel UI (#63):** may show the last restart reason from `/run/wallview/last-boot` on its information screen.
- **Robust `/data` (#36, #69):** the daemon waits for `/run/wallview/storage-ready` once it exists; failed mounts and repairs are `storage_problem` incidents.

## Way back

Each part can be switched off without a new image: `/data/wallview/log-off` stops the daemon from writing to `/data` (logs stay in RAM); the agent's new entities and actions are inert without data. Reverting an image restores the previous behaviour; `/data/wallview/log/` can be deleted at any time.

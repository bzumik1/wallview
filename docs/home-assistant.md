# Home Assistant integration

`wallview-agent` (Rust, `agent/`) makes the panel a device in Home Assistant through the **ESPHome native API**, the same open protocol the Open Home Foundation uses for [linux-voice-assistant](https://github.com/OHF-Voice/linux-voice-assistant). No MQTT broker and no YAML are needed. MQTT discovery remains an optional add-on.

## Adding the panel

0. Wi-Fi with [Improv](https://www.improv-wifi.com/) over Bluetooth LE: without a configured network the agent starts the Improv service right away (with a network that gives no address within 120 s, then too). Home Assistant (Improv BLE integration, also through ESPHome Bluetooth proxies) or the Improv web page shows "WallView xxxx"; entering the Wi-Fi password is the only step. The panel writes `/data/wallview/wpa_supplicant.conf` (SSID in hex, PSK as PBKDF2 hash), restarts the network and answers with its address. "Identify" blinks the backlight three times. The service stops 30 s after a successful connection.
1. The panel announces itself over mDNS as `_esphomelib._tcp` (`wallview-xxxxxx`), advertising `api_encryption_supported` and `api_provisioning=zero-psk` while it has no encryption key.
2. Home Assistant shows it as a discovered ESPHome device. "Add" is the only step.
3. Home Assistant first connects without encryption (the panel accepts that only while it has no key), reads the device info and creates the device. It then sees `api_encryption_provisionable`, opens a second connection with the well-known all-zero Noise key, generates a key and sends it base64-encoded (`NoiseEncryptionSetKeyRequest`). The panel stores it in `/data/wallview/api.key`; from then on it accepts only that key, answers unencrypted clients with the ESPHome reject frame (`0x01`, "Bad indicator byte") and advertises `api_encryption`.
4. With the WallView integration installed (see [Kiosk login](#kiosk-login)), Home Assistant also shows "Kiosk sign-in for WallView xxxx" as discovered; "Submit" signs in the kiosk. This adds no second device: the panel is only a device of the ESPHome integration.

Dashboard URL: as long as `/data/wallview/url` does not exist, the agent looks for Home Assistant over mDNS (`_home-assistant._tcp`, 10 s, again every minute) and writes its `internal_url`, or `http://<IPv4>:<port>` when that is empty; the kiosk then restarts with it. The rootfs has no mDNS name resolution, so `homeassistant.local` (the fallback default) does not resolve on the panel. Tested with Home Assistant 2026.11.3 in the build VM.

To hand the panel to another Home Assistant, delete `/data/wallview/api.key` and restart the agent.

Before setting or clearing the API key, the agent makes a temporary private hard link to any existing key. If it cannot create that link, it refuses the change. On a directory sync error after rename or removal, it checks what is visible and retries the sync. If it cannot confirm the change, it tries to restore the previous key or its absence and syncs the directory again.

If the restore itself fails and a fresh read confirms the requested key or its removal, the agent uses that state, advances the generation and reports success. It logs that persistence across power loss is uncertain. A stop or lost reply between the file change and Home Assistant receiving confirmation can still leave the two sides with different keys.

The panel identifies itself honestly: manufacturer "WallView", model "Sonoff NSPanel Pro", project "WallView.WallView OS" with the agent version, platform `HOST`. ESPHome firmware updates do not apply to it; WallView OS updates are offered and installed through the `update` entity "WallView OS" of the same API ([OTA](ota.md#agent-and-home-assistant)).

## Dashboard

The integration also serves the WallView dashboard, designed in [ha-dashboard.md](ha-dashboard.md) (in development):
- the kiosk page `/wallview` (a custom panel without a sidebar entry, visible to every user) shows the dashboard full screen without Home Assistant's toolbar;
- `/wallview/<dashboard>` shows a given storage dashboard; without one, the `custom:wallview` strategy builds pages from the areas;
- `?panel=<device id>` tells the page which panel it runs on;
- the cards (`custom:wallview-tile`, `custom:wallview-group`, `custom:wallview-home`), the view `custom:wallview-view` and the strategy are available in every dashboard and in the editor.

Showing it on a panel: the integration's options (Settings → Devices & services → WallView → panel → Configure) have "Show the WallView dashboard". The form names the panel, its current Dashboard URL, the URL it will get and the URL that turning it off restores; the switch shows whether the panel shows the kiosk page now.
- On: writes `<scheme>://<host:port>/wallview?panel=<device id>` to the panel's Dashboard URL, keeping the scheme, host and port the panel uses now, waits up to 10 s until the panel reports the new value (the kiosk restarts), and stores the previous URL in the entry's options. A panel that already shows a kiosk page (for example `/wallview/<dashboard>`) keeps its path and only gets the device ID.
- Off: while the panel still shows the kiosk page, restores the stored page on the scheme, host and port the panel uses now; a Dashboard URL changed by hand in the meantime is kept. Without a stored URL the form says so; the Dashboard URL is then set by hand on the panel's ESPHome device. Turned off while the panel is not in ESPHome, the option changes nothing on the panel and the log names the stored URL.
- Removing the panel from the WallView integration restores the stored page the same way; when the panel cannot be reached, the log names the URL to set by hand. Without a stored page (the panel already showed a kiosk page when the option was turned on) the panel stays on the dashboard, which then asks for a sign-in, and its Dashboard URL is set by hand.
- The Dashboard URL entity is the ESPHome text entity "Dashboard URL" of the panel, matched by the end of its unique ID in each of aioesphomeapi's unique-ID versions (`-text-dashboard_url`, `-text-Dashboard URL`, `/text/Dashboard URL`, `/text_info/Dashboard URL`); the device ID is that entity's device.
- Turning it on shows an error and stores nothing when the panel is not in ESPHome, the entity is missing or disabled, the panel is offline, its URL is not http or https, or the panel does not accept or confirm the new value; when the panel does not confirm, the log names the previous URL in case it switches later.

The bundle (`custom_components/wallview/frontend/wallview.js`) is built from `frontend/` with `npm ci && npm run build`; the font subset with `tools/fonts/subset-inter.sh` (fonttools 4.62.1). CI rebuilds both and fails if the committed files differ.

## Entities

| Entity | Type | Source / action |
|---|---|---|
| Display | light (brightness) | `/sys/class/backlight/backlight`; effects `Auto`, `Auto (adjusted)` and `Manual`; with Auto brightness off a brightness is fixed, with it on it [adjusts Auto](#brightness-while-auto-is-on) for a while; effect `Manual` turns Auto brightness off, effect `Auto` gives plain Auto |
| Display brightness | number, %, config | the Display light's brightness as a slider on the device page, 1–100 % of `max_brightness`; with Auto brightness on, setting it [adjusts Auto](#brightness-while-auto-is-on) |
| Auto brightness | switch, config | `/data/wallview/brightness`: off (default) or on, see [Display brightness](#display-brightness) |
| Auto brightness minimum, maximum | numbers, %, config | the range Auto brightness stays in (default 5 % and 100 %) |
| Presence | binary sensor (occupancy) | proximity sensor rises above its baseline (hand or person in front of the panel), see [Presence](#presence) |
| Presence sensitivity | number, %, config | `/data/wallview/presence`: 1–100, default 50 |
| Screensaver | select, config | `/data/wallview/screensaver`: Off, Black, Clock (default) after the panel has been idle, only with the on-panel UI, see [Screensaver](#screensaver) |
| Clock style | select, config | `/data/wallview/screensaver`: Digits (default) or Analog, the face of the Screensaver's clock, applied at once while it shows, see [Screensaver](#screensaver) |
| Screensaver delay | number, s, config | `/data/wallview/screensaver`: 30–3600 s, default 120; a value outside is refused, not clamped |
| Wake on presence | switch, config | `/data/wallview/screensaver`: on (default) or off; while on, Presence keeps the screensaver away and wakes the panel (after a display off only once nobody was near for 5 s); Presence is the proximity sensor (a hand or a person close to the panel), not room occupancy |
| Screen | text sensor, diagnostic | the screen the on-panel UI shows (boot, setup, offline, info, signed out, dashboard problem, dashboard, prompt, update, restart, identify, wi-fi changed, screensaver, display off, control centre, voice); screensaver and display off while the agent's screensaver is asleep or the display is off; otherwise unknown without a UI or for a screen the agent does not know |
| Illuminance | sensor, lx | light sensor (`stk3310`, raw × scale) |
| Proximity | sensor, diagnostic | raw proximity value |
| CPU temperature | sensor, °C, diagnostic | `thermal_zone0` |
| CPU frequency, CPU frequency limit | sensors, MHz, diagnostic | `scaling_cur_freq`, `scaling_max_freq` of the CPU (the limit drops when the thermal governor throttles) |
| Temperature sensor | binary sensor (problem), diagnostic | on when the temperature cannot be read (stuck ADC, see [Thermal protection](wallview-os.md#thermal-protection)) |
| Free memory | sensor, MB, diagnostic | `MemAvailable` |
| Uptime | sensor, s, diagnostic | `/proc/uptime` |
| Wi-Fi signal | sensor, dBm, diagnostic | `iw dev wlan0 link` |
| IP address, WallView version | text sensors, diagnostic | the version is the OS version from `/etc/os-release` (`VERSION_ID` with `ID=wallview`, else `WALLVIEW_VERSION`), unknown without one; it is also the device's `project_version` |
| Restart | button | `wallview-log shutdown --by home-assistant "Restart button"` (at most 5 s, failure ignored), then `reboot` |
| Restart kiosk | button | restarts Cog |
| Sign in again | button, config | signs the kiosk in again: with the WallView integration a new automatic sign-in, otherwise the sign-in screen with the keyboard |
| `esphome.wallview_xxxxxx_pair` | action (`secret`) | used by the WallView integration, starts the automatic sign-in |
| Language | select, config | `/data/wallview/language-choice`: Automatic (default) follows Home Assistant's language through the WallView integration, or one of the panel's languages by its own name; a change restarts the kiosk, see [Choosing the language](panel-ui.md#choosing-the-language) |
| `esphome.wallview_xxxxxx_home_assistant_language` | action (`language`) | used by the WallView integration to send Home Assistant's language; asked for with the event `esphome.wallview_language_requested` |
| Dashboard URL | text, config | `/data/wallview/url`, the kiosk restarts with the new URL; the WallView integration's option can set it to the WallView dashboard (see Dashboard) |
| Kiosk browser | select, config, disabled by default | `/data/wallview/browser`: Chromium or WebKit. Until Chromium becomes the default only `chromium` selects it, and only on development images; `cog` shows as WebKit. A switch writes the file and restarts the whole kiosk (`S99wallview-kiosk restart`). It is refused from a connection without the panel's API key (an unadopted panel), while the panel is starting, while `/data` is not ready, while the running version is on trial or its A/B state cannot be read, while another switch runs and within 60 s of the last one. A switch to Chromium also clears WebKit-for-this-boot. While the stored engine does not run and can be tried again (its restart failed or did not finish, also across an agent restart, or Chromium while Kiosk engine says `WebKit for this boot`), the select has no state (Home Assistant shows it as unknown), because Home Assistant sends only a choice that differs from the state shown: choosing the stored engine then tries it again, and choosing the other one switches to it. For the 30 s in which Kiosk engine shows a refusal or failure, the select shows the stored engine, so a refused choice does not stay in the dropdown. Disabled by default because WebKit runs as root without a sandbox |
| Kiosk engine | text sensor, diagnostic | the engine in use and why: `Chromium`, `WebKit (selected)`, `WebKit for this boot: <reason>` (the kiosk supervisor's reason, for example `userdata` or `failing`), `WebKit: Chromium not available` (Chromium selected, but the image does not run it), `Not running`, `Switching to <engine>`, `Switch to <engine> not done, choose it again` (the setting is stored but the kiosk restart failed; the select has no state until the stored one runs, and choosing the stored one retries); for 30 s after a refused or failed select command it says `switch refused: <reason>` (for example `panel not adopted`, `update on trial` or `wait 42 s`) or `switch failed: kiosk restart failed`. `Chromium` also covers the up to 120 s in which the supervisor waits for `userdata` with nothing on screen |
| Radio mode | select, config | `/data/wallview/radio-mode`: Off (default), Zigbee coordinator, and Zigbee router or Thread when this OS can run them; a mode that needs other radio firmware stays pending until Apply radio mode, see [Zigbee and Thread](#zigbee-and-thread) |
| Apply radio mode | button, config | installs the firmware the pending mode needs (refused while a Zigbee host is connected), see [radio-modes.md](radio-modes.md#switching-from-home-assistant-3) |
| Radio firmware | update (firmware), config | the running radio firmware and a newer image of the same type in the OS, if any; installing flashes it |
| Radio status | text sensor, diagnostic | Ready, a pending mode with what Apply will do, the step and percentage of a flash, or a radio waiting in its bootloader |
| Radio flash progress | sensor, %, diagnostic | upload progress during a flash, unknown otherwise |
| Radio last error | text sensor, diagnostic | why the last flash or Apply failed, empty after a success |
| Radio running firmware | text sensor, diagnostic | what the last probe found, for example `EmberZNet 9.1.1.2 (EZSP 19)` |
| Radio client connected | binary sensor (connectivity), diagnostic | a host (ZHA, Zigbee2MQTT) is connected to the radio |
| Bluetooth proxy | switch, config | `/data/wallview/bluetooth-proxy`: off (default) or on, see [Bluetooth proxy](#bluetooth-proxy) |
| Voice assistant | select, config | `/data/wallview/voice`: Off (default), Wake word in Home Assistant, Button only; the panel is always an Assist satellite, Off keeps the microphone closed unless Sound sensor is on, see [Voice assistant](voice-assistant.md) |
| Listen | button | starts a voice command without a wake word (ignored while Off, while a command is already running and while an answer plays) |
| Microphone mute | switch | `/data/wallview/microphone-mute`: while on, the microphone stays closed in every mode, Listen plays the error tone and Voice status says "Microphone off" ("Mute not saved" if the file could not be written); timers, answers already playing, announcements and media still play, and the Voice assistant mode is kept, so turning it off restores the mode. No file means off; a file that holds anything but `on` or `off`, or cannot be read, counts as on, and so does the time before storage is ready. The panel's control centre sets it too, and Home Assistant can switch it either way. An agent older than this switch (after a rollback) does not know the file and opens the microphone per its mode, see [Voice assistant](voice-assistant.md#in-home-assistant) |
| Speaker volume | number (%) | speaker volume of answers, chimes and the Speaker media player, in `/data/wallview/voice` |
| Speaker | media player | plays a URL through Home Assistant's ffmpeg proxy; pause, stop, volume, mute, announcements, see [Media player](media-player.md) |
| Wake sound, Follow-up listening, Microphone gain, Wake word sensitivity, Sound set | switches, number (dB), selects; config | voice settings in `/data/wallview/voice`; Follow-up listening (default off) lets the panel listen again without a press when an answer ends with a question, see [Follow-up listening](voice-assistant.md#follow-up-listening); Wake word sensitivity (default Moderately sensitive) sets the cutoff of the panel's own wake word detector, see [Wake word on the panel](voice-assistant.md#wake-word-on-the-panel-185); Sound set (default Classic) chooses the panel's own sounds, see [Sound sets](voice-assistant.md#sound-sets-367) |
| Voice status | text sensor, diagnostic | what the voice assistant is doing, for example "Wake word not working in Home Assistant" when the pipeline has no wake word engine, or "Wake word in Home Assistant needs the panel's screen" and "Wake word paused while the display is off" when that mode cannot stream because the panel's screen does not show that it listens ([wake stream gate](voice-assistant.md#the-wake-stream-gate-391)) |
| Sound level | sensor, dBFS | the room's sound level from the microphone in whole dB (RMS over about 1 s, relative to full scale); unknown while Sound sensor is off, the microphone is muted, Home Assistant holds no voice session, or before the first second; see [Sound sensor](#sound-sensor) |
| Sound presence | binary sensor (occupancy) | on when two 1 s levels within 5 s reach Sound threshold, off after Sound hold without such a pair; unknown when Sound level is; see [Sound sensor](#sound-sensor) |
| Sound sensor | switch, config | `/data/wallview/sound`: off (default) or on; while on, the microphone stays open in every Voice assistant mode, Off included, unless Microphone mute is on |
| Sound threshold, Sound hold | numbers, dBFS and s; config | `/data/wallview/sound`: −90 to −20 dBFS (default −60) and 5–3600 s (default 120) |
| Incident | event, no category | fires with the incident kind as its event type; with it comes the bus event `esphome.wallview_incident`, see [Incidents](logging.md#delivery-to-home-assistant) |
| Last restart reason, Last restart detail | text sensors, diagnostic | the reason and detail of `/run/wallview/last-boot` (the boot record), redacted; unknown without it |
| Last restart | text sensor (timestamp), diagnostic | when this boot started; unknown until the time is known |
| Fault restarts, Power cuts | sensors (total increasing), diagnostic | `/data/wallview/log/fault-restarts` and `power-cuts`; unknown when they cannot be read |
| Last incident detail, Last incident | text sensor, text sensor (timestamp); diagnostic | the last incident sent to Home Assistant and when it happened (for a restart, the last sign of life of the ended boot) |
| WallView OS | update (firmware), config | the running and the offered OS version; Install downloads the offered bundle, installs it into the other slot and restarts the panel into it for a trial (refused unless the running slot is good and primary, so only on the A/B layout), see [OTA: Agent and Home Assistant](ota.md#agent-and-home-assistant) |
| Update channel | select, config | `/data/wallview/update`: Stable, Beta, and Dev on development images (default Dev there, Stable on release images) |
| Update source URL | text, config | `/data/wallview/update`: the base URL of the channel files, http(s) with an IP address or a DNS name; empty restores the default |
| Check for updates automatically | switch, config | `/data/wallview/update`: on by default |
| Check for updates | button, config | checks now and releases a hold |
| Last update, Last update detail | text sensors, diagnostic | the state of the running or last install or Previous version (idle, downloading, installing, verifying, good, rolled back, failed, refused, unknown) and its reason or progress text in one line of under 255 characters, for example `<version> runs on trial until it is marked good` or `<version> runs and is marked good`; also rolled back, with no install started, when golden switched to the other slot after repeated failed starts (golden switch tested in the VM end-to-end test only, not yet on a panel); see [OTA: Agent and Home Assistant](ota.md#agent-and-home-assistant) |
| Previous version | button, config, disabled by default | restarts into the other slot for a trial (`set-primary`); ignored while an update or Previous version runs; otherwise refused, with the reason in Last update detail, unless `/data` is ready, the state record is valid, no update is pending, the running slot is good and primary and the other slot is good with a WallView version (see OTA), and failed when a later step (pending record, reboot hold, `set-primary`) does not work. Tested in the VM end-to-end test only, not yet on a panel ([OTA: end-to-end test](ota.md#end-to-end-test-of-the-ab-path)) |

Presence changes are sent immediately, sensors every 15 s, commands answer with the new state, the restart and incident entities when they change.

## Live logs, diagnostics and incident replay

The panel offers two ESPHome actions besides `pair`. In Home Assistant they are named after the node name, with `_` for `-`, for example `esphome.wallview_xxxxxx_diagnostics`. Design and limits are in [logging.md](logging.md#home-assistant).

| Action | Key | Response | What it does |
|---|---|---|---|
| `diagnostics` | 41 | only (a JSON object) | the panel's state, recent boots and incidents, crash summaries, supervisor and network state, storage and the tail of the log, redacted, at most 60 KiB; only on connections with the panel's API key |
| `replay_incidents` | 42 | status only | ends the connection's 120 s grace, so waiting incidents go out at once, and re-sends the incidents of the last 24 hours as `esphome.wallview_incident` with `repeat: "true"` (at most once per connection and per 10 minutes), and sends the current update result again as `esphome.wallview_update_result` with `repeat: "true"` on every call; the WallView integration calls it when Home Assistant has started |

### Live logs

- **Switching them on:** in Settings → Devices & services → ESPHome, open the panel's entry, choose Configure and switch on "Subscribe to logs from the device".
- **The level** follows the effective level of Home Assistant's logger `homeassistant.components.esphome.manager`, which inherits from `homeassistant.components.esphome`. With the default WARNING, only the panel's warnings and errors come; INFO adds notice and info lines, DEBUG everything. For example, in `configuration.yaml`:

  ```yaml
  logger:
    logs:
      homeassistant.components.esphome: info
  ```

  Without a restart, use Developer Tools → Actions → `logger.set_level` with `homeassistant.components.esphome: info`. Home Assistant then subscribes again with the new level.
- **The lines** come from the panel's system log (`/run/wallview/log/messages`, kernel and services), redacted, as `<entry title>: <tag>: <message>`. `emerg` to `err` arrive as ERROR, `warning` as WARNING, `notice` and `info` as INFO, `debug` as DEBUG.
- **Limits:** at most 16 KiB a second per connection. When more arrives, the oldest lines are dropped, and a warning `wallview-agent: N live log lines dropped` says so. At most two connections get the stream at once, and only with the panel's API key. A third one gets it as soon as a place is free.
- **From a computer**, without SSH: `aioesphomeapi-logs <panel address> --noise-psk <API key>`, with the key of the panel's ESPHome entry. It takes one of the two places.

### Diagnostics

Developer Tools → Actions → `esphome.wallview_xxxxxx_diagnostics` → Perform action shows the answer under Response. In a script:

```yaml
action: esphome.wallview_xxxxxx_diagnostics
response_variable: diagnostics
```

- **Answer:** within 10 s, a quick second call on the same connection up to 5 s later. A call within 30 s of the previous answer gets the same answer. A section whose source did not answer in time (a hung `/data`, for example) says `unavailable`, and a section cut for size is listed under `truncated`.
- **Errors:** the call fails on a connection without the panel's API key (a panel that has none yet), while the panel's redaction is still starting, and while another call of the same connection runs. Answers on one connection are at least 5 s apart; a quicker call waits.
- **Privacy:** every string is redacted on the panel. Wi-Fi scan results, configuration files from `/data/wallview`, process arguments and environments are never included.
- **Download:** with the WallView integration, "Download diagnostics" on the panel's entry calls this action.

### Incident replay

Developer Tools → Actions → `esphome.wallview_xxxxxx_replay_incidents` → Perform action does two things (the action has no response, so a script calls it without `response_variable`):
- incidents still waiting in the grace go out normally, with `repeat: "false"`, the **Incident** event entity and sensors 38 and 39;
- the incidents delivered in the last 24 hours come again, as `esphome.wallview_incident` with `repeat: "true"` and their original `incident_id`, count and times; the event entity and sensors 38 and 39 do not change.

An automation that should notify once per incident triggers on `repeat: "false"` (quoted, see the blueprint). A replayed incident that arrives with `repeat: "true"` is for the WallView integration, which passes on only those it has never seen.

### Time from Home Assistant

While the panel's clock has no NTP sync (no Internet), the agent asks Home Assistant for the time on Home Assistant's own connection with the panel's API key (`docs/wallview-os.md`). It does not set the panel's clock: it keeps the boot's Unix time in `/run/wallview/time-ha`. **Last restart**, **Last incident**, `occurred_utc` and the log headers (`time=ha`) use that time until NTP syncs.

## Display brightness

Manual: the Display light's brightness and the Display brightness number are the same value, the backlight's `brightness` of `max_brightness`; the number shows it in percent (1–100). With Auto brightness off, setting either in Home Assistant (or the light over MQTT) fixes the brightness; setting the number to the percent it already shows changes nothing. With Auto brightness on, it [adjusts Auto](#brightness-while-auto-is-on) instead. Turning the light on or off does not change the mode. Transitions (`transition:`) are not applied yet; the brightness changes at once. The device page shows a light only as an on/off toggle, with the brightness slider in the light's dialog, so the number puts the slider on the device page; on a dashboard, a tile card of the Display light with the brightness feature does the same.

Auto: the Auto brightness switch, or the Display light's effect `Auto` (effect `Manual` switches it off; `None`, its name before, still works). The effect lets a scene keep the mode: a scene saved while auto was on, also while adjusted, restores plain auto and ignores its stored brightness, one saved in manual mode restores that brightness. The switch, the number and the minimum and maximum are config entities, so a scene built from the panel's device holds only the Display light, and Home Assistant does not expose them to Assist by default (a switch exposed before the change stays exposed). Home Assistant takes the config category of the existing Auto brightness switch only when it adds the entity again, after a restart or a reload of the panel's ESPHome entry; until then it stays in Controls and device-wide switch commands still reach it. Do not add Display brightness to a scene by hand: restoring a scene saved with auto on would adjust auto whenever the number's command arrives after the light's. With auto on, the agent reads the light sensor every 0.1 s (the sensor itself refreshes every 219 ms) and sets the backlight from it:
- the illuminance is mapped logarithmically from 1 lx (dark, the minimum) to 300 lx (bright, the maximum);
- a big change of the light, more than 0.15 of that scale (about 2.3 times the illuminance), starts a move once it has lasted: a rise after 0.3 s, a fall after 3 s. The target then jumps to the new light and the backlight follows smoothly. A flash shorter than that, or a reading that falls back within the limit, changes nothing. A moderate fall (less than 0.25 of the scale) also waits while Presence is on and for 2 s after a touch, so a shadow of someone standing at the panel does not dim it; a light switched off is followed regardless. A rise right after a fall, or the other way round, within 10 s needs 3 s, so a flickering or pulsing light does not pump the panel. Readings below 2.4 lx (three counts) count as 2.4 lx for this test, so the sensor's noise in the dark never moves the panel. What this leaves: a dim lamp below about 6 lx switched on in darkness follows the slow path below (smooth but slower); a TV whose bright scenes come at intervals over 10 s still moves the panel each time; someone watching from arm's length, too far for Presence, can still dim it after 3 s;
- a small change goes through a filter (exponential average, time constant 3.9 s) and moves the target only when it differs by more than 3 % of perceived brightness, so a passing shadow or a flickering lamp does not make the display pulse; a new minimum or maximum applies at once;
- the backlight moves like a damped spring in perceived brightness, a frame at a time (60 per second): a rise reaches 95 % of its distance in about 1.9 s, a fall in about 3.6 s, and a new target during a move keeps its speed, so there are no steps. It never goes below a `brightness` of 1;
- Home Assistant gets the Display brightness when a ramp ends, not every step.

The steps look even to the eye on either kind of backlight: when the kernel reports `scale` as `non-linear` (mainline `pwm-backlight` without `brightness-levels` builds a CIE 1931 table), `brightness` is already perceptual and is used as it is; with a `linear` scale the agent applies a square law.

The minimum and maximum are percent of `max_brightness`, as the Display light's brightness. Raising the minimum above the maximum raises the maximum with it, and the other way round. The settings are stored in `/data/wallview/brightness` (`auto=on|off`, `minimum=`, `maximum=`) and survive a reboot. The lux readings of the `stk3310` are uncalibrated (0.1 per count of the chip's longest light integration, see `test-log.md` 2026-11-25 and [Sensor timing](#sensor-timing)); 1 lx and 300 lx are constants in `agent/src/brightness.rs`.

Over MQTT the Display light has the same effects and follows the same rules; its state carries the effect and follows the auto ramps. The Auto brightness switch, its minimum and maximum and the Display brightness number are not available over MQTT.

Tested 2026-12-01 on the development panel, before a brightness adjusted Auto (agent from `/tmp`, `max_brightness` 1666) through Home Assistant service calls: Display brightness 50 % with auto on switched auto off and set `brightness` 833 (light effect `Manual`, brightness 128); writing the percent already shown kept auto on; effect `Auto` switched auto on and the number followed the ramp to 100 %; the old effect `None` switched to manual; `number.set_value` on the whole device left Display brightness alone. Not tested: a number write in the middle of an auto ramp.

### Brightness while Auto is on

A brightness set while Auto brightness is on is a temporary adjustment of the automatic level; a fixed brightness exists only with Auto brightness off (Jakub, 2026-12-06). The Display brightness number, the Display light and the MQTT light share the rule; the model is in [`panel-ui.md`](panel-ui.md#auto-adjustment). In short:
- The difference between the brightness set and the automatic one is kept in perceived brightness, so it is the same visible step in a dark and in a bright room, and the result stays within the Auto brightness minimum and maximum. A value outside them comes back as the limit.
- Setting the percent of the automatic level ends the adjustment. For the light, whose brightness Home Assistant keeps in 255 steps, sending back the value it shows for plain Auto does too.
- A new minimum or maximum moves the automatic level at once, so a brightness set right after it stays where it was set. A brightness set right after Auto is turned on, before the first light reading (up to 0.5 s), stays too.
- It also ends, with a ramp back to plain Auto, when the display is turned off or the [screensaver](#screensaver) starts, the room turns dark (illuminance at or below 1 lx for 1 min), Auto brightness is turned on (also while it is on) or the effect `Auto` or `Auto (adjusted)` is selected, and when the agent restarts. The room turns dark once per night: again only after 5 s of light above 2 lx, so neither a gap in the sensor's readings at night nor a restart of the agent in a dark room counts. An adjustment made in a room that is already dark lasts until the display is turned off.
- Turning Auto brightness off keeps the brightness the panel has at that moment as the fixed one.
- `effect: Manual` together with a brightness in one `light.turn_on` (or one MQTT message) sets a fixed brightness. In two calls the order matters: `Manual` first, then the brightness; the other way round fixes the value already limited to the Auto range. In one command, the effect `Auto` or `Auto (adjusted)` ignores a brightness.
- An adjustment set while the display is off is there when it is turned on.

Text for the release notes of the first release with this change:

> **Changed: brightness while Auto brightness is on.** Setting the brightness while Auto brightness is on (the Display brightness number, the Display light's brightness, also over MQTT, `brightness_pct` in an automation or script, a light profile) no longer switches Auto brightness off. It adjusts the automatic level for a while: the panel keeps following the room light, brighter or darker by the amount set, within the Auto brightness minimum and maximum; a value outside them comes back as the limit. The adjustment ends when the display turns off, the room turns dark, Auto brightness is turned on (also while it is on), the Display light's effect Auto or Auto (adjusted) is selected, the brightness is set to the percent plain Auto has at that moment, or the panel or its agent restarts (also after an update). While it lasts, Auto brightness stays on, the Display light and Display brightness show the actual brightness, and the Display light's effect reads "Auto (adjusted)". A fixed brightness needs Auto brightness off: an automation that wants one turns Auto brightness off first, or sends `effect: Manual` together with the brightness in one `light.turn_on` (over MQTT, in one message). In two calls the order matters: `effect: Manual` first, then the brightness; with the brightness first, it adjusts Auto, and Manual then fixes the value already limited to the Auto minimum and maximum. For Adaptive Lighting to control the panel, turn Auto brightness off; otherwise it only adjusts Auto, within its minimum and maximum. Turning Auto brightness off during an adjustment keeps the brightness the panel has at that moment. A scene saved while adjusted restores plain Auto, if it holds only the Display light; a scene that also holds Display brightness may restore an adjustment, since the order of the two is not fixed. The MQTT Display light gains the same effects (Auto, Auto (adjusted), Manual) and follows the same rule; before, a brightness over MQTT switched Auto brightness off.

The same rule will apply to the brightness slider of the panel's control centre, and the screensaver's start will end an adjustment, once they exist. `agent/e2e/brightness.sh` runs the agent against a made-up backlight and light sensor and checks the rule over the ESPHome API and over MQTT.

## Presence

The mainline `stk3310` driver leaves the proximity channel at the chip's reset values, which on the panel are the lowest gain (`in_proximity_scale` 6.4) and the shortest integration time (0.185 ms): the raw value then reads 0–1 with nothing in front and a hand barely moves it (read on the development panel on 2026-11-27). At start the agent therefore sets the highest gain (scale 0.1, 64×) and tries the integration times from 11.84 ms down to 0.185 ms, keeping the longest one whose reading with nothing in front (the 6th highest of the 50 calibration readings) stays at or below 1600 counts (at least four times headroom for a hand; the driver estimates about 6550 as the largest value at this gain); it lets each setting settle for 1 s and logs the choice, the baseline and the noise (50 readings 100 ms apart over 5 s, about 23 sensor cycles; the noise is the spread between the 6th highest and the 6th lowest, so a tenth of the readings at each end, glitches included, is ignored; with fewer than 10 readings it is highest minus lowest). Someone in front of the panel while the agent starts makes it pick a shorter time until the next start. These are sysfs settings, gone after a reboot.

The sensor measures proximity and light in turn, so a new proximity reading comes once per cycle of both, and the cycle is set by the light integration time (see [Sensor timing](#sensor-timing)). The agent samples the proximity channel every 20 ms. The raw value is compared with a baseline, not with a fixed number, because the reflection off the cover glass differs from panel to panel and drifts with temperature: the baseline follows a reading that has stayed lower for 0.5 s at once and a higher one slowly (about 10 s time constant) while nobody is near, and stays put while Presence is on.

- Presence turns on when the reading has stayed above the baseline for 480 ms by the rise that **Presence sensitivity** sets: 1000 counts at 1 %, 2 counts at 100 %, on a logarithmic scale (about 46 at the default 50 %; before, presence was a fixed raw value of 100 with a baseline of about 3), plus twice the noise measured at start (capped at the default rise, so someone moving in front during the start cannot make the sensor deaf). At 50 % and below no rest trace triggered; at 75 % and 100 % some evening glitches still do (see False triggers).
- It turns off once the reading has been below half of that rise for 1 s, so a quick wave is still seen and the state does not flicker at the edge.
- A change goes to Home Assistant and to the screensaver at once; neither waits for a poll.
- To calibrate, watch the diagnostic **Proximity** sensor (raw value) with nothing in front and at the distance that should count; a slow drift is absorbed into the baseline, a person in front of the panel is not for the first 10 minutes; after 10 minutes of continuous presence the baseline starts to follow again, so an object left in front of the panel releases Presence. The panel's own [screensaver](#screensaver) turns the screen off or to the clock after a time without touches or presence; other delays belong in a Home Assistant automation.

### Sensor timing

The panel's sensor (chip id `0x5f`) does not follow the `stk3310` table for its light integration times: measured with a 1 ms sampler on the development panel (2026-12-12), the proximity and light readings both refresh once per cycle of 13.3 ms plus 25.7 ms × 2ⁿ, where n is the index of the value written to `in_illuminance_integration_time` (0 for 0.000185, 3 for 0.001480), and every value from 0.011840 up behaves as n = 6. The 0.189440 s set before therefore integrated light for 1.64 s and refreshed proximity only every 1.656 s.

| `in_illuminance_integration_time` | n | measured cycle |
|---|---|---|
| 0.000185 | 0 | 39 ms |
| 0.000370 | 1 | 65 ms |
| 0.000741 | 2 | 117 ms |
| 0.001480 | 3 | 219 ms |
| 0.002960 | 4 | 424 ms |
| 0.011840 to 0.189440 | 6 | 1656 ms |

`S20wallview-devices` sets 0.001480, the shortest time whose light step stays at or below the dark room's 1 lx: the agent scales the light reading by the integration time it is shorter than the chip's longest (1.64 s), so a count is 0.8 lx instead of 0.1 lx and the illuminance keeps its old meaning. Shorter times would make proximity faster still (39 ms at n = 0) but a count would be 1.6 lx or more, too coarse to see a dark room. A side effect: the longest integration saturated at 6553.5 lx all day by a window; the illuminance now reaches 52 428 lx.

### Presence latency

Measured on the development panel on 2026-12-12 (2026.12.1.dev85, Screensaver Clock, delay 30 s). A file bind-mounted over `in_proximity_raw` stood in for a hand, so the software chain was timed without a person: a tool wrote a high value and timed the backlight (`brightness` leaving the clock's dim level), the `display.sleep` push on `ui.sock`, and Home Assistant's `last_changed` of Presence (panel and Home Assistant both on NTP). The sensor's part is the cycle from [Sensor timing](#sensor-timing): a hand waits from 0 to one cycle for the next reading.

| Stage | Before (image agent, 0.189440 s) | Without confirmation (0.001480 s) | After (0.001480 s, 500 ms confirmation, now 480 ms) |
|---|---|---|---|
| Sensor: next proximity reading | 0–1656 ms | 0–219 ms | 0–219 ms |
| Value written → backlight up (screen wakes), 5–7 trials | 25–181 ms, median 72 | 4–19 ms, median 13 | 510–529 ms, median 523 |
| Value written → `display.sleep` pushed to the UI | not measured | 7–21 ms | 518–534 ms |
| Value written → Presence on in Home Assistant, 2–5 trials | 76–493 ms, median 192 | 19–28 ms, median 22 | 532–535 ms |
| Hand → screen wakes, from both rows | about 0.03–1.84 s | about 0.01–0.24 s | about 0.51–0.75 s |
| Hand → Presence on in Home Assistant | about 0.08–2.15 s | about 0.02–0.25 s | about 0.53–0.75 s |

The UI then fades the clock over 200 ms (50 ms hold, 150 ms fade), as for a touch ([panel-ui.md](panel-ui.md)). Before, the detector and the screensaver each polled every 100 ms and the API loop sent Presence every 500 ms. The calibration's noise at boot was also wrong (about 1200 counts, from a reading taken before the gain change took effect), which raised the rise to about 91 counts even at 100 %; after a restart of the agent it read 1 or 0 instead, because 10 readings within one 1.656 s cycle saw only one value. With 20 readings over about 9 cycles it read 5 counts with nothing in front, so the rise was 12 counts at 100 % and 56 at the default 50 %. The evening traces showed that the highest minus lowest of 20 readings can reach 124 (99th percentile), which would raise the rise at 50 % to 138, so the calibration now takes 50 readings and uses the trimmed spread: 29 in the evening, 3–7 at night. The latency columns above were measured with the 500 ms confirmation; 480 ms is about 20 ms faster.


### False triggers

Three 10-minute traces of the real sensor at 0.001480 s with nobody in front (development panel, evening of 2026-12-12, room lit, a 20 ms sampler) show a resting noise of 5–10 counts and glitches, about 280 per hour: up to +356 counts, mostly single readings, some pairs with a smaller second reading and about 16 runs of three or more readings per hour, often (28 of 79 intervals) 3.9–4.0 s apart, and single readings up to 150 counts low. The cause is unknown. A night of rest traces (2026-12-12 23:46 to 2026-12-13 06:19, six blocks of 50 min at 0.001480 s and 10 min at 0.000741 s, illuminance 0) shows only about 1 glitch per hour, at most +12 counts, mostly single readings, with no link to Wi-Fi packets and no trend; the baseline drifted from 939 to 946, and at 0.000741 s it is 34 counts higher.

The detector therefore waits for the rise to last 480 ms, with the baseline held meanwhile. A glitch pair stays above the rise for less than two sensor cycles (2 × 219 ms), so 480 ms leaves about 40 ms of margin for tick timing and a slower cycle. Confirmations of 250–375 ms, two readings, the median of three and spike rejection all let pairs through (2 false detections). A low glitch used to lower the baseline at once, and the normal readings after it then looked like a hand; while Presence is on the baseline does not move, so Presence stayed on for up to 10 minutes (the image's agent has the same flaw, but a reading every 1.656 s made it rarer). The baseline now follows a lower reading only after it has lasted 0.5 s.

False detections in the replay over all 6.5 h of traces (0.5 h evening, 6 h night), with a confirmation of at least 460 ms and a calibration noise of 5 (the rise plus 10 counts):

| Sensitivity | False detections | Where |
|---|---|---|
| 100 % | 5 | evening, excursions of 3 or more readings |
| 75 % | 4 | evening |
| 50 % (default) | 0 | 95 % upper bound 0.5 per hour overall, about 6 per hour for evening conditions |

The calibration noise at the six night starts was 7, 3, 5, 4, 3 and 3. Two real approaches in the night traces (a touch at 23:46 and about +200 counts for 3.5 s at 02:01) rose over three or four readings to about +200, and the replayed detector matched the panel's actual wake to 30 ms.

Latency of a step hand at 0.001480 s, from the replay at 460 ms: 590 ms typical, 710 ms worst, so about 610 and 730 ms at 480 ms; a real approach that ramps to +200 over about 660 ms is seen after about 0.8 to 0.9 s. The size of the hand barely matters for a step. At 0.000741 s the confirmation would be 2 × 118 + 20 ms, about 290 ms faster, and the night was clean, but there is no evening trace at that time and a count would be 1.6 lx, against the dark-room rule of at most 1 lx; it is left for the screensaver work.

Changing the light integration time while the agent runs shifts the baseline by +34 counts; at 100 % the agent then held Presence on until the 10-minute release. At boot this does not happen, because the time is set before the agent starts.

## Screensaver

The agent runs the idle timer itself, so the screensaver works without Home Assistant; Home Assistant only sets it. The four settings are kept in `/data/wallview/screensaver` (`mode=clock`, `style=digits`, `delay=120`, `wake_on_presence=on`); a missing file gives these defaults, and a line that cannot be read falls back alone and is logged. They are refused while no API key is provisioned, and a delay outside 30–3600 s is refused, not clamped; the refusal is logged and the entity shows its value again. A setting that cannot be written is kept in memory and written again every second until it is stored. Photo screensavers stay in Home Assistant (for example WallPanel); with one, set Screensaver to Off. For a dashboard that shows a camera or a video for a long time, set Screensaver to Off too, or switch it to Off from an automation while the camera shows.

- **Idle:** with Screensaver Clock or Black, the panel falls asleep after Screensaver delay without activity. Activity is any input from the touchscreen (also touches on the dashboard; the agent reads the device without grabbing it, and without the "WallView touchscreen" device, for example with touch resampling off, it reads the touchscreen itself), any control centre command, a plain turn on of the Display light and, while Wake on presence is on, Presence: the timer does not run while Presence is on and starts from full when it ends. While the on-panel UI shows a prompt, the update, restart, identify, info, setup or voice screen or the control centre, the timer is held and starts from full afterwards.
- **Only with the on-panel UI:** the timer runs only while the on-panel UI is connected and has told the agent its screen, since only its black or clock surface keeps the waking touch from reaching the dashboard. Without it (a panel whose UI is off) the panel never falls asleep by itself; turning the Display light off still works. When the UI goes away during the clock, the clock stays for 10 s (a UI restart) and then turns black; a black screen stays black, so without the UI the touch that wakes it also reaches the dashboard. Without a connected UI neither a touch nor Presence wakes a display turned off, as before the screensaver, since nothing would turn it off again; Home Assistant turns it on.
- **Clock:** the on-panel UI's clock. By day the backlight runs at 70 % of the brightness the panel will wake to (Auto's level with Auto brightness on, the fixed brightness with it off), to spare the backlight, but not below the Auto brightness minimum unless the brightness to wake to is lower, and follows Auto while the clock shows; in a dark room (illuminance at or below 1 lx for a minute; unknown counts as day) it goes down to the Auto brightness minimum (default 5 %) or stays below it, and follows a new minimum. When the light then stays above 3.2 lx for 0.3 s (a lamp switched on; 3 s if the light went back to darkness less than 10 s before) the clock starts leaving the minimum, without waiting for the dark-room rule's 5 s, and rises like the Auto backlight (about 1.9 s); it returns to the minimum after 3 s at or below 2 lx. The light is read every 0.1 s while the clock shows, also with Auto off. The clock fades in over the dashboard and out again, and the backlight fades to its new level, each in about 400 ms. It needs synchronised time and a known time zone; without them the screen turns black instead. A black screen never turns into the clock by itself (time synchronised at night must not light a dark room), so with Screensaver Clock it stays black until the next wake. Changing Screensaver to Black during the clock turns the screen black at once; changing it to Off wakes the panel.
- **Clock style:** Digits (default) is the hour over the minute; Analog is an analog face with four large numerals, bar hands and the date as the weekday over the day and month (`TUESDAY` over `15/12`, `ÚTERÝ` over `15. 12.`). Analog has a second hand that sweeps by day and none at night; the choice applies at once while the clock shows, and an unknown stored value is read as Digits. The select follows the same rules as the others: it needs an API key and an unknown option is refused. The face is drawn in [Analog clock](panel-ui.md#analog-clock).
- **Black:** the backlight off; the browser keeps its connection, so the dashboard is current at wake-up.
- Falling asleep ends a [brightness adjustment](#brightness-while-auto-is-on), as turning the display off does. The Display light follows the backlight: off for Black, on for the clock. During the clock the Display light and Display brightness show the brightness the panel will wake to, not the clock's, so a scene saved then keeps the day brightness: a `light.turn_on` with a brightness or a transition (Adaptive Lighting, a scene) and Display brightness change that brightness, which by day moves the clock to 70 % of it and in a dark room leaves the clock as it is. During the clock only a plain `light.turn_on` (or one with only an effect) wakes the panel; from Black or a display that is off any `light.turn_on` wakes it. While the panel is awake, a plain one restarts the idle timer, and one with a brightness does not. Turning the Display light off during the clock turns the display off and ends an adjustment made during the clock. If the agent restarts during the clock, the panel comes back black with the backlight off, and the next wake returns to the brightness from before the restart (kept in `/run/wallview/screensaver-wake-duty`); a restart during Black comes back with the display off.
- **Wake:** a finger touching down on the screen (a lift or a finger moving that was already down does not), Presence turning on while Wake on presence is on (both for a display turned off only with the on-panel UI), turning the Display light on, Identify, a prompt on the panel, an announcement, a timer that rings and the start of a voice command. The update screen does not wake the panel; a touch shows it. From Black or a display that is off the backlight comes back at once at the brightness it had, or at Auto's present level; from the clock it fades there in about 400 ms. After the display was turned off, by the Display light or by Display off on the panel, Presence is ignored until it has been off for 5 s in a row, so the person who turned it off does not wake the panel again. After a wake by anything but a touch on the sleeping screen, the on-panel UI still swallows a touch for 1 s, so the finger that follows a wake by Presence does not press the dashboard.
- **Screen** says "screensaver" while the clock or black screen shows and "display off" while the display is off, whatever the UI reports. After a wake it is unknown until the UI reports its next screen, so it never says "screensaver" while the panel is awake.
- **After a voice command:** a command that woke the panel from the clock, Black or a display that is off is followed by the same state 10 s after the command ended, not after the whole Screensaver delay. Commands that follow each other (a follow-up, a second wake word) count from the last one. A touch, a change in the control centre, Presence turning on (with Wake on presence; after a display that is off, only once nobody was near for 5 s), an announcement, a timer that rings, Identify, a prompt or the info screen in those 10 s cancels the return, and the normal Screensaver delay runs; a press of Listen that is refused does not. The return to the clock or Black is also cancelled when the on-panel UI goes away or Screensaver is Off; the return to a display that is off is not. A display that Home Assistant turns off during a command stays off.
- **At night:** a wake (Presence, a touch, an announcement) does not return to a display that was turned off; the idle timer then leads to the screensaver. A voice command is the exception, see above. After a wake from a display turned off, that next sleep is Black even with Screensaver Clock, so a panel turned off at night does not light the room with the clock; a plain `light.turn_on`, a change of Screensaver or the room no longer being dark (the dark-room rule of [Auto brightness](#brightness-while-auto-is-on): above 2 lx for 5 s; the clock's own brightness follows the faster rule above) ends that, and the sleep after it is the clock again. To keep it dark all night, switch Screensaver to Black from an automation in the evening and back to Clock in the morning. To wake the panel when somebody enters the room, use an automation on a motion sensor that calls a plain `light.turn_on` on the Display light; Presence only sees what is close to the panel.
- An agent that starts while the backlight is off (for example after a restart with the display off or during Black) starts asleep, as if the display had been turned off: Screen says "display off" and Presence is ignored until nobody was near for 5 s.
- The settings and Screen are not available over MQTT; the MQTT Display light follows the same rules as the ESPHome one (`transition` counts as a brightness).

Release note for the first release with the screensaver: "After this update the panel starts a screensaver by default: the clock after 2 minutes without a touch or presence, once the on-panel UI runs. Set Screensaver to Off on the panel's device to keep the dashboard on, for example for a camera or photo dashboard. A touch or a hand near the panel now wakes a display that Home Assistant turned off. With Screensaver Black the Display light turns off by itself after the delay; during the clock it stays on and shows the brightness the panel will wake to. A `light.turn_on` with a brightness or a transition (Adaptive Lighting, scenes) no longer wakes the panel from the clock; a plain one does. Without the on-panel UI the screensaver settings have no effect."

## Sound sensor

Sound level and Sound presence tell Home Assistant that a room is in use when it is loud enough, for example people talking, without a motion sensor in view. They are off by default, because they keep the microphone open while Voice assistant is Off.

- **Only levels:** the agent computes one number per second from the microphone and nothing else; no audio is stored, sent or logged, and Home Assistant only gets the level and the on/off state.
- **What is measured:** the average of the two PDM microphones, as the voice assistant uses it, after its 100 Hz high-pass and before Microphone gain and echo cancellation, so changing the gain does not move the level. The RMS over 32 blocks of 32 ms (1.024 s) is given in dB relative to 16-bit full scale (dBFS; a full-scale sine reads −3 dBFS). On the development panel, measured on channel 2 alone before #334 (the average reads about 1 dB lower in a quiet room), the microphone's own noise is about −92 dBFS, speech at 1 m about −63 to −58 dBFS ([#164](voice-assistant.md#measured-facts-pdm-card-164)), and an occupied living room in the evening read −64 to −49 dBFS (median −59, 2026-12-12). It is not a sound pressure level; about −29 dBFS is roughly 94 dB SPL at this microphone.
- **Rate:** a change of 3 dB or more is sent at once; a smaller change at most every 30 s, so a steady room does not flood the recorder; a busy room, whose level moves by 3 dB most seconds, can send about one state per second. A presence change always sends the level that caused it. The level and presence are sent together.
- **Presence:** a 1 s level is loud when it reaches Sound threshold, and it is confirmed only if another loud level ended at most 5 s before it (up to 4 levels back; the 5 s is measured by the agent's clock when each level arrives). Presence turns on at the first confirmed level, the hold restarts only at a confirmed level, and presence turns off after Sound hold without one. Only levels the meter produced count; levels dropped for the panel's own sound (below) leave a gap, the clock keeps running, and a loud level before the gap still pairs with one after it within the 5 s. The first level after start can never be confirmed, so the sensor starts off; closing the capture or switching Sound sensor off also forgets the last loud level. The cost: presence comes on at the end of the second loud level, one level (1.02 s) later than before, so up to 2.05 s after the sound starts instead of up to 1.02 s (3.07 s instead of 2.05 s when the level in which the sound starts stays below the threshold), and one shout alone no longer counts.
  - **Why ([#347](https://github.com/bzumik1/wallview/issues/347), development panel, 2026-12-13, measured with Sound level):** in an empty home with a washing machine running in another room, 20 min (1200 levels) read p50 −66.4, p95 −65.1, p99 −64.4 and max −60.2 dBFS, and with one level enough that gave one false 120 s presence. Its loud levels were short knocks: 3–4 loud 32 ms blocks peaking at −51 to −55 dBFS against a level median 13 dB lower, and no two levels at or above −62 came within 10 s of each other, so the pair rule gives no false presence at any threshold from −62 to −58. A robot vacuum cleaning elsewhere in the flat did not raise the level (p99 −64.2); the quiet night floor is about −69. An occupied room in the evening reads −64 to −49 (median −59) and speech at 1 m about −64 to −59, so a threshold of −58 was rejected: it loses speech at 1 m. A 12 s announcement with its chime gave no level and presence stayed off.
  - **Not measured:** a robot vacuum passing near the panel, or a TV. Either may still count; a Home Assistant condition, for example the vacuum not cleaning, is the workaround.
- **The panel's own sound does not count:** while the panel plays anything (an answer, a chime, the wake sound, a timer, an announcement or the Speaker media player) and for 0.5 s after, the levels are dropped: Sound level keeps its last value and the hold keeps running. Echo cancellation is not used to tell the panel's sound from the room, because it is off by default and not yet confirmed on the panel ([aec.md](aec.md)); the codec's loopback of the panel's playback ([#164](voice-assistant.md#echo-reference-164)) is not read, only the microphone.
- **Shared capture:** the sound sensor uses the same `arecord` as the voice assistant, so the device is never opened twice. With Sound sensor on, the capture also stays open in Off and Button only, so Button only runs use it too and do not read the `input.raw` test file. The capture runs only while Home Assistant holds the panel's voice session (it does whenever it is connected); without Home Assistant there is no level.
- **Unknown, not zero:** while Sound sensor is off, Microphone mute is on, the capture is closed or has not delivered its first second, Sound level and Sound presence are unknown. Microphone mute always closes the capture, whatever Sound sensor says, and the panel's mute in the control centre does the same.
- **Settings:** stored in `/data/wallview/sound` (`enabled=off`, `threshold=-60`, `hold=120`); a missing file gives these defaults, a value outside its range is clamped. A setting that cannot be written is not applied and is logged; the entity shows its stored value again. They are read when the agent starts.
- **CPU (development panel, 2026-12-12, `utime + stime` from `/proc` over 120 s, twice each, Echo cancellation off, its default):** with Voice assistant Off, Sound sensor on costs the agent about 1.0 % of one core and `arecord` 0.33 %, about 0.3 % of the four cores (agent 1.75 % → 2.72 %). With Wake word on the panel the capture is open anyway and the meter's cost is within the noise (agent 8.57 % with the sensor off, 8.72 % with it on). With Echo cancellation on, Sound sensor also keeps the loopback `arecord` and the canceller running in Off and Button only; that cost is not measured.
- **Not done:** the screensaver does not wake on sound. Sound presence could later count as activity for [Wake on presence](#screensaver), or an automation can turn the Display light on from Sound presence today.
- The sound entities are not available over MQTT.

## Zigbee and Thread

The onboard EFR32MG21 (SM-044, UART5, `/dev/ttyS5`) runs one mode at a time, chosen with the **Radio mode** select on the panel's ESPHome device. The radio itself is always used by an integration in Home Assistant; the select only decides what the panel offers.

| Mode | Radio firmware | Panel | Home Assistant |
|---|---|---|---|
| Off | unchanged | UART closed | – |
| Zigbee coordinator | factory EZSP NCP (115200, software flow control) | raw TCP bridge on port 6638, mDNS `_zigbee-coordinator._tcp` | ZHA offers "WallView xxxx" automatically (`socket://<panel>:6638`, radio type EZSP); Zigbee2MQTT: `port: tcp://<panel>:6638`, `adapter: ember` (check the EZSP version first; ember rejects old firmware) |
| Zigbee coordinator, upgraded | EmberZNet 9.1.1.2 NCP built from source (EZSP 19, 115200, hardware flow control; on the development panel, first flashed 2026-11-30) or ITEAD's 8.0.2 (EZSP 14) | same bridge; hardware flow control for the 9.1.1.2 NCP, which reports it, or when `/data/wallview/radio-flow-control` says `hardware`, see [zigbee-radio-firmware.md](zigbee-radio-firmware.md#flow-control) | ZHA as above; Zigbee2MQTT `adapter: ember` |
| Thread border router | OpenThread RCP built from source (tested on the panel by hand), flashed by the agent after Apply radio mode | `otbr-agent` run by the agent, REST API on port 8081 (answers only the Home Assistant that holds the encrypted API), mDNS `_meshcop._udp`, see [radio-modes.md](radio-modes.md#thread-border-router) | add the **Open Thread Border Router** integration with `http://<panel>:8081`; Matter devices join through the Thread integration. Tested in the build VM against a simulated RCP; on the panel `otbr-agent` has only been started, without a Thread network, so the select hides Thread until the remaining panel tests (`/data/wallview/radio-thread-preview` shows it for the test, see [radio-modes.md](radio-modes.md#thread-border-router)) |
| Zigbee router | router image built from source, run on the development panel without joining a network, not in the OS (see [radio-modes.md](radio-modes.md#zigbee-router-mode)) | the agent drives the router CLI; offered only with `/data/wallview/radio-router-preview` | permit join in ZHA, then **Join Zigbee network**; **Zigbee network** text sensor; no join tested yet |

The bridge serves one host at a time and refuses further connections while it is connected, like ser2net. A second host taking over could make the radio leave its Zigbee network (Zigbee2MQTT's ember adapter forms a new network when its configuration does not match), and a port scan would cut ZHA off. A host that disappears without closing the connection is detected by TCP keepalive within about 25 s. With the factory NCP the UART runs without flow control; the radio's XON/XOFF bytes are passed to the host, which ignores them, so a lost XON cannot stall the bridge. The TCP port is not encrypted or authenticated, like ser2net or other network Zigbee coordinators; keep the panel on a trusted network. Switching the mode to Off closes the port and stops the advertisement; the network stays on the radio and ZHA reconnects when the mode is switched back.

- ZHA allows one coordinator per Home Assistant, so with several panels only one can be in Zigbee coordinator mode.
- ZHA stores the panel's IP address (`socket://<IP>:6638`), not its name, and does not follow a changed address. Give the panel a DHCP reservation. The ESPHome serial proxy (planned) removes this limitation.
- Over Wi-Fi, a stall of several seconds makes bellows reset the ASH connection; ZHA reconnects by itself.

Tested 2026-11-27 in the build VM against a pseudo terminal that answers like the panel's NCP (`WALLVIEW_RADIO_SERIAL` overrides the UART path): ASH reset answered through the bridge, a second host refused while the first is connected and accepted after it left, select and sensor states with aioesphomeapi, mDNS record with `radio_type=ezsp` and `serial_number`. On 2026-12-12 bellows and zigpy (`ControllerApplication.probe`, the call ZHA's setup makes) reached the panel's NCP through the bridge with and without host flow control ([test log](test-log.md)); not yet tested with Home Assistant's own ZHA or a Zigbee network.

## Bluetooth proxy

The panel can be an [ESPHome Bluetooth proxy](https://esphome.io/components/bluetooth_proxy/): with the **Bluetooth proxy** switch on, Home Assistant receives the BLE advertisements the panel hears, as from an ESP32 proxy (BTHome, Xiaomi, Shelly BLU and Govee sensors, room presence with Bermuda or Private BLE Device, Improv for other devices). Active connections (SwitchBot, locks) are not supported yet.

Bluetooth is off unless something needs it: with the switch off and Wi-Fi working, the agent powers the adapter down and soft-blocks it with rfkill, so the RTL8723DS, which shares its antenna with Wi-Fi, neither transmits nor listens. Improv turns it on by itself when there is no Wi-Fi and off again after provisioning; without Wi-Fi Bluetooth always comes on for Improv, so the switch cannot lock the panel out.

How it works (`agent/src/bluetooth/`):
- One owner decides the adapter's power from the holds (Improv) and the switch, and scans only while the switch is on and Home Assistant is subscribed to advertisements.
- Scanning is passive: a BlueZ advertisement monitor (flags patterns as Home Assistant uses on Linux) makes the kernel scan passively with the controller's duplicate filter off. The RTL8723DS has no Microsoft extension, so the kernel does not filter by the patterns (bluetoothd does) and reports every advertisement on the management socket, which is what the agent forwards. Without the monitor API (BlueZ without experimental interfaces) the agent falls back to BlueZ discovery, logged as "scanning with discovery": active scanning, but the controller's duplicate filter stays on, so each device is reported only about once per discovery cycle, too rarely for presence.
- The owner checks the adapter every 5 s: with nothing needing Bluetooth it switches it off again if anything turned it on (bluetoothd powers an adapter on when it appears or is unblocked), and with the switch on it powers it on again if it lost power. Improv retries every 5 s while there is no Wi-Fi, keeping Bluetooth on. `/etc/bluetooth/main.conf` turns on the experimental interfaces and sets a scan window of 30 ms every 320 ms (ESPHome's default), to leave the shared antenna to Wi-Fi most of the time.
- The raw advertisement data (address, address type, RSSI, up to 62 bytes cut at an AD structure) comes from the kernel's management socket (`Device Found` and `Advertisement Monitor Device Found` events), because BlueZ's D-Bus API only offers parsed and merged device properties. It is sent to Home Assistant in batches of up to 16 every 100 ms (`BluetoothLERawAdvertisementsResponse`); a subscriber that falls more than 256 advertisements behind loses the newest ones.
- The device info reports the proxy features (passive scan, raw advertisements) and the adapter's address only while the switch is on; switching closes the API connection so Home Assistant reconnects and reads them again.

Tested 2026-11-27 on the development panel (kernel 6.18.63, BlueZ 5.79, agent from `/tmp`, `main.conf` bind-mounted):
- 50 power off/on cycles of the RTL8723DS (30 with rfkill, 20 with `bluetoothctl` only): one short system-wide stall (panfrost timeout, SDIO interrupt latency, then `hci0: command 0x0c45 tx timeout`) with a Wi-Fi re-association of about 5 s on cycle 10; the other 49 and a 2-minute idle control without errors or lost pings. Probably a rare stall that a power-on overlapped; the agent switches Bluetooth only on state changes.
- Switch off: Bluetooth off (rfkill soft 1, unpowered) within 9 s of the agent's start, stays off, Home Assistant stays connected.
- Switch on: "scanning passively with an advertisement monitor" (no discovery fallback; `Adv Monitor Manager created with supported features:0x00000000`, so bluetoothd filters), Home Assistant reconnects within 13 s and lists the panel as a Bluetooth scanner; about 26 Bluetooth UART interrupts per second; `bluetoothd`, `dbus-daemon` and the agent at 0 % CPU.
- Ping over Wi-Fi (60 packets, avg/max): 5.1/11.5 ms with the switch off, 6.7/33.4 ms with it on, no loss.
- Switch off again: Bluetooth off within 1 s.
- BlueZ 5.79 warns `Unknown key ScanIntervalAdvMonitor` and `ScanWindowAdvMonitor` (its list of known keys spells them `…AdvMonitoring`), but its parser reads exactly these names, so the values apply. The `Unable set contents for /var/lib/bluetooth/…` errors come from the read-only root, independent of the proxy.
- Not yet checked: the number of advertisements Home Assistant shows for the panel, and Improv without Wi-Fi (needs someone at the panel).

Way back on the panel: `echo 0 > /sys/class/rfkill/rfkillN/soft` (the Bluetooth one) and `rm /data/wallview/bluetooth-proxy`; nothing keeps the rfkill state across a reboot.

## Filler words

When an answer is slow, a panel says one short phrase ("Moment.") over its thinking sound, in the voice of its answers. The panel has no phrases and no voice of its own: the WallView integration makes them with the text-to-speech of the panel's Assist pipeline and sends them to the panel, for every approved panel whose firmware has the `voice_fillers_use`, `voice_fillers_put` and `voice_fillers_commit` actions (older firmware gets nothing). The panel's **Filler words** and **Thinking sound** switches decide whether they play; when and how is the agent's side, `docs/voice-assistant.md`. It needs nothing but the integration, and it only reads the Assist configuration.

- **Languages.** Czech and English, chosen by the pipeline's text-to-speech language. Other languages, a pipeline without text-to-speech, and an engine whose default options differ every time they are read (no set could be named for it; one warning in the log) get no filler words. Every phrase fits any request, a command as well as a question.
- **Key.** The set is named by a hash of the engine, language, voice, the engine's default options and the phrases. The panel plays a set only while its key is the current one, so after a change of voice it stays silent until the new set has arrived. The integration sends the key, with the panel's wake word choices, when Home Assistant starts and when the panel connects or asks, and again when they change: it checks when the **Assistant**, **Assistant 2** or a wake word select, a pipeline or a text-to-speech entity changes, and when a voice command starts. **Assistant 2** gets its own key; only the set of the first assistant is generated.
- **Generation.** 12 phrases in Czech, 10 in English, one at a time, only while no voice satellite has been in a command for 5 s, and for one panel at a time. Panels with the same voice share the result. Each phrase is converted to 16 kHz mono, its silence is cut off and it must be 0.2 to 1.5 s long; a phrase that fails is left out, and a set with fewer than 4 phrases is not sent. If the engine fails, the integration tries again after 2 min, 10 min, 1 h and then every 6 h. A set the panel refuses is pushed again from the kept audio for 1 h, then dropped, and made again when the panel next connects. One voice is synthesized at most 6 times without its set reaching a panel (failed runs and sets no panel took); every set a panel confirms starts the count again. At the limit Home Assistant logs a warning and makes nothing more for that voice until it restarts or the set is regenerated.
- **Cost.** A cloud engine charges for the phrases, about 110 characters for every new voice. Home Assistant's text-to-speech cache keeps the audio like that of any answer.
- **Regenerating.** A voice changed outside Home Assistant under the same name (edited on the engine's website, another model behind it) keeps its key. The action `wallview.regenerate_voice_fillers` (optional `device_id`: the panel's ESPHome device; without it all panels) makes the set again and starts that count anew, past Home Assistant's cache on disk; audio used in the last few minutes may still come from its cache in memory, so wait 5 minutes after the last generation.
- **Diagnostics.** The panel's diagnostics download has `voice_fillers`: the current `key` and `key_2`, the keys the panel holds (`held`), the last generation (`accepted`, `rejected` with the reason, or `error`), `attempts` and `push_error`.

## Incidents, diagnostics and repairs

Incidents (crashes, power cuts, overheating, recoveries; design in [logging.md](logging.md#delivery-to-home-assistant)) reach Home Assistant through the panel's ESPHome connection: the event entity **Incident** and the bus event `esphome.wallview_incident`. Both work without the WallView integration. The integration adds a diagnostics download, a replay of incidents missed during Home Assistant's start, and repair issues, for every approved panel (WallView config entry).

### Diagnostics download

"Download diagnostics" on a panel's WallView entry calls the panel's ESPHome action `esphome.<device_name>_diagnostics` with `return_response` (device name from the ESPHome config entry of the same MAC address, at most 25 s) and puts its JSON answer under `panel` (the integration's own state of the [filler words](#filler-words) is under `voice_fillers`). The panel redacts its text itself. The integration adds its own entry under `entry` with `unique_id`, `user_id` and `refresh_token_id` replaced by `**REDACTED**` (`async_redact_data` works on key names). The entry title is left out, because it ends in two bytes of the MAC address and the download is meant to be shared. When there is no answer, `panel` holds `error` and `message` instead:

| `error` | Meaning |
|---|---|
| `not_in_esphome` | the panel is not set up in the ESPHome integration |
| `action_missing` | the panel's firmware has no `diagnostics` action with a response, or the panel has not connected since it was added |
| `timeout` | no answer within 25 s |
| `call_failed` | the panel is offline, the call failed or the action expects arguments; the message gives no details, because Home Assistant's error text names the panel's host |

### Replay at start

Automations attach their triggers only late in Home Assistant's start, so an incident the panel delivers while Home Assistant is starting reaches no automation. The integration listens to `esphome.wallview_incident` from its setup on and keeps, in its store `wallview.incidents`, every `incident_id` of the last 7 days (at most 500 per panel) with whether automations could catch it when it arrived. They cannot before Home Assistant's start has finished (also when it is stopped during the start), and not from 55 s after it began to stop: Home Assistant starts no automation runs from 60 s after the stop on, while the panel's ESPHome connection stays open until the end. An incident that arrives then waits for the next start. From the stop on, the store is saved without the one-second delay: by Home Assistant's final write, or at once once that has begun, because a delayed write may no longer reach the disk. It accepts an `incident_id` only in the panel's spool file name format (letters, digits, `-`, `_`, `.`, at most 80) and keeps only the documented fields, each cut at 255 characters.

- Once Home Assistant has started, it calls `esphome.<device_name>_replay_incidents` of every panel (25 s at most; a panel that is offline or has older firmware is skipped and logged). The panel then sends what it still has queued and re-sends the incidents of the last 24 hours with `repeat: "true"`.
- It fires its own event `wallview_incident` (the same data, `device_id` copied, `repeat: "false"`) exactly once for every incident that arrived while no automation could catch it, and for every replayed `incident_id` it has never seen.
- A replayed incident counts as missed only for a panel whose entry was set up when Home Assistant started and already in the store, so installing the integration, adding a panel or enabling its entry again does not repeat the last day's incidents. A panel set up while Home Assistant runs gets a replay at once, which only fills the store and raises no repair issue.
- Duplicates stay possible where the panel's delivery is at least once (a connection lost before the ping response), when Home Assistant stops without writing its store (power loss), and for an incident delivered while Home Assistant arms its automations at the very end of its start: an automation armed already sees it, and it is passed on at the start as well.

### Repair issues

| Issue | When |
|---|---|
| "… restarted after a fault three times" | the panel's **Fault restarts** sensor rose by 3 within 24 hours |
| "… overheated" | an incident of kind `overheating` |
| "… had a kernel crash" | an incident of kind `kernel_crash` |
| "… went back to the previous version" | an update result `rolled back` |
| "The update of … failed" | an update result `failed` |

The fault, overheating and kernel crash issues go away 7 days after the last such restart or incident that Home Assistant received. Reloading the entry keeps the issues, and whether they were ignored; disabling or removing it removes them. The store `wallview.issues` keeps the counter, the restart times and the incident times, so the window survives restarts of Home Assistant. A rise seen after more than 24 hours without a reading of the counter (the panel or Home Assistant was off) counts as one restart, because when the others happened is unknown. A counter that goes down (the panel's `/data` was reset) starts again from the new value. The sensor is found by its unique id among the entities of the panel's ESPHome entry: `<mac>/0/sensor/Fault restarts`, or `<mac>-sensor-fault_restarts` from Home Assistant versions before the ESPHome unique id migration.

The update issue (one per panel, named with the version and the reason) goes away with the next `good` result. A new `rolled back` or `failed` result replaces it and shows again even when the previous one was ignored; `refused` and `unknown` leave it as it is, since a refusal answers a press of Install and its reason is already in **Last update detail**. The panel sends its current result in the event `esphome.wallview_update_result` on every connection (`docs/ota.md`, "Implementation: install (step 7b)"), so the integration handles each `result_id` once, whatever `repeat` says: a result that settles an interrupted update can come again with the same id and `repeat: "false"`. The store `wallview.updates` keeps the last handled id and the open issue of every panel, so neither a restart of Home Assistant nor a reconnect of the panel raises an ignored issue again. Results of a panel whose entry is not disabled but not loaded (its setup failed or it was unloaded) are recorded and their issue appears when the entry is loaded. A result that arrives before the integration listens (ESPHome connected first at the start of Home Assistant) or while the entry is disabled is dropped, but the panel sends its current result again, as a repeat, whenever `replay_incidents` is called; the integration calls it once Home Assistant has started and on every later setup of the entry, so such a result is handled then. Disabling the entry removes the issue and enabling it shows it again, even when it was ignored; removing the entry forgets the panel.

### Notification blueprint

[`blueprints/automation/wallview/incident_notification.yaml`](../blueprints/automation/wallview/incident_notification.yaml) sends a notification for every incident of a chosen panel at or above a minimum severity, and optionally when the panel has been unavailable for a number of minutes (the only sign of a panel stuck in the rescue system). It works without the WallView integration; with it, incidents delivered during Home Assistant's start notify too.

To import it: Settings → Automations & scenes → Blueprints → Import blueprint, with the URL `https://github.com/bzumik1/wallview/blob/main/blueprints/automation/wallview/incident_notification.yaml`. Then create an automation from it, choose the panel's ESPHome device and the notification action. The default action creates a persistent notification; any other action can use the variables `title` and `message`, for example `notify.mobile_app_<phone>` with `title: "{{ title }}"` and `message: "{{ message }}"`.

- Incidents: the event `esphome.wallview_incident` with `repeat: "false"` (quoted, an unquoted `false` would be a boolean and never match the string) and the integration's `wallview_incident`, both for the chosen device. Each incident notifies once, apart from the rare duplicates of an at-least-once delivery.
- Unavailable: every entity of the panel unavailable for the chosen minutes; for a panel that is already down when Home Assistant starts, a `homeassistant: start` trigger waits the same time and checks again.
- The title names the panel and the kind (a kind the blueprint does not know reads "Incident"); the message starts with the severity and gives the redacted detail and, for a merged incident, the count. It runs up to 100 notifications at once, so a backlog delivered after an outage is not cut off.

Home Assistant accepts `esphome.*` events from every ESPHome device it has adopted, and a device can put any `device_id` into the event's data. An incident, its repair issue and its notification are therefore only as trustworthy as the ESPHome devices in Home Assistant.

## Protocol details

- `agent/proto/api.proto` and `api_options.proto` come unchanged from aioesphomeapi (MIT); Rust code is generated at build time with `prost` and `protox` (no `protoc` needed).
- Noise `Noise_NNpsk0_25519_ChaChaPoly_SHA256`, panel is the responder, prologue `NoiseAPIInit\0\0`; server hello carries protocol `0x01`, node name and MAC; frames `0x01, length (u16 BE), ciphertext`, plaintext `type (u16 BE), length (u16 BE), protobuf`.
- API version 1.10, TCP port 6053.

Tested 2026-11-26 against the panel with aioesphomeapi 46.31 (the library Home Assistant uses): zero-key connection, key provisioning, zero key rejected afterwards, reconnection with the new key, all 13 entities, states, brightness commands. Tested the same day with a fresh Home Assistant 2026.11.3 (agent in the build VM with a dummy `wlan0`): discovery, adding without a key, key provisioning, encrypted reconnection, entities and the action.

## Optional: MQTT

If `/data/wallview/mqtt.conf` exists, the agent also publishes MQTT discovery (display light, illuminance, proximity, CPU temperature, restart, dashboard URL):

```
host=192.168.1.10
port=1883
username=wallview
password=secret
```

## Kiosk login

WPE WebKit has no on-screen keyboard, so the Home Assistant login page cannot be used on the panel. There are two ways to sign in the kiosk.

### Automatic: WallView integration (recommended)

`custom_components/wallview` is a small Home Assistant integration, installed once through HACS (this repository, category Integration). It needs no password and no typing on the panel:

1. The integration discovers each panel through the same mDNS record as ESPHome (`_esphomelib._tcp`, `project_name=WallView*`) and shows "WallView xxxx". "Submit" approves it.
2. As soon as the panel's ESPHome action `pair` exists (the panel is also added in ESPHome, in either order), the integration creates a one-time code (random, valid for 10 minutes, older codes of the panel are dropped) and calls `esphome.<device_name>_pair`, with the device name taken from the ESPHome config entry of the same MAC address. The code travels over the encrypted ESPHome connection.
3. The agent writes it to `/data/wallview/pairing` and restarts the kiosk. The kiosk script passes it once to the start page and deletes the file.
4. The start page sends the code and the client ID `<origin>/` to `<Home Assistant>/api/wallview/pair` (POST). The integration accepts it only from the panel's own IP address (host of the ESPHome config entry) and only once; a code that leaked to another device is useless. The client ID must be the Home Assistant origin the request was sent to (`http(s)://<host>/`), the one the frontend uses. It creates a refresh token for the user "WallView" (created on first use: no administrator rights, local network only). The token has Home Assistant's normal expiry: it stays valid while it is used and expires after 90 days without use; the kiosk refreshes it constantly, a panel that was off longer signs in again with "Sign in again".
5. The start page opens `<Home Assistant>/api/wallview/pair#tokens=…&next=<dashboard>`. That page comes from the Home Assistant origin and takes the tokens from the URL fragment (never sent to a server or logged). It stores them in the frontend's `hassTokens`, exactly like a normal login with "Keep me logged in", and opens the dashboard. It opens `next` only as an absolute URL on its own origin and only for a path that the panel may show (`docs/chromium.md` D4): a path under `/api/` or `/auth/` (also after percent decoding) becomes `/`; a query is kept only when it is exactly `?panel=` with a 32-character lower-case device ID under `/wallview`, otherwise it is dropped and the path kept; a fragment is dropped. It stores the tokens only when they have the expected shape (string access, refresh and token type, positive `expires_in`); otherwise it stores nothing and still opens `next`, so a browser that is not signed in lands on Home Assistant's login page, which the agent detects (`docs/chromium.md` D4, authorize detection) instead of the page being stuck.
6. If the code is rejected (expired, Home Assistant restarted, other Home Assistant), the start page shows the touch keyboard sign-in with the reason.

Each panel has its own refresh token (named after the panel, visible on the WallView user's profile). Pairing again replaces it, and removing the panel from the integration revokes it; removing the last panel also removes the "WallView" user. A panel approved before it is added in ESPHome gets a repair issue "Add … in ESPHome", which disappears once the first code is delivered. Dashboards shown on the panel must be visible to the "WallView" user.

Signing in again: the button "Sign in again" on the panel's ESPHome device makes the agent fire the event `esphome.wallview_sign_in_requested` (ESPHome `HomeassistantActionRequest` with `is_event`, sent on every connection that subscribed to Home Assistant actions; Home Assistant forwards device events without the "allow actions" option and adds the device ID). The integration maps the device ID to the ESPHome device, its MAC address and the approved WallView entry and sends a new one-time code as above. Events for unknown devices are ignored. A device that fakes another panel's device ID can only make that panel receive a code it alone can redeem.

One device per panel: since Home Assistant 2026 a device belongs to exactly one config entry, and devices of different integrations with the same MAC address are no longer merged. The WallView integration therefore has no device and no entities of its own (`integration_type: service`); everything about the panel lives on its ESPHome device. Config entries from version 0.1 of the integration (with a "Sign in kiosk" button on a second device) are migrated: the button and the extra device are removed. This follows a review of how comparable projects do it: devices that speak the ESPHome API (for example linux-voice-assistant) live only in ESPHome; none of them sign a kiosk in, which is the one thing that needs code inside Home Assistant.

After the panel stores its encryption key, the agent closes every open API connection, including unencrypted ones opened before, as ESPHome firmware does.

Removing the panel's ESPHome device in Home Assistant clears its key: Home Assistant sends an empty key over the encrypted connection, and forgets its own copy only when the panel answers with success. The agent accepts an empty key only on a connection encrypted with the stored key and opened after the last key change. It then:
- raises the kiosk's sign-in generation (written first, so a power cut cannot leave the panel unkeyed with the kiosk still on the dashboard);
- deletes `/data/wallview/api.key` and syncs the directory;
- closes every API connection;
- announces itself without a key again (`api_provisioning=zero-psk`);
- restarts the kiosk, which then shows the sign-in page instead of the dashboard.

The panel can then be added again from scratch. Before, it rejected the empty key and stayed keyed until `api.key` was deleted over SSH. If Home Assistant cannot reach the panel when the device is removed, it keeps the key and uses it when the panel is added again.

What stays: the browser profile keeps the old Home Assistant tokens. Pairing again with the same Home Assistant replaces and revokes them. When the panel goes to another Home Assistant, also remove its WallView entry in the old one; otherwise the old token stays valid until it expires after 90 days without use. While the panel has no key, the first device on the network that provisions one controls the API, as on a first start; such a device can also point the kiosk at another origin with "Dashboard URL". The rule in `docs/panel-ui.md` that only pairing sets the dashboard's origin closes that (#92).

Every key change applies only on connections opened after it: a connection whose handshake started before the change can neither store nor clear a key, and is closed at its next message. During the handshake each read waits at most 10 s. `agent/e2e/key-clear.sh` checks storing, refusing and clearing the key end to end in the build VM: it runs the agent in a private mount and network namespace against `aioesphomeapi`, the client library Home Assistant uses. A unit test covers connections opened before a key change.

Tested 2026-11-26 with Home Assistant 2026.11.3 in the build VM: migration from 0.1 (button and second device removed, only the ESPHome device left), "Sign in again" on the ESPHome device delivering a new code to `/data/wallview/pairing`, an event with an unknown device ID ignored. Earlier the same day with the agent and the start page in Chrome. Covered: discovery, approval before and after adding in ESPHome, key provisioning with a single encrypted connection left, code delivery, rejection from another IP address with fallback to the keyboard, success from the panel address, reuse rejected, token expiry, the token page signing the frontend in as "WallView", token replaced on re-pairing. An earlier version was reviewed by Fable 5.2; its findings are fixed in this design.

### Development and quality

The integration uses strict typing, Ruff with Core's rule set, translated exceptions and repair issues, a Bronze quality scale checklist and local brand images. The unit tests use `pytest-homeassistant-custom-component`, which pins its own Core version. They require 100 % line coverage.

```
pip install -r requirements_test.txt
ruff format --check && ruff check && mypy && pytest --cov
```

The separate Core smoke test copies the shipped component into a temporary configuration directory. It checks the HACS minimum version, runs discovery with a synthetic panel and verifies entry setup, frontend registration, service validation, options and unload. Run it in a fresh Python 3.14 environment to keep Core independent of the pytest fixture package.

```
python -m pip install -r requirements_core.txt
python -I tests/core_smoke.py
```

`.github/workflows/integration.yml` runs both suites, hassfest and HACS validation on integration changes. Core acceptance itself is not likely yet: new integrations go to the Marketplace first and need an established user base, and no core integration creates users or issues tokens, which would need an architecture discussion. The core-friendly alternative is a sign-in on the panel side with Home Assistant's standard authorization flow (QR code), planned for later.

### Manual: touch keyboard

Without the integration, the start page signs in itself:

1. Once the dashboard URL answers and the panel is not signed in to that Home Assistant, it shows "Sign in to Home Assistant" with its own touch keyboard (letters, numbers, symbols).
2. It runs the Home Assistant `login_flow` (`/auth/providers`, `/auth/login_flow`, provider `homeassistant`, client ID `<origin>/`, two-factor code supported). Cog runs with `--allow-universal-access-from-file-urls` so the local page may call Home Assistant without CORS.
3. With the authorization code it opens the dashboard as `<dashboard>?auth_callback=1&code=…&state=base64({hassUrl, clientId})&storeToken=true`. The Home Assistant frontend exchanges the code for tokens and keeps them in its local storage under `/data/xdg`, exactly as after a normal login with "Keep me logged in".
4. The launcher remembers in its own local storage that it is signed in to this origin.

The "Sign in again" button (ESPHome device) increments `/data/wallview/sign-in` and restarts the kiosk; the launcher then shows the sign-in screen again (for example after the tokens were revoked or to change the user).

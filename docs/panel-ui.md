# On-panel UI

Design of the screens WallView OS shows on the panel itself, the part of phase 4 of the [project plan](plan/plan.md) that has to work without Home Assistant: first start, offline screen, panel info, confirmation prompts, update screen, display off and screensaver. The dashboard, its theme and cards stay in Home Assistant and are not part of this document ([UI in Home Assistant](plan/plan.md#ui-in-home-assistant-decided)).

Status: draft for review, not implemented. Mockups of every screen: [`design/panel-ui/mockups.html`](design/panel-ui/mockups.html).

Jakub's direction (2026-12-01):
- The on-panel UI is a native program written in Rust, as snappy as possible.
- It is mainly informative: it says what the panel is doing and what the person should do next ("Connecting to Wi-Fi HomeNet", "Send Wi-Fi from Home Assistant", "Add the panel in Home Assistant").
- Everything is configured from Home Assistant: Wi-Fi through Improv, settings on the panel's device page. The panel takes input only where physical presence is the point (confirmations) or where Home Assistant cannot reach it ([no-Bluetooth fallback](#when-home-assistant-cannot-send-wi-fi)).
- There is no USB access to installed panels, so every path, including recovery, works over the air.

## Decisions to make

| Question | Options | Recommendation |
|---|---|---|
| Improv authorisation | a tap on the panel every time; no tap on the very first start | a tap every time ([prompts](#confirmation-prompts)) |
| Wi-Fi when Home Assistant has no Bluetooth near the panel | on-panel entry (network list, keyboard); panel's own access point with a captive page; none (Improv only) | on-panel entry, offered only after Bluetooth setup had a chance ([fallback](#when-home-assistant-cannot-send-wi-fi)) |
| Kiosk sign-in | WallView integration only; also a manual sign-in on the panel | integration as the main path, manual sign-in as fallback with the same keyboard |
| Panel info (corner gesture) | information only; information with Restart, Change Wi-Fi and Factory reset | information with those three actions, each confirmed on the panel |
| How the UI and the browser share the display | A: stop the browser; B: seatd session switch; C: own Wayland compositor | B, accepted only after the [spike](#spike-session-switching) meets its numbers; C if it does not |
| How the UI draws | own thin layer on `tiny-skia`; LVGL through FFI; iced | own layer on `tiny-skia` ([rendering](#rendering)) |
| Screensaver on the panel | local timer with Off, Black, Clock; photos only in Home Assistant | as listed; default Black after 2 min |
| Rollback notice | on the screen; Home Assistant only | Home Assistant only, plus a line in Panel info |

## Writing for the screen

- One screen says one thing: what is happening, and what to do if anything. Short sentences, no jargon on the panel: "Bluetooth" rather than "Improv", "Home Assistant" rather than "mDNS" or "ESPHome API".
- The panel's name ("WallView A1B2") is shown wherever the person has to find the panel in Home Assistant, exactly as Home Assistant shows it.
- Errors name the cause in plain words and the next step ("HomeNet did not accept the password. Send Wi-Fi from Home Assistant again.").
- Progress is visible: setup shows its three steps, long operations show a bar.
- Nothing on the panel asks for a choice that Home Assistant can make.

## Physical frame

- Display 480×480 px, 72 mm wide: 6.67 px/mm. The kiosk lays the dashboard out at device scale 1.5 (320×320 CSS px), so the native UI uses the same unit: **1 dp = 1.5 px = 0.225 mm**, and the screen is 320×320 dp. Type sizes and colours then match the Home Assistant theme, and the change from a native screen to the dashboard does not jump.
- Touch targets at least 44 dp (66 px, 9.9 mm), as the plan asks (60–65 px). The fallback keyboard is the only exception: 6.5 mm wide keys, 44 dp high, with a magnified key preview above the finger, like phone keyboards (5–6 mm keys).
- Type from the design kit: H1 32, H2 24, H3 18, Body 16, Label 14 dp; status text at least 13 dp; the clock 88 dp Light (about 20 mm, readable across a room). Colour tokens from [`design/README.md`](design/README.md); dark theme only.
- Glass and glow only as pre-rendered layers, no live blur.
- Static screens shown for hours (setup waiting, offline clock, night clock) shift by up to 4 px every few minutes against image retention.

## Architecture

```
            ┌──────────────────── seatd (one per panel) ────────────────────┐
            │  session 1: wallview-ui            session 2: cage + browser   │
            └──────────────┬──────────────────────────────┬─────────────────┘
                           │ DRM, touch (revoked when      │ DRM, touch
                           │ inactive)                     │
  wallview-touch ──uinput──┴───────────────────────────────┘
                           │
            /run/wallview/ui.sock (state, commands)
                           │
                    wallview-agent ── ESPHome API, Improv ── Home Assistant
                           │
              kiosk supervisor (navigate, reload, page loaded)
```

- **`wallview-ui`** (new, Rust, a second binary of the `agent/` crate): draws every native screen, reads touch on them and decides which screen is shown ([screen manager](#screen-manager)). It runs as its own unprivileged user with access to the seatd socket and holds no secret on disk; a Wi-Fi password typed in the fallback goes straight to the agent.
- **`wallview-agent`** keeps the facts and does the work: Wi-Fi state and errors, Improv, Home Assistant discovery and reachability, sign-in and pairing over HTTP, update state, prompt requests, time sync, last known values, backlight and presence.
- **Kiosk** (Chromium under cage by default, WebKit as backup, see the Chromium thread's plan): shows only Home Assistant. Its supervisor accepts "navigate to URL" and "reload" from the agent and reports when a page has loaded.
- `launcher.html`, its JavaScript keyboard and the browser flags that let a `file://` page talk to Home Assistant are removed.

A separate process for the UI, not a thread in the agent: a stuck frame or a crash in drawing code must not drop the Home Assistant connection, the UI needs the display and input devices and the agent does not, and the UI runs without the agent's privileges.

### Display sharing

Only one process can drive the display at a time (DRM master), and only that process should get touches.

| | A. Stop the browser | B. seatd session switch | C. Own compositor |
|---|---|---|---|
| How | the kiosk is stopped while a native screen shows and started again afterwards | `wallview-ui` and cage are two seatd sessions on two VTs; switching the session hands over DRM master and the input devices; the browser keeps running but cannot draw or get touches | a Rust Wayland compositor (smithay) replaces cage; it shows the browser's buffer directly and draws the native screens itself, on a separate hardware plane over the dashboard where needed |
| Native screen → dashboard | browser start plus loading Home Assistant: seconds | estimated under 0.1 s, to be measured | one frame (16.7 ms) |
| Prompt over the dashboard | dashboard reloads afterwards | switch, dashboard unchanged afterwards | drawn over the dashboard |
| Browser while hidden | not running | running, not drawing (no frame callbacks), Home Assistant connection stays up | running, not drawing |
| Gesture over the dashboard | no | no (the browser's session owns input) | yes, the compositor sees every touch first |
| Own code | small | moderate: libseat in `wallview-ui`, session handling in the kiosk start | large: a compositor is a critical component; WebKit has to run as a Wayland client |
| Risk | none new | a session switch might cause a modeset (panel blanking) or a cage or Chromium bug; measured in the spike | Chromium's and WebKit's Wayland expectations, direct scanout on the Rockchip VOP, frame pacing |

**Recommendation: B**, if the spike meets its acceptance numbers; otherwise C. A stays as the fallback when a session switch fails (cage dead, browser hung), so a prompt or the offline screen always appears.

The drawing code does not depend on the choice: it renders into a buffer, and a presenter hands the buffer to DRM (A and B) or to the compositor (C). The Chromium thread already lists "cage against a minimal compositor" as a later tuning step; if that happens, C is the same work.

#### Spike: session switching

On the development panel, from RAM, under the panel lock. Not merged.

- seatd with two sessions: a minimal Rust client on DRM through libseat, and cage with Chromium showing a Home Assistant dashboard.
- Acceptance:
  - touch-up on the native screen to the first dashboard frame, and the reverse, at most 100 ms (median) and 150 ms (worst of 200 switches), from `tools/perf` frame logging;
  - no black frame and no modeset: same mode on both sides, the CRTC stays on, only the plane's framebuffer changes;
  - Chromium keeps its Home Assistant connection while inactive for 30 min and draws correctly after 1000 switches;
  - no touch reaches the inactive session (event counts on both sides);
  - memory and CPU of the inactive browser over 1 h.
- Also checked: WebKit as the backup engine, either under cage (WPE Wayland platform) or with libseat in `wallview-browser`; how long Home Assistant's frontend takes to reconnect on its own after outages of 1, 5 and 30 min.
- The result decides between B and C and is reported to Jakub.

### Rendering

| | Own layer on `tiny-skia` | LVGL (C) through FFI | iced |
|---|---|---|---|
| Speed | software rendering into DRM dumb buffers, as `wallview-splash` does today at 60 fps on this panel; redraws only what changed | very fast software renderer built for small displays | redraws and lays out the whole window on every change |
| Start | first frame well under 100 ms, no GPU or Mesa initialisation | same | needs its own DRM and input glue |
| Widgets | own: text, button, step list, progress, QR code, ring; keyboard and list only for the fallback | many ready-made, including a keyboard | many ready-made |
| Look | exactly the design kit | needs theming, fonts converted | needs theming |
| Licences | `tiny-skia` BSD-3-Clause, text and DRM crates MIT/Apache-2.0 | MIT | MIT |
| Elsewhere | can draw golden's rescue screen (no Mesa there) | plan names LVGL as the long-term fallback for a native dashboard | — |

**Recommendation: own layer on `tiny-skia`.** The screens are few and mostly static text, a hand-written layer keeps every frame under our control (locked 60 fps, damage-only redraws, no idle frames) and stays pure Rust. Slint is not an option: GPLv3 or a paid licence for embedded use, while WallView's userspace is MIT.

- Frames: XRGB8888 dumb buffers, two or three, page flips on vblank through the atomic API, in step with the display's refresh rate. Nothing is drawn while nothing changes; the clock redraws once a minute.
- Feedback on touch-down in the next frame; actions on touch-up. Transitions only move or fade whole pre-rendered layers, 150 ms or less.
- Text: Inter static instances (Light, Regular, Medium, Semibold) converted from the bundled variable font at build time, subset to Latin with Latin Extended-A (Czech) and the symbols used; glyph cache per size. Characters Inter lacks (for example in an SSID) show as a box.
- Icons: a small set of vector paths in the design kit's line style.
- Logo: the breathing animation of `wallview-splash` (pre-rendered layers, opacity steps locked to the refresh rate, keyframes from [`design/README.md`](design/README.md)), so the boot screen continues from the splash's last frame.
- Measured on the panel: frame time per screen and animation (budget 8 ms), first frame after start, touch-to-photon with the existing touch probes.

### Input

- Touch comes from the "WallView touchscreen" uinput device of `wallview-touch`, opened through libseat, so it is revoked while the browser's session is active. `wallview-touch` itself does not change.
- One finger: tap (touch-down to touch-up within 8 dp), long press (panel info), hold (confirm), drag (fallback lists). Touches that started before a screen appeared are ignored until lifted.
- While the display is off, the UI's session is active ([display off](#display-off-screensaver-and-night)), so a touch on the dark screen only wakes it and never reaches the dashboard.

### UI and agent

`/run/wallview/ui.sock`, a Unix stream socket with one JSON object per line; the agent accepts only the `wallview-ui` user (`SO_PEERCRED`).

- Agent to UI: a state snapshot on connect and on every change: setup step; Wi-Fi (configured, SSID, state, signal, address, error reason, visible 2.4 GHz networks while setup shows); Bluetooth setup (off, waiting for authorisation, authorised, receiving); Home Assistant (URL, name, ESPHome connected, reachable since or unreachable since, signed in); time (synchronised, source); update (state, versions, progress, detail); pending prompt (id, kind, deadline, data); identify; last known values; display (on, screensaver, dark room); panel info.
- UI to agent: answer prompt (id, accept, keep), retry, start Bluetooth setup, fallback Wi-Fi (scan, connect), fallback sign-in, restart, factory reset request, and the screen now shown.
- Passwords are never logged by either side.

### Screen manager

`wallview-ui` picks the screen from the agent's facts by priority; a pure function, unit-tested with a table of situations.

| Priority | Screen | Shown when |
|---|---|---|
| 1 | Prompt | the agent has a pending confirmation request |
| 2 | Update | an update is downloading, installing or restarting the panel |
| 3 | Restart, reset | the panel is restarting or resetting |
| 4 | Identify | Home Assistant or a Bluetooth client asked the panel to identify itself (10 s) |
| 5 | Setup | no Wi-Fi configured, Home Assistant has not added the panel, or the kiosk is not signed in |
| 6 | Panel info | opened by the corner gesture; closes after 2 min without a touch |
| 7 | Display off, screensaver | the idle timer ran out, or Home Assistant turned the display off |
| 8 | Offline | Wi-Fi down for 20 s, or Home Assistant unreachable for 45 s |
| 9 | Boot | the dashboard has not loaded yet, or the browser is restarting |
| 10 | Dashboard | Home Assistant reachable, signed in, the dashboard page loaded |

The browser starts only once a Home Assistant URL is known. Boot covers the time until its first page load, a browser restart after a crash, and a reload; there is never a black or white screen between them.

## Screens

### Boot

The splash's last frame: the logo, centred, breathing. After 3 s a status line appears with the panel's current step ("Connecting to Wi-Fi HomeNet…", "Connecting to Home Assistant…"). No clock: the boot screen leads to the dashboard, to setup or, after the offline delay, to the offline screen.

### Setup

One screen with three steps, shown until the dashboard is ready on a new or reset panel. The active step is expanded with what to do; done steps show their result; later steps are dimmed. The panel's name sits at the top.

| Step | Waiting for | Says | Done shows |
|---|---|---|---|
| 1 Wi-Fi | Wi-Fi settings over Bluetooth (Improv) | "Send Wi-Fi from Home Assistant. In Home Assistant open Settings › Devices & services; WallView A1B2 appears under Discovered." Fixed note: "2.4 GHz Wi-Fi only." Link: "Networks the panel can see" | network name |
| 2 Home Assistant | Home Assistant adding the panel (ESPHome API connected and encrypted) | "Add WallView A1B2 in Home Assistant. It appears under Discovered." | Home Assistant's name |
| 3 Dashboard | the WallView integration's pairing | "Approve WallView A1B2 in the WallView integration." After 2 min also: "Integration not installed? Install WallView from HACS, or sign in on the panel." | — |

- **Step 1 errors**, in the step, with the next step: wrong password ("HomeNet did not accept the password"), network not found ("HomeNet was not found. The panel works with 2.4 GHz only."), no address ("Connected, but the router gave no address"), not connected within 30 s. Each ends with "Send Wi-Fi from Home Assistant again." Improv reports the failure to Home Assistant at the same time. The reasons come from `wpa_supplicant` events (`WRONG_KEY`, network not found) and the DHCP result.
- **Networks the panel can see:** the 2.4 GHz networks from a scan, strongest first, with signal bars. Above them: "If your network is missing here, it is probably 5 GHz only. Turn on 2.4 GHz on your router or give it its own name." This turns the most common setup failure into something the person can check at the panel.
- **Step 2:** the agent finds Home Assistant's URL over mDNS (`_home-assistant._tcp`); if mDNS finds nothing, it probes port 8123 of the address Home Assistant's ESPHome connection comes from. The URL can always be changed on the device page ("Dashboard URL").
- **Step 3:** sign-in and pairing run in the agent: it calls `/api/wallview/pair` (or, for the manual sign-in, `/auth/providers` and `/auth/login_flow`) from the panel's address, which the integration checks, then asks the kiosk supervisor to open the hand-over URL. Tokens and codes never appear on a command line or in a log.
- **Done:** "WallView is ready", then the dashboard.

#### When Home Assistant cannot send Wi-Fi

Improv needs Home Assistant's Bluetooth within range of the panel (a Bluetooth adapter on the Home Assistant host or an active ESPHome Bluetooth proxy nearby). Without it, and without USB, nothing could give the panel Wi-Fi. Options:

| | On-panel entry | Panel's own access point | Improv only |
|---|---|---|---|
| How | network list (the same scan) and a password keyboard on the panel | the panel opens "WallView-A1B2" with a password shown on its screen; a phone joins and enters Wi-Fi on a small page | — |
| Physical presence | yes (touch) | yes (password only on the screen) | — |
| Work | keyboard and list widgets | AP mode in `rtw88_8723ds` (unverified), a DHCP server and an HTTP page in the agent | none |
| Risk | small keys | the driver may not support AP mode; another network nearby | a panel without Bluetooth reach cannot be set up or moved to a new router |

**Recommendation: on-panel entry**, offered as "Enter Wi-Fi on the panel" under step 1 and in the no-Wi-Fi details. It is a fallback: the Bluetooth path stays first. The same keyboard serves the fallback sign-in. Changing Wi-Fi later keeps the previous configuration and returns to it if the new network fails.

### Offline

- **Delay:** the offline screen appears after 20 s without Wi-Fi or 45 s without Home Assistant, so a short drop or a Home Assistant restart does not flash it. Until then the dashboard stays.
- **Reachability:** the agent fetches `<Home Assistant>/manifest.json` (no sign-in needed) every 10 s while the dashboard shows and every 3 s while offline; losing the ESPHome API connection triggers a probe at once.
- **Screen:** small logo, the clock (88 dp), the date, and below the last known values from Home Assistant, dimmed, with their time ("as of 14:05"). At the bottom: a status dot and "No connection to Home Assistant" or "No Wi-Fi · HomeNet", and "Tap for details".
- **Time:** the clock and the date appear only once the time is synchronised in this boot, from NTP or from Home Assistant (ESPHome `GetTimeRequest`, which also carries the time zone; to verify with the installed Home Assistant). After a power cut without network there is no clock, only the logo and the status. The agent learns the sync from `ntpd`'s event script or the kernel's `adjtimex` state (to verify which BusyBox `ntpd` sets).
- **Wi-Fi lost:** the panel keeps retrying its network. After 5 min it also starts Bluetooth setup (with authorisation, [#57](#confirmation-prompts)) and the status gains a line: "You can send new Wi-Fi from Home Assistant." Bluetooth setup stops once Wi-Fi is back.
- **Details** (tap): Wi-Fi (network, connected or the reason, signal in words and dBm, address), Home Assistant (address, "not answering since 14:05"), time (synchronised, source), and one sentence of diagnosis, for example "Wi-Fi works, but Home Assistant does not answer". Buttons "Try again" and, without Wi-Fi, "Enter Wi-Fi on the panel". Closes after 60 s without a touch. Where `wallview-health` (#50) is about to act, the sentence says so ("The panel will restart Wi-Fi by itself in 4 min").
- **Last known values:** up to four Home Assistant entities, chosen in a config text entity "Offline screen entities" on the panel's device (entity IDs, comma separated). The agent subscribes to their state, unit and name over the ESPHome API (`SubscribeHomeAssistantStates`, to verify that no extra permission is needed) and keeps them in RAM with the time of the last change. Nothing configured: no values.
- **Return:** the first successful probe switches to the dashboard at once. If the outage was longer than the frontend's own reconnect (measured in the spike), the supervisor reloads the page while the offline screen still shows, and the switch happens on the page's load.

### Panel info

- **Entry:** a 3 s long press in the top-left corner (44×44 dp) of any native screen; after 1 s a ring fills around the finger, so a casual touch shows nothing and a deliberate one shows progress. Over the dashboard there is no gesture, because the browser's session owns the touches; everything on this screen is also on the device page in Home Assistant.
- **Shows:** name, version and slot, last update result, Wi-Fi network and signal, address, MAC address, Home Assistant and its state, uptime, CPU temperature, free memory.
- **Actions:** Change Wi-Fi (starts Bluetooth setup; "Enter Wi-Fi on the panel" below), Restart, Factory reset. Each is confirmed on the panel.

### Identify

Home Assistant's "Identify" button or the Improv identify command shows the panel's name large for 10 s, with the backlight at full brightness, over whatever is shown (a session switch over the dashboard), so a person with several panels sees which one they are setting up.

### Confirmation prompts

One native, full-screen prompt component. While it shows, the browser's session is inactive: web content can neither draw over it nor imitate an answer, and gets no touches. This is the "native program outside the browser" of [`ota.md`](ota.md#production-image-and-development-access).

- The buttons become active 1 s after the prompt appears (visibly), and touches that began before it appeared are ignored.
- Deny on the left, Allow on the right; risky actions need "Hold to allow" (2 s, the button fills). A ring shows the time left; after 60 s the request is denied.
- One prompt at a time; the agent refuses further requests while one is open, with the rate limits of the requester (SSH: one per 10 min).
- Text from outside (a key comment, an SSID) is shown without control characters, shortened and in quotes or monospace.
- After the answer, a short result ("SSH access allowed") for 2 s, then the previous screen.

| Prompt | Text | Answer |
|---|---|---|
| Bluetooth setup (Improv, #57) | "Allow Wi-Fi setup over Bluetooth? Home Assistant or a phone nearby wants to set up Wi-Fi on this panel. Allow only if you started this." | tap; Improv is then authorised for 60 s |
| SSH access (OTA step 9) | "Allow SSH access? This gives full control of the panel (root) to the owner of this key." Key type, fingerprint (`SHA256:` in groups of 11 characters), comment, "Keep after restart" checkbox (off) | hold |
| Factory reset | "Reset to factory settings?" with what is erased and kept | hold |

- Improv starts in "authorisation required" (#57). The prompt opens when a client connects to the Improv service; Home Assistant's Improv flow meanwhile tells the person to confirm on the device.
- Factory reset can be requested from Home Assistant (a config button), from Panel info, or by five power-ons in a row each ending within 20 s (a counter in `/data`, written after the mount and cleared after 20 s of uptime); it always ends in this prompt, so a crash loop or a Home Assistant user alone cannot reset the panel. It erases `/data/wallview` and the browser profile, keeps the installed version, and restarts into setup; Home Assistant then needs the panel added again (new encryption key).

### Update

The agent's update state ([`ota.md`](ota.md#agent-and-home-assistant)) drives a native screen from the moment an install starts until the panel restarts:

- Logo, "Updating WallView", "2026.12.1 → 2026.12.2", progress bar with percent and the step ("Downloading", "Installing", "Restarting").
- Below: "The panel restarts by itself. If the new version does not work, it goes back to 2026.12.1 automatically."
- Failure before the restart: "Update failed, nothing was changed" with the reason, for 30 s, then the previous screen.
- After the restart the boot screen and then the dashboard; the trial needs the browser running, so "verifying" is not a separate screen. A rollback is reported in Home Assistant ("Last update", repair issue) and in Panel info, not on the screen.
- "Restarting…" and "Resetting to factory settings…" use the same layout without the bar.

### Display off, screensaver and night

- **Local idle timer**, configured from Home Assistant and running without it: select "Screensaver" (Off, Black, Clock), number "Screensaver delay" (30 s to 60 min), switch "Wake on presence". Photo screensavers stay in Home Assistant (for example WallPanel); with them the panel's timer is set to Off.
- **Black:** backlight off and the UI's session active with a black frame, so the browser draws nothing (rendering stops, less heat and CPU) while its Home Assistant connection stays up and the dashboard is current at wake-up. Turning the Display light off in Home Assistant does the same.
- **Clock:** the native clock at the lowest auto brightness, dimmer colours, shifting against image retention; shown only with synchronised time, otherwise Black.
- **Wake:** a touch (only wakes, never reaches the dashboard) or Presence; the dashboard's session becomes active and the backlight turns on after its first frame, so no stale frame flashes.
- **Night:** brightness follows the light sensor through Auto brightness (exists). In a dark room (Auto brightness at its minimum for 1 min) the Clock screensaver uses a night palette (text at 40 %, no glow).

## Home Assistant entities

New on the panel's ESPHome device; config entities unless noted.

| Entity | Type |
|---|---|
| Identify | button |
| Change Wi-Fi | button: starts Bluetooth setup for 10 min (authorised on the panel) |
| Factory reset | button, disabled by default: opens the prompt on the panel |
| Screensaver | select: Off, Black, Clock |
| Screensaver delay | number, s |
| Wake on presence | switch |
| Offline screen entities | text, up to 255 characters |
| Screen | text sensor, diagnostic: setup, boot, dashboard, offline, panel info, prompt, update, identify, screensaver, display off |

SSH request, removal and status entities are defined in [`ota.md`](ota.md#production-image-and-development-access).

## Localisation

English and Czech first, strings in one table per language compiled into `wallview-ui`. The language is set on the device page in Home Assistant (select "Language", stored in `/data/wallview/language`, used by the kiosk today); until Home Assistant has set it, the panel follows the build's default. Date in the language's format, 24-hour clock.

## Interfaces with other work

- **Chromium (default engine):** one seatd on the host whose socket the kiosk's namespace can reach; the agent-served launcher of its D4 is not needed, sign-in and pairing move into the agent; the supervisor offers navigate, reload and "page loaded" to the agent; on Home Assistant's own login page it asks the agent for a new pairing.
- **OTA (#54):** the SSH prompt and the update screen; `wallview-ui` could also draw golden's rescue screen.
- **Reliability (#50, PR #51):** `wallview-ui` is restarted by its own start script loop, like the agent; its liveness can feed the health supervisor; the offline details read `/run/wallview/health/`.
- **Improv (#57):** authorisation through the prompt, start after a Wi-Fi loss, stop when Wi-Fi is up, the "Change Wi-Fi" button.
- **Touch (PR #22, #25):** no change to `wallview-touch`.
- **Boot logo (#12):** the splash hands over to `wallview-ui` instead of the launcher.
- **Display refresh:** `wallview-ui` follows the mode the kernel sets.

## Implementation order

One problem per pull request, each tested on the panel from RAM under the lock first:

1. This design and the mockups.
2. Spike: session switching and its measurements (results only).
3. Agent: the facts the screens need (Wi-Fi state and errors, Home Assistant reachability, time sync, setup step) and `/run/wallview/ui.sock`.
4. `wallview-ui` skeleton: presenter (DRM, libseat), renderer, fonts, logo animation, boot screen, splash hand-over.
5. Offline screen, details and the return to the dashboard.
6. Setup screen, networks the panel can see, sign-in and pairing in the agent; `launcher.html` and the browsers' `file://` flags removed.
7. Prompts: the component and Improv authorisation (#57); the SSH prompt follows with OTA step 9.
8. Panel info, Identify, factory reset with its three triggers.
9. Fallback Wi-Fi entry and sign-in (keyboard), if chosen.
10. Display off, screensaver, night and their entities.
11. Update screen, with OTA step 7.
12. Last known values and their entity.

## Tests

- Unit tests: screen manager table, setup steps, Wi-Fi error mapping, prompt timing (arming, hold, timeout), socket protocol, power-cycle counter.
- CI renders every screen in both languages to PNG with the real renderer, so reviews see the screens; the images are compared with the previous run.
- Panel: frame times, first frame, touch-to-photon, switch latency, 24 h offline soak, memory, every prompt and error path; Improv end to end with Home Assistant's Improv flow.

## Way back

Every pull request can be reverted on its own. Until step 6 the launcher stays and handles setup and sign-in; `wallview-ui` can be turned off with `/data/wallview/ui` set to `off`, which brings back today's kiosk start.

## Alternatives considered

- **Local web UI in the kiosk browser,** served by the agent on `127.0.0.1`: one HTML codebase and the browser's text layout, but it depends on the engine, every switch is a page load, it shows nothing while the browser is down, and a prompt in the same browser as the dashboard needs extra care against imitation and clickjacking. Set aside by Jakub's direction.
- **On-panel configuration** (Wi-Fi list, Home Assistant chooser, settings menu): set aside by Jakub's direction; only the Wi-Fi and sign-in fallback remain.
- **Dashboard in an iframe of a local page:** Home Assistant sends `X-Frame-Options: SAMEORIGIN` by default, and changing that needs Home Assistant configuration.
- **Slint:** GPLv3 or a paid licence for embedded devices.

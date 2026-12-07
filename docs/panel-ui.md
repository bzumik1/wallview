# On-panel UI

Design of the screens WallView OS shows on the panel itself, the part of phase 4 of the [project plan](plan/plan.md) that has to work without Home Assistant: first start, boot, offline, info, confirmation prompts, update, display off and screensaver. The dashboard, its theme and cards stay in Home Assistant and are not part of this document ([UI in Home Assistant](plan/plan.md#ui-in-home-assistant-decided)).

Status: design reviewed in ten rounds by UX, embedded Linux and security/Home Assistant reviewers until none had findings left (2026-12-01/02); not implemented. Mockups of every screen at the panel's 480×480 px: [`design/panel-ui/mockups.html`](design/panel-ui/mockups.html).

## Direction and decisions

Jakub's direction (2026-12-01):
- The on-panel UI is a native program written in Rust, as snappy as possible, and nicely animated at 60 fps.
- It is mainly informative: it says what the panel is doing and what the person should do next.
- Everything is configured from Home Assistant: Wi-Fi through Improv over Bluetooth, settings on the panel's device page, kiosk sign-in through the WallView integration. The panel asks for input only where physical presence is the point: confirmation prompts.
- There is no USB access to installed panels, so every path, including recovery, works over the air.

Jakub's decision (2026-12-06), extending the direction above: a person standing at the panel can change the brightness right there, not only through Home Assistant. Everything that can be set on the panel can also be set from Home Assistant, and the two stay in sync: a change on the panel shows on the Home Assistant entity and the other way round. The [control centre](#control-centre) is where this input lives; configuration (Wi-Fi, sign-in, limits, timers) stays in Home Assistant.

Jakub's decision (2026-12-06, later the same day): while Auto brightness is on, a brightness change, on the panel or from Home Assistant, is a temporary adjustment of the automatic level, not a switch to a fixed brightness. It is cleared when the display turns off, the screensaver starts or the room turns dark. A fixed brightness exists only with Auto off ([Auto adjustment](#auto-adjustment)).

| Question | Decision |
|---|---|
| Improv authorisation | a tap on the panel, every time (Jakub) |
| Wi-Fi without Bluetooth on the Home Assistant server | no on-panel fallback (Jakub); the Home Assistant app on a phone near the panel sends Wi-Fi itself ([known risk](#known-risk-no-bluetooth-near-the-panel)) |
| Kiosk sign-in | only through the WallView integration (Jakub) |
| Information on the panel | a visible (i) button opens one Info screen, no actions on it (Jakub) |
| Boot logo to UI | phase-locked continuation of the splash, then the logo glides into place (Jakub) |
| How the UI and the browser share the display | the UI is a Wayland client of the kiosk compositor (cage), stacked above the browser in a protected top layer; software direct DRM only when cage cannot run ([display sharing](#display-sharing)) |
| How the UI draws | GPU (GLES through Panfrost, `femtovg`) as a Wayland client; a software presenter on direct DRM and as fallback ([rendering](#rendering)) |
| WebKit backup | stays on direct DRM; native screens there follow [WebKit mode](#webkit-mode) |
| Factory reset | the Home Assistant button plus a hold on the panel, or golden's rescue screen; no power-cycle trigger ([factory reset](#factory-reset)) |
| Screensaver on the panel | local timer with Off, Black, Clock; photos only in Home Assistant; default Black after 2 min, wake on presence on |
| Rollback notice | in Home Assistant and on the Info screen, not as its own screen |
| Settings at the panel | a pull-down control centre from the top edge: brightness and Auto brightness, volume, voice mode, microphone mute, display off, (i); each mirrors a Home Assistant entity (Jakub, 2026-12-06) |
| Brightness while Auto is on | a temporary offset on the automatic level, from the panel and from Home Assistant alike; a fixed brightness only with Auto off (Jakub, 2026-12-06) |

## Writing for the screen

- One screen says one thing: what is happening, and what to do if anything. Short sentences, no jargon on the panel: "Bluetooth" rather than "Improv", no "mDNS", "NTP" or "dBm" in the first line of anything.
- The panel's name ("WallView A1B2") is shown wherever the person has to find the panel in Home Assistant. It is the same in all three places Home Assistant shows it: the Improv card, the ESPHome card (`friendly_name` in the mDNS record) and the WallView integration's "Kiosk sign-in for WallView A1B2" card.
- Errors name the cause in plain words and the next step. Text that came from outside (an SSID someone typed, a key comment, a Home Assistant name found over mDNS) is quoted and never presented as the panel's own words.
- Progress is visible: setup shows its three steps, long operations show a bar.
- Strings live in one table per language; the mockups and the CI renders use the same table. A CI render fails on any clipped or ellipsised string, so Czech (about 30 % longer) is checked on every change.

## Physical frame

- Display 480×480 px, 72 mm wide: 6.67 px/mm. The kiosk lays the dashboard out at device scale 1.5 (320×320 CSS px), so the native UI uses the same unit: **1 dp = 1.5 px = 0.225 mm**. Type sizes and colours then match the Home Assistant theme. Mockups and renders are always at the full 480×480 px.
- Touch targets at least 44 dp (66 px, 9.9 mm), as the plan asks (60–65 px). The (i) button is a 20 dp icon inside a 44 dp target; the bottom-right 44 dp are kept free on every layout for it.
- Native type scale, compact for 320 dp (the design kit's scale is for dashboards): Display 88 dp Light (clock, about 20 mm), Title 22 dp Semibold, Heading 18 dp Semibold, Body 16 dp, Secondary 14 dp, smallest 13 dp. Every text at least 13 dp and at least 4.5:1 contrast on its background; status that has to be read from 2 m is 16 dp Medium with a shaped icon, never a colour dot alone (colour-blind safe).
- Colour tokens from [`design/README.md`](design/README.md); dark theme only. Glass and glow only as pre-rendered layers, no live blur.
- Screens shown for hours (setup waiting, offline clock, night clock) shift by up to 4 px every few minutes against image retention.

## Motion

Animations make the panel feel alive and show that it is working, but a wall display is looked at for hours and sits in a warm box (thermal control starts at 70 °C, [`wallview-os.md`](wallview-os.md#thermal-protection)). Rules:

- **Animate changes**: entrances, steps completing, screen transitions. **Loops** (the drifting networks, the pulsing step, the breathing logo outside boot) run for the first 2 min of a state, or while Presence is on (on the no-Wi-Fi screen: after a touch), then settle into a static frame with the pixel shift.
- **One moving element per screen.** While the networks drift, the active step does not pulse. Time-based and locked to vblank, eased (`ease-out` 200–400 ms for entrances, `ease-in-out` for movement); opacity, position and scale of pre-rendered layers only, no animated blur.
- **Calm states**: no motion in a dark room, on the screensaver, while the backlight is off, or on prompts (only the countdown, the arming and the hold fill move).
- **Degrade, never stutter**: when a frame misses its vblank or the CPU is thermally capped, loops stop and transitions become cuts.

| Where | Animation |
|---|---|
| Boot → any screen | the splash's animation continues phase-locked; the logo glides and shrinks into the header (400 ms), content fades in and rises 12 dp (250 ms, starting at 200 ms) |
| Setup, waiting for Wi-Fi | the eight strongest networks the panel sees drift by in one row after an "In range:" label (12 dp/s, faded at the edges); it settles on the two strongest and "+6 more" |
| Setup, step done | the check mark draws itself (300 ms), the step collapses and the next one expands (250 ms) |
| Connecting | a ring spins in the step |
| Errors | the step's border fades to red and the icon pops in (200 ms); no shaking |
| Offline clock | the digits that change cross-fade (250 ms) once a minute |
| Update | while downloading and installing the progress bar's light sweeps every 1.5 s and the logo is still; while restarting, without a bar, the logo breathes |
| Prompt | slides up (200 ms); the countdown ring runs; arming fills the buttons in 1 s; the hold button fills |
| Identify | the screen's border glows in and out once a second |
| Native screen → dashboard | the native screen stays fully drawn until the dashboard below has drawn a fresh frame, then fades out (150 ms) |
| Dashboard → native screen | one frame |
| Wake | the backlight comes on at once with a native frame, which fades out once the dashboard has drawn |

## Architecture

```
  splash (DRM) ──► cage (kiosk compositor, patched) ── browser (Chromium)
                     │  top layer: wallview-ui's surface (by uid)
                     │
                 wallview-ui ── software direct DRM only when cage cannot run
                     │                (golden, WebKit mode)
          /run/wallview/ui.sock (state, commands)
                     │
              wallview-agent ── ESPHome API, Improv ── Home Assistant
                     │
        kiosk supervisor (navigate, reload, page class, freeze/thaw browser)
```

- **`wallview-ui`** (new, Rust, a second binary of the `agent/` crate): draws every native screen, reads touch on them and decides which screen is shown ([screen manager](#screen-manager)). It runs as its own unprivileged user. It answers prompts, so it is security-relevant code: it parses outside text (SSIDs, key comments, entity states) only through bounded, length-capped fields.
- **`wallview-agent`** keeps the facts and does the work: Wi-Fi state and errors, Improv, Home Assistant reachability, pairing, update state, prompt requests, time sync, last known values, backlight and presence. It enforces the prompt rules itself (single-use id, minimum time presented, deadline), and refuses every prompt and Improv authorisation while the UI is off or its heartbeat is stale.
- **`wallview-display`** (new, a small root helper in the same crate, started before the splash hands over): performs the DRM master hand-overs below and holds one file descriptor on the display card for the whole uptime, so the kernel never restores the fbdev console's buffer (boot text and logo) when the last DRM client closes. It issues `DRM_IOCTL_DROP_MASTER` right after every open (an open while nobody is master makes the descriptor master) and uses no master-only ioctl except its short hand-over probes, so it can never keep master itself.
- **Kiosk**: cage on the host (built in Buildroot, as in the Chromium thread's plan, D3a A) and the browser, set up by the Chromium thread's supervisor. cage starts at boot whether or not a Home Assistant URL is known; the browser starts once the URL is known. The supervisor accepts "navigate", "reload", "freeze browser", "thaw browser", "stop browser", "start browser" and "restart browser" (optionally with a fresh profile) from the agent, and reports the page class (dashboard, Home Assistant login page, hand-over, certificate error, other error page). Stopping or restarting ends only the browser's namespace and keeps cage, so native screens stay up through the network gate, "Sign in again" or an origin change. The supervisor starts the browser only while `/data/wallview/browser-allowed`, written by the agent, says a URL is known and the network is trusted (kept across reboots, as in the Chromium plan); the network gate uses exactly that: the agent removes the file and syncs its directory before it writes a new Wi-Fi configuration, and writes it again only when the gate passes.
- `launcher.html`, its JavaScript keyboard and the browser flags that let a `file://` page talk to Home Assistant are removed.

A separate process for the UI, not a thread in the agent: a stuck frame or a crash in drawing code must not drop the Home Assistant connection, the UI needs the GPU and the agent does not, and the UI runs without the agent's privileges.

### Display sharing

The browser has to stay alive behind a native screen so that the dashboard is back at once, and nothing in the browser may draw over or answer a prompt.

| | A. Stop the browser | **B. Client of the kiosk compositor** | C. seatd session switch | D. Own compositor |
|---|---|---|---|---|
| How | the browser is stopped while a native screen shows | `wallview-ui` maps a fullscreen surface in cage's top layer to show a screen and destroys it to hide it | `wallview-ui` and cage as two seatd sessions | a Rust compositor (smithay) replaces cage |
| Native screen ↔ dashboard | seconds (browser start, dashboard load) | one frame to show; to hide, the browser's next fresh frame plus a 150 ms fade | wlroots re-activation (0.18 resets CRTCs, 0.19 destroys and recreates outputs) | one frame |
| Touch | UI only | cage routes touch to the surface under the finger | revoked from the inactive session | the compositor |
| Browser while hidden | stopped | occluded: wlroots 0.18 sends no frame callbacks to a fully occluded surface, so it draws nothing while its scripts and Home Assistant connection keep running | inactive | occluded |
| Verdict | used only by [WebKit mode](#webkit-mode) for prompts | **recommended for Chromium** | rejected: seatd lets only the active client switch (`seat_set_next_session`), so an inactive UI could never take the display for a prompt; cage switches VTs only from a keyboard | too large for this project |

**Option B in detail:**

- **Boot hand-over with cage**, performed by `wallview-display`:
  1. The splash shows the breathing logo and holds DRM master.
  2. cage starts and opens the display card through seatd; its file description is not master yet, because the splash is. cage's patch adds the output (480×480, the connector's mode) to its layout but holds the first output commit, and sends its backend's display descriptor (`wlr_backend_get_drm_fd`) to `wallview-display` over the patch's control socket (`SCM_RIGHTS`). wlroots also opens the same device again for its allocator and EGL (the display controller has no render node), so picking a descriptor by device number would make the wrong one master. cage exits when it is not master 8 s after the UI's first commit (the patch sees that commit; 8 s covers one trough period, the 500 ms bound and a margin), or 30 s after its start when no UI has connected, so the fallback ladder counts it. The browser starts only after the hand-over, so it does not compete with the UI's start.
  3. `wallview-ui` connects, gets a 480×480 configure, initialises the GPU, renders the logo for the current `CLOCK_BOOTTIME` phase from the same layers as the splash, commits its first buffer and reports "first buffer committed".
  4. At the next animation trough (`t ≡ 0 mod 6.4 s`, where breathing and tint are both at an extreme and change slowest) `wallview-display` sends `SIGUSR1` to the splash, which drops master after its pending flip. If the next trough would fall outside cage's remaining time, it hands over at once instead.
  5. `wallview-display` retries `DRM_IOCTL_SET_MASTER` on the descriptor cage sent until the splash's drop has happened (bounded at 500 ms), closes its copy at once (so a crashed cage's description does not outlive it), and tells cage over the control socket; cage commits and shows the UI's frame. cage's 2 s first-commit timeout counts from that message. If a step fails, cage is killed, its seatd client is gone, and the direct-mode sequence runs.

  The animation pauses only for steps 4–5 (target under 100 ms, measured), which at the trough shows no visible step. Phase-locked, not bit-identical: a GL frame cannot match the splash's integer blend exactly. Only `wallview-display` signals the splash; until it exists, the Chromium plan's supervisor does the direct-mode style hand-over itself before it starts cage.
- **Boot hand-over in direct mode** (WebKit mode, or cage failing during boot):
  1. `wallview-ui` starts its software presenter (tens of milliseconds) and renders the logo for the current phase into memory, without opening the card yet.
  2. At the trough `wallview-display` sends `SIGUSR1` and waits for the splash's drop: it retries `DRM_IOCTL_SET_MASTER` on its own descriptor and, once that succeeds, drops master again at once.
  3. `wallview-ui` opens the card through seatd (which sets master), copies its frame into a dumb buffer and flips it.
- **Every other cage start** (after a crash, or after switching from WebKit mode to Chromium in Home Assistant) goes through the same control socket: `wallview-display` makes cage's descriptor master (`SET_MASTER` also succeeds when it already is) and sends the message. Before cage starts, a direct-mode UI closes its seat and confirms it, since VT-less seatd does not activate a newcomer while another client is active; before the direct sequence runs, cage is killed and its seatd client is gone.
- **Show:** the UI maps a fullscreen toplevel with an opaque region in cage's top layer; cage gives it touch. A touch that began on the browser stays with the browser until it is lifted.
- **Hide:** it starts when the supervisor reports the dashboard ready (its page class "dashboard" after the main frame loaded, and for WallView dashboards their own ready signal, as agreed between the Chromium and dashboard threads); the UI then clears its opaque region but keeps drawing its screen fully, so the browser below gets frame callbacks and draws a fresh frame without being seen. cage's patch tells the UI when the surface below has committed after that (or, if the spike shows this is not needed, a hold of a measured fixed time); then the UI fades out over 150 ms and destroys the toplevel (cage refocuses the previous view only on destroy). The person never sees the browser's stale last frame. The UI's buffers in cage are ARGB8888 drawn at alpha 255: wlroots treats a buffer without alpha as opaque whatever its opaque region says, so clearing the region of an XRGB buffer would never uncover the browser.
- **cage patch** (required; written and verified in the spike, in the `buildroot/patches/cage/` series on top of the Chromium thread's "run without a primary client" patch):
  - a top layer for the client whose socket peer uid is `wallview-ui`'s: nothing maps above it, whatever the browser does;
  - an allowlist of globals (`wl_display_set_global_filter`): other clients see only what Chromium needs (`wl_compositor`, `wl_subcompositor`, `xdg_wm_base`, `wp_viewporter`, `wp_presentation`, `zwp_linux_dmabuf_v1`, `wl_seat` with touch, `wl_output`, `wl_shm`, per the Chromium plan's D3a), so a compromised browser process cannot inject input, read or blank the screen, turn the output off or lease the display, whatever a future wlroots adds; cage built without Xwayland;
  - a control socket to `wallview-display`: cage sends its backend descriptor (`SCM_RIGHTS`), waits for "you are master", and exits without it 8 s after the UI's first commit (30 s after start without a UI); the output is in the layout before the first commit, which waits for the UI's surface and that message;
  - an event to the UI when the surface below has committed after the UI cleared its opaque region.
- **Browser policy:** popups and new windows blocked; certificate-error bypass disabled. A self-signed `https` Home Assistant is not supported, as in the Chromium plan (it already fails at the agent's pairing request); the supervisor reports the certificate error and the UI shows it. If certificate pinning is adopted later, only a pairing over the encrypted ESPHome session may set or replace the pin, the agent checks its own pairing requests against it after the first pairing, and the gate's `https` exemption counts only certificates that are CA-valid or match it.
- **SSH, factory reset and key-reset prompts** additionally freeze the browser's cgroup (`cgroup.freeze`, not cage's) and arm only after the supervisor confirms it is frozen, so the kiosk is literally paused as [`ota.md`](ota.md#production-image-and-development-access) requires. While frozen, the supervisor keeps `browser.alive` fresh and pauses its own probes, and it thaws the browser by itself after 90 s whatever happens to the UI or the agent. It needs cgroup v2 with its freezer: the panel kernel has `CGROUPS`, and the v2 freezer is core cgroup code, so mounting `cgroup2` is expected to be enough (the Chromium thread checks it on the panel; a kernel change only if not). The supervisor creates the cgroup before it forks the namespace's init, so no browser process escapes it. Until that kernel exists, the supervisor stops every process below the namespace's init with `SIGSTOP` and confirms each one stopped from `/proc/<pid>/stat`.
- **Compositor crash:** a pending prompt is denied, not shown again. The UI reconnects when cage is back. If cage fails three times in 10 min, the supervisor stops restarting it, the kiosk switches to WebKit mode for this boot (the same ladder as the Chromium plan's automatic fallback), and `wallview-health` gets "cage failing" as a display reason. The framebuffer cage had on the screen goes with it, so this costs one blank of a few frames; `wallview-display`'s held descriptor keeps the kernel's console buffer from showing. The guarantee is "no black screen longer than a crash recovery and never kernel text", not "never a blank frame".
- **seatd:** one instance on the host, VT-less (`SEATD_VTBOUND=0`), so the console stays in `KD_GRAPHICS`; its group holds only cage's and the UI's users, never the browser's; in a restart loop. `wallview-ui` reaches cage's Wayland socket.

#### WebKit mode

`wallview-browser` stays on WPEPlatform DRM: its `WPE_DRM_SCALE=1.5` and every WebKit measurement are on that platform, and running it under cage would make cage a failure common to both engines. In WebKit mode (chosen in Home Assistant, or after cage failed) cage is not started and the UI uses the software presenter on direct DRM. Native screens then work like this:

| Situation | WebKit mode |
|---|---|
| Boot, setup, offline, problem screens | the browser is not running; the UI owns the display (direct-mode boot hand-over) |
| Going to the dashboard | the UI closes its display card and reports "released"; the start script starts the browser |
| Prompt, update, Identify with a running browser | the start script stops the browser; when it has exited, the UI reopens the card and shows the screen; afterwards the browser starts again and the dashboard reloads (seconds) |
| Display off and screensaver | backlight only, the browser keeps running; Clock is not available; the waking touch reaches the dashboard |
| Identify | a backlight pulse, as today, without stopping the browser |

### Spike

On the development panel, from RAM, under the panel lock, outside the 01:00–05:00 UTC window. The cage patches and the Wayland client it proves are merged; its runs install nothing.

- Versions pinned first (cage and wlroots as built for the Chromium thread, Chromium from its tree) and tested exactly; the cage patch written against them.
- A minimal Rust client with `femtovg` on EGL/Wayland, its software fallback on `wl_shm`, and the software presenter on direct DRM; the splash hand-over; touch.
- Acceptance:
  - touch-up on a native screen to the start of the fade (a fresh dashboard frame below): at most 100 ms median; fade start to the UI's surface destroyed: 150 ms ± one frame; touch-up on the dashboard to the native screen: one frame median; worst of 200 switches within twice each, from `tools/perf` frame logging;
  - no modeset during show and hide: zero `vop_crtc_atomic_enable/disable` and panel prepare/unprepare calls in ftrace over 1000 switches; no `flip_done timed out` or `commit wait timed out` in `dmesg` (the health supervisor of PR #51 counts these);
  - an occluded Chromium gets no frame callbacks, keeps its Home Assistant connection for 30 min, does not leak, and draws correctly after 1000 switches; the same for a frozen cgroup of 60 s;
  - no touch reaches the browser while the UI is mapped; no surface of the browser maps above the UI; the registry as the browser's uid lists only the allowlisted globals;
  - splash hand-over: cage's backend descriptor is master and its first commit succeeds, the pause at the trough, no visible step (high-speed phone video plus frame logs); the splash's exit check (`GETCRTC`) works with cage 0.2 committing only to the primary plane;
  - cage killed and restarted, and a switch from WebKit mode to Chromium, each ending with cage as master; a trial boot after an update with a cold shader cache, which must not fall back to direct mode;
  - clearing the opaque region of the UI's ARGB8888 surface uncovers the browser and it commits;
  - what is on the screen after `kill -9` of cage, with and without `wallview-display`'s held descriptor; `wallview-display` restarted in each window without a master, then cage and WebKit started;
  - worst frame of each animation at 816 MHz.
- Also measured: how long Home Assistant's frontend takes to reconnect on its own after outages of 1, 5 and 30 min; the `SIGSTOP` freeze on today's kernel and the cgroup freezer on a kernel with it.

#### Spike results, cage side (2026-12-05, PR #141)

Development panel on 2026.12.1.dev23, cage 0.2.1 with wlroots 0.19.2 from the image (stock) and the same cage with `buildroot/patches/cage/` 0001 and 0002 from `/tmp` (patched), the WebKit kiosk stopped. Clients: `wallview-ui spike-ui` as uid 1199 (`CAGE_UI_UID`), drawing the Offline screen in software to `wl_shm` ARGB8888, mapped for 1 s and unmapped for 1 s per cycle; `wallview-ui spike-browser` as uid 1100, a stand-in browser that redraws on every frame callback; `spike-taps`, a uinput touchscreen tapping the centre every 1.3 s. Scripts: `tools/panel-ui-spike/run.sh` and `analyse.py`.

| Run | Cycles | Commit → UI presented, median / max | Unmap → browser presented, median / max | Touch-up → browser presented, median / max | Browser frame callbacks while covered | Taps to the browser while the UI is mapped (from the logs) |
|---|---|---|---|---|---|---|
| stock, browser first | 20 | 23.9 / 31.7 ms | 11.5 / 19.6 ms | – | 0 | – |
| stock, UI first | 10 | 26.5 / 38.3 ms | 11.0 / 18.8 ms | – | 33 in cycle 1 (browser above the UI) | – |
| stock, taps | 20 | 24.6 / 32.6 ms | 10.6 / 17.8 ms | 10.7 / 17.9 ms | 0 | 0 |
| patched, browser first | 20 | 24.6 / 32.5 ms | 11.1 / 19.8 ms | – | 0 | – |
| patched, UI first | 10 | 23.7 / 31.6 ms | 11.7 / 19.5 ms | – | 0 | – |
| patched, taps | 20 | 22.7 / 31.8 ms | 11.9 / 19.4 ms | 12.3 / 19.5 ms | 0 | 0 (15 taps to the UI) |
| patched, UI first, taps | 20 | 24.8 / 34.7 ms | 11.7 / 19.5 ms | 12.7 / 19.6 ms | 0 | 0 (one tap fell in an unmapped second and went to the browser, as it should) |

- **Stacking (0001):** in stock cage a browser that maps after the UI covers it; with the patch the UI stays on top whatever the order, and touch follows the scene, so taps reach the UI while it is mapped.
- **Globals (0002):** stock cage offers every client 24 globals, among them `zwlr_screencopy_manager_v1`, `zwlr_export_dmabuf_manager_v1`, `zwp_virtual_keyboard_manager_v1`, `zwlr_virtual_pointer_manager_v1`, `zwlr_gamma_control_manager_v1` and `zwlr_output_manager_v1`. Patched, uid 1100 sees only `wl_shm`, `zwp_linux_dmabuf_v1`, `wl_compositor`, `wl_subcompositor`, `wl_seat`, `xdg_wm_base`, `wp_viewporter`, `wp_presentation` and `wl_output`; uid 1199 still sees all of them. Without `CAGE_UI_UID` the filter is off and every client sees every global, as in stock cage (from the code, not run); slice 3 sets it and runs Chromium against the allowlist before the UI ships.
- **Occlusion:** a fully covered browser gets no frame callbacks (0 in every patched cycle, counted from 20 ms after the UI was presented to its unmap), and after unmap it presents its next frame within one to two vblanks (median 11–12 ms).
- **No modeset:** 0 `flip_done timed out` or `commit wait timed out` in every run. The kernel has no tracefs, so a patched run of 20 switches ran with `drm.debug=0x10`: the CRTC mode was set only when cage started and stopped, the two blocking commits were cage's start and exit, and there was no mode, active or enable change in between, only nonblocking page flips. One commit per cycle, about 150 ms before the unmap, also adds the connector state; it changes no mode, and the timing was slower with debug logging on (median 42 ms to present).
- **Verified on the way:** the Rust Wayland client works against cage, `WAYLAND_DISPLAY` as an absolute path works with wayland-client 0.31, and cage's libinput picks up a uinput touchscreen.
- **Not done here:** cage killed and restarted, the splash hand-over and control socket, the GPU presenter, the fade and the hide sequence with a cleared opaque region, 1000 switches, and everything that needs Chromium (#60 PR 7). Show latency here is a full frame drawn in software at the default CPU frequency, not the femtovg presenter.

### Rendering

**GPU, through GLES on Panfrost (Mali-G31), with `femtovg`** (pure Rust, MIT/Apache-2.0), as a Wayland client of cage: animated screens at 60 fps without loading the CPU, which throttles to 816 MHz in the box. The UI's fullscreen buffers (ARGB8888 at alpha 255, opaque through their opaque region) go to cage as dmabufs and can be scanned out directly; while a native screen shows, the browser is occluded and idle, so the two compete for the GPU only during a transition.

- **Start-up time** (EGL, shaders) is hidden by the splash. The UI has its own Mesa shader cache directory in `/data`, capped at 8 MB.
- **Nothing is drawn while nothing changes**; the GPU is idle on static screens.
- **Text:** Inter static instances (Light, Regular, Medium, Semibold) converted from the bundled variable font at build time, subset to Latin with Latin Extended-A and the symbols used, in a glyph atlas. Shaping and layout are shared by both presenters. Characters Inter lacks show as a box.
- **Logo:** the layers `tools/logo/make-logo.py` produces, as textures, with the boot keyframes.
- **Software presenter:** layers rasterised once with `tiny-skia` (BSD-3-Clause), per-frame work only write-only blits (dumb buffers are write-combined; reading them is slow), channel order swapped at paint time (XRGB8888 is BGRX in memory), damage tracked per buffer. Static screens, no loops. It presents through `wl_shm` in cage when GL fails to start or the context is lost, and on direct DRM in golden and in WebKit mode. cage composites a `wl_shm` buffer with the same GPU, so this does not cover a hung GPU; a hung GPU shows as a stale presentation age in the heartbeat. There is no GL path on direct DRM. A static, libseat-free build can be frozen for golden.
- **Gate before the skeleton is accepted:** worst frame time of every animation at 816 MHz under 12 ms, and a 2 h temperature soak on the setup screen no warmer than the dashboard idling; animations that do not pass are simplified.
- Slint is not an option: GPLv3 or a paid licence for embedded use, while WallView's userspace is MIT. LVGL stays the plan's candidate for a native dashboard one day.

### Input

- In cage the UI binds only `wl_touch` and gets touches only on its own surface; cage reads the "WallView touchscreen" device of `wallview-touch`. In direct mode the UI opens that device through libseat (checked by name and IDs, no other input device), reopens it on every seat enable, and reads the slot state (`EVIOCGMTSLOTS`) so touches that began earlier are ignored. `wallview-touch` itself does not change.
- One finger: tap (down to up within 8 dp), hold (confirm), drag (the control centre's pull and sliders, after 6 dp).
- The top 8 dp over the dashboard belong to the [control centre](#control-centre)'s edge strip.
- While the display is off (Chromium), a black UI surface is mapped, so a touch only wakes the panel and never reaches the dashboard.

### UI and agent

`/run/wallview/ui.sock`, a Unix stream socket with one JSON object per line, lines capped at 64 kB and rate-limited; the agent accepts only the `wallview-ui` user (`SO_PEERCRED`). The browser's user cannot reach the socket's directory.

- Agent to UI: a state snapshot on connect and on every change: setup phase; Wi-Fi (configured, SSID, state, signal, address, error reason, the strongest visible 2.4 GHz networks while setup or no-Wi-Fi shows); Bluetooth setup (off, waiting for a client, client connected, authorised, received network); Home Assistant (ESPHome connected, reachable or unreachable since, signed in, integration answering, network trusted); time (synchronised, source, time zone); update (state, versions, progress, detail); pending prompt (id, kind, data); identify; last known values; display (on, screensaver, dark room, auto-brightness level, dark restart); panel info; problems (overheating, temperature sensor, storage, key mismatch); browser (engine connected, class of the last loaded page).
- UI to agent: prompt answer (id, accept, keep), prompt presented (from `wp_presentation` feedback), the screen now shown, "dashboard fresh", "display released" (WebKit mode), language chosen during setup, and the control centre's `set` commands ([`ui.sock` additions](#uisock-additions)).
- Passwords and tokens never pass through the socket.

### Screen manager

`wallview-ui` picks the screen from the agent's facts by priority; a pure function, unit-tested with a table of situations.

| Priority | Screen | Shown when |
|---|---|---|
| 1 | Prompt | the agent has a confirmation request that is due (a waiting key reset becomes due on a touch or on a new connection without the key) |
| 2 | Update | an update is downloading, installing or restarting; if the display was off, it stays off and a touch shows the update |
| 3 | Restart, reset | the panel is restarting or resetting |
| 4 | Identify | Home Assistant or a Bluetooth client asked the panel to identify itself (10 s, at most once a minute) |
| 5 | Info | opened with (i) or by tapping the offline screen; closes after 60 s without a touch |
| 6 | Setup | no Wi-Fi configuration, no API key, or no sign-in completed since the current API key was provisioned (deleting the key by any route clears it) |
| 7 | Display off, screensaver | the idle timer ran out, or Home Assistant turned the display off |
| 8 | Wi-Fi changed | a new Wi-Fi configuration was applied and has not passed the [network gate](#improv-rules) |
| 9 | Offline | Wi-Fi down for 20 s, or Home Assistant unreachable for 45 s |
| 10 | Signed out | with an API key and a sign-in since it was provisioned, the supervisor reports Home Assistant's login page; the agent asks the integration for a new pairing |
| 11 | Dashboard problem | the supervisor reports a certificate error or another error page, the browser failed to start 3 times in 10 min, or no page loaded within 90 s |
| 12 | Boot | the dashboard has not loaded yet, or the browser is restarting |
| 13 | Dashboard | Home Assistant reachable, signed in, the dashboard page loaded and the UI's surface gone |

## Screens

### Boot

The splash's animation continues: the logo, centred, breathing. After 3 s a status line appears with the panel's current step ("Connecting to Wi-Fi HomeNet…", "Connecting to Home Assistant…"). Boot leads to the dashboard, to setup, to the offline screen after its delay, or to one of the problem screens:

- **Signed out:** "Signing in to Home Assistant again…"; after 2 min without a new pairing: "Signed out of Home Assistant. Press 'Sign in again' on the panel's page in Home Assistant."
- **Dashboard problem:** "Home Assistant answers, but the dashboard does not open. Check 'Dashboard path' on the panel's page in Home Assistant." For a certificate error: "Home Assistant's certificate is not trusted. Use its http address or a trusted certificate." The kiosk keeps trying behind it and the dashboard appears as soon as it loads.

### Setup

One screen with three steps, shown while the panel lacks Wi-Fi, an API key, or a sign-in since that key: after a new install, a reset, a key reset or the panel's removal in Home Assistant. The active step is expanded with what to do; done steps show their result; later steps are dimmed. The panel's name sits in the header with a 44 dp language button that names the other language ("Česky" / "English"), shown until step 2 is done: Home Assistant cannot choose the language before then. The device page's "Language" select then starts from that choice and never resets it.

| Step | Waiting for | Says |
|---|---|---|
| 1 Wi-Fi | Wi-Fi settings over Bluetooth (Improv) | "Send Wi-Fi from Home Assistant. In Settings › Devices & services, under Discovered." Fixed note: "2.4 GHz Wi-Fi only." Below it, "In range:" and the networks the panel sees. |
| 2 Home Assistant | Home Assistant adding the panel (an API key provisioned) | "A second card appears (ESPHome). Choose Add." If an encrypted connection attempt arrived while the panel had no key (Home Assistant still knows it, after a reset): "Confirm 'encryption removed' for WallView A1B2 in Home Assistant." After the panel's own key reset: "In Home Assistant, reload WallView A1B2's ESPHome entry and confirm 'encryption removed' (or add it again, if Home Assistant does not list it)." |
| 3 Dashboard | the WallView integration's pairing | If its `/api/wallview/pair` answers: "Under Discovered, choose 'Kiosk sign-in for WallView A1B2' and press Submit." If not (not installed, or no panel approved yet, which look the same): both that sentence and "Install the WallView integration from HACS", with a QR code to the guide. |

- **Help after 2 min** replaces the active step's text (the later steps collapse to one line), it is not added below it; the two step-2 texts for a panel Home Assistant already knows stay until ESPHome connects, without this help:
  - step 1: "Not under Discovered? Home Assistant needs Bluetooth near this panel. Or open the Home Assistant app on your phone, here at the panel.";
  - step 2: "The panel is on “Guest-Net”. Not there? It must be on the same network as Home Assistant: send Wi-Fi again if this is the wrong one, or add it by address: 192.0.2.41."
- **Step 1 opens again** when a Bluetooth client connects or Wi-Fi has been down for 20 s, with the request or "Can't connect to HomeNet", so a wrong network can be replaced at any step.
- **When a Bluetooth client connects** during step 1 (or on the no-Wi-Fi screen), the request shows inline: "Home Assistant is connected over Bluetooth. Allow Wi-Fi setup?" with Allow ([Improv rules](#improv-rules)). On a panel with an API key it adds "After you send the Wi-Fi, confirm the network here.", and the received network is then confirmed in the same place with a hold, while the client is connected or paused.
- **Step 1 errors** in the step, each ending with "Send Wi-Fi from Home Assistant again.":
  - wrong password: "HomeNet did not accept the password. Passwords are case-sensitive.";
  - network not found: "“Homenet” was not found. Check the spelling; capitals matter." With a close match in the scan: "The panel sees “HomeNet”." Otherwise: "The panel works with 2.4 GHz only.";
  - no address: "Connected, but the router gave no address.";
  - not connected within 30 s.
  The reasons come from `wpa_supplicant` events (`WRONG_KEY`, network not found) and the DHCP result; Improv reports the failure to Home Assistant at the same time, and Home Assistant shows its form again.
- **Networks the panel sees:** the whole 44 dp "In range:" strip is one target with a chevron; it opens the full list (information only: plain 36 dp rows, nothing to select) with "If your network is missing, it is probably 5 GHz only. Turn on 2.4 GHz on your router, or give the 2.4 GHz network a separate name."
- **Done steps** show the network name and "connected"; a Home Assistant name found over mDNS is unverified and not shown as a result.
- **Step 3:** pairing runs in the agent: it calls `/api/wallview/pair` from the panel's address, which the integration checks, and asks the kiosk supervisor to open the hand-over URL over its pipe (WebKit: over `wallview-browser`'s control socket); the URL never appears on a command line, in a log, in the supervisor's status file or in the "Screen" sensor. The probe of `/api/wallview/pair` before pairing goes to the mDNS candidate, GET only, without any secret. The integration sends URL candidates with the pairing code (its internal URL, then `http://<address>:<port>`), and the agent uses the first one that answers. Candidates apply only during setup or for the same origin: once the kiosk is signed in, `pair` cannot move it to another origin. Once ESPHome connects in step 3, the agent also fires `esphome.wallview_sign_in_requested`, as for Signed out: an integration that already knows the panel (after a key reset or a removal) shows no new card but sends a new code on that event.
- **Done:** "WallView is ready", then the dashboard.

#### Known risk: no Bluetooth near the panel

Improv needs a Bluetooth sender within range of the panel: Home Assistant's own Bluetooth (an adapter on the host or an active ESPHome Bluetooth proxy; `improv_ble` needs a connectable one), or the Home Assistant app on a phone with Bluetooth access, which sends the Wi-Fi details itself ([Improv via BLE](https://www.home-assistant.io/integrations/improv_ble/)). Home Assistant Green, for example, has no Bluetooth; for it the phone is the way. Without either, and without USB, nothing can give the panel Wi-Fi. Jakub deferred an on-panel fallback on 2026-12-01; it comes back with the installer.

### Offline

- **Delay:** after 20 s without Wi-Fi or 45 s without Home Assistant, so a short drop or a Home Assistant restart does not flash it. Until then the dashboard stays.
- **Reachability:** the agent fetches `<Home Assistant>/manifest.json` (served without sign-in) every 10 s while the dashboard shows and every 3 s while offline; losing the ESPHome API connection triggers a probe at once.
- **Screen:** the clock and the date in the Home view's places over its background picture (`design/tokens.json`), so the change between the dashboard and this screen is not seen; no logo beside them, since the Home view has none. Below them the last known values from Home Assistant, dimmed, with their time ("as of 14:05"); at the bottom the status at 16 dp with an icon: "Can't reach Home Assistant" or "No Wi-Fi · HomeNet". Without the time, the logo stands optically centred above the bottom status when only Home Assistant is down, and centred together with its status lines when Wi-Fi is down; once last known values are shown (planned, they need facts from the agent), it takes the clock's place above them. (i) in the corner; tapping anywhere opens Info.
- **Time:** the clock and the date appear only when the time is synchronised in this boot **and** the time zone is known.
  - Sync: `ntpd -S` runs a script that writes `/run/wallview/time-synced` on `stratum` below 16 or on `step`. While NTP has not synced, the agent takes the time from Home Assistant (ESPHome `GetTimeRequest`), only over an encrypted session.
  - Time zone: from Home Assistant (`parsed_timezone`, or the older `timezone` string), stored in `/data/wallview/timezone` only when it changes, and applied inside the agent and the UI (the rootfs has a fixed `localtime`).
  - 24- or 12-hour clock from the language.
- **Wi-Fi lost:** the panel keeps retrying its network. After 10 min it also starts Bluetooth setup and the status gains a line: "Send new Wi-Fi from Home Assistant." The networks the panel sees drift by under it. A connecting client wakes the display to the prompt brightness and pauses the idle timer; the request and the new-network confirmation show inline, and while they show, tapping the screen does not open Info. Bluetooth setup stops once Wi-Fi is back.
- **Last known values:** up to four entities chosen in the config text entity "Offline screen entities" (entity IDs, comma separated). The agent subscribes to their state, unit and name over the ESPHome API (`SubscribeHomeAssistantStates`, which Home Assistant allows without extra permission) and keeps them in RAM with the time of the last change; they disappear after 12 h offline.
- **Return:** the first successful probe starts the hide sequence. If the outage was longer than the frontend's own reconnect (measured in the spike), the supervisor reloads the page first.

### Info

One screen behind the (i) button of every native screen except prompts, the screensaver and display off; also opened by tapping the offline screen. Its header is the panel's name.

- First, at 16 dp, one sentence of diagnosis when something is wrong, for example:
  - "Wi-Fi works, but Home Assistant does not answer.";
  - "Home Assistant no longer has this panel's key." It appears after one failed encrypted handshake or one connection without the key from the address of the last authenticated Home Assistant (Home Assistant fails once, starts a re-authentication and stops retrying), followed by 10 min without a good session; a device at another address cannot provoke it. The diagnosis and that address are kept in `/data` (written only when they change) and cleared by Allow, by the panel's removal in Home Assistant, or by a good session. While it holds, the [key-reset prompt](#confirmation-prompts) shows:
    - once per boot on a touch (never on a presence wake; the waking touch does not answer), whatever the outcome;
    - in the 10 min after each connection without the key from that address (Home Assistant's re-authentication probe after a reload, or adding the panel by address), on a touch, or at once if the panel was touched in the last 30 s; an untouched timeout may repeat on a touch within that window;
    - a touch inside that window shows it at once; a showing that appears without a touch (right after a probe) keeps at least 2 min from the previous one; at most six showings per boot and at most three with a touch on the prompt; never over a dark screen; each with its own 60 s.
    Info shows the steps: 1. "In Home Assistant, reload WallView A1B2's ESPHome entry. If it is not listed, add the panel by address: 192.0.2.41 (not from Discovered)." 2. "Within 10 min, touch this panel and hold Allow." 3. "Repeat step 1, and confirm 'encryption removed' if Home Assistant asks." After the limits are used up: "Restart the panel to try again.";
  - after 24 h without Home Assistant, or after a failed network gate, the last resort, under the outage's own first line ("Home Assistant has not answered since Friday 14:05.") and the condition "Only if the panel should join another Home Assistant, or its Home Assistant is gone for good. This erases Wi-Fi and the connection.": 1. "Switch the panel off." 2. "On, wait for the logo, off. Twice." 3. "Switch on and hold Reset on the rescue screen." (the OTA design's breaker procedure into golden's rescue screen, with its measured wait);
  - "The panel is too hot and runs slower.";
  - "Settings cannot be saved (storage problem).";
  - "Back on HomeNet: the new network did not work." or "Back on HomeNet: Home Assistant was not reachable on “Guest-Net”.";
  - where `wallview-health` (#50) is about to act: "The panel will restart Wi-Fi by itself in 4 min."
- Then: Wi-Fi network and signal in words, Home Assistant and its state, time (synchronised or not), version and last update result ("rolled back" after a rollback), address (needed to add the panel by hand). The MAC address and uptime stay in Home Assistant.
- At the bottom: "To restart the panel, switch its power off for 10 s, once." (Two quick power cuts in a row start golden.)
- **Layout:** with an ordinary diagnosis, the sentence and then the facts. A diagnosis with steps (the key and the last-resort reset) uses the whole screen instead: header, the diagnosis in one or two lines (for the last resort followed by its condition), numbered steps at 14 dp across the full width, no fact rows. Both are mocked in Czech, the longer language, and the CI clip check covers them.
- Over the dashboard's Info, one line before the bottom note: "Swipe down from the top edge for brightness and sound." ("Jas a zvuk: přejeďte prstem dolů od horního okraje."), the only place the [control centre](#control-centre)'s gesture is explained.
- No actions. Closes after 60 s without a touch.

### Identify

Home Assistant's "Identify" button or Improv's identify command shows the panel's name large for 10 s, at full brightness, over whatever is shown except a prompt (a prompt shows the name itself), so a person with several panels sees which one they are setting up. At most once a minute.

### Confirmation prompts

One native, full-screen prompt component.

- **Isolation:** the prompt is the UI's surface in cage's protected top layer; the browser underneath is occluded and gets no touches; for SSH, factory reset and key reset its cgroup is also frozen. Only touches delivered to `wallview-ui`'s surface count, and only the agent accepts answers, from the `wallview-ui` user.
- **Arming:** counted from the prompt's first presented frame (`wp_presentation` feedback). If it is not presented within 1 s (for example a page loading the GPU), this prompt is denied and re-raised once on the software presenter; the UI stays on GL for everything else. The buttons arm after 1 s with no contact on the prompt, shown as a 1 s fill; a touch during that second restarts it, and after two touches that were too early the prompt says "Lift your finger". The touch that wakes the display never answers.
- **Brightness:** at least a floor taken from the light sensor with fixed built-in limits while a prompt shows, whatever Home Assistant has set (including the Auto brightness minimum and maximum); Home Assistant's backlight commands wait until it is answered. A dark bedroom stays dim, a lit room cannot be blacked out.
- **Answer:** Deny and Allow side by side, stacked full width where a language needs it. Risky actions need "Hold to allow" (2 s, the button fills), and on them Deny is the emphasised button. The agent enforces a single-use id, the minimum time presented and the deadline.
- **One at a time:** further requests are refused while one is open, with the requester's rate limits.
- **Outside text** (a key comment, an SSID) is shown without control characters, shortened, in quotes, smaller than the trusted text, and labelled ("Name given by the requester, not verified").
- **After the answer:** a short result ("SSH access allowed") for 2 s, then the previous screen.

| Prompt | Text | Answer | Ends |
|---|---|---|---|
| Bluetooth setup over the dashboard (Improv, #57) | "Allow Wi-Fi setup for WallView A1B2? Home Assistant or a phone nearby is connected over Bluetooth. Allow only if you started this." | hold | on Deny or disconnect ([Improv rules](#improv-rules)) |
| New network (any panel with an API key) | "Connect to “Guest-Net”? Received over Bluetooth. If it does not work, the panel goes back to HomeNet." When the previous network is not in the scan: "HomeNet is not in range; if this one does not work, send Wi-Fi again." | hold | over the dashboard after 30 s (Cancel, Improv error `0x03`, not counted as an attempt); inline on the no-Wi-Fi screen while the client is connected or paused |
| SSH access (OTA step 9) | "Allow SSH access? This gives full control of the panel (root) to the owner of this key." Key type, fingerprint (`SHA256:` in groups of 11; Home Assistant shows the same), the comment as outside text, "Keep after restart" (off) | hold | after 60 s (Deny) |
| Factory reset | "Reset to factory settings?" with what is erased and kept, and "Afterwards, add the panel in Home Assistant again." | hold | after 60 s (Deny) |
| Key reset | "Let Home Assistant add this panel again? Home Assistant no longer has this panel's key. This forgets the key and the kiosk's sign-in; Wi-Fi and settings stay." After Allow: "Now, in Home Assistant, reload WallView A1B2's ESPHome entry and confirm 'encryption removed' (or add it again, if Home Assistant does not list it)." Setup step 2 keeps that text until ESPHome connects. | hold | 60 s from when it is shown; only while the key diagnosis holds; once per boot on a touch, and in the 10 min after each connection without the key from that address; a touch in that window shows it at once, showings without a touch keep 2 min apart; at most six per boot and three with a touch on the prompt ([Info](#info)) |

On the setup and no-Wi-Fi screens the Bluetooth request is not a modal prompt but the inline request in step 1, answered with a tap.

#### Improv rules

These match Home Assistant's `improv_ble` flow, which connects first, shows its menu and the Wi-Fi form, and only after the form is sent asks to "press the authorization button", then waits without a timeout (#57):

- **When Improv runs:** in "authorisation required", whenever no API key is provisioned (first start, a reset panel, a panel that has Wi-Fi but was never added), 10 min after a Wi-Fi loss, and for 10 min after Home Assistant's "Change Wi-Fi" button (refused without an API key). It stops when Wi-Fi is up and an API key exists, except while that button's window runs.
- **One client at a time;** advertising stops while a client is connected. The request appears when the client connects. Home Assistant's client (`py-improv-ble-client`) disconnects by itself 90 s after its last operation or notification; the keep-alive below prevents that. Any other disconnect without Deny counts as paused, not abandoned: advertising resumes, and the request shows again when the client is back. Identify works before authorisation.
- **Authorisation belongs to that connection** and ends at disconnect, after 3 Wi-Fi attempts (Home Assistant shows its form again after "unable to connect"), or after 10 min. To keep Home Assistant's client connected while the person types or walks to the panel, the panel re-sends its state notification every 60 s (each one restarts the client's 90 s idle timer), for at most 10 min without any action from the client. A write without authorisation gets Improv error `0x04` and shows the request again. Improv returns no redirect URL (today it returns `http://<address>`, which nothing serves).
- **Back-off over the dashboard:** after an explicit Deny, or when no client returns within 3 min of a disconnect, advertising stops for 2 min, doubling up to 30 min, so Home Assistant does not wait on a request nobody sees. On the setup and no-Wi-Fi screens the request always shows, so a neighbour cannot lock the owner out.
- **New network on a panel with an API key:** the received network is confirmed before it is applied: inline on the no-Wi-Fi screen, as a prompt over the dashboard.
- **Not encrypted:** Improv over Bluetooth does not encrypt the Wi-Fi password; someone in Bluetooth range during setup can capture it. A property of the protocol, stated in the docs.
- **Network gate:** every applied Wi-Fi configuration, whatever its SSID, starts the gate, because a client can send the same SSID with its own password:
  - the browser is stopped (not only hidden) before the new configuration is applied, so a running frontend cannot reconnect to the same `http` origin on the new network;
  - the browser starts again only once Home Assistant has connected over ESPHome with the stored key on the new network, or the dashboard URL is `https` (certificate-error bypass is disabled by policy);
  - the agent then stores "network trusted" in `/data` for that configuration (a hash of SSID and key), and evaluates it at every browser start, so a reboot during the gate keeps the gate;
  - meanwhile the screen says "Wi-Fi changed. Waiting for Home Assistant…" and Bluetooth setup keeps running;
  - if the gate has not passed after 10 min, the panel goes back to the previous trusted configuration, if that network shows in the scan, with its sign-in intact (the browser never ran on the new network), and Info says "Back on HomeNet: Home Assistant was not reachable on “Guest-Net”."; if that network is not in the scan, the panel stays on "Wi-Fi changed" with Bluetooth setup running; only when there is no trusted configuration at all is the sign-in wiped, which leaves the panel in setup step 3.
  A foreign network therefore never receives the kiosk's Home Assistant tokens; a device on the home network relaying the encrypted session is the residual.

### Factory reset

- **Triggers:** the "Factory reset" button in Home Assistant (config, disabled by default, refused without an API key), always ending in the hold prompt on the panel; and golden's rescue screen, which the OTA design's breaker procedure reaches, for a panel whose Home Assistant is gone or has lost its key. There is no power-cycle trigger: the frozen loader starts golden on the third short start and golden mounts `/data` read-only, so a `/data` counter could not reach five.
- **Before erasing,** the agent fires `esphome.wallview_factory_reset`; the WallView integration revokes the panel's refresh token and raises a repair issue. This is best effort (the agent waits up to 5 s, and golden cannot do it at all); the integration therefore also revokes the old token on a new pairing or when the ESPHome entry is removed; never on the mDNS record or a re-authentication, which a device on the network can provoke.
- **Erase:** the agent sets a reset flag and restarts; `S05wallview-data` sees it before mounting and re-creates `/data` (a loop device over `cache`) with `mke2fs` and discard, and the browser profile (on `userdata` for Chromium) is wiped the same way. That covers Wi-Fi, Home Assistant URL, ESPHome API key, pairing, network trust, settings, time zone, SSH keys and Bluetooth pairings. The installed version and the A/B state (in `metadata`) stay. Discard is not a secure erase on eMMC; old blocks may remain readable to someone with the chip. The Zigbee/Thread radio's own memory (network key in the MG21) is not touched, so a reset panel that was a coordinator keeps its network until the radio is re-flashed; stated in the docs.
- **Home Assistant afterwards:** ESPHome raises a re-authentication ("encryption removed"); the person confirms it or removes and re-adds the device; the WallView integration offers "Kiosk sign-in" again.
- **Removing the panel in Home Assistant** clears its key over the encrypted connection (`noise_encryption_set_key` with an empty key). The agent accepts that, deletes `api.key`, wipes the kiosk's sign-in and the network trust, and becomes ready to be added again; today it rejects anything but 32 non-zero bytes and stays keyed forever. The key-reset prompt does the same from the panel when Home Assistant has lost the key. If the ESPHome entry was deleted while the panel was off, Home Assistant keeps the key it generated (it clears its stored key only when it reached the panel), and adding the panel again tries that key first, so it works without anything on the panel and without a prompt. Golden's rescue screen is the way out only when Home Assistant has neither the key nor the panel's old address.

### Update

The agent's update state ([`ota.md`](ota.md#agent-and-home-assistant)) drives a native screen from the moment an install starts until the panel restarts:

- Logo, "Updating WallView", "2026.12.1 → 2026.12.2", progress bar with percent and the step ("Downloading", "Installing", "Restarting").
- Below: "The panel restarts by itself. If the new version does not work, it goes back to 2026.12.1 automatically."
- If the display was off or in the screensaver, it stays off; a touch shows the update screen. In a dark room it uses the night palette at the lowest brightness.
- Failure before the restart: "Update failed, nothing was changed" with the reason, for 30 s, then the previous screen.
- After the restart, Boot and then the dashboard; "verifying" is not a separate screen. A rollback is reported in Home Assistant ("Last update", repair issue) and on Info.
- "Restarting…" and "Resetting to factory settings…" use the same layout without the bar.
- **Dark restart:** before a planned restart (update, restart from Home Assistant, the health supervisor) with the display off or in a dark room, the agent writes `/data/wallview/dark-restart`. After the restart the UI starts at the night minimum and goes straight to the screensaver once the dashboard has loaded, then deletes the flag. Until the UI starts, the splash is lit as on every boot; making the splash honour the flag needs the initramfs to read it (a request to the boot and OTA work).

### Display off, screensaver and night

- **Local idle timer**, configured from Home Assistant and running without it: select "Screensaver" (Off, Black, Clock), number "Screensaver delay" (30 s to 60 min, default 2 min), switch "Wake on presence" (default on). Photo screensavers stay in Home Assistant (for example WallPanel); with them the panel's timer is set to Off.
- **Black:** backlight off and a black UI surface on top, so the browser draws nothing (less heat and CPU) while its Home Assistant connection stays up and the dashboard is current at wake-up. Turning the Display light off in Home Assistant does the same.
- **Clock:** the native clock at the lowest auto brightness, night palette in a dark room, shifting against image retention; only with synchronised time and a known time zone, otherwise Black.
- **Wake:** a touch (only wakes, never reaches the dashboard) or Presence; the backlight comes on at once with a native frame, which fades out once the dashboard has drawn (target: at most 150 ms from touch to a fresh dashboard frame).
- **Night:** brightness follows the light sensor through Auto brightness (exists). In a dark room (illuminance at or below 1 lx for 1 min, whatever Auto's state, see [Night](#night)) the clock uses the night palette (text at about 40 %, no glow, no motion).
- WebKit mode differs ([WebKit mode](#webkit-mode)).

### Control centre

A sheet pulled down from the top edge with the settings a person at the panel needs right now: brightness first, then volume, voice mode, microphone mute, display off and (i). Each control mirrors a Home Assistant entity, and a change on either side shows on the other within a second ([sync](#sync-with-home-assistant)). Limits and timers (Auto brightness minimum and maximum, screensaver, microphone gain) stay in Home Assistant. Mockups and an interactive prototype at 480×480: [`design/panel-ui/control-centre.html`](design/panel-ui/control-centre.html).

**Where it opens:** over the Dashboard and over the Offline screen; Info mentions it once ("Swipe down from the top edge for brightness and sound."), since an edge gesture is invisible to a guest. Not over Setup, prompts, Update, Restart, Identify, Info, the screensaver or display off: the touch that wakes the display only wakes it, and a pull after that works. It is an overlay, not a row in the screen manager's table: any screen of priorities 1–8 closes it at once (a prompt is never drawn under it). It is offered only while an API key is provisioned, so every control it has is one Home Assistant can also reach. In WebKit mode the UI has no surface over the dashboard, so the control centre opens only over the Offline screen.

#### Gesture

- **Edge strip:** over the dashboard the UI keeps one toplevel mapped in cage's top layer: 480×12 px (8 dp) at the top edge, transparent, with an input region over all of it. Touches that start in it go to the UI and nothing else; the browser below keeps its frame callbacks, since the strip is not opaque. cage maximises every parentless toplevel to the output, so 0001 gains a few lines: views of the UI's uid are placed at 0,0 without a size or the maximised state and are never given keyboard focus, in every path where cage picks a view to focus (map, and the topmost remaining view after another view unmaps, as when the browser restarts) and skipped when views are re-positioned on an output layout change (otherwise the permanent strip would leave Chromium deactivated: blur events, `hasFocus()` false). Native screens then grow and shrink this same toplevel instead of mapping and destroying one, so the hide sequence ends by shrinking it back to the strip. On the Offline screen the UI sees the whole screen, so the same 8 dp band is just a region of that screen.
- **Height:** 8 dp. A finger swiping in from the frame lands its first contact in the top rows, and the controller's edge offsets (`cfg[0x5d]`, [`touch-firmware-config.md`](touch-firmware-config.md)) push those rows outward; the strip has to catch that first contact, and everything taller costs taps on the dashboard. The first-contact `y` of 50 deliberate edge swipes is measured once (CC2) and the height set from it (the 95th percentile plus 2 dp, at most 12 dp).
- **Not stealing taps:** a touch in the strip that moves less than 6 dp does nothing, so the top 8 dp of the dashboard take no taps. The WallView dashboard puts no touch target there: its bar's buttons start at 8 dp (token `space.edge-gesture`). A horizontal swipe that starts in the strip is lost as well; the pager starts lower anyway.
- **Pull:** the touch-down in the strip at once grows the toplevel to 480×480 (the 1×1 scrim buffer at alpha 0 with a 480×480 viewport destination) and commits an input region over all of it in the same commit (an input region is clipped to its surface, so growing the surface is what makes it full-screen); it shrinks back to the strip on lift when nothing opened. So the following motion is delivered on the UI's own surface (cage looks up the surface under the finger on every motion and sends coordinates relative to it; without this the pull would be measured against Chromium's surface or one of its subsurfaces). After 6 dp of movement with `dy ≥ 2·|dx|` downwards the sheet appears and follows the finger 1:1 (the sheet's bottom edge sits at the finger). A second finger cancels the pull. Movement that starts sideways or upwards ends the touch with nothing shown.
- **Open or not:** on release the sheet opens if it was pulled at least 96 dp (35 % of its height) or flicked down at 0.4 dp/ms or more (averaged over the last 80 ms) after at least 24 dp; otherwise it slides back. Opening settles with a cubic ease-out in 220 ms from the closed position (an entrance, within the 200–400 ms of [Motion](#motion)), sliding back and closing in 150 ms with the same curve; from a partial position each takes its share of the remaining distance (opening at least 90 ms, closing at least 80 ms), all time-based from the release position and without overshoot. They run in a dark room too, since they complete the person's own pull, as the pull itself does. Both can be caught: a touch on the moving sheet (not on the dimmed strip below it) stops it under the finger and the gesture continues from there.
- **Accidental opening:** only a deliberate drag of about 100 dp from the very top edge opens it; a brush with the palm or a child's swipe across the screen rarely starts in the top 8 dp and moving more than 6 dp sideways. Opening changes nothing: controls take only touches that start after the sheet has settled, and the sheet closes 10 s after the last touch ends (never while a finger is down).
- **Taps on the sheet** count within 8 dp of movement, as every native tap; sliders and the close gesture decide after 6 dp.
- **Closing:** a swipe up anywhere on the sheet (the sheet follows the finger; it closes beyond 48 dp or on an upward flick; on a slider the first 6 dp decide: upwards with `|dy| ≥ 1.5·|dx|` is a close, downwards with `|dy| > |dx|` does nothing, anything else is the slider, so a diagonal drag on a slider never closes the sheet); a tap on the strip of dashboard below the sheet; 10 s after the last touch; Display off; (i), which opens Info; a screen of priorities 1–8; the display turning off by its idle timer or from Home Assistant. A close forced while a finger drags a slider first sends that control's `end`, then the new screen; the finger still down does not count as an early touch on a prompt that caused the close.

#### Layout

320×320 dp, opaque sheet over a dimmed dashboard. All rows are 44 dp or taller, every value is also a word or a number (never a colour alone).

| Rows (dp) | Content |
|---|---|
| 6–50 | "Brightness" (16 dp Medium), followed only while it applies by "· maximum", "· minimum" or "· Not saved" (one space on each side of the dot), and the Auto chip on the right (76×32 dp visual in a 44 dp target, radius 10, `brightness-auto` icon and "Auto"), at least 8 dp from the text |
| 50–106 | brightness slider, 56 dp tall, full width less 10 dp margins, radius 14, sun icon inside at the left, the value inside at the right ("62 %", tabular figures; "↑ 58 %" while adjusted) |
| 114–158 | volume slider, 44 dp, radius 14, speaker icon at the left (crossed while the media player is muted), value at the right inside |
| 166–210 | the voice mode as three segments across the full width: Off, Button, Wake word, each label with at least 8 dp padding; the active segment has radius 10, 4 dp inside the control's radius 14, so the two are concentric and match the chip |
| 218–262 | Mute (a labelled toggle with a microphone, 106 dp, the same width muted and unmuted, 8 dp padding), Display off (words only, 138 dp, so "Zhasnout displej" keeps 8 dp padding), and (i) (44×44 dp, round container `#94A3B8` at 12 %), 6 dp apart |
| 262–280 | 8 dp, the grabber (36×4 dp pill, `#566680`, 3.1:1 on the sheet), 6 dp; the sheet's rounded bottom (radius 24, concentric with the controls' radius 14 at the 10 dp inset) |
| 280–320 | the dashboard, dimmed to 45 %: tapping it closes the sheet |

- **Filled controls** (the active segment, Auto on, slider fills) use flat `primary-fill` `#0066D6` with white text (5.4:1) rather than `primary` `#0A84FF` (3.7:1); no gradient, glow or shadow.
- **Values on the sliders** sit inside the track at the right, as "62 %" with a no-break space. The fill never ends under the icon: both sliders share one minimum fill of 48 dp, which covers either icon, so their edges line up at the low end; brightness 1 % fills those 48 dp and 100 % the whole track, the position between mapped as below; volume 0 is empty and 1–100 fills 48 dp up to the whole track. Every glyph of a value has at least 4.5:1 whichever side of the fill's edge it sits on: white is 5.4:1 on the fill and 14:1 on the track; at night the icon and a value that the fill reaches are `#C3CDDC` (7.2:1 on the fill, 11.7:1 on the track), otherwise `#8A94A6` (6.1:1 on the track; also the icon of an empty volume track), and the fill's edge is not drawn within 8 dp of the value's text. While the media player is muted the volume fill is `#334155` with its icon and value `text-2` `#A3B1C6` (4.8:1 on the fill, 6.7:1 on the track), at night `#182233` with `#8A94A6` (5.2:1 and 6.1:1).
- **Pressed:** a control under the finger gets a white overlay at 10 % (night 6 %) until the gesture is decided; a slider loses it once it slides.
- **Spacing:** every label keeps at least 8 dp to its control's edge, in English and Czech; the gaps in the bottom row and between the segments are 6 dp.
- **Sliders** are fill sliders without a thumb, dragged relative to where the finger landed (as the dashboard's dimmer); a tap on the track moves one step (brightness 5 % of the track, volume 5) towards the touch and never jumps. The brightness slider maps its position (past the 48 dp minimum fill) to perceived brightness with the backlight's curve (`brightness::Curve`, square root on a linear backlight), so the dark end has as much travel as the bright end, and 1 % sits at the start of the track; the number shown is the duty percentage Home Assistant shows. Range 1–100 % with Auto off, the Auto minimum to maximum with Auto on: the slider never turns the backlight off, Display off does.
- **Voice segments:** Off, Button ("Button only") and Wake word. Wake word selects the wake word mode last chosen in Home Assistant ("Wake word in Home Assistant", or "Wake word on the panel" once #185 lands; before any choice, the panel's own when its model is installed). While Voice status reports a problem, opening the sheet shows it in words in place of the segments for 3 s (a flat strip like "Microphone off", `warning` at 10 %), as one short translated line per kind of problem, never the raw status text: "Wake word not working" ("Oslovení nefunguje"), "Microphone unavailable" ("Mikrofon není k dispozici"), then the segments with a warning glyph on the affected one. Without any wake word mode available (no model installed and none set up in Home Assistant) the Wake word segment shows a small "open elsewhere" arrow after its label, which stays readable text since the segment still answers a tap (`#94A3B8`, 5.7:1; night `#7F8A9C`, 5.4:1): it says "Set up in Home Assistant" ("Nastavte v Home Assistantu") for 3 s in place of the segments, as a neutral strip (`#94A3B8` at 12 %, `text-2`), advice rather than a fault.
- **Mute:** a toggle labelled "Mute" with a microphone, so it does not read as a talk button. Muted, it turns red (`error` at 24 % on the sheet, a red border), shows a crossed microphone and "Muted", and the segments are replaced by a flat "Microphone off" status strip (`error` at 10 %, no border, a crossed microphone, 14 dp Medium; night `#2A1012` with `#E5A3A3`), so a glance tells it apart from the mode Off and it does not look like a button. Only the toggle unmutes; the mode that was set comes back.
- **Pending values:** a value set on the panel is shown at once and replaced by the agent's state once that confirms it (within 1 s; a dragged value counts as confirmed while the drag goes on); if the agent does not confirm within 3 s, the control returns to the agent's value and says "Not saved" ("Neuloženo") at its own place for 4 s, never in another control's line: brightness and the Auto chip in the line above ("Brightness · Not saved", in `warning`, night `#C9A35A`), volume in its slider in place of its value (a warning glyph `#FDE68A`, night `#C9A35A`, then the words in the value's colours), Mute in its button in place of its label (the words in `#FDE68A`, 11.8:1, 9.3:1 on the muted red; night `#C9A35A`, 7.9:1 and 6.1:1; no room for a glyph), the voice mode in its row in place of the segments (a strip like the voice status); no word that is not on the sheet already. The agent is local, so this is a fault path, not a normal one.
- **Volume:** dragging while the media player is muted unmutes it; on `end` a short tick plays at the new volume unless media or an answer is playing.
- **Over the Offline screen** the screen's own (i) is hidden while the sheet is open, so only the sheet's (i) shows; changes apply on the panel at once and reach Home Assistant when it is back (the entities report their state on reconnect).
- Czech strings: "Jas", "Auto", "Vypnuto", "Tlačítko", "Oslovení", "Ztlumit", "Ztlumeno", "Mikrofon vypnut", "Zhasnout displej" (not "Zhasnout" alone, which the dashboard uses for the lights), "Neuloženo", "Oslovení nefunguje", "Mikrofon není k dispozici", "Nastavte v Home Assistantu" (no-break spaces after "k" and "v" and inside "Home Assistant"), "minimum", "maximum" ("Jas · maximum", "Jas · Neuloženo"; "Neuloženo" also fits the 106 dp Mute button with 8 dp padding); the two bottom-row labels are 14 dp Medium; besides catching clipped text, the CI render requires 8 dp of inner padding on every button label, since tiny-skia sets text slightly differently from a browser; the CI clip check covers both languages and every state of the mockups (including the voice strips, Not saved at each control, volume 0 and a pressed control at night), the header at a limit ("Brightness · maximum") and the 8 dp between the header text and the chip.

#### Brightness and Auto brightness

- **Auto off:** the slider sets a fixed brightness, 1–100 %, as Home Assistant's Display brightness does. A fixed brightness exists only with Auto off.
- **Auto on:** moving the slider adjusts the automatic level for a while (Jakub, 2026-12-06): Auto stays on, the panel keeps following the room light shifted by the adjustment, and the adjustment ends by itself when the display turns off, the screensaver starts or the room turns dark ([Auto adjustment](#auto-adjustment)). A tap on the track is an adjustment of one step. The slider stops at the Auto minimum and maximum: while the finger pushes past one and for 1.5 s after the touch ends (so a tap at the limit shows it too), the line above says "Brightness · minimum" or "Brightness · maximum" ("Jas · minimum", "Jas · maximum"). With a maximum below 100 % the track beyond it is hatched (2 dp stripes of `#94A3B8` at 14 %, night 10 %, under every glyph of the value at least 4.5:1: white 11.5:1, night `#8A94A6` 5.3:1), a motif unlike the plain-Auto tick's notches, and no line crosses the value. The range below the minimum needs no mark: with Auto on the fill always covers it. A brightness beyond them needs Auto off.
- **What the sheet shows:** plain Auto: the chip filled, the value in the track "34 %". Adjusted: the value "↑ 58 %" or "↓ 21 %" (Czech the same), the actual brightness that Home Assistant shows, with the direction of the adjustment, and a tick at the plain automatic level, two 8 dp notches at the top and bottom edge of the track (`#FFFFFF` at 90 %, at night `#8A94A6`), so the person sees where Auto alone would be. The header stays "Brightness", since the filled chip right beside it already says Auto, and the chip looks as with plain Auto. The arrow and the tick show only while the actual brightness differs from plain Auto: when both are clamped to the same level (plain Auto already at the maximum and an adjustment upwards) the sheet shows "70 %" without them, while Home Assistant's effect still reads "Auto (adjusted)", since the adjustment returns when the room dims.
- **Back to plain Auto:** a tap on the chip while adjusted clears the adjustment (the backlight ramps to the tick with the existing 2 % steps), as Home Assistant's Auto-on command does; from plain Auto a tap switches Auto off and keeps the brightness of that moment as the fixed one, and so does a tap while the adjustment does not show (clamped to plain Auto's level, no arrow), so no tap is swallowed without a visible change; a tap with Auto off turns plain Auto on. Dragging the fill back to the tick also ends the adjustment: within 3 % of the track it snaps there. Otherwise the adjustment ends with the next display off.
- While Auto is on, the slider follows the real backlight as it ramps (the agent's state at up to 5 updates a second while ramping, each settled by the UI over 200 ms; in a dark room without easing, since at night only what the finger moves moves), and the tick follows the plain automatic level.
- Opening the sheet never changes the backlight, also at night. The prompt brightness floor and Identify's full brightness are not affected.

#### Auto adjustment

One rule for the panel, Home Assistant's ESPHome entities and the MQTT light, in the agent's `brightness.rs` (slice CC1c).

- **Scale:** perceived brightness, the scale the Auto curve already uses (`Curve::perceived`: the square root of the duty fraction on a linear backlight, the duty fraction itself on a perceptual one; 0 dark, 1 full). The curve is linear in it, so an adjustment is the same visible step in a dark and in a bright room. An offset in duty percent would vanish at noon and jump at night (+10 % of duty triples a level of 5 %).
- **Terms:** `low` and `high` are the perceived values of the Auto minimum and maximum (as in `perceived_brightness`); `auto` is the automatic target as today (smoothed illuminance, 3 % hysteresis); the adjustment `a` is a difference in perceived brightness, 0 meaning none.
- **State:** `auto`, `a` and a drag's frozen `auto` live in `Shared` under the existing settings mutex, outside `Settings`, so an adjustment neither writes `/data/wallview/brightness` nor resets the run loop's target (which it does on every change of `Settings`). The run loop publishes its target there; before the first illuminance reading `auto` is the present backlight's perceived value. Nothing of it is stored.
- **Setting:** a brightness of `b` percent requested while Auto is on (a drag or tap on the panel, the Display brightness number, the Display light's brightness) sets `a = perceived(b) − auto`, and `a = 0` when `b` equals the percent of plain Auto (the duty percent of `auto`), so a request at the automatic level ends the adjustment. `a` itself is never clamped; only the output is (Applying, below). The panel sends the finger's own percent, not the clamped one it shows: past the maximum the slider stops and says so, but the request carries where the finger is; the slider snaps to the tick within 3 % of the track and then sends exactly the plain-Auto percent. Every request is written to the backlight at once, as a fixed brightness is today, so the state sent back in reply is the new one. A drag takes `auto` at its first command and keeps it until `end`, so the backlight follows the finger 1:1 while the room light changes: during the drag the run loop keeps sampling the light into the live `auto` but writes nothing, `a`, the snap and the `auto_level` sent to the UI use the frozen `auto`, and at `end` the backlight ramps to the live goal (below); a drag without `end` ends 1 s after its last command (CC1c), and on a screen change and when the UI disconnects once CC1 brings those messages, as the volume does. A clear (below) during a drag ends the drag and drops its frozen `auto`; a later command of the same gesture starts a new drag with the fresh `auto` (last write wins). Brightness commands from `ui.sock` are dropped while the display is off or the screensaver shows, so the `end` of a drag cut short by the display turning off does not bring back the adjustment that the display off cleared. Since `a` is not clamped, a request beyond a limit keeps its direction: with plain Auto at the maximum of 70 %, a drag past the maximum or a Display brightness of 80 % sets `a` upwards (the panel stays at 70 % and shows it when the room dims), while 70 % ends it (the next sentence). Without an adjustment a request equal to the present goal's percent (the target of a ramp in progress, not the percent shown mid-ramp) changes nothing, as today; so Home Assistant setting 40 % during a ramp from 30 % to 50 % adjusts to 40 %. A request equal to the plain-Auto percent always ends an adjustment, also when it is the percent already shown: with plain Auto at the maximum of 70 % and an adjustment upwards, Display brightness shows 70 %, and setting 70 % ends the adjustment although the backlight does not move.
- **Applying:** between requests the goal is `clamp(auto + a, low, high)`; when a drag ends, the backlight moves from the drag's level to this live goal, `clamp(auto + a, low, high)` with the present `auto`, with the 2 % steps, a ramp and never a jump. The goal is turned into a duty by `duty()` as today (at least 1, at most `max_brightness`) and reached with the 2 % steps. `a` is not clamped: in a room that brightens the panel stays at the maximum, and the adjustment shows again when the room dims. A new minimum or maximum during an adjustment keeps `a` and clamps the result. A value outside the Auto range comes back clamped: Display brightness shows the limit, not the number set.
- **Clearing** (`a = 0`; a lit backlight ramps to plain Auto with the 2 % steps): the commands that turn the display off (Display off on the panel, the Display light turned off in Home Assistant or over MQTT, the screensaver's Black), not `Device::set_backlight(false)` itself, which Identify's flashing also uses; the screensaver starting (Clock); the room turning dark, that is the dark-room fact of [Night](#night) becoming true (an adjustment made in a room that is already dark lasts until the display turns off); an Auto-on command (the chip, the Auto brightness switch turned on, also while it is on, or the effect Auto: Home Assistant's way back to plain Auto); the agent starting. An adjustment set while the display is off stays for the next wake: a Display light `turn_on` with a brightness sets it and then turns the display on. The screensaver triggers apply once the screensaver exists (step 9).
- **Auto off during an adjustment:** the backlight stays where it is, and that becomes the fixed brightness (Display brightness unchanged, effect Manual); `a` is dropped. Auto on afterwards starts plain.
- **Home Assistant while adjusted:** Auto brightness stays on; the Display light's brightness and the Display brightness number show the actual backlight (sent when a ramp or a drag ends, as now); the Display light's effect reads "Auto (adjusted)", a third effect beside Auto and Manual (ESPHome effect names come from the device and are not translated). Selecting "Auto (adjusted)" acts as Auto, so a scene saved while adjusted restores plain Auto and ignores its stored brightness, as a scene saved in Auto does: in one command, the effect Auto or "Auto (adjusted)" ignores the command's brightness (as `handle_light` does for Auto today), while Manual is applied before the brightness. Any other effect name, including the old `None`, acts as Manual, as today. A scene that also holds the Display brightness number may create an adjustment: Home Assistant restores entities in no fixed order, so the number's brightness can arrive after the light's Auto. Scenes should hold the Display light only (as the [release note](home-assistant.md#planned-brightness-while-auto-is-on) advises); CC2 checks the restore order once. No entity holds the amount: it is temporary, and the effect says that one is active. Setting and clearing `a` bump the brightness change counter, so the effect follows within 500 ms; a drag reaches Home Assistant at most twice a second, as before.
- **MQTT:** the MQTT light is a Home Assistant entity too, so it follows the same rule. It uses the JSON schema (`agent/src/mqtt_discovery.rs`), which carries effects: discovery gains `effect: true` and `effect_list` Auto, Auto (adjusted), Manual, with the ESPHome light's meanings. A brightness with Auto on is an adjustment; `effect: Manual` with a brightness in one message sets a fixed one; effect Auto or Auto (adjusted) clears the adjustment and ignores a brightness in the same message, so a Home Assistant scene restores as over ESPHome; the state carries the effect and the actual brightness.
- **Behaviour change:** a brightness from Home Assistant's ESPHome entities or the MQTT light (Display brightness, the Display light's brightness, `brightness_pct` in an automation, a light profile, Adaptive Lighting) no longer switches Auto off. An automation that wants a fixed brightness turns Auto brightness off first, or sends `effect: Manual` together with the brightness in one `light.turn_on` or MQTT message (the effect is applied before the brightness). The release-notes text is in [`home-assistant.md`](home-assistant.md#planned-brightness-while-auto-is-on).
- **Panel facts:** the `display` state on `ui.sock` carries `auto_level` (the percent of plain Auto, for the tick and the snap), `adjustment` (`up`, `down` or `none`; the UI shows the arrow and the tick only while it is not `none` and the actual brightness differs from `auto_level`) and the Auto `minimum` and `maximum` (for the slider's stops). The tap step is 5 % of the track, the snap 3 %.

#### Night

In a dark room the sheet uses the night palette. "Dark room" becomes a fact of the light sensor, whatever Auto's state: illuminance at or below the Auto curve's dark end (1 lx) for 1 min. The old definition (Auto at its minimum) never held once someone set the brightness by hand, so the night palette, the night clock and the dark restart would have stopped working. Palette: sheet `#05080F`, controls `#0B1220` with `#1A2333` borders, text `#8A94A6` (5.6:1 on the sheet), slider fills, the active segment and Auto on `#1E3A5F` with a 2 dp `#3D6A9E` edge (3:1 against the controls) and the active segment's text Semibold `#C3CDDC`; the Auto chip off has no fill, a 1 dp `#1A2333` border and Regular `#8A94A6`, so on and off differ in three ways at once (edge 3.6:1 against the sheet instead of 1.3:1, a fill, text 1.9 times as bright and heavier); the slider icons and a value over the fill `#C3CDDC`, the muted microphone `#4A1A1E` with `#E5A3A3` text, the grabber `#4E5E74` (3.0:1), warnings `#C9A35A`, the pressed overlay white at 6 %, the dashboard below dimmed to 25 %. No glow, no white area. The pull and the sliders still move with the finger, since they are direct manipulation, not ambient motion.

#### Sync with Home Assistant

| Control | Home Assistant entity | UI → agent | Limits (the same code as the entity) |
|---|---|---|---|
| Brightness slider | Display brightness (number), Display (light: brightness, effect Manual) | `brightness` | 1–100 %, integer, the finger's own percent (not clamped to the Auto range by the UI); with Auto on an [adjustment](#auto-adjustment): the agent clamps the backlight to the Auto minimum and maximum, not the adjustment |
| Auto chip | Auto brightness (switch), Display effect Auto, Auto (adjusted), Manual | `auto_brightness` | on, off; a tap sends on while an adjustment shows (arrow and tick; it clears the adjustment), off while none shows (plain Auto, or an adjustment clamped out of sight), on with Auto off; off keeps the present brightness as the fixed one |
| Volume slider | Speaker volume (number), Speaker (media player volume) | `volume` | 0–100, integer |
| Voice segments | Voice assistant (select) | `voice_mode` | `off`, `button`, `wake-word` (the remembered wake word mode) |
| Mute | Microphone mute (switch, new) | `microphone_mute` | on, off |
| Display off | Display (light off) | `display_off` | – |

- **One code path:** the agent's Home Assistant handlers and the `ui.sock` commands call the same functions on `Device` (moved out of `esphome/entities.rs` into a small settings module), so the two cannot drift; a table test runs every command through both. The `ui.sock` layer first checks type and range and drops what does not fit, then calls the shared function.
- **Counters:** every change the panel can make bumps a change counter, so Home Assistant hears of it: `Device::set_backlight` bumps none today, so a Display off from the panel (and today's screensaver) would not reach the Display light; CC1 fixes that.
- **Panel to Home Assistant:** the agent's ESPHome loop already sends a state when a change counter moves, checked every 500 ms, so a drag reaches Home Assistant at most twice a second and the final value within 500 ms of the release.
- **Home Assistant to panel:** the agent publishes its state to the UI at once on a change (today only once a second), at most 10 times a second; an open sheet shows the new value without animation unless the finger is on that control. While a finger drags a control, the panel's value wins: a Home Assistant change to the same entity during the drag is applied and then replaced by the next drag command (last write wins, as with any two people).
- **Microphone mute (new):** a switch on the device page (no entity category), kept across restarts in its own file `/data/wallview/microphone-mute`, since a privacy mute must not undo itself: the file holds `on` or `off`; no file means unmuted (a first start is not muted), and a file holding anything else or that cannot be read counts as muted. Muting takes effect in memory first and the file is written after; a failed write is logged and shown in Voice status ("Mute not saved"), never undoes the mute. While muted the microphone is closed in every mode: the pipeline runs as if the mode were Off (a run in progress is stopped, the wake word and follow-up restarts do not start, `Capture::open` is never called), a Listen press plays the error tone and logs `Listen refused while muted`, and Voice status says "Microphone off" before any other status. The wake word on the panel (#185) uses the same gate. Timer chimes, answers already playing, announcements and media still play. The mode is unchanged, and a mode change from Home Assistant keeps the mute, so unmuting restores the mode then set. An agent older than CC1 (after an OTA rollback) does not know the file and opens the microphone per its mode: the rollback notes say so.

#### `ui.sock` additions

- **Agent to UI**, in the state: `display` gains `brightness` (percent), `auto`, `auto_level` (percent), `adjustment` (`up`, `down`, `none`), `minimum` and `maximum` (percent), `curve` (`linear`, `perceptual`) and `dark_room`; a new `voice` object has `mode`, `wake_word_mode`, `muted`, `status`, `volume` and `media_muted`.
- **UI to agent:** `{"type": "set", "control": "<name>", "value": <value>, "phase": "drag" | "end"}`, the names from the table; `display_off` has no value. The UI sends no `screen` message yet (it writes its heartbeat to a file); CC1 and CC3 add it. The agent accepts `set` only from `wallview-ui` (as today), only while the UI's last `screen` message says `control-centre` (and an `end` within 1 s after it changed, so the end of a drag cut short still counts, except after a display off, when brightness commands are dropped (see [Auto adjustment](#auto-adjustment)); no drag command), and only with an API key provisioned and `/data/wallview/control-centre` not `off`. An unknown control or a value of the wrong type or out of range is dropped and logged once per minute, never clamped into a valid one; a line that is not JSON closes the connection, as today.
- **Rate limits:** the backlight is the feedback of a brightness drag, so the UI sends brightness at up to 30 commands a second (a sysfs write each); volume at up to 8 (each runs `amixer`). The final value always goes with `end`. The agent applies at most that many per control and keeps the newest pending value when it has to wait, never dropping an `end`; its per-connection limit rises from 20 to 60 lines a second. Toggles (Auto, mode, mute) at most 2 a second.
- **Durable writes:** a volume drag changes the in-memory value (so Home Assistant and the UI see it) and the mixer; `/data/wallview/voice` is written on `end`, or by the agent itself 1 s after the last drag command without one, on a screen change and when the UI disconnects. Today `Voice::update` changes the in-memory value only after the durable write succeeds, so CC1 separates the two. Brightness stores only the Auto flag, as now: an adjustment is never stored, so a drag writes nothing durable (the chip turning Auto off is one `fsync`). Socket and file work stays off the UI's frame and touch thread.
- The Screen text sensor gains "control centre".
- **Pushed on change:** today `serve()` sees a new state only when its 1 s `poll` wakes, and `state()` runs `iw` and `ip` on every build. CC1 adds a wake (an eventfd the publisher signals) and splits the state: the display and voice part is cheap and sent on every change, at most 10 times a second; the Wi-Fi part stays on its 1 s tick.

#### Feasibility on the PX30

- **Move, do not redraw.** The sheet is drawn once with tiny-skia (480×420 px, a few milliseconds) into a `wl_shm` buffer whenever its content changes (at most a few times a second), ahead of any pull. During a pull or a close the UI draws no pixels: the sheet is a synchronised subsurface whose `wp_viewporter` source rectangle shows its bottom part and whose destination grows with the finger, and the scrim is a 1×1 black `wl_shm` buffer scaled by the viewport to the area below. A frame commits only new viewport numbers (subsurface first, then the parent, so sheet and scrim change in the same frame); no buffer is attached, so nothing is uploaded again. The scrim's opacity steps through 32 pre-made 1×1 buffers, so its dimming does not band visibly during a pull. Viewport values are clamped before they are sent: a 0×0 destination (`bad_value`) or a source outside the buffer (`out_of_buffer`) is a protocol error that disconnects the UI, so an empty sheet keeps a 1 px destination at the strip, its source rectangle on a fully transparent pixel (a transparent margin row of the sheet buffer), rather than being detached; the CC2 screenshots must show nothing at the edge (re-attaching would upload the whole 480×420 px sheet, about 800 kB, on the first frame of every pull); a unit test covers the edges.
- **Slider frames** redraw only the slider's rectangle (480×84 px, about 160 kB) into the next of two sheet buffers and damage that rectangle and the previous frame's; wlroots uploads only the damage of a `wl_shm` buffer. That is about 1 ms of tiny-skia and copying at 816 MHz.
- **Budget** at 60 Hz: the UI under 2 ms a frame, cage's composition of two textures over the browser's buffer a few milliseconds of Mali-G31 time; the design's gate (worst frame under 12 ms at 816 MHz) is measured in CC2 with `wp_presentation` feedback, the same way as the spike, including cage's own time for the partial uploads (Panfrost may stall on a texture the GPU still reads), against a composited baseline with `WLR_SCENE_DISABLE_DIRECT_SCANOUT=1`. The figures above are estimates until then. If the frames miss, the pull follows the finger at 30 fps first, and becomes a cut (open on release) last; it never stutters.
- **Cage input path:** the strip is the UI's surface in 0001's `ui_tree`, so touches starting on it are the UI's whatever the browser maps. The touch point stays with the UI's client, and the full-screen input region committed at touch-down makes the UI's surface the one under the finger (see Gesture); the spike showed taps reach the UI's surface and none the browser while it is mapped. The idle strip and the open sheet are the same toplevel: idle it is 480×12 px with the sheet subsurface kept at 1 px on a transparent pixel, open it is 480×480 px with an input region over all of it (the scrim takes the closing tap). `ui/src/wayland.rs` today scales its buffer to the configured size; with 0001 placing UI views without a size, it commits its own sizes. To verify in CC2: the 0001 placement and focus change, also with a Chromium subsurface (a video) under the strip; Chromium's behaviour with a permanent strip, including its activated state after a browser restart; that a permanently mapped 480×12 px surface does not cost the dashboard's swipe gate (wlroots scans the browser's buffer out directly only when it is the single visible buffer; with the strip every browser frame is composited, also measured by the swipe gate); and the first-contact `y` of edge swipes.
- **If the strip costs too much:** cage owns the edge band instead (a patch: touches starting in it are sent to the UI as an "edge pull" event over the control socket, and the UI maps the sheet), so nothing is mapped while idle. Kept as the fallback, since it adds input routing to the compositor.

- **A hung UI** with the sheet open would block the whole dashboard, since its input region covers the screen: the kiosk supervisor kills the UI when its heartbeat is stale for 5 s while its input region is larger than the strip (a heartbeat field the UI writes before it commits a larger region: at touch-down in the strip, with the sheet open and on native screens), instead of waiting for an exit.
- **Display off from the panel** ignores the lift of the tapping finger and ignores presence until the proximity sensor has reported "not near" for 5 s, so the person who pressed it does not wake the display at once (checked on the panel in CC2).

#### Way back

`/data/wallview/control-centre` set to `off` maps no strip and gives the top 8 dp back to the dashboard; the UI reads it at start, so it takes a kiosk restart, and the agent checks it on every `set` and refuses them. Reverting the slices removes it. After an OTA rollback to an agent older than CC1, the microphone mute is not honoured (see Microphone mute).

## Home Assistant entities

New on the panel's ESPHome device; config entities unless noted. Every entity that changes the panel is refused while no API key is provisioned.

| Entity | Type |
|---|---|
| Identify | button, at most once a minute |
| Change Wi-Fi | button: Bluetooth setup for 10 min, authorised on the panel |
| Factory reset | button, disabled by default: opens the hold prompt on the panel |
| Language | select: English, Čeština; starts from the panel's choice during setup |
| Screensaver | select: Off, Black, Clock |
| Screensaver delay | number, s |
| Wake on presence | switch |
| Offline screen entities | text, up to 255 characters |
| Screen | text sensor, diagnostic: setup, boot, dashboard, signed out, dashboard problem, wi-fi changed, offline, info, prompt, update, identify, screensaver, display off, control centre |
| Microphone mute | switch (not a config entity): closes the microphone in every voice mode, kept across restarts ([control centre](#sync-with-home-assistant)) |

The dashboard's origin comes only from `pair` (its URL candidates). The existing "Dashboard URL" text entity becomes "Dashboard path" on that origin, accepted only when it starts with `/`, has no `?` or `#` and is not under `/api/` or `/auth/` (the pairing hand-over page at `/api/wallview/pair` would otherwise let any user sign the kiosk in as themselves), and the MQTT `url_set` command follows the same rule, so no Home Assistant user or MQTT publisher can move the signed-in kiosk to another origin. The network gate's `https` exemption is checked against the origin that holds the kiosk's sign-in. There is no entity that turns the UI off. SSH request, removal and status entities are defined in [`ota.md`](ota.md#production-image-and-development-access).

## Reliability and updates

- **UI heartbeat:** `wallview-ui` writes `/run/wallview/ui/ui.alive` (`<boot seconds> <pid> <screen> <presenter> <wayland connected> <pending>`, in the style of PR #51; `/run/wallview/ui/` is 0755 and owned by `wallview-ui`, made by `wallview-kiosk`) from its event loop, at most once a second and at least every 10 s, plus the age of the last presentation feedback while a frame is pending; a stale age is a display reason for `wallview-health` (a hung GPU otherwise leaves every heartbeat fresh). The health supervisor checks that the PID belongs to the `wallview-ui` user before killing a stale UI; its start loop restarts it, and repeated staleness goes up the supervisor's reboot ladder like a stale browser.
- **Browser liveness:** a browser behind a native screen keeps its timer heartbeat; while frozen for a prompt, the supervisor keeps `browser.alive` fresh and pauses its probes, and thaws after 90 s by itself. In WebKit mode the start script owns stopping and starting the browser, so a missing `wallview-browser` while the UI shows is expected.
- **Mark-good** (OTA) adds conditions, each latched once since boot (not required at one instant): the UI heartbeat was fresh; no engine fallback happened in this boot; the presenter expected for the engine set in Home Assistant initialised (GL for Chromium, software for WebKit); and, only where the OTA rules require Home Assistant, "screen = dashboard" with the UI's surface gone, `browser.alive` fresh and the page class "dashboard" happened once. A panel in setup, in the screensaver or with Home Assistant down can pass.
- **Golden:** the software presenter, static and without libseat, can draw golden's rescue screen, including "Hold to reset" (golden then needs touch and must re-create the `/data` it mounts read-only) and "Start normally" as the default after a countdown.
- **Production images** drop `console=tty0 loglevel=7` from the command line, so no kernel text reaches the screen.

## Localisation

English and Czech first. The language is set by the button during setup and then by the device page's "Language" select, stored in `/data/wallview/language` (used by the kiosk today). Date in the language's format, and numbers too: English uses a decimal point ("21.5 °C"), Czech a decimal comma ("21,5 °C"), both with a no-break space before the unit.

## Interfaces with other work

- **Chromium:** cage on the host at boot without a primary client; the cage patch (top layer by uid, global allowlist, no Xwayland, first commit waits for the UI, below-committed event), merged with its own cage patch for the splash; pinned cage and wlroots versions; seatd on the host, VT-less, with a group of only cage's and the UI's users; cage's Wayland socket reachable by `wallview-ui`; policies blocking popups and certificate-error bypass; supervisor commands navigate, reload, freeze and thaw (with its own 90 s thaw deadline, fresh heartbeat while frozen, and the cgroup created before the namespace's init), and the page class; only `wallview-display` signals the splash (until it exists, the supervisor does the direct-mode style hand-over before it starts cage), and the splash's exit check (`GETCRTC`) stays, since cage 0.2 commits only to the primary plane; cage sends its backend descriptor to `wallview-display` and exits when it is not master in time (8 s after the UI's first commit); one fallback ladder (cage failing leads to WebKit mode for the boot); the agent-served launcher of its D4 is not needed.
- **OTA (#54):** the SSH prompt (the trusted base now includes cage, wlroots and Mesa, which parse the browser's buffers; `ota.md`'s wording should say so), the update screen states, the latched mark-good conditions, golden's rescue screen and reset, the production command line, reading `dark-restart` in the initramfs, and `cgroup2` mounted in slot images.
- **Reliability (#50, PR #51):** UI heartbeat with a uid check before a kill, the reboot ladder, "cage failing" as a display reason, the frozen browser, health verdict files read by Info.
- **Improv (#57):** the rules above.
- **WallView integration:** URL candidates in `pair`, the reset event, revoking an old token when the panel pairs again, the "Kiosk sign-in" card name used in step 3.
- **Touch (PR #22, #25):** no change to `wallview-touch`.
- **Boot logo (#12):** the splash hands over to cage and `wallview-ui` instead of the launcher.
- **Display refresh:** `wallview-ui` follows the mode the kernel sets; animations are time-based.

## Implementation order

One problem per pull request, each tested on the panel from RAM under the lock first:

1. This design and the mockups.
2. Spike: the cage patch, display sharing, GPU and software presenters, splash hand-over, touch (results and the patch).
3. Agent: the facts the screens need (Wi-Fi state and errors, Home Assistant reachability, time sync and zone, setup phase, problems), `/run/wallview/ui.sock`, and accepting the empty key that clears pairing.
4. `wallview-ui` skeleton and `wallview-display`: GPU renderer and software presenter, fonts, logo, Boot, both splash hand-overs, cage client and direct DRM, held display descriptor, heartbeat; the frame-time and temperature gates.
5. Offline, Info, the problem screens and the hide sequence.
6. Setup with the drifting networks; pairing and URL candidates in the agent and the integration; `launcher.html` and the browsers' `file://` flags removed.
7. Prompts and the Improv rules (#57), the network gate and the key-reset prompt; the SSH prompt follows with OTA step 9.
8. Identify and factory reset (agent, integration event, early-boot erase).
9. Display off, screensaver, night, dark restart and their entities.
10. WebKit mode.
11. Update screen, with OTA step 7.
12. Last known values and their entity.
13. Software presenter for golden, with the OTA work.
14. Control centre, after `wallview-ui` runs as a service (step 4's service part, done), in seven slices:
    - CC1a agent, dark room from the light sensor (changes the night clock and the dark restart, so its own pull request).
    - CC1c agent, [Auto adjustment](#auto-adjustment), after CC1a and before the native UI, since it changes what Home Assistant's brightness does: the adjustment in `brightness.rs` (its state in `Shared`, setting, clamping, clearing, and a drag API with its frozen level and its 1 s implicit end that CC1's `set` commands call; the end on a screen change and on a UI disconnect comes with CC1's messages), `Device::set_brightness` adjusting while Auto is on for the ESPHome and MQTT paths, the MQTT light's effects, Auto off keeping the present brightness, the effect "Auto (adjusted)", clearing on the display-off commands and on the dark-room fact; `home-assistant.md` rewritten from the planned section, with the release note. Today's early return in `handle_number` (a percent equal to the one shown changes nothing) moves into `brightness.rs`, since a request at the plain-Auto percent must end an adjustment also when that percent is shown. Unit tests of the model: scale, clamping and the clamped reply, the snap at the plain-Auto percent, the goal `clamp(auto + a, low, high)` in the run loop, a minimum or maximum changed during an adjustment, clearing (display off, dark room, Auto on while on), Identify not clearing, Auto off and on during an adjustment, a drag without `end`, a request beyond a limit keeping the adjustment's direction (no clamped `a`), a request compared with the ramp's target, `ui.sock` brightness commands dropped while the display is off or the screensaver shows (also a late `end`), an unknown effect and `None` acting as Manual. An e2e test over `aioesphomeapi`: three effects listed; Display brightness with Auto on keeps the switch on and reads "Auto (adjusted)"; effect Manual with a brightness sets a fixed one; effect "Auto (adjusted)" with a brightness (a scene) gives plain Auto; the light turned off clears the adjustment; an MQTT brightness with Auto on reads "Auto (adjusted)", MQTT `effect: Manual` with a brightness sets a fixed one, and MQTT effect Auto with a brightness gives plain Auto. CC1b, Auto returning by itself, is dropped (Jakub, 2026-12-06).
    - CC1 agent: the shared settings module, `set` commands on `ui.sock` with their limits and the `screen` message, the `display` and `voice` facts, the state pushed on change through a wake, volume kept in memory apart from its durable write, a change counter for the backlight, the Microphone mute switch and its gates, and the remembered wake word mode (the mute may be its own pull request); unit tests for every limit through both paths, an e2e test from a `set` command to the Home Assistant entity over `aioesphomeapi`.
    - CC2 panel check, from RAM under the lock: the 0001 change (UI views at 0,0 without a size, never focused), the strip surface, the viewport-cropped subsurface and scrim, a toplevel smaller than the output, the frame times of pull, close and slider drag at 816 MHz and cage's upload time, Display off against presence, the restore order of a scene with both the Display light and Display brightness, whether a hand over the light sensor during a brightness drag pulls the smoothed level down enough to need a pause in sampling, the dashboard swipe gate with and without the strip, and one rehearsed block of 50 edge swipes for the strip height.
    - CC3 `wallview-ui`: the gesture recogniser as a pure function tested with recorded touch traces, the sheet and its CI renders in both languages, sliders, segments and the pending rule.
    - CC4 night palette, timeouts, closing by the screen manager, Display off and (i), and the kiosk killing a UI whose heartbeat is stale while its input region is larger than the strip.
    - CC5 the dashboard's `space.edge-gesture` (no touch target in the top 8 dp), in the dashboard work, including the `.bar` of `design/ha-dashboard/mockups.html` and `prototype.html`, whose 44 dp buttons are centred at 4–48 dp today.

### State of `wallview-ui`

The first part of step 4 is in `ui/`; since slice 3 it is in the image and runs in Chromium mode:

- A crate of its own rather than a second binary of the agent, so it builds without D-Bus on any host and in plain CI, and the agent's build stays untouched.
- `screen.rs` is the screen manager as a pure function over a `Situation`, tested against the table above; `facts.rs` reads the agent's `state` messages from `ui.sock` and keeps the Wi-Fi grace.
- The software presenter draws with tiny-skia in dp (1 dp = 1.5 px) and shapes text with rustybuzz; text that wraps past its lines or overflows its box is recorded as clipped.
- Boot, Offline, Info and Setup are static frames: no pulse, breath or drifting networks yet.
- Fonts are static Inter instances made by `tools/fonts/inter-static.py` from Inter's variable font (opsz 14, the optical size of the dashboard's own `inter.woff2`, so the Offline clock matches the Home view's; weights 300–600, Latin and Czech, tabular figures kept); they are built, not committed.
- `wallview-ui render <fonts> <dir>` writes every fixture in both languages to `<dir>/<lang>/<screen>.png` and fails when a string is clipped; the `Panel UI` workflow runs it with the tests and uploads the images.
- `wallview-ui follow <fonts> <socket> <png> [en|cs]` follows a live agent and writes the current screen to a PNG; until the agent sends Home Assistant reachability, sign-in, setup phase, prompts and dashboard load, those read as false, so it shows Boot, Setup or, after the grace, Offline.

- `wallview-ui run <fonts> <socket> <heartbeat> [en|cs]` is the service. It connects to cage once (a lost compositor ends it with an error), to `ui.sock` with reconnects (1 s doubling to 5 s, lines over 64 kB dropped), and maps a fullscreen surface for Boot, Setup, Offline and Info; every other screen, Dashboard included, has no surface yet, so the browser shows (the hide sequence comes with step 5). Until the first state it shows Boot. Without agent state for 60 s (none since start, or the agent gone that long) it removes its surface so the browser shows, and a loaded page wins over Setup until Setup can be answered by touch. Its heartbeat's Wayland field is always 1, since a lost compositor ends the service. Dashboard needs `browser.page` in the state: the agent adds `browser` (`connected`, the class of the last loaded page or `null`) from the engine socket, and any loaded page uncovers the browser, the login page too, until the Signed out and Dashboard problem screens exist. The configure wait has a 2 s deadline; a configured size other than 480×480 is followed with `wp_viewporter`; a commit waits for a released buffer; presentation times are used only on `CLOCK_MONOTONIC`. Text that overflows its frame is cut at the frame (a long SSID), and CI still fails on any clipped fixture.
- `wallview-kiosk` in Chromium mode passes `CAGE_UI_UID=1104` to cage unless `/data/wallview/ui` says `off` when cage starts (so the 0002 allowlist and the UI's top layer are on whenever the UI may run), and once cage's socket is up starts `/usr/bin/wallview-ui` as `wallview-ui` (1104:1104, groups `wayland` only, empty bounding set, `PR_SET_PDEATHSIG`) with `WAYLAND_DISPLAY` pointing at cage's socket, the fonts in `/usr/share/wallview/ui/fonts` (built by `post-build.sh` from the rootfs's `InterVariable.woff2` with `tools/fonts/inter-static.py`, fonttools 4.62.1) and the language from `/data/wallview/language`. It restarts the UI 2 s after an exit, after three exits in 10 min only every 60 s, stops it with cage, and does not start it while `/data/wallview/ui` says `off` (checked every 10 s) or said `off` when cage started.
- `tests/ui/test-cage-ui.sh` (VM, root) runs the service inside a patched cage from a Buildroot target directory on the headless backend: the heartbeat, Boot until a page loads, Dashboard without a surface, the agent reconnect, the exit when cage goes away, the presentation clock, and that the browser's uid (1100) sees only the allowlist. `agent/e2e/kiosk-run.sh` checks the supervisor's side (uid, groups, capabilities, socket, arguments, restarts).

Its way back is reverting its pull requests; on a running panel `/data/wallview/ui` set to `off` and a kiosk restart stop the UI and start cage without `CAGE_UI_UID`, so the browser sees every global again as in stock cage.

## Tests

- Unit tests: screen manager table, setup phases, Wi-Fi error mapping, Improv rules (one client, binding, attempts, back-off, idle disconnect), prompt timing (presentation, arming, hold, deadline) in the agent and the UI, socket protocol, time-sync and time-zone rules, the network gate including a reboot during it and the return to the previous network, key reset and panel removal leading to setup, mark-good latches, the key-reset limits under repeated probes with untouched timeouts.
- CI renders every screen in both languages at 480×480 with both presenters (the GL one on Mesa's llvmpipe); clipped strings fail the build; the images are attached to the pull request.
- Panel: frame times and the 816 MHz gate, temperature soak, first frame, touch-to-photon, switch latency, cage crash, 24 h offline soak, memory, every prompt and error path; Improv end to end with Home Assistant's flow and with the Home Assistant app on a phone, including 120 s at the Wi-Fi form on the setup path and on the Change Wi-Fi path; the key reset with a Home Assistant restored from an older backup, through its re-authentication and by adding the panel by address; each in the order "reload or add in Home Assistant, Allow on the panel within 10 min, then repeat in Home Assistant", with a stale re-authentication open, with the display dark at the first step, and across a restart of the panel; with the entry deleted and the first prompt used up, adding from Discovered must not raise the prompt and Info must lead to adding by address; the ESPHome entry deleted while the panel was off and added again by address, which must work with no prompt and keep the sign-in.

## Way back

Every pull request can be reverted on its own. Until step 6 the launcher stays and handles setup and sign-in, and `/data/wallview/ui` set to `off` (over SSH on development images) brings back today's kiosk start. From step 6 on, the way back is a revert or an OTA rollback.

## Alternatives considered

- **Local web UI in the kiosk browser,** served by the agent on `127.0.0.1`: one HTML codebase, but it depends on the engine, every switch is a page load, it shows nothing while the browser is down, and a prompt in the same page context as the dashboard is easier to imitate or clickjack. Set aside by Jakub's direction.
- **On-panel configuration** (Wi-Fi list with keyboard, Home Assistant chooser, settings, manual sign-in): set aside by Jakub's direction.
- **Hidden corner gesture:** replaced by the visible (i) button (Jakub).
- **Control centre over a cage-owned edge band, or with taps in the band replayed to the browser:** no surface while idle and no dead band, but input routing and a held touch-down in the compositor; the fallback if the strip surface costs the dashboard's frame times ([feasibility](#feasibility-on-the-px30)).
- **Brightness drag switching Auto off** (the first design, as Home Assistant's brightness did), **with Auto returning by itself after the next idle display-off** (CC1b): replaced by the [Auto adjustment](#auto-adjustment) (Jakub, 2026-12-06). A daytime boost stayed until someone found the Auto chip, and the panel and Home Assistant would have kept different rules. The earlier objections to an offset (a third stored number in Home Assistant, a choice made at noon following into the night, nobody seeing why the panel is brighter tomorrow) do not hold for one that is never stored, ends with the display and the dark, and shows as the effect "Auto (adjusted)".
- **An adjustment in duty percent, or as a factor on the duty:** uneven to the eye; the curve is linear in perceived brightness, so the offset is added there.
- **Brightness and volume only on the Home Assistant dashboard:** works only while Home Assistant does, and every dashboard would need the same cards (set aside by Jakub, 2026-12-06).
- **seatd session switch:** an inactive client cannot take the display ([display sharing](#display-sharing)).
- **Power-cycle factory reset:** collides with the loader's boot counter and golden.
- **Dashboard in an iframe of a local page:** Home Assistant sends `X-Frame-Options: SAMEORIGIN` by default.
- **Software rendering for everything:** the splash already needs 37 % of a core for the breathing logo alone ([`wallview-os.md`](wallview-os.md)); full-screen animations would load the CPU that throttles in the box.
- **Slint:** GPLv3 or a paid licence for embedded devices.

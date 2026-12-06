# Voice assistant screen

Design of the native screen `wallview-ui` shows while someone talks to the panel's voice assistant ([`voice-assistant.md`](../voice-assistant.md)): it appears over the dashboard, visibly listens, thinks and speaks, and goes back to rest. Part of the [on-panel UI](../panel-ui.md) (#63) and of the voice work (#28); issue #191.

Status: design and prototype, not implemented. Prototype with every state and a simulated audio level, at the panel's 480×480 px: [`panel-ui/voice-assistant.html`](panel-ui/voice-assistant.html).

## Direction

Jakub's direction (2026-12-06): a character made of two glowing eyes on a dark background, glowing from cyan to violet, that appears when someone talks to the assistant and reacts to what is happening. His mood board showed four takes on it: rounded eyes with dark pupils and a white catch light; two bare vertical capsules with a cyan top and a violet bottom; glossy eyes looking sideways; and a large dim circle of a head around the eyes.

Reconciled with the WallView design system:

- **Bare capsules, no pupils.** The capsule is the logo's band shape (flat strokes with round ends, [`README.md`](README.md#logo)), it reads at 2 m, and it stays calm and premium rather than cartoonish. Without pupils the eyes never stare at someone in the room; gaze is shown by moving and squashing the whole pair.
- **Colours from the tokens.** The eye body is a vertical gradient from a light tint of Accent `#22D3EE` at the top to a light tint of Media `#8B5CF6` at the bottom (each mixed 40 % with Text `#F8FAFC`: `#78E3F4` to `#B79BF8`, with a near-white `#E8F6FF` band at 45 % of the height), the mood board's cyan-to-violet. The glow around the eyes carries the state: Accent cyan while the panel takes sound in, Primary `#0A84FF` while it thinks, Media violet while it gives sound out. Shape and words carry the same meaning, so no state depends on colour alone.
- **No head outline.** The mood board's dim circle becomes the halo: a soft light behind the eyes that only exists while there is sound.
- **Background** is the tokens' base gradient (`background.base`) without its corner glows, so the halo is the only light on the screen. It is the same pre-rendered picture as the other native screens, minus the glows.

## Layout

All sizes in dp (1 dp = 1.5 px, [physical frame](../panel-ui.md#physical-frame)); the prototype is in px.

| Element | Geometry |
|---|---|
| Eye | capsule 40 × 72 dp (60 × 108 px), corner radius 20 dp |
| Eyes' centres | x = 120 and 200 dp, y = 140 dp; inner gap 40 dp |
| Eye glow | the eye's shape blurred by 12 dp, 70 % alpha at rest |
| Halo | two radial layers centred on (160, 140) dp: core radius 70 dp, outer radius 125 dp |
| Status chip | centred, top at 236 dp, height 40 dp, pill radius 20 dp; icon 20 dp and label 16 dp Medium; Card `rgba(30, 41, 59, 0.66)` with a 1 dp Card line |
| Free | the top 60 dp and the bottom 36 dp stay empty, so nothing competes with the eyes |

The chip is the only text. Status that has to be read from 2 m is 16 dp Medium with a shaped icon, as everywhere on the panel.

## Motion vocabulary

| Name | Curve | Used for |
|---|---|---|
| Enter | `cubic-bezier(0.2, 0.8, 0.2, 1)` | things appearing, the backdrop |
| Exit | `cubic-bezier(0.4, 0, 1, 1)` | things leaving, eyes closing |
| Move | `cubic-bezier(0.45, 0, 0.55, 1)` | gaze, nods, colour changes |
| Spring | `cubic-bezier(0.34, 1.56, 0.64, 1)` | eyes opening (about 8 % overshoot) |
| Level follower | one-pole filter, attack 80 ms, release 300 ms | every value driven by an audio level |

- **Blink:** close 70 ms Exit, open 110 ms Enter, to 8 % of the height; at random every 3.5–6 s, only while listening or speaking, never during a gaze move.
- **Level mapping:** the agent's level (block RMS, −70 to −10 dBFS mapped to 0–1) goes through the level follower. The follower's attack and release keep any luminance change below about 3 per second (see [no flashing](#accessibility)).
- Everything is time-based on the presentation clock, so a dropped frame shortens a step instead of slowing it.

## States

The UI picks the pose from the agent's voice facts ([below](#agent-facts-over-uisock)). Each row is one state with its entrance; the timings are measured from the fact arriving.

| State | Trigger | Eyes | Glow and halo | Chip | Sound (agent, today) |
|---|---|---|---|---|---|
| Hidden | no run | not drawn; the UI's surface is unmapped and the dashboard shows | – | – | – |
| Wake | wake word heard, Listen accepted | the backdrop fades in (180 ms Enter); from 60 ms the eyes open from 6 dp lines to full height (320 ms Spring), centred | eye glow from 0 to cyan 70 % with the eyes | none yet: the microphone may still be settling or playing the wake sound | wake sound |
| Listening | `streaming` and phase `listening` | lean in: scale 1.04 (200 ms Move); height +0–6 % with the input level; blinks | halo cyan, intensity 0.25 + 0.75 × level; core follows the level, outer layer at 60 % of it | **mic icon + "Listening"**, cyan icon, fades in 150 ms | – |
| End of speech | `streaming` turns false (Home Assistant's end of speech, the panel's 1 s of quiet, 30 s cut) | a nod: down 4 dp and back (260 ms Move) | halo decays to 0 (200 ms Exit) | the listening chip is removed **on the next frame**, no fade | – |
| Thinking | phase `thinking` | gaze up: the pair moves up 8 dp and squints to 85 % height (300 ms Move), then glances between left and right, 6 dp each way, period 2.8 s Move; no blink | eye glow crossfades to Primary blue (400 ms Move); no halo | after 4 s "One moment", after 15 s "Still working on it" | – |
| Speaking | phase `speaking` (answer audio playing) | gaze back to the centre (240 ms Move); bob with the output level: up 0–3 dp, height +0–6 %, width −0–3 %; blinks | eye glow and halo violet, halo 0.15 + 0.6 × output level | none | the answer |
| Follow-up | phase `listening` with `follow_up` (switch on, #182) | a quick "eyebrow raise": height 1.1 and back (300 ms Spring), then Listening | as Listening | **mic icon + "Listening again"** | wake sound, always (#181) |
| Announcement | phase `announcing` (#189) | Wake, then Speaking with the output level | violet | speaker icon + "Announcement" | chime, then the message |
| Timer | phase `timer` | Wake, then a gentle sway of the pair, 4 dp each way, once per chime (1 s period) | violet, halo at 0.3 steady | bell icon + "Timer finished" | chime three times |
| Error | outcome `error:*` | eyes narrow to 42 % height and tilt 10° apart so their outer ends droop (an apologetic look, 260 ms Move); no shake | glow desaturates to Text secondary `#94A3B8` (300 ms Move); no halo | warning triangle in Warning `#F59E0B` + "I didn't hear anything" (no speech), "Sorry, I didn't get that" (not understood) or "Something went wrong" (any other failure) | the falling error tone |
| Home Assistant unreachable | outcome `refused:no-session`, or a wake word with Home Assistant offline | half open (50 % height), dim (60 %) | glow `#94A3B8` at 40 % | cloud with a slash + "Home Assistant is not reachable" | error tone |
| Microphone off | outcome `refused:off` (Listen while the voice mode is Off), the mode switched Off during a run, or `refused:microphone` | closed: 6 dp lines | none | microphone with a slash + "Microphone is off" or "Microphone not working" | error tone where the agent plays one |
| Busy | outcome `refused:busy` | Wake, a short squint (200 ms) | as Thinking | "Try again in a moment" | error tone |
| Exit | outcome `ok` or `stopped`, or a hold ran out | eyes close to 6 dp (140 ms Exit), the line fades (100 ms) | glow and halo out with the eyes | out with the eyes | – |

Holds before Exit: after an answer 500 ms (a follow-up run starts about 200 ms after the answer, so the screen does not leave and come back), after Error, Microphone off and Busy 2.5 s, after Home Assistant unreachable 3 s, after an announcement 500 ms, after a timer 2 s.

### Privacy (#181)

- The **listening chip is the microphone indicator**. It shows exactly while the agent's `voice.streaming` is true in a run, and only then: its icon is a microphone and its words say "Listening". Wake, Thinking, Speaking, Announcement and every error pose never show it.
- The level-reactive halo exists only while `streaming` is true. Levels that arrive without `streaming` are ignored, and the UI never infers listening from a level, a phase or a timer.
- `streaming` turning false removes the chip on the very next frame, without a fade, in every frame-rate mode; this is the one change that never waits for an animation.
- The indicator is a layer above every native screen, not part of the voice screen alone: if a prompt or the update screen wins over the voice screen while a run streams, the chip is drawn over that screen too.
- A follow-up run always shows "Listening again" with the wake sound, so a microphone that reopens without a press is both heard and seen.
- If the UI loses `ui.sock` or the agent's state goes stale, the voice screen leaves; the agent's microphone is its child process and stops with it.
- **Wake word in Home Assistant** streams all the time, so the full screen cannot show for it. Proposal (Jakub to decide, [follow-up](#follow-up-slices) 5): a small persistent microphone badge, 24 dp, cyan at 60 %, in the top-right corner over the dashboard while that mode is on. **Wake word on the panel** (#188) and **Button only** stream only during a run, so they need no badge.

### Over the dashboard

- **Appear:** the UI maps its surface without an opaque region and fades its backdrop from 0 to 100 % over 180 ms (Enter), so the dashboard dims away under the eyes instead of cutting. At 100 % it sets the opaque region, and the browser is occluded and gets no more frame callbacks ([display sharing](../panel-ui.md#display-sharing)), which keeps the CPU free for audio while the panel listens and speaks. This differs from the other native screens (one frame): a voice run is started by a person who expects a reaction, not by a fault.
- **Leave:** after the eyes' Exit, the standard hide sequence: the UI clears its opaque region, waits for the browser's fresh frame (cage's below-committed event, median 11–12 ms in the [spike](../panel-ui.md#spike-results-cage-side-2026-12-05-pr-141)), then fades the backdrop out over 200 ms (Move) and destroys the surface. From the last answer sample to the dashboard: hold 500 ms + about 250 ms + 200 ms.
- **Display off:** while the display is off a black UI surface is mapped already. A wake word turns the backlight on (the agent does so today at `WAKE_WORD_END` and Listen); the backdrop is already black, so the eyes open directly from black and the dashboard is never seen in between. Proposal: when a run started with the display off, the panel goes back to display off 10 s after the run instead of waiting for the whole idle delay (the agent's idle timer; Jakub to decide).
- **Screen manager:** a new screen **Voice** at priority 4, below Prompt, Update and Restart and above Identify, Info, Setup, Display off, Offline and the rest, shown while a run is in progress or an outcome is holding. Over the Offline screen it shows its pose and hands back to Offline when it leaves.

### Touch

- **A tap anywhere stops** the run and the screen leaves at once (the eyes' Exit starts on the touch-up frame): listening and thinking abort the run without the error tone, speaking stops the answer, an announcement stops and is reported finished, a timer chime stops; error and other holds are dismissed. The agent needs a "stop" command for this ([facts](#agent-facts-over-uisock)).
- A tap that started within the first 400 ms of the screen appearing is ignored, so the tap on a dashboard Listen button that started the run cannot stop it.
- No other gestures. Touches never reach the dashboard while the screen is mapped (cage routes them to the UI's surface), including during the 180 ms fade-in.

### Night and dark room

In a dark room (Auto brightness at its minimum for 1 min, as for the [night clock](../panel-ui.md#display-off-screensaver-and-night)) the screen keeps the backlight where it is and uses the night palette:

- eyes and their glow at 40 %, no halo, backdrop black;
- the listening chip at 60 %, so the microphone indicator stays clearly visible;
- motion reduced as below; the level shows only as the eye height (±3 %).

A voice run is the one exception to "no motion in a dark room": someone is talking to the panel, so it has to answer visibly.

### Accessibility

- **Reduced motion:** a new config switch "Reduce motion" on the panel's device page (default off) for every native screen. With it, and at night: no Spring, blink, glance, bob, sway or nod; every pose change is a 150 ms crossfade; the level shows as halo brightness only (or eye height at night). States stay distinct by shape, icon and words.
- **No flashing:** levels go through the follower (attack 80 ms, release 300 ms), which passes nothing faster than about 3 changes per second; the halo's peak is a soft light under 30 % of white luminance at its centre, and fades over its whole area, so no level pattern can produce a flash in the WCAG 2.3.1 sense. No state blinks the backlight, inverts or uses red for the eyes.
- **Colour:** every state has its own shape, icon and words; colour only adds to them. Chip text is Text on Card, above 4.5:1.
- **Hearing:** the chip shows every state that has only a sound today (error tone, timer chime); the answer itself is spoken only (see [open questions](#open-questions)).

### Strings

| Key | English | Czech |
|---|---|---|
| voice.listening | Listening | Poslouchám |
| voice.listening_again | Listening again | Poslouchám dál |
| voice.thinking | One moment | Okamžik |
| voice.thinking_long | Still working on it | Ještě na tom pracuji |
| voice.announcement | Announcement | Oznámení |
| voice.timer | Timer finished | Časovač doběhl |
| voice.no_speech | I didn't hear anything | Nic nebylo slyšet |
| voice.not_understood | Sorry, I didn't get that | Tomu nerozumím |
| voice.failed | Something went wrong | Něco se pokazilo |
| voice.unreachable | Home Assistant is not reachable | Home Assistant není dostupný |
| voice.microphone_off | Microphone is off | Mikrofon je vypnutý |
| voice.microphone_failed | Microphone not working | Mikrofon nefunguje |
| voice.busy | Try again in a moment | Zkuste to za chvíli |

The Czech strings avoid past-tense verbs, which would give the assistant a grammatical gender. They go into the UI's string table, and the CI render fails on any clipped one.

## Feasibility on the panel

The UI draws in software today (tiny-skia into `wl_shm` buffers, [state of `wallview-ui`](../panel-ui.md#state-of-wallview-ui)), and it redraws and damages the whole 480×480 buffer per frame. The voice screen has to hold its frame rate on one Cortex-A35 core throttled to 816 MHz while the agent captures, streams and plays audio and `wallview-touch` reads touch. Approach: everything soft is rendered once, and a frame only copies, adds and fills small areas.

### Layers

| Layer | Made | Per frame |
|---|---|---|
| Backdrop | the base gradient, 480×480, at start | copied into the dirty rectangle (restores what the last frame drew) |
| Halo | two 8-bit alpha masks (core 210 px, outer 375 px across), blurred once at start | added onto the backdrop by a tight row loop: `out = backdrop + mask × k`, with `k` the colour × level × fade, 3 multipliers per frame; the colour can change continuously without re-rendering anything |
| Eye glow | one 8-bit mask of a blurred capsule (60 × 108 px plus 24 px of blur each side) at start, scaled only in height | added the same way, once per eye |
| Eye body | anti-aliased capsule path with a three-stop linear gradient | filled by tiny-skia, twice |
| Chip | text and icon, on change only | blitted once into its own rectangle, outside the dirty rectangle of the eyes |

Additive light on the dark backdrop needs no read of the destination buffer beyond the backdrop copy, and no runtime blur exists anywhere. The masks take about 0.2 MB.

### Budget per frame

At 60 fps on one core at 816 MHz. The numbers are estimates from the pixel counts, to be measured in [follow-up](#follow-up-slices) 4.

| Work | Pixels | Estimate |
|---|---|---|
| Backdrop copy into the dirty rectangle | at most 380 × 380 (halo states), 200 × 180 (eyes only) | 0.5 ms |
| Halo, two masks | 380 × 380 | 1.5 ms |
| Eye glows | 2 × 108 × 156 | 0.4 ms |
| Eye bodies | 2 × 60 × 108 | 0.6 ms |
| **Total** | at most 145 k pixels, 63 % of the screen | **about 3 ms typical; gate: worst frame under 8 ms** |

- The gate is stricter than the 12 ms of the other animations, because this screen runs while audio runs.
- **Damage:** the dirty rectangle is the union of the previous and the current bounds of the eyes and, while it changes, the halo; the UI sends exactly that to `wl_surface.damage_buffer` and keeps one dirty rectangle per buffer (three buffers rotate). cage uploads only the damaged part of a `wl_shm` buffer to the GPU, at most 580 kB per frame; to check in the measurement.
- **States without a halo** (Thinking, Error, the holds) keep a cached backdrop with the last halo, so their frames only touch the eyes' 200 × 180 px.
- **Static poses** (the holds after the motion settles) draw nothing: no frame callback is requested until a fact changes.
- **Pacing:** the UI draws when `wl_surface.frame` fires and stamps the frame with the presentation time; levels are interpolated to that time, so 31 level updates per second still give smooth 60 fps motion.
- **Priorities:** `wallview-ui` runs at nice 10; the agent's capture and playback and `wallview-touch` keep their priority. The UI never blocks on `ui.sock`: level lines are read without waiting, and a missed one means the follower keeps decaying.

### When frames are missed

| Mode | Enters when | What changes | Leaves when |
|---|---|---|---|
| 60 fps | default | everything above | – |
| 30 fps | 3 frames over 8 ms, or 3 missed vblanks, within 2 s | draws every second frame callback; all timing stays time-based | 10 s without a miss at 30 fps, and no thermal cap |
| Static | misses at 30 fps, the thermal cap (CPU limited and above 70 °C, [`wallview-os.md`](../wallview-os.md#thermal-protection)), or the agent reports audio under- or overruns during a run | one pre-rendered pose per state, changes are cuts, no level reaction | the next run, if none of the causes holds |

The listening chip and its removal are drawn on the state change in every mode, so the microphone indicator never depends on the frame rate.

### Agent facts over `ui.sock`

New facts and messages, in the style of the existing protocol (one JSON object per line, `type` set):

- **In the state snapshot**, a `voice` object (today only `streaming`, from #188):
  - `mode`: `off`, `button`, `home_assistant_wake_word`, `panel_wake_word`;
  - `streaming`: audio goes to Home Assistant now (exists in #188); the only source of the listening indicator;
  - `run`: a counter that changes with every run, follow-ups included;
  - `phase`: `idle`, `waking` (wake word heard or Listen accepted, until the first unmuted block), `listening`, `thinking` (from the end of the audio until the answer's first sample plays), `speaking`, `announcing`, `timer`;
  - `follow_up`: this run is a follow-up;
  - `outcome` with its `run`: `ok`, `stopped`, `error:no-speech`, `error:not-understood`, `error:failed`, `refused:off`, `refused:no-session`, `refused:microphone`, `refused:busy`; sent once when the run ends, so the UI holds the matching pose;
  - `audio_trouble`: a counter of capture overruns and playback underruns, for the static mode.
- **In `display`:** `dark_room` (the night palette, already planned in [`panel-ui.md`](../panel-ui.md#ui-and-agent)) and `reduce_motion` (the new switch).
- **Level lines**, `{"type": "voice_level", "run": 12, "in": 143, "out": null, "at": 812345}`:
  - `in`: the RMS of each 32 ms block sent to Home Assistant, after the gain, mapped −70 to −10 dBFS to 0–255; only while `streaming`; 31.25 lines per second;
  - `out`: the same for each 32 ms block of the answer, announcement or chime, stamped with the time it is heard (the time it was written to `aplay` plus the playback latency, measured once with the codec's loopback channel, [echo reference](../voice-assistant.md#echo-reference-164));
  - `at`: `CLOCK_MONOTONIC` in ms;
  - sent only while the UI has asked for them and only during a run; the socket's rate limit has to allow them. Levels are an envelope only (no samples), never logged and never leave the panel.
- **UI to agent:** `{"type": "voice_levels", "on": true}` when the voice screen shows and `false` when it leaves; `{"type": "voice_stop", "run": 12}` on a tap (the agent aborts the run without the error tone, stops playback, sends `VoiceAssistantAnnounceFinished` where Home Assistant waits for it, and logs `voice: stopped on the panel`).

## Follow-up slices

1. **Agent:** the `voice` facts, the level lines, `voice_levels` and `voice_stop`, `dark_room`, the "Reduce motion" switch; host tests and the Home Assistant simulation (`tools/voice/simulate-home-assistant.py`).
2. **UI, static:** the Voice screen in the screen manager (priority 4, table tests), one static pose per state and the chip in both languages, rendered by CI; this is also the static fallback mode.
3. **UI, motion:** frame-callback pacing, a dirty rectangle per buffer instead of full damage, the additive mask compositor, the level follower, the fallback ladder and a frame-time log; a host benchmark of every state at a fixed level pattern.
4. **Panel measurement** under the lock: worst frame time per state at 816 MHz during real runs, cage's CPU, audio overruns and underruns (none allowed), touch-to-photon on the dashboard right after the screen leaves, the output latency for `out`.
5. **Badge for Wake word in Home Assistant** (Jakub to decide): a transparent UI surface with an empty input region over the dashboard; a cage check that touches pass through and that the browser's frame rate does not drop.

## Open questions

- Show the recognised words or the answer as text under the eyes? It helps people who do not hear well, but anyone in the room can read it on the wall; the agent would also pass outside text through `ui.sock` (bounded fields). Not in this design.
- A tap stops the run: confirm.
- After a run started with the display off, go back to off after 10 s: confirm.
- The persistent badge in Wake word in Home Assistant mode.

## Way back

This is design only. Reverting its pull request removes the document and the prototype; nothing on the panel changes.

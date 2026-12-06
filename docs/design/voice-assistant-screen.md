# Voice assistant screen

Design of the native screen `wallview-ui` shows while someone talks to the panel's voice assistant ([`voice-assistant.md`](../voice-assistant.md)): it appears over the dashboard, visibly listens, thinks and speaks, and goes back to rest. Part of the [on-panel UI](../panel-ui.md) (#63) and of the voice work (#28); issue #191.

Status: design and prototype, not implemented. Prototype with every state and a simulated audio level, at the panel's 480×480 px: [`panel-ui/voice-assistant.html`](panel-ui/voice-assistant.html).

## Direction

Jakub's direction (2026-12-06): a character made of two glowing eyes on a dark background, glowing from cyan to violet, that appears when someone talks to the assistant and reacts to what is happening. His mood board showed four takes on it: rounded eyes with dark pupils and a white catch light; two bare vertical capsules with a cyan top and a violet bottom; glossy eyes looking sideways; and a large dim circle of a head around the eyes.

Reconciled with the WallView design system:

- **Bare capsules, no pupils.** The capsule is the logo's band shape (flat strokes with round ends, [`README.md`](README.md#logo)), it reads at 2 m, and it stays calm and premium rather than cartoonish. Without pupils the eyes never stare at someone in the room; gaze is shown by moving and squashing the whole pair.
- **Colours from the tokens.** The eye body is a vertical gradient from a light tint of Accent `#22D3EE` at the top to a light tint of Media `#8B5CF6` at the bottom (each mixed 40 % with Text `#F8FAFC`: `#78E3F4` to `#B79BF8`, with a near-white `#E8F6FF` band at 45 % of the height), the mood board's cyan-to-violet. The band moves to 60 % while listening (more cyan) and to 30 % while speaking (more violet), 300 ms Move, so the two also differ in where the eyes are brightest, which a grey-scale render shows. The glow around the eyes carries the state: Accent cyan while the microphone is open for a run, Primary `#0A84FF` while the panel thinks, Media violet while it gives sound out, Text secondary `#94A3B8` grey for errors and refusals. Shape and words carry the same meaning, so no state depends on colour alone.
- **No head outline.** The mood board's dim circle becomes the halo: a soft light behind the eyes that only exists while there is sound.
- **Background** is the tokens' base gradient (`background.base`) without its corner glows, so the halo is the only light on the screen. It is the same pre-rendered picture as the other native screens, minus the glows.

## Layout

All sizes in dp (1 dp = 1.5 px, [physical frame](../panel-ui.md#physical-frame)); the prototype is in px.

| Element | Geometry |
|---|---|
| Eye | capsule 40 × 72 dp (60 × 108 px), corner radius 20 dp |
| Eyes' centres | x = 120 and 200 dp, y = 140 dp; inner gap 40 dp |
| Eye glow | the eye's shape blurred twice and added: σ 12 dp at the glow alpha, σ 4.7 dp at 0.8 × it; glow alpha 0.7 (cyan, blue, timer violet), 0.75 (speaking violet), 0.5 (error and busy grey), 0.4 (unreachable grey), 0 (microphone off) |
| Halo | two radial layers centred on (160, 140) dp, multiplied by the halo intensity: core radius 60 dp, alpha 0.18 at the centre, 0.08 at half the radius, 0 at the edge; outer from 27 to 95 dp, alpha 0.09 to 0. It ends at 235 dp, above the chip |
| Status chip | centred, top at 236 dp, height 40 dp (48 dp for the one two-line string), pill radius 20 dp; icon 20 dp and label 16 dp Medium, line height 18.7 dp; Card `rgba(30, 41, 59, 0.66)` with a 1 dp Card line |
| Recognised words | in the chip's place: centred, width 280 dp, one line centred on the chip's centre (256 dp), two lines from 236 dp; 16 dp Regular (line height 22 dp) in Text secondary, in quotation marks |
| Badge | 24 dp circle, 8 dp from the top and right edges, `rgba(15, 23, 42, 0.7)`, microphone icon 14 dp in Accent at full opacity |
| Free | the top 60 dp and the bottom 36 dp stay empty, so nothing competes with the eyes |

The chip and the words are the only text. Status that has to be read from 2 m is 16 dp Medium with a shaped icon, as everywhere on the panel.

## Motion vocabulary

| Name | Curve | Used for |
|---|---|---|
| Enter | `cubic-bezier(0.2, 0.8, 0.2, 1)` | things appearing, the backdrop |
| Exit | `cubic-bezier(0.4, 0, 1, 1)` | things leaving, eyes closing |
| Move | `cubic-bezier(0.45, 0, 0.55, 1)` | gaze, nods, colour changes |
| Spring | `cubic-bezier(0.34, 1.56, 0.64, 1)` | eyes opening (about 10 % overshoot) |
| Halo follower | one-pole filter, attack 80 ms, release 300 ms | the halo's brightness |
| Eye follower | nearly critically damped spring, ω 20 rad/s, ζ 0.9 (no corner at the 32 ms steps, about 90 ms delay) | the eyes' height, width and bob |

- **Blink:** close 70 ms Exit, open 110 ms Enter, to 8 % of the height; only while listening or speaking. The first blink comes 2–4.5 s after such a state is entered, the next ones every 3.5–6 s at random. A blink that falls due while the eyes move (gaze, nod, lean, squint, raise, tilt, opening) waits until 60 ms after the move and is checked again every 300 ms. A blink that has started always finishes, also when the state changes.
- **Squash:** the eyes get wider as they get shorter: width × (1 + 0.12 × (1 − open × blink × raise)), kept within 0.94–1.12, so a 6 dp line is about 11 % wider than the open eye and a raise narrows it a little. Squints do not widen the eyes; the level-driven width change below comes on top.
- **Level mapping:** the agent sends the block RMS from −70 to −10 dBFS as 0–255. The UI maps the microphone's −54 to −12 dBFS and the answer's −46 to −10 dBFS to 0–1 and raises it to the power 1.35, so a room's noise (about −50 dBFS) stays near 0 and syllables reach the top; these are starting values, set in slice 4 from the panel's measured noise floor and answer level. The result drives two followers: the slow halo follower keeps the light calm, the faster eye follower lets the eyes show syllables. The eye follower takes the answer's level 50 ms ahead of the sound (its `at` is known before it is heard), so the eyes trail the sound by about 40 ms, under the 45 ms at which sound before picture is noticed (ITU-R BT.1359); the microphone's level cannot be had ahead. The bound on brightness changes is set by the halo's strength ([no flashing](#accessibility)), not by the filters.
- **Steps in sequence:** a step that follows another on the same eyes starts when that one ends in the current motion mode, so with Reduce motion (every step 150 ms) the steps neither overlap nor leave a pause. Loops (Thinking's glances, Timer's sway, Listening's breath) are timed from the state's entry, not from the clock, so they start the same way every time.
- Everything is time-based on the presentation clock, so a dropped frame shortens a step instead of slowing it.

## States

The UI picks the pose from the agent's voice facts ([below](#agent-facts-over-uisock)). Timings are measured from the fact arriving.

**How the screen opens** depends on what the run does, so the cyan listening look only ever starts with an open microphone:

- **Wake** (eyes open from 6 dp lines with Spring, cyan glow): only runs that open the microphone, that is `microphone` becoming `speech` (Listen accepted, wake word heard, a follow-up run).
- **Violet opening** (the same Spring, violet glow from the first frame): Timer and Announcement, which never open the microphone.
- **Cut in** (the eyes fade in with the backdrop, 180 ms Enter, already in their pose; no Spring, no cyan): Microphone off, Busy, Home Assistant unreachable, any error outcome, and Thinking or Speaking, when one of them is the first thing the UI sees of a run (a UI that reconnects in the middle of it).

When the screen already shows, every change morphs from the current pose. A run that starts while the screen is leaving reopens it from where everything is: the leave stops, its pending steps are dropped, and every value moves on from its current value (the eyes open from their current height, not from a line).

**Refusals while a run shows.** A refused Listen press (Off, no session, busy) usually comes while something already runs: a press in Home Assistant during an announcement, a timer or another run. It never replaces the run on screen: only the chip changes to the refusal's for 2 s (the listening chip still wins; recognised words that show are dropped, not brought back), and the run's pose, outcome, microphone and holds stay. The Microphone off, Busy and Home Assistant unreachable poses are used only when the screen was hidden.

| State | Trigger | Eyes | Glow and halo | Chip | Sound (agent, today) |
|---|---|---|---|---|---|
| Hidden | no run | not drawn; the UI's surface is unmapped and the dashboard shows | – | – | – |
| Wake | `microphone` becomes `speech` (phase `waking`) | the backdrop fades in (180 ms Enter); from 30 ms the eyes open from 6 dp lines to full height (320 ms Spring), centred. When the screen already shows with the eyes open (a follow-up, a wake word during an answer, a Listen press during an error's hold), an eyebrow raise instead: height up to 1.1 in 100 ms (Enter) and back in 160 ms (Move), while the pose goes back to the centre | eye glow from 0 to cyan 0.7 with the eyes | **microphone icon + "Listening"** at once ([privacy](#privacy-181)) | wake sound |
| Listening | phase `listening` | lean in: scale 1.06 (200 ms Move), which also moves each eye 2.4 dp outwards; the light band to 60 %; with the input level (eye follower) height +0–12 % and width −0–5 %; while the level is low a slow breath, height ±2 % over 3.6 s from the state's entry, fading out as the level rises, only while `microphone` is `speech` (it fades out with the level reaction in 200 ms when the microphone closes); blinks | halo cyan, intensity 0.25 + 0.75 × level; the outer layer also × (1 − 0.4 × f × (1 − level)), f being the listening halo's own fade, so it reaches 0.6 + 0.4 × level without a step | "Listening", from `microphone` | – |
| End of speech | `microphone` leaves `speech` (Home Assistant's end of speech, the panel's 1 s of quiet, 30 s cut) | a nod: down 6 dp (90 ms Enter) and back (160 ms Move). Thinking usually starts with it (the agent changes `microphone` and `phase` together); then the nod's way back is Thinking's rise | halo decays to 0 (200 ms Exit) | the listening chip is removed **on the next frame**, no fade | – |
| Thinking | phase `thinking` | gaze up: the pair rises to 14 dp above the centre (240 ms Enter, after the nod's dip when there is one) and squints unevenly, the left eye to 80 % and the right to 68 % (300 ms Move), a pondering look; then it looks from side to side in saccades: 250 ms after the state's entry it darts 14 dp to the right in 160 ms (Enter), holds (900, 800, 1000, 850 ms in turn), darts to 14 dp on the left, and so on; the eye on the side it darts to leads and the other follows 16 ms later; no blink | eye glow crossfades to Primary blue (400 ms Move); no halo | the recognised words for 3 s when they arrive; "One moment" after 4 s, "Still working on it" after 15 s; a Thinking chip that falls due while the words show waits until they have faded. With Reduce motion "One moment" comes after 1.5 s, and words that arrive after it are not shown, so the text changes at most once | – |
| Speaking | phase `speaking` (this run's answer audio only) | gaze back to the centre (240 ms Move); the light band to 30 %; with the output level (eye follower, 50 ms ahead of the sound) a bob: up 0–7 dp, height +0–15 %, width −0–6 %; blinks | eye glow and halo violet (glow 0.75), halo 0.15 + 0.6 × output level | none | the answer |
| Follow-up | a new `run` with `follow_up`, after the previous run's outcome `ok` | Wake from the speaking pose (the eyebrow raise, glow back to cyan, 300 ms Move), then as Listening | as Listening | **microphone icon + "Listening again"** at once | wake sound, always (#181) |
| Announcement | phase `announcing` (#189) | violet opening, then as Speaking with the output level | violet | speaker icon + "Announcement" | chime, then the message |
| Timer | phase `timer` | violet opening, then a gentle sway of the pair, 4 dp each way, 1 s period from the state's entry | violet glow 0.7, halo at a steady 0.3 | bell icon + "Timer finished" | chime three times |
| Error | outcome `no-speech`, `not-understood` or `failed` | eyes narrow to 36 % height (240 ms Enter) and from 140 ms tilt 15° (200 ms Enter) so their **outer ends droop** (the left eye turns counter-clockwise, the right one clockwise, as seen on the screen; an apologetic look); no shake. The tilt starts only once the eye is wider than tall (at 140 ms it is at 39 % height): tilted while still upright, the same rotation reads as the inner ends drooping, an angry look. Leaving the pose, the tilt goes back first, in 90 ms (Move), before the eye is taller than wide again; with Reduce motion in 150 ms, and the height starts to grow 100 ms after it | glow to grey 0.5 (300 ms Move), eye bodies to their grey tint; no halo | warning triangle in Warning `#F59E0B` + "I didn't hear anything" (no speech), "Sorry, I didn't get that" (not understood) or "Something went wrong." / "Try again" on two lines (failed) | the falling error tone |
| Home Assistant unreachable | outcome `unreachable`, or `refused:no-session` while the screen is hidden | cut in or morph: half open (50 % height), dim (60 %) | grey glow 0.4 | cloud with a slash + "Home Assistant is not reachable" | error tone |
| Microphone off | `refused:off` (Listen while the voice mode is Off) while the screen is hidden, the mode switched Off during a run, or outcome `refused:microphone` | cut in or morph: closed, 6 dp lines | none | microphone with a slash + "Microphone is off" or "Microphone is not working" | error tone where the agent plays one |
| Busy | `refused:busy` while the screen is hidden | cut in, then a short squint to 72 % (100 ms Enter) that settles at 82 % (140 ms Move) and holds, a patient look; eye bodies in their grey tint | grey glow 0.5 | clock icon + "Try again in a moment" | error tone |
| Exit | outcome `ok` or `stopped`, or a hold ran out | eyes close to 6 dp (140 ms Exit), the line fades (100 ms); the hide sequence starts with them ([leave](#over-the-dashboard)) | glow and halo out with the eyes | out with the eyes | – |

The tilt was disputed in review round 1; a render with the tilt raised to 30° settled it: the prototype's earlier `rotate(-side × tilt)` drooped the inner ends (an angry look), `rotate(side × tilt)` droops the outer ends of the narrowed eye.

**Holds** before Exit, counted from the outcome's `ended_at`: after an answer 500 ms, after Error and Microphone off 2.5 s, after Busy when it was shown 2.5 s, after Home Assistant unreachable 3 s, after an announcement 500 ms, after a timer 2 s, after `stopped` none. **A new `run`, or any phase other than `idle`, cancels a pending Exit**: the agent ends a run with its outcome and starts a follow-up run about 200 ms later, inside the 500 ms hold, so the screen goes from Speaking straight to the follow-up's Wake without leaving. An outcome is shown only while its hold lasts; one that arrives with an `ended_at` older than its hold (a reconnect) is ignored.

### Privacy (#181)

- **The listening chip is the microphone indicator.** It shows exactly while the agent's `voice.microphone` is `speech`, and only then: from the moment the agent accepts a run that will stream speech (a Listen press, a wake word, a follow-up run), through the microphone's settling, the wake sound and the 150 ms after it, until the speech stage stops (end of speech, the 30 s cut, an abort, a stop). Its icon is a microphone and its words say "Listening" or "Listening again". Wake shows it; Thinking, Speaking, Announcement, Timer and every error pose never do.
- `voice.streaming` from #188 is **not** the source: it is true in both stages, always true in "Wake word in Home Assistant", and true during the wake sound while zeros are sent.
- The chip is drawn at full opacity on the first frame after `microphone` becomes `speech`, and removed on the first frame after it stops being `speech`, without a fade (every other chip fades in over 150 ms Enter and out over 150 ms Exit), in every frame-rate mode. The UI derives it in one place from that fact alone; no phase, level or timer can show or hide it. `in` levels that arrive while `microphone` is not `speech` are ignored.
- **The badge** shows exactly while `microphone` is `wake`: audio goes to Home Assistant's wake word engine ("Wake word in Home Assistant"). It is drawn over the dashboard, the voice screen and the Clock screensaver alike, so it also shows during the holds of that mode, after the wake stream has restarted. **The wake stream runs only while the badge can be seen** (decided by default): while the display is off (screensaver Black, the Display light off in Home Assistant) the agent stops it, listens for a wake word on the panel when one is chosen, and otherwise hears no wake word until the display is on again; Voice status says "Wake word paused while the display is off". **Wake word on the panel** (#188) and **Button only** send nothing before a run, so they show nothing between runs.
- The indicator is a layer above every native screen, not part of the voice screen alone: if a prompt or the update screen wins over the voice screen while `microphone` is `speech`, the chip is drawn over that screen too.
- **The facts arrive at once.** Voice facts are pushed to the UI as events, not with the state snapshot's 1 s cadence ([delivery](#delivery)).
- **No audio is used before the UI has shown the indicator.** For every run the UI answers with `voice_shown` (the run and `speech`) once `wp_presentation` reports the first frame with the chip `presented` (not `discarded`). Until that arrives for this run, no captured block is sent, analysed or kept, including any pre-roll a wake word engine might hold: in a run a person started (a Listen press, a wake word) the agent may open and settle the microphone at once (Button only, 0.25 s) but drops its blocks, and in both wake word modes it sends zeros. **A follow-up run opens the microphone only after its own `voice_shown`**, nobody having pressed anything; an earlier run's answer never counts. The answer takes the fact's delivery, mapping the surface if it was hidden, one drawn frame at nice 10 and one or two vblanks: 50–150 ms, measured in slice 4. That is inside the 0.25 s of settling plus the wake sound, so it adds nothing to a Listen press; without the wake sound in a wake word mode, the first 50–150 ms after the wake word are zeros. The panel's 3.5 s no-speech window (`OPEN_MICROPHONE`) starts at the first block kept after `voice_shown`, so dropped blocks never shorten it.
- **Only the UI's own answer counts.** The agent accepts `voice_shown` and `voice_stop` only on a connection from the `wallview-ui` user (root clients may connect to `ui.sock` too), ties the confirmation to that connection, and starts the backlight sign only when that connection closes. When a fifth client connects, the oldest client other than the UI's is dropped.
- **No answer within 500 ms** (UI not running, UI `off`, WebKit mode, a stuck UI, a compositor without `wp_presentation` on the monotonic clock, where the UI answers on the frame callback that follows the commit instead): a run that a person started (a Listen press or a wake word) goes on with the **backlight sign**, and a follow-up run is not started: the conversation ends, logged as `voice: follow-up dropped, no indicator`. The same applies when the UI's `ui.sock` connection closes while `microphone` is `speech` (a UI crash): the backlight sign starts with the next 32 ms block. A UI that hangs keeps its last presented frame, which shows the chip; the UI heartbeat ([reliability](../panel-ui.md#reliability-and-updates)) restarts it.
- **The backlight sign**, the fallback that needs no UI: while `microphone` is `speech` without a confirmed chip, the agent first drops the backlight to 40 % of its level in one step (at the lowest step: raises it to 2.5 ×), so the change is seen at once, and only then sends audio; it then breathes between the two levels (1 s each way, Move), and goes back to the level at once when the speech stage ends. It is the same kind of signal as WebKit mode's Identify pulse, slow (0.5 Hz) and never a flash. With it the wake sound plays for every run, even with **Wake sound** off, and **Follow-up listening** acts as off. In **WebKit mode** and with the UI `off`, this is the only sign, so the screen never shows the microphone open without either the chip or the breathing backlight.
- **Wake word in Home Assistant without the badge.** The badge is confirmed the same way (`voice_shown` with `wake`, within 2 s of the mode starting, the UI connecting or the display coming on). Without it (WebKit mode, UI `off`, UI not running) the agent does not stream to Home Assistant's wake word engine: it listens for a wake word on the panel when one is chosen, otherwise it waits for Listen presses, and Voice status says "Wake word in Home Assistant needs the panel's screen". With the display off the same happens, and Voice status keeps "Wake word paused while the display is off" (above). A continuous stream with a continuously breathing backlight would not be usable.
- **The backlight stays on** while `microphone` is `speech`: Home Assistant's display off, the screensaver and the idle timer wait until the speech stage ends, so the chip cannot be hidden by a dark display.

### Over the dashboard

- **Appear:** the UI maps its surface without an opaque region and fades its backdrop from 0 to 100 % over 180 ms (Enter), so the dashboard dims away under the eyes instead of cutting; the buffer is translucent with premultiplied alpha during the fade ([pixel format](#pixel-format-and-compositing)). At 100 % it sets the opaque region, and the browser is occluded and gets no more frame callbacks ([display sharing](../panel-ui.md#display-sharing)), which keeps the CPU free for audio while the panel listens and speaks. This differs from the other native screens (one frame): a voice run is started by a person who expects a reaction, not by a fault.
- **Leave:** the standard hide sequence ([`panel-ui.md`](../panel-ui.md#display-sharing)) starts with the eyes' Exit: the UI clears its opaque region on the Exit's first frame and keeps drawing, so the browser draws its fresh frame unseen while the eyes close; once that frame is committed, and no earlier than 100 ms into the Exit, the backdrop fades out over 150 ms (Move) and the surface is destroyed. The "below committed" event the hide sequence waits for is not implemented in cage yet; the spike's median of 11–12 ms ([spike](../panel-ui.md#spike-results-cage-side-2026-12-05-pr-141)) is from unmapping to the browser's next frame, so this step is an estimate until slice 3. From the last answer sample to the dashboard: hold 500 ms + about 250 ms; from a tap, about 250 ms.
- **Display off:** while the display is off a black UI surface is mapped already. A wake word turns the backlight on (the agent does so today at `WAKE_WORD_END` and Listen); the backdrop is already black, so the eyes open directly from black and the dashboard is never seen in between. **After a run that started with the display off** (decided by default, below), the screen leaves to the dashboard as after any run, so the result of the command can be seen, at the brightness Auto brightness gives (its minimum in a dark room, as when a touch wakes the panel at night), and the display goes off again 10 s after the run ended instead of after the whole idle delay; a touch in those 10 s brings back the normal idle delay. The agent's idle timer does this. **A run that started over the Clock screensaver** goes back to the Clock when it leaves.
- **Screen manager:** a new screen **Voice** at priority 4, below Prompt, Update and Restart and above Identify, Info, Setup, Display off, Offline and the rest, shown while a run is in progress or an outcome is holding. Over the Offline screen it shows its pose and hands back to Offline when it leaves.

### Touch

- **A tap anywhere stops** the run and the screen leaves at once (decided by default): the eyes' Exit starts on the touch-up frame. Listening and thinking abort the run without the error tone, speaking stops the answer, an announcement stops and is reported finished, a timer chime stops; error and other holds are dismissed. The UI sends one `voice_stop` per run and ignores further taps until the screen has left.
- During a hold the run has already ended: a tap dismisses the hold on the panel and sends `voice_stop` for the ended run (unless one was already sent for it). The agent uses it only to cancel a follow-up of that run that has not started, so a tap after an answer ends the conversation and the microphone does not reopen; otherwise it ignores it.
- A touch that starts in the first 150 ms after the screen is mapped is ignored. A touch that began on the dashboard (the Listen tile that started the run) stays with the browser until it lifts (cage's implicit grab), so the guard only has to cover a second touch that lands as the surface appears.
- No other gestures. Touches never reach the dashboard while the screen is mapped (cage routes them to the UI's surface), including during the 180 ms fade-in.

### Night and dark room

In a dark room (Auto brightness at its minimum for 1 min, as for the [night clock](../panel-ui.md#display-off-screensaver-and-night)) the screen keeps the backlight where it is and uses the night palette:

- eye bodies at 40 %, their glow at 30 %, no halo, backdrop black;
- every chip and the recognised words at 60 % (the words in Text instead of Text secondary), so the microphone indicator and the error text stay clearly readable (Text on Card at 60 % over black: about 6:1);
- the same motion as in daylight (Reduce motion is its own switch): without the halo, the levels show only as the eyes' height, width and bob, and Thinking and Speaking keep their shapes and motion, which tell them apart without colour.

A voice run is the one exception to "no motion in a dark room": someone is talking to the panel, so it has to answer visibly.

### Accessibility

- **Reduced motion:** a new config switch "Reduce motion" on the panel's device page (default off) for every native screen. With it: no Spring, blink, glance, bob, sway, breath, nod, raise or squash; every pose change is a 150 ms Move transition without overshoot, and steps in sequence follow each other ([motion](#motion-vocabulary)). Poses keep their offsets, so Thinking (up 14 dp, 80 and 68 % height, blue) and Speaking (centred, violet) differ by shape as well as colour; "One moment" shows after 1.5 s of Thinking instead of 4 s. The level shows as halo brightness only; with the night palette as well (no halo), as the eye height, +0–3 %.
- **No flashing:** WCAG 2.3.1 counts a flash only when the relative luminance changes by 0.1 or more. The halo is kept below that: in the prototype, Listening from level 0 to full level changes no pixel outside the eyes by more than 0.064 (at the centre between the eyes; Speaking, violet, 0.023), so the level-driven light cannot flash at any rate. The eyes' level-driven height, width and bob change by 0.1 or more at most 4,700 px (Speaking; Listening 3,400 px), 2 % of the screen or about 110 mm²; WCAG counts a flash only where such changes together cover 0.006 sr (a quarter of a 10° field), which 110 mm² reaches only closer than 13 cm. Colour changes are single 300–400 ms transitions. Slice 3 checks the bound in CI from the sprites at full level and fails above 0.08; slice 4 repeats it in the panel's real pixel format with the dither. No state blinks the backlight, inverts or uses red for the eyes; the backlight sign breathes at 0.5 Hz.
- **Colour:** every state has its own shape, icon and words; colour only adds to them. Listening (leaning in, light band low, level in the height), Thinking (raised, unevenly narrowed, darting sideways) and Speaking (bobbing, light band high, no chip) also differ in a grey-scale render, by day and at night. Chip text is Text on Card, above 4.5:1.
- **Hearing:** the chip shows every state that has only a sound today (error tone, timer chime), and the recognised words show what the panel heard. The answer itself is spoken only.

### Recognised words

Decided by default: what speech-to-text heard (Home Assistant's `STT_END` text) shows under the eyes during Thinking and Speaking for 3 s (fade in 150 ms Enter, out 300 ms Exit), in the chip's place, in quotation marks (English "…", Czech „…“), at most two lines; a longer text is cut at the start with "…" so its end stays. It helps people who do not hear well and shows at once when the panel misheard. No answer text. An outcome or refusal chip replaces the words at once; only the Thinking chips wait for them. The words are visible to anyone in the room; they never show while the listening chip does, are never logged by the agent or the UI, and are dropped when they have been shown.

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
| voice.not_understood | Sorry, I didn't get that | Promiňte, tomu nerozumím |
| voice.failed | Something went wrong. / Try again | Něco se pokazilo. / Zkuste to znovu |
| voice.unreachable | Home Assistant is not reachable | Home Assistant není dostupný |
| voice.microphone_off | Microphone is off | Mikrofon je vypnutý |
| voice.microphone_failed | Microphone is not working | Mikrofon nefunguje |
| voice.busy | Try again in a moment | Zkuste to za chvíli |
| voice.badge (accessible name) | Microphone on for the wake word | Mikrofon zapnutý pro probouzecí slovo |

"/" is a line break; `voice.failed` is the one two-line chip. The Czech strings avoid first-person past tense, which would give the assistant a grammatical gender. They go into the UI's string table, and the CI render fails on any clipped one.

## Feasibility on the panel

The voice screen has to hold its frame rate on one Cortex-A35 core, at 816 MHz in the box and lower under the thermal cap, while the agent captures, streams and plays audio and `wallview-touch` reads touch. Approach: everything soft is rendered at build time, and a frame only adds pre-rendered light onto a cached backdrop in one pass over a small rectangle.

### Rendering (decided by default)

[`panel-ui.md`](../panel-ui.md#rendering) gives motion to the GPU presenter (femtovg) and keeps the software presenter to static screens. The GPU presenter does not exist yet (`wallview-ui` draws with tiny-skia into `wl_shm` buffers, [state of `wallview-ui`](../panel-ui.md#state-of-wallview-ui)), and the voice screen is wanted before it. Decided by default, pending Jakub: **this screen animates in software**, with glow sprites pre-rendered at build time and small dirty regions, under the gate below; `panel-ui.md` records the exception. When the femtovg presenter lands, the same layers become GL textures blended additively (`glBlendFunc(GL_ONE, GL_ONE)`) with the same parameters, and the screen moves to the GPU like the rest. To change the decision: keep slice 2 (static poses) and wait for femtovg before slice 3.

### Layers

| Layer | Made | Per frame |
|---|---|---|
| Backdrop | the base gradient (black at night), 480×480 RGBA, at start | read in the fused pass |
| Halo | two 8-bit alpha masks, core 180 px and outer 285 px across, built by a script at build time and installed with the fonts | added in the fused pass: `out = backdrop + core × k1 + outer × k2`, with `k` = colour × intensity × fade; the colour can change continuously without re-rendering anything |
| Eye glow | 8-bit masks of the blurred capsule, 60 px wide plus 48 px of blur each side, built at build time: 12 heights from 9 to 72 px (every 5–6 px, where the shape turns from a line into a capsule and no rows or columns are alike) and 5 more from 84 to 132 px (every 12 px); the outer 8 px of every mask are tapered to 0, so the dither cannot draw its edge. A frame blends the two masks nearest to the eye's height; the tallest eye, Listening at full level, is about 130 px. The glow keeps its 60 px width when the body leans in or is squashed (at most 11 px narrower than the body, a blink while leaning in, under a σ 18 px blur). The Error pose has its own pair, narrowed to 36 % and tilted ±15°, crossfaded in during the tilt | added in the fused pass, once per eye, from two masks |
| Eye body | none: a vertical gradient has one colour per row | a row loop: each row is one colour over a span whose two ends come from the capsule's circle equation with coverage anti-aliasing; at a tilt, the tilted capsule is filled with tiny-skia instead (error poses only, static after 340 ms) |
| Chip, words | text and icon with the existing text layout, on change only | blitted into their own rectangle; redrawn only on change, since nothing that moves reaches them |

No blur runs on the panel; the masks take about 0.6 MB.

### Pixel format and compositing

- **Draw straight into the `wl_shm` buffer** as `ABGR8888` (bytes R, G, B, A in memory, tiny-skia's order), premultiplied, so no conversion pass is needed. Today `copy_pixmap` (`ui/src/wayland.rs:314`) swizzles the whole buffer into ARGB8888 and forces alpha to 255, which makes a translucent fade impossible; the voice screen does not use it. If cage does not advertise `ABGR8888` in `wl_shm.format`, the screen uses `ARGB8888` with the swizzle folded into the fused pass.
- **One fused pass** over the dirty rectangle per frame: read the backdrop pixel, add the halo, the eye glows and nothing else, write once. Additions saturate at 255 per channel. During the fades the backdrop is scaled by the fade, and the result's alpha is `max(a, r, g, b)` so the premultiplied pixel stays valid where light is added onto a translucent backdrop (light makes the pixel more opaque, which is what it looks like).
- **A 4×4 ordered dither** on the added light against banding in the dark gradients. Slice 4 checks whether the panel's bus format is RGB666 (6 bits per channel), where banding is worse.

### Budget per frame

Estimates for one core at 816 MHz in scalar code, to be measured in [slice 4](#follow-up-slices):

| Work | Pixels | Estimate |
|---|---|---|
| Fused pass over the halo rectangle (backdrop read, two halo masks, two eye glows of two masks each, dither, write) | 285 × 285 = 81 k | 2–3.5 ms |
| Fused pass over the eyes only (Thinking, Error, the holds: no halo) | about 280 × 230 = 64 k; during a Thinking saccade about 320 × 200 | 1.5–2.3 ms |
| Eye bodies, row loop | 2 × 60 × 115 | 0.2 ms |
| Chip or words, on change only | up to 420 × 72 | 0.3 ms |
| **Fade frames** (11 at entry, 9 at exit): the whole buffer. The base gradient is vertical, so the faded backdrop is one colour per row, written without reading anything; the fused pass then runs over the eyes only | 480 × 480 = 230 k written, 64 k composited | 2–2.7 ms (2.7–3.7 ms at 600 MHz) |

**Gate**, replacing a wall-clock worst frame: p99 of the UI thread's CPU time per frame (`CLOCK_THREAD_CPUTIME_ID`) at most 6 ms with the CPU at 600 MHz; `wallview-ui` and cage together at most 30 % of one core during a run; zero capture overruns and playback underruns; all measured with **Wake word on the panel and echo cancellation on**, the heaviest audio load. The 30 % includes cage's upload of the whole buffer in fade frames (0.9 MB each) and the browser, which still draws during the fade-in until the surface is opaque. NEON in the fused pass is the first optimisation if the gate fails.

- **Buffers and damage:** two buffers alternate. Damage is relative to the previous commit, so each frame sends `wl_surface.damage_buffer` for this frame's rectangle (the union of the previous and the current bounds of everything that moved), and the buffer being drawn repaints the union of every rectangle damaged since it was last used: this frame's and the previous frame's. wlroots 0.19 uploads only the damaged rectangles of a `wl_shm` buffer.
- **cage's upload:** a Panfrost texture update can stall cage's thread, which also routes touch; slice 4 measures touch latency on the voice screen and right after it leaves.
- **Static poses** (the holds after the motion settles) draw nothing: no frame callback is requested until a fact changes.
- **Pacing:** the UI draws when `wl_surface.frame` fires and stamps the frame with the presentation time; levels are interpolated to that time (the eye follower's answer level to 50 ms after it), so 31.25 level updates per second still give smooth motion. Today's service loop (`ui/src/service.rs`) ignores frame events; slice 3 rewrites it.
- **Priorities:** `wallview-ui` runs at nice 10; the agent's capture and playback and `wallview-touch` keep their priority. The UI never blocks on `ui.sock`: lines are read without waiting, and a missed level line means the follower keeps decaying.

### When frames are missed

| Mode | Enters when | What changes |
|---|---|---|
| 60 fps | default at boot | everything above |
| 30 fps | the p99 CPU time over the last 2 s above 6 ms, or 3 missed vblanks within 2 s, not counting the backdrop's fade frames | draws every second frame callback; all timing stays time-based |
| Static | misses at 30 fps, the agent's `problems.overheating` (the CPU held at its minimum frequency for 60 s, the existing fact), or `audio_trouble` growing during a run | one pre-rendered pose per state, changes are cuts, no level reaction |

The mode holds for the rest of the boot and steps back up one level after 10 min without a cause, so it is not decided again from scratch for every run. The fades are left out of the count because they are the heaviest frames (the whole buffer uploaded while the browser still draws and the wake sound starts) and a transient there would otherwise hold 30 fps for 10 min; slice 4 measures them on their own, and if they miss vblanks they are drawn at 30 fps. Slice 3 checks whether cage offers `wp_alpha_modifier_v1`: with it the compositor fades the surface and the UI uploads no full buffer per fade frame. `audio_trouble` comes from the agent reading `arecord`'s and `aplay`'s stderr for every run (today only with echo cancellation, `voice/echo.rs`) and counting `overrun!!!` and `underrun!!!` lines. The listening chip, the badge and their removal are drawn on the state change in every mode, so the microphone indicator never depends on the frame rate.

### Agent facts over `ui.sock`

#### Delivery

Today (`agent/src/ui.rs`) the agent rebuilds the whole state once a second (`TICK`) into one deduplicated "latest" line, and each client thread looks at it only when its `poll` returns, at least once a second (`POLL_MS`): a voice fact reaches the UI 0–2 s late, and a phase shorter than a second can be lost. Messages from the UI are parsed and dropped. The change:

1. **A `voice` line of its own.** The voice facts leave the state snapshot: rebuilding the snapshot runs `iw` and `ip` as child processes and can scan Wi-Fi, far too slow and too heavy for every voice change. The voice thread builds the small `voice` line from its own state when `microphone`, `phase`, `run`, `mode` or the outcome changes, at the change itself and not at its 50 ms tick (#188), and publishes it into a second deduplicated "latest" slot next to the snapshot (a lock held only to swap a string; the voice thread never waits on a client). Each client thread polls its socket and its own `eventfd`; publishing a changed line in either slot writes to every client's `eventfd`, so the line goes out at once, and a client that connects gets both lines first. Target: at most 10 ms from the change to the line on the socket, checked by a host test. The snapshot keeps its 1 s tick.
2. **Events in a queue.** Lines that must not be merged (`voice_level`, `voice_heard`, `voice_outcome`, `voice_refused`) go into a bounded queue per client, 64 lines (about 2 s of levels); every push also writes to that client's `eventfd`, and the client thread writes the queue after the latest lines. There are two producers, the voice thread and the thread that handles the Listen button (`voice::listen()`, for `refused:no-session` and `refused:off`); both push under a lock held only for the push, never waiting on a client; a full queue drops its oldest level line, never an outcome or a refusal.
3. **Commands to the voice thread.** The client thread hands `voice_levels`, `voice_shown` and `voice_stop` to the voice thread over a channel (a new path; nothing reaches it today), with the connection's id, and only from a connection of the `wallview-ui` user ([privacy](#privacy-181)). The voice thread learns when that connection closes. The limit of 20 lines per second from a client stays, and exceeding it still disconnects the client; the UI sends a few lines per run.

#### Facts

The `voice` line, `{"type": "voice", ...}`:

- `mode`: the agent's own keys, `off`, `button`, `wake-word`, `panel-wake-word`;
- `microphone`: `speech`, `wake` or `null`, the only source of the chip and the badge ([privacy](#privacy-181)); in the agent, `speech` while `Pipeline::speech_starting()` or `streaming_stage() == Some("speech")`, `wake` while `streaming_stage() == Some("wake")`;
- `run`: a counter that changes with every run, follow-ups included; `follow_up`: this run is a follow-up;
- `phase`: `idle`, `waking` (the run accepted, until the first unmuted block), `listening`, `thinking` (from the end of the audio until the answer's first sample is heard), `speaking` (this run's answer audio only: not the wake sound, the error tone or a chime), `announcing`, `timer`;
- `outcome`: `{run, result, ended_at}` of the last run, also sent as a `voice_outcome` event; `ended_at` in `CLOCK_MONOTONIC` ms;
- `audio_trouble`: the counter of capture overruns and playback underruns.

`result` and where it comes from:

| `result` | Agent |
|---|---|
| `ok` | the run ended with an answer, including Home Assistant's spoken "Sorry, I couldn't understand that", which is an answer and shows as Speaking |
| `stopped` | `voice_stop` from the UI |
| `no-speech` | the panel's own decision, `no-speech` (nobody spoke within 3.5 s of the first kept block) |
| `not-understood` | `stt-no-text-recognized` (sound, but no words) |
| `unreachable` | `disconnected` (the Home Assistant connection went during the run) |
| `failed` | every other code: `stt-stream-failed`, `timeout`, `start-refused`, `intent-failed`, `tts-failed`, `incomplete` and the rest |
| `refused:microphone` | `microphone` (the microphone did not open or stopped) |

A refused Listen press is not a run's outcome: it comes as a `voice_refused` event, `{"type": "voice_refused", "result": "refused:busy", "at": 812345}`, with `refused:off` (voice mode Off) or `refused:busy` (a run or a sound already playing) from the voice session where it refuses the press today (`voice/session.rs`), and `refused:no-session` (no Assist subscription) from `voice::listen()` (`voice/mod.rs`), on the thread that handles the Listen button. With the mode Off and no session, no session can refuse the press, so `voice::listen()` sends `refused:off` itself (today it returns silently).

In `display`: `dark_room` (the night palette, already planned in [`panel-ui.md`](../panel-ui.md#ui-and-agent)) and `reduce_motion` (the new switch).

#### Event lines

- **`voice_level`** `{"type": "voice_level", "run": 12, "in": 143, "out": null, "at": 812345}`, one line per 32 ms block (31.25 per second), only while the UI has asked for them and only during a run:
  - `in`: the RMS of the block sent to Home Assistant, after the gain, −70 to −10 dBFS mapped to 0–255; only while `microphone` is `speech`;
  - `out`: the same for the block of the answer, announcement or chime that is heard at `at`, sent once `at` is at most 500 ms away, so the UI has it before it is heard (the eyes lead the sound by 50 ms) and keeps it until then. `aplay`'s pipe holds up to 64 kB (2 s), so the write time is not the time it is heard: the agent stamps each block with the time the first sample was heard plus the samples written before the block divided by the rate. The time the first sample is heard is the first write plus `aplay`'s start latency, measured once with the codec's loopback channel ([echo reference](../voice-assistant.md#echo-reference-164));
  - `at`: `CLOCK_MONOTONIC` in ms.
  Queued `out` levels are dropped when the phase leaves `speaking` or `announcing` or when `run` changes. Levels are an envelope only (no samples), never logged and never leave the panel.
- **`voice_heard`** `{"type": "voice_heard", "run": 12, "text": "…"}`: the `STT_END` text, at most 200 bytes of UTF-8 (cut at a character boundary, the start replaced by "…"), sent once and only while the voice screen shows, never logged or stored.
- **`voice_outcome`**: the outcome above, once per run.
- **`voice_refused`**: a refused press, above.

#### UI to agent

- `{"type": "voice_levels", "on": true}` when the voice screen shows, `false` when it leaves.
- `{"type": "voice_shown", "run": 12, "microphone": "speech"}` once the first frame with the chip has been `presented` (`wp_presentation`; without it, the frame callback after the commit); `"microphone": "wake"` with `run: null` for the badge. The agent waits for it before using the microphone ([privacy](#privacy-181)).
- `{"type": "voice_stop", "run": 12}` on a tap, once per run: during a hold it only cancels that run's pending follow-up ([touch](#touch)); otherwise the agent aborts the run without the error tone, stops playback, sends `VoiceAssistantAnnounceFinished` where Home Assistant waits for it, and logs `voice: stopped on the panel`.

## Follow-up slices

1. **Agent:** the `ui.sock` delivery (wake on change, event queues, the command path), the `voice` facts, the event lines, `voice_shown` before the microphone, the backlight sign and the backlight kept on, `voice_stop`, the overrun and underrun count, `dark_room`, the "Reduce motion" switch; host tests and the Home Assistant simulation (`tools/voice/simulate-home-assistant.py`), including a run where the UI never answers.
2. **UI, static:** the Voice screen in the screen manager (priority 4, table tests), one static pose per state, the chip, the words and the badge in both languages with `voice_shown`, rendered by CI; this is also the static fallback mode.
3. **UI, motion:** a new service loop driven by frame callbacks (today's ignores them), `ABGR8888` drawn in place, the sprites built at build time, the fused pass, damage per buffer, the halo and eye followers, the fallback ladder and a frame-time log; a host benchmark of every state at a fixed level pattern, and the CI check of the halo's luminance bound.
4. **Panel measurement** under the lock: the gate (CPU time per frame at 600 MHz, UI and cage CPU, overruns and underruns) during real runs with Wake word on the panel and echo cancellation on; touch latency on the voice screen and on the dashboard right after it leaves; the panel's bus format (RGB666 or not); `aplay`'s start latency for `out`; the room's noise floor and the answer's level for the level mapping; the fade frames on their own.
5. **Badge for Wake word in Home Assistant:** a transparent fullscreen UI surface with an empty input region over the dashboard, damaging only the badge; a cage check that touches pass through, and of the GPU's frame time, since cage blends the transparent layer over every browser frame.

## Decided by default

The coordinator's defaults while Jakub has not decided (2026-12-06). Each is easy to change and touches only the parts named.

| Decision | Default | To change |
|---|---|---|
| How the screen draws | software, pre-rendered sprites, small dirty regions; GPU later through femtovg | stop after slice 2 and wait for femtovg ([rendering](#rendering-decided-by-default)) |
| Text under the eyes | the recognised words for 3 s; no answer text | drop `voice_heard` and the words layer, or add the answer the same way |
| A tap during a run | stops it | ignore taps; `voice_stop` stays for Home Assistant |
| After a run that started with the display off | the dashboard at Auto brightness, then display off 10 s after the run ended; from the Clock screensaver back to the Clock | another delay in the agent's idle timer, or stay black |
| Wake word in Home Assistant | a persistent badge; the mode streams only while the badge can be seen, so not while the display is off | accept streaming with the display off as a known gap of #181, or drop the mode's stream without the UI only |
| Without the UI (WebKit mode, UI off) | the backlight sign, the wake sound forced on, no follow-up runs | the backlight sign is the minimum the #181 rules allow |

## Way back

This is design only. Reverting its pull request removes the document, the prototype and the pointers; nothing on the panel changes.

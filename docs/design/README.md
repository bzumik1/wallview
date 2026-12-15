# WallView OS – design

Design system for smart home wall panels: minimal, modern, touch-first. It serves two surfaces on the same 480×480 px, 72 mm screen: the dashboard in Home Assistant (`frontend/`, [`ha-dashboard.md`](../ha-dashboard.md)) and the native screens of `wallview-ui` ([`panel-ui.md`](../panel-ui.md)).

![WallView OS banner](logo-banner-dark.jpg)

## Design tokens

[`tokens.json`](tokens.json) is the single source of every colour, size and timing below; one-off timings of single animations stay in their spec. Where this page, a mockup or the code differ from it, the file wins and the other is fixed.

- The dashboard turns every `color` entry into a CSS custom property (`--wv-<name>`) in the stylesheet that `frontend/src/tokens.ts` builds when the bundle loads; CI rebuilds the bundle and fails when the committed one differs. Each hex colour also gets `--wv-<name>-rgb` (its channels), so a tint is written `rgba(var(--wv-<name>-rgb),alpha)`; the background (gradient and glows), the pressed overlay (`--wv-pressed`) and the Disabled opacity (one rule from `state.disabled.opacity`, which also dims the offline page) are generated from the file too. A test (`frontend/test/tokens.test.ts`) fails on any colour literal in `frontend/src` (a hex, any CSS colour function other than `rgba(var(--wv-<name>-rgb),…)`, interpolated ones included, a named colour in a colour property, an SVG attribute, a `.style.<property> =` write (`cssText` included) or a `setProperty()` call, also after a quoted `url(…)`, and any `color-mix()` or `light-dark()`), on any `var(--wv-<name>)`, a dynamic name included, that neither `tokens.json` nor the dashboard defines, and on any length in `border-radius` or its longhands, `var()` fallbacks included, that is not a `radius.dashboard` value, half the element's shorter side or `50%`, except the one-offs it lists. The colour one-offs are the blinds illustration in the cover details; the colour wheel, colour field, dial halo, swatches, colour-temperature presets (warm, neutral, cool: they show the light's colour, so the warm one stays a literal although it equals `heat-pale`) and white knob of the light details; the album-art placeholder and the white volume knob of the media details; and `tokens.ts`'s own `rgba()` generator, which refuses anything but a six-digit hex. The radius one-offs are the media volume fill (3), the editor preview's screen and its mark label (8) and the lazy-load placeholder (12). Type sizes, spacing, the clock block, the tint alphas and the other state opacities are copied by hand and not checked.
- `wallview-ui` keeps its colours, clock and date size, weight, tracking and positions, and background (gradient and glows) as constants in `ui/src/screens.rs`; a unit test compares each with `tokens.json`, and another fails on any six-digit colour literal in `ui/src` that is not a token, so changing one without the other fails CI. Its radii, spacing, type sizes and tint alphas are literals in the drawing code and not checked; the logo's gradient stops come from `tools/logo/make-logo.py` and are the only colour literals outside the tokens; they are not compared with that script. Colours in `ui/src` are written as `0xRRGGBB` `u32` constants, which is what the test finds.
- The mockups in [`panel-ui/`](panel-ui/) and [`ha-dashboard/`](ha-dashboard/) (mockups and prototype) copy the colours into CSS variables by hand; use the token's hex, never a near neighbour.

Sizes are in dp: 1 dp is one CSS px of the 320×320 dp layout, 1.5 physical px or 0.225 mm. Contrast ratios below are WCAG 2 ratios on `surface` `#0F172A`.

## Colour tokens

Dark theme only.

| Token | Hex | Use | Contrast |
|---|---|---|---|
| `primary` | `#0A84FF` | accents: active icons, links, focus rings, selection outlines, light tints; never as a solid fill behind text (the one exception, approved by Jakub on 2026-12-15: the analog screensaver clock's blue face, with `surface` numerals and date at 4.9:1, see [Analog clock](../panel-ui.md#analog-clock)) | 4.9:1 |
| `primary-light` | `#5AC8FF` | text in the accent colour (the active setup step) | 9.5:1 |
| `primary-dark` | `#003DFF` | the logo and the background's second glow | – |
| `primary-fill` | `#0066D6` | every filled control with white text: active segment, Auto on, slider fills, primary buttons (white on it 5.4:1; on `primary` only 3.7:1) | – |
| `safe-fill`, `safe-text` | `#E2E8F0`, `#0F172A` | the safe choice of a prompt (Deny, Cancel), so blue never means "do it" in one place and "don't" in another (14.5:1) | – |
| `surface` | `#0F172A` | the screen's base colour, under the background gradient and glows | – |
| `elevated` | `#1E293B` | cards and controls on the native screens | – |
| `border` | `#2E3A4D` | 1 dp card and control borders, list hairlines | 1.6:1 |
| `text` | `#F8FAFC` | primary text | 17.1:1 |
| `text-2` | `#A3B1C6` | secondary text: dates, labels, values that are not the point of the screen | 8.2:1 |
| `text-3` | `#8291A7` | tertiary text: steps still to come, the (i) icon, chevrons (4.6:1 on `elevated`) | 5.6:1 |
| `neutral` | `#94A3B8` | tints and lines: the dashboard's card line at 22 %, neutral strips at 12 %, hatching at 14 %; as text only for the unavailable Wake word segment (5.7:1 on the segment control) | 7.0:1 |
| `accent` | `#22D3EE` | the current-step dot, the background's third glow | 9.9:1 |
| `success` | `#22C55E` | done steps, success marks | 7.8:1 |
| `warning` | `#F59E0B` | icons and tinted fills of states that recover by themselves (no Wi-Fi, no Home Assistant) | 8.3:1 |
| `warning-text` | `#FBBF24` | text of those states on the native screens (the dashboard still uses `warning` for its warning values, 8.3:1) | 10.7:1 |
| `warning-pale` | `#FDE68A` | pale amber text over amber or neutral tints and controls: "Not saved" in the control centre, the voice status strip, the dashboard's amber banner; over a `primary-fill` control only as a glyph (4.4:1, enough for a graphic, not for text) | 11.8:1 on `elevated` |
| `error` | `#EF4444` | borders and tints of failures that need the person, such as something they entered that did not work | 4.7:1 |
| `error-text` | `#F87171` | text of those failures | 6.5:1 |
| `error-pale` | `#FCA5A5` | text over red tints and fills: the muted microphone, the "Microphone off" strip, a prompt's destructive button | 7.3:1 on `error` at 24 % |
| `error-fill`, `error-edge` | `#3A1518`, `#7F1D1D` | a prompt's destructive button and its border | `error-pale` on it 8.5:1 |
| `step-ring` | `#3A475B` | the ring of a setup step still to come | – |
| `muted-fill` | `#334155` | the volume fill while the media player is muted | – |
| `grabber` | `#566680` | the chevron over Close at the foot of the control centre | – |
| `warm`, `heat`, `media` | `#FBBF24`, `#F97316`, `#8B5CF6` | dashboard states: a light on, heating, media playing | – |
| `heat-pale`, `media-pale` | `#FDBA74`, `#DDD6FE` | icons and text over a heating or playing tint: a tile's icon, the climate details' heating action, mode and row | – |
| `card`, `card-line` | `rgba(30, 41, 59, 0.66)`, `rgba(148, 163, 184, 0.22)` | dashboard cards over the background | – |

`text-2` was `#94A3B8` until December 2026; it is lighter now on both surfaces because its 13–14 dp text is read from arm's length and status lines from about 1–1.2 m on a 72 mm screen ([Typography](#typography)), and `#94A3B8` stays as `neutral` for tints. Amber or red follows one rule: amber for what recovers by itself, red only for what the person entered or must act on.

### Night

In a dark room (the light sensor at or below 1 lx for 1 min, [Night](../panel-ui.md#night)) the night clock, the Offline screen and the control centre are to use the `night` palette (specified, not implemented yet; the agent sends the dark-room fact): black instead of the background, no glow, no motion, text at about 40 %. Prompts stay in the day palette. Setup, Info and Update have no night roles yet (their step, progress, success and accent colours); they stay in the day palette until those roles are designed and added here.

| Token | Hex | Use |
|---|---|---|
| `background` | `#000000` | night clock, night Offline |
| `sheet`, `control`, `line` | `#05080F`, `#0B1220`, `#1A2333` | control centre sheet, its controls and their borders; value chips' border |
| `text` | `#8A94A6` | control centre text (6.6:1 on the sheet) |
| `text-strong` | `#C3CDDC` | the active segment, slider icons and values over a fill (7.2:1 on `fill`, 12.5:1 on the sheet) |
| `text-ambient` | `#69788F` | clock, date and status, only on `background` black (4.7:1; on the sheet it would be 4.47:1 and on a control 4.18:1, both under 4.5:1, so the control centre uses `text`) |
| `unavailable` | `#7F8A9C` | the unavailable Wake word segment |
| `icon`, `icon-quiet` | `#6B7588`, `#4D5B70` | the (i) icon on the sheet; on black (3.1:1) |
| `fill`, `fill-edge` | `#1E3A5F`, `#3D6A9E` | filled controls and their 2 dp edge |
| `muted-fill` | `#182233` | the volume fill while muted |
| `grabber` | `#4E5E74` | the chevron over Close (3.0:1) |
| `warning`, `warning-icon`, `warning-strip` | `#C9A35A`, `#9A6A16`, `#241A08` | warning text, warning icons on black, the voice status strip |
| `error-fill`, `error-edge`, `error-strip`, `error-text` | `#4A1A1E`, `#7F1D1D`, `#2A1012`, `#E5A3A3` | the muted microphone and its border, the "Microphone off" strip, their text |
| `logo-opacity` | 0.4 | the logo on night screens |
| `dashboard-dim` | 0.25 | the dashboard under a moving control centre; the open one covers it |

### States

| State | Look |
|---|---|
| Pressed | white overlay at 10 % (night 6 %) over the control's shape until the gesture is decided ([Control centre](../panel-ui.md#layout)); the dashboard uses 8 % with its own timing ([Interaction](../ha-dashboard.md#interaction)). |
| Pending | 60 % opacity while a value set on the dashboard waits for Home Assistant. The one exception to the 4.5:1 rule: for that moment (until Home Assistant confirms, normally under a second) `text-2` text on a card (labels and text values) drops to about 3.4:1, while the value itself in `text` keeps about 6:1. |
| Disabled | 45 % opacity, no pressed state, for a control that does nothing when tapped. A disabled control also takes no touch, and so does everything dimmed with it. Applied once: a disabled control or a pending value inside something already dimmed for the same reason (the dashboard's tiles and overlay controls while offline, the controls of an unavailable entity's details) is not dimmed again, and the Pending 60 % does not apply on top. The one exception is a hold button that has finished its hold (a lock's or a door's), which stays at full opacity while its command runs. A control that is unavailable but explains itself when tapped (the Wake word without a model) stays readable instead and carries an "open elsewhere" arrow. |

## Typography

Inter (OFL), bundled locally: subset for the dashboard (`tools/fonts/subset-inter.sh`), static instances for `wallview-ui` (`tools/fonts/inter-static.py`, with a digits-only ExtraLight instance for the analog clock's numerals). One scale for both surfaces, compact for 320 dp:

| Role | Size dp / weight |
|---|---|
| Clock | 88 / Light, tracking −3, top edge at 4 dp |
| Display values | 60, 44, 26; tile values 26 / Semibold |
| Title | 22 / Semibold |
| Heading | 18 / Semibold |
| Body | 16 / Regular; status lines 16 / Medium |
| Secondary | 14 / Regular or Medium |
| Minimum | 13 |

Numbers use tabular figures. No text below 13 dp or under 4.5:1 against what is behind it.

Viewing distance sets the sizes in three tiers (cap height of Inter about 0.73 of the size, 1 dp 0.225 mm):

| Read from | What | Cap height |
|---|---|---|
| arm's length, 0.5–0.7 m | 13–14 dp secondary text: labels, hints, values beside a control | 2.1–2.3 mm |
| about 1–1.2 m | 16–26 dp body, status lines and tile values, 20 dp icons | 2.6–4.3 mm |
| 2–3 m | 44–88 dp numerals (the clock, display values), 48–56 dp status badges and shaped icons | 7–14 mm |

So a state seen from across the room is never told by small text or a colour dot alone (colour-blind safe).

## Shape and space

| Token | dp | Use |
|---|---|---|
| `radius.native.card`, `radius.native.button` | 14 | cards and banners; prompt buttons, sliders, segment controls |
| `radius.native.control` | 10 | elements 4 dp inside a card or control (active segment, Auto chip, language pill), concentric with 14 |
| `radius.dashboard.tile` | 20 | dashboard tiles and the editor's mark around a tile |
| `radius.dashboard.large` | 18 | detail buttons, the Home card's status slot, the album art, the editor's add button |
| `radius.dashboard.small` | 16 | compact tiles, the Home card's scenes, climate modes, the cover window and door, room buttons, colour swatches |
| `radius.dashboard.button` | 14 | tile action buttons, the page bar's title button, tilt buttons |
| `radius.dashboard.pill` | 22 | pills, chips, the power and colour buttons |
| `space.margin` | 12 | screen edge to cards |
| `space.text-margin` | 16 | screen edge to free text |
| `space.card-padding` | 12 | inside cards |
| `space.gap` | 8 | between cards and between controls |
| `space.bar` | 52 | the dashboard's top bars (pages and overlays) |
| `space.dots` | 32 | the touch strip of the dashboard's page dots at the bottom |
| `space.touch` | 44 | smallest touch target |
| `space.opposite-actions` | 12 | between two buttons with opposite effects |
| `space.edge-gesture` | 8 | top strip that belongs to the control centre's pull |

Fully round shapes (dots, progress bars) use half their height and are not on the scale.

## Motion

| Token | Value | Use |
|---|---|---|
| `frame-ms` | 16.7 | every animation is time-based and locked to the 60 Hz vblank |
| `enter-ms`, `enter-easing` | 200–400, ease-out | entrances |
| `move-easing` | ease-in-out | movement |
| `step-ms`, `check-ms`, `error-ms` | 250, 300, 200 | a setup step collapses, its check mark draws, an error border fades in |
| `prompt-ms` | 200 | a prompt slides up |
| `digits-ms` | 250 | changing clock digits cross-fade |
| `to-dashboard-ms` | 150 | a native screen fades out over a freshly drawn dashboard |
| `sheet-open-ms`, `sheet-close-ms`, `sheet-easing` | 220, 150, cubic ease-out (`cubic-bezier(0.333, 1, 0.667, 1)`: the exact curve `cubic-bezier(1/3, 1, 2/3, 1)`, which is 1 − (1 − t)³, rounded to three decimals) | the control centre settles |
| `loops-for-s` | 120 | loops stop after the first 2 min of a state |
| `pixel-shift-px` | 4 | long-shown screens shift against image retention |

The rules behind them (one moving element per screen, calm states, degrade to cuts) are in [Motion](../panel-ui.md#motion).

## Surfaces and effects

- Background: static, a vertical gradient around `surface` with three soft glows, from `background` in the tokens; `wallview-ui` renders it once as a picture, dithered at 480×480 px, and the dashboard draws the same gradient and glows with CSS (whether it needs a dithered picture too is left to the [prototype](../ha-dashboard.md#prototype-first)), so neither change is seen.
- Glass: translucent cards over that background, no live `backdrop-filter`.
- Glow: pre-rendered and used sparingly; nothing glows in motion except the logo's breathing and Identify's border, nothing glows at night.

## Logo

The approved WallView OS logo is a blue "W" made of overlapping bands.

![Logo mark](logo-mark.png)

The vector logo is four bands (two down-strokes in front, the dark up-stroke behind them, the right up-stroke under the middle band) with flat rounded tops and round bottoms. `tools/logo/make-logo.py <dir>` generates it from the band geometry and two palettes: `logo.svg` (the approved colours), `logo-alt.svg` (the same bands shifted towards turquoise and indigo) and `logo-glow.svg` (the logo blurred, with a margin for the blur). The kiosk files in `buildroot/board/wallview/rootfs-overlay/usr/share/wallview/` are its output.

The Home Assistant logo is not used anywhere in the WallView UI or firmware; a home icon or the WallView logo is used instead.

Rejected earlier concept (frame with a wave), kept for history only:

![Rejected logo concept](concepts/logo-frame-wave-rejected.png)

## Boot screen

Static logo from U-Boot and the kernel, then an animated logo in Cog, then a crossfade to the dashboard (see the plan, phase 4).

Animation (chosen 2026-11-27, "breathing"): the logo stands still while a blurred copy of it and a wide blue halo behind it breathe in and out (opacity 0.1 to 0.9, period 3.2 s), and the bands slowly cross-fade into the alternative palette and back (opacity up to 0.7, period 6.4 s). Only opacity changes, so every layer is painted once and the compositor only blends. The frames are locked to 60 fps (Jakub, 2026-11-27): each keyframe interval is 0.1 s (breathing) or 0.2 s (colours) with `steps(6)` or `steps(12)`, so a value changes exactly every 16.7 ms, once per display refresh at 60 Hz; 30 fps would be `steps(3)` and `steps(6)`.

![Boot screen](boot-screen.png)

## Voice assistant screen

Two glowing capsule eyes, cyan to violet, that appear over the dashboard while someone talks to the assistant: [`voice-assistant-screen.md`](voice-assistant-screen.md), prototype in [`panel-ui/voice-assistant.html`](panel-ui/voice-assistant.html).

## Design kit

The first visual direction (2026-11), kept for its mood: components, cards and example screens. Its type scale and some colours are for a larger dashboard and are superseded by the tokens above.

![WallView OS UX design kit](design-kit.png)

## Principles

| Principle | Meaning |
|---|---|
| Clarity | minimum distraction |
| Speed | one-tap control |
| Overview | state is always clear |
| Elegant simplicity | premium, timeless look |

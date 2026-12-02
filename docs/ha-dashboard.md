# Home Assistant dashboard

Design of the dashboard people use on the panel: the WallView look, own lightweight cards, a strategy that builds the screens from Home Assistant areas, and a full-screen kiosk page without Home Assistant's toolbar. It is phase 4 of the [project plan](plan/plan.md#ui-in-home-assistant-decided). The screens that must work without Home Assistant (boot, setup, offline, update, screensaver) are native and described in [panel-ui.md](panel-ui.md) (PR #64).

Status: design reviewed until no findings remained (Home Assistant frontend, web performance on Cortex-A35, small touch-screen UX); implementation in progress (PR #75). Mockups of every screen at the panel's full 480×480 px: [`design/ha-dashboard/mockups.html`](design/ha-dashboard/mockups.html). Issue #68.

## Decisions

Jakub left the detailed design to the implementing team (2026-12-02). The team decided the look and concept with the three reviewers:

| Question | Decision | Why |
|---|---|---|
| Tiles per room page | four (2×2, 144×112 dp); six (2×3) only as a strategy option | values stay 26 dp, blinds keep their buttons, every target is ≥ 44 dp |
| What a tap on a tile does | the tile's main action, details behind "⋯" ([tile rule](#tile-rule)) | the panel replaces wall switches; one rule for guests and children |
| Rooms with more things than fit | the main light keeps its tile, the other lights (then blinds) merge into a group tile; a second page only when the room still overflows | one tap for the main light, no long page chains |
| First page | clock page continuous with the native offline screen, home values, status slot, scenes | the first glance answers "what time, is anything on or open" |
| Getting to a room | swiping plus the room index behind the room title and the dots; the panel's own room right after Home | 12–16 pages are too many for swiping alone |
| Back to the first page | after 2 min without a touch, instantly, overlays except the intercom close (settable per panel) | the panel rests where the household expects it |

Technical (settled by the review rounds):

| Question | Decision |
|---|---|
| Where the kiosk shows it | a full-screen panel of the WallView integration that renders a Lovelace dashboard's configuration ([why](#why-a-panel-and-not-a-plain-dashboard)) |
| Distribution | inside the WallView integration, no separate HACS repository |
| Theme | tokens built into the cards and the panel; Home Assistant's own dialogs in its default dark theme, selected once for the kiosk user; a theme file for the rest of Home Assistant as an option |
| Swipe paging | native horizontal scrolling with scroll snapping, measured on a static prototype before implementation ([prototype](#prototype-first)) |
| Cards inside the panel | WallView cards only in this version |

## Physical frame

- Display 480×480 px, 72 mm wide (6.67 px/mm). Both engines lay the page out at **320×320 CSS px with `devicePixelRatio` 1.5** (Chromium through its default zoom of 150 %, WebKit through its device scale). This is a contract with the Chromium thread (#60, agreed in #7) and the on-panel UI (#63): **1 dp = 1 CSS px = 1.5 px = 0.225 mm**.
- Geometry uses even dp values only (12, 8, 44, 112, 144…), so every edge lands on a whole device pixel.
- Touch targets at least 44 dp (66 px, 9.9 mm) in both directions, at least 12 dp between targets with opposite actions; main buttons 56–72 dp.
- Home Assistant sees a narrow screen (under 870 CSS px): its sidebar is a closed drawer, its dialogs open full screen.
- The kiosk disables pinch zoom, overscroll navigation, pull-to-refresh and touch drag-and-drop (Chromium thread); its overlay scrollbars are hidden by the page (`scrollbar-width: none`).

## Look

- Colours from the [design kit](design/README.md#colour-tokens), dark only. Derived tokens for state: lights on `#FBBF24` (warm), heating `#F97316`, media `#8B5CF6`; blinds open and selections Primary `#0A84FF`; locked, done and confirmations Success; warnings Warning; errors Error.
- Cards: Elevated at 66 % over the background (`rgba(30, 41, 59, 0.66)`), a 1 px line `rgba(148, 163, 184, 0.22)`, radius 20 dp (16 dp for small elements). Read-only values are flat (no card fill), so they never look like buttons.
- Glass: one static background picture (soft blue light at the bottom edges over Surface), pre-rendered and dithered at 480×480, the same picture as `wallview-ui`'s. No `backdrop-filter`, no live blur, no animated background.
- Glow: only a static gradient inside a tile whose thing is on (warm for a light, blue for open blinds, violet for playing media) and the halo behind the dimmer value. Nothing glows in motion.
- Type: Inter, one scale shared with `wallview-ui`: 13, 14, 16, 18, 22 dp for text, 26, 44, 60 and 88 dp for display values. 13 dp is the floor. Clock 88 dp Light (as the native offline clock), tile values 26 dp Semibold, room temperature in the bar 18 dp Semibold in Text colour, tile names 16 dp Medium. Numbers use tabular figures and the locale's formatting.
- Icons: own line icons in the design kit's style (24 dp grid, 2 dp stroke) for domains and device classes, 36 dp circles on tiles; an icon set on an entity in Home Assistant (`mdi:…`) is shown through `ha-icon` in a fixed box.
- WallView's own screens never show the Home Assistant logo; empty and error states use the WallView logo or a home icon. Home Assistant's launch screen (before its frontend starts) and its "Connection lost" toast are not WallView's; the native screens cover the first ([load](#load-reload-and-reconnect)).

### Shared design tokens

The offline screen of `wallview-ui` and the Home page replace each other without a jump: the same background picture, the same clock (88 dp Light, centred, top edge at 4 dp), date line and value chips in the same places. One token file, [`design/tokens.json`](design/tokens.json) (colours, type scale, radii, spacing, clock block, background picture), is read by `wallview-ui` at build time and turned into the dashboard's CSS custom properties at build time. Agreed in #7 with the on-panel UI thread, which follows the file where the two differ. Positions and sizes are in dp; the background is described by its gradient and glows, from which both sides render the same dithered 480×480 picture.

## Screens

See the mockups for each.

- **Home:** clock and date (the native offline screen's layout), weather, and indoor temperature and humidity as flat value chips (indoor values only when the panel's area or chosen sensors are known); a fixed status slot; up to four scenes.
- **Status slot (Home):** never disappears, so the scenes never move. While lights are on it always shows their count, the rooms and "Turn off" ("Zhasnout"); something open (door, window, unlocked lock, garage) then goes on its second line in Warning colour. Only when no lights are on does an open item take the whole slot; otherwise it says "All lights off". Its body opens the list of what it counts.
- **Room:** one page per area, the room title as a button that opens the room index, the room's temperature (18 dp) and the time in the bar (the time is left out when the title would not fit: pure CSS, the time wraps out of the fixed-height bar, nothing is measured), at most four tiles.
- **Room index (overlay):** Home and every room as 144×52 dp buttons in two columns, names up to two lines, the number of lights on as a badge, rows of 52 dp with 8 dp gaps so that half of the next row shows when the list scrolls. Opened from the room title and from the dots strip at the bottom of every page, which carries a small index glyph at its right end.
- **Group list (overlay):** rows of 60 dp (four and a half visible, so a cut-off row shows that the list scrolls); the whole row toggles, its icon colour and value line show the state; a trailing 48×60 dp "⋯" zone opens the item's details (only for things that have details).
- **Details (overlays):** circular dimmer for lights (brightness, colour temperature or colours when supported, see below), blinds with large buttons and a draggable window, climate with − and + and up to four mode segments (with more modes the fourth is "More", which opens an own list of all modes), media player. Opaque, each with its own copy of the background.
- **Detail commands:** every command on a detail screen follows the tile's pending rule: the expected state at once at 60 % (power ring, preset, "Opening", play glyph, a dragged blind's target as "→ 33 %" with the grip there), confirmed by Home Assistant within 5 s or "Not responding" for 4 s on the subtitle line (the thermostat's on its action line). A dragged blind keeps its target until the position is within 2 %, the blind stops after moving, or 5 s pass without movement. After a hold the bar stays full with a check mark and the expected state ("Unlocking…"), and the button takes no new hold until it is confirmed or fails. Buttons for services the entity does not support are disabled. A tap on the dimmer's knob does nothing; a tap elsewhere on the band steps 10 %. While Home Assistant is disconnected (after 2 s, at once on a touch), the subtitle says "Connecting to Home Assistant…" in Warning colour and the controls are dimmed to 45 %; the back arrow stays.
- **Colour lights:** the dimmer's bottom row holds Warm and Cool (when the light has colour temperature; White, `hs_color` 0/0, when it has colour only) and Colour, a chip with a dot of the current colour; the chip of what the light shows now is highlighted (colour temperature by the nearest preset, colour while `color_mode` is a colour mode). Colour opens the colour choice in the same overlay, back returns to the dimmer. The colour choice is twelve hues as 64×56 dp fields in four columns (red 0°, orange 25°, amber 42°, yellow 55°, lime 90°, green 125°, teal 165°, cyan 190°, blue 225°, indigo 255°, purple 280°, pink 320°), with no wheel and no dragging: one tap sends `light.turn_on` with `hs_color`, which also turns an off light on. Below, saturation Soft (50 %) and Vivid (100 %) re-send the last chosen hue. The field nearest to the light's hue (within 15°, saturation above 20 %) has a white ring and a check, at 60 % while pending; a colour is confirmed when the reported hue is within 10° and the saturation within 12 %. Brightness stays on the arc.
- **One screen per kind:** each detail kind is one element, reused for every entity. Opening it for another entity first sends a value still waiting to be sent (a thermostat step, a throttled brightness) to the entity it belongs to, then clears every per-entity state. Open overlays are stacked with `z-index`; they are never moved in the DOM.
- **Door intercom (overlay over anything):** opens on a ring event (phase 5): camera picture, Talk, Listen, Unlock (hold), close.
- **States:** pressed, pending, failed, unavailable, moving blinds, read-only, a scene that ran, Undo after "Turn off", and Home Assistant disconnected are drawn in the mockups.
- **Home Assistant's more-info dialog:** a fallback for things without own details (water heaters among them), for locks and alarm panels with a code, and when the detail chunk cannot load. It takes about 1 s to open on the panel. Generated pages contain no tile that needs it unless the strategy option allows it.
- **Not here:** screensaver with photos (a later card in Home Assistant), offline and update screens (`wallview-ui`).

### Tile rule

One rule for every tile, so guests and children learn it once:
- The body does the tile's main action: a light, switch, fan or group toggles; media plays or pauses; a scene or script runs.
- When the main action is ambiguous (blinds: up or down), the tile shows its buttons and the body opens the details. Climate, locks, garage doors, gates and door covers have no one-tap action: the body opens the details, where moving or unlocking needs a hold.
- "⋯" in the top right corner (a visible 36 dp circle, 48×48 dp target) appears only on tiles whose body does something else than opening details, and only when there are details (not on an on/off-only light). It is the only thing that corner ever does.
- A group tile: if any of its lights is on, a tap turns them all off; if none is on, a tap turns on its lights that are not LED strips (all of them if every one is a strip).
- Read-only states (sensors, a washer's status) are flat tiles without a circle fill, without "⋯", and do nothing on tap.

## Interaction

- **Touch rules:** pointer events only (no `touchstart`, `touchmove` or `wheel` listeners); `touch-action: pan-x` on the pager, `pan-y` on lists, `none` on drag surfaces (dimmer, window, volume) with `setPointerCapture`. The root prevents the browser's context menu and text selection (`contextmenu`, `user-select: none`, `-webkit-touch-callout: none`, images not draggable); Chromium 156 cannot remove the menu itself.
- **Tap:** acts on touch-up within 10 dp of touch-down. The pressed look (a flat 8 % lighter overlay) appears 60 ms after touch-down if the finger has not moved, or at touch-up for a quicker tap and stays 80 ms, so a swipe that starts on a tile does not repaint it twice.
- **Long press:** 600 ms opens the details as an accelerator for "⋯"; it opens at the threshold and never toggles afterwards.
- **Swipe** sideways between pages; dots at the bottom (8 dp, at most seven shown, the rest windowed) show the position; a tap on the dots strip opens the room index. Lists scroll vertically inside overlays; nothing scrolls vertically on pages.
- **Back:** the arrow at the top left closes an overlay; the page under it is unchanged.
- **Commands:** the tile shows the expected state at once, with its value at 60 % opacity until Home Assistant confirms it; if no confirming state comes within 5 s, the tile returns to the real state and its value line says "Not responding" in Warning colour for 4 s. Unavailable things say "Unavailable", take no taps and never show an optimistic state. A group toggle, "Turn off" and Undo are one service call each with a list of entities (Undo batches lights with equal settings).
- **Dimmer:** the knob or the arc's 44 dp band (radius 70–114 dp) is grabbed and dragged relative to where the finger landed; a tap on the band moves one step (10 %) towards the touch, never jumps to it. The arc runs 1–100 %; off only through the power button; dragging on a light that is off turns it on at the released value. While dragging it sends at most four commands a second and the exact value on release, and ignores brightness echoes from Home Assistant from touch-down until 1 s after the last command.
- **Volume:** relative drag only, same throttling; a tap on the band moves one step of 5 towards the touch.
- **Blinds:** send on release only (no commands while dragging the window). While a blind moves, the button of its direction becomes Stop; Stop in details is as large as Open and Close.
- **Climate:** − and + change the shown target at once (pending look) and send 0.8 s after the last press.
- **Turn off and scenes:** "Turn off" turns the lights off at once and offers Undo in its place for 6 s (static text, no countdown). Undo ignores the touch that triggered "Turn off" and arms 600 ms after it appears (dimmed until then); it restores each light's on/off, brightness and colour, sending only the colour attribute that matches the light's `color_mode` (`color_temp_kelvin` for colour temperature), and skips light groups (entities with an `entity_id` attribute) whose members it restores. Scenes run on tap with a 1.5 s confirmation (a check mark), never a persistent highlight; a scene row can instead be bound to a mode entity (`input_select`), whose current option is then highlighted. Scenes can be set to need a 1 s hold (strategy option); a plain tap on such a scene shows "Hold" for 1.5 s.
- **Holds:** unlock, garage and gate movement, alarm actions, held scenes: a single contact and a filling bar (a compositor `transform: scaleX` animation; completion decided by a timestamp, not by the animation's end), 1 s in the intercom overlay and for scenes, 1.5 s elsewhere; cancelled when the finger moves more than 10 dp or leaves the button; fires at completion and shows the result ("Unlocked"); one action per touch. Locks and alarms are left out of generated pages unless the strategy option allows them; a per-entity option can forbid them on the panel.
- **Return to Home:** after 2 minutes without a touch (default; settable per panel, or off), overlays except the intercom close and the pager jumps to its rest page without animation; never while a finger is down or a command is pending. The rest page is Home, or the panel's own room when set. An open more-info dialog is closed first with `history.back()` while `history.state.dialog` is set (Home Assistant pushes a history entry for each dialog).
- **Intercom:** stays until it is closed or the call ends. Touches that started before it opened are ignored; its buttons are shown dimmed and arm 600 ms after its first frame.
- **Disconnected:** when `hass.connected` turns false, commands are disabled at once. After 2 s (or at once when someone taps), the state shows: on room pages a "Connecting to Home Assistant…" strip replaces the bar and the tiles dim; on Home the status slot says it and the clock block stays; on overlays the back arrow stays and the text goes on the subtitle line; on the intercom a tag over the picture. After 45 s the native offline screen takes over (#63).
- **Leaving the panel page:** links inside Home Assistant's more-info dialog can navigate to other Home Assistant pages, which unmounts the WallView panel. The kiosk supervisor is asked for a URL guard that returns to the Dashboard URL after 10 s on any page outside `/wallview` (#60). In addition, a panel that runs with `?panel` and has been disconnected while `location.pathname` no longer starts with `/wallview` returns after 30 s without a touch (counted by one passive `window` pointer listener) through Home Assistant's own in-app navigation (`history.pushState` and a `location-changed` event), without the ready hash. Being disconnected alone is not a navigation: Home Assistant also detaches a panel after 5 minutes of `document.hidden` and puts it back later. On disconnect the panel stops every timer and observer and drops its update index; only the return timer and that listener stay, and nothing of the old instance stays reachable from a new one.

## Architecture

```
Home Assistant
 ├─ WallView integration (custom_components/wallview, installed through HACS)
 │   ├─ serves wallview.js and the font under /wallview_static/<version>/ (long cache)
 │   ├─ add_extra_js_url (the same URL string as the panel's module_url): cards, strategy
 │   │  and view are defined on every Home Assistant page, so they work in any dashboard
 │   │  and in the editor
 │   ├─ panel_custom "wallview" (no sidebar entry, any user), config {version}
 │   └─ options flow per panel: "Show the WallView dashboard" rewrites the path and query
 │      of the panel's Dashboard URL entity to /wallview?panel=<device id>, keeping its origin
 └─ Lovelace dashboard (optional, storage mode, e.g. dashboard-wallview): strategy
    custom:wallview, or its taken-over configuration edited in the dashboard editor

Kiosk (Chromium, signed in as the WallView user) → /wallview[/<url_path>]?panel=<device id>
 └─ wallview-panel: reads the dashboard configuration (lovelace/config), runs the strategy
    (or the default strategy when no dashboard is named or found), renders the pages full
    screen, follows lovelace_updated and registry changes
```

### Why a panel and not a plain dashboard

A Lovelace dashboard always shows Home Assistant's toolbar (56 CSS px, 17 % of the screen, with tabs, menu, search and Assist buttons). Home Assistant's kiosk mode (`hass.kioskMode`, set by the companion apps' external bus, add-on pages or a `hass-kiosk-mode` window event) hides the menu button and the Add, Search and Edit items and makes the drawer modal; the toolbar stays. No URL parameter or view option hides it; `hui-root`'s `embedded` property and `toolbar` slot are internal. Hiding it from a dashboard means changing `hui-root`'s inner DOM (what the kiosk-mode and WallPanel plugins do), which breaks with Home Assistant releases.

A custom panel is a documented extension point: Home Assistant gives it `hass`, `narrow`, `route` and the panel's configuration, and on a narrow screen shows nothing else around it. The panel renders the same dashboard configuration the editor edits; on a computer the dashboard shows with the toolbar as usual, with the same cards.

What the panel does not get from Lovelace, and how it handles it:
- `hui-card` and `hui-view` behaviour: the panel implements card `visibility` conditions as Home Assistant 2026.11 does (`state`, `numeric_state`, `screen`, `user`, `time`, `location`, `and`, `or`, `not`, and the legacy form without a `condition` key; an unknown type hides the card and logs a warning; so do conditions Home Assistant evaluates on the server, such as `template`, `sun`, `zone` and a state condition with `for`), view `visible`, and an error tile when `setConfig` throws. Every kiosk is the same user, so `user` conditions and view `visible` cannot tell panels apart. Subviews, badges and view strategies are not supported; a dashboard with another dashboard strategy gets a clear message.
- Third-party and built-in cards: `window.loadCardHelpers()` exists only after the Lovelace panel module has loaded, and loading it from a custom panel needs Home Assistant internals and the whole Lovelace bundle. The panel creates WallView cards directly (`document.createElement`, `setConfig`, `hass`); any other card type shows as a neutral flat tile. In the editor, the WallView view marks such cards "Not shown on the panel".
- Home Assistant's more-info dialog opens from the panel through the `hass-more-info` event, as from any card.

### Panel

- **Route:** `/wallview` shows the dashboard named in the panel's configuration or, if none is set or it does not exist (`config_not_found`), the default strategy with no stored configuration, so a new panel shows a useful dashboard without any setup. `/wallview/<url_path>` shows a given storage dashboard (Home Assistant requires a hyphen in its URL, for example `dashboard-wallview`).
- **Panel identity:** every kiosk signs in as the same Home Assistant user, so the page learns which panel it runs on only from `?panel=<device id>`. The panel passes it to the strategy as the config key `panel` (the strategy never reads the URL). With it: the panel's area becomes the page after Home (and optionally the rest page), the indoor value chips default to that area, and the display state (for pausing timers) comes from the panel's Display entity. Without it the indoor chips are hidden, timers do not pause, and the per-panel settings are the strategy's defaults. All WallView panel devices (manufacturer "WallView") are left out of generated pages regardless. After "Take control" the stored page order is the same for every panel that shows that dashboard.
- **Dashboard URL option:** the integration's new options flow (one per panel entry) finds the panel's Dashboard URL text entity through the ESPHome device's registry entries, keeps the origin of its current value (the kiosk's sign-in is bound to that origin), replaces only path and query, refuses when the entity is empty or unavailable, and stores the previous value so turning the option off restores it. It is never turned on by an update.
- **Pager:** one horizontal scroll container, `scroll-snap-type: x mandatory`, `scroll-snap-stop: always` on each page, `overscroll-behavior: contain`, `overflow-anchor: none`, `scrollbar-width: none`, `will-change: transform` (so Chromium composites the scroller although page zoom leaves LCD text on; the Chromium thread is asked for `--enable-prefer-compositing-to-lcd-text` once the prototype confirms it). Pages are `flex: 0 0 100%; contain: strict`. JavaScript does no work during a swipe: an `IntersectionObserver` only records the page index; dots, `hass` hand-out and timers run on `scrollend` (or `scrollsnapchange`), with a 120 ms debounce where the engine has neither. The dots are a visual layer outside the pager with `pointer-events: none`; the 32 dp tap zone for the room index is a transparent element inside each page, so a swipe starting there still pages. The same holds for the connecting strip.
- **Rendering:** all pages stay rendered (about 700 elements for 12 pages); the current and adjacent pages render first, the rest in idle callbacks (`requestIdleCallback` where available, otherwise `setTimeout`; one page per callback, never while a pointer is down). No `content-visibility`, which would repaint a whole page at the moment it slides in.
- **Updates:** the panel keeps an index from entity id to the cards of the current and adjacent pages, the rest page and the open overlay. On each new `hass` it compares `hass.states[id]` and `hass.entities[id]` by identity for the directly shown ids, plus `connected`, `localize`, `locale`, `config.unit_system` and the formatter functions once, and hands `hass` only to the cards that changed (a plain field and an explicit `requestUpdate()`). Aggregates over many entities (the status slot's lights and open things, the room index's counts) are computed at once when they are shown and then on a 2 Hz timer; a change the panel made itself (Turn off, Undo, a group toggle) updates them at once from the optimistic state. The page under an opaque overlay gets nothing. On a page change the new neighbours get the current `hass` once; for a jump (room index, return to Home) the target and its neighbours get `hass` first and the scroll happens in the next frame. After a reconnect every state object is new, so every active card renders once.
- **Overlays** (room index, group list, details) are created in idle time after the first frame and kept with `display: none` while closed, so the first open costs no element creation and a closed overlay holds no layer; the intercom overlay is created on its first event. They are siblings of the pager, opaque, and open with an `opacity` or `transform` transition on their own layer only.
- **Configuration changes:** `lovelace_updated` for the shown dashboard reloads the configuration; a change in the identity of `hass.areas`, `hass.devices` or `hass.entities` (which Home Assistant refetches itself after registry events) regenerates a strategy dashboard, debounced 2 s. The strategy run and the comparison run in an idle callback with no pointer down; the DOM is rebuilt only if the generated configuration differs (string comparison), only at rest ([load](#load-reload-and-reconnect)), and through the initial render path (current and adjacent pages first, the rest one per idle callback), so no task exceeds 50 ms; afterwards the current page is restored by area, not by index.
- **Language and formats:** strings in English and Czech in the bundle, chosen from `hass.locale.language`, plurals through `Intl.PluralRules`. Entity states and attributes are formatted with Home Assistant's own `hass.formatEntityState`, `formatEntityStateToParts` and `formatEntityAttributeValue` (all number formats and display precision), cached in a `WeakMap` keyed by state object that is cleared whenever those functions change identity (Home Assistant rebuilds them when the language, locale, configuration or registries change); dates and the clock with cached `Intl.DateTimeFormat` instances and `hass.locale.time_format`.
- **Names:** `hass.formatEntityName(stateObj, {type: "entity"})` (the user-set name, else the original name without the device prefix, else the device name), then the area's name is stripped from its start when something remains, so "Bathroom LED strip" shows as "LED strip" in Bathroom.

### Theme

- The cards and the panel carry the WallView tokens as CSS custom properties in static `:host` rules; nothing is written per update.
- Home Assistant's more-info dialog, toasts and the connection-lost toast live outside the panel and take their theme from the document. The kiosk user is dedicated to panels, so the panel fires `settheme {theme: "default", dark: true}` once when the kiosk user's stored selection differs (it is per-user data on the server, so it applies to every panel of that user and to nothing else). They then use Home Assistant's default dark theme even when the server's default theme is a custom light one.
- The panel never writes theme variables to `document.documentElement` (Home Assistant's `_applyTheme` overwrites them).
- An integration cannot add a Home Assistant theme without `configuration.yaml`; a WallView theme file for people who want the look in the rest of Home Assistant is documented as an option.

### Cards

Lit elements, one bundle; every `customElements.define` and every push to `window.customCards` and `window.customStrategies` is guarded, so a second evaluation of the bundle (for example a user adding it as a dashboard resource too) does nothing. Each card:
- implements `setConfig`, `getCardSize`, `getGridOptions`, `getStubConfig` and a visual editor through `getConfigForm` (Home Assistant's form schema, no own editor code);
- renders only from its own entities, the locale and the connection state;
- never animates while idle (no spinners; the clock text changes once a minute at the minute boundary, on the current page and the rest page);
- has no composited layers inside a tile (no `will-change`, no `transform` or `opacity` animation inside the rounded clip), except the hold bar while a hold is in progress;
- uses no Home Assistant internal element except `ha-icon` for user-set icons, and in the editor the view's `hui-card-options` (below).

| Card | Purpose |
|---|---|
| `wallview-tile` | any entity; picks the tile kind from the domain, device class and features |
| `wallview-group` | a group of entities of one domain (other lights, blinds) with the count on and a list |
| `wallview-home` | clock, date, weather, value chips, status slot, scenes |
| `wallview-dimmer`, `wallview-cover`, `wallview-climate`, `wallview-media`, `wallview-lock` | the detail screens, also usable as full-page cards in other dashboards (without the back arrow); in a WallView page they are shown as a tile that opens the screen |
| `wallview-intercom` | camera picture, talk, listen, unlock (phase 5 adds two-way audio) |

View type `custom:wallview-view`: a page of up to four (or six) cards in the grid of the mockups. It implements Home Assistant's view contract (`setConfig`, then `hass`, `narrow`, `lovelace`, `index`, `path`, `cards`, `badges`, `isStrategy`). In edit mode, and only then, it wraps each card in Home Assistant's `hui-card-options` and fires `ll-create-card` for "Add card", as Home Assistant's masonry view does; that is the one internal dependency, checked by a rendering test in the test VM for each Home Assistant release. Home Assistant's view editor lists only built-in view types, so a WallView view comes from the strategy and "Take control", or from YAML.

### Strategy

`custom:wallview` (element `ll-strategy-dashboard-wallview`, static `generate(config, hass)`, listed in the "New dashboard" dialog through `window.customStrategies`). A pure function from its configuration (including `panel`) and Home Assistant's registries (`hass.areas`, `hass.devices`, `hass.entities`, `hass.states`) to a dashboard configuration, so it runs the same in the panel and in the editor and is unit-tested with a table of homes. It does not depend on time.

- **Pages:** Home, then the panel's own area (with `panel`), then the other areas in Home Assistant's area order; areas with nothing to show are skipped. Options: `panel`, `hidden_areas`, `area_order`, `tiles_per_page` (4 or 6), `home` (weather, value chips, scenes, mode entity), `rest_page`, `return_home_after`, `allow_locks`, `allow_more_info`, `hold_scenes`.
- **Which entities:** in the area directly or through their device; not hidden, not disabled, no entity category (no config or diagnostic entities), not a WallView panel device.
- **Order and kinds:** lights, blinds (covers), climate, media players, fans, switches, valves, vacuums, then scenes and scripts assigned to the area; locks only with `allow_locks`; things that would need Home Assistant's more-info only with `allow_more_info`; temperature and humidity sensors go to the page's bar, other sensors only if chosen.
- **Fitting four tiles:** up to four things get a tile each. With more, the room's main light keeps its own tile (the first light in order that is not an LED strip by name or icon) and the other lights merge into an "Other lights" group tile, then blinds into a group the same way. If it still does not fit, the room continues on a second page; its dots show it, the title stays the room's name.
- **Taking over:** Home Assistant's "Take control" turns the generated configuration into an editable one; after that the strategy no longer changes it.

### Load, reload and reconnect

- **Ready signal:** after its first frame with the font loaded (the font wait is bounded to 3 s), the panel calls `history.replaceState(history.state, "", pathname + search + "#wallview-ready")`, passing Home Assistant's history state through (it keeps `dialog` and `opensDialog` there) and firing no `location-changed`. The kiosk supervisor sees that as `Page.navigatedWithinDocument` in the CDP domains it uses (`Page` and browser-level `Target`; never `Runtime` or `DOM`) and accepts only a URL ending in that hash, because Home Assistant makes its own same-document navigations. A title change is not usable: Home Assistant rewrites `document.title` whenever translations load. The supervisor keeps the native screen up after any main-frame navigation until the signal comes, so Home Assistant's launch screen with its logo is never seen, and reloads a page that never sends it; that also covers Home Assistant's blocking `alert()` when a custom panel module fails to load. The hash is removed before any reload and from return URLs. To be agreed with the Chromium thread and verified in the test VM.
- **Stale bundle:** custom elements cannot be redefined and Home Assistant reloads the page only when its own version changes, so after an integration update the kiosk would keep running the old bundle. The panel's configuration carries the integration version; the panel remembers the value it saw at page load and reloads when it changes later. In addition, when the bundle's built-in version differs from the configuration's at load (Home Assistant's service worker can serve an old index and bundle when Home Assistant answers slowly after a restart), it reloads once, guarded by a `sessionStorage` key for that pair of versions, so the window between a HACS download and the Home Assistant restart cannot make it loop. Before reloading it closes an open more-info dialog (Home Assistant restores it from the URL otherwise). Bundle and font URLs contain the version and a hash of the bundle (chunks are content-hashed too), because Home Assistant serves static files with a one-month cache and its service worker serves them stale-while-revalidate; the hash also covers an install without a version change.
- **At rest only:** a reload or a rebuild after a configuration change waits until no touch for 30 s, no overlay or intercom open and no command pending, or the display is off. After 30 min it is forced, but still never while a pointer is down or the intercom is open: then at the next touch-up or when the intercom closes.
- **Font:** registered at document level with `document.fonts.add(new FontFace("WallView Inter", …))` without loading it, so other Home Assistant pages download it only when a WallView card shows text. The subset keeps the `kern` and `tnum` features and pins the `opsz` axis. The family list names `Inter` next, which the kiosk image is asked to install as a system font (#60), so the 3 s fallback has the same metrics and no label fits differently. If the bundled font arrives after the fallback (rare: it comes from Home Assistant on the LAN), the browser swaps it at once; with Inter as the fallback the swap changes nothing visible.

## Prototype first

Before the cards are written, a static prototype (five snap pages and one overlay using the mockups' CSS, no Home Assistant, served over HTTP from the Mac) is measured on the panel in Chromium and WebKit, under the panel lock. It answers:
- whether the pager scrolls without raster on every frame: the pager has its own scrolling-contents layer in the layer tree, and the `RasterTask` count per swipe stays near zero in a trace, against `?nowillchange`, with and without `--enable-prefer-compositing-to-lcd-text` (a scroller that is not composited re-rasters without a repaint, so the repaint list alone cannot show it);
- swipe frames against the budget below, idle and with `?busy=40,150` (a 40 ms main-thread task every 150 ms, as Home Assistant's message handling loads it), and whether one fling stops at the next page;
- the pressed-look delay against a swipe that starts on a tile;
- the dimmer drag: the dial with `contain: strict`, halo and track static, the value arc with the gradient stroke as a fixed path with `stroke-dashoffset`, the knob moved with `transform` on its own layer, the value in a fixed-width box with `contain: layout paint`; with `?diallayer` the changing parts (arc and value) get their own layer, measured against the default;
- the blinds window drag (slats moved by `transform` inside the rounded window against a plain repaint with `?repaint`) and the volume drag (fill by `scaleX`, knob by `transform`);
- the overlay open with and without a 150 ms transition (`?transition`), from the `wallview-tap` and `wallview-open` marks to the next frame;
- whether, with `contextmenu` prevented, Chromium's own long-press gesture cancels the pointer before the 600 ms long press;
- whether the static gradients band (the reason for a dithered picture);
- in WebKit, whether scroll snapping runs on its scrolling thread. If it does not, WebKit pages by a `transform` on the page strip driven by pointer events, with its own lower budget; Chromium keeps native scrolling.

The prototype is [`design/ha-dashboard/prototype.html`](design/ha-dashboard/prototype.html), served with the repository root over HTTP so it finds the bundled Inter (it shows a red line if the font does not load). Switches: `?nowillchange`, `?diallayer`, `?repaint` (window), `?transition`, `?busy=<ms>,<period>`, `?bg=picture` (a dithered picture rendered once into a canvas instead of CSS gradients), `?pressdelay=`, `?open=<overlay>`; counters in `window.proto`, marks `wallview-tap` and `wallview-open`. Tools it needs, in their own PRs: `touchplay` with tap coordinates and hold times and horizontal, vertical and arc swipes on a fixed schedule, and `touchtest.py` counting until the last flip after release and flagging late flips (PR #72); a Chromium trace tool (`cdptrace.mjs`) and a layer tree tool (`cdplayers.mjs`, including which layers repainted during a gesture), used with a development start of the kiosk that has `--remote-debugging-port`.

## Performance budget

The kiosk shows this page for hours on a Cortex-A35 with Home Assistant's websocket delivering about 6.7 state messages per second ([performance.md](performance.md)). Targets are for Chromium; WebKit gets its own after the prototype.

| Measure | Budget | How |
|---|---|---|
| Frames at rest | no new frame without a visible change (the clock minute; 1 s media progress and camera snapshot only on their overlays) | `flipmon`, with quiet entities |
| Swipe between pages | at most 1 missed vblank per swipe, worst gap ≤ 34 ms, no late flips, over 40 swipes (p95 reported); first frame ≤ 50 ms after touch-down; misses while the finger is down and in the snap tail reported apart, the tail checked once against a trace | `touchtest.py … hswipe 20` |
| Dimmer, window and volume drags | at most 1 missed vblank per 250 ms gesture, main-thread frame ≤ 6 ms | `touchtest.py … arc 20 240 240 138` (the dial's centre line), `scroll` at the window's x, `hswipe` at the volume's y; trace |
| Pressed look | trigger (the 60 ms timer or touch-up) to flip ≤ 50 ms p95, so touch-down to flip ≤ 115 ms; in page, handler to next paint ≤ 1 frame on the touch-up path | `touchtest.py … tap` with 30 and 150 ms holds; Event Timing API |
| Tap to details overlay | touch-up to the presented frame that contains the overlay ≤ 100 ms, first and later opens (`flipmon` cannot tell it from the pressed-look frame) | a User Timing mark at touch-up in debug builds and the frame presentation in `cdptrace.mjs`; `touchtest.py … tap` for the last flip |
| WallView code per `hass` update | ≤ 0.3 ms p95 when nothing shown changed; ≤ 4 ms main thread including style, layout, paint and commit when one tile changes; one frame ≤ 50 ms after a reconnect | trace; in-page counters in debug builds read with `cdpeval.mjs` |
| Aggregates (status slot, room index) | ≤ 1 ms per 2 Hz recomputation with 1900 entities | trace with a recorded registry |
| Home Assistant's own work per message | recorded (outside WallView's control, sets the tap latency tail) | trace |
| Long tasks | no animation frame over 50 ms at rest over 10 min, including configuration rebuilds | `long-animation-frame` observer |
| Memory | JS heap, DOM nodes, renderer and GPU memory flat over 24 h with configuration reloads, overlay opens, and leaving and returning to the panel page; compared with Home Assistant's default dashboard | `cdpeval.mjs`, `/proc` |
| Layers | background, pager, dots, list scrollers of open overlays, one per open overlay, the dimmer knob and dial, a hold bar while held | layer tree tool |
| Bundle | what every page loads (`wallview.js` and the chunks it imports statically) ≤ 80 KB minified; with the panel and detail chunks the kiosk page loads, ≤ 160 KB (provisional until parse and compile are measured on the panel); font ≤ 120 KB | CI checks sizes (`frontend/size.mjs`); trace |
| Page load to first WallView frame | recorded, after Home Assistant's own start | trace |

Other rules: no `backdrop-filter`, no `filter: blur`, no `mask-image` on scrollers, no box-shadow animation, no infinite CSS animation, no fades over lists (a cut-off last row shows that a list scrolls). Album art is displayed at its shown size (Home Assistant's media proxy has no size parameter; Chromium decodes it off the main thread). Camera snapshots ask the camera proxy for `width` and `height` (it scales only with both, by eighths, never below the request, so the picture can be larger than asked), are fetched with `cache: "no-store"`, never while the previous fetch is pending, and are decoded before the swap. Timers and 1 s refreshes stop while the display is off (known with `?panel`).

## Distribution

- Source in `frontend/` (TypeScript, Lit, esbuild; dependencies pinned in `package-lock.json`). The built files in `custom_components/wallview/frontend/` are committed, because HACS installs the integration directory from the repository; CI rebuilds them and fails if anything differs. `wallview.js` (with a shared chunk) is what every Home Assistant page loads: cards, view, strategy and a thin `wallview-panel` that loads the panel's implementation as a separate chunk only when the kiosk page opens. The build collapses the whitespace of `css` and `html` templates. The detail screens (dimmer, blinds, climate, media), the room index, the group list and the intercom are defined on every page as thin elements whose rendering code is a further chunk, loaded with the panel or on first use in a dashboard, so the part every page loads stays under its budget.
- The font subset and the background picture are generated by scripts in `tools/` from the bundled `InterVariable.woff2` (OFL, licence file included) and `tokens.json`, committed next to the bundle and checked by CI the same way.
- `manifest.json` gains the dependencies `frontend` and `panel_custom`; the static path, the extra module and the panel are registered once in `async_setup`. `hacs.json`'s minimum Home Assistant version becomes the oldest version tested. `quality_scale.yaml` changes for the new options flow.
- No separate HACS repository and no `configuration.yaml` change: installing or updating the WallView integration brings the dashboard.

## Testing

- **Unit tests** (Vitest): strategy (homes with many lights, no areas, hidden and diagnostic entities, Czech names, area prefixes, a WallView device in an area, with and without `panel`), tile kind and tile rule selection, group toggle targets, the update index and formatter cache, visibility conditions, formatting and plurals, optimistic state and timeouts, the undo snapshot (colour mode, light groups), the rest conditions for reloads.
- **Rendering tests:** Playwright with Chromium at 480×480 and device scale 1.5 against a fake `hass` built from a recorded registry; screenshots of every screen and state, compared by eye with the mockups and kept as CI artifacts.
- **Integration tests** (pytest, existing suite at 100 % coverage): static path, extra module URL, panel registration, version in the panel configuration, the options flow (origin kept, refusal, restore).
- **Test Home Assistant 2026.11.3** in the build VM: install, a non-admin local user like the kiosk's, the panel, the editor (custom view in edit mode with `hui-card-options`, the "Not shown on the panel" mark), "Take control", `settheme`, closing more-info through history, more-info links that leave the panel, the ready signal against Home Assistant's router.
- **On the panel**, under the panel lock with `Start` and `Done` in #7: the prototype first, later the real panel page; Dashboard URL switched and set back afterwards; the budget table; screenshots through DevTools.

## Rollout on Jakub's Home Assistant

Only after clean reviews and tests in the VM. New things only: the integration update (the panel and the bundle come with it), optionally a new dashboard "WallView". No existing dashboard, automation, integration or `configuration.yaml` changes; the "Show the WallView dashboard" option is never turned on by an update. The kiosk's Dashboard URL is switched only for announced tests and set back afterwards; switching for good is Jakub's call. Way back: Dashboard URL to the previous value (the option restores it), the previous integration version.

## Open questions

- Intercom: which ring event and camera; until phase 5 only a snapshot picture.
- A cleaning mode (touch lock for 30 s): in `wallview-touch` for every screen; proposed to #63.
- Panel info from the dashboard: the native (i) screen of #63 could be opened from the room index once the agent offers a way.

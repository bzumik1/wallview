# Home Assistant dashboard

Design of the dashboard people use on the panel: the WallView look, own lightweight cards, a strategy that builds the screens from Home Assistant areas, and a full-screen kiosk page without Home Assistant's toolbar. It is phase 4 of the [project plan](plan/plan.md#ui-in-home-assistant-decided). The screens that must work without Home Assistant (boot, setup, offline, update, screensaver) are native and described in [panel-ui.md](panel-ui.md) (PR #64).

Status: draft for review, not implemented. Mockups of every screen at the panel's full 480×480 px: [`design/ha-dashboard/mockups.html`](design/ha-dashboard/mockups.html). Issue #68.

## Decisions to make

Look and concept (Jakub):

| Question | Options | Recommendation |
|---|---|---|
| Tiles per room page | four (2×2, 144×112 dp); six (2×3) | four; six as a strategy option |
| What a tap on a tile does | does the tile's main action, details behind "⋯"; opens details; the icon acts and the rest opens details (Home Assistant's tile card) | main action, see [tile rule](#tile-rule) |
| Rooms with more things than fit | the main light stays, the other lights (then blinds) merge into a group tile; more pages per room | group tile, a second page only when the room still overflows |
| First page | clock, home sensors, home status, scenes; a launcher of categories | clock page, continuous with the native offline screen |
| Getting to a room | swiping only; swiping plus a room index behind the title and the dots | swiping plus the room index; the panel's own room comes right after Home |
| Back to the first page | after 2 min without a touch; never | after 2 min, instantly, overlays close too (settable, per panel) |

Technical (settled by the review rounds):

| Question | Decision |
|---|---|
| Where the kiosk shows it | a full-screen panel of the WallView integration that renders a Lovelace dashboard's configuration ([why](#why-a-panel-and-not-a-plain-dashboard)) |
| Distribution | inside the WallView integration, no separate HACS repository |
| Theme | tokens built into the cards and the panel; Home Assistant's own dialogs in its default dark theme, selected once for the kiosk user; a theme file for the rest of Home Assistant as an option |
| Swipe paging | native horizontal scrolling with scroll snapping, measured on a static prototype before implementation ([prototype](#prototype-first)) |
| Cards inside the panel | WallView cards only in this version; other card types show a "not supported on the panel" tile |

## Physical frame

- Display 480×480 px, 72 mm wide (6.67 px/mm). Both engines lay the page out at **320×320 CSS px with `devicePixelRatio` 1.5** (Chromium through its default zoom of 150 %, WebKit through its device scale). This is a contract with the Chromium thread (#60) and the on-panel UI (#63): **1 dp = 1 CSS px = 1.5 px = 0.225 mm**.
- Geometry uses even dp values only (12, 8, 44, 112, 144…), so every edge lands on a whole device pixel.
- Touch targets at least 44 dp (66 px, 9.9 mm) in both directions, at least 12 dp between targets with opposite actions; main buttons 56–72 dp.
- Home Assistant sees a narrow screen (under 870 CSS px): its sidebar is a closed drawer, its dialogs open full screen.
- The kiosk disables pinch zoom and overscroll navigation (Chromium thread's flags); the dashboard needs no browser gesture.

## Look

- Colours from the [design kit](design/README.md#colour-tokens), dark only. Derived tokens for state: lights on `#FBBF24` (warm), heating `#F97316`, media `#8B5CF6`; blinds open and selections Primary `#0A84FF`; locked, done and confirmations Success; warnings Warning; errors Error.
- Cards: Elevated at 66 % over the background (`rgba(30, 41, 59, 0.66)`), a 1 px line `rgba(148, 163, 184, 0.22)`, radius 20 dp (16 dp for small elements). Read-only values are flat (no card, no line), so they never look like buttons.
- Glass: one static background picture (soft blue light at the bottom edges over Surface), pre-rendered and dithered at 480×480, the same picture as `wallview-ui`'s. No `backdrop-filter`, no live blur, no animated background.
- Glow: only a static gradient inside a tile whose thing is on (warm for a light, blue for open blinds, violet for playing media) and the halo behind the dimmer value. Nothing glows in motion.
- Type: Inter, one scale shared with `wallview-ui`: 13, 14, 16, 18, 22 dp for text, 26, 44, 60 and 88 dp for display values. 13 dp is the floor. Clock 88 dp Light (as the native offline clock), tile values 26 dp Semibold, room temperature in the bar 18 dp Semibold in Text colour, tile names 16 dp Medium. Numbers use tabular figures and the locale's formatting.
- Icons: own line icons in the design kit's style (24 dp grid, 2 dp stroke) for domains and device classes, 36 dp circles on tiles; an icon set on an entity in Home Assistant (`mdi:…`) is shown through `ha-icon` in a fixed box.
- WallView's own screens never show the Home Assistant logo; empty and error states use the WallView logo or a home icon. Home Assistant's launch screen (before its frontend starts) and its "Connection lost" toast are not WallView's; the native splash covers the first ([load](#load-and-reconnect)).

### Shared design tokens

The offline screen of `wallview-ui` and the Home page replace each other without a jump: the same background picture, the same clock (88 dp Light, centred, same top position), date line and value chips in the same places. One token file `docs/design/tokens.json` (colours, type scale, radii, spacing, clock block position, background picture) is read by `wallview-ui` at build time and turned into the dashboard's CSS custom properties at build time. Agreed in #7 with the on-panel UI thread before implementation.

## Screens

See the mockups for each.

- **Home:** clock and date (the native offline screen's layout), weather, indoor temperature and humidity as flat value chips; a fixed status slot; up to four scenes. The status slot shows, by priority: something open (door, window, unlocked lock, garage), else "3 lights on" with "All off", else "All lights off". It never disappears, so the scenes never move. Its body opens the list of what it counts.
- **Room:** one page per area, the room title as a button that opens the room index, the room's temperature (18 dp) and the time in the bar, at most four tiles.
- **Room index (overlay):** Home and every room as 144×56 dp buttons in two columns, each with the number of lights on, scrolling vertically when there are more than eight. Opened from the room title, from the dots strip (a 320×32 dp tap zone at the bottom of every page) and from Home's dots.
- **Group list (overlay):** rows of 54 dp; the whole row toggles, a trailing 48×54 dp "⋯" zone opens the item's details (only for things that have details).
- **Details (overlays):** circular dimmer for lights (brightness, colour temperature or colours when supported), blinds with large buttons and a draggable window, climate with − and + and up to four modes, media player. Opaque, each with its own copy of the background.
- **Door intercom (overlay over anything):** opens on a ring event (phase 5): camera picture, Talk, Listen, Unlock (hold), close.
- **States:** pressed, pending, failed, unavailable, moving blinds, read-only, and Home Assistant disconnected are drawn in the mockups.
- **Other entities and alarm panels:** Home Assistant's own more-info dialog as a fallback (about 1 s to open on the panel). Alarm disarming with a code uses it too in this version.
- **Not here:** screensaver with photos (a later card in Home Assistant), offline and update screens (`wallview-ui`).

### Tile rule

One rule for every tile, so guests and children learn it once:
- The body does the tile's main action: a light, switch, fan or group toggles; media plays or pauses; a scene or script runs.
- When the main action is ambiguous (blinds: up or down), the tile shows its buttons and the body opens the details. Climate and locks have no one-tap action: the body opens the details.
- "⋯" in the top right corner (a visible 36 dp circle, 48×48 dp target) appears only on tiles whose body does something else than opening details, and only when there are details (not on an on/off-only light). It is the only thing that corner ever does.
- Read-only states (sensors, a washer's status) are flat tiles without a circle fill, without "⋯", and do nothing on tap.
- Garage doors, gates and door covers (`device_class` garage, gate, door) show their state only; moving them needs a hold in their details, in both directions.

## Interaction

- **Touch rules:** pointer events only (no `touchstart`, `touchmove` or `wheel` listeners); `touch-action: pan-x` on the pager, `pan-y` on lists, `none` on drag surfaces (dimmer, window, volume) with `setPointerCapture`. The root prevents the browser's context menu and text selection (`contextmenu`, `user-select: none`, `-webkit-touch-callout: none`, images not draggable).
- **Tap:** acts on touch-up within 10 dp of touch-down. The pressed look (a flat 8 % lighter overlay) appears 60 ms after touch-down if the finger has not moved, or at touch-up for a quicker tap and stays 80 ms, so a swipe that starts on a tile does not repaint it twice.
- **Long press:** 600 ms opens the details as an accelerator for "⋯"; it opens at the threshold and never toggles afterwards.
- **Swipe** sideways between pages; dots at the bottom (8 dp, at most seven shown, the rest windowed) show the position; a tap on the dots strip opens the room index. Lists scroll vertically inside overlays; nothing scrolls vertically on pages.
- **Back:** the arrow at the top left closes an overlay; the page under it is unchanged.
- **Commands:** the tile shows the expected state at once, with its value at 60 % opacity until Home Assistant confirms it; if no confirming state comes within 5 s, the tile returns to the real state and its value line says "Not responding" in Warning colour for 4 s. Unavailable things say "Unavailable", take no taps and never show an optimistic state.
- **Dimmer:** the knob or the arc's 44 dp band (radius 70–114 dp) is grabbed and dragged relative to where the finger landed; a tap on the band moves one step (10 %), never jumps to the touch point. The arc runs 1–100 %; off only through the power button. While dragging it sends at most four commands a second and the exact value on release, and ignores brightness echoes from Home Assistant from touch-down until 1 s after the last command.
- **Volume:** relative drag only, same throttling.
- **Blinds:** send on release only (no commands while dragging the window). While a blind moves, the button of its direction becomes Stop; Stop in details is as large as Open and Close.
- **Climate:** − and + change the shown target at once (pending look) and send 0.8 s after the last press.
- **All off and consequential scenes:** "All off" turns the lights off at once and keeps "Turned off · Undo" for 6 s, restoring the previous on/off, brightness and colour of each light. Scenes run on tap with a 1.5 s confirmation (a check mark), never a persistent highlight; a scene row can instead be bound to a mode entity (`input_select`), whose current option is then highlighted. Away and Sleep-like scenes can be set to need a hold (strategy option).
- **Holds:** unlock, garage and gate movement, alarm actions: a single contact, a filling bar, 1 s in the intercom overlay and 1.5 s elsewhere; cancelled when the finger moves more than 10 dp or leaves the button; fires at completion and shows the result ("Unlocked"); one action per touch. Locks and alarms are left out of generated pages unless the strategy option allows them; a per-entity option can forbid them on the panel.
- **Return to Home:** after 2 minutes without a touch (default; settable per panel, or off), overlays close and the pager jumps to its rest page without animation; never while a finger is down or a command is pending. The rest page is Home, or the panel's own room when set. Home Assistant's more-info dialog, when open, closes through history (`history.back()` while `history.state.opensDialog`), to be verified in the test VM.
- **Overlays appearing under a finger:** an overlay that opens by itself (intercom) ignores touches that started before it, and its buttons arm 600 ms after its first frame.
- **Disconnected:** when `hass.connected` turns false, a "Connecting to Home Assistant…" strip replaces the bar, controls are disabled and no optimistic state is shown; after 45 s the native offline screen takes over (#63).

## Architecture

```
Home Assistant
 ├─ WallView integration (custom_components/wallview, installed through HACS)
 │   ├─ serves wallview.js and the font under /wallview_static/<version>/ (long cache)
 │   ├─ add_extra_js_url (the same URL string as the panel's module_url): cards, strategy
 │   │  and view are defined on every Home Assistant page, so they work in any dashboard
 │   │  and in the editor
 │   ├─ panel_custom "wallview" (no sidebar entry, any user), config {version}
 │   └─ per panel, an explicit option "Show the WallView dashboard": writes
 │      <base URL>/wallview?panel=<device id> to the panel's Dashboard URL entity
 └─ Lovelace dashboard (optional, storage mode, e.g. dashboard-wallview): strategy
    custom:wallview, or its taken-over configuration edited in the dashboard editor

Kiosk (Chromium, signed in as the WallView user) → /wallview[/<url_path>]?panel=<device id>
 └─ wallview-panel: reads the dashboard configuration (lovelace/config), runs the strategy
    (or the default strategy when no dashboard is named or found), renders the pages full
    screen, listens for lovelace_updated and registry changes
```

### Why a panel and not a plain dashboard

A Lovelace dashboard always shows Home Assistant's toolbar (56 CSS px, 17 % of the screen, with tabs, menu, search and Assist buttons). Home Assistant's kiosk mode (`hass.kioskMode`, set by the companion apps' external bus, add-on pages or a `hass-kiosk-mode` window event) hides the menu button and the Add, Search and Edit items and makes the drawer modal; the toolbar stays. No URL parameter or view option hides it; `hui-root`'s `embedded` property and `toolbar` slot are internal. Hiding it from a dashboard means changing `hui-root`'s inner DOM (what the kiosk-mode and WallPanel plugins do), which breaks with Home Assistant releases.

A custom panel is a documented extension point: Home Assistant gives it `hass`, `narrow`, `route` and the panel's configuration, and on a narrow screen shows nothing else around it. The panel renders the same dashboard configuration the editor edits; on a computer the dashboard shows with the toolbar as usual, with the same cards.

What the panel does not get from Lovelace, and how it handles it:
- `hui-card` and `hui-view` behaviour: the panel implements card `visibility` conditions (state, numeric_state, screen, user, and/or), view `visible` (per user), and an error tile when `setConfig` throws. Subviews, badges and view strategies are not supported; a dashboard with another dashboard strategy gets a clear message.
- Third-party and built-in cards: `window.loadCardHelpers()` exists only after the Lovelace panel module has loaded, and loading it from a custom panel needs Home Assistant internals and the whole Lovelace bundle. The panel creates WallView cards directly (`document.createElement`, `setConfig`, `hass`) and shows a static "not supported on the panel" tile for any other type.
- Home Assistant's more-info dialog opens from the panel through the `hass-more-info` event, as from any card.

### Panel

- **Route:** `/wallview` shows the dashboard named in the panel's configuration or, if none is set or it does not exist (`config_not_found`), the default strategy with no stored configuration, so a new panel shows a useful dashboard without any setup. `/wallview/<url_path>` shows a given storage dashboard (Home Assistant requires a hyphen in its URL, for example `dashboard-wallview`).
- **Panel identity:** every kiosk signs in as the same Home Assistant user, so the page learns which panel it runs on only from `?panel=<device id>`. With it: the panel's area becomes the page after Home (and optionally the rest page), and its "Home sensors" default to that area. Without it everything works except those two defaults. All WallView panel devices (manufacturer "WallView") are left out of generated pages regardless.
- **Pager:** one horizontal scroll container, `scroll-snap-type: x mandatory`, `scroll-snap-stop: always` on each page, `overscroll-behavior: contain`, `overflow-anchor: none`, `scrollbar-width: none`, `will-change: transform` (so Chromium composites the scroller although page zoom leaves LCD text on; the Chromium thread is asked to add `--enable-prefer-compositing-to-lcd-text`). Pages are `flex: 0 0 100%; contain: strict`. JavaScript does no work during a swipe: an `IntersectionObserver` only records the page index; dots, `hass` hand-out and timers run on `scrollend` (or `scrollsnapchange`), with a 120 ms debounce where the engine has neither.
- **Rendering:** all pages stay rendered (about 700 elements for 12 pages); the current and adjacent pages render first, the rest in idle callbacks. No `content-visibility`, which would repaint a whole page at the moment it slides in.
- **Updates:** the panel keeps an index from entity id to the cards of the current and adjacent pages and of the open overlay. On each new `hass` it compares `hass.states[id]` and `hass.entities[id]` by identity for the watched ids, plus `connected`, `locale` and `config.unit_system` once, and hands `hass` only to the cards that changed (a plain field and an explicit `requestUpdate()`). The page under an opaque overlay gets nothing. On a page change the new neighbours get the current `hass` once. After a reconnect every state object is new, so every active card renders once.
- **Overlays** (room index, group list, details) are created in idle time after the first frame, so the first open is as fast as later ones; the intercom overlay is created on its first event. They are siblings of the pager, opaque, and open with an `opacity` or `transform` transition on their own layer only.
- **Configuration changes:** `lovelace_updated` for the shown dashboard reloads the configuration; `area_registry_updated`, `device_registry_updated` and `entity_registry_updated` regenerate a strategy dashboard, debounced 2 s, and the DOM is rebuilt only if the generated configuration differs (string comparison).
- **Language and formats:** strings in English and Czech in the bundle, chosen from `hass.locale.language`, plurals through `Intl.PluralRules`. Entity states and attributes are formatted with Home Assistant's own `hass.formatEntityState`, `formatEntityStateToParts` and `formatEntityAttributeValue` (all number formats and display precision), cached per state object; dates and the clock with cached `Intl.DateTimeFormat` instances and `hass.locale.time_format`.
- **Names:** an entity's own name without its device or area prefix where Home Assistant knows it, otherwise its friendly name with the area name stripped from the start, so "Bathroom LED strip" shows as "LED strip" in Bathroom.

### Theme

- The cards and the panel carry the WallView tokens as CSS custom properties in static `:host` rules; nothing is written per update.
- Home Assistant's more-info dialog, toasts and the connection-lost toast live outside the panel and take their theme from the document. The kiosk user is dedicated to panels, so the panel fires `settheme {dark: true}` once when the kiosk user's stored theme is not dark (it is per-user data on the server, so it applies to every panel of that user and to nothing else). They then use Home Assistant's default dark theme.
- The panel never writes theme variables to `document.documentElement` (Home Assistant's `_applyTheme` overwrites them).
- An integration cannot add a Home Assistant theme without `configuration.yaml`; a WallView theme file for people who want the look in the rest of Home Assistant is documented as an option.

### Cards

Lit elements, one bundle; every `customElements.define` and every push to `window.customCards` and `window.customStrategies` is guarded, so a second evaluation of the bundle (for example a user adding it as a dashboard resource too) does nothing. Each card:
- implements `setConfig`, `getCardSize`, `getGridOptions`, `getStubConfig` and a visual editor through `getConfigForm` (Home Assistant's form schema, no own editor code);
- renders only from its own entities, the locale and the connection state;
- never animates while idle (no spinners; the clock text changes once a minute at the minute boundary, only on the current page);
- has no composited layers inside a tile (no `will-change`, no `transform` or `opacity` animation inside the rounded clip);
- uses no Home Assistant internal element except `ha-icon` for user-set icons, and in the editor the view's `hui-card-options` (below).

| Card | Purpose |
|---|---|
| `wallview-tile` | any entity; picks the tile kind from the domain, device class and features |
| `wallview-group` | a group of entities of one domain (other lights, blinds) with the count on and a list |
| `wallview-home` | clock, date, weather, value chips, status slot, scenes |
| `wallview-dimmer`, `wallview-cover`, `wallview-climate`, `wallview-media` | the detail screens, also usable as full-page cards |
| `wallview-intercom` | camera picture, talk, listen, unlock (phase 5 adds two-way audio) |

View type `custom:wallview-view`: a page of up to four (or six) cards in the grid of the mockups. It implements Home Assistant's view contract (`setConfig`, then `hass`, `narrow`, `lovelace`, `index`, `path`, `cards`, `badges`, `isStrategy`). In edit mode, and only then, it wraps each card in Home Assistant's `hui-card-options` and fires `ll-create-card` for "Add card", as Home Assistant's masonry view does; that is the one internal dependency, checked by a rendering test in the test VM for each Home Assistant release. Home Assistant's view editor lists only built-in view types, so a WallView view comes from the strategy and "Take control", or from YAML.

### Strategy

`custom:wallview` (element `ll-strategy-dashboard-wallview`, static `generate(config, hass)`, listed in the "New dashboard" dialog through `window.customStrategies`). A pure function from Home Assistant's registries (`hass.areas`, `hass.devices`, `hass.entities`, `hass.states`) and the panel parameter to a dashboard configuration, so it runs the same in the panel and in the editor and is unit-tested with a table of homes. It does not depend on time.

- **Pages:** Home, then the panel's own area (with `?panel`), then the other areas in Home Assistant's area order; areas with nothing to show are skipped. Options: `hidden_areas`, `area_order`, `tiles_per_page` (4 or 6), `home` (weather, value chips, scenes, mode entity), `rest_page`, `return_home_after`, `allow_locks`, `hold_scenes`.
- **Which entities:** in the area directly or through their device; not hidden, not disabled, no entity category (no config or diagnostic entities), not a WallView panel device.
- **Order and kinds:** lights, blinds (covers), climate, media players, fans, switches, valves, vacuums, then scenes and scripts assigned to the area; locks only with `allow_locks`; temperature and humidity sensors go to the page's bar, other sensors only if chosen.
- **Fitting four tiles:** up to four things get a tile each. With more, the room's main light keeps its own tile (the first light in order that is not an LED strip by name or icon) and the other lights merge into an "Other lights" group tile, then blinds into a group the same way. If it still does not fit, the room continues on a second page; its dots show it, the title stays the room's name.
- **Taking over:** Home Assistant's "Take control" turns the generated configuration into an editable one; after that the strategy no longer changes it.

### Load and reconnect

- **Stale bundle:** custom elements cannot be redefined and Home Assistant reloads the page only when its own version changes, so after an integration update the kiosk would keep running the old bundle. The panel's configuration carries the integration version; the bundle compares its own version with `hass.panels.wallview.config.version` on every panel update and reconnect and reloads the page on a mismatch (at most once every 10 minutes). Bundle and font URLs contain the version, because Home Assistant serves static files with a one-month cache and its service worker serves them stale-while-revalidate.
- **First frame:** the panel sets `data-wallview-ready` on the document element after its first frame with the font loaded, so the kiosk supervisor can keep the native splash up until then (Home Assistant's launch screen with its logo is never seen) and reload a page that never gets there. Proposed to the Chromium and on-panel UI threads.
- **Panel module failing to load:** Home Assistant then shows a blocking `alert()`; the supervisor's missing-ready reload covers it.
- **Font:** registered at document level with `document.fonts.add(new FontFace("WallView Inter", …))` without loading it, so other Home Assistant pages download it only when a WallView card shows text; the panel awaits `load()` before its first render. The subset keeps the `kern` and `tnum` features and pins the `opsz` axis.

## Prototype first

Before the cards are written, a static prototype (five snap pages and one overlay using the mockups' CSS, no Home Assistant, served over HTTP from the Mac) is measured on the panel in Chromium and WebKit, under the panel lock. It answers:
- whether the pager scrolls without raster on every frame (Chromium layer tree and trace: the scroll node has no main-thread repaint reasons, no raster tasks during a swipe);
- swipe frames against the budget below, and whether one fling stops at the next page;
- the pressed-look delay against a swipe that starts on a tile;
- the dimmer drag (arc as a fixed path with `stroke-dashoffset`, knob moved with `transform` on its own layer, halo and track static);
- whether the static gradients band (the reason for a dithered picture);
- in WebKit, whether scroll snapping runs on its scrolling thread. If it does not, WebKit pages by a `transform` on the page strip driven by pointer events, with its own lower budget; Chromium keeps native scrolling.

Tools it needs, in their own PRs: `touchplay` with tap coordinates and horizontal and arc swipes, `touchtest.py` counting until the last flip after release, a Chromium trace tool (`cdptrace.mjs`: `Tracing.start` with `devtools.timeline`, `cc`, `viz`, `input`, `v8`) and a layer tree tool for Chromium, used with a development start of the kiosk that has `--remote-debugging-port`.

## Performance budget

The kiosk shows this page for hours on a Cortex-A35 with Home Assistant's websocket delivering about 6.7 state messages per second ([performance.md](performance.md)). Targets are for Chromium; WebKit gets its own after the prototype.

| Measure | Budget | How |
|---|---|---|
| Frames at rest | no new frame without a visible change (the clock minute; 1 s media progress and camera snapshot only on their overlays) | `flipmon`, with quiet entities |
| Swipe between pages | at most 1 missed vblank per swipe, worst gap ≤ 34 ms, over 40 swipes (p95 reported); first frame ≤ 50 ms after touch-down | `touchplay` horizontal swipes + `flipmon` (`touchtest.py`) |
| Dimmer drag | at most 1 missed vblank per 250 ms arc gesture, main-thread frame ≤ 6 ms | `touchplay` arc + `flipmon`, trace |
| Tap to pressed look | in page: handler to next paint ≤ 1 frame; end to end: touch-down to flip ≤ 50 ms p95 | Event Timing API; `touchplay tap` + `flipmon` |
| Tap to details overlay | first frame ≤ 100 ms, first and later opens | `touchplay tap` + `flipmon` |
| WallView code per `hass` update | ≤ 0.3 ms p95 when nothing shown changed; ≤ 4 ms main thread including style, layout, paint and commit when one tile changes; one frame ≤ 50 ms after a reconnect | trace; in-page counters in debug builds read with `cdpeval.mjs` |
| Home Assistant's own work per message | recorded (outside WallView's control, sets the tap latency tail) | trace |
| Long tasks | no animation frame over 50 ms at rest over 10 min | `long-animation-frame` observer |
| Memory | JS heap, DOM nodes, renderer and GPU memory flat over 24 h with configuration reloads and overlay opens; compared with Home Assistant's default dashboard | `cdpeval.mjs`, `/proc` |
| Layers | background, pager, dots, one per open overlay and the dimmer knob | layer tree tool |
| Bundle | ≤ 80 KB minified, parse and compile measured; font ≤ 120 KB | CI checks sizes; trace |
| Page load to first WallView frame | recorded, after Home Assistant's own start | trace |

Other rules: no `backdrop-filter`, no `filter: blur`, no box-shadow animation, no infinite CSS animation. Album art is displayed at its shown size (Home Assistant's media proxy has no size parameter; Chromium decodes it off the main thread). Camera snapshots use the camera proxy's `width` (it scales in powers of two), are fetched with `cache: "no-store"`, never while the previous fetch is pending, and are decoded before the swap. Timers and 1 s refreshes stop while the display is off.

## Distribution

- Source in `frontend/` (TypeScript, Lit, esbuild; dependencies pinned in `package-lock.json`). The built bundle `custom_components/wallview/frontend/wallview.js` is committed, because HACS installs the integration directory from the repository; CI rebuilds it and fails if it differs.
- The font subset and the background picture are generated by scripts in `tools/` from the bundled `InterVariable.woff2` (OFL, licence file included) and `tokens.json`, committed next to the bundle and checked by CI the same way.
- `manifest.json` gains the dependencies `frontend` and `panel_custom`; the static path, the extra module and the panel are registered once in `async_setup`. `hacs.json`'s minimum Home Assistant version becomes the oldest version tested.
- No separate HACS repository and no `configuration.yaml` change: installing or updating the WallView integration brings the dashboard.

## Testing

- **Unit tests** (Vitest): strategy (homes with many lights, no areas, hidden and diagnostic entities, Czech names, area prefixes, a WallView device in an area), tile kind and tile rule selection, the update index, formatting and plurals, optimistic state and timeouts, the undo snapshot.
- **Rendering tests:** Playwright with Chromium at 480×480 and device scale 1.5 against a fake `hass` built from a recorded registry; screenshots of every screen and state, compared by eye with the mockups and kept as CI artifacts.
- **Integration tests** (pytest, existing suite at 100 % coverage): static path, extra module URL, panel registration, version in the panel configuration, the Dashboard URL option.
- **Test Home Assistant 2026.11.3** in the build VM: install, a non-admin local user like the kiosk's, the panel, the editor (custom view in edit mode with `hui-card-options`), "Take control", `settheme`, closing more-info on return to Home.
- **On the panel**, under the panel lock with `Start` and `Done` in #7: the prototype first, later the real panel page; Dashboard URL switched and set back afterwards; the budget table; screenshots through DevTools.

## Rollout on Jakub's Home Assistant

Only after clean reviews and tests in the VM. New things only: the integration update (the panel and the bundle come with it), optionally a new dashboard "WallView". No existing dashboard, automation, integration or `configuration.yaml` changes; the "Show the WallView dashboard" option is never turned on by an update. The kiosk's Dashboard URL is switched only for announced tests and set back afterwards; switching for good is Jakub's call. Way back: Dashboard URL to the previous value, the previous integration version.

## Open questions

- Intercom: which ring event and camera; until phase 5 only a snapshot picture.
- A cleaning mode (touch lock for 30 s): better in `wallview-touch` for every screen; proposed to #63.
- Panel info from the dashboard: the native (i) screen of #63 could be opened from the room index once the agent offers a way.

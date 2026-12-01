# Home Assistant dashboard

Design of the dashboard people use on the panel: the WallView look, own lightweight cards, a strategy that builds the screens from Home Assistant areas, and a full-screen kiosk view without Home Assistant's toolbar. It is phase 4 of the [project plan](plan/plan.md#ui-in-home-assistant-decided). The screens that must work without Home Assistant (boot, setup, offline, update, screensaver) are native and described in [panel-ui.md](panel-ui.md) (PR #64).

Status: draft for review, not implemented. Mockups of every screen at the panel's full 480×480 px: [`design/ha-dashboard/mockups.html`](design/ha-dashboard/mockups.html). Issue #68.

## Decisions to make

Look and concept (Jakub):

| Question | Options | Recommendation |
|---|---|---|
| Tiles per room page | four (2×2, 143×116 dp); six (2×3, 143×76 dp) | four; six as a strategy option for rooms with many small things |
| What a tap on a tile does | toggles, details through the corner arrow or a long press; opens details, toggling only inside; the icon toggles and the rest opens details (Home Assistant's tile card) | toggles; blinds and the player have their buttons in the tile, climate and sensors open details |
| Rooms with more things than fit | lights (and blinds) merge into one group tile with a list behind it; more pages per room | group tile, a second page only when the room still overflows |
| First page | clock, weather, home sensors, lights on, scenes; a launcher of categories (lights, blinds, cameras, media) | clock page as in the mockup |
| Back to the first page | after 2 min without a touch; never | after 2 min, overlays close too (settable) |

Technical (settled by the review rounds, recommendation in bold):

| Question | Options |
|---|---|
| Where the kiosk shows it | a normal Lovelace dashboard (Home Assistant's toolbar stays, 56 of 320 CSS px; hiding it means patching Home Assistant's internal DOM); **a full-screen panel of the WallView integration that renders a Lovelace dashboard's configuration** |
| Distribution | **inside the WallView integration** (one install, one version, no separate HACS repository); a separate HACS "Dashboard" repository |
| Theme | **tokens built into the cards and the panel, which also sets Home Assistant's variables on itself**; a Home Assistant theme file (needs `frontend: themes:` in `configuration.yaml`, offered as an option) |
| Swipe paging | **native horizontal scrolling with scroll snapping** (runs on the compositor thread); own touch handling and transforms |

## Physical frame

- Display 480×480 px, 72 mm wide (6.67 px/mm). Both engines lay the page out at **320×320 CSS px with `devicePixelRatio` 1.5** (Chromium through its default zoom of 150 %, WebKit through its device scale). This is a contract with the Chromium thread (#60) and the on-panel UI (#63): **1 dp = 1 CSS px = 1.5 px = 0.225 mm**.
- Touch targets at least 44 dp (66 px, 9.9 mm), as the plan asks (60–65 px). Main buttons 56–72 dp.
- Home Assistant sees a narrow screen (under 870 CSS px): its sidebar is a closed drawer, its dialogs open full screen.
- The kiosk disables pinch zoom and overscroll navigation (Chromium thread's flags); the dashboard needs no browser gesture.

## Look

- Colours from the [design kit](design/README.md#colour-tokens), dark only. Derived tokens for state: lights on `#FBBF24` (warm), heating `#F97316`, media `#8B5CF6`; blinds open and selections use Primary `#0A84FF`; locked/done Success, warnings Warning, errors Error.
- Cards: Elevated at 66 % over the background (`rgba(30, 41, 59, 0.66)`), a 1 px line `rgba(148, 163, 184, 0.12)`, radius 20 dp (16 dp for small elements).
- Glass: one static background (soft blue light at the bottom edges over Surface), painted once, under translucent cards. No `backdrop-filter`, no live blur, no animated background.
- Glow: only a static gradient inside a tile whose thing is on (warm for a light, blue for open blinds, violet for playing media), and the halo behind the dimmer value. No animated glow.
- Type: Inter (bundled, variable font subset to Latin and Latin Extended-A); clock 64 dp Light; big values 22–60 dp Semibold or Light; page title 18 dp Semibold; tile name 15 dp Medium; secondary text 13 dp at least. Numbers use tabular figures and the locale's decimal separator ("22,4 °C" in Czech).
- Icons: own line icons in the design kit's style (24 dp grid, 2 dp stroke) for domains and device classes; an icon set on an entity in Home Assistant (`mdi:…`) is shown through Home Assistant's `ha-icon`.
- The Home Assistant logo is not used anywhere. Empty and error states use the WallView logo or a home icon.

### Shared design tokens

The offline screen of `wallview-ui` and the dashboard must not jump when one replaces the other. Proposal: one token file `docs/design/tokens.json` (colours, type sizes in dp, radii, spacing, the background picture), read by `wallview-ui` at build time and turned into the dashboard's CSS custom properties at build time. Agreed in #7 with the on-panel UI thread before implementation.

## Screens

See the mockups for each.

- **Home:** clock, date, weather (`weather.*`), up to three home sensors as chips (temperature, humidity, CO₂ of the panel's area, or chosen), a card "3 lights on · All off" shown only while lights are on, up to four scenes (the active one highlighted when Home Assistant reports it).
- **Room:** one page per area, title, the area's temperature or humidity sensor and the time in the bar, at most four tiles.
- **Tile kinds:** toggle (light, switch, fan, input boolean), blinds (position, ▲ ▼ in the tile), media (art, title, play/pause), climate (current and target), lock (state, unlock only in details with a hold), scene or script (runs on tap), read-only state (sensor, binary sensor, a status like a washer), group (count on, all off, list behind it).
- **Group list:** rows of 54 dp with switches; a tap on a row opens the item's details.
- **Details (overlays over the page):** circular dimmer for lights (brightness, colour temperature or colours when supported), blinds with large buttons and a draggable window, climate with − and +, modes, media player. Swiping sideways in a light's details moves to the next light of the room.
- **Door intercom (overlay over anything):** opens on a ring event (phase 5), camera picture, Talk, Listen, Unlock (1 s hold), close.
- **Other entities:** Home Assistant's own more-info dialog as a fallback (slow on the panel, about 1 s; only for things without own details).
- **Not here:** screensaver with photos (a later card in Home Assistant, see the plan), offline and update screens (`wallview-ui`).

## Interaction

- Tap acts on touch-up within 8 dp of touch-down; the tile shows its pressed state on touch-down in the next frame.
- Long press (450 ms) opens details; the corner arrow does the same for people who do not know the gesture.
- Swipe sideways between pages; dots at the bottom show the page. Within details, a vertical list scrolls; nothing scrolls on room pages.
- Back: the arrow at the top left closes an overlay; the page under it is unchanged.
- Commands show the expected state at once (optimistic) and settle when Home Assistant reports the new state; if it does not within 5 s, the tile returns to the real state and shows a short error line.
- Sliders and the dimmer send at most four commands a second while dragging and the exact value on release; − and + of climate send 0.8 s after the last press.
- After 2 minutes without a touch, overlays close and the pager returns to the first page (configurable, off possible). The intercom overlay stays until closed or the call ends.
- Dangerous actions (unlock, open a garage door, alarm off) need a 1 s hold with a filling bar, never a single tap.

## Architecture

```
Home Assistant
 ├─ WallView integration (custom_components/wallview, installed through HACS)
 │   ├─ serves frontend/wallview.js and the font under /wallview_static/ (long cache, version in the URL)
 │   ├─ add_extra_js_url: cards, strategy and view are defined on every Home Assistant page,
 │   │  so they work in any dashboard and in the editor
 │   └─ panel_custom "wallview" (not in the sidebar, any user): the kiosk page /wallview/<dashboard>
 └─ Lovelace dashboard "WallView" (optional, storage mode): strategy custom:wallview,
    or its taken-over configuration edited in the dashboard editor

Kiosk (Chromium, signed in as the WallView user) → /wallview/<dashboard>
 └─ wallview-panel: reads the dashboard configuration (lovelace/config), runs the strategy if
    the dashboard has one (or the default strategy when no dashboard exists), renders the pages
    full screen, listens for lovelace_updated
```

### Why a panel and not a plain dashboard

A Lovelace dashboard always shows Home Assistant's toolbar (56 CSS px, 17 % of the screen; with tabs, menu, search and Assist buttons). Home Assistant's own kiosk mode (`hass.kioskMode`, set only by the companion apps) hides some buttons but not the toolbar. Hiding it from a dashboard means changing the inner DOM of `hui-root` (what the kiosk-mode and WallPanel plugins do), which breaks with Home Assistant releases.

A custom panel is a documented extension point: Home Assistant gives it `hass`, `narrow`, `route` and the panel's configuration and shows nothing else around it on a narrow screen. The panel renders the same dashboard configuration the editor edits, so the dashboard stays editable in Home Assistant; on a computer the dashboard shows with the toolbar as usual, with the same cards.

Costs of the panel approach:
- Third-party cards (Mushroom, Bubble Card) in a WallView dashboard are created through `window.loadCardHelpers()`, which Home Assistant defines only once the Lovelace panel module has loaded. The panel loads WallView cards directly and supports other cards only after checking a reliable way to get the helpers (to be settled in review).
- Home Assistant's more-info dialog opens from the panel through the `hass-more-info` event, as from any card.

### Panel

- **Route:** `/wallview` shows the dashboard named in the panel's configuration (default: a dashboard with URL `wallview` if it exists, otherwise the default strategy with no stored configuration, so a new panel shows a useful dashboard without any setup); `/wallview/<url_path>` shows a given dashboard. The kiosk's Dashboard URL is set to that page.
- **Pager:** one horizontal scroll container with `scroll-snap-type: x mandatory`, one child per page (100 % wide). Scrolling runs on the compositor thread with `wallview-touch`'s 120 Hz resampled touch input; JavaScript does nothing during a swipe. The current page is found with an `IntersectionObserver` (also for the dots), not with scroll events.
- **Only the visible page works:** pages that are not visible or adjacent get no `hass` updates and are rendered with `content-visibility: hidden` until they become adjacent; on a page change the new neighbours get the current `hass` once.
- **Overlays** (details, intercom) are created on first use and reused; they are siblings of the pager, so the pager keeps its scroll position.
- **Configuration changes:** `lovelace_updated` for the shown dashboard reloads the configuration (subscribable by non-admin users); a change of areas or entities (`area_registry_updated`, `entity_registry_updated`) regenerates a strategy dashboard, debounced.
- **Language:** strings in English and Czech in the bundle, chosen from `hass.locale.language`; numbers and dates with `Intl` and Home Assistant's locale settings (24-hour clock follows `time_format`).

### Cards

Lit elements, one bundle. Each card:
- implements `setConfig`, `getCardSize`, `getGridOptions` and a visual editor through `getConfigForm` (Home Assistant's form schema, no own editor code);
- renders only from the states of its own entities: `shouldUpdate` compares `hass.states[id]` objects by identity (Home Assistant replaces only the objects of entities that changed), and the locale and the theme;
- never animates while idle (no spinners: a pending command shows a static pressed look; the clock updates its text once a minute at the minute boundary);
- uses no Home Assistant internal element except `ha-icon` for user-set icons, so a Home Assistant release cannot break it silently.

| Card | Purpose |
|---|---|
| `wallview-tile` | any entity; picks the tile kind from the domain and its features |
| `wallview-group` | a group of entities of one domain (lights, blinds) with count, all off and a list |
| `wallview-home` | clock, date, weather, sensor chips, lights on, scenes |
| `wallview-dimmer`, `wallview-cover`, `wallview-climate`, `wallview-media` | the detail screens, also usable as full-page cards |
| `wallview-intercom` | camera picture, talk, listen, unlock (phase 5 adds two-way audio) |

View type `custom:wallview-view`: a page of up to four (or six) cards in the grid of the mockups. In Home Assistant's editor it shows the same grid at 320×320 dp with the editor's usual card controls.

### Strategy

`custom:wallview` (dashboard strategy, listed in Home Assistant's "New dashboard" dialog through `window.customStrategies`). Pure function from Home Assistant's registries (`hass.areas`, `hass.devices`, `hass.entities`, `hass.states`) to a dashboard configuration, so it runs the same in the panel and in the editor and is unit-tested with a table of homes.

- **Pages:** Home first, then one page per area in Home Assistant's area order; areas without anything to show are skipped. Options: `hidden_areas`, `area_order`, `tiles_per_page` (4 or 6), `home` (weather, sensors, scenes), `return_home_after`.
- **Which entities:** in the area directly or through their device; not hidden, not disabled, no entity category (no config or diagnostic entities), not the panel's own device, not unavailable for more than a day.
- **Order and kinds:** lights, blinds (covers), climate, media players, fans, locks, switches, valves, vacuums, then scenes and scripts assigned to the area; temperature and humidity sensors go to the page's bar, other sensors only if chosen.
- **Fitting four tiles:** up to four things get a tile each; with more, lights merge into a group tile, then blinds; if it still does not fit, the room continues on a second page ("Living room 2/2").
- **Taking over:** Home Assistant's "Take control" turns the generated configuration into an editable one; after that the strategy no longer changes it.

## Performance budget

The kiosk shows this page for hours on a Cortex-A35 with Home Assistant's websocket delivering about 6.7 state messages per second ([performance.md](performance.md)). The page must cost almost nothing at rest and react in the next frame.

| Measure | Budget | How |
|---|---|---|
| Frames at rest | 0 new frames in 10 s, except the minute change of the clock | `flipmon` on the panel |
| Swipe between pages | motionFps ≥ 55, first frame ≤ 50 ms after touch-down | `touchplay` horizontal swipes + `flipmon` (`touchtest.py` with a horizontal mode) |
| Tap to pressed look | next frame (≤ 17 ms after the touch reaches the page) | `touchplay tap` + `flipmon` |
| Tap to details overlay | first frame ≤ 100 ms (Home Assistant's more-info: about 1 s) | same |
| WallView code per `hass` update | ≤ 2 ms main thread, median | DevTools performance trace over CDP (`cdpeval.mjs`) |
| Bundle | ≤ 80 KB minified, ≤ 30 KB compressed; font ≤ 120 KB | CI checks the sizes |
| Page load to first WallView frame | measured and recorded, after Home Assistant's own startup | CDP trace |

Other rules: no `backdrop-filter`, no `filter: blur`, no box-shadow animation, no infinite CSS animation; images (album art, camera snapshots) at the size shown (Home Assistant's camera proxy with `width`), decoded off the main thread (`decoding="async"`); one compositing layer for the pager, one per open overlay.

## Distribution

- Source in `frontend/` (TypeScript, Lit, esbuild; dependencies pinned in `package-lock.json`). The built bundle `custom_components/wallview/frontend/wallview.js` is committed, because HACS installs the integration directory from the repository; CI rebuilds it and fails if it differs, so the committed file always matches the source.
- The font subset is generated from the bundled `InterVariable.woff2` by a script in `tools/` and committed next to the bundle (OFL, licence file included); CI checks it the same way.
- The integration's version (manifest) is part of the bundle URL, so a browser never keeps an old bundle after an update.
- No separate HACS repository and no `configuration.yaml` change: installing or updating the WallView integration brings the dashboard. The optional theme file for the rest of Home Assistant is documented separately.

## Testing

- **Unit tests** (Vitest): strategy (homes with many lights, no areas, hidden and diagnostic entities, Czech names), tile kind selection, formatting, grouping, optimistic state.
- **Rendering tests:** Playwright with Chromium at 480×480 and device scale 1.5 against a fake `hass` built from a recorded registry; screenshots of every screen, compared by eye with the mockups and kept as CI artifacts.
- **Integration tests** (pytest, existing suite): static path, extra JavaScript URL and panel registration.
- **Test Home Assistant 2026.11.3** in the build VM: install, a non-admin local user like the kiosk's, the panel and the editor, "Take control".
- **On the panel**, under the panel lock with `Start` and `Done` in #7: Dashboard URL switched to the panel page and back afterwards, the budget table measured, screenshots through DevTools.

## Rollout on Jakub's Home Assistant

Only after clean reviews and tests in the VM. New things only: the integration update (the panel and the bundle come with it), optionally a new dashboard "WallView". No existing dashboard, automation, integration or `configuration.yaml` changes. The kiosk's Dashboard URL is switched only for announced tests and set back afterwards; the switch to the new dashboard for good is Jakub's call. Way back: Dashboard URL to the previous value, the previous integration version.

## Open questions

- Intercom: which ring event and camera; until phase 5 only a snapshot picture.
- Whether third-party cards are supported inside the panel (see "Costs of the panel approach").
- WebKit as backup engine: the same page must work there (scroll snapping, `IntersectionObserver`, `content-visibility`); to be checked on the panel.

# Home Assistant dashboard

WallView ships the navy Dusk dashboard with the Home Assistant integration. The full-screen kiosk builds Home, illustrated directories and room pages from Home Assistant areas. The integration also registers WallView cards and a view for ordinary Lovelace dashboards. Boot, setup, offline, update and screensaver screens belong to the [native panel UI](panel-ui.md).

## Start with the generated dashboard

1. Assign devices to areas in Home Assistant. An entity's own area overrides its device's area. Assign the panel device too if it should favour its own room.
2. Open `/wallview` on the existing Home Assistant origin for automatic generation. The integration's **Show the WallView dashboard** option sets the kiosk route and adds the panel device ID. If the URL already points to a WallView dashboard, it keeps that path and updates the ID.
3. For custom settings, create a storage dashboard with a URL path such as `dashboard-studio`. Put one of the following examples in its raw configuration editor. Open `/wallview/dashboard-studio?panel=studio_device` on the kiosk. Replace all example paths, device IDs, area IDs and entity IDs with your own. Use the Home Assistant device registry ID for `panel`, distinct from an area ID or display light entity ID.

**Check the path before relying on room filters.** If the named configuration is missing (`config_not_found`), the kiosk falls back to the default strategy without your exclusions. A dashboard using a different strategy is unsupported. The kiosk accepts the flat form below or a strategy with only `type` and an `options` mapping containing all other settings.

### Local panel

For a panel assigned to `studio` in a home with three areas, hide the other two. The panel rests on its room page and returns there after a minute. Home remains reachable. An empty scenes list leaves room for shortcuts.

```yaml
strategy:
  type: custom:wallview
  panel: studio_device
  rest_page: panel
  return_home_after: 60
  hidden_areas: [hall, kitchen]
  home:
    scenes: []
```

The URL's non-empty `?panel=` overrides the strategy's `panel`. It selects the first room, default indoor readings and display tracking. **It does not restrict which rooms appear.** New areas appear automatically unless hidden. If the panel has no generated room page, the rest page falls back to Home.

### Central panel

Use Home as the starting point for the whole household. With no panel ID in the strategy or URL, `area_order` determines the first rooms. With an ID, the panel's own included room comes first and the remaining rooms follow the specified order. Unlisted areas follow in registry order.

```yaml
strategy:
  type: custom:wallview
  area_order: [hall, kitchen, studio]
  rest_page: home
  home:
    weather: weather.courtyard
    temperature: sensor.hall_temperature
    humidity: sensor.hall_humidity
    scenes: []
```

The default idle timeout is 120 seconds. Set `return_home_after: 0` to disable the timed return. Without a panel ID there is no panel display tracking. Explicit indoor sensors still work.

### Mixed use across several panels

Share one dashboard between `/wallview/dashboard-shared?panel=kitchen_device` and `/wallview/dashboard-shared?panel=hall_device`. Each rests in its own room and can reach the same shared directories. Use separate dashboards for different exclusion lists.

```yaml
strategy:
  type: custom:wallview
  hidden_areas: [workshop]
  rest_page: panel
  home:
    scenes: [scene.reading, scene.dinner, script.finish_evening]
  hold_scenes: [script.finish_evening]
  doorbell:
    camera: camera.porch
    ring: binary_sensor.porch_visitor
```

**Scenes and modes.** Home shows up to four existing scenes or scripts in the order you supply. Without `home.scenes`, the strategy selects up to four visible scenes without an area. Set `home.mode: input_select.house_mode` to show the first four options of an existing helper instead, with its current option highlighted. When neither produces buttons, the generated kiosk shows directory shortcuts and access to Rooms. Swiping still reaches the directories with scenes or a mode displayed. On Home, `hold_scenes` requires a one-second hold. A separate room tile for the same entity can still run on tap.

**Doorbell.** The example adds a manual Home shortcut and listens for a visitor sensor changing from off to on. Keep just `camera` for manual use. See [Door intercom](intercom.md) for event filtering, display wake, audio requirements, snapshot fallback and optional hold-to-unlock. The intercom is a generated kiosk overlay. It uses one explicitly configured camera and starts muted.

## Home values and activities

### Dynamic weather

Home defaults to the first weather entity in Home Assistant's states. Set `home.weather` as in the central example to choose a specific one. Indoor readings default to the first eligible temperature and humidity sensors in the panel's area. Home uses Home Assistant's time zone, `sun.sun` for day and night, and solar azimuth when available. The daylight fallback runs from 06:00 to 18:00. The house lights up with the scoped lights and switches to winter artwork in December through February or when the weather state contains snow.

Local SVG artwork supplies clouds, fog, rain, snow, lightning and night effects. Room windows and the blinds view share the outside backdrop. The weather entity and sun drive changes, with a minute tick for time-based updates.

### Automatic activities

No activity configuration is required. This minimal dashboard can show `vacuum.floor_robot`, `binary_sensor.dishwasher_running` and `sensor.washing_machine_operation_state` as they become active.

```yaml
strategy:
  type: custom:wallview
```

- Vacuums appear while cleaning, paused or returning. Tap an activity to expand it. Pause is available while cleaning and return to base while cleaning or paused, only when the vacuum advertises each action.
- SmartThings washers and dryers use the machine state from the entity registry, regardless of sensor or device names. Running and paused cycles appear separately for each device. A job phase, progress or estimated completion time alone never starts a job. Tap a running cycle to see its phase when Home Assistant provides a translation. For devices reporting both washer and dryer signals under one device ID, map the intended cycle and metrics explicitly.
- For other washers and dishwashers, discovery looks for English appliance names in entity IDs or device names. It prefers a running binary sensor and also recognises status or state sensors such as `_operation_state` and `_job_state`. Common active values include `on`, `running`, `washing`, `rinsing`, `spinning`, `drying` and `paused`. These appliances show status only.
- Home shows up to two jobs per page, with a progress bar when a percentage is available. The outside reading moves beside the date while jobs are shown. Use the more button to cycle through jobs and available weather and indoor readings. Activities disappear when inactive, unavailable or unknown. The activity strip works independently of `allow_more_info` and room tile generation.

### Map an appliance explicitly

Use the raw state values from Home Assistant when discovery misses a device or its integration uses different names. The mapping below replaces automatic discovery for the mapped device. Other devices remain automatic.

```yaml
strategy:
  type: custom:wallview
  home:
    activities:
      - kind: washer
        entity: sensor.laundry_cycle
        name: Laundry
        active_states: [agitate, final_spin]
        progress: sensor.laundry_percent
        remaining: sensor.laundry_finish
      - kind: dryer
        entity: sensor.drying_cycle
        active_states: [run, pause]
        phase: sensor.drying_stage
        remaining: sensor.drying_finish
      - kind: dishwasher
        entity: binary_sensor.kitchen_cycle
        active_states: ["on"]
      - kind: vacuum
        entity: vacuum.floor_robot
        name: Floor cleaner
```

Use `washer`, `dryer`, `dishwasher` or `vacuum`. For laundry and dishwashing, `active_states` replaces the default match with exact, case-sensitive strings. Vacuum states are fixed. Quote YAML strings such as `"on"`.

Progress is a percentage from 0 to 100. Remaining time can be a duration with a recognised unit (minutes by default) or a finish timestamp. WallView looks for same-device sensors such as `_progress`, `_remaining_time` and `_end_time`, with explicit IDs taking precedence. It can also read `progress` and `remaining_time` attributes from the activity entity. Missing or invalid values can leave just the status. Pause and return states suppress metrics. WallView never invents a cycle duration.

## Screens

Swipe horizontally from Home through the available Lights, Blinds and Climate directories, then through the room pages. The room title opens the index and the back arrow on a page goes Home. The Lights directory lists lit rooms first, then sorts by most recent state change, keeping the order stable while you view the directory. Door, garage and gate covers stay on room pages.

### Scope and hidden areas

The generated kiosk builds each directory from the included room pages, including individual IDs collected into WallView group tiles. Select a room for its devices or the house button for all included rooms in that directory. A single blind or thermostat opens its own editor directly. In a list, tap a light to toggle it, use its more button for details, or tap a blind or thermostat for its editor.

- Home's light count, **Turn off**, **Undo** and the room index light badges use eligible individual lights from the generated scope. Turn off offers Undo for six seconds. Undo restores saved settings only for lights still eligible and off.
- Generated list commands recheck registry visibility and the original area before sending. Missing entries, hidden or categorised entities, WallView devices, Home Assistant groups and entities that moved out of their assigned area are excluded. Directory counts can still reflect the generated membership until a rebuild.
- `hidden_areas` removes room pages and excludes activities and their metric sensors in those areas. Activities without an area may still appear. Home's open-item warnings scan visible door and window sensors, locks and garage or gate covers across areas, including hidden rooms. Explicit Home sensors, the panel's default readings and actions inside scenes or scripts can also reach beyond the displayed rooms. Use Home Assistant permissions for access control.

### Group sliders and presets

No slider configuration is needed. Controls depend on the selected list and each device's current capabilities. A dash means the eligible devices have different or missing readings. Drag to preview a value and release to send it. Cancelling the gesture or changing the slider's target set or allowed values during the drag can discard the change.

| List | What the control sends | Example and fallback |
|---|---|---|
| Lights | Power for on/off lights, brightness for dimmable lights, five hue presets for colour-capable lights | With a relay light, dimmer and RGB lamp, 50% affects the dimmer and RGB lamp. A hue affects only the RGB lamp. Zero brightness turns off the dimmable subset. Positive values and hues can turn lights on. |
| Blinds | Vertical position from 0% closed to 100% open, with 0%, 50% and 100% presets. Stop uses its own capability. | A blind that only opens and closes stays accessible individually. One that supports Stop but lacks position control can still receive Stop. |
| Climate | A single target temperature shared by compatible active thermostats in the Home Assistant temperature unit | A 0.5 °C thermostat and a 1 °C thermostat with whole-degree minima share whole degrees within their overlapping range. Off, range-only and incompatible units are skipped. With no common target the slider disappears. |

Unknown and unavailable devices are skipped for group controls. Individual rows remain available for inspection when a shared control is missing. A room's **Other lights** list covers just those members, so its slider leaves the separately displayed main light alone.

### Tile rule

Tap a light, switch or fan to toggle it. A media tile plays or pauses and a scene or script runs. The more button opens details when available. Tap the body of a blind, thermostat, door cover or lock tile to open its controls. In the cover editor, opening or closing a door, gate or garage requires a hold.

The **Other lights** tile turns off lit members. If all are off, it turns on the non-strip lights, or all members if every light is a strip. These direct tile actions use the tile's configured entities. Home Assistant groups can have members in other rooms. Check group membership separately from the directory filters.

## Interaction

- Swipe horizontally to change pages. Up to five dots appear during scrolling and disappear after 850 ms. Directories and lists scroll vertically. Swipe up from the bottom edge to return Home. An overlay's back arrow returns to the previous screen.
- Unlock, garage and gate movement, alarm actions and held scenes need a hold by a single contact, 1.5 s on detail screens and 1 s for scenes and in the intercom. The pointer is captured on the control. The hold is cancelled when the finger moves more than 10 dp or crosses the control's edge, lifts, loses its capture or is cancelled by the browser, when a second finger touches the page, when the page loses the foreground, a detail screen opens, the display turns off, the pager moves or the slot of the holding card is hidden, and when the view closes, is retargeted or removed or the control is disabled or offers another action or state meanwhile. A held Lock never turns into Unlock, and a scene that another client runs during the hold is not run again. No hold starts or completes while the managed display is off, and a held control takes no ordinary tap. At completion only the action, entity and state shown when the finger went down are sent.
- The pressed feedback uses a light overlay. Pending controls can show the requested value while waiting for Home Assistant. A “Not responding” message means confirmation did not arrive. Check the actual device state before repeating an action.
- In the individual dimmer, drag the arc or tap the band for a 10% step. The dial runs from 1% to 100% and the power button switches the light off. Available controls depend on the light's colour modes.
- The colour editor offers twelve hues and Pastel or Vivid saturation. White or colour temperature presets depend on the device. Integrations can report a nearby hue after converting the request to their supported gamut. The editor uses the service context and reported colour to track the selected field. An active effect can obscure the colour indication.
- Drag an individual blind's window to set its position on release. Use the thermostat's minus and plus buttons for target temperature and the mode controls for supported HVAC modes. Media controls depend on the player.
- On loss of the Home Assistant connection, controls are disabled. The connection notice appears after a delay or on interaction. Idle navigation waits for the intercom to close. See [Answering](intercom.md#answering) for call controls and behaviour on disconnect.

## Architecture

### Why a panel and not a plain dashboard

The integration registers a custom panel at `/wallview` to use the full kiosk screen without the Lovelace toolbar. It reads a named dashboard with `lovelace/config` and creates WallView elements directly. Ordinary Lovelace remains available for editing. The integration requests Home Assistant's default dark theme when the panel opens with a different theme selection. Use a dedicated kiosk account because theme preferences can affect other sessions for the same user.

### Strategy

The [strategy](../frontend/src/strategy.ts) generates Home and room views. The [kiosk](../frontend/src/panel.ts) adds the illustrated directories, shortcut handling, area checks and intercom at runtime. Home Assistant's **Take control** saves editable views and removes strategy generation. Those views no longer follow registry changes automatically. **A standalone or taken-over Home card lacks the kiosk's generated directory scope.** Its light action can include visible lights from other areas or lights without an area. Keep the strategy for the scoped experience.

- The strategy skips areas with no eligible tiles. Room entities need a registry entry and state. Hidden entities, configuration and diagnostic categories and devices made by WallView are omitted.
- Room order by domain is lights, covers, climate, media players, fans, switches, valves, vacuums, locks, scenes and scripts. Valves and vacuums require `allow_more_info: true`. Locks require `allow_locks: true`, which also affects the [intercom](intercom.md#unlocking).
- Square panels default to four tiles per page. Tall displays matching `(max-aspect-ratio: 5/7)` default to six. Set `tiles_per_page` to 4 or 6 to override this. When a room overflows, the first non-strip light keeps its tile, falling back to the first light. Additional lights are grouped if there are at least two. Blinds are grouped next if needed. Remaining tiles continue on later pages.

### Cards

Use the `custom:` prefix in Lovelace YAML. The [entry module](../frontend/src/index.ts) registers these cards, the `custom:wallview-view` view and the `custom:wallview` dashboard strategy.

| Card | Purpose |
|---|---|
| `wallview-home` | Clock, house, values, activities, status, scenes or mode |
| `wallview-tile` | One entity, with actions selected from its domain and features |
| `wallview-group` | A list of lights or blinds presented as a tile |
| `wallview-dimmer`, `wallview-cover`, `wallview-climate`, `wallview-media`, `wallview-lock` | Individual detail cards in Lovelace, represented as tiles that open details in the kiosk |

The kiosk skips subviews and views with their own strategy. Unsupported card types get a placeholder. Home Assistant's more-info dialog handles some entities without a WallView editor. The intercom uses Home Assistant's camera stream component and has no standalone WallView card.

### Load, reload and reconnect

The panel tracks the current page, neighbours, rest page and active overlays. It prepares other pages during idle time and refreshes aggregate counts separately from individual entity updates. It watches dashboard and registry changes and can regenerate the pages. A rebuild attempts to restore the current area.

After a bounded wait of up to three seconds for the font and then for two animation frames, or five seconds if no frame comes, the panel adds `#wallview-ready` through `history.replaceState`. The five seconds cover a page loaded while the panel sleeps: the on-panel UI's clock, Black screensaver and display off are all opaque surfaces over the browser, cage then sends it no frame callbacks and Chromium runs no animation frames. Before this bound, a Home Assistant restart while the clock showed reloaded the dashboard into a page that could never mark itself ready, and the kiosk counted misses until someone woke the panel (2026-12-18). Version and build checks guard against stale modules. The normal rest condition for a pending reload or rebuild is 30 seconds without touch, no overlay and no pending command. A tracked display turning off or a 30-minute wait can bypass those conditions. An active pointer or open intercom still blocks the change.

## Distribution

The [integration](../custom_components/wallview/frontend.py) serves the committed frontend directory under `/wallview_static/<version>-<digest>/`. The digest is the first eight hexadecimal characters of the SHA-256 of `wallview.js`. Home Assistant registers that same module globally and as the panel entry point. No additional dashboard resource or separate HACS install is needed.

- The entry module and its static imports register cards, the view, strategy, panel shell and lazy detail elements. Opening the kiosk loads the panel implementation. Details load on demand or during idle preparation. The entry module registers the local Inter font without forcing an immediate download.
- The build resolves the [design tokens](design/tokens.json) and Lit CSS templates into a content-hashed local CSS file. Registering elements alone does not fetch it. The first card, view or detail waits for a shared fetch before its initial update. The lazy panel module waits before defining the implementation. Lit applies the individual sheets inside shadow roots. Never load the combined file as a document stylesheet.
- Dusk artwork ships alongside the bundle under `dusk/`. The intercom's camera picture comes from Home Assistant. See [Dashboard build](dashboard-build.md) for asset generation, cache invalidation, loader checks and size accounting.

## Prototype first

The [static prototype](design/ha-dashboard/prototype.html) and [mockups](design/ha-dashboard/mockups.html) document earlier design experiments. The generated dashboard and its local artwork are the production implementation.

## Performance budget

The table below records engineering targets for the original square-panel design. These are not measurements of the current Dusk dashboard. The JavaScript size check counts static imports and all emitted JavaScript separately. Account for the stylesheet, font and illustrations separately when evaluating first use.

| Measure | Budget | How |
|---|---|---|
| Frames at rest | no new frame without a visible change (apart from clock updates, active media and live camera playback) | `flipmon`, with quiet entities |
| Swipe between pages | at most 1 missed vblank per swipe, worst gap ≤ 34 ms, no late flips, over 40 swipes (p95 reported). First frame ≤ 50 ms after touch-down. Misses while the finger is down and in the snap tail reported apart, the tail checked once against a trace | `touchtest.py … hswipe 20` |
| Dimmer, window and volume drags | at most 1 missed vblank per 250 ms gesture, main-thread frame ≤ 6 ms | `touchtest.py … arc 20 240 240 138` (the dial's centre line), `scroll` at the window's x, `hswipe` at the volume's y and trace |
| Pressed look | trigger (the 60 ms timer or touch-up) to flip ≤ 50 ms p95, so touch-down to flip ≤ 115 ms; in page, handler to next paint ≤ 1 frame on the touch-up path | `touchtest.py … tap` with 30 and 150 ms holds and Event Timing API |
| Tap to details overlay | touch-up to the presented frame that contains the overlay ≤ 100 ms, first and later opens, and to the colour choice and back (`flipmon` cannot tell it from the pressed-look frame) | a User Timing mark at touch-up in debug builds and the frame presentation in `cdptrace.mjs`; `touchtest.py … tap` for the last flip |
| WallView code per `hass` update | ≤ 0.3 ms p95 when nothing shown changed, ≤ 4 ms main thread including style, layout, paint and commit when one tile changes, one frame ≤ 50 ms after a reconnect | trace and in-page counters in debug builds read with `cdpeval.mjs` |
| Aggregates (status slot, room index) | ≤ 1 ms per 2 Hz recomputation with 1900 entities | trace with a recorded registry |
| Home Assistant's own work per message | recorded (outside WallView's control, sets the tap latency tail) | trace |
| Long tasks | no animation frame over 50 ms at rest over 10 min, including configuration rebuilds | `long-animation-frame` observer |
| Memory | JS heap, DOM nodes, renderer and GPU memory flat over 24 h with configuration reloads, overlay opens, and leaving and returning to the panel page, compared with Home Assistant's default dashboard | `cdpeval.mjs`, `/proc` |
| Layers | background, pager, dots, list scrollers of open overlays, one per open overlay, the dimmer knob and dial (dimmer view only; the colour choice adds no layer), a hold bar while held | layer tree tool |
| Bundle | what every page loads (`wallview.js` and the chunks it imports statically) ≤ 80 KiB minified, all emitted JavaScript ≤ 164 KiB | JavaScript size check (`frontend/size.mjs`) and trace |
| Page load to first WallView frame | recorded, after Home Assistant's own start | trace |

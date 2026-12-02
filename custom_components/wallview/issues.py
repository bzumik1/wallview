"""Repair issues of WallView panels: fault restarts, overheating and kernel crashes."""

from datetime import datetime, timedelta
import math
import time
from typing import Final, TypedDict

from homeassistant.config_entries import ConfigEntry
from homeassistant.const import Platform
from homeassistant.core import (
    CALLBACK_TYPE,
    Event,
    EventStateChangedData,
    HomeAssistant,
    State,
    callback,
)
from homeassistant.helpers import entity_registry as er, issue_registry as ir
from homeassistant.helpers.event import (
    async_track_state_change_event,
    async_track_time_interval,
)
from homeassistant.helpers.storage import Store
from homeassistant.util.hass_dict import HassKey

from .const import (
    DOMAIN,
    FAULT_RESTARTS_UNIQUE_ID_SUFFIXES,
    ISSUE_FAULT_RESTARTS,
    KIND_KERNEL_CRASH,
    KIND_OVERHEATING,
)
from .pairing import esphome_entry

STORAGE_KEY: Final = f"{DOMAIN}.issues"
STORAGE_VERSION: Final = 1
SAVE_DELAY: Final = 10
FAULT_WINDOW: Final = 24 * 3600
FAULT_LIMIT: Final = 3
CLEAR_AFTER: Final = 7 * 24 * 3600
KEEP_RESTARTS: Final = 100
CHECK_INTERVAL: Final = timedelta(hours=1)
INCIDENT_ISSUES: Final = (KIND_OVERHEATING, KIND_KERNEL_CRASH)


class PanelHealth(TypedDict):
    """What a panel's repair issues are derived from."""

    counter: float | None
    confirmed: float
    restarts: list[float]
    fault_issue: bool
    incidents: dict[str, float]


def issue_id(key: str, entry_id: str) -> str:
    """Return the repair issue ID of a panel."""
    return f"{key}_{entry_id}"


def counter_value(state: State | None) -> float | None:
    """Return the value of a counter state, None when it has none."""
    if state is None:
        return None
    try:
        value = float(state.state)
    except ValueError:
        return None
    return value if math.isfinite(value) and value >= 0 else None


@callback
def fault_restarts_entity_id(hass: HomeAssistant, entry: ConfigEntry) -> str | None:
    """Return the entity ID of the panel's Fault restarts sensor."""
    if (esphome := esphome_entry(hass, entry)) is None:
        return None
    return next(
        (
            entity.entity_id
            for entity in er.async_entries_for_config_entry(
                er.async_get(hass), esphome.entry_id
            )
            if entity.domain == Platform.SENSOR
            and entity.unique_id.endswith(FAULT_RESTARTS_UNIQUE_ID_SUFFIXES)
        ),
        None,
    )


class PanelIssues:
    """Raise and clear the repair issues of approved panels."""

    def __init__(self, hass: HomeAssistant) -> None:
        """Initialize the issue state."""
        self.hass = hass
        self._store: Store[dict[str, PanelHealth]] = Store(
            hass, STORAGE_VERSION, STORAGE_KEY
        )
        self._panels: dict[str, PanelHealth] = {}
        self._entries: dict[str, ConfigEntry] = {}
        self._sensors: dict[str, str | None] = {}

    async def async_load(self) -> None:
        """Load the stored state and check the issues every hour."""
        stored = await self._store.async_load() or {}
        self._panels = {
            entry_id: panel
            for entry_id, panel in stored.items()
            if self.hass.config_entries.async_get_entry(entry_id) is not None
        }
        async_track_time_interval(
            self.hass, self._async_check, CHECK_INTERVAL, cancel_on_shutdown=True
        )

    def _data_to_save(self) -> dict[str, PanelHealth]:
        """Return the state to store."""
        return self._panels

    def _panel(self, entry_id: str) -> PanelHealth:
        """Return the state of a panel, creating it on first use."""
        return self._panels.setdefault(
            entry_id,
            PanelHealth(
                counter=None,
                confirmed=0.0,
                restarts=[],
                fault_issue=False,
                incidents={},
            ),
        )

    @callback
    def async_setup_entry(self, entry: ConfigEntry) -> CALLBACK_TYPE:
        """Restore a panel's issues and follow its Fault restarts sensor."""
        self._entries[entry.entry_id] = entry
        self._async_update(entry, time.time())
        stop_tracking = self._async_track(entry)

        @callback
        def unload() -> None:
            stop_tracking()
            self._entries.pop(entry.entry_id, None)
            self._sensors.pop(entry.entry_id, None)
            if entry.disabled_by is not None:
                self._async_delete_issues(entry.entry_id)

        return unload

    @callback
    def async_remove_entry(self, entry_id: str) -> None:
        """Forget a removed panel."""
        self._async_delete_issues(entry_id)
        if self._panels.pop(entry_id, None) is not None:
            self._store.async_delay_save(self._data_to_save, SAVE_DELAY)

    @callback
    def async_incident(self, entry: ConfigEntry, kind: object) -> None:
        """Count an incident that raises an issue of its own."""
        if kind not in INCIDENT_ISSUES or entry.entry_id not in self._entries:
            return
        now = time.time()
        self._panel(entry.entry_id)["incidents"][str(kind)] = now
        self._async_update(entry, now)

    @callback
    def _async_track(self, entry: ConfigEntry) -> CALLBACK_TYPE:
        """Follow the Fault restarts sensor, also when it appears or is renamed."""
        stop_state: CALLBACK_TYPE | None = None

        @callback
        def state_changed(event: Event[EventStateChangedData]) -> None:
            self._async_counter(entry, event.data["new_state"], event.data["old_state"])

        @callback
        def resolve(event: Event[er.EventEntityRegistryUpdatedData] | None) -> None:
            nonlocal stop_state
            entity_id = fault_restarts_entity_id(self.hass, entry)
            if (
                entry.entry_id in self._sensors
                and self._sensors[entry.entry_id] == entity_id
            ):
                return
            if stop_state is not None:
                stop_state()
                stop_state = None
            self._sensors[entry.entry_id] = entity_id
            if entity_id is None:
                return
            stop_state = async_track_state_change_event(
                self.hass, entity_id, state_changed
            )
            self._async_counter(entry, self.hass.states.get(entity_id), None)

        @callback
        def is_sensor(event_data: er.EventEntityRegistryUpdatedData) -> bool:
            return event_data["entity_id"].startswith(f"{Platform.SENSOR}.")

        stop_registry = self.hass.bus.async_listen(
            er.EVENT_ENTITY_REGISTRY_UPDATED, resolve, event_filter=is_sensor
        )
        resolve(None)

        @callback
        def stop() -> None:
            stop_registry()
            if stop_state is not None:
                stop_state()

        return stop

    @callback
    def _async_counter(
        self, entry: ConfigEntry, new_state: State | None, old_state: State | None
    ) -> None:
        """Count the rise of a panel's Fault restarts counter."""
        panel = self._panel(entry.entry_id)
        now = time.time()
        counter = panel["counter"]
        if counter is not None and counter_value(old_state) == counter:
            panel["confirmed"] = now
        if (value := counter_value(new_state)) is None:
            return
        if counter is not None and value > counter:
            restarts = (
                max(1, round(value - counter))
                if now - panel["confirmed"] <= FAULT_WINDOW
                else 1
            )
            panel["restarts"].extend([now] * min(restarts, KEEP_RESTARTS))
        panel["counter"] = value
        panel["confirmed"] = now
        self._async_update(entry, now)

    @callback
    def _async_check(self, now: datetime) -> None:
        """Confirm the counters and clear issues that are older than 7 days."""
        timestamp = now.timestamp()
        for entry_id, entry in self._entries.items():
            panel = self._panel(entry_id)
            entity_id = self._sensors.get(entry_id)
            if (
                entity_id is not None
                and panel["counter"] is not None
                and counter_value(self.hass.states.get(entity_id)) == panel["counter"]
            ):
                panel["confirmed"] = timestamp
            self._async_update(entry, timestamp)

    @callback
    def _async_update(self, entry: ConfigEntry, now: float) -> None:
        """Bring a panel's issues in line with its state and store it."""
        panel = self._panel(entry.entry_id)
        panel["restarts"] = [
            restart for restart in panel["restarts"] if now - restart < CLEAR_AFTER
        ][-KEEP_RESTARTS:]
        recent = sum(1 for restart in panel["restarts"] if now - restart < FAULT_WINDOW)
        if recent >= FAULT_LIMIT:
            panel["fault_issue"] = True
        elif not panel["restarts"]:
            panel["fault_issue"] = False
        panel["incidents"] = {
            kind: last
            for kind, last in panel["incidents"].items()
            if now - last < CLEAR_AFTER
        }
        self._async_set_issue(entry, ISSUE_FAULT_RESTARTS, panel["fault_issue"])
        for kind in INCIDENT_ISSUES:
            self._async_set_issue(entry, kind, kind in panel["incidents"])
        self._store.async_delay_save(self._data_to_save, SAVE_DELAY)

    @callback
    def _async_set_issue(self, entry: ConfigEntry, key: str, active: bool) -> None:
        """Create or delete one repair issue of a panel."""
        if not active:
            ir.async_delete_issue(self.hass, DOMAIN, issue_id(key, entry.entry_id))
            return
        ir.async_create_issue(
            self.hass,
            DOMAIN,
            issue_id(key, entry.entry_id),
            is_fixable=False,
            severity=ir.IssueSeverity.WARNING,
            translation_key=key,
            translation_placeholders={"name": entry.title},
        )

    @callback
    def _async_delete_issues(self, entry_id: str) -> None:
        """Delete all repair issues of a panel."""
        for key in (ISSUE_FAULT_RESTARTS, *INCIDENT_ISSUES):
            ir.async_delete_issue(self.hass, DOMAIN, issue_id(key, entry_id))


DATA_ISSUES: HassKey[PanelIssues] = HassKey(f"{DOMAIN}_issues")

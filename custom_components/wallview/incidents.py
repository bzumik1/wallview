"""Panel incidents: replay after Home Assistant's start and the integration's event."""

import asyncio
from collections import Counter
from functools import partial
import logging
import re
import time
from typing import Final, NotRequired, TypedDict

import probatio

from homeassistant.config_entries import ConfigEntry
from homeassistant.const import EVENT_HOMEASSISTANT_STOP
from homeassistant.core import (
    CALLBACK_TYPE,
    Event,
    HomeAssistant,
    SupportsResponse,
    callback,
)
from homeassistant.exceptions import HomeAssistantError
from homeassistant.helpers.start import async_at_started
from homeassistant.helpers.storage import Store
from homeassistant.util.hass_dict import HassKey

from .const import (
    ACTION_REPLAY_INCIDENTS,
    DOMAIN,
    ESPHOME_DOMAIN,
    EVENT_INCIDENT,
    INCIDENT_FIELDS,
)
from .issues import PanelIssues
from .pairing import action_name, entry_for_device

_LOGGER = logging.getLogger(__name__)

STORAGE_KEY: Final = f"{DOMAIN}.incidents"
STORAGE_VERSION: Final = 1
SAVE_DELAY: Final = 1
KEEP_SECONDS: Final = 7 * 24 * 3600
KEEP_PER_PANEL: Final = 500
FIELD_LENGTH: Final = 255
REPLAY_TIMEOUT: Final = 25
INCIDENT_ID: Final = re.compile(r"[A-Za-z0-9_-][A-Za-z0-9._-]{0,79}")
RUNS_AFTER_STOP: Final = 55


class Incident(TypedDict):
    """What the integration remembers of one incident.

    `caught` tells whether automations could catch the incident when it
    arrived; `data` is kept only while the incident waits to be fired.
    """

    entry_id: str
    received: float
    caught: bool
    fired: bool
    data: NotRequired[dict[str, str]]


class IncidentLog(TypedDict):
    """The stored incident state."""

    panels: list[str]
    incidents: dict[str, Incident]


class Incidents:
    """Pass on the incidents that arrived before automations could catch them."""

    def __init__(self, hass: HomeAssistant, issues: PanelIssues) -> None:
        """Initialize the incident state."""
        self.hass = hass
        self._issues = issues
        self._store: Store[IncidentLog] = Store(hass, STORAGE_VERSION, STORAGE_KEY)
        self._log = IncidentLog(panels=[], incidents={})
        self._replayed: set[str] = set()
        self._started = False
        self._stopped_at: float | None = None
        self._unsaved = False
        self._writing = False

    async def async_load(self) -> None:
        """Load the stored incidents and fire the waiting ones once started."""
        if (stored := await self._store.async_load()) is not None:
            self._log = stored
        entries = self.hass.config_entries
        self._log["panels"] = [
            entry_id
            for entry_id in self._log["panels"]
            if entries.async_get_entry(entry_id) is not None
        ]
        self._log["incidents"] = {
            incident_id: incident
            for incident_id, incident in self._log["incidents"].items()
            if entries.async_get_entry(incident["entry_id"]) is not None
        }
        async_at_started(self.hass, self._async_fire_waiting)
        self.hass.bus.async_listen_once(EVENT_HOMEASSISTANT_STOP, self._async_stopping)

    @callback
    def _async_stopping(self, event: Event) -> None:
        """Note when Home Assistant began to stop."""
        self._stopped_at = time.monotonic()

    @callback
    def _automations_listening(self) -> bool:
        """Return whether automations can catch an incident now.

        Home Assistant arms automations only at the end of its start and
        starts no automation runs from 60 s after it began to stop.
        """
        return self._started and (
            self._stopped_at is None
            or time.monotonic() - self._stopped_at < RUNS_AFTER_STOP
        )

    def _data_to_save(self) -> IncidentLog:
        """Return the state to store."""
        return self._log

    @callback
    def _async_save(self) -> None:
        """Keep each panel's newest incidents of the last 7 days and store them."""
        incidents = self._log["incidents"]
        now = time.time()
        counts: Counter[str] = Counter()
        for incident_id in reversed(list(incidents)):
            incident = incidents[incident_id]
            counts[incident["entry_id"]] += 1
            if (
                counts[incident["entry_id"]] > KEEP_PER_PANEL
                or now - incident["received"] >= KEEP_SECONDS
            ):
                del incidents[incident_id]
        if self._stopped_at is None:
            self._store.async_delay_save(self._data_to_save, SAVE_DELAY)
            return
        self._unsaved = True
        if not self._writing:
            self._writing = True
            self.hass.async_create_task(self._async_write(), f"{DOMAIN} save incidents")

    async def _async_write(self) -> None:
        """Save the incidents without delay until no change is left."""
        try:
            while self._unsaved:
                self._unsaved = False
                await self._store.async_save(self._log)
        finally:
            self._writing = False

    @callback
    def async_setup_entry(self, entry: ConfigEntry) -> CALLBACK_TYPE:
        """Replay a panel's incidents once Home Assistant has started."""
        panels = self._log["panels"]
        if not self._started and entry.entry_id in panels:
            self._replayed.add(entry.entry_id)
        if entry.entry_id not in panels:
            panels.append(entry.entry_id)
            self._async_save()
        cancel = async_at_started(self.hass, partial(self._async_start_replay, entry))

        @callback
        def unload() -> None:
            cancel()
            self._replayed.discard(entry.entry_id)

        return unload

    @callback
    def async_remove_entry(self, entry_id: str) -> None:
        """Forget a removed panel and its incidents."""
        self._log["panels"] = [
            panel for panel in self._log["panels"] if panel != entry_id
        ]
        self._log["incidents"] = {
            incident_id: incident
            for incident_id, incident in self._log["incidents"].items()
            if incident["entry_id"] != entry_id
        }
        self._async_save()

    @callback
    def async_handle_incident(self, event: Event) -> None:
        """Remember an incident and pass it on if no automation could catch it."""
        incident_id = event.data.get("incident_id")
        if not isinstance(incident_id, str) or not INCIDENT_ID.fullmatch(incident_id):
            return
        if (entry := entry_for_device(self.hass, event.data.get("device_id"))) is None:
            return
        incidents = self._log["incidents"]
        if incident_id in incidents:
            return
        caught = self._automations_listening()
        repeat = event.data.get("repeat") == "true"
        replay_only = caught and repeat and entry.entry_id not in self._replayed
        incident = Incident(
            entry_id=entry.entry_id, received=time.time(), caught=caught, fired=False
        )
        data = {
            key: value[:FIELD_LENGTH]
            for key in INCIDENT_FIELDS
            if isinstance(value := event.data.get(key), str)
        }
        if not caught:
            incident["data"] = data
        elif repeat and entry.entry_id in self._replayed:
            self._async_fire(data)
            incident["fired"] = True
        incidents[incident_id] = incident
        if not replay_only:
            self._issues.async_incident(entry, event.data.get("kind"))
        self._async_save()

    @callback
    def _async_fire(self, data: dict[str, str]) -> None:
        """Fire the integration's own incident event."""
        self.hass.bus.async_fire(EVENT_INCIDENT, {**data, "repeat": "false"})

    @callback
    def _async_fire_waiting(self, hass: HomeAssistant) -> None:
        """Fire every incident that arrived before Home Assistant was running."""
        self._started = True
        waiting = False
        for incident in self._log["incidents"].values():
            if (data := incident.pop("data", None)) is not None:
                self._async_fire(data)
                incident["fired"] = True
                waiting = True
        if waiting:
            self._async_save()

    @callback
    def _async_start_replay(self, entry: ConfigEntry, hass: HomeAssistant) -> None:
        """Start the replay of a panel as a task of its entry."""
        entry.async_create_background_task(
            hass, self._async_replay(entry), f"{DOMAIN} replay incidents"
        )

    async def _async_replay(self, entry: ConfigEntry) -> None:
        """Ask a panel to send its queued incidents and re-send its history."""
        hass = self.hass
        name = action_name(hass, entry, ACTION_REPLAY_INCIDENTS)
        if name is None or not hass.services.has_service(ESPHOME_DOMAIN, name):
            _LOGGER.debug("%s cannot replay incidents", entry.title)
            return
        try:
            async with asyncio.timeout(REPLAY_TIMEOUT):
                await hass.services.async_call(
                    ESPHOME_DOMAIN,
                    name,
                    blocking=True,
                    return_response=hass.services.supports_response(
                        ESPHOME_DOMAIN, name
                    )
                    is SupportsResponse.ONLY,
                )
        except (HomeAssistantError, TimeoutError, probatio.Invalid) as error:
            _LOGGER.info("Could not replay the incidents of %s: %s", entry.title, error)


DATA_INCIDENTS: HassKey[Incidents] = HassKey(f"{DOMAIN}_incidents")

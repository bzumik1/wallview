"""Panel incidents: replay after Home Assistant's start and the integration's event."""

import asyncio
from functools import partial
import logging
import time
from typing import Final, NotRequired, TypedDict

from homeassistant.config_entries import ConfigEntry
from homeassistant.core import (
    CALLBACK_TYPE,
    CoreState,
    Event,
    HomeAssistant,
    SupportsResponse,
    callback,
)
from homeassistant.exceptions import HomeAssistantError
from homeassistant.helpers.start import async_at_started
from homeassistant.helpers.storage import Store
from homeassistant.util.hass_dict import HassKey

from .const import ACTION_REPLAY_INCIDENTS, DOMAIN, ESPHOME_DOMAIN, EVENT_INCIDENT
from .issues import PanelIssues
from .pairing import action_name, entry_for_device

_LOGGER = logging.getLogger(__name__)

STORAGE_KEY: Final = f"{DOMAIN}.incidents"
STORAGE_VERSION: Final = 1
SAVE_DELAY: Final = 1
KEEP_SECONDS: Final = 7 * 24 * 3600
KEEP_COUNT: Final = 500
REPLAY_TIMEOUT: Final = 25


class Incident(TypedDict):
    """What the integration remembers of one incident.

    `data` is kept only while the incident waits to be fired at the start.
    """

    entry_id: str
    received: float
    running: bool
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

    async def async_load(self) -> None:
        """Load the stored incidents and fire the waiting ones once started."""
        if (stored := await self._store.async_load()) is not None:
            self._log = stored
        self._log["panels"] = [
            entry_id
            for entry_id in self._log["panels"]
            if self.hass.config_entries.async_get_entry(entry_id) is not None
        ]
        async_at_started(self.hass, self._async_fire_waiting)

    def _data_to_save(self) -> IncidentLog:
        """Return the state to store."""
        return self._log

    @callback
    def _async_save(self) -> None:
        """Drop old incidents and store the rest."""
        incidents = self._log["incidents"]
        now = time.time()
        for incident_id in list(incidents):
            if (
                len(incidents) <= KEEP_COUNT
                and now - incidents[incident_id]["received"] < KEEP_SECONDS
            ):
                break
            del incidents[incident_id]
        self._store.async_delay_save(self._data_to_save, SAVE_DELAY)

    @callback
    def async_setup_entry(self, entry: ConfigEntry) -> CALLBACK_TYPE:
        """Replay a panel's incidents once Home Assistant has started."""
        panels = self._log["panels"]
        if self.hass.state is not CoreState.running and entry.entry_id in panels:
            self._replayed.add(entry.entry_id)
        if entry.entry_id not in panels:
            panels.append(entry.entry_id)
            self._async_save()
        cancel = async_at_started(self.hass, partial(self._async_replay, entry))

        @callback
        def unload() -> None:
            cancel()
            self._replayed.discard(entry.entry_id)

        return unload

    @callback
    def async_remove_entry(self, entry_id: str) -> None:
        """Forget a removed panel."""
        if entry_id in self._log["panels"]:
            self._log["panels"].remove(entry_id)
            self._async_save()

    @callback
    def async_handle_incident(self, event: Event) -> None:
        """Remember an incident and pass it on if no automation could catch it."""
        incident_id = event.data.get("incident_id")
        if not isinstance(incident_id, str) or not incident_id:
            return
        if (entry := entry_for_device(self.hass, event.data.get("device_id"))) is None:
            return
        running = self.hass.state is CoreState.running
        repeat = event.data.get("repeat") == "true"
        incidents = self._log["incidents"]
        if (known := incidents.get(incident_id)) is not None:
            if running and not repeat and known.pop("data", None) is not None:
                known["running"] = True
                self._async_save()
            return
        data = {
            key: value for key, value in event.data.items() if isinstance(value, str)
        }
        incident = Incident(
            entry_id=entry.entry_id, received=time.time(), running=running, fired=False
        )
        if not running:
            incident["data"] = data
        elif repeat and entry.entry_id in self._replayed:
            self._async_fire(data)
            incident["fired"] = True
        incidents[incident_id] = incident
        self._issues.async_incident(entry, event.data.get("kind"))
        self._async_save()

    @callback
    def _async_fire(self, data: dict[str, str]) -> None:
        """Fire the integration's own incident event."""
        self.hass.bus.async_fire(EVENT_INCIDENT, {**data, "repeat": "false"})

    @callback
    def _async_fire_waiting(self, hass: HomeAssistant) -> None:
        """Fire every incident that arrived before Home Assistant was running."""
        waiting = False
        for incident in self._log["incidents"].values():
            if (data := incident.pop("data", None)) is not None:
                self._async_fire(data)
                incident["fired"] = True
                waiting = True
        if waiting:
            self._async_save()

    async def _async_replay(self, entry: ConfigEntry, hass: HomeAssistant) -> None:
        """Ask a panel to send its queued incidents and re-send its history."""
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
        except (HomeAssistantError, TimeoutError) as error:
            _LOGGER.info("Could not replay the incidents of %s: %s", entry.title, error)


DATA_INCIDENTS: HassKey[Incidents] = HassKey(f"{DOMAIN}_incidents")

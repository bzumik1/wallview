"""Home Assistant's language for WallView panels whose Language select is Automatic."""

import logging

from homeassistant.config_entries import ConfigEntry
from homeassistant.const import EVENT_CORE_CONFIG_UPDATE, EVENT_SERVICE_REGISTERED
from homeassistant.core import CALLBACK_TYPE, Event, HomeAssistant, callback
from homeassistant.exceptions import HomeAssistantError
from homeassistant.util.hass_dict import HassKey

from .const import ACTION_LANGUAGE, DOMAIN, ESPHOME_DOMAIN, EVENT_LANGUAGE_REQUESTED
from .pairing import action_name, entry_for_device

_LOGGER = logging.getLogger(__name__)


class Languages:
    """Send Home Assistant's language to every approved panel."""

    def __init__(self, hass: HomeAssistant) -> None:
        """Initialize the set of panels."""
        self.hass = hass
        self._entries: dict[str, ConfigEntry] = {}

    @callback
    def async_setup(self) -> None:
        """Listen for panel requests, new panel actions and language changes."""
        self.hass.bus.async_listen(EVENT_LANGUAGE_REQUESTED, self._async_requested)
        self.hass.bus.async_listen(EVENT_SERVICE_REGISTERED, self._async_registered)
        self.hass.bus.async_listen(EVENT_CORE_CONFIG_UPDATE, self._async_config_updated)

    @callback
    def async_setup_entry(self, entry: ConfigEntry) -> CALLBACK_TYPE:
        """Send the language to a panel now and whenever it may have changed."""
        self._entries[entry.entry_id] = entry
        self._async_send_in_background(entry)

        @callback
        def forget() -> None:
            self._entries.pop(entry.entry_id, None)

        return forget

    async def async_send(self, entry: ConfigEntry) -> None:
        """Send Home Assistant's language to a panel that has the action."""
        name = action_name(self.hass, entry, ACTION_LANGUAGE)
        if name is None or not self.hass.services.has_service(ESPHOME_DOMAIN, name):
            return
        await self.hass.services.async_call(
            ESPHOME_DOMAIN,
            name,
            {"language": self.hass.config.language},
            blocking=True,
        )

    async def _async_try_send(self, entry: ConfigEntry) -> None:
        """Send the language and log instead of raising."""
        try:
            await self.async_send(entry)
        except HomeAssistantError as error:
            _LOGGER.warning(
                "Could not send Home Assistant's language to %s: %s", entry.title, error
            )

    @callback
    def _async_send_in_background(self, entry: ConfigEntry) -> None:
        """Send the language without waiting for the panel."""
        entry.async_create_background_task(
            self.hass, self._async_try_send(entry), f"{DOMAIN} language"
        )

    async def _async_requested(self, event: Event) -> None:
        """Answer a panel that asks for the language after it connects."""
        entry = entry_for_device(self.hass, event.data.get("device_id"))
        if entry is not None and entry.entry_id in self._entries:
            await self._async_try_send(entry)

    @callback
    def _async_registered(self, event: Event) -> None:
        """Send the language once a panel's language action appears."""
        if event.data.get("domain") != ESPHOME_DOMAIN:
            return
        for entry in list(self._entries.values()):
            if event.data.get("service") == action_name(
                self.hass, entry, ACTION_LANGUAGE
            ):
                self._async_send_in_background(entry)

    @callback
    def _async_config_updated(self, event: Event) -> None:
        """Send the language to every panel after the core configuration changes."""
        for entry in list(self._entries.values()):
            self._async_send_in_background(entry)


DATA_LANGUAGES: HassKey[Languages] = HassKey(f"{DOMAIN}_languages")

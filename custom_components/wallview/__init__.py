"""The WallView integration: kiosk sign-in, dashboard, incidents, update results, filler words and language of WallView panels."""

import probatio

from homeassistant.auth import EVENT_USER_REMOVED, EVENT_USER_UPDATED
from homeassistant.config_entries import ConfigEntry
from homeassistant.const import ATTR_DEVICE_ID
from homeassistant.core import HomeAssistant, ServiceCall, callback
from homeassistant.exceptions import ServiceValidationError
from homeassistant.helpers import (
    config_validation as cv,
    device_registry as dr,
    entity_registry as er,
)
from homeassistant.helpers.typing import ConfigType

from .const import (
    DOMAIN,
    EVENT_PANEL_INCIDENT,
    EVENT_SIGN_IN_REQUESTED,
    EVENT_UPDATE_RESULT,
    SERVICE_REGENERATE_VOICE_FILLERS,
)
from .dashboard import async_restore_on_remove
from .frontend import async_setup_frontend
from .incidents import DATA_INCIDENTS, Incidents
from .issues import DATA_ISSUES, PanelIssues
from .language import DATA_LANGUAGES, Languages
from .pairing import (
    DATA_PAIRINGS,
    Pairings,
    PairView,
    async_remove_issue,
    async_remove_kiosk_credentials,
    entry_for_device,
)
from .updates import DATA_UPDATES, UpdateResults
from .voice_fillers import DATA_FILLERS, VoiceFillers

CONFIG_SCHEMA = cv.config_entry_only_config_schema(DOMAIN)

type WallViewConfigEntry = ConfigEntry[None]


@callback
def _async_setup_fillers(hass: HomeAssistant) -> None:
    """Set up the filler words and the action that synthesizes them again."""
    fillers = VoiceFillers(hass)
    fillers.async_setup()
    hass.data[DATA_FILLERS] = fillers

    @callback
    def regenerate(call: ServiceCall) -> None:
        entry = None
        if (device_id := call.data.get(ATTR_DEVICE_ID)) is not None:
            if (entry := entry_for_device(hass, device_id)) is None:
                raise ServiceValidationError(
                    translation_domain=DOMAIN, translation_key="not_a_panel"
                )
        fillers.async_regenerate(entry)

    hass.services.async_register(
        DOMAIN,
        SERVICE_REGENERATE_VOICE_FILLERS,
        regenerate,
        schema=probatio.Schema({probatio.Optional(ATTR_DEVICE_ID): cv.string}),
    )


async def async_setup(hass: HomeAssistant, config: ConfigType) -> bool:
    """Set up the sign-in endpoint, the listeners and the dashboard."""
    pairings = Pairings(hass)
    hass.data[DATA_PAIRINGS] = pairings
    hass.bus.async_listen(EVENT_USER_UPDATED, pairings.async_check_account)
    hass.bus.async_listen(EVENT_USER_REMOVED, pairings.async_check_account)
    await pairings.async_check_account()
    hass.http.register_view(PairView(pairings))
    hass.bus.async_listen(
        EVENT_SIGN_IN_REQUESTED, pairings.async_handle_sign_in_request
    )
    issues = PanelIssues(hass)
    await issues.async_load()
    hass.data[DATA_ISSUES] = issues
    incidents = Incidents(hass, issues)
    await incidents.async_load()
    hass.data[DATA_INCIDENTS] = incidents
    hass.bus.async_listen(EVENT_PANEL_INCIDENT, incidents.async_handle_incident)
    updates = UpdateResults(hass)
    await updates.async_load()
    hass.data[DATA_UPDATES] = updates
    hass.bus.async_listen(EVENT_UPDATE_RESULT, updates.async_handle_result)
    languages = Languages(hass)
    languages.async_setup()
    hass.data[DATA_LANGUAGES] = languages
    await async_setup_frontend(hass)
    _async_setup_fillers(hass)
    return True


async def async_setup_entry(hass: HomeAssistant, entry: WallViewConfigEntry) -> bool:
    """Set up sign-in, incident replay, update results, repairs, filler words and the language for a panel."""
    entry.async_on_unload(hass.data[DATA_PAIRINGS].async_setup_entry(entry))
    entry.async_on_unload(hass.data[DATA_ISSUES].async_setup_entry(entry))
    entry.async_on_unload(hass.data[DATA_INCIDENTS].async_setup_entry(entry))
    entry.async_on_unload(hass.data[DATA_UPDATES].async_setup_entry(entry))
    entry.async_on_unload(hass.data[DATA_FILLERS].async_setup_entry(entry))
    entry.async_on_unload(hass.data[DATA_LANGUAGES].async_setup_entry(entry))
    return True


async def async_unload_entry(hass: HomeAssistant, entry: WallViewConfigEntry) -> bool:
    """Unload a config entry."""
    return True


async def async_remove_entry(hass: HomeAssistant, entry: WallViewConfigEntry) -> None:
    """Restore the panel's previous page, revoke its kiosk credentials and forget its incidents and update results."""
    try:
        await async_restore_on_remove(hass, entry)
    finally:
        async_remove_issue(hass, entry)
        if (issues := hass.data.get(DATA_ISSUES)) is not None:
            issues.async_remove_entry(entry.entry_id)
        if (incidents := hass.data.get(DATA_INCIDENTS)) is not None:
            incidents.async_remove_entry(entry.entry_id)
        if (updates := hass.data.get(DATA_UPDATES)) is not None:
            updates.async_remove_entry(entry.entry_id)
        await async_remove_kiosk_credentials(hass, entry)


async def async_migrate_entry(hass: HomeAssistant, entry: WallViewConfigEntry) -> bool:
    """Migrate old config entries."""
    if entry.version == 1:
        entity_registry = er.async_get(hass)
        for entity in er.async_entries_for_config_entry(
            entity_registry, entry.entry_id
        ):
            entity_registry.async_remove(entity.entity_id)
        device_registry = dr.async_get(hass)
        for device in dr.async_entries_for_config_entry(
            device_registry, entry.entry_id
        ):
            device_registry.async_remove_device(device.id)
        hass.config_entries.async_update_entry(entry, version=2)
    return True

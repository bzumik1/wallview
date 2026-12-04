"""The WallView integration: kiosk sign-in, dashboard, incidents and update results of WallView panels."""

from homeassistant.config_entries import ConfigEntry
from homeassistant.core import HomeAssistant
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
)
from .dashboard import async_restore_on_remove
from .frontend import async_setup_frontend
from .incidents import DATA_INCIDENTS, Incidents
from .issues import DATA_ISSUES, PanelIssues
from .pairing import (
    DATA_PAIRINGS,
    Pairings,
    PairView,
    async_remove_issue,
    async_remove_kiosk_credentials,
)
from .updates import DATA_UPDATES, UpdateResults

CONFIG_SCHEMA = cv.config_entry_only_config_schema(DOMAIN)

type WallViewConfigEntry = ConfigEntry[None]


async def async_setup(hass: HomeAssistant, config: ConfigType) -> bool:
    """Set up the sign-in endpoint, the listeners and the dashboard."""
    pairings = Pairings(hass)
    hass.data[DATA_PAIRINGS] = pairings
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
    await async_setup_frontend(hass)
    return True


async def async_setup_entry(hass: HomeAssistant, entry: WallViewConfigEntry) -> bool:
    """Set up kiosk sign-in, incident replay, update results and repair issues for a panel."""
    entry.async_on_unload(hass.data[DATA_PAIRINGS].async_setup_entry(entry))
    entry.async_on_unload(hass.data[DATA_ISSUES].async_setup_entry(entry))
    entry.async_on_unload(hass.data[DATA_INCIDENTS].async_setup_entry(entry))
    entry.async_on_unload(hass.data[DATA_UPDATES].async_setup_entry(entry))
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

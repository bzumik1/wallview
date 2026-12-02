"""Point a panel's Dashboard URL at the WallView kiosk page, and back."""

from typing import Any
from urllib.parse import urlencode, urlsplit, urlunsplit

from homeassistant.config_entries import ConfigEntry
from homeassistant.const import STATE_UNAVAILABLE, STATE_UNKNOWN
from homeassistant.core import HomeAssistant, callback
from homeassistant.exceptions import HomeAssistantError
from homeassistant.helpers import device_registry as dr, entity_registry as er

from .const import (
    CONF_PREVIOUS_URL,
    CONF_SHOW_DASHBOARD,
    DOMAIN,
    KIOSK_PATH,
    TEXT_DOMAIN,
)
from .pairing import esphome_entry


class DashboardUrlError(HomeAssistantError):
    """The panel's Dashboard URL cannot be changed."""

    def __init__(self, reason: str) -> None:
        """Keep the reason as the translation key of the form error."""
        super().__init__(translation_domain=DOMAIN, translation_key=reason)
        self.reason = reason


@callback
def dashboard_url_entity(hass: HomeAssistant, entry: ConfigEntry) -> str | None:
    """Return the panel's Dashboard URL text entity, found through its ESPHome entry."""
    esphome = esphome_entry(hass, entry)
    if esphome is None:
        return None
    texts = [
        entity
        for entity in er.async_entries_for_config_entry(
            er.async_get(hass), esphome.entry_id
        )
        if entity.domain == TEXT_DOMAIN
    ]
    for entity in texts:
        unique_id = entity.unique_id.lower()
        if "dashboard_url" in unique_id or "dashboard url" in unique_id:
            return entity.entity_id
    return texts[0].entity_id if len(texts) == 1 else None


@callback
def panel_device_id(hass: HomeAssistant, entry: ConfigEntry) -> str | None:
    """Return the device registry ID of the panel's ESPHome device."""
    esphome = esphome_entry(hass, entry)
    if esphome is None:
        return None
    devices = dr.async_entries_for_config_entry(dr.async_get(hass), esphome.entry_id)
    return devices[0].id if devices else None


def kiosk_url(current: str, device_id: str) -> str:
    """Return the kiosk page on the origin of the current Dashboard URL."""
    parts = urlsplit(current)
    if parts.scheme not in ("http", "https") or not parts.netloc:
        raise DashboardUrlError("dashboard_url_invalid")
    return urlunsplit(
        (parts.scheme, parts.netloc, KIOSK_PATH, urlencode({"panel": device_id}), "")
    )


def is_kiosk_url(url: str) -> bool:
    """Return whether a URL already shows the WallView kiosk page."""
    path = urlsplit(url).path
    return path == KIOSK_PATH or path.startswith(f"{KIOSK_PATH}/")


async def async_apply_dashboard_option(
    hass: HomeAssistant, entry: ConfigEntry, show: bool
) -> dict[str, Any]:
    """Change the Dashboard URL and return the options that record the change."""
    options = dict(entry.options)
    if not show and not options.get(CONF_SHOW_DASHBOARD):
        return {CONF_SHOW_DASHBOARD: False}
    entity_id = dashboard_url_entity(hass, entry)
    device_id = panel_device_id(hass, entry)
    if entity_id is None or device_id is None:
        raise DashboardUrlError("no_dashboard_url")
    state = hass.states.get(entity_id)
    if state is None or state.state in (STATE_UNAVAILABLE, STATE_UNKNOWN, ""):
        raise DashboardUrlError("dashboard_url_unavailable")
    current = state.state
    if show:
        target = kiosk_url(current, device_id)
        if not is_kiosk_url(current):
            options[CONF_PREVIOUS_URL] = current
        options[CONF_SHOW_DASHBOARD] = True
    else:
        previous = options.get(CONF_PREVIOUS_URL)
        target = previous if previous and is_kiosk_url(current) else current
        options = {CONF_SHOW_DASHBOARD: False}
    if target != current:
        await hass.services.async_call(
            TEXT_DOMAIN,
            "set_value",
            {"entity_id": entity_id, "value": target},
            blocking=True,
        )
    return options

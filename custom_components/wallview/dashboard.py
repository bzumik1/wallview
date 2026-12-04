"""Point a panel's Dashboard URL at the WallView kiosk page, and back."""

import asyncio
from dataclasses import dataclass
import logging
from typing import Any
from urllib.parse import parse_qsl, urlencode, urlsplit, urlunsplit

from homeassistant.components.text.const import (
    ATTR_VALUE,
    DOMAIN as TEXT_DOMAIN,
    SERVICE_SET_VALUE,
)
from homeassistant.config_entries import ConfigEntry
from homeassistant.const import ATTR_ENTITY_ID, STATE_UNAVAILABLE, STATE_UNKNOWN
from homeassistant.core import Event, EventStateChangedData, HomeAssistant, callback
from homeassistant.exceptions import HomeAssistantError
from homeassistant.helpers import entity_registry as er
from homeassistant.helpers.event import async_track_state_change_event

from .const import CONF_PREVIOUS_URL, CONF_SHOW_DASHBOARD, KIOSK_PATH
from .pairing import esphome_entry

_LOGGER = logging.getLogger(__name__)

APPLY_TIMEOUT_SECONDS = 10
UNIQUE_ID_SUFFIXES = (
    "/text/dashboard url",
    "/text_info/dashboard url",
    "-text-dashboard_url",
    "-text-dashboard url",
)
PANEL_GONE = ("esphome_missing", "no_dashboard_url")


class DashboardUrlError(Exception):
    """The panel's Dashboard URL cannot be changed; the reason is a form error key."""

    def __init__(self, reason: str) -> None:
        """Keep the reason."""
        super().__init__(reason)
        self.reason = reason


@dataclass(frozen=True)
class DashboardUrl:
    """The panel's Dashboard URL entity, its device and its current value."""

    entity_id: str
    device_id: str
    current: str


@callback
def dashboard_url_entity(hass: HomeAssistant, entry: ConfigEntry) -> tuple[str, str]:
    """Return the panel's Dashboard URL text entity and its device.

    The entity is found through the panel's ESPHome config entry.
    """
    esphome = esphome_entry(hass, entry)
    if esphome is None:
        raise DashboardUrlError("esphome_missing")
    for entity in er.async_entries_for_config_entry(
        er.async_get(hass), esphome.entry_id
    ):
        if entity.domain == TEXT_DOMAIN and entity.unique_id.lower().endswith(
            UNIQUE_ID_SUFFIXES
        ):
            if entity.disabled_by is not None:
                raise DashboardUrlError("dashboard_url_disabled")
            if entity.device_id is None:
                break
            return entity.entity_id, entity.device_id
    raise DashboardUrlError("no_dashboard_url")


@callback
def dashboard_url(hass: HomeAssistant, entry: ConfigEntry) -> DashboardUrl:
    """Return the panel's Dashboard URL as it is now."""
    entity_id, device_id = dashboard_url_entity(hass, entry)
    state = hass.states.get(entity_id)
    if state is None or state.state in (STATE_UNAVAILABLE, STATE_UNKNOWN, ""):
        raise DashboardUrlError("dashboard_url_unavailable")
    return DashboardUrl(entity_id, device_id, state.state)


def is_kiosk_url(url: str) -> bool:
    """Return whether a URL shows the WallView kiosk page."""
    path = urlsplit(url).path
    return path == KIOSK_PATH or path.startswith(f"{KIOSK_PATH}/")


def kiosk_url(current: str, device_id: str) -> str:
    """Return the kiosk page for a panel on the origin of its current URL.

    A URL that already shows the kiosk page keeps its path and query and
    only gets the panel's device ID.
    """
    parts = urlsplit(current)
    if parts.scheme not in ("http", "https") or not parts.netloc:
        raise DashboardUrlError("dashboard_url_invalid")
    if not is_kiosk_url(current):
        return urlunsplit(
            (
                parts.scheme,
                parts.netloc,
                KIOSK_PATH,
                urlencode({"panel": device_id}),
                "",
            )
        )
    query = [
        (key, value)
        for key, value in parse_qsl(parts.query, keep_blank_values=True)
        if key != "panel"
    ]
    query.append(("panel", device_id))
    return urlunsplit(
        (parts.scheme, parts.netloc, parts.path, urlencode(query), parts.fragment)
    )


def restored_url(previous: str, current: str) -> str:
    """Return the previous URL's page on the origin the panel uses now."""
    old = urlsplit(previous)
    now = urlsplit(current)
    return urlunsplit((now.scheme, now.netloc, old.path, old.query, old.fragment))


async def _async_write(hass: HomeAssistant, url: DashboardUrl, target: str) -> None:
    """Write the Dashboard URL and wait until the panel reports it."""
    if url.current == target:
        return
    applied = asyncio.Event()

    @callback
    def changed(event: Event[EventStateChangedData]) -> None:
        new_state = event.data["new_state"]
        if new_state is not None and new_state.state == target:
            applied.set()

    unsubscribe = async_track_state_change_event(hass, [url.entity_id], changed)
    try:
        await hass.services.async_call(
            TEXT_DOMAIN,
            SERVICE_SET_VALUE,
            {ATTR_ENTITY_ID: url.entity_id, ATTR_VALUE: target},
            blocking=True,
        )
        state = hass.states.get(url.entity_id)
        if not applied.is_set() and (state is None or state.state != target):
            async with asyncio.timeout(APPLY_TIMEOUT_SECONDS):
                await applied.wait()
    except TimeoutError:
        raise DashboardUrlError("dashboard_url_not_applied") from None
    except (HomeAssistantError, ValueError) as error:
        _LOGGER.debug(
            "Setting the Dashboard URL of %s failed: %s", url.entity_id, error
        )
        raise DashboardUrlError("cannot_set_dashboard_url") from error
    finally:
        unsubscribe()


async def _async_show(hass: HomeAssistant, entry: ConfigEntry) -> dict[str, Any]:
    """Point the panel at the kiosk page and remember the page it showed."""
    url = dashboard_url(hass, entry)
    target = kiosk_url(url.current, url.device_id)
    previous = (
        entry.options.get(CONF_PREVIOUS_URL)
        if is_kiosk_url(url.current)
        else url.current
    )
    try:
        await _async_write(hass, url, target)
    except DashboardUrlError as error:
        if error.reason == "dashboard_url_not_applied" and previous:
            _LOGGER.warning(
                "%s did not confirm the WallView dashboard; if it shows it later, "
                "its previous Dashboard URL was %s",
                entry.title,
                previous,
            )
        raise
    options: dict[str, Any] = {CONF_SHOW_DASHBOARD: True}
    if previous:
        options[CONF_PREVIOUS_URL] = previous
    return options


async def _async_hide(
    hass: HomeAssistant, entry: ConfigEntry, *, removing: bool = False
) -> dict[str, Any]:
    """Restore the page the panel showed before, while it shows the kiosk page."""
    previous = entry.options.get(CONF_PREVIOUS_URL)
    try:
        url = dashboard_url(hass, entry)
    except DashboardUrlError as error:
        if removing or (
            error.reason not in PANEL_GONE and entry.options.get(CONF_SHOW_DASHBOARD)
        ):
            raise
        if previous and entry.options.get(CONF_SHOW_DASHBOARD):
            _LOGGER.warning(
                "Turned the WallView dashboard off for %s without restoring its "
                "page (%s); set its Dashboard URL to %s by hand if needed",
                entry.title,
                error.reason,
                previous,
            )
        return {CONF_SHOW_DASHBOARD: False}
    if not is_kiosk_url(url.current):
        return {CONF_SHOW_DASHBOARD: False}
    if not previous:
        raise DashboardUrlError("no_previous_url")
    await _async_write(hass, url, restored_url(previous, url.current))
    return {CONF_SHOW_DASHBOARD: False}


async def async_apply_dashboard_option(
    hass: HomeAssistant, entry: ConfigEntry, show: bool
) -> dict[str, Any]:
    """Change the Dashboard URL and return the options that record the change."""
    if show:
        return await _async_show(hass, entry)
    return await _async_hide(hass, entry)


async def async_restore_on_remove(hass: HomeAssistant, entry: ConfigEntry) -> None:
    """Give a removed panel its previous page back, or log what it was."""
    if not entry.options.get(CONF_SHOW_DASHBOARD):
        return
    try:
        await _async_hide(hass, entry, removing=True)
    except DashboardUrlError as error:
        previous = entry.options.get(CONF_PREVIOUS_URL)
        _LOGGER.warning(
            "Could not restore the Dashboard URL of %s (%s); set it on the panel's "
            "ESPHome device%s",
            entry.title,
            error.reason,
            f" to {previous}" if previous else "",
        )


@callback
def form_placeholders(hass: HomeAssistant, entry: ConfigEntry) -> dict[str, str]:
    """Return what the options form shows about the panel's Dashboard URL."""
    unknown = "–"
    try:
        url = dashboard_url(hass, entry)
    except DashboardUrlError:
        return {
            "name": entry.title,
            "current": unknown,
            "target": unknown,
            "previous": entry.options.get(CONF_PREVIOUS_URL) or unknown,
        }
    try:
        target = kiosk_url(url.current, url.device_id)
    except DashboardUrlError:
        target = unknown
    previous = (
        entry.options.get(CONF_PREVIOUS_URL)
        if is_kiosk_url(url.current)
        else url.current
    )
    return {
        "name": entry.title,
        "current": url.current,
        "target": target,
        "previous": previous or unknown,
    }


@callback
def shows_dashboard(hass: HomeAssistant, entry: ConfigEntry) -> bool:
    """Return whether the panel shows the kiosk page, or the stored option."""
    try:
        return is_kiosk_url(dashboard_url(hass, entry).current)
    except DashboardUrlError:
        return bool(entry.options.get(CONF_SHOW_DASHBOARD, False))

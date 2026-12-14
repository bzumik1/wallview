"""Diagnostics of a WallView panel, answered by the panel itself."""

import asyncio
from typing import Any, Final

import probatio

from homeassistant.components.diagnostics import async_redact_data
from homeassistant.config_entries import ConfigEntry
from homeassistant.core import HomeAssistant, SupportsResponse
from homeassistant.exceptions import HomeAssistantError

from .const import (
    ACTION_DIAGNOSTICS,
    CONF_PREVIOUS_URL,
    CONF_REFRESH_TOKEN_ID,
    CONF_USER_ID,
    ESPHOME_DOMAIN,
)
from .pairing import action_name
from .voice_fillers import DATA_FILLERS

DIAGNOSTICS_TIMEOUT: Final = 25
TO_REDACT: Final = {
    "unique_id",
    CONF_USER_ID,
    CONF_REFRESH_TOKEN_ID,
    CONF_PREVIOUS_URL,
}

ERRORS: Final = {
    "not_in_esphome": "The panel is not set up in the ESPHome integration.",
    "action_missing": (
        "The panel's firmware has no diagnostics action with a response,"
        " or the panel has not connected since it was added."
    ),
    "timeout": f"The panel did not answer within {DIAGNOSTICS_TIMEOUT} s.",
    "call_failed": "The panel is offline or the call failed.",
}


def panel_error(error: str) -> dict[str, Any]:
    """Return the diagnostics of a panel that gave no answer."""
    return {"error": error, "message": ERRORS[error]}


async def async_panel_diagnostics(
    hass: HomeAssistant, entry: ConfigEntry
) -> dict[str, Any]:
    """Return the panel's answer to its diagnostics action."""
    if (name := action_name(hass, entry, ACTION_DIAGNOSTICS)) is None:
        return panel_error("not_in_esphome")
    if not hass.services.has_service(ESPHOME_DOMAIN, name) or (
        hass.services.supports_response(ESPHOME_DOMAIN, name) is SupportsResponse.NONE
    ):
        return panel_error("action_missing")
    try:
        async with asyncio.timeout(DIAGNOSTICS_TIMEOUT):
            response = await hass.services.async_call(
                ESPHOME_DOMAIN, name, blocking=True, return_response=True
            )
    except TimeoutError:
        return panel_error("timeout")
    except (HomeAssistantError, probatio.Invalid):
        return panel_error("call_failed")
    return dict(response or {})


async def async_get_config_entry_diagnostics(
    hass: HomeAssistant, entry: ConfigEntry
) -> dict[str, Any]:
    """Return diagnostics for a config entry."""
    return async_redact_data(
        {
            "entry": {
                "version": entry.version,
                "unique_id": entry.unique_id,
                "data": dict(entry.data),
            },
            "panel": await async_panel_diagnostics(hass, entry),
            "voice_fillers": fillers.diagnostics(entry)
            if (fillers := hass.data.get(DATA_FILLERS)) is not None
            else {},
        },
        TO_REDACT,
    )

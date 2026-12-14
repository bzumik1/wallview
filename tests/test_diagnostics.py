"""Test the diagnostics download of a panel."""

import asyncio
from typing import Any
from unittest.mock import patch

from custom_components.wallview.const import CONF_REFRESH_TOKEN_ID, CONF_USER_ID
import probatio
import pytest
from pytest_homeassistant_custom_component.common import MockConfigEntry
from pytest_homeassistant_custom_component.components.diagnostics import (
    _get_diagnostics_for_config_entry,
    get_diagnostics_for_config_entry,
)
from pytest_homeassistant_custom_component.typing import ClientSessionGenerator

from homeassistant.core import HomeAssistant, ServiceCall, SupportsResponse
from homeassistant.exceptions import HomeAssistantError

from .conftest import DEVICE_NAME, DIAGNOSTICS_ACTION, MAC, TITLE

PANEL_ANSWER = {
    "versions": {"wallview": "1.2.3"},
    "incidents": [{"incident_id": "0a1b2c3d-1234-56", "kind": "kernel_crash"}],
}


async def _setup(hass: HomeAssistant, entry: MockConfigEntry) -> None:
    """Set up the WallView entry of a signed-in panel."""
    hass.config_entries.async_update_entry(
        entry, data={CONF_USER_ID: "user-id", CONF_REFRESH_TOKEN_ID: "token-id"}
    )
    assert await hass.config_entries.async_setup(entry.entry_id)
    await hass.async_block_till_done()


def _register(
    hass: HomeAssistant,
    handler: Any,
    supports_response: SupportsResponse = SupportsResponse.ONLY,
) -> None:
    """Register the panel's diagnostics action."""
    hass.services.async_register(
        "esphome", DIAGNOSTICS_ACTION, handler, supports_response=supports_response
    )


@pytest.mark.usefixtures("esphome_entry")
async def test_diagnostics(
    hass: HomeAssistant,
    hass_client: ClientSessionGenerator,
    wallview_entry: MockConfigEntry,
) -> None:
    """Test the download holds the panel's answer and no identifiers."""
    calls: list[ServiceCall] = []

    async def answer(call: ServiceCall) -> dict[str, Any]:
        calls.append(call)
        return PANEL_ANSWER

    _register(hass, answer)
    await _setup(hass, wallview_entry)

    download = await _get_diagnostics_for_config_entry(
        hass, hass_client, wallview_entry
    )

    assert download["data"] == {
        "entry": {
            "version": 2,
            "unique_id": "**REDACTED**",
            "data": {
                CONF_USER_ID: "**REDACTED**",
                CONF_REFRESH_TOKEN_ID: "**REDACTED**",
            },
        },
        "panel": PANEL_ANSWER,
        "voice_fillers": {
            "key": "",
            "key_2": "",
            "held": [],
            "generation": {},
            "attempts": 0,
            "push_error": None,
        },
    }
    assert len(calls) == 1
    assert calls[0].return_response
    text = str(download)
    for secret in (MAC, MAC.replace(":", ""), DEVICE_NAME, TITLE, "token-id"):
        assert secret not in text


async def test_panel_not_in_esphome(
    hass: HomeAssistant,
    hass_client: ClientSessionGenerator,
    wallview_entry: MockConfigEntry,
) -> None:
    """Test a panel without an ESPHome entry."""
    await _setup(hass, wallview_entry)
    download = await get_diagnostics_for_config_entry(hass, hass_client, wallview_entry)
    assert download["panel"] == {
        "error": "not_in_esphome",
        "message": "The panel is not set up in the ESPHome integration.",
    }


@pytest.mark.usefixtures("esphome_entry")
@pytest.mark.parametrize("registered", [False, True])
async def test_action_missing(
    hass: HomeAssistant,
    hass_client: ClientSessionGenerator,
    wallview_entry: MockConfigEntry,
    registered: bool,
) -> None:
    """Test firmware without the action, or with one that gives no response."""
    if registered:
        _register(hass, lambda call: None, SupportsResponse.NONE)
    await _setup(hass, wallview_entry)
    download = await get_diagnostics_for_config_entry(hass, hass_client, wallview_entry)
    assert isinstance(download["panel"], dict)
    assert download["panel"]["error"] == "action_missing"


@pytest.mark.usefixtures("esphome_entry")
async def test_panel_offline(
    hass: HomeAssistant,
    hass_client: ClientSessionGenerator,
    wallview_entry: MockConfigEntry,
) -> None:
    """Test an offline panel gives an error without Home Assistant's error text."""

    async def offline(call: ServiceCall) -> dict[str, Any]:
        raise HomeAssistantError(f"Error connecting to {DEVICE_NAME} at 192.0.2.1")

    _register(hass, offline)
    await _setup(hass, wallview_entry)
    download = await get_diagnostics_for_config_entry(hass, hass_client, wallview_entry)
    assert download["panel"] == {
        "error": "call_failed",
        "message": "The panel is offline or the call failed.",
    }
    assert "192.0.2.1" not in str(download)


@pytest.mark.usefixtures("esphome_entry")
async def test_panel_timeout(
    hass: HomeAssistant,
    hass_client: ClientSessionGenerator,
    wallview_entry: MockConfigEntry,
) -> None:
    """Test a panel that does not answer in time."""

    async def hang(call: ServiceCall) -> dict[str, Any]:
        await asyncio.Event().wait()
        return {}

    _register(hass, hang)
    await _setup(hass, wallview_entry)
    with patch("custom_components.wallview.diagnostics.DIAGNOSTICS_TIMEOUT", 0.01):
        download = await get_diagnostics_for_config_entry(
            hass, hass_client, wallview_entry
        )
    assert isinstance(download["panel"], dict)
    assert download["panel"]["error"] == "timeout"


@pytest.mark.usefixtures("esphome_entry")
async def test_answer_without_data(
    hass: HomeAssistant,
    hass_client: ClientSessionGenerator,
    wallview_entry: MockConfigEntry,
) -> None:
    """Test an action that answers without data."""
    _register(hass, lambda call: None, SupportsResponse.OPTIONAL)
    await _setup(hass, wallview_entry)
    download = await get_diagnostics_for_config_entry(hass, hass_client, wallview_entry)
    assert isinstance(download["panel"], dict)
    assert download["panel"]["error"] == "call_failed"


@pytest.mark.usefixtures("esphome_entry")
async def test_action_with_arguments(
    hass: HomeAssistant,
    hass_client: ClientSessionGenerator,
    wallview_entry: MockConfigEntry,
) -> None:
    """Test an action of a newer firmware that expects arguments."""
    hass.services.async_register(
        "esphome",
        DIAGNOSTICS_ACTION,
        lambda call: {},
        schema=probatio.Schema({probatio.Required("sections"): str}),
        supports_response=SupportsResponse.ONLY,
    )
    await _setup(hass, wallview_entry)
    download = await get_diagnostics_for_config_entry(hass, hass_client, wallview_entry)
    assert isinstance(download["panel"], dict)
    assert download["panel"]["error"] == "call_failed"

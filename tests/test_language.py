"""Test sending Home Assistant's language to WallView panels."""

from unittest.mock import patch

from custom_components.wallview.const import EVENT_LANGUAGE_REQUESTED
import pytest
from pytest_homeassistant_custom_component.common import (
    MockConfigEntry,
    async_mock_service,
)

from homeassistant.core import HomeAssistant, ServiceCall
from homeassistant.exceptions import HomeAssistantError
from homeassistant.helpers import device_registry as dr

from .conftest import DEVICE_NAME, MAC, TITLE

LANGUAGE_ACTION = f"{DEVICE_NAME.replace('-', '_')}_home_assistant_language"


async def _setup(hass: HomeAssistant, entry: MockConfigEntry) -> None:
    """Set up the WallView entry."""
    assert await hass.config_entries.async_setup(entry.entry_id)
    await hass.async_block_till_done(wait_background_tasks=True)


@pytest.fixture
def language_calls(hass: HomeAssistant) -> list[ServiceCall]:
    """Register the panel's ESPHome language action."""
    return async_mock_service(hass, "esphome", LANGUAGE_ACTION)


@pytest.mark.usefixtures("esphome_entry")
async def test_language_sent_at_setup(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    language_calls: list[ServiceCall],
) -> None:
    """Test the language goes to a panel whose action exists at setup."""
    hass.config.language = "cs"
    await _setup(hass, wallview_entry)

    assert [call.data for call in language_calls] == [{"language": "cs"}]


@pytest.mark.usefixtures("esphome_entry")
async def test_language_sent_when_action_appears(
    hass: HomeAssistant, wallview_entry: MockConfigEntry
) -> None:
    """Test the language goes to a panel once ESPHome registers its action."""
    await _setup(hass, wallview_entry)
    hass.services.async_register("esphome", "unrelated", lambda call: None)
    await hass.async_block_till_done()
    calls = async_mock_service(hass, "esphome", LANGUAGE_ACTION)
    await hass.async_block_till_done(wait_background_tasks=True)

    assert [call.data for call in calls] == [{"language": "en"}]


@pytest.mark.usefixtures("esphome_entry")
async def test_language_sent_after_a_change(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    language_calls: list[ServiceCall],
) -> None:
    """Test a new language in the core configuration goes to the panel."""
    await _setup(hass, wallview_entry)
    await hass.config.async_update(language="cs")
    await hass.async_block_till_done(wait_background_tasks=True)

    assert [call.data for call in language_calls] == [
        {"language": "en"},
        {"language": "cs"},
    ]


async def test_language_requested_event(
    hass: HomeAssistant,
    esphome_entry: MockConfigEntry,
    wallview_entry: MockConfigEntry,
    language_calls: list[ServiceCall],
    device_registry: dr.DeviceRegistry,
) -> None:
    """Test only the panel's own ESPHome device gets an answer to its request."""
    await _setup(hass, wallview_entry)
    panel = device_registry.async_get_or_create(
        config_entry_id=esphome_entry.entry_id,
        connections={(dr.CONNECTION_NETWORK_MAC, MAC)},
        identifiers={("esphome", MAC)},
        name=TITLE,
    )
    other_entry = MockConfigEntry(domain="other")
    other_entry.add_to_hass(hass)
    other = device_registry.async_get_or_create(
        config_entry_id=other_entry.entry_id,
        identifiers={("other", "device")},
    )
    for device_id in (None, 7, "missing", other.id):
        hass.bus.async_fire(EVENT_LANGUAGE_REQUESTED, {"device_id": device_id})
        await hass.async_block_till_done()
    assert len(language_calls) == 1

    hass.bus.async_fire(EVENT_LANGUAGE_REQUESTED, {"device_id": panel.id})
    await hass.async_block_till_done()
    assert len(language_calls) == 2


async def test_unloaded_panel_gets_no_language(
    hass: HomeAssistant,
    esphome_entry: MockConfigEntry,
    wallview_entry: MockConfigEntry,
    language_calls: list[ServiceCall],
    panel_device: dr.DeviceEntry,
) -> None:
    """Test a panel whose entry is unloaded is left alone."""
    await _setup(hass, wallview_entry)
    assert await hass.config_entries.async_unload(wallview_entry.entry_id)
    await hass.config.async_update(language="cs")
    hass.bus.async_fire(EVENT_LANGUAGE_REQUESTED, {"device_id": panel_device.id})
    await hass.async_block_till_done(wait_background_tasks=True)

    assert len(language_calls) == 1


@pytest.mark.usefixtures("esphome_entry")
async def test_failed_send_is_logged(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    caplog: pytest.LogCaptureFixture,
) -> None:
    """Test a panel that cannot take the language is logged, not raised."""
    async_mock_service(hass, "esphome", LANGUAGE_ACTION)
    with patch(
        "homeassistant.core.ServiceRegistry.async_call",
        side_effect=HomeAssistantError("disconnected"),
    ):
        await _setup(hass, wallview_entry)

    assert f"Could not send Home Assistant's language to {TITLE}" in caplog.text


async def test_panel_without_esphome_gets_nothing(
    hass: HomeAssistant, wallview_entry: MockConfigEntry
) -> None:
    """Test a panel without its ESPHome entry is skipped."""
    calls = async_mock_service(hass, "esphome", LANGUAGE_ACTION)
    await _setup(hass, wallview_entry)
    await hass.config.async_update(language="cs")
    await hass.async_block_till_done(wait_background_tasks=True)

    assert calls == []

"""Test the option that points a panel's Dashboard URL at the WallView kiosk page."""

from custom_components.wallview.const import CONF_PREVIOUS_URL, CONF_SHOW_DASHBOARD
from custom_components.wallview.dashboard import dashboard_url_entity
import pytest
from pytest_homeassistant_custom_component.common import (
    MockConfigEntry,
    async_mock_service,
)

from homeassistant.core import HomeAssistant, ServiceCall
from homeassistant.data_entry_flow import FlowResultType
from homeassistant.helpers import device_registry as dr, entity_registry as er

from .conftest import MAC

TEXT = "text.wallview_bbcc00_dashboard_url"
CURRENT = "http://ha.example:8123/lovelace/0"


@pytest.fixture
def panel_device(
    hass: HomeAssistant,
    esphome_entry: MockConfigEntry,
    device_registry: dr.DeviceRegistry,
    entity_registry: er.EntityRegistry,
) -> str:
    """Register the panel's ESPHome device with its Dashboard URL text entity."""
    device = device_registry.async_get_or_create(
        config_entry_id=esphome_entry.entry_id,
        connections={(dr.CONNECTION_NETWORK_MAC, MAC)},
    )
    entity_registry.async_get_or_create(
        "text",
        "esphome",
        f"{MAC.replace(':', '')}-text-dashboard_url",
        config_entry=esphome_entry,
        device_id=device.id,
        suggested_object_id="wallview_bbcc00_dashboard_url",
    )
    hass.states.async_set(TEXT, CURRENT)
    return device.id


@pytest.fixture
def set_value(hass: HomeAssistant) -> list[ServiceCall]:
    """Record text.set_value calls."""
    return async_mock_service(hass, "text", "set_value")


async def _submit(hass: HomeAssistant, entry: MockConfigEntry, show: bool) -> dict:
    result = await hass.config_entries.options.async_init(entry.entry_id)
    assert result["type"] is FlowResultType.FORM
    return await hass.config_entries.options.async_configure(
        result["flow_id"], {CONF_SHOW_DASHBOARD: show}
    )


async def test_show_and_restore(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    panel_device: str,
    set_value: list[ServiceCall],
) -> None:
    """Test the kiosk page keeps the origin and the previous URL comes back."""
    result = await _submit(hass, wallview_entry, True)
    assert result["type"] is FlowResultType.CREATE_ENTRY
    kiosk = f"http://ha.example:8123/wallview?panel={panel_device}"
    assert set_value[-1].data == {"entity_id": TEXT, "value": kiosk}
    assert wallview_entry.options == {
        CONF_SHOW_DASHBOARD: True,
        CONF_PREVIOUS_URL: CURRENT,
    }

    hass.states.async_set(TEXT, kiosk)
    result = await _submit(hass, wallview_entry, True)
    assert result["type"] is FlowResultType.CREATE_ENTRY
    assert len(set_value) == 1
    assert wallview_entry.options[CONF_PREVIOUS_URL] == CURRENT

    result = await _submit(hass, wallview_entry, False)
    assert result["type"] is FlowResultType.CREATE_ENTRY
    assert set_value[-1].data == {"entity_id": TEXT, "value": CURRENT}
    assert wallview_entry.options == {CONF_SHOW_DASHBOARD: False}


async def test_off_without_on_changes_nothing(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    panel_device: str,
    set_value: list[ServiceCall],
) -> None:
    """Test turning the option off when it was never on leaves the panel alone."""
    result = await _submit(hass, wallview_entry, False)
    assert result["type"] is FlowResultType.CREATE_ENTRY
    assert not set_value
    assert wallview_entry.options == {CONF_SHOW_DASHBOARD: False}


async def test_off_keeps_a_url_changed_by_hand(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    panel_device: str,
    set_value: list[ServiceCall],
) -> None:
    """Test turning off does not overwrite a Dashboard URL changed in the meantime."""
    await _submit(hass, wallview_entry, True)
    hass.states.async_set(TEXT, "http://ha.example:8123/lovelace/other")
    result = await _submit(hass, wallview_entry, False)
    assert result["type"] is FlowResultType.CREATE_ENTRY
    assert len(set_value) == 1
    assert wallview_entry.options == {CONF_SHOW_DASHBOARD: False}


async def test_off_restores_current_without_previous(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    panel_device: str,
    set_value: list[ServiceCall],
) -> None:
    """Test turning off keeps the URL when no previous value was recorded."""
    hass.config_entries.async_update_entry(
        wallview_entry, options={CONF_SHOW_DASHBOARD: True}
    )
    result = await _submit(hass, wallview_entry, False)
    assert result["type"] is FlowResultType.CREATE_ENTRY
    assert not set_value


@pytest.mark.parametrize(
    ("state", "error"),
    [
        ("unavailable", "dashboard_url_unavailable"),
        ("ftp://ha.example/", "dashboard_url_invalid"),
    ],
)
async def test_errors_from_the_url(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    panel_device: str,
    set_value: list[ServiceCall],
    state: str,
    error: str,
) -> None:
    """Test the form explains why the URL cannot be changed."""
    hass.states.async_set(TEXT, state)
    result = await _submit(hass, wallview_entry, True)
    assert result["type"] is FlowResultType.FORM
    assert result["errors"] == {"base": error}
    assert not set_value


async def test_error_without_esphome(
    hass: HomeAssistant, wallview_entry: MockConfigEntry
) -> None:
    """Test the form asks to add the panel in ESPHome first."""
    result = await _submit(hass, wallview_entry, True)
    assert result["errors"] == {"base": "no_dashboard_url"}


async def test_error_without_device(
    hass: HomeAssistant, wallview_entry: MockConfigEntry, esphome_entry: MockConfigEntry
) -> None:
    """Test a panel without a registered device cannot be pointed anywhere."""
    result = await _submit(hass, wallview_entry, True)
    assert result["errors"] == {"base": "no_dashboard_url"}


@pytest.mark.parametrize(
    ("unique_ids", "expected"),
    [
        (["aabb-text-Dashboard URL", "aabb-text-other"], "text.first"),
        (["aabb-text-anything"], "text.first"),
        (["aabb-text-one", "aabb-text-two"], None),
    ],
)
async def test_entity_lookup(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    esphome_entry: MockConfigEntry,
    entity_registry: er.EntityRegistry,
    unique_ids: list[str],
    expected: str | None,
) -> None:
    """Test the text entity is found by its unique ID or as the only one."""
    for unique_id, object_id in zip(unique_ids, ("first", "second"), strict=False):
        entity_registry.async_get_or_create(
            "text",
            "esphome",
            unique_id,
            config_entry=esphome_entry,
            suggested_object_id=object_id,
        )
    entity_registry.async_get_or_create(
        "sensor", "esphome", "aabb-sensor-x", config_entry=esphome_entry
    )
    assert dashboard_url_entity(hass, wallview_entry) == expected

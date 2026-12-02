"""Test the replay of incidents after Home Assistant's start."""

import asyncio
import logging
import time
from typing import Any
from unittest.mock import patch

from custom_components.wallview.const import EVENT_INCIDENT, EVENT_PANEL_INCIDENT
import pytest
from pytest_homeassistant_custom_component.common import (
    MockConfigEntry,
    async_capture_events,
    async_mock_service,
)

from homeassistant.const import (
    EVENT_HOMEASSISTANT_FINAL_WRITE,
    EVENT_HOMEASSISTANT_STARTED,
)
from homeassistant.core import CoreState, HomeAssistant, ServiceCall, SupportsResponse
from homeassistant.exceptions import HomeAssistantError
from homeassistant.helpers import device_registry as dr

from .conftest import REPLAY_ACTION

KEY = "wallview.incidents"


def _incident(device: dr.DeviceEntry, incident_id: str, repeat: str) -> dict[str, Any]:
    """Return the data of an incident event as the panel sends it."""
    return {
        "device_id": device.id,
        "incident_id": incident_id,
        "kind": "watchdog_reset",
        "severity": "warning",
        "detail": "the panel stopped responding",
        "occurred_utc": "",
        "occurred_uptime": "312.40",
        "boot_seq": "41",
        "count": "1",
        "repeat": repeat,
    }


def _stored(
    entry_id: str, panels: list[str], incidents: dict[str, Any]
) -> dict[str, Any]:
    """Return the store of an earlier run."""
    return {
        "version": 1,
        "minor_version": 1,
        "key": KEY,
        "data": {"panels": panels, "incidents": incidents},
    }


async def _setup(hass: HomeAssistant, entry: MockConfigEntry) -> None:
    """Set up the WallView entry."""
    assert await hass.config_entries.async_setup(entry.entry_id)
    await hass.async_block_till_done()


async def _start(hass: HomeAssistant) -> None:
    """Finish Home Assistant's start."""
    hass.set_state(CoreState.running)
    hass.bus.async_fire(EVENT_HOMEASSISTANT_STARTED)
    await hass.async_block_till_done()


async def _saved(hass: HomeAssistant, hass_storage: dict[str, Any]) -> dict[str, Any]:
    """Write the store and return what it holds."""
    hass.bus.async_fire(EVENT_HOMEASSISTANT_FINAL_WRITE)
    await hass.async_block_till_done()
    data: dict[str, Any] = hass_storage[KEY]["data"]
    return data


@pytest.fixture
def replay_calls(hass: HomeAssistant) -> list[ServiceCall]:
    """Register the panel's ESPHome replay action."""
    return async_mock_service(hass, "esphome", REPLAY_ACTION)


async def test_incident_before_start(
    hass: HomeAssistant,
    hass_storage: dict[str, Any],
    wallview_entry: MockConfigEntry,
    panel_device: dr.DeviceEntry,
    replay_calls: list[ServiceCall],
) -> None:
    """Test an incident delivered while starting is passed on once at the start."""
    events = async_capture_events(hass, EVENT_INCIDENT)
    hass.set_state(CoreState.not_running)
    await _setup(hass, wallview_entry)

    hass.bus.async_fire(EVENT_PANEL_INCIDENT, _incident(panel_device, "a", "false"))
    await hass.async_block_till_done()
    assert events == []
    assert replay_calls == []

    await _start(hass)
    assert len(replay_calls) == 1
    assert [event.data for event in events] == [_incident(panel_device, "a", "false")]

    hass.bus.async_fire(EVENT_PANEL_INCIDENT, _incident(panel_device, "a", "false"))
    hass.bus.async_fire(EVENT_PANEL_INCIDENT, _incident(panel_device, "a", "true"))
    await hass.async_block_till_done()
    assert len(events) == 1

    saved = await _saved(hass, hass_storage)
    assert saved["panels"] == [wallview_entry.entry_id]
    incident = saved["incidents"]["a"]
    assert incident["entry_id"] == wallview_entry.entry_id
    assert incident["running"] is False
    assert incident["fired"] is True
    assert "data" not in incident


@pytest.mark.usefixtures("replay_calls")
async def test_incident_while_running(
    hass: HomeAssistant,
    hass_storage: dict[str, Any],
    wallview_entry: MockConfigEntry,
    panel_device: dr.DeviceEntry,
) -> None:
    """Test an incident automations can catch is only remembered."""
    events = async_capture_events(hass, EVENT_INCIDENT)
    await _setup(hass, wallview_entry)
    hass.bus.async_fire(EVENT_PANEL_INCIDENT, _incident(panel_device, "a", "false"))
    await hass.async_block_till_done()

    assert events == []
    incident = (await _saved(hass, hass_storage))["incidents"]["a"]
    assert incident["running"] is True
    assert incident["fired"] is False


async def test_duplicate_after_running(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    panel_device: dr.DeviceEntry,
) -> None:
    """Test a waiting incident delivered again once running is not passed on."""
    events = async_capture_events(hass, EVENT_INCIDENT)
    hass.set_state(CoreState.not_running)
    await _setup(hass, wallview_entry)
    hass.bus.async_fire(EVENT_PANEL_INCIDENT, _incident(panel_device, "a", "false"))
    hass.set_state(CoreState.running)
    hass.bus.async_fire(EVENT_PANEL_INCIDENT, _incident(panel_device, "a", "false"))
    hass.bus.async_fire(EVENT_HOMEASSISTANT_STARTED)
    await hass.async_block_till_done()
    assert events == []


async def test_replayed_incident(
    hass: HomeAssistant,
    hass_storage: dict[str, Any],
    wallview_entry: MockConfigEntry,
    panel_device: dr.DeviceEntry,
    replay_calls: list[ServiceCall],
) -> None:
    """Test only a replayed incident never seen before is passed on."""
    hass_storage[KEY] = _stored(
        wallview_entry.entry_id,
        [wallview_entry.entry_id],
        {
            "known": {
                "entry_id": wallview_entry.entry_id,
                "received": time.time() - 3600,
                "running": True,
                "fired": False,
            }
        },
    )
    events = async_capture_events(hass, EVENT_INCIDENT)
    hass.set_state(CoreState.not_running)
    await _setup(hass, wallview_entry)
    await _start(hass)
    assert len(replay_calls) == 1

    hass.bus.async_fire(EVENT_PANEL_INCIDENT, _incident(panel_device, "known", "true"))
    hass.bus.async_fire(EVENT_PANEL_INCIDENT, _incident(panel_device, "new", "true"))
    hass.bus.async_fire(EVENT_PANEL_INCIDENT, _incident(panel_device, "new", "true"))
    await hass.async_block_till_done()

    assert [event.data for event in events] == [_incident(panel_device, "new", "false")]
    incident = (await _saved(hass, hass_storage))["incidents"]["new"]
    assert incident["running"] is True
    assert incident["fired"] is True


async def test_replayed_incident_on_first_run(
    hass: HomeAssistant,
    hass_storage: dict[str, Any],
    wallview_entry: MockConfigEntry,
    panel_device: dr.DeviceEntry,
    replay_calls: list[ServiceCall],
) -> None:
    """Test the first replay of a panel only fills the store."""
    events = async_capture_events(hass, EVENT_INCIDENT)
    hass.set_state(CoreState.not_running)
    await _setup(hass, wallview_entry)
    await _start(hass)
    assert len(replay_calls) == 1

    hass.bus.async_fire(EVENT_PANEL_INCIDENT, _incident(panel_device, "old", "true"))
    await hass.async_block_till_done()

    assert events == []
    incident = (await _saved(hass, hass_storage))["incidents"]["old"]
    assert incident["fired"] is False


async def test_panel_set_up_while_running(
    hass: HomeAssistant,
    hass_storage: dict[str, Any],
    wallview_entry: MockConfigEntry,
    panel_device: dr.DeviceEntry,
    replay_calls: list[ServiceCall],
) -> None:
    """Test a panel set up while running is replayed at once, only into the store."""
    hass_storage[KEY] = _stored(wallview_entry.entry_id, [wallview_entry.entry_id], {})
    events = async_capture_events(hass, EVENT_INCIDENT)
    await _setup(hass, wallview_entry)
    assert len(replay_calls) == 1

    hass.bus.async_fire(EVENT_PANEL_INCIDENT, _incident(panel_device, "old", "true"))
    await hass.async_block_till_done()
    assert events == []


@pytest.mark.usefixtures("panel_device", "replay_calls")
async def test_waiting_incident_of_earlier_run(
    hass: HomeAssistant,
    hass_storage: dict[str, Any],
    wallview_entry: MockConfigEntry,
) -> None:
    """Test an incident that waited when Home Assistant stopped is passed on."""
    data = {"device_id": "device", "incident_id": "a", "kind": "power_loss"}
    hass_storage[KEY] = _stored(
        wallview_entry.entry_id,
        [wallview_entry.entry_id],
        {
            "a": {
                "entry_id": wallview_entry.entry_id,
                "received": time.time() - 60,
                "running": False,
                "fired": False,
                "data": data,
            }
        },
    )
    events = async_capture_events(hass, EVENT_INCIDENT)
    hass.set_state(CoreState.not_running)
    await _setup(hass, wallview_entry)
    await _start(hass)
    assert [event.data for event in events] == [{**data, "repeat": "false"}]


@pytest.mark.usefixtures("esphome_entry")
async def test_replay_with_response(
    hass: HomeAssistant, wallview_entry: MockConfigEntry
) -> None:
    """Test a replay action that only answers with a response."""
    calls = async_mock_service(
        hass,
        "esphome",
        REPLAY_ACTION,
        response={"replayed": 3},
        supports_response=SupportsResponse.ONLY,
    )
    await _setup(hass, wallview_entry)
    assert len(calls) == 1
    assert calls[0].return_response


@pytest.mark.usefixtures("esphome_entry")
async def test_replay_failures(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    caplog: pytest.LogCaptureFixture,
) -> None:
    """Test a panel without the action, offline or not answering is skipped."""
    caplog.set_level(logging.DEBUG, logger="custom_components.wallview")
    await _setup(hass, wallview_entry)
    assert "cannot replay incidents" in caplog.text

    async_mock_service(
        hass,
        "esphome",
        REPLAY_ACTION,
        raise_exception=HomeAssistantError("Error connecting"),
    )
    assert await hass.config_entries.async_reload(wallview_entry.entry_id)
    await hass.async_block_till_done()
    assert "Could not replay the incidents" in caplog.text

    async def hang(call: ServiceCall) -> None:
        await asyncio.Event().wait()

    hass.services.async_register("esphome", REPLAY_ACTION, hang)
    caplog.clear()
    with patch("custom_components.wallview.incidents.REPLAY_TIMEOUT", 0.01):
        assert await hass.config_entries.async_reload(wallview_entry.entry_id)
        await hass.async_block_till_done()
    assert "Could not replay the incidents" in caplog.text


async def test_replay_cancelled_on_unload(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    replay_calls: list[ServiceCall],
) -> None:
    """Test an unloaded panel is not replayed at the start."""
    hass.set_state(CoreState.not_running)
    await _setup(hass, wallview_entry)
    assert await hass.config_entries.async_unload(wallview_entry.entry_id)
    await _start(hass)
    assert replay_calls == []


async def test_ignored_events(
    hass: HomeAssistant,
    hass_storage: dict[str, Any],
    wallview_entry: MockConfigEntry,
    panel_device: dr.DeviceEntry,
    device_registry: dr.DeviceRegistry,
) -> None:
    """Test events without an ID or from a device that is no panel are ignored."""
    await _setup(hass, wallview_entry)
    other_entry = MockConfigEntry(domain="other")
    other_entry.add_to_hass(hass)
    stranger = device_registry.async_get_or_create(
        config_entry_id=other_entry.entry_id,
        connections={(dr.CONNECTION_NETWORK_MAC, "02:00:00:00:00:99")},
    )
    for data in (
        {**_incident(panel_device, "a", "false"), "incident_id": ""},
        {**_incident(panel_device, "a", "false"), "incident_id": 7},
        {
            key: value
            for key, value in _incident(panel_device, "a", "false").items()
            if key != "incident_id"
        },
        _incident(stranger, "b", "false"),
        {**_incident(panel_device, "c", "false"), "device_id": None},
    ):
        hass.bus.async_fire(EVENT_PANEL_INCIDENT, data)
    await hass.async_block_till_done()
    assert (await _saved(hass, hass_storage))["incidents"] == {}


@pytest.mark.usefixtures("replay_calls")
async def test_store_limits(
    hass: HomeAssistant,
    hass_storage: dict[str, Any],
    wallview_entry: MockConfigEntry,
    panel_device: dr.DeviceEntry,
) -> None:
    """Test incidents older than 7 days and beyond the newest 500 are dropped."""
    now = time.time()
    incidents = {
        "week-old": {
            "entry_id": wallview_entry.entry_id,
            "received": now - 8 * 86400,
            "running": True,
            "fired": False,
        }
    }
    incidents.update(
        {
            f"recent-{number}": {
                "entry_id": wallview_entry.entry_id,
                "received": now - 3600 + number,
                "running": True,
                "fired": False,
            }
            for number in range(500)
        }
    )
    hass_storage[KEY] = _stored(
        wallview_entry.entry_id, [wallview_entry.entry_id, "removed"], incidents
    )
    await _setup(hass, wallview_entry)
    hass.bus.async_fire(EVENT_PANEL_INCIDENT, _incident(panel_device, "new", "false"))
    await hass.async_block_till_done()

    saved = await _saved(hass, hass_storage)
    assert saved["panels"] == [wallview_entry.entry_id]
    assert len(saved["incidents"]) == 500
    assert "week-old" not in saved["incidents"]
    assert "recent-0" not in saved["incidents"]
    assert "recent-1" in saved["incidents"]
    assert "new" in saved["incidents"]


@pytest.mark.usefixtures("replay_calls")
async def test_removed_panel_is_forgotten(
    hass: HomeAssistant,
    hass_storage: dict[str, Any],
    wallview_entry: MockConfigEntry,
) -> None:
    """Test removing a panel removes it from the store."""
    await _setup(hass, wallview_entry)
    assert (await _saved(hass, hass_storage))["panels"] == [wallview_entry.entry_id]
    await hass.config_entries.async_remove(wallview_entry.entry_id)
    assert (await _saved(hass, hass_storage))["panels"] == []

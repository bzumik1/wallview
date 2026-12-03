"""Test the replay of incidents after Home Assistant's start."""

import asyncio
from datetime import timedelta
import logging
import time
from typing import Any
from unittest.mock import patch

from custom_components.wallview.const import (
    DOMAIN,
    EVENT_INCIDENT,
    EVENT_PANEL_INCIDENT,
)
from freezegun.api import FrozenDateTimeFactory
import probatio
import pytest
from pytest_homeassistant_custom_component.common import (
    MockConfigEntry,
    async_capture_events,
    async_mock_service,
)

from homeassistant.const import (
    EVENT_HOMEASSISTANT_FINAL_WRITE,
    EVENT_HOMEASSISTANT_STOP,
)
from homeassistant.core import CoreState, HomeAssistant, ServiceCall, SupportsResponse
from homeassistant.exceptions import HomeAssistantError
from homeassistant.helpers import device_registry as dr, issue_registry as ir

from .conftest import REPLAY_ACTION

KEY = "wallview.incidents"


def _incident(
    device: dr.DeviceEntry, incident_id: str, repeat: str, kind: str = "watchdog_reset"
) -> dict[str, Any]:
    """Return the data of an incident event as the panel sends it."""
    return {
        "device_id": device.id,
        "incident_id": incident_id,
        "kind": kind,
        "severity": "warning",
        "detail": "the panel stopped responding",
        "occurred_utc": "",
        "occurred_uptime": "312.40",
        "first_utc": "",
        "first_uptime": "312.40",
        "boot_seq": "41",
        "count": "1",
        "repeat": repeat,
    }


def _record(entry_id: str, age: float, **values: Any) -> dict[str, Any]:
    """Return a stored incident."""
    return {
        "entry_id": entry_id,
        "received": time.time() - age,
        "caught": True,
        "fired": False,
        **values,
    }


def _stored(panels: list[str], incidents: dict[str, Any]) -> dict[str, Any]:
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
    await hass.async_block_till_done(wait_background_tasks=True)


async def _start(hass: HomeAssistant) -> None:
    """Run Home Assistant's start from the setup on."""
    await hass.async_start()
    await hass.async_block_till_done(wait_background_tasks=True)


async def _fire(hass: HomeAssistant, *events: dict[str, Any]) -> None:
    """Fire incident events of the panel."""
    for data in events:
        hass.bus.async_fire(EVENT_PANEL_INCIDENT, data)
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


@pytest.mark.parametrize("state", [CoreState.not_running, CoreState.starting])
async def test_incident_during_start(
    hass: HomeAssistant,
    hass_storage: dict[str, Any],
    wallview_entry: MockConfigEntry,
    panel_device: dr.DeviceEntry,
    replay_calls: list[ServiceCall],
    state: CoreState,
) -> None:
    """Test an incident delivered while starting is passed on once at the start."""
    events = async_capture_events(hass, EVENT_INCIDENT)
    hass.set_state(CoreState.not_running)
    await _setup(hass, wallview_entry)
    hass.set_state(state)

    await _fire(hass, {**_incident(panel_device, "a", "false"), "extra": "dropped"})
    assert events == []
    assert replay_calls == []

    hass.set_state(CoreState.not_running)
    await _start(hass)
    assert len(replay_calls) == 1
    assert [event.data for event in events] == [_incident(panel_device, "a", "false")]

    await _fire(
        hass,
        _incident(panel_device, "a", "false"),
        _incident(panel_device, "a", "true"),
    )
    assert len(events) == 1

    saved = await _saved(hass, hass_storage)
    assert saved["panels"] == [wallview_entry.entry_id]
    incident = saved["incidents"]["a"]
    assert incident["entry_id"] == wallview_entry.entry_id
    assert incident["caught"] is False
    assert incident["fired"] is True
    assert "data" not in incident


@pytest.mark.usefixtures("replay_calls")
@pytest.mark.parametrize("state", [CoreState.running, CoreState.stopping])
async def test_incident_after_start(
    hass: HomeAssistant,
    hass_storage: dict[str, Any],
    wallview_entry: MockConfigEntry,
    panel_device: dr.DeviceEntry,
    state: CoreState,
) -> None:
    """Test an incident that automations can catch is only remembered."""
    events = async_capture_events(hass, EVENT_INCIDENT)
    await _setup(hass, wallview_entry)
    hass.set_state(state)
    await _fire(hass, _incident(panel_device, "a", "false"))
    hass.set_state(CoreState.running)

    assert events == []
    incident = (await _saved(hass, hass_storage))["incidents"]["a"]
    assert incident["caught"] is True
    assert incident["fired"] is False
    assert "data" not in incident


@pytest.mark.usefixtures("replay_calls")
async def test_stop_during_start(
    hass: HomeAssistant,
    hass_storage: dict[str, Any],
    wallview_entry: MockConfigEntry,
    panel_device: dr.DeviceEntry,
) -> None:
    """Test an incident while a start that never finished is stopped waits."""
    hass.set_state(CoreState.not_running)
    await _setup(hass, wallview_entry)
    hass.set_state(CoreState.stopping)
    hass.bus.async_fire(EVENT_HOMEASSISTANT_STOP)
    await _fire(
        hass,
        _incident(panel_device, "a", "false"),
        _incident(panel_device, "b", "false"),
    )
    incidents = (await _saved(hass, hass_storage))["incidents"]
    assert incidents["a"]["caught"] is False
    assert incidents["b"]["caught"] is False


@pytest.mark.usefixtures("replay_calls")
async def test_incident_while_stopping(
    hass: HomeAssistant,
    hass_storage: dict[str, Any],
    freezer: FrozenDateTimeFactory,
    wallview_entry: MockConfigEntry,
    panel_device: dr.DeviceEntry,
) -> None:
    """Test automations catch incidents for 55 s after the stop, later ones wait."""
    await _setup(hass, wallview_entry)
    hass.bus.async_fire(EVENT_HOMEASSISTANT_STOP)
    await hass.async_block_till_done()

    freezer.tick(timedelta(seconds=50))
    await _fire(hass, _incident(panel_device, "early", "false"))
    assert hass_storage[KEY]["data"]["incidents"]["early"]["caught"] is True

    freezer.tick(timedelta(seconds=10))
    await _fire(hass, _incident(panel_device, "late", "false"))
    late = hass_storage[KEY]["data"]["incidents"]["late"]
    assert late["caught"] is False
    assert late["data"]["incident_id"] == "late"


async def test_replayed_incident(
    hass: HomeAssistant,
    hass_storage: dict[str, Any],
    issue_registry: ir.IssueRegistry,
    wallview_entry: MockConfigEntry,
    panel_device: dr.DeviceEntry,
    replay_calls: list[ServiceCall],
) -> None:
    """Test only a replayed incident never seen before is passed on."""
    hass_storage[KEY] = _stored(
        [wallview_entry.entry_id],
        {"known": _record(wallview_entry.entry_id, 3600)},
    )
    events = async_capture_events(hass, EVENT_INCIDENT)
    hass.set_state(CoreState.not_running)
    await _setup(hass, wallview_entry)
    await _start(hass)
    assert len(replay_calls) == 1

    await _fire(
        hass,
        _incident(panel_device, "known", "true"),
        _incident(panel_device, "new", "true", "overheating"),
        _incident(panel_device, "new", "true", "overheating"),
    )

    assert [event.data for event in events] == [
        _incident(panel_device, "new", "false", "overheating")
    ]
    incident = (await _saved(hass, hass_storage))["incidents"]["new"]
    assert incident["caught"] is True
    assert incident["fired"] is True
    assert issue_registry.async_get_issue(
        DOMAIN, f"overheating_{wallview_entry.entry_id}"
    )


async def test_first_replay_fills_the_store(
    hass: HomeAssistant,
    hass_storage: dict[str, Any],
    issue_registry: ir.IssueRegistry,
    wallview_entry: MockConfigEntry,
    panel_device: dr.DeviceEntry,
    replay_calls: list[ServiceCall],
) -> None:
    """Test the first replay of a panel neither notifies nor raises issues."""
    events = async_capture_events(hass, EVENT_INCIDENT)
    hass.set_state(CoreState.not_running)
    await _setup(hass, wallview_entry)
    await _start(hass)
    assert len(replay_calls) == 1

    await _fire(hass, _incident(panel_device, "old", "true", "kernel_crash"))

    assert events == []
    assert issue_registry.issues == {}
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
    hass_storage[KEY] = _stored([wallview_entry.entry_id], {})
    events = async_capture_events(hass, EVENT_INCIDENT)
    await _setup(hass, wallview_entry)
    assert len(replay_calls) == 1

    await _fire(hass, _incident(panel_device, "old", "true"))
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
        [wallview_entry.entry_id],
        {"a": _record(wallview_entry.entry_id, 60, caught=False, data=data)},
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
    """Test a panel without the action, offline, not answering or newer is skipped."""
    caplog.set_level(logging.DEBUG, logger="custom_components.wallview")
    await _setup(hass, wallview_entry)
    assert "cannot replay incidents" in caplog.text

    async def hang(call: ServiceCall) -> None:
        await asyncio.Event().wait()

    for register in (
        lambda: async_mock_service(
            hass,
            "esphome",
            REPLAY_ACTION,
            raise_exception=HomeAssistantError("Error connecting"),
        ),
        lambda: async_mock_service(
            hass,
            "esphome",
            REPLAY_ACTION,
            schema=probatio.Schema({probatio.Required("hours"): int}),
        ),
        lambda: hass.services.async_register("esphome", REPLAY_ACTION, hang),
    ):
        register()
        caplog.clear()
        with patch("custom_components.wallview.incidents.REPLAY_TIMEOUT", 0.01):
            assert await hass.config_entries.async_reload(wallview_entry.entry_id)
            await hass.async_block_till_done(wait_background_tasks=True)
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
    """Test events without a valid ID or from a device that is no panel are ignored."""
    await _setup(hass, wallview_entry)
    other_entry = MockConfigEntry(domain="other")
    other_entry.add_to_hass(hass)
    stranger = device_registry.async_get_or_create(
        config_entry_id=other_entry.entry_id,
        connections={(dr.CONNECTION_NETWORK_MAC, "02:00:00:00:00:99")},
    )
    without_id = _incident(panel_device, "a", "false")
    del without_id["incident_id"]
    await _fire(
        hass,
        without_id,
        *(
            _incident(panel_device, incident_id, "false")
            for incident_id in ("", ".hidden", "with space", "x" * 81, "ä")
        ),
        {**_incident(panel_device, "a", "false"), "incident_id": 7},
        _incident(stranger, "b", "false"),
        {**_incident(panel_device, "c", "false"), "device_id": None},
    )
    assert (await _saved(hass, hass_storage))["incidents"] == {}


@pytest.mark.usefixtures("replay_calls")
async def test_fields_kept(
    hass: HomeAssistant,
    hass_storage: dict[str, Any],
    wallview_entry: MockConfigEntry,
    panel_device: dr.DeviceEntry,
) -> None:
    """Test only the documented fields are kept, each cut to 255 characters."""
    hass.set_state(CoreState.not_running)
    await _setup(hass, wallview_entry)
    await _fire(
        hass,
        {
            **_incident(panel_device, "x" * 80, "false"),
            "detail": "d" * 1000,
            "count": 3,
            "extra": "dropped",
        },
    )
    data = (await _saved(hass, hass_storage))["incidents"]["x" * 80]["data"]
    assert data["detail"] == "d" * 255
    assert "count" not in data
    assert "extra" not in data
    assert "repeat" not in data
    assert data["device_id"] == panel_device.id


@pytest.mark.usefixtures("replay_calls")
async def test_store_limits(
    hass: HomeAssistant,
    hass_storage: dict[str, Any],
    wallview_entry: MockConfigEntry,
    panel_device: dr.DeviceEntry,
) -> None:
    """Test incidents older than 7 days and beyond a panel's newest 500 are dropped."""
    entry_id = wallview_entry.entry_id
    other_panel = MockConfigEntry(domain=DOMAIN, unique_id="02:00:aa:bb:cc:01")
    other_panel.add_to_hass(hass)
    incidents = {
        "week-old": _record(entry_id, 8 * 86400),
        "other-panel": _record(other_panel.entry_id, 7200),
        "removed-panel": _record("removed", 7200, caught=False, data={}),
    }
    incidents.update(
        {f"recent-{number}": _record(entry_id, 3600 - number) for number in range(500)}
    )
    hass_storage[KEY] = _stored([entry_id, "removed"], incidents)
    await _setup(hass, wallview_entry)
    await _fire(hass, _incident(panel_device, "new", "false"))

    stored = await _saved(hass, hass_storage)
    assert set(stored["panels"]) == {entry_id, other_panel.entry_id}
    saved = stored["incidents"]
    assert len(saved) == 501
    assert "week-old" not in saved
    assert "recent-0" not in saved
    assert "recent-1" in saved
    assert "other-panel" in saved
    assert "removed-panel" not in saved
    assert "new" in saved


@pytest.mark.usefixtures("replay_calls")
async def test_removed_panel_is_forgotten(
    hass: HomeAssistant,
    hass_storage: dict[str, Any],
    wallview_entry: MockConfigEntry,
    panel_device: dr.DeviceEntry,
) -> None:
    """Test removing a panel removes it and its incidents from the store."""
    await _setup(hass, wallview_entry)
    await _fire(hass, _incident(panel_device, "a", "false"))
    saved = await _saved(hass, hass_storage)
    assert saved["panels"] == [wallview_entry.entry_id]
    assert list(saved["incidents"]) == ["a"]

    await hass.config_entries.async_remove(wallview_entry.entry_id)
    assert await _saved(hass, hass_storage) == {"panels": [], "incidents": {}}

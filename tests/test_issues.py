"""Test the repair issues of a panel."""

from datetime import timedelta
import time
from typing import Any

from custom_components.wallview.const import DOMAIN, EVENT_PANEL_INCIDENT
from freezegun.api import FrozenDateTimeFactory
import pytest
from pytest_homeassistant_custom_component.common import (
    MockConfigEntry,
    async_fire_time_changed,
)

from homeassistant.config_entries import ConfigEntryDisabler
from homeassistant.const import EVENT_HOMEASSISTANT_FINAL_WRITE
from homeassistant.core import HomeAssistant
from homeassistant.helpers import (
    device_registry as dr,
    entity_registry as er,
    issue_registry as ir,
)

from .conftest import MAC, TITLE

KEY = "wallview.issues"
HOUR = timedelta(hours=1)
DAY = timedelta(days=1)
UNIQUE_ID = f"{MAC.upper()}/0/sensor/Fault restarts"
LEGACY_UNIQUE_ID = f"{MAC.upper()}-sensor-fault_restarts"


async def _setup(hass: HomeAssistant, entry: MockConfigEntry) -> None:
    """Set up the WallView entry."""
    assert await hass.config_entries.async_setup(entry.entry_id)
    await hass.async_block_till_done()


async def _counter(hass: HomeAssistant, entity_id: str, *states: str) -> None:
    """Set the Fault restarts sensor to each state in turn."""
    for state in states:
        hass.states.async_set(entity_id, state)
        await hass.async_block_till_done()


async def _tick(
    hass: HomeAssistant, freezer: FrozenDateTimeFactory, delta: timedelta
) -> None:
    """Let time pass and run the hourly check."""
    freezer.tick(delta)
    async_fire_time_changed(hass)
    await hass.async_block_till_done()


async def _saved(hass: HomeAssistant, hass_storage: dict[str, Any]) -> dict[str, Any]:
    """Write the store and return what it holds."""
    hass.bus.async_fire(EVENT_HOMEASSISTANT_FINAL_WRITE)
    await hass.async_block_till_done()
    data: dict[str, Any] = hass_storage[KEY]["data"]
    return data


def _issue(
    issue_registry: ir.IssueRegistry, key: str, entry: MockConfigEntry
) -> ir.IssueEntry | None:
    """Return a repair issue of the panel."""
    return issue_registry.async_get_issue(DOMAIN, f"{key}_{entry.entry_id}")


def _sensor(
    entity_registry: er.EntityRegistry, entry: MockConfigEntry, unique_id: str
) -> str:
    """Register the panel's Fault restarts sensor in its ESPHome entry."""
    return entity_registry.async_get_or_create(
        "sensor",
        "esphome",
        unique_id,
        config_entry=entry,
        suggested_object_id="wallview_cc00_fault_restarts",
    ).entity_id


@pytest.fixture
def fault_sensor(
    entity_registry: er.EntityRegistry, esphome_entry: MockConfigEntry
) -> str:
    """Register the panel's Fault restarts sensor."""
    return _sensor(entity_registry, esphome_entry, UNIQUE_ID)


async def test_three_fault_restarts(
    hass: HomeAssistant,
    freezer: FrozenDateTimeFactory,
    issue_registry: ir.IssueRegistry,
    wallview_entry: MockConfigEntry,
    fault_sensor: str,
) -> None:
    """Test three fault restarts within 24 hours raise an issue for 7 days."""
    await _setup(hass, wallview_entry)
    await _counter(hass, fault_sensor, "5", "unavailable", "6")
    await _tick(hass, freezer, 10 * HOUR)
    await _counter(hass, fault_sensor, "unavailable", "7")
    assert _issue(issue_registry, "fault_restarts", wallview_entry) is None

    await _tick(hass, freezer, 10 * HOUR)
    await _counter(hass, fault_sensor, "unavailable", "8")
    issue = _issue(issue_registry, "fault_restarts", wallview_entry)
    assert issue is not None
    assert issue.translation_placeholders == {"name": TITLE}
    assert issue.severity is ir.IssueSeverity.WARNING

    await _tick(hass, freezer, 7 * DAY - 2 * HOUR)
    assert _issue(issue_registry, "fault_restarts", wallview_entry) is not None
    await _tick(hass, freezer, 3 * HOUR)
    assert _issue(issue_registry, "fault_restarts", wallview_entry) is None


async def test_restarts_spread_out(
    hass: HomeAssistant,
    freezer: FrozenDateTimeFactory,
    issue_registry: ir.IssueRegistry,
    wallview_entry: MockConfigEntry,
    fault_sensor: str,
) -> None:
    """Test three fault restarts spread over more than 24 hours raise no issue."""
    await _setup(hass, wallview_entry)
    await _counter(hass, fault_sensor, "5", "6")
    await _tick(hass, freezer, 13 * HOUR)
    await _counter(hass, fault_sensor, "7")
    await _tick(hass, freezer, 13 * HOUR)
    await _counter(hass, fault_sensor, "8")
    assert _issue(issue_registry, "fault_restarts", wallview_entry) is None


async def test_jump_of_three(
    hass: HomeAssistant,
    issue_registry: ir.IssueRegistry,
    wallview_entry: MockConfigEntry,
    fault_sensor: str,
) -> None:
    """Test a counter that rose by three since its last reading raises the issue."""
    await _setup(hass, wallview_entry)
    await _counter(hass, fault_sensor, "5", "unavailable", "8")
    assert _issue(issue_registry, "fault_restarts", wallview_entry) is not None


async def test_jump_after_long_gap(
    hass: HomeAssistant,
    freezer: FrozenDateTimeFactory,
    issue_registry: ir.IssueRegistry,
    wallview_entry: MockConfigEntry,
    fault_sensor: str,
) -> None:
    """Test a rise after two days without a reading counts as one restart."""
    await _setup(hass, wallview_entry)
    await _counter(hass, fault_sensor, "5", "unavailable")
    await _tick(hass, freezer, 2 * DAY)
    await _counter(hass, fault_sensor, "8")
    assert _issue(issue_registry, "fault_restarts", wallview_entry) is None
    await _counter(hass, fault_sensor, "9", "10")
    assert _issue(issue_registry, "fault_restarts", wallview_entry) is not None


async def test_counter_reset(
    hass: HomeAssistant,
    issue_registry: ir.IssueRegistry,
    wallview_entry: MockConfigEntry,
    fault_sensor: str,
) -> None:
    """Test a counter that went down starts again from its new value."""
    await _setup(hass, wallview_entry)
    await _counter(hass, fault_sensor, "5", "0", "1", "2")
    assert _issue(issue_registry, "fault_restarts", wallview_entry) is None
    await _counter(hass, fault_sensor, "3")
    assert _issue(issue_registry, "fault_restarts", wallview_entry) is not None


async def test_states_without_value(
    hass: HomeAssistant,
    hass_storage: dict[str, Any],
    issue_registry: ir.IssueRegistry,
    wallview_entry: MockConfigEntry,
    fault_sensor: str,
) -> None:
    """Test states that are no count are ignored."""
    await _setup(hass, wallview_entry)
    await _counter(hass, fault_sensor, "unknown", "nan", "-1", "abc", "5", "unknown")
    await _counter(hass, fault_sensor, "inf", "8")
    assert (await _saved(hass, hass_storage))[wallview_entry.entry_id]["counter"] == 8
    assert _issue(issue_registry, "fault_restarts", wallview_entry) is not None


async def test_hourly_check_confirms_counter(
    hass: HomeAssistant,
    freezer: FrozenDateTimeFactory,
    hass_storage: dict[str, Any],
    wallview_entry: MockConfigEntry,
    fault_sensor: str,
) -> None:
    """Test the hourly check notes that the counter still holds its value."""
    await _setup(hass, wallview_entry)
    await _counter(hass, fault_sensor, "5")
    await _tick(hass, freezer, 2 * DAY)
    panel = (await _saved(hass, hass_storage))[wallview_entry.entry_id]
    assert panel["confirmed"] == pytest.approx(time.time())


async def test_restored_after_restart(
    hass: HomeAssistant,
    hass_storage: dict[str, Any],
    issue_registry: ir.IssueRegistry,
    wallview_entry: MockConfigEntry,
    fault_sensor: str,
) -> None:
    """Test the stored window and issues survive a restart of Home Assistant."""
    now = time.time()
    hass_storage[KEY] = {
        "version": 1,
        "minor_version": 1,
        "key": KEY,
        "data": {
            wallview_entry.entry_id: {
                "counter": 5,
                "confirmed": now - 600,
                "restarts": [now - 7200, now - 3600],
                "fault_issue": False,
                "incidents": {"overheating": now - 3600},
            },
            "removed-entry": {
                "counter": 1,
                "confirmed": now,
                "restarts": [],
                "fault_issue": False,
                "incidents": {},
            },
        },
    }
    hass.states.async_set(fault_sensor, "6")
    await _setup(hass, wallview_entry)

    assert _issue(issue_registry, "overheating", wallview_entry) is not None
    assert _issue(issue_registry, "fault_restarts", wallview_entry) is not None
    assert "removed-entry" not in await _saved(hass, hass_storage)


async def test_sensor_found_later_and_renamed(
    hass: HomeAssistant,
    entity_registry: er.EntityRegistry,
    issue_registry: ir.IssueRegistry,
    esphome_entry: MockConfigEntry,
    wallview_entry: MockConfigEntry,
) -> None:
    """Test a sensor that appears after the setup or is renamed is followed."""
    await _setup(hass, wallview_entry)
    entity_registry.async_get_or_create(
        "sensor", "esphome", "unrelated", config_entry=esphome_entry
    )
    await hass.async_block_till_done()
    entity_id = _sensor(entity_registry, esphome_entry, LEGACY_UNIQUE_ID)
    await hass.async_block_till_done()
    await _counter(hass, entity_id, "5", "6")

    entity_registry.async_update_entity(
        entity_id, new_entity_id="sensor.panel_fault_restarts"
    )
    await hass.async_block_till_done()
    await _counter(hass, entity_id, "20")
    await _counter(hass, "sensor.panel_fault_restarts", "7")
    assert _issue(issue_registry, "fault_restarts", wallview_entry) is None
    await _counter(hass, "sensor.panel_fault_restarts", "8")
    assert _issue(issue_registry, "fault_restarts", wallview_entry) is not None

    entity_registry.async_remove("sensor.panel_fault_restarts")
    await hass.async_block_till_done()
    await _counter(hass, "sensor.panel_fault_restarts", "100")
    assert _issue(issue_registry, "fault_restarts", wallview_entry) is not None


async def _incidents(
    hass: HomeAssistant, device: dr.DeviceEntry, *kinds: str, prefix: str = "a"
) -> None:
    """Fire one incident of each kind."""
    for number, kind in enumerate(kinds):
        hass.bus.async_fire(
            EVENT_PANEL_INCIDENT,
            {
                "device_id": device.id,
                "incident_id": f"{prefix}-{number}",
                "kind": kind,
                "repeat": "false",
            },
        )
    await hass.async_block_till_done()


async def test_incident_issues(
    hass: HomeAssistant,
    freezer: FrozenDateTimeFactory,
    issue_registry: ir.IssueRegistry,
    wallview_entry: MockConfigEntry,
    panel_device: dr.DeviceEntry,
) -> None:
    """Test overheating and kernel crashes raise issues that clear after 7 days."""
    await _setup(hass, wallview_entry)
    await _incidents(hass, panel_device, "overheating", "kernel_crash", "power_loss")
    assert {issue_id for _, issue_id in issue_registry.issues} == {
        f"overheating_{wallview_entry.entry_id}",
        f"kernel_crash_{wallview_entry.entry_id}",
    }
    await _tick(hass, freezer, 7 * DAY - HOUR)
    assert len(issue_registry.issues) == 2
    await _tick(hass, freezer, 2 * HOUR)
    assert issue_registry.issues == {}


async def test_incident_while_unloaded(
    hass: HomeAssistant,
    issue_registry: ir.IssueRegistry,
    wallview_entry: MockConfigEntry,
    panel_device: dr.DeviceEntry,
) -> None:
    """Test an incident of an unloaded panel raises no issue."""
    await _setup(hass, wallview_entry)
    assert await hass.config_entries.async_unload(wallview_entry.entry_id)
    await _incidents(hass, panel_device, "overheating")
    await _setup(hass, wallview_entry)
    assert issue_registry.issues == {}


async def test_issues_on_reload_and_disable(
    hass: HomeAssistant,
    issue_registry: ir.IssueRegistry,
    wallview_entry: MockConfigEntry,
    panel_device: dr.DeviceEntry,
) -> None:
    """Test a reload keeps ignored issues, disabling the entry removes them."""
    await _setup(hass, wallview_entry)
    await _incidents(hass, panel_device, "overheating")
    issue_id = f"overheating_{wallview_entry.entry_id}"
    issue_registry.async_ignore(DOMAIN, issue_id, True)

    assert await hass.config_entries.async_reload(wallview_entry.entry_id)
    await hass.async_block_till_done()
    issue = issue_registry.async_get_issue(DOMAIN, issue_id)
    assert issue is not None
    assert issue.dismissed_version is not None

    await hass.config_entries.async_set_disabled_by(
        wallview_entry.entry_id, ConfigEntryDisabler.USER
    )
    await hass.async_block_till_done()
    assert issue_registry.issues == {}

    await hass.config_entries.async_set_disabled_by(wallview_entry.entry_id, None)
    await hass.async_block_till_done()
    assert issue_registry.async_get_issue(DOMAIN, issue_id) is not None


async def test_removed_panel(
    hass: HomeAssistant,
    hass_storage: dict[str, Any],
    issue_registry: ir.IssueRegistry,
    wallview_entry: MockConfigEntry,
    fault_sensor: str,
) -> None:
    """Test removing a panel removes its issues and its state."""
    await _setup(hass, wallview_entry)
    await _counter(hass, fault_sensor, "5", "8")
    assert _issue(issue_registry, "fault_restarts", wallview_entry) is not None

    await hass.config_entries.async_remove(wallview_entry.entry_id)
    await hass.async_block_till_done()
    assert issue_registry.issues == {}
    assert wallview_entry.entry_id not in await _saved(hass, hass_storage)

"""Test the incident notification blueprint."""

from datetime import timedelta
from pathlib import Path
import shutil
from typing import Any

from freezegun.api import FrozenDateTimeFactory
import pytest
from pytest_homeassistant_custom_component.common import (
    MockConfigEntry,
    async_fire_time_changed,
    async_mock_service,
)

from homeassistant.components.automation.config import AUTOMATION_BLUEPRINT_SCHEMA
from homeassistant.components.blueprint import models
from homeassistant.core import CoreState, HomeAssistant, ServiceCall
from homeassistant.helpers import device_registry as dr, entity_registry as er
from homeassistant.setup import async_setup_component
from homeassistant.util import yaml as yaml_util

from .conftest import REPLAY_ACTION, TITLE

BLUEPRINT = (
    Path(__file__).parent.parent
    / "blueprints"
    / "automation"
    / "wallview"
    / "incident_notification.yaml"
)
NOTIFY = [
    {
        "action": "test.notify",
        "data": {"title": "{{ title }}", "message": "{{ message }}"},
    }
]
ENTITIES = ("sensor.wallview_cc00_uptime", "button.wallview_cc00_restart")


@pytest.fixture(autouse=True)
def blueprint_folder(hass: HomeAssistant, tmp_path: Path) -> None:
    """Put the blueprint where Home Assistant looks for it."""
    folder = tmp_path / "blueprints" / "automation" / "wallview"
    folder.mkdir(parents=True)
    shutil.copy(BLUEPRINT, folder / BLUEPRINT.name)
    hass.config.config_dir = str(tmp_path)


@pytest.fixture
def notify_calls(hass: HomeAssistant) -> list[ServiceCall]:
    """Register the notification action of the tests."""
    return async_mock_service(hass, "test", "notify")


@pytest.fixture
def panel_entities(
    entity_registry: er.EntityRegistry,
    esphome_entry: MockConfigEntry,
    panel_device: dr.DeviceEntry,
) -> tuple[str, ...]:
    """Register two of the panel's entities."""
    for entity_id in ENTITIES:
        domain, object_id = entity_id.split(".")
        entity_registry.async_get_or_create(
            domain,
            "esphome",
            object_id,
            config_entry=esphome_entry,
            device_id=panel_device.id,
            suggested_object_id=object_id,
        )
    return ENTITIES


async def _automation(
    hass: HomeAssistant, device: dr.DeviceEntry, **inputs: Any
) -> None:
    """Create an automation from the blueprint."""
    assert await async_setup_component(
        hass,
        "automation",
        {
            "automation": {
                "id": "incident_notification",
                "alias": "Panel incidents",
                "use_blueprint": {
                    "path": f"wallview/{BLUEPRINT.name}",
                    "input": {"panel": device.id, **inputs},
                },
            }
        },
    )
    await hass.async_block_till_done()
    state = hass.states.get("automation.panel_incidents")
    assert state is not None
    assert state.state == "on"


async def _incident(
    hass: HomeAssistant, event_type: str, device_id: str, **data: str
) -> None:
    """Fire an incident event."""
    hass.bus.async_fire(
        event_type,
        {
            "device_id": device_id,
            "incident_id": "0a1b2c3d-31240-412",
            "kind": "kernel_crash",
            "severity": "critical",
            "detail": "Kernel panic - not syncing: Attempted to kill init!",
            "count": "1",
            "repeat": "false",
            **data,
        },
    )
    await hass.async_block_till_done()


async def _set(hass: HomeAssistant, entities: tuple[str, ...], state: str) -> None:
    """Set every entity of the panel to one state."""
    for entity_id in entities:
        hass.states.async_set(entity_id, state)
    await hass.async_block_till_done()


async def _tick(
    hass: HomeAssistant, freezer: FrozenDateTimeFactory, delta: timedelta
) -> None:
    """Let time pass."""
    freezer.tick(delta)
    async_fire_time_changed(hass)
    await hass.async_block_till_done()


def test_blueprint_is_valid() -> None:
    """Test the blueprint passes Home Assistant's blueprint validation."""
    blueprint = models.Blueprint(
        yaml_util.load_yaml_dict(BLUEPRINT),
        expected_domain="automation",
        schema=AUTOMATION_BLUEPRINT_SCHEMA,
    )
    assert blueprint.metadata["source_url"].endswith(
        "blueprints/automation/wallview/incident_notification.yaml"
    )
    assert set(blueprint.inputs) == {
        "panel",
        "minimum_severity",
        "notify_action",
        "notify_unavailable",
        "unavailable_minutes",
    }


async def test_incidents_notify_once(
    hass: HomeAssistant,
    panel_device: dr.DeviceEntry,
    notify_calls: list[ServiceCall],
) -> None:
    """Test each incident of the panel notifies once."""
    await _automation(hass, panel_device, notify_action=NOTIFY)

    await _incident(hass, "esphome.wallview_incident", panel_device.id)
    assert [call.data for call in notify_calls] == [
        {
            "title": f"{TITLE}: Kernel crash",
            "message": "Critical: Kernel panic - not syncing: Attempted to kill init!",
        }
    ]

    await _incident(hass, "esphome.wallview_incident", panel_device.id, repeat="true")
    await _incident(hass, "esphome.wallview_incident", "another-device")
    await _incident(hass, "wallview_incident", "another-device")
    assert len(notify_calls) == 1

    await _incident(
        hass,
        "wallview_incident",
        panel_device.id,
        kind="browser_recovery",
        severity="warning",
        detail="",
        count="3",
    )
    await _incident(hass, "wallview_incident", panel_device.id, kind="new_kind")
    assert [call.data for call in notify_calls[1:]] == [
        {
            "title": f"{TITLE}: Browser recovered",
            "message": "Warning: no details (3 times)",
        },
        {
            "title": f"{TITLE}: Incident",
            "message": "Critical: Kernel panic - not syncing: Attempted to kill init!",
        },
    ]


async def test_minimum_severity(
    hass: HomeAssistant,
    panel_device: dr.DeviceEntry,
    notify_calls: list[ServiceCall],
) -> None:
    """Test incidents below the minimum severity do not notify."""
    await _automation(
        hass, panel_device, notify_action=NOTIFY, minimum_severity="critical"
    )
    await _incident(
        hass, "esphome.wallview_incident", panel_device.id, severity="warning"
    )
    await _incident(hass, "esphome.wallview_incident", panel_device.id, severity="info")
    assert notify_calls == []
    await _incident(hass, "esphome.wallview_incident", panel_device.id)
    assert len(notify_calls) == 1


async def test_default_notification(
    hass: HomeAssistant, panel_device: dr.DeviceEntry
) -> None:
    """Test the default action creates a persistent notification."""
    calls = async_mock_service(hass, "persistent_notification", "create")
    await _automation(hass, panel_device)
    await _incident(hass, "esphome.wallview_incident", panel_device.id)
    assert len(calls) == 1
    assert calls[0].data["title"] == f"{TITLE}: Kernel crash"


@pytest.mark.parametrize(("enabled", "expected"), [(True, 1), (False, 0)])
async def test_panel_unavailable(
    hass: HomeAssistant,
    freezer: FrozenDateTimeFactory,
    panel_device: dr.DeviceEntry,
    panel_entities: tuple[str, ...],
    notify_calls: list[ServiceCall],
    enabled: bool,
    expected: int,
) -> None:
    """Test a panel unavailable for the chosen minutes notifies, if enabled."""
    await _set(hass, panel_entities, "12")
    await _automation(
        hass,
        panel_device,
        notify_action=NOTIFY,
        notify_unavailable=enabled,
        unavailable_minutes=5,
    )
    await _set(hass, panel_entities, "unavailable")
    await _tick(hass, freezer, timedelta(minutes=4))
    assert notify_calls == []
    await _tick(hass, freezer, timedelta(minutes=2))
    assert len(notify_calls) == expected
    if expected:
        assert notify_calls[0].data == {
            "title": f"{TITLE} is unavailable",
            "message": f"{TITLE} has not been connected to Home Assistant for 5 minutes.",
        }


@pytest.mark.parametrize(("state", "expected"), [("unavailable", 1), ("12", 0)])
async def test_panel_down_at_start(
    hass: HomeAssistant,
    freezer: FrozenDateTimeFactory,
    panel_device: dr.DeviceEntry,
    panel_entities: tuple[str, ...],
    notify_calls: list[ServiceCall],
    state: str,
    expected: int,
) -> None:
    """Test a panel that is still down some minutes after the start notifies."""
    hass.set_state(CoreState.not_running)
    await _set(hass, panel_entities, "unavailable")
    await _automation(
        hass,
        panel_device,
        notify_action=NOTIFY,
        notify_unavailable=True,
        unavailable_minutes=5,
    )
    await hass.async_start()
    for entity_id in panel_entities:
        hass.states.async_set(entity_id, state)
    await _tick(hass, freezer, timedelta(minutes=6))
    assert len(notify_calls) == expected


@pytest.mark.usefixtures("esphome_entry")
async def test_incident_during_start_with_integration(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    panel_device: dr.DeviceEntry,
    notify_calls: list[ServiceCall],
) -> None:
    """Test an incident delivered while Home Assistant starts notifies once."""
    async_mock_service(hass, "esphome", REPLAY_ACTION)
    hass.set_state(CoreState.not_running)
    assert await hass.config_entries.async_setup(wallview_entry.entry_id)
    await _automation(hass, panel_device, notify_action=NOTIFY)

    await _incident(hass, "esphome.wallview_incident", panel_device.id)
    assert notify_calls == []

    await hass.async_start()
    await hass.async_block_till_done(wait_background_tasks=True)
    assert len(notify_calls) == 1

    await _incident(hass, "esphome.wallview_incident", panel_device.id, repeat="true")
    await _incident(hass, "esphome.wallview_incident", panel_device.id, incident_id="b")
    assert len(notify_calls) == 2

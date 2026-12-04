"""Test the update results of a panel."""

from typing import Any

from custom_components.wallview.const import DOMAIN, EVENT_UPDATE_RESULT
from pytest_homeassistant_custom_component.common import MockConfigEntry

from homeassistant.config_entries import ConfigEntryDisabler
from homeassistant.const import EVENT_HOMEASSISTANT_FINAL_WRITE
from homeassistant.core import HomeAssistant
from homeassistant.helpers import device_registry as dr, issue_registry as ir

from .conftest import TITLE

KEY = "wallview.updates"
FIRST = "00000000000000aa"
SECOND = "00000000000000bb"
THIRD = "00000000000000cc"
ROLLED_BACK = "2026.12.1 failed its trial on this panel; 2026.12.0 runs again"


async def _setup(hass: HomeAssistant, entry: MockConfigEntry) -> None:
    """Set up the WallView entry."""
    assert await hass.config_entries.async_setup(entry.entry_id)
    await hass.async_block_till_done()


async def _result(
    hass: HomeAssistant,
    device: dr.DeviceEntry,
    result: str,
    result_id: str,
    repeat: str = "false",
    version: str = "2026.12.1",
    reason: str = "",
) -> None:
    """Fire an update result of the panel."""
    hass.bus.async_fire(
        EVENT_UPDATE_RESULT,
        {
            "device_id": device.id,
            "result": result,
            "version": version,
            "reason": reason,
            "result_id": result_id,
            "repeat": repeat,
        },
    )
    await hass.async_block_till_done()


async def _saved(hass: HomeAssistant, hass_storage: dict[str, Any]) -> dict[str, Any]:
    """Write the store and return what it holds."""
    hass.bus.async_fire(EVENT_HOMEASSISTANT_FINAL_WRITE)
    await hass.async_block_till_done()
    data: dict[str, Any] = hass_storage[KEY]["data"]
    return data


def _issue(
    issue_registry: ir.IssueRegistry, entry: MockConfigEntry
) -> ir.IssueEntry | None:
    """Return the update issue of the panel."""
    return issue_registry.async_get_issue(DOMAIN, f"update_{entry.entry_id}")


async def test_rolled_back_raises_and_good_clears(
    hass: HomeAssistant,
    hass_storage: dict[str, Any],
    issue_registry: ir.IssueRegistry,
    wallview_entry: MockConfigEntry,
    panel_device: dr.DeviceEntry,
) -> None:
    """Test a roll back raises the issue and the next good result clears it."""
    await _setup(hass, wallview_entry)
    await _result(hass, panel_device, "rolled back", FIRST, reason=ROLLED_BACK)

    issue = _issue(issue_registry, wallview_entry)
    assert issue is not None
    assert issue.translation_key == "update_rolled_back"
    assert issue.translation_placeholders == {
        "name": TITLE,
        "version": "2026.12.1",
        "reason": ROLLED_BACK,
    }
    assert issue.severity is ir.IssueSeverity.WARNING
    assert not issue.is_fixable

    await _result(hass, panel_device, "good", SECOND, version="2026.12.2")
    assert _issue(issue_registry, wallview_entry) is None
    assert (await _saved(hass, hass_storage))[wallview_entry.entry_id] == {
        "result_id": SECOND,
        "issue": None,
    }


async def test_failed_raises(
    hass: HomeAssistant,
    issue_registry: ir.IssueRegistry,
    wallview_entry: MockConfigEntry,
    panel_device: dr.DeviceEntry,
) -> None:
    """Test a failed update raises the issue; refused and unknown leave it."""
    await _setup(hass, wallview_entry)
    await _result(hass, panel_device, "failed", FIRST, reason="the download failed")
    issue = _issue(issue_registry, wallview_entry)
    assert issue is not None
    assert issue.translation_key == "update_failed"
    assert issue.translation_placeholders is not None
    assert issue.translation_placeholders["reason"] == "the download failed"

    await _result(hass, panel_device, "refused", SECOND, reason="no update")
    await _result(hass, panel_device, "unknown", THIRD)
    issue = _issue(issue_registry, wallview_entry)
    assert issue is not None
    assert issue.translation_key == "update_failed"


async def test_refused_raises_nothing(
    hass: HomeAssistant,
    issue_registry: ir.IssueRegistry,
    wallview_entry: MockConfigEntry,
    panel_device: dr.DeviceEntry,
) -> None:
    """Test a refusal raises no issue."""
    await _setup(hass, wallview_entry)
    await _result(hass, panel_device, "refused", FIRST, reason="no update")
    assert issue_registry.issues == {}


async def test_same_result_id_twice(
    hass: HomeAssistant,
    issue_registry: ir.IssueRegistry,
    wallview_entry: MockConfigEntry,
    panel_device: dr.DeviceEntry,
) -> None:
    """Test a result ID seen before is dropped, whatever repeat says."""
    await _setup(hass, wallview_entry)
    await _result(hass, panel_device, "failed", FIRST, reason="interrupted")
    issue_registry.async_ignore(DOMAIN, f"update_{wallview_entry.entry_id}", True)

    await _result(hass, panel_device, "failed", FIRST, reason="interrupted")
    await _result(hass, panel_device, "failed", FIRST, "true", reason="interrupted")
    issue = _issue(issue_registry, wallview_entry)
    assert issue is not None
    assert issue.dismissed_version is not None


async def test_new_failure_after_dismiss(
    hass: HomeAssistant,
    issue_registry: ir.IssueRegistry,
    wallview_entry: MockConfigEntry,
    panel_device: dr.DeviceEntry,
) -> None:
    """Test a new failure shows again after the last one was dismissed."""
    await _setup(hass, wallview_entry)
    await _result(hass, panel_device, "failed", FIRST, reason="interrupted")
    issue_registry.async_ignore(DOMAIN, f"update_{wallview_entry.entry_id}", True)

    await _result(hass, panel_device, "rolled back", SECOND, reason=ROLLED_BACK)
    issue = _issue(issue_registry, wallview_entry)
    assert issue is not None
    assert issue.dismissed_version is None
    assert issue.translation_key == "update_rolled_back"


async def test_repeat_on_first_sight(
    hass: HomeAssistant,
    issue_registry: ir.IssueRegistry,
    wallview_entry: MockConfigEntry,
    panel_device: dr.DeviceEntry,
) -> None:
    """Test a repeated result the integration has not seen is handled."""
    await _setup(hass, wallview_entry)
    await _result(hass, panel_device, "rolled back", FIRST, "true", reason=ROLLED_BACK)
    assert _issue(issue_registry, wallview_entry) is not None


async def test_after_restart(
    hass: HomeAssistant,
    hass_storage: dict[str, Any],
    issue_registry: ir.IssueRegistry,
    wallview_entry: MockConfigEntry,
    panel_device: dr.DeviceEntry,
) -> None:
    """Test the stored result survives a restart and a new ID is handled."""
    hass_storage[KEY] = {
        "version": 1,
        "key": KEY,
        "data": {
            wallview_entry.entry_id: {
                "result_id": FIRST,
                "issue": {
                    "translation_key": "update_rolled_back",
                    "version": "2026.12.1",
                    "reason": ROLLED_BACK,
                },
            },
            "removed": {"result_id": SECOND, "issue": None},
        },
    }
    await _setup(hass, wallview_entry)
    issue = _issue(issue_registry, wallview_entry)
    assert issue is not None
    assert issue.translation_key == "update_rolled_back"
    issue_registry.async_ignore(DOMAIN, f"update_{wallview_entry.entry_id}", True)

    await _result(hass, panel_device, "rolled back", FIRST, "true", reason=ROLLED_BACK)
    issue = _issue(issue_registry, wallview_entry)
    assert issue is not None
    assert issue.dismissed_version is not None

    await _result(hass, panel_device, "good", SECOND, "true", version="2026.12.2")
    assert _issue(issue_registry, wallview_entry) is None
    assert await _saved(hass, hass_storage) == {
        wallview_entry.entry_id: {"result_id": SECOND, "issue": None}
    }


async def test_result_before_setup(
    hass: HomeAssistant,
    issue_registry: ir.IssueRegistry,
    wallview_entry: MockConfigEntry,
    panel_device: dr.DeviceEntry,
) -> None:
    """Test a result of a panel that is not loaded raises its issue on setup."""
    await _setup(hass, wallview_entry)
    assert await hass.config_entries.async_unload(wallview_entry.entry_id)
    await _result(hass, panel_device, "failed", FIRST, reason="interrupted")
    assert issue_registry.issues == {}

    await _setup(hass, wallview_entry)
    assert _issue(issue_registry, wallview_entry) is not None


async def test_ignored_events(
    hass: HomeAssistant,
    hass_storage: dict[str, Any],
    issue_registry: ir.IssueRegistry,
    device_registry: dr.DeviceRegistry,
    wallview_entry: MockConfigEntry,
    panel_device: dr.DeviceEntry,
) -> None:
    """Test results without a valid ID or of an unknown device are dropped."""
    await _setup(hass, wallview_entry)
    for result_id in ("", "00000000000000a", "00000000000000AA", "0" * 17):
        await _result(hass, panel_device, "failed", result_id)
    hass.bus.async_fire(EVENT_UPDATE_RESULT, {"result": "failed", "result_id": FIRST})
    await hass.async_block_till_done()
    other = device_registry.async_get_or_create(
        config_entry_id=wallview_entry.entry_id, identifiers={(DOMAIN, "other")}
    )
    await _result(hass, other, "failed", FIRST)
    assert issue_registry.issues == {}
    hass.bus.async_fire(EVENT_HOMEASSISTANT_FINAL_WRITE)
    await hass.async_block_till_done()
    assert KEY not in hass_storage


async def test_disabled_and_removed_panel(
    hass: HomeAssistant,
    hass_storage: dict[str, Any],
    issue_registry: ir.IssueRegistry,
    wallview_entry: MockConfigEntry,
    panel_device: dr.DeviceEntry,
) -> None:
    """Test disabling removes the issue and removing forgets the panel."""
    await _setup(hass, wallview_entry)
    await _result(hass, panel_device, "failed", FIRST, reason="interrupted")
    await hass.config_entries.async_set_disabled_by(
        wallview_entry.entry_id, ConfigEntryDisabler.USER
    )
    await hass.async_block_till_done()
    assert issue_registry.issues == {}

    await hass.config_entries.async_set_disabled_by(wallview_entry.entry_id, None)
    await hass.async_block_till_done()
    assert _issue(issue_registry, wallview_entry) is not None

    await hass.config_entries.async_remove(wallview_entry.entry_id)
    await hass.async_block_till_done()
    assert issue_registry.issues == {}
    assert await _saved(hass, hass_storage) == {}

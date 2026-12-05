"""Replay the update results of the end-to-end A/B test into Home Assistant."""

import json
import os
from pathlib import Path
from typing import Any

from custom_components.wallview.const import DOMAIN, EVENT_UPDATE_RESULT
from pytest_homeassistant_custom_component.common import MockConfigEntry

from homeassistant.core import HomeAssistant
from homeassistant.helpers import device_registry as dr, issue_registry as ir

from .conftest import TITLE

RECORDING = Path(
    os.environ.get(
        "WALLVIEW_E2E_RESULTS",
        Path(__file__).parent / "fixtures" / "update-results-e2e.json",
    )
)


def _checkpoints() -> list[dict[str, Any]]:
    """Return the checkpoints the end-to-end test recorded."""
    checkpoints: list[dict[str, Any]] = json.loads(RECORDING.read_text())["checkpoints"]
    return checkpoints


async def test_replay_of_the_ab_path(
    hass: HomeAssistant,
    issue_registry: ir.IssueRegistry,
    wallview_entry: MockConfigEntry,
    panel_device: dr.DeviceEntry,
) -> None:
    """Test every step of the A/B path leaves the issue the panel's results call for."""
    assert await hass.config_entries.async_setup(wallview_entry.entry_id)
    await hass.async_block_till_done()
    checkpoints = _checkpoints()
    assert checkpoints

    for checkpoint in checkpoints:
        for event in checkpoint["events"]:
            hass.bus.async_fire(
                EVENT_UPDATE_RESULT, {"device_id": panel_device.id, **event}
            )
            await hass.async_block_till_done()

        issue = issue_registry.async_get_issue(
            DOMAIN, f"update_{wallview_entry.entry_id}"
        )
        expected = checkpoint["issue"]
        if expected is None:
            assert issue is None, checkpoint["label"]
            continue
        assert issue is not None, checkpoint["label"]
        assert issue.translation_key == expected["key"], checkpoint["label"]
        assert issue.translation_placeholders == {
            "name": TITLE,
            "version": expected["version"],
            "reason": expected["reason"],
        }, checkpoint["label"]

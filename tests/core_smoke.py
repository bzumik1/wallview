"""Load the distributed WallView component in an isolated Home Assistant Core."""

import asyncio
from ipaddress import IPv6Address
import json
from pathlib import Path
import shutil
from tempfile import TemporaryDirectory

from packaging.version import Version

from homeassistant import bootstrap, loader
from homeassistant.components.frontend import async_panel_exists
from homeassistant.config_entries import (
    SOURCE_ZEROCONF,
    ConfigEntries,
    ConfigEntryState,
)
from homeassistant.const import __version__
from homeassistant.core import HomeAssistant
from homeassistant.core_config import async_process_ha_core_config
from homeassistant.data_entry_flow import FlowResultType
from homeassistant.exceptions import ServiceValidationError
from homeassistant.helpers.service_info.zeroconf import ZeroconfServiceInfo

ROOT = Path(__file__).resolve().parents[1]


async def exercise(hass: HomeAssistant) -> None:
    """Discover a synthetic panel and verify setup, options and unload."""
    loader.async_setup(hass)
    hass.config.skip_pip = True
    hass.config_entries = ConfigEntries(hass, {})
    assert await bootstrap.async_load_base_functionality(hass)
    await async_process_ha_core_config(hass, {})

    discovery = ZeroconfServiceInfo(
        ip_address=IPv6Address(1),
        ip_addresses=[IPv6Address(1)],
        port=None,
        hostname="panel.local.",
        type="_esphomelib._tcp.local.",
        name="panel._esphomelib._tcp.local.",
        properties={"mac": "020000000001"},
    )
    entries = hass.config_entries
    form = await entries.flow.async_init(
        "wallview", context={"source": SOURCE_ZEROCONF}, data=discovery
    )
    assert form["step_id"] == "confirm"
    result = await entries.flow.async_configure(form["flow_id"], {})
    assert result["type"] is FlowResultType.CREATE_ENTRY
    entry = result["result"]
    assert entry.state is ConfigEntryState.LOADED, entry.reason
    assert async_panel_exists(hass, "wallview")
    try:
        await hass.services.async_call(
            "wallview",
            "regenerate_voice_fillers",
            {"device_id": "missing"},
            blocking=True,
        )
    except ServiceValidationError as error:
        if error.translation_key != "not_a_panel":
            raise
    else:
        raise AssertionError("WallView accepted an unknown device")
    options = await entries.options.async_init(entry.entry_id)
    assert options["type"] is FlowResultType.FORM
    saved = await entries.options.async_configure(
        options["flow_id"], {"show_dashboard": False}
    )
    assert saved["type"] is FlowResultType.CREATE_ENTRY
    assert entry.options["show_dashboard"] is False
    assert await entries.async_unload(entry.entry_id)
    assert entry.state is ConfigEntryState.NOT_LOADED


async def run(config_dir: str) -> None:
    """Stop Core even when a check fails."""
    hass = HomeAssistant(config_dir)
    try:
        await exercise(hass)
    finally:
        await hass.async_stop(force=True)


if __name__ == "__main__":
    minimum = json.loads((ROOT / "hacs.json").read_text())["homeassistant"]
    assert Version(__version__) >= Version(minimum), (__version__, minimum)
    with TemporaryDirectory() as directory:
        shutil.copytree(
            ROOT / "custom_components" / "wallview",
            Path(directory) / "custom_components" / "wallview",
        )
        asyncio.run(run(directory))

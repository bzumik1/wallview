"""Test that the integration serves the dashboard and registers the kiosk panel."""

from http import HTTPStatus

from custom_components.wallview.frontend import FRONTEND_DIR, bundle_digest
from pytest_homeassistant_custom_component.common import MockConfigEntry
from pytest_homeassistant_custom_component.typing import ClientSessionGenerator

from homeassistant.components.frontend import DATA_EXTRA_MODULE_URL, DATA_PANELS
from homeassistant.core import HomeAssistant
from homeassistant.loader import async_get_integration


async def test_dashboard_is_registered(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    hass_client: ClientSessionGenerator,
) -> None:
    """Test the module, the panel and the static files share one versioned URL."""
    assert await hass.config_entries.async_setup(wallview_entry.entry_id)
    await hass.async_block_till_done()
    version = str((await async_get_integration(hass, "wallview")).version)
    digest = bundle_digest()
    url = f"/wallview_static/{version}-{digest}/wallview.js"

    assert url in hass.data[DATA_EXTRA_MODULE_URL].urls

    panel = hass.data[DATA_PANELS]["wallview"]
    assert panel.component_name == "custom"
    assert panel.sidebar_title is None
    assert panel.require_admin is False
    assert panel.config == {
        "_panel_custom": {
            "name": "wallview-panel",
            "embed_iframe": False,
            "trust_external": False,
            "handle_safe_area": False,
            "module_url": url,
        },
        "version": version,
        "build": digest,
    }

    client = await hass_client()
    response = await client.get(url)
    assert response.status == HTTPStatus.OK
    assert await response.read() == (FRONTEND_DIR / "wallview.js").read_bytes()

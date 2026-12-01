"""Serve the WallView dashboard: cards, strategy and the full-screen kiosk panel."""

from pathlib import Path

from homeassistant.components import panel_custom
from homeassistant.components.frontend import add_extra_js_url
from homeassistant.components.http.server import StaticPathConfig
from homeassistant.core import HomeAssistant
from homeassistant.loader import async_get_integration

from .const import DOMAIN

FRONTEND_DIR = Path(__file__).parent / "frontend"
BUNDLE = "wallview.js"
PANEL_URL_PATH = "wallview"
PANEL_ELEMENT = "wallview-panel"
STATIC_URL = "/wallview_static"


def bundle_url(version: str) -> str:
    """Return the versioned URL of the bundle, so browsers never keep an old one."""
    return f"{STATIC_URL}/{version}/{BUNDLE}"


async def async_setup_frontend(hass: HomeAssistant) -> None:
    """Register the static files, the global module and the kiosk panel once."""
    version = str((await async_get_integration(hass, DOMAIN)).version)
    await hass.http.async_register_static_paths(
        [StaticPathConfig(f"{STATIC_URL}/{version}", str(FRONTEND_DIR), True)]
    )
    url = bundle_url(version)
    add_extra_js_url(hass, url)
    await panel_custom.async_register_panel(
        hass,
        frontend_url_path=PANEL_URL_PATH,
        webcomponent_name=PANEL_ELEMENT,
        module_url=url,
        require_admin=False,
        config={"version": version},
    )

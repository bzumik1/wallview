"""Serve the WallView dashboard: cards, strategy and the full-screen kiosk panel."""

from hashlib import sha256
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


def static_path(version: str, digest: str) -> str:
    """Return the URL directory of this exact build, so browsers never keep an old one."""
    return f"{STATIC_URL}/{version}-{digest}"


def bundle_digest() -> str:
    """Return a short hash of the bundle's content."""
    return sha256((FRONTEND_DIR / BUNDLE).read_bytes()).hexdigest()[:8]


async def async_setup_frontend(hass: HomeAssistant) -> None:
    """Register the static files, the global module and the kiosk panel once."""
    version = str((await async_get_integration(hass, DOMAIN)).version)
    digest = await hass.async_add_executor_job(bundle_digest)
    path = static_path(version, digest)
    await hass.http.async_register_static_paths(
        [StaticPathConfig(path, str(FRONTEND_DIR), True)]
    )
    url = f"{path}/{BUNDLE}"
    add_extra_js_url(hass, url)
    await panel_custom.async_register_panel(
        hass,
        frontend_url_path=PANEL_URL_PATH,
        webcomponent_name=PANEL_ELEMENT,
        module_url=url,
        require_admin=False,
        config={"version": version, "build": digest},
    )

"""Test the option that points a panel's Dashboard URL at the WallView kiosk page."""

from typing import Any
from unittest.mock import MagicMock, patch

from custom_components.wallview import dashboard
from custom_components.wallview.const import CONF_PREVIOUS_URL, CONF_SHOW_DASHBOARD
from custom_components.wallview.incidents import DATA_INCIDENTS
from custom_components.wallview.issues import DATA_ISSUES
import pytest
from pytest_homeassistant_custom_component.common import MockConfigEntry

from homeassistant.core import HomeAssistant, ServiceCall
from homeassistant.data_entry_flow import FlowResultType
from homeassistant.exceptions import HomeAssistantError
from homeassistant.helpers import device_registry as dr, entity_registry as er

from .conftest import MAC

TEXT = "text.wallview_bbcc00_dashboard_url"
CURRENT = "http://ha.example:8123/lovelace/0"
UNIQUE_ID = f"{MAC.replace(':', '').upper()}/0/text_info/Dashboard URL"


def _register_text(
    entity_registry: er.EntityRegistry,
    esphome_entry: MockConfigEntry,
    unique_id: str,
    device_id: str | None,
    object_id: str = "wallview_bbcc00_dashboard_url",
) -> er.RegistryEntry:
    return entity_registry.async_get_or_create(
        "text",
        "esphome",
        unique_id,
        config_entry=esphome_entry,
        device_id=device_id,
        suggested_object_id=object_id,
    )


@pytest.fixture
def panel_device(
    hass: HomeAssistant,
    esphome_entry: MockConfigEntry,
    device_registry: dr.DeviceRegistry,
    entity_registry: er.EntityRegistry,
) -> str:
    """Register the panel's ESPHome device with its Dashboard URL text entity."""
    device_registry.async_get_or_create(
        config_entry_id=esphome_entry.entry_id,
        identifiers={("esphome", "sub-device")},
    )
    device = device_registry.async_get_or_create(
        config_entry_id=esphome_entry.entry_id,
        connections={(dr.CONNECTION_NETWORK_MAC, MAC)},
    )
    _register_text(entity_registry, esphome_entry, UNIQUE_ID, device.id)
    hass.states.async_set(TEXT, CURRENT)
    return device.id


class Panel:
    """Stand in for the panel's text.set_value: record, apply, fail or ignore."""

    def __init__(self, hass: HomeAssistant) -> None:
        """Register the service."""
        self.hass = hass
        self.calls: list[dict[str, Any]] = []
        self.error: Exception | None = None
        self.applies = True
        self.delay = 0.0
        hass.services.async_register("text", "set_value", self._handle)

    async def _handle(self, call: ServiceCall) -> None:
        self.calls.append(dict(call.data))
        if self.error is not None:
            raise self.error
        if not self.applies:
            return
        entity_id, value = call.data["entity_id"], call.data["value"]
        if self.delay:
            self.hass.loop.call_later(
                self.delay, self.hass.states.async_set, entity_id, value
            )
        else:
            self.hass.states.async_set(entity_id, value)

    @property
    def values(self) -> list[str]:
        """Return the values written so far."""
        return [call["value"] for call in self.calls]


@pytest.fixture
def panel(hass: HomeAssistant) -> Panel:
    """Return the stand-in panel."""
    return Panel(hass)


async def _open(hass: HomeAssistant, entry: MockConfigEntry) -> dict[str, Any]:
    result = await hass.config_entries.options.async_init(entry.entry_id)
    assert result["type"] is FlowResultType.FORM
    return dict(result)


async def _submit(
    hass: HomeAssistant, entry: MockConfigEntry, show: bool
) -> dict[str, Any]:
    form = await _open(hass, entry)
    return dict(
        await hass.config_entries.options.async_configure(
            form["flow_id"], {CONF_SHOW_DASHBOARD: show}
        )
    )


def _default(form: dict[str, Any]) -> bool:
    marker = next(iter(form["data_schema"].schema))
    value: bool = marker.default()
    return value


async def test_show_and_restore(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    panel_device: str,
    panel: Panel,
) -> None:
    """Test the kiosk page keeps the origin and the previous URL comes back."""
    form = await _open(hass, wallview_entry)
    kiosk = f"http://ha.example:8123/wallview?panel={panel_device}"
    assert _default(form) is False
    assert form["description_placeholders"] == {
        "name": wallview_entry.title,
        "current": CURRENT,
        "target": kiosk,
        "previous": CURRENT,
    }

    result = await _submit(hass, wallview_entry, True)
    assert result["type"] is FlowResultType.CREATE_ENTRY
    assert panel.calls == [{"entity_id": TEXT, "value": kiosk}]
    assert wallview_entry.options == {
        CONF_SHOW_DASHBOARD: True,
        CONF_PREVIOUS_URL: CURRENT,
    }

    form = await _open(hass, wallview_entry)
    assert _default(form) is True
    assert form["description_placeholders"]["previous"] == CURRENT
    result = await _submit(hass, wallview_entry, True)
    assert result["type"] is FlowResultType.CREATE_ENTRY
    assert len(panel.calls) == 1
    assert wallview_entry.options[CONF_PREVIOUS_URL] == CURRENT

    result = await _submit(hass, wallview_entry, False)
    assert result["type"] is FlowResultType.CREATE_ENTRY
    assert panel.values == [kiosk, CURRENT]
    assert wallview_entry.options == {CONF_SHOW_DASHBOARD: False}


async def test_restore_keeps_the_current_origin(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    panel_device: str,
    panel: Panel,
) -> None:
    """Test turning off restores the old page on the address the panel uses now."""
    hass.config_entries.async_update_entry(
        wallview_entry,
        options={
            CONF_SHOW_DASHBOARD: True,
            CONF_PREVIOUS_URL: "http://old.example:8123/lovelace/0#top",
        },
    )
    hass.states.async_set(TEXT, f"https://ha.example/wallview?panel={panel_device}")
    result = await _submit(hass, wallview_entry, False)
    assert result["type"] is FlowResultType.CREATE_ENTRY
    assert panel.values == ["https://ha.example/lovelace/0#top"]


async def test_show_again_keeps_a_chosen_dashboard(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    panel_device: str,
    panel: Panel,
) -> None:
    """Test turning on again only updates the panel's device ID."""
    hass.states.async_set(
        TEXT, "http://ha.example:8123/wallview/dashboard-x?panel=old&lang=cs&debug"
    )
    result = await _submit(hass, wallview_entry, True)
    assert result["type"] is FlowResultType.CREATE_ENTRY
    assert panel.values == [
        f"http://ha.example:8123/wallview/dashboard-x?lang=cs&debug=&panel={panel_device}"
    ]
    assert wallview_entry.options == {CONF_SHOW_DASHBOARD: True}


async def test_off_without_on_changes_nothing(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    panel_device: str,
    panel: Panel,
) -> None:
    """Test turning the option off when the panel shows another page."""
    result = await _submit(hass, wallview_entry, False)
    assert result["type"] is FlowResultType.CREATE_ENTRY
    assert not panel.calls
    assert wallview_entry.options == {CONF_SHOW_DASHBOARD: False}


async def test_off_keeps_a_url_changed_by_hand(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    panel_device: str,
    panel: Panel,
) -> None:
    """Test turning off does not overwrite a Dashboard URL changed in the meantime."""
    await _submit(hass, wallview_entry, True)
    hass.states.async_set(TEXT, "http://ha.example:8123/lovelace/other")
    form = await _open(hass, wallview_entry)
    assert _default(form) is False
    result = await _submit(hass, wallview_entry, False)
    assert result["type"] is FlowResultType.CREATE_ENTRY
    assert len(panel.calls) == 1
    assert wallview_entry.options == {CONF_SHOW_DASHBOARD: False}


async def test_off_without_a_stored_url(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    panel_device: str,
    panel: Panel,
) -> None:
    """Test turning off explains that there is no URL to restore."""
    hass.states.async_set(TEXT, f"http://ha.example:8123/wallview?panel={panel_device}")
    form = await _open(hass, wallview_entry)
    assert _default(form) is True
    assert form["description_placeholders"]["previous"] == "–"
    result = await _submit(hass, wallview_entry, False)
    assert result["type"] is FlowResultType.FORM
    assert result["errors"] == {"base": "no_previous_url"}
    assert _default(result) is False
    assert not panel.calls


@pytest.mark.parametrize(
    ("state", "error"),
    [
        ("unavailable", "dashboard_url_unavailable"),
        ("unknown", "dashboard_url_unavailable"),
        ("ftp://ha.example/", "dashboard_url_invalid"),
    ],
)
async def test_errors_from_the_url(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    panel_device: str,
    panel: Panel,
    state: str,
    error: str,
) -> None:
    """Test the form explains why the URL cannot be changed."""
    hass.states.async_set(TEXT, state)
    result = await _submit(hass, wallview_entry, True)
    assert result["type"] is FlowResultType.FORM
    assert result["errors"] == {"base": error}
    assert _default(result) is True
    assert not panel.calls
    assert wallview_entry.options == {}


@pytest.mark.parametrize(
    ("error", "applies"),
    [
        (HomeAssistantError("connection lost"), True),
        (ValueError("too long"), True),
        (None, False),
    ],
)
async def test_errors_from_the_panel(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    panel_device: str,
    panel: Panel,
    monkeypatch: pytest.MonkeyPatch,
    error: Exception | None,
    applies: bool,
) -> None:
    """Test a failed or unconfirmed write is a form error and stores nothing."""
    monkeypatch.setattr(dashboard, "APPLY_TIMEOUT_SECONDS", 0.05)
    panel.error = error
    panel.applies = applies
    result = await _submit(hass, wallview_entry, True)
    assert result["type"] is FlowResultType.FORM
    assert result["errors"] == {
        "base": "cannot_set_dashboard_url" if error else "dashboard_url_not_applied"
    }
    assert len(panel.calls) == 1
    assert wallview_entry.options == {}


async def test_home_assistant_os_default_address(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    panel_device: str,
    panel: Panel,
) -> None:
    """Test the usual Home Assistant OS address is a valid origin."""
    hass.states.async_set(TEXT, "http://homeassistant.local:8123")
    result = await _submit(hass, wallview_entry, True)
    assert result["type"] is FlowResultType.CREATE_ENTRY
    assert panel.values == [
        f"http://homeassistant.local:8123/wallview?panel={panel_device}"
    ]


async def test_confirmation_after_the_call(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    panel_device: str,
    panel: Panel,
) -> None:
    """Test the panel's state report may arrive after the call returns."""
    panel.delay = 0.05
    result = await _submit(hass, wallview_entry, True)
    assert result["type"] is FlowResultType.CREATE_ENTRY
    assert wallview_entry.options[CONF_PREVIOUS_URL] == CURRENT


async def test_unconfirmed_write_logs_the_previous_url(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    panel_device: str,
    panel: Panel,
    monkeypatch: pytest.MonkeyPatch,
    caplog: pytest.LogCaptureFixture,
) -> None:
    """Test the old URL stays findable when the panel confirms too late."""
    monkeypatch.setattr(dashboard, "APPLY_TIMEOUT_SECONDS", 0.05)
    panel.applies = False
    result = await _submit(hass, wallview_entry, True)
    assert result["errors"] == {"base": "dashboard_url_not_applied"}
    assert f"previous Dashboard URL was {CURRENT}" in caplog.text


async def test_confirmation_during_the_call(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    panel_device: str,
) -> None:
    """Test a state report that arrives before the call returns counts."""

    async def report_then_change(call: ServiceCall) -> None:
        hass.states.async_set(TEXT, call.data["value"])
        hass.states.async_set(TEXT, CURRENT)

    hass.services.async_register("text", "set_value", report_then_change)
    result = await _submit(hass, wallview_entry, True)
    assert result["type"] is FlowResultType.CREATE_ENTRY


async def test_error_without_esphome(
    hass: HomeAssistant, wallview_entry: MockConfigEntry
) -> None:
    """Test the form asks to add the panel in ESPHome first."""
    form = await _open(hass, wallview_entry)
    assert form["description_placeholders"]["current"] == "–"
    result = await _submit(hass, wallview_entry, True)
    assert result["errors"] == {"base": "esphome_missing"}


@pytest.mark.parametrize("with_device", [False, True])
async def test_error_without_entity_or_device(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    esphome_entry: MockConfigEntry,
    entity_registry: er.EntityRegistry,
    with_device: bool,
) -> None:
    """Test a panel without a usable Dashboard URL entity."""
    if with_device:
        _register_text(entity_registry, esphome_entry, UNIQUE_ID, None)
        hass.states.async_set(TEXT, CURRENT)
    result = await _submit(hass, wallview_entry, True)
    assert result["errors"] == {"base": "no_dashboard_url"}


async def test_error_for_a_disabled_entity(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    panel_device: str,
    entity_registry: er.EntityRegistry,
) -> None:
    """Test a disabled Dashboard URL entity is named as the cause."""
    entity_registry.async_update_entity(TEXT, disabled_by=er.RegistryEntryDisabler.USER)
    result = await _submit(hass, wallview_entry, True)
    assert result["errors"] == {"base": "dashboard_url_disabled"}


async def test_off_after_the_panel_left_esphome(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    panel: Panel,
    caplog: pytest.LogCaptureFixture,
) -> None:
    """Test the option can be turned off when nothing is left to restore."""
    hass.config_entries.async_update_entry(
        wallview_entry,
        options={CONF_SHOW_DASHBOARD: True, CONF_PREVIOUS_URL: CURRENT},
    )
    form = await _open(hass, wallview_entry)
    assert _default(form) is True
    result = await _submit(hass, wallview_entry, False)
    assert result["type"] is FlowResultType.CREATE_ENTRY
    assert wallview_entry.options == {CONF_SHOW_DASHBOARD: False}
    assert not panel.calls
    assert f"set its Dashboard URL to {CURRENT}" in caplog.text


async def test_off_while_the_panel_is_offline(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    panel_device: str,
    panel: Panel,
) -> None:
    """Test turning off waits for the panel instead of forgetting the old URL."""
    hass.config_entries.async_update_entry(
        wallview_entry,
        options={CONF_SHOW_DASHBOARD: True, CONF_PREVIOUS_URL: CURRENT},
    )
    hass.states.async_set(TEXT, "unavailable")
    form = await _open(hass, wallview_entry)
    assert _default(form) is True
    assert form["description_placeholders"]["previous"] == CURRENT
    result = await _submit(hass, wallview_entry, False)
    assert result["errors"] == {"base": "dashboard_url_unavailable"}
    assert wallview_entry.options[CONF_PREVIOUS_URL] == CURRENT


async def test_removing_the_panel_restores_its_page(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    panel_device: str,
    panel: Panel,
) -> None:
    """Test removing the WallView entry gives the panel its old page back."""
    await _submit(hass, wallview_entry, True)
    await hass.config_entries.async_remove(wallview_entry.entry_id)
    assert panel.values[-1] == CURRENT


async def test_removing_the_panel_revokes_its_sign_in_when_restoring_fails(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    panel_device: str,
    panel: Panel,
) -> None:
    """Test an unexpected error while restoring still revokes the sign-in and forgets issues and incidents."""
    await _submit(hass, wallview_entry, True)
    panel.error = RuntimeError("unexpected")
    issues = hass.data[DATA_ISSUES] = MagicMock()
    incidents = hass.data[DATA_INCIDENTS] = MagicMock()
    with (
        patch("custom_components.wallview.async_remove_kiosk_credentials") as revoke,
        patch("custom_components.wallview.async_remove_issue") as remove_issue,
    ):
        await hass.config_entries.async_remove(wallview_entry.entry_id)
    revoke.assert_awaited_once()
    remove_issue.assert_called_once()
    issues.async_remove_entry.assert_called_once_with(wallview_entry.entry_id)
    incidents.async_remove_entry.assert_called_once_with(wallview_entry.entry_id)


@pytest.mark.parametrize(
    ("options", "logged"),
    [
        ({CONF_SHOW_DASHBOARD: True, CONF_PREVIOUS_URL: CURRENT}, f"to {CURRENT}"),
        ({CONF_SHOW_DASHBOARD: True}, "no_previous_url"),
        ({CONF_SHOW_DASHBOARD: False}, None),
    ],
)
async def test_removing_the_panel_logs_what_it_cannot_restore(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    panel_device: str,
    panel: Panel,
    caplog: pytest.LogCaptureFixture,
    options: dict[str, Any],
    logged: str | None,
) -> None:
    """Test the log names the old URL when the panel cannot be reached."""
    hass.config_entries.async_update_entry(wallview_entry, options=options)
    hass.states.async_set(
        TEXT,
        "unavailable"
        if CONF_PREVIOUS_URL in options
        else f"http://ha.example:8123/wallview?panel={panel_device}",
    )
    await hass.config_entries.async_remove(wallview_entry.entry_id)
    assert not panel.calls
    if logged is None:
        assert "Could not restore" not in caplog.text
    else:
        assert "Could not restore the Dashboard URL" in caplog.text
        assert logged in caplog.text


@pytest.mark.parametrize(
    ("unique_id", "found"),
    [
        ("aabbccddeeff-text-dashboard_url", True),
        ("aabbccddeeff-text-Dashboard URL", True),
        ("AABBCCDDEEFF/0/text/Dashboard URL", True),
        ("AA:BB:CC:DD:EE:FF/0/text_info/Dashboard URL", True),
        ("AA:BB:CC:DD:EE:FF/0/text_info/Update source URL", False),
        ("AABBCCDDEEFF/0/text/Dashboard URL fallback", False),
        ("AABBCCDDEEFF/0/text/Other", False),
    ],
)
async def test_entity_lookup(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    esphome_entry: MockConfigEntry,
    device_registry: dr.DeviceRegistry,
    entity_registry: er.EntityRegistry,
    unique_id: str,
    found: bool,
) -> None:
    """Test the text entity is found only by its Dashboard URL unique ID."""
    device = device_registry.async_get_or_create(
        config_entry_id=esphome_entry.entry_id,
        connections={(dr.CONNECTION_NETWORK_MAC, MAC)},
    )
    entity = _register_text(entity_registry, esphome_entry, unique_id, device.id)
    if found:
        assert dashboard.dashboard_url_entity(hass, wallview_entry) == (
            entity.entity_id,
            device.id,
        )
    else:
        with pytest.raises(dashboard.DashboardUrlError, match="no_dashboard_url"):
            dashboard.dashboard_url_entity(hass, wallview_entry)

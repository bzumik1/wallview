"""Update results of WallView panels: deduplication and repair issues."""

import re
from typing import Final, TypedDict

from homeassistant.config_entries import ConfigEntry
from homeassistant.core import CALLBACK_TYPE, Event, HomeAssistant, callback
from homeassistant.helpers import issue_registry as ir
from homeassistant.helpers.storage import Store
from homeassistant.util.hass_dict import HassKey

from .const import DOMAIN, ISSUE_UPDATE
from .issues import issue_id
from .pairing import entry_for_device

STORAGE_KEY: Final = f"{DOMAIN}.updates"
STORAGE_VERSION: Final = 1
SAVE_DELAY: Final = 1
RESULT_ID: Final = re.compile(r"[0-9a-f]{16}")
FIELD_LENGTH: Final = 255
RESULT_GOOD: Final = "good"
ISSUE_KEYS: Final = {
    "rolled back": "update_rolled_back",
    "failed": "update_failed",
}


class UpdateIssue(TypedDict):
    """The repair issue of a panel's last unsuccessful update."""

    translation_key: str
    version: str
    reason: str


class PanelUpdate(TypedDict):
    """The last update result the integration handled for a panel."""

    result_id: str
    issue: UpdateIssue | None


def _text(value: object) -> str:
    """Return an event field as text of bounded length."""
    return value[:FIELD_LENGTH] if isinstance(value, str) else ""


class UpdateResults:
    """Handle each update result of a panel once and keep its repair issue."""

    def __init__(self, hass: HomeAssistant) -> None:
        """Initialize the update result state."""
        self.hass = hass
        self._store: Store[dict[str, PanelUpdate]] = Store(
            hass, STORAGE_VERSION, STORAGE_KEY
        )
        self._panels: dict[str, PanelUpdate] = {}
        self._loaded: set[str] = set()

    async def async_load(self) -> None:
        """Load the last handled result of every configured panel."""
        stored = await self._store.async_load() or {}
        self._panels = {
            entry_id: panel
            for entry_id, panel in stored.items()
            if self.hass.config_entries.async_get_entry(entry_id) is not None
        }

    def _data_to_save(self) -> dict[str, PanelUpdate]:
        """Return the state to store."""
        return self._panels

    @callback
    def async_setup_entry(self, entry: ConfigEntry) -> CALLBACK_TYPE:
        """Restore a panel's update issue."""
        self._loaded.add(entry.entry_id)
        if (panel := self._panels.get(entry.entry_id)) is not None and (
            issue := panel["issue"]
        ) is not None:
            self._async_raise(entry, issue)

        @callback
        def unload() -> None:
            self._loaded.discard(entry.entry_id)
            if entry.disabled_by is not None:
                self._async_delete_issue(entry.entry_id)

        return unload

    @callback
    def async_remove_entry(self, entry_id: str) -> None:
        """Forget a removed panel."""
        self._async_delete_issue(entry_id)
        if self._panels.pop(entry_id, None) is not None:
            self._store.async_delay_save(self._data_to_save, SAVE_DELAY)

    @callback
    def async_handle_result(self, event: Event) -> None:
        """Handle an update result unless its result ID was handled before.

        The panel sends its current result again on every connection, so
        `repeat` only says whether the panel sent it before; the result ID
        alone decides whether the integration has seen it.
        """
        result_id = event.data.get("result_id")
        if not isinstance(result_id, str) or not RESULT_ID.fullmatch(result_id):
            return
        if (entry := entry_for_device(self.hass, event.data.get("device_id"))) is None:
            return
        panel = self._panels.get(entry.entry_id)
        if panel is not None and panel["result_id"] == result_id:
            return
        issue = None if panel is None else panel["issue"]
        result = event.data.get("result")
        if result == RESULT_GOOD:
            issue = None
            self._async_delete_issue(entry.entry_id)
        elif isinstance(result, str) and (key := ISSUE_KEYS.get(result)) is not None:
            issue = UpdateIssue(
                translation_key=key,
                version=_text(event.data.get("version")),
                reason=_text(event.data.get("reason")),
            )
            self._async_delete_issue(entry.entry_id)
            if entry.entry_id in self._loaded:
                self._async_raise(entry, issue)
        self._panels[entry.entry_id] = PanelUpdate(result_id=result_id, issue=issue)
        self._store.async_delay_save(self._data_to_save, SAVE_DELAY)

    @callback
    def _async_raise(self, entry: ConfigEntry, issue: UpdateIssue) -> None:
        """Create the update issue of a panel."""
        ir.async_create_issue(
            self.hass,
            DOMAIN,
            issue_id(ISSUE_UPDATE, entry.entry_id),
            is_fixable=False,
            severity=ir.IssueSeverity.WARNING,
            translation_key=issue["translation_key"],
            translation_placeholders={
                "name": entry.title,
                "version": issue["version"] or "?",
                "reason": issue["reason"] or "?",
            },
        )

    @callback
    def _async_delete_issue(self, entry_id: str) -> None:
        """Delete the update issue of a panel."""
        ir.async_delete_issue(self.hass, DOMAIN, issue_id(ISSUE_UPDATE, entry_id))


DATA_UPDATES: HassKey[UpdateResults] = HassKey(f"{DOMAIN}_updates")

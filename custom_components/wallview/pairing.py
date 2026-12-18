"""Kiosk sign-in for WallView panels."""

import asyncio
from dataclasses import dataclass
from http import HTTPStatus
import ipaddress
import logging
import secrets
import socket
import time
from typing import TypedDict, TypeIs
from urllib.parse import urlsplit

from aiohttp import web

from homeassistant.auth.const import GROUP_ID_USER
from homeassistant.auth.models import User
from homeassistant.components import onboarding
from homeassistant.config_entries import ConfigEntry, ConfigEntryState
from homeassistant.const import EVENT_SERVICE_REGISTERED
from homeassistant.core import CALLBACK_TYPE, Event, HomeAssistant, callback
from homeassistant.exceptions import HomeAssistantError
from homeassistant.helpers import device_registry as dr, issue_registry as ir
from homeassistant.helpers.http import HomeAssistantView
from homeassistant.util.hass_dict import HassKey

from .const import (
    ACTION_PAIR,
    CONF_REFRESH_TOKEN_ID,
    CONF_USER_ID,
    DOMAIN,
    ESPHOME_DOMAIN,
    ISSUE_ESPHOME_MISSING,
    PAIR_URL,
    PAIRING_LIFETIME_SECONDS,
    USER_NAME,
)

_LOGGER = logging.getLogger(__name__)
ACCOUNT_ISSUE = "kiosk_account"

PAGE = """<!doctype html>
<html>
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>WallView</title>
<style>
body {
  margin: 0;
  height: 100vh;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 24px;
  box-sizing: border-box;
  background: #0F172A;
  color: #94A3B8;
  font: 500 17px sans-serif;
  text-align: center;
}
</style>
</head>
<body>
<div id="message">Signing in…</div>
<script>
const parameters = new URLSearchParams(location.hash.slice(1));
history.replaceState(null, "", location.pathname);
const hassUrl = location.origin;
const PANEL_QUERY = /^[?]panel=[0-9a-f]{32}$/;

function under(path, prefix) {
  return path === prefix || path.startsWith(`${prefix}/`);
}

function dashboard(value) {
  const fallback = `${hassUrl}/`;
  let url;
  let decoded;
  try {
    url = new URL(value || "/", hassUrl);
    decoded = decodeURIComponent(url.pathname);
  } catch (error) {
    return fallback;
  }
  const path = url.pathname;
  if (url.origin !== hassUrl || [path, decoded].some((candidate) => under(candidate, "/api") || under(candidate, "/auth"))) {
    return fallback;
  }
  const query = under(path, "/wallview") && PANEL_QUERY.test(url.search) ? url.search : "";
  return `${hassUrl}${path}${query}`;
}

function readTokens(value) {
  const tokens = JSON.parse(value);
  const valid = typeof tokens?.access_token === "string"
    && typeof tokens.refresh_token === "string"
    && typeof tokens.token_type === "string"
    && Number.isFinite(tokens.expires_in)
    && tokens.expires_in > 0;
  return valid ? tokens : null;
}

const next = dashboard(parameters.get("next"));
try {
  const tokens = readTokens(parameters.get("tokens"));
  if (tokens) {
    localStorage.setItem("hassTokens", JSON.stringify({
      access_token: tokens.access_token,
      token_type: tokens.token_type,
      refresh_token: tokens.refresh_token,
      expires_in: tokens.expires_in,
      hassUrl,
      clientId: `${hassUrl}/`,
      expires: Date.now() + tokens.expires_in * 1000,
    }));
  }
} catch (error) {
}
location.replace(next);
</script>
</body>
</html>
"""


class TokenResponse(TypedDict):
    """Tokens handed to the kiosk start page."""

    access_token: str
    token_type: str
    refresh_token: str
    expires_in: int


@dataclass
class PendingPairing:
    """A one-time sign-in code waiting to be redeemed by a panel."""

    entry_id: str
    expires: float


def normalized_address(address: str | None) -> str:
    """Return an IP address in canonical form, IPv4-mapped IPv6 as IPv4."""
    try:
        parsed = ipaddress.ip_address(address or "")
    except ValueError:
        return ""
    if isinstance(parsed, ipaddress.IPv6Address) and parsed.ipv4_mapped is not None:
        parsed = parsed.ipv4_mapped
    return str(parsed)


def valid_client_id(client_id: object, request: web.Request) -> TypeIs[str]:
    """Return whether the client ID is this Home Assistant's own frontend origin."""
    if not isinstance(client_id, str):
        return False
    parts = urlsplit(client_id)
    return (
        parts.scheme in ("http", "https")
        and parts.path == "/"
        and not parts.query
        and not parts.fragment
        and parts.netloc.lower() == request.host.lower()
    )


@callback
def esphome_entry(hass: HomeAssistant, entry: ConfigEntry) -> ConfigEntry | None:
    """Return the ESPHome config entry of the same panel."""
    return next(
        (
            other
            for other in hass.config_entries.async_entries(ESPHOME_DOMAIN)
            if other.unique_id == entry.unique_id
        ),
        None,
    )


@callback
def action_name(hass: HomeAssistant, entry: ConfigEntry, action: str) -> str | None:
    """Return the name of one of the panel's ESPHome actions."""
    esphome = esphome_entry(hass, entry)
    if esphome is None or not (device_name := esphome.data.get("device_name")):
        return None
    return f"{device_name.replace('-', '_')}_{action}"


@callback
def entry_for_device(hass: HomeAssistant, device_id: object) -> ConfigEntry | None:
    """Return the approved WallView entry of an ESPHome device."""
    if not isinstance(device_id, str):
        return None
    device_registry = dr.async_get(hass)
    device = device_registry.async_get(device_id)
    if not isinstance(device, dr.DeviceEntry):
        return None
    for connection_type, mac in device.connections:
        if connection_type != dr.CONNECTION_NETWORK_MAC:
            continue
        entry = hass.config_entries.async_entry_for_domain_unique_id(
            DOMAIN, dr.format_mac(mac)
        )
        if entry is None or entry.disabled_by is not None:
            continue
        esphome = esphome_entry(hass, entry)
        if esphome is not None and device in dr.async_entries_for_config_entry(
            device_registry, esphome.entry_id
        ):
            return entry
    return None


def _issue_id(entry: ConfigEntry) -> str:
    """Return the repair issue ID of a panel."""
    return f"{ISSUE_ESPHOME_MISSING}_{entry.entry_id}"


@callback
def async_create_issue(hass: HomeAssistant, entry: ConfigEntry) -> None:
    """Ask the user to add the panel in ESPHome."""
    ir.async_create_issue(
        hass,
        DOMAIN,
        _issue_id(entry),
        is_fixable=False,
        severity=ir.IssueSeverity.WARNING,
        translation_key=ISSUE_ESPHOME_MISSING,
        translation_placeholders={"name": entry.title},
    )


@callback
def async_remove_issue(hass: HomeAssistant, entry: ConfigEntry) -> None:
    """Remove the repair issue of a panel."""
    ir.async_delete_issue(hass, DOMAIN, _issue_id(entry))


def _deviation(user: User, token_ids: set[str]) -> str | None:
    """Identify the first difference from a dedicated panel account."""
    checks = (
        (user.is_owner, "is_owner"),
        (user.is_admin, "is_admin"),
        (not user.local_only, "local_only"),
        (bool(user.credentials), "credentials"),
        ([group.id for group in user.groups] != [GROUP_ID_USER], "groups"),
        (user.system_generated, "system_generated"),
        (not user.is_active, "is_active"),
        (user.name != USER_NAME, "name"),
        (not user.refresh_tokens.keys() <= token_ids, "refresh_tokens"),
    )
    return next((field for differs, field in checks if differs), None)


def _unused_kiosk(user: User) -> bool:
    """Only an unchanged account without any sessions can be deleted."""
    return _deviation(user, set()) is None


@callback
def async_revoke(hass: HomeAssistant, entry: ConfigEntry) -> None:
    """Revoke only the refresh token recorded for this panel and user."""
    token_id = entry.data.get(CONF_REFRESH_TOKEN_ID)
    if (
        token_id
        and (token := hass.auth.async_get_refresh_token(token_id)) is not None
        and token.user.id == entry.data.get(CONF_USER_ID)
    ):
        hass.auth.async_remove_refresh_token(token)


async def async_remove_kiosk_credentials(
    hass: HomeAssistant, entry: ConfigEntry
) -> None:
    """Remove only a verified, unchanged kiosk user after its last sign-out."""
    if not (user_id := entry.data.get(CONF_USER_ID)):
        return
    pairings = hass.data.get(DATA_PAIRINGS)
    lock = pairings.account_lock if pairings is not None else asyncio.Lock()
    async with lock:
        async_revoke(hass, entry)
        remaining = {
            other.data[CONF_USER_ID]
            for other in hass.config_entries.async_entries(DOMAIN)
            if other.entry_id != entry.entry_id and other.data.get(CONF_USER_ID)
        }
        if user_id in remaining:
            return
        if not remaining:
            ir.async_delete_issue(hass, DOMAIN, ACCOUNT_ISSUE)
        user = await hass.auth.async_get_user(user_id)
        if user is not None and _unused_kiosk(user):
            await hass.auth.async_remove_user(user)
    if remaining and pairings is not None:
        await pairings.async_check_account()


class Pairings:
    """Create, deliver and redeem one-time sign-in codes."""

    def __init__(self, hass: HomeAssistant) -> None:
        """Initialize the pairing state."""
        self.hass = hass
        self._pending: dict[str, PendingPairing] = {}
        self.account_lock = asyncio.Lock()

    def _forget(self, entry_id: str) -> None:
        """Drop expired codes and all codes of a panel."""
        now = time.monotonic()
        self._pending = {
            secret: pending
            for secret, pending in self._pending.items()
            if pending.entry_id != entry_id and pending.expires > now
        }

    @callback
    def async_setup_entry(self, entry: ConfigEntry) -> CALLBACK_TYPE:
        """Send the first sign-in code once the panel is available in ESPHome."""
        stop = None
        if CONF_REFRESH_TOKEN_ID not in entry.data:
            if esphome_entry(self.hass, entry) is None:
                async_create_issue(self.hass, entry)
            stop = self.async_send_when_available(entry)

        @callback
        def unload() -> None:
            if stop is not None:
                stop()
            self._forget(entry.entry_id)
            async_remove_issue(self.hass, entry)

        return unload

    async def async_send(self, entry: ConfigEntry) -> None:
        """Create a sign-in code and send it to the panel."""
        if entry.disabled_by is not None or entry.state is not ConfigEntryState.LOADED:
            return
        if not onboarding.async_is_onboarded(self.hass):
            raise HomeAssistantError(
                translation_domain=DOMAIN, translation_key="not_onboarded"
            )
        if (name := action_name(self.hass, entry, ACTION_PAIR)) is None:
            raise HomeAssistantError(
                translation_domain=DOMAIN,
                translation_key=ISSUE_ESPHOME_MISSING,
                translation_placeholders={"name": entry.title},
            )
        self._forget(entry.entry_id)
        secret = secrets.token_urlsafe(32)
        self._pending[secret] = PendingPairing(
            entry.entry_id, time.monotonic() + PAIRING_LIFETIME_SECONDS
        )
        try:
            await self.hass.services.async_call(
                ESPHOME_DOMAIN, name, {"secret": secret}, blocking=True
            )
        except (Exception, asyncio.CancelledError):
            self._pending.pop(secret, None)
            raise
        if self.pending_entry(secret) is entry:
            async_remove_issue(self.hass, entry)

    async def _async_try_send(self, entry: ConfigEntry) -> None:
        """Send a sign-in code and log instead of raising."""
        try:
            await self.async_send(entry)
        except HomeAssistantError as error:
            _LOGGER.warning("Could not send the sign-in to %s: %s", entry.title, error)

    @callback
    def async_send_when_available(self, entry: ConfigEntry) -> CALLBACK_TYPE:
        """Send a sign-in code as soon as the panel's pairing action exists."""
        if (
            name := action_name(self.hass, entry, ACTION_PAIR)
        ) is not None and self.hass.services.has_service(ESPHOME_DOMAIN, name):
            entry.async_create_background_task(
                self.hass,
                self._async_try_send(entry),
                f"{DOMAIN} pairing",
                eager_start=False,
            )
            return lambda: None

        unsubscribe: CALLBACK_TYPE | None = None

        @callback
        def registered(event: Event) -> None:
            if event.data.get("domain") != ESPHOME_DOMAIN or event.data.get(
                "service"
            ) != action_name(self.hass, entry, ACTION_PAIR):
                return
            stop()
            entry.async_create_background_task(
                self.hass,
                self._async_try_send(entry),
                f"{DOMAIN} pairing",
                eager_start=False,
            )

        @callback
        def stop() -> None:
            nonlocal unsubscribe
            if unsubscribe is not None:
                unsubscribe()
                unsubscribe = None

        unsubscribe = self.hass.bus.async_listen(EVENT_SERVICE_REGISTERED, registered)
        return stop

    async def async_handle_sign_in_request(self, event: Event) -> None:
        """Answer a panel's sign-in request with a new code."""
        if (
            entry := entry_for_device(self.hass, event.data.get("device_id"))
        ) is not None:
            await self._async_try_send(entry)

    def pending_entry(self, secret: object) -> ConfigEntry | None:
        """Return the entry a valid code belongs to."""
        if (
            not isinstance(secret, str)
            or (pending := self._pending.get(secret)) is None
        ):
            return None
        entry = self.hass.config_entries.async_get_entry(pending.entry_id)
        if (
            pending.expires <= time.monotonic()
            or entry is None
            or entry.disabled_by is not None
            or entry.state is not ConfigEntryState.LOADED
        ):
            self._pending.pop(secret, None)
            return None
        return entry

    async def async_panel_addresses(self, entry: ConfigEntry) -> set[str]:
        """Return the IP addresses of the panel as known to ESPHome."""
        esphome = esphome_entry(self.hass, entry)
        if esphome is None or not (host := esphome.data.get("host")):
            return set()
        if address := normalized_address(host):
            return {address}
        try:
            results = await self.hass.async_add_executor_job(
                socket.getaddrinfo, host, None
            )
        except OSError:
            return set()
        return {normalized_address(str(result[4][0])) for result in results} - {""}

    def _user_ids(self) -> set[str]:
        """Return all recorded kiosk identities, including disabled panels."""
        return {
            user_id
            for entry in self.hass.config_entries.async_entries(DOMAIN)
            if (user_id := entry.data.get(CONF_USER_ID))
        }

    def _replace_stale_ids(self, ids: set[str], user: User) -> None:
        """Repoint deleted identities without attributing their tokens to another user."""
        stale = ids - {user.id}
        for entry in self.hass.config_entries.async_entries(DOMAIN):
            if entry.data.get(CONF_USER_ID) in stale:
                data = {**entry.data, CONF_USER_ID: user.id}
                data.pop(CONF_REFRESH_TOKEN_ID, None)
                self.hass.config_entries.async_update_entry(entry, data=data)

    def _live_accounts(self, ids: set[str], users: list[User]) -> list[User]:
        """Resolve the recorded accounts and reconcile only an unambiguous match."""
        live = [user for user in users if user.id in ids]
        if len(live) == 1:
            self._replace_stale_ids(ids, live[0])
        return live

    def _check_account(self, user: User | None, new_token: str | None = None) -> bool:
        """Pause sign-in and request a review if the account has changed."""
        entries = self.hass.config_entries.async_entries(DOMAIN, include_ignore=False)
        ids = self._user_ids()
        known = {
            token_id
            for entry in entries
            if user is not None
            and entry.data.get(CONF_USER_ID) == user.id
            and (token_id := entry.data.get(CONF_REFRESH_TOKEN_ID))
        }
        if new_token:
            known.add(new_token)
        reason = "user_id"
        if user is not None:
            ids.add(user.id)
            if len(ids) == 1:
                reason = _deviation(user, known) or ""
                if new_token is not None and new_token not in user.refresh_tokens:
                    reason = "refresh_tokens"
            if (
                user.is_admin
                or user.is_owner
                or not user.local_only
                or user.credentials
                or any(group.id != GROUP_ID_USER for group in user.groups)
            ):
                for entry in entries:
                    if entry.data.get(CONF_USER_ID) == user.id:
                        async_revoke(self.hass, entry)
        if not reason:
            ir.async_delete_issue(self.hass, DOMAIN, ACCOUNT_ISSUE)
            return True
        for entry in entries:
            if len(ids) == 1 and CONF_USER_ID not in entry.data:
                self.hass.config_entries.async_update_entry(
                    entry, data={**entry.data, CONF_USER_ID: next(iter(ids))}
                )
        ir.async_create_issue(
            self.hass,
            DOMAIN,
            ACCOUNT_ISSUE,
            is_fixable=False,
            severity=ir.IssueSeverity.WARNING,
            translation_key=ACCOUNT_ISSUE,
            translation_placeholders={"property": reason},
        )
        return False

    async def async_check_account(self, event: Event | None = None) -> None:
        """Check the shared account at startup and when its administrator changes it."""
        async with self.account_lock:
            ids = self._user_ids()
            if not ids or (event is not None and event.data.get("user_id") not in ids):
                return
            live = self._live_accounts(ids, await self.hass.auth.async_get_users())
            if not live:
                self._check_account(None)
            for user in live:
                self._check_account(user)

    async def async_issue_tokens(
        self, secret: str, client_id: str, remote_ip: str | None
    ) -> TokenResponse | None:
        """Serialize sign-ins and recheck the code after each wait."""
        async with self.account_lock:
            if (entry := self.pending_entry(secret)) is None:
                return None
            ids = self._user_ids()
            users = await self.hass.auth.async_get_users() if ids else []
            if self.pending_entry(secret) is not entry:
                return None
            live = self._live_accounts(ids, users)
            created = not live
            if live:
                user = live[0]
            else:
                if any(other.name == USER_NAME for other in users):
                    self._check_account(None)
                    del self._pending[secret]
                    return None
                user = await self.hass.auth.async_create_user(
                    USER_NAME, group_ids=[GROUP_ID_USER], local_only=True
                )
                if self.pending_entry(secret) is not entry:
                    if _unused_kiosk(user):
                        await self.hass.auth.async_remove_user(user)
                    return None
                self._replace_stale_ids(ids, user)
            if not self._check_account(user):
                del self._pending[secret]
                return None

            refresh_token = await self.hass.auth.async_create_refresh_token(
                user, client_id=client_id, client_name=entry.title
            )
            if self.pending_entry(secret) is not entry or not self._check_account(
                user, refresh_token.id
            ):
                self.hass.auth.async_remove_refresh_token(refresh_token)
                self._pending.pop(secret, None)
                if created and _unused_kiosk(user):
                    await self.hass.auth.async_remove_user(user)
                return None
            del self._pending[secret]
            async_revoke(self.hass, entry)
            access_token = self.hass.auth.async_create_access_token(
                refresh_token, remote_ip
            )
            self.hass.config_entries.async_update_entry(
                entry,
                data={
                    **entry.data,
                    CONF_USER_ID: user.id,
                    CONF_REFRESH_TOKEN_ID: refresh_token.id,
                },
            )
            return TokenResponse(
                access_token=access_token,
                token_type="Bearer",
                refresh_token=refresh_token.token,
                expires_in=int(refresh_token.access_token_expiration.total_seconds()),
            )


DATA_PAIRINGS: HassKey[Pairings] = HassKey(DOMAIN)


class PairView(HomeAssistantView):
    """Endpoint where a panel redeems its sign-in code."""

    url = PAIR_URL
    name = "api:wallview:pair"
    requires_auth = False

    def __init__(self, pairings: Pairings) -> None:
        """Initialize the view."""
        self.pairings = pairings

    async def get(self, request: web.Request) -> web.Response:
        """Serve the page that stores the tokens in the frontend."""
        return web.Response(
            text=PAGE, content_type="text/html", headers={"Cache-Control": "no-store"}
        )

    async def post(self, request: web.Request) -> web.Response:
        """Exchange a sign-in code from the panel's own address for tokens."""
        try:
            data = await request.json()
        except ValueError:
            return self.json_message("Invalid request", HTTPStatus.BAD_REQUEST)
        if not isinstance(data, dict):
            return self.json_message("Invalid request", HTTPStatus.BAD_REQUEST)
        client_id = data.get("client_id")
        if not valid_client_id(client_id, request):
            return self.json_message("Invalid client", HTTPStatus.BAD_REQUEST)
        secret = data.get("secret")
        entry = self.pairings.pending_entry(secret)
        if entry is None or not isinstance(secret, str):
            return self.json_message(
                "The sign-in code is invalid or expired", HTTPStatus.FORBIDDEN
            )
        remote = normalized_address(request.remote)
        if not remote or remote not in await self.pairings.async_panel_addresses(entry):
            _LOGGER.warning(
                "Sign-in code for %s used from %s, which is not the panel",
                entry.title,
                remote,
            )
            return self.json_message(
                "The sign-in code is invalid or expired", HTTPStatus.FORBIDDEN
            )
        tokens = await self.pairings.async_issue_tokens(
            secret, client_id, request.remote
        )
        if tokens is None:
            return self.json_message(
                "The sign-in code is invalid or expired", HTTPStatus.FORBIDDEN
            )
        _LOGGER.info("Signed in %s", entry.title)
        return self.json(tokens)

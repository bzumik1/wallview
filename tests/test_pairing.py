"""Test delivering and redeeming kiosk sign-in codes."""

import asyncio
from collections.abc import Awaitable, Callable
from http import HTTPStatus
import socket
from typing import Any
from unittest.mock import patch

from aiohttp.test_utils import TestClient
from custom_components.wallview.const import (
    CONF_REFRESH_TOKEN_ID,
    CONF_USER_ID,
    DOMAIN,
    EVENT_SIGN_IN_REQUESTED,
    PAIR_URL,
)
from custom_components.wallview.pairing import DATA_PAIRINGS, normalized_address
import pytest
from pytest_homeassistant_custom_component.common import (
    MockConfigEntry,
    async_mock_service,
)

from homeassistant.auth.const import GROUP_ID_ADMIN, GROUP_ID_USER
from homeassistant.auth.models import Credentials
from homeassistant.config_entries import ConfigEntryDisabler
from homeassistant.core import HomeAssistant, ServiceCall
from homeassistant.exceptions import HomeAssistantError
from homeassistant.helpers import device_registry as dr, issue_registry as ir
from homeassistant.setup import async_setup_component

from .conftest import MAC, PAIR_ACTION, TITLE

type ClientFactory = Callable[[], Awaitable[TestClient]]


async def _setup(hass: HomeAssistant, entry: MockConfigEntry) -> None:
    """Set up the WallView entry."""
    assert await hass.config_entries.async_setup(entry.entry_id)
    await hass.async_block_till_done(wait_background_tasks=True)


async def _redeem(client: TestClient, secret: str) -> Any:
    """Redeem a sign-in code as the panel's start page does."""
    return await client.post(
        PAIR_URL, json={"secret": secret, "client_id": str(client.make_url("/"))}
    )


@pytest.fixture
def pair_calls(hass: HomeAssistant) -> list[ServiceCall]:
    """Register the panel's ESPHome pairing action."""
    return async_mock_service(hass, "esphome", PAIR_ACTION)


@pytest.mark.usefixtures("esphome_entry")
async def test_first_code_sent_when_action_appears(
    hass: HomeAssistant, wallview_entry: MockConfigEntry
) -> None:
    """Test the first code is sent once ESPHome registers the pairing action."""
    await _setup(hass, wallview_entry)
    hass.services.async_register("esphome", "unrelated", lambda call: None)
    await hass.async_block_till_done()
    calls = async_mock_service(hass, "esphome", PAIR_ACTION)
    await hass.async_block_till_done()

    assert len(calls) == 1
    assert len(calls[0].data["secret"]) >= 32


@pytest.mark.usefixtures("esphome_entry")
async def test_redeem_code(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    pair_calls: list[ServiceCall],
    hass_client_no_auth: ClientFactory,
) -> None:
    """Test the panel exchanges its code for tokens of the kiosk user."""
    await _setup(hass, wallview_entry)
    assert len(pair_calls) == 1
    secret = pair_calls[0].data["secret"]
    client = await hass_client_no_auth()

    response = await _redeem(client, secret)
    assert response.status == HTTPStatus.OK
    tokens = await response.json()
    assert tokens["token_type"] == "Bearer"
    assert tokens["expires_in"] > 0

    refresh_token = hass.auth.async_get_refresh_token(
        wallview_entry.data[CONF_REFRESH_TOKEN_ID]
    )
    assert refresh_token is not None
    assert refresh_token.token == tokens["refresh_token"]
    assert refresh_token.client_name == TITLE
    assert refresh_token.expire_at is not None
    user = refresh_token.user
    assert user.id == wallview_entry.data[CONF_USER_ID]
    assert user.name == "WallView"
    assert user.local_only
    assert not user.is_admin

    response = await _redeem(client, secret)
    assert response.status == HTTPStatus.FORBIDDEN


@pytest.mark.usefixtures("esphome_entry")
async def test_pairing_again_replaces_token(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    pair_calls: list[ServiceCall],
    hass_client_no_auth: ClientFactory,
) -> None:
    """Test a second sign-in revokes the first token and reuses the user."""
    await _setup(hass, wallview_entry)
    client = await hass_client_no_auth()
    assert (await _redeem(client, pair_calls[0].data["secret"])).status == HTTPStatus.OK
    first_token_id = wallview_entry.data[CONF_REFRESH_TOKEN_ID]
    user_id = wallview_entry.data[CONF_USER_ID]

    await hass.data[DATA_PAIRINGS].async_send(wallview_entry)
    assert (await _redeem(client, pair_calls[1].data["secret"])).status == HTTPStatus.OK

    assert hass.auth.async_get_refresh_token(first_token_id) is None
    assert wallview_entry.data[CONF_REFRESH_TOKEN_ID] != first_token_id
    assert wallview_entry.data[CONF_USER_ID] == user_id


@pytest.mark.usefixtures("esphome_entry")
async def test_new_code_invalidates_old_code(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    pair_calls: list[ServiceCall],
    hass_client_no_auth: ClientFactory,
) -> None:
    """Test only the newest code of a panel can be redeemed."""
    await _setup(hass, wallview_entry)
    await hass.data[DATA_PAIRINGS].async_send(wallview_entry)
    client = await hass_client_no_auth()

    response = await _redeem(client, pair_calls[0].data["secret"])
    assert response.status == HTTPStatus.FORBIDDEN
    response = await _redeem(client, pair_calls[1].data["secret"])
    assert response.status == HTTPStatus.OK


async def test_code_rejected_from_other_address(
    hass: HomeAssistant,
    esphome_entry: MockConfigEntry,
    wallview_entry: MockConfigEntry,
    pair_calls: list[ServiceCall],
    hass_client_no_auth: ClientFactory,
) -> None:
    """Test a code is only accepted from the panel and stays valid otherwise."""
    hass.config_entries.async_update_entry(
        esphome_entry, data={**esphome_entry.data, "host": "192.0.2.1"}
    )
    await _setup(hass, wallview_entry)
    secret = pair_calls[0].data["secret"]
    client = await hass_client_no_auth()

    response = await _redeem(client, secret)
    assert response.status == HTTPStatus.FORBIDDEN
    assert CONF_REFRESH_TOKEN_ID not in wallview_entry.data
    assert hass.data[DATA_PAIRINGS].pending_entry(secret) is wallview_entry


async def test_code_rejected_after_esphome_removed(
    hass: HomeAssistant,
    esphome_entry: MockConfigEntry,
    wallview_entry: MockConfigEntry,
    pair_calls: list[ServiceCall],
    hass_client_no_auth: ClientFactory,
) -> None:
    """Test a code cannot be redeemed when the panel's address is unknown."""
    await _setup(hass, wallview_entry)
    secret = pair_calls[0].data["secret"]
    hass.config_entries.async_update_entry(esphome_entry, data={})
    client = await hass_client_no_auth()
    assert (await _redeem(client, secret)).status == HTTPStatus.FORBIDDEN


@pytest.mark.usefixtures("esphome_entry")
async def test_expired_code(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    pair_calls: list[ServiceCall],
    hass_client_no_auth: ClientFactory,
) -> None:
    """Test an expired code is rejected."""
    await _setup(hass, wallview_entry)
    client = await hass_client_no_auth()
    with patch("custom_components.wallview.pairing.time.monotonic", return_value=1e12):
        response = await _redeem(client, pair_calls[0].data["secret"])
    assert response.status == HTTPStatus.FORBIDDEN


@pytest.mark.usefixtures("esphome_entry")
async def test_code_redeemed_concurrently(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    pair_calls: list[ServiceCall],
    hass_client_no_auth: ClientFactory,
) -> None:
    """Test a code consumed while its request was checked is rejected."""
    await _setup(hass, wallview_entry)
    client = await hass_client_no_auth()
    pairings = hass.data[DATA_PAIRINGS]
    resolve = pairings.async_panel_addresses
    barrier = asyncio.Barrier(2)

    async def together(entry: MockConfigEntry) -> set[str]:
        await barrier.wait()
        return await resolve(entry)

    secret = pair_calls[0].data["secret"]
    with patch.object(pairings, "async_panel_addresses", side_effect=together):
        responses = await asyncio.gather(
            _redeem(client, secret), _redeem(client, secret)
        )
    assert sorted(response.status for response in responses) == [
        HTTPStatus.OK,
        HTTPStatus.FORBIDDEN,
    ]


@pytest.mark.usefixtures("esphome_entry")
@pytest.mark.parametrize(
    ("body", "status"),
    [
        ("not json", HTTPStatus.BAD_REQUEST),
        ("[]", HTTPStatus.BAD_REQUEST),
        ('{"secret": "x"}', HTTPStatus.BAD_REQUEST),
        (
            '{"secret": "x", "client_id": "https://other.example/"}',
            HTTPStatus.BAD_REQUEST,
        ),
        ('{"secret": 1, "client_id": "CLIENT"}', HTTPStatus.FORBIDDEN),
        ('{"secret": "unknown", "client_id": "CLIENT"}', HTTPStatus.FORBIDDEN),
    ],
)
async def test_invalid_requests(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    hass_client_no_auth: ClientFactory,
    body: str,
    status: HTTPStatus,
) -> None:
    """Test malformed or unknown requests are rejected."""
    await _setup(hass, wallview_entry)
    client = await hass_client_no_auth()
    response = await client.post(
        PAIR_URL,
        data=body.replace("CLIENT", str(client.make_url("/"))),
        headers={"Content-Type": "application/json"},
    )
    assert response.status == status


@pytest.mark.usefixtures("esphome_entry")
async def test_token_page(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    hass_client_no_auth: ClientFactory,
) -> None:
    """Test the page that stores the tokens in the frontend."""
    await _setup(hass, wallview_entry)
    client = await hass_client_no_auth()
    response = await client.get(PAIR_URL)
    assert response.status == HTTPStatus.OK
    assert response.headers["Cache-Control"] == "no-store"
    page = await response.text()
    assert "hassTokens" in page
    assert "Restart the kiosk" not in page


@pytest.mark.usefixtures("esphome_entry")
async def test_sign_in_requested_event(
    hass: HomeAssistant,
    esphome_entry: MockConfigEntry,
    wallview_entry: MockConfigEntry,
    pair_calls: list[ServiceCall],
    device_registry: dr.DeviceRegistry,
) -> None:
    """Test a sign-in request from the panel's ESPHome device sends a new code."""
    await _setup(hass, wallview_entry)
    panel = device_registry.async_get_or_create(
        config_entry_id=esphome_entry.entry_id,
        connections={(dr.CONNECTION_NETWORK_MAC, MAC)},
        identifiers={("esphome", "panel")},
    )
    other_entry = MockConfigEntry(domain="other")
    other_entry.add_to_hass(hass)
    other = device_registry.async_get_or_create(
        config_entry_id=other_entry.entry_id,
        connections={(dr.CONNECTION_NETWORK_MAC, MAC)},
    )
    stranger = device_registry.async_get_or_create(
        config_entry_id=other_entry.entry_id,
        connections={(dr.CONNECTION_NETWORK_MAC, "02:00:00:00:00:99")},
        identifiers={("other", "stranger")},
    )
    no_mac = device_registry.async_get_or_create(
        config_entry_id=other_entry.entry_id,
        connections={(dr.CONNECTION_UPNP, "uuid")},
        identifiers={("other", "no_mac")},
    )

    for device_id in (other.id, stranger.id, no_mac.id, "unknown", None, 1):
        hass.bus.async_fire(EVENT_SIGN_IN_REQUESTED, {"device_id": device_id})
        await hass.async_block_till_done()
    assert len(pair_calls) == 1

    hass.bus.async_fire(EVENT_SIGN_IN_REQUESTED, {"device_id": panel.id})
    await hass.async_block_till_done()
    assert len(pair_calls) == 2


@pytest.mark.usefixtures("esphome_entry")
async def test_sign_in_request_for_disabled_entry(
    hass: HomeAssistant,
    esphome_entry: MockConfigEntry,
    pair_calls: list[ServiceCall],
    device_registry: dr.DeviceRegistry,
) -> None:
    """Test a panel whose sign-in is disabled gets no code."""
    entry = MockConfigEntry(
        domain="wallview",
        unique_id=MAC,
        version=2,
        disabled_by=ConfigEntryDisabler.USER,
    )
    entry.add_to_hass(hass)
    assert await async_setup_component(hass, "wallview", {})
    panel = device_registry.async_get_or_create(
        config_entry_id=esphome_entry.entry_id,
        connections={(dr.CONNECTION_NETWORK_MAC, MAC)},
    )
    hass.bus.async_fire(EVENT_SIGN_IN_REQUESTED, {"device_id": panel.id})
    await hass.async_block_till_done()
    assert pair_calls == []


@pytest.mark.usefixtures("esphome_entry")
async def test_not_onboarded(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    pair_calls: list[ServiceCall],
    caplog: pytest.LogCaptureFixture,
) -> None:
    """Test no code is sent before onboarding is finished."""
    with patch(
        "custom_components.wallview.pairing.onboarding.async_is_onboarded",
        return_value=False,
    ):
        await _setup(hass, wallview_entry)
    assert pair_calls == []
    assert "Could not send the sign-in" in caplog.text


async def test_send_without_esphome(
    hass: HomeAssistant, wallview_entry: MockConfigEntry
) -> None:
    """Test sending fails with a translated error without the ESPHome entry."""
    await _setup(hass, wallview_entry)
    with pytest.raises(HomeAssistantError) as error:
        await hass.data[DATA_PAIRINGS].async_send(wallview_entry)
    assert error.value.translation_key == "esphome_missing"
    assert error.value.translation_placeholders == {"name": TITLE}


@pytest.mark.usefixtures("esphome_entry")
async def test_pairing_action_fails(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    caplog: pytest.LogCaptureFixture,
) -> None:
    """Test a failing pairing action leaves no valid code behind."""

    secrets: list[str] = []

    def fail(call: ServiceCall) -> None:
        secrets.append(call.data["secret"])
        raise HomeAssistantError("panel offline")

    hass.services.async_register("esphome", PAIR_ACTION, fail)
    await _setup(hass, wallview_entry)
    assert "panel offline" in caplog.text
    assert len(secrets) == 1
    assert hass.data[DATA_PAIRINGS].pending_entry(secrets[0]) is None


async def test_panel_address_from_hostname(
    hass: HomeAssistant,
    esphome_entry: MockConfigEntry,
    wallview_entry: MockConfigEntry,
) -> None:
    """Test a host name in the ESPHome entry is resolved."""
    hass.config_entries.async_update_entry(
        esphome_entry, data={**esphome_entry.data, "host": "panel.local"}
    )
    await _setup(hass, wallview_entry)
    pairings = hass.data[DATA_PAIRINGS]
    result = [(socket.AF_INET, socket.SOCK_STREAM, 6, "", ("192.0.2.5", 0))]
    with patch(
        "custom_components.wallview.pairing.socket.getaddrinfo", return_value=result
    ):
        assert await pairings.async_panel_addresses(wallview_entry) == {"192.0.2.5"}
    with patch(
        "custom_components.wallview.pairing.socket.getaddrinfo", side_effect=OSError
    ):
        assert await pairings.async_panel_addresses(wallview_entry) == set()


@pytest.mark.parametrize(
    ("address", "expected"),
    [
        ("192.0.2.1", "192.0.2.1"),
        ("::ffff:192.0.2.1", "192.0.2.1"),
        ("2001:db8::1", "2001:db8::1"),
        ("panel.local", ""),
        (None, ""),
    ],
)
def test_normalized_address(address: str | None, expected: str) -> None:
    """Test IP addresses are normalized."""
    assert normalized_address(address) == expected


@pytest.mark.parametrize("paired", [False, True])
async def test_unloaded_session(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    pair_calls: list[ServiceCall],
    panel_device: dr.DeviceEntry,
    hass_client_no_auth: ClientFactory,
    paired: bool,
) -> None:
    """Only a live panel session can send and accept codes."""
    await _setup(hass, wallview_entry)
    client = await hass_client_no_auth()
    if paired:
        assert (
            await _redeem(client, pair_calls[0].data["secret"])
        ).status == HTTPStatus.OK
        hass.bus.async_fire(EVENT_SIGN_IN_REQUESTED, {"device_id": panel_device.id})
        await hass.async_block_till_done()
    secret = pair_calls[-1].data["secret"]
    await hass.config_entries.async_unload(wallview_entry.entry_id)
    hass.bus.async_fire(EVENT_SIGN_IN_REQUESTED, {"device_id": panel_device.id})
    await hass.async_block_till_done()
    assert len(pair_calls) == 1 + paired
    await _setup(hass, wallview_entry)
    assert (await _redeem(client, secret)).status == HTTPStatus.FORBIDDEN
    hass.bus.async_fire(EVENT_SIGN_IN_REQUESTED, {"device_id": panel_device.id})
    await hass.async_block_till_done()
    assert (
        await _redeem(client, pair_calls[-1].data["secret"])
    ).status == HTTPStatus.OK


@pytest.mark.usefixtures("esphome_entry")
@pytest.mark.parametrize("stage", ["address", "user", "lookup", "users", "token"])
async def test_session_ends_during_sign_in(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    pair_calls: list[ServiceCall],
    hass_client_no_auth: ClientFactory,
    stage: str,
) -> None:
    """Disabling a panel stops pending work at every sign-in boundary."""
    await _setup(hass, wallview_entry)
    client = await hass_client_no_auth()
    auth = hass.auth
    if stage == "users":
        hass.config_entries.async_update_entry(
            wallview_entry, data={CONF_USER_ID: "missing"}
        )
    if stage == "lookup":
        assert (
            await _redeem(client, pair_calls[0].data["secret"])
        ).status == HTTPStatus.OK
        await hass.data[DATA_PAIRINGS].async_send(wallview_entry)
    before = wallview_entry.data
    users = await auth.async_get_users()
    owner, method = {
        "address": (hass.data[DATA_PAIRINGS], "async_panel_addresses"),
        "user": (auth, "async_create_user"),
        "lookup": (auth, "async_get_users"),
        "users": (auth, "async_get_users"),
        "token": (auth, "async_create_refresh_token"),
    }[stage]
    original = getattr(owner, method)
    result = None

    async def disable(*args: Any, **kwargs: Any) -> Any:
        nonlocal result
        result = await original(*args, **kwargs)
        await hass.config_entries.async_set_disabled_by(
            wallview_entry.entry_id, ConfigEntryDisabler.USER
        )
        return result

    with patch.object(owner, method, side_effect=disable):
        response = await _redeem(client, pair_calls[-1].data["secret"])
    assert response.status == HTTPStatus.FORBIDDEN
    assert wallview_entry.data == before
    assert await auth.async_get_users() == users
    if stage == "token":
        assert auth.async_get_refresh_token(result.id) is None


@pytest.mark.usefixtures("esphome_entry")
async def test_code_expires_during_lookup(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    pair_calls: list[ServiceCall],
    hass_client_no_auth: ClientFactory,
) -> None:
    """The code must still be valid when the address lookup finishes."""
    await _setup(hass, wallview_entry)
    client = await hass_client_no_auth()
    pairings = hass.data[DATA_PAIRINGS]
    resolve = pairings.async_panel_addresses
    with patch("custom_components.wallview.pairing.time") as clock:
        clock.monotonic.return_value = 0

        async def expire(entry: MockConfigEntry) -> set[str]:
            clock.monotonic.return_value = 1e12
            return await resolve(entry)

        with patch.object(pairings, "async_panel_addresses", side_effect=expire):
            response = await _redeem(client, pair_calls[0].data["secret"])
    assert response.status == HTTPStatus.FORBIDDEN


@pytest.mark.usefixtures("esphome_entry")
@pytest.mark.parametrize(
    "change",
    [
        "admin",
        "owner",
        "groups",
        "remote",
        "inactive",
        "renamed",
        "login",
        "token",
        "remove",
        "missing",
        "claimed",
    ],
)
async def test_kiosk_account_changes(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    pair_calls: list[ServiceCall],
    hass_client_no_auth: ClientFactory,
    issue_registry: ir.IssueRegistry,
    change: str,
) -> None:
    """A changed kiosk account needs attention before another sign-in."""
    await _setup(hass, wallview_entry)
    client = await hass_client_no_auth()
    assert (await _redeem(client, pair_calls[0].data["secret"])).status == HTTPStatus.OK
    user_id = wallview_entry.data[CONF_USER_ID]
    token_id = wallview_entry.data[CONF_REFRESH_TOKEN_ID]
    user = await hass.auth.async_get_user(user_id)
    other = None
    if change in {"missing", "claimed"}:
        await hass.auth.async_remove_user(user)
        if change == "claimed":
            await hass.auth.async_create_user(
                "WallView", group_ids=[GROUP_ID_USER], local_only=True
            )
    elif change == "owner":
        user.is_owner = True
    elif change == "login":
        user.credentials.append(
            Credentials(auth_provider_type="test", auth_provider_id=None, data={})
        )
    elif change in {"token", "remove"}:
        other = await hass.auth.async_create_refresh_token(
            user, client_id=str(client.make_url("/"))
        )
    else:
        changes = {
            "admin": {"group_ids": [GROUP_ID_ADMIN]},
            "groups": {"group_ids": []},
            "remote": {"local_only": False},
            "inactive": {"is_active": False},
            "renamed": {"name": "Other"},
        }
        await hass.auth.async_update_user(user, **changes[change])
    await hass.async_block_till_done()
    if change == "remove":
        await hass.config_entries.async_remove(wallview_entry.entry_id)
        assert hass.auth.async_get_refresh_token(token_id) is None
        assert hass.auth.async_get_refresh_token(other.id) is other
        assert await hass.auth.async_get_user(user_id) is user
        return
    if change == "admin":
        assert hass.auth.async_get_refresh_token(token_id) is None
    users = await hass.auth.async_get_users()
    await hass.data[DATA_PAIRINGS].async_send(wallview_entry)
    response = await _redeem(client, pair_calls[-1].data["secret"])
    if change == "missing":
        assert response.status == HTTPStatus.OK
        assert wallview_entry.data[CONF_USER_ID] != user_id
        assert issue_registry.async_get_issue(DOMAIN, "kiosk_account") is None
        return
    assert response.status == HTTPStatus.FORBIDDEN
    assert await hass.auth.async_get_users() == users
    if change in {"renamed", "token", "groups"}:
        assert hass.auth.async_get_refresh_token(token_id) is not None
    elif change != "inactive":
        assert hass.auth.async_get_refresh_token(token_id) is None
    assert issue_registry.async_get_issue(DOMAIN, "kiosk_account") is not None
    await hass.config_entries.async_remove(wallview_entry.entry_id)
    assert issue_registry.async_get_issue(DOMAIN, "kiosk_account") is None
    if change != "claimed":
        assert await hass.auth.async_get_user(user_id) is user
    if other is not None:
        assert hass.auth.async_get_refresh_token(other.id) is other


@pytest.mark.usefixtures("esphome_entry")
async def test_shared_kiosk_account(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    pair_calls: list[ServiceCall],
    hass_client_no_auth: ClientFactory,
    issue_registry: ir.IssueRegistry,
) -> None:
    """Other panels share the account and respect account deactivation."""
    await _setup(hass, wallview_entry)
    client = await hass_client_no_auth()
    user = await hass.auth.async_create_user(
        "WallView", group_ids=[GROUP_ID_USER], local_only=True
    )
    other_token = await hass.auth.async_create_refresh_token(
        user, client_id=str(client.make_url("/"))
    )
    other = MockConfigEntry(
        domain=DOMAIN,
        version=2,
        data={CONF_USER_ID: user.id, CONF_REFRESH_TOKEN_ID: other_token.id},
    )
    other.add_to_hass(hass)
    await hass.auth.async_update_user(user, is_active=False)
    assert (
        await _redeem(client, pair_calls[0].data["secret"])
    ).status == HTTPStatus.FORBIDDEN
    assert issue_registry.async_get_issue(DOMAIN, "kiosk_account") is not None
    await hass.config_entries.async_remove(other.entry_id)
    assert issue_registry.async_get_issue(DOMAIN, "kiosk_account") is not None
    assert wallview_entry.data[CONF_USER_ID] == user.id
    await hass.auth.async_update_user(user, is_active=True)
    await hass.data[DATA_PAIRINGS].async_send(wallview_entry)
    assert (
        await _redeem(client, pair_calls[-1].data["secret"])
    ).status == HTTPStatus.OK
    assert wallview_entry.data[CONF_USER_ID] == user.id
    assert issue_registry.async_get_issue(DOMAIN, "kiosk_account") is None


@pytest.mark.usefixtures("esphome_entry")
async def test_account_removed_during_sign_in(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    pair_calls: list[ServiceCall],
    hass_client_no_auth: ClientFactory,
    issue_registry: ir.IssueRegistry,
) -> None:
    """A sign-in needs a live session on the dedicated account to finish."""
    await _setup(hass, wallview_entry)
    client = await hass_client_no_auth()
    assert (await _redeem(client, pair_calls[0].data["secret"])).status == HTTPStatus.OK
    await hass.data[DATA_PAIRINGS].async_send(wallview_entry)
    create = hass.auth.async_create_refresh_token

    async def remove(*args: Any, **kwargs: Any) -> Any:
        token = await create(*args, **kwargs)
        await hass.auth.async_remove_user(token.user)
        return token

    with patch.object(hass.auth, "async_create_refresh_token", side_effect=remove):
        response = await _redeem(client, pair_calls[-1].data["secret"])
    assert response.status == HTTPStatus.FORBIDDEN
    assert issue_registry.async_get_issue(DOMAIN, "kiosk_account") is not None


@pytest.mark.usefixtures("esphome_entry")
async def test_account_changed_before_first_sign_in(
    hass: HomeAssistant,
    wallview_entry: MockConfigEntry,
    pair_calls: list[ServiceCall],
    hass_client_no_auth: ClientFactory,
    issue_registry: ir.IssueRegistry,
) -> None:
    """A first sign-in interrupted by deactivation keeps the account identity."""
    await _setup(hass, wallview_entry)
    client = await hass_client_no_auth()
    create = hass.auth.async_create_user

    async def deactivate(*args: Any, **kwargs: Any) -> Any:
        user = await create(*args, **kwargs)
        await hass.auth.async_update_user(user, is_active=False)
        return user

    with patch.object(hass.auth, "async_create_user", side_effect=deactivate):
        response = await _redeem(client, pair_calls[0].data["secret"])
    assert response.status == HTTPStatus.FORBIDDEN
    users = await hass.auth.async_get_users()
    await hass.data[DATA_PAIRINGS].async_send(wallview_entry)
    response = await _redeem(client, pair_calls[-1].data["secret"])
    assert response.status == HTTPStatus.FORBIDDEN
    assert await hass.auth.async_get_users() == users
    assert issue_registry.async_get_issue(DOMAIN, "kiosk_account") is not None


@pytest.mark.usefixtures("esphome_entry")
@pytest.mark.parametrize(
    "layout",
    [
        "one",
        "two",
        "separate",
        "remove_entry",
        "expired",
        "stale",
        "missing",
        "admin",
        "stray",
    ],
)
async def test_kiosk_upgrade(
    hass: HomeAssistant,
    issue_registry: ir.IssueRegistry,
    pair_calls: list[ServiceCall],
    hass_client_no_auth: ClientFactory,
    layout: str,
) -> None:
    """Check existing sessions and the first sign-in after an upgrade."""
    user = await hass.auth.async_create_user(
        "WallView", group_ids=[GROUP_ID_USER], local_only=True
    )
    tokens = []
    entries = []
    for index in range(1 if layout in {"one", "expired", "stray"} else 2):
        if index and layout in {"separate", "remove_entry", "stale", "missing"}:
            user = await hass.auth.async_create_user(
                "WallView", group_ids=[GROUP_ID_USER], local_only=True
            )
        token = await hass.auth.async_create_refresh_token(
            user, client_id="http://example.local/", client_name=TITLE
        )
        tokens.append(token)
        entry = MockConfigEntry(
            domain=DOMAIN,
            version=2,
            unique_id=MAC if not index else "other",
            title=TITLE,
            data={CONF_USER_ID: user.id, CONF_REFRESH_TOKEN_ID: token.id},
        )
        entry.add_to_hass(hass)
        entries.append(entry)
    if layout in {"stale", "missing"}:
        await hass.auth.async_remove_user(tokens[0].user)
    if layout == "missing":
        await hass.auth.async_remove_user(user)
    if layout == "admin":
        await hass.auth.async_update_user(user, group_ids=[GROUP_ID_ADMIN])
    if layout == "stray":
        await hass.auth.async_create_refresh_token(user, client_id=tokens[0].client_id)

    assert await async_setup_component(hass, DOMAIN, {})
    await hass.async_block_till_done()
    issue = issue_registry.async_get_issue(DOMAIN, "kiosk_account")
    if layout == "admin":
        assert issue.translation_placeholders == {"property": "is_admin"}
        assert all(hass.auth.async_get_refresh_token(t.id) is None for t in tokens)
        return
    for token in tokens:
        if await hass.auth.async_get_user(token.user.id):
            assert hass.auth.async_get_refresh_token(token.id) is token
    if layout == "expired":
        hass.auth.async_remove_refresh_token(token)
        await hass.config_entries.async_remove(entry.entry_id)
        assert await hass.auth.async_get_user(user.id) is None
        return

    first = entries[0]
    client = await hass_client_no_auth()

    async def sign_in() -> int:
        await hass.data[DATA_PAIRINGS].async_send(first)
        return (await _redeem(client, pair_calls[-1].data["secret"])).status

    if layout in {"separate", "remove_entry", "stray"}:
        reason = "refresh_tokens" if layout == "stray" else "user_id"
        assert issue.translation_placeholders == {"property": reason}
        assert await sign_in() == HTTPStatus.FORBIDDEN
        if layout == "remove_entry":
            await hass.config_entries.async_remove(entries.pop().entry_id)
            assert issue_registry.async_get_issue(DOMAIN, "kiosk_account") is None
        else:
            await hass.auth.async_remove_user(user)
            await hass.async_block_till_done()
    elif layout != "missing":
        assert issue is None
        assert first.data[CONF_USER_ID] == user.id

    assert await sign_in() == HTTPStatus.OK
    assert issue_registry.async_get_issue(DOMAIN, "kiosk_account") is None
    assert hass.auth.async_get_refresh_token(tokens[0].id) is None
    assert hass.auth.async_get_refresh_token(first.data[CONF_REFRESH_TOKEN_ID])
    assert len({panel.data[CONF_USER_ID] for panel in entries}) == 1
    if layout in {"two", "stale"}:
        assert hass.auth.async_get_refresh_token(tokens[1].id) is tokens[1]


@pytest.mark.parametrize("stale", [False, True])
async def test_two_panels_pair_together(
    hass: HomeAssistant,
    esphome_entry: MockConfigEntry,
    pair_calls: list[ServiceCall],
    hass_client_no_auth: ClientFactory,
    issue_registry: ir.IssueRegistry,
    stale: bool,
) -> None:
    """Concurrent first sign-ins converge on one live identity."""
    MockConfigEntry(
        domain="esphome", unique_id="other", data=esphome_entry.data
    ).add_to_hass(hass)
    panels = [
        MockConfigEntry(
            domain=DOMAIN,
            version=2,
            unique_id=identity,
            data={CONF_USER_ID: identity} if stale else {},
        )
        for identity in (MAC, "other")
    ]
    for panel in panels:
        panel.add_to_hass(hass)
    assert await async_setup_component(hass, DOMAIN, {})
    await hass.async_block_till_done(wait_background_tasks=True)
    client = await hass_client_no_auth()
    pairings = hass.data[DATA_PAIRINGS]
    resolve = pairings.async_panel_addresses
    barrier = asyncio.Barrier(2)

    async def together(entry: MockConfigEntry) -> set[str]:
        await barrier.wait()
        return await resolve(entry)

    assert len(pair_calls) == 2
    with patch.object(pairings, "async_panel_addresses", side_effect=together):
        responses = await asyncio.gather(
            *(_redeem(client, call.data["secret"]) for call in pair_calls)
        )
    assert [r.status for r in responses] == [HTTPStatus.OK, HTTPStatus.OK]
    [user] = [u for u in await hass.auth.async_get_users() if u.name == "WallView"]
    assert {panel.data[CONF_USER_ID] for panel in panels} == {user.id}
    assert set(user.refresh_tokens) == {p.data[CONF_REFRESH_TOKEN_ID] for p in panels}
    assert len(user.refresh_tokens) == 2
    assert issue_registry.async_get_issue(DOMAIN, "kiosk_account") is None

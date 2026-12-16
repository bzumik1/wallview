import asyncio
import base64
import os
import sys

from aioesphomeapi import APIClient
from aioesphomeapi.core import APIConnectionError

from pairing import ZERO, confirm_setup, refused_during_setup

HOST = "127.0.0.1"
DATA = sys.argv[1]
KEY_FILE = os.path.join(DATA, "api.key")
SIGN_IN_FILE = os.path.join(DATA, "sign-in")


def sign_in_generation():
    try:
        return int(open(SIGN_IN_FILE).read().strip())
    except FileNotFoundError:
        return 0


async def session(psk):
    client = APIClient(HOST, 6053, None, noise_psk=psk)
    await client.connect(login=True)
    return client


async def inventory(client, logs, paired, results):
    lines = []
    if logs:
        client.subscribe_logs(lines.append, dump_config=True)
    info, entities, services = await client.device_info_and_list_entities()
    capabilities = await client.device_capabilities_compat(info)
    if paired:
        results.append(("keyed reconnect refreshes voice controls", bool(capabilities.voice_assistant.feature_flags) and any(entity.object_id == "listen" for entity in entities)))
    else:
        results.append(("setup inventory is empty", not entities and not services))
        results.append(("setup omits voice and Bluetooth", not capabilities.voice_assistant.feature_flags and not capabilities.bluetooth_proxy.feature_flags and not info.bluetooth_mac_address))
        results.append(("setup offers encryption", info.api_encryption_provisionable))
    return lines


async def main():
    results = []
    new_key = base64.b64encode(os.urandom(32))

    for label, psk in (("plaintext", None), ("bootstrap Noise", ZERO)):
        for name, command in (
            ("mode", lambda api: api.select_command(23, "Button only")),
            ("mute", lambda api: api.switch_command(57, True)),
            ("Listen", lambda api: api.button_command(25)),
            ("states", lambda api: api.subscribe_states(lambda state: None)),
            ("voice", lambda api: api.subscribe_voice_assistant(handle_start=None, handle_stop=None)),
        ):
            results.append((f"{label} setup closes on {name}", await refused_during_setup(command, psk)))

    client = await session(None)
    info = await client.device_info()
    results.append(("plaintext discovery offers provisioning", info.api_encryption_provisionable))
    await client.disconnect()
    refused = await refused_during_setup(lambda api: api.noise_encryption_set_key(new_key), None)
    if not refused or os.path.exists(KEY_FILE):
        sys.exit("FAIL plaintext setup must leave the panel ready for Noise provisioning")
    results.append(("initial key provisioning requires Noise", True))

    discovery = await session(None)
    lines = await inventory(discovery, True, False, results)
    client = await session(ZERO)
    refused = await client.noise_encryption_set_key(b"")
    results.append(("empty key refused on a zero-psk session", refused is False))
    stored = await client.noise_encryption_set_key(new_key)
    results.append(("key stored", stored is True and os.path.exists(KEY_FILE)))
    client.force_disconnect()
    await asyncio.sleep(1)

    events = []
    try:
        discovery.subscribe_home_assistant_states_and_services(events.append, events.append, lambda *args: events.append(args))
        await discovery.device_info()
    except APIConnectionError:
        pass
    finally:
        discovery.force_disconnect()
    results.append(("setup delivers no logs, states or services during transition", not lines and not events))

    before = sign_in_generation()
    client = await session(new_key.decode())
    await inventory(client, True, True, results)
    rotated = base64.b64encode(os.urandom(32))
    results.append(("a keyed session rotates the key", await client.noise_encryption_set_key(rotated)))
    client.force_disconnect()
    client = await session(rotated.decode())
    entities, _ = await client.list_entities_services()
    results.append(("the rotated key gives access to the voice controls", any(entity.object_id == "listen" for entity in entities)))
    cleared = await client.noise_encryption_set_key(b"")
    results.append(("empty key clears on the keyed session", cleared is True))
    client.force_disconnect()
    await asyncio.sleep(1)
    results.append(("api.key removed", not os.path.exists(KEY_FILE)))
    results.append(("kiosk signed out", sign_in_generation() == before + 1))

    try:
        unexpected = await session(None)
    except APIConnectionError:
        results.append(("removal leaves setup locked", True))
    else:
        unexpected.force_disconnect()
        sys.exit("FAIL removal allowed a new connection without confirmation")
    confirm_setup()
    client = await session(None)
    await inventory(client, False, False, results)
    await client.disconnect()

    client = await session(ZERO)
    again = await client.noise_encryption_set_key(new_key)
    results.append(("can be provisioned again", again is True))
    client.force_disconnect()

    client = await session(new_key.decode())
    await inventory(client, False, True, results)
    await client.disconnect()

    for name, ok in results:
        print(("PASS " if ok else "FAIL ") + name)
    sys.exit(0 if all(ok for _, ok in results) else 1)


asyncio.run(main())

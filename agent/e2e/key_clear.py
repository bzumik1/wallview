import asyncio
import base64
import os
import sys

from aioesphomeapi import APIClient

HOST = "127.0.0.1"
DATA = sys.argv[1]
KEY_FILE = os.path.join(DATA, "api.key")
SIGN_IN_FILE = os.path.join(DATA, "sign-in")
ZERO = base64.b64encode(bytes(32)).decode()


def sign_in_generation():
    try:
        return int(open(SIGN_IN_FILE).read().strip())
    except FileNotFoundError:
        return 0


async def session(psk):
    client = APIClient(HOST, 6053, None, noise_psk=psk)
    await client.connect(login=True)
    return client


async def main():
    results = []
    new_key = base64.b64encode(os.urandom(32))

    client = await session(ZERO)
    info = await client.device_info()
    refused = await client.noise_encryption_set_key(b"")
    results.append(("empty key refused on a zero-psk session", refused is False))
    stored = await client.noise_encryption_set_key(new_key)
    results.append(("key stored", stored is True and os.path.exists(KEY_FILE)))
    await client.disconnect()
    await asyncio.sleep(1)

    before = sign_in_generation()
    client = await session(new_key.decode())
    info = await client.device_info()
    results.append(("encrypted session with the stored key", bool(info.name)))
    cleared = await client.noise_encryption_set_key(b"")
    results.append(("empty key clears on the keyed session", cleared is True))
    try:
        await client.disconnect()
    except Exception:
        pass
    await asyncio.sleep(1)
    results.append(("api.key removed", not os.path.exists(KEY_FILE)))
    results.append(("kiosk signed out", sign_in_generation() == before + 1))

    client = APIClient(HOST, 6053, None)
    await client.connect(login=True)
    info = await client.device_info()
    results.append(("plaintext session works again", bool(info.name)))
    await client.disconnect()

    client = await session(ZERO)
    again = await client.noise_encryption_set_key(new_key)
    results.append(("can be provisioned again", again is True))
    await client.disconnect()

    for name, ok in results:
        print(("PASS " if ok else "FAIL ") + name)
    sys.exit(0 if all(ok for _, ok in results) else 1)


asyncio.run(main())

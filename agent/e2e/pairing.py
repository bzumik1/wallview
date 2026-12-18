import asyncio
import base64
import inspect
import os

from aioesphomeapi import APIClient
from aioesphomeapi.core import SocketClosedAPIError

ZERO = base64.b64encode(bytes(32)).decode()


async def setup(psk=ZERO):
    client = APIClient("127.0.0.1", 6053, None, noise_psk=psk)
    await client.connect(login=True)
    return client


async def refused_during_setup(command, psk=ZERO):
    client = await setup(psk)
    try:
        await client.device_info()
        try:
            async with asyncio.timeout(3):
                result = command(client)
                if inspect.isawaitable(result):
                    await result
                await client.device_info()
        except SocketClosedAPIError:
            return True
        return False
    finally:
        client.force_disconnect()


async def provision():
    client = await setup()
    key = base64.b64encode(os.urandom(32))
    try:
        if not await client.noise_encryption_set_key(key):
            raise RuntimeError("the panel did not accept the setup key")
    finally:
        client.force_disconnect()
    return key.decode()


async def paired_client():
    try:
        with open("/data/wallview/api.key") as file:
            key = file.read().strip()
    except FileNotFoundError:
        key = await provision()
    client = APIClient("127.0.0.1", 6053, None, noise_psk=key)
    await client.connect(login=True)
    return client

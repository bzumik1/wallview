import asyncio
import base64
import json
import os
import socket
import stat
import subprocess
import sys
import time

from aioesphomeapi import APIClient

SOCKET = "/run/wallview/ui.sock"
ZERO = base64.b64encode(bytes(32)).decode()


def first_state(timeout=5.0):
    client = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    client.settimeout(timeout)
    client.connect(SOCKET)
    reader = client.makefile("rb")
    line = reader.readline()
    return client, reader, json.loads(line)


def state_as(uid, gid):
    script = (
        "import socket;s=socket.socket(socket.AF_UNIX);s.settimeout(3);"
        f"s.connect('{SOCKET}');print(s.makefile('rb').readline().decode())"
    )
    result = subprocess.run(
        ["setpriv", f"--reuid={uid}", f"--regid={gid}", "--clear-groups", "/usr/bin/python3", "-c", script],
        capture_output=True,
        text=True,
    )
    return result.returncode == 0 and '"type":"state"' in result.stdout


def closes_on_long_line():
    client = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    client.settimeout(5)
    client.connect(SOCKET)
    client.makefile("rb").readline()
    try:
        client.sendall(b"{\"type\":\"" + b"x" * 70000 + b"\"}\n")
        deadline = time.time() + 5
        while time.time() < deadline:
            if client.recv(65536) == b"":
                return True
    except OSError:
        return True
    return False


async def provision_and_watch():
    client, reader, state = first_state()
    before = state["home_assistant"]
    api = APIClient("127.0.0.1", 6053, None, noise_psk=ZERO)
    await api.connect(login=True)
    await api.noise_encryption_set_key(base64.b64encode(os.urandom(32)))
    try:
        await api.disconnect()
    except Exception:
        pass
    key = None
    for line in iter(reader.readline, b""):
        state = json.loads(line)
        if state["home_assistant"]["api_key"]:
            key = state
            break
    client.close()
    return before, key


def main():
    results = []
    status = os.stat(SOCKET)
    results.append(("socket mode 0660, group of wallview-ui", stat.S_IMODE(status.st_mode) == 0o660 and status.st_gid == 64990))
    client, _, state = first_state()
    client.close()
    results.append(("root gets a state line", state.get("type") == "state" and "wifi" in state and "problems" in state))
    results.append(("wallview-ui gets a state line", state_as(64990, 64990)))
    results.append(("another user in the group is refused", not state_as(64991, 64990)))
    results.append(("a user outside the group is refused", not state_as(65534, 65534)))
    results.append(("time not synchronised without the event", state["time"]["synchronized"] is False))
    results.append(("a line over 64 KiB closes the connection", closes_on_long_line()))
    open("/run/wallview/time-synced", "w").close()
    client, reader, state = first_state()
    client.close()
    results.append(("time synchronised after the event", state["time"]["synchronized"] is True))
    before, after = asyncio.run(provision_and_watch())
    results.append(("no key before provisioning", before["api_key"] is False))
    results.append(("state pushed when a key is stored", after is not None and after["home_assistant"]["api_key"] is True))
    for name, ok in results:
        print(("PASS " if ok else "FAIL ") + name)
    sys.exit(0 if all(ok for _, ok in results) else 1)


main()

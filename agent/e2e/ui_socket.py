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


def oldest_closed_beyond_four_clients():
    clients = []
    for _ in range(4):
        client, reader, _ = first_state()
        clients.append((client, reader))
    extra, _, _ = first_state()
    clients[0][0].settimeout(3)
    try:
        closed = clients[0][1].readline() == b""
    except OSError:
        closed = True
    for client, _ in clients[1:]:
        client.close()
    extra.close()
    return closed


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


def wait_for(reader, condition, timeout=4.0):
    deadline = time.time() + timeout
    while time.time() < deadline:
        line = reader.readline()
        if not line:
            return None
        state = json.loads(line)
        if condition(state):
            return state
    return None


def time_event(action, stratum):
    subprocess.run(["sh", os.environ["TIME_EVENT"], action], env={**os.environ, "stratum": stratum}, check=False)
    return os.path.exists("/run/wallview/time-synced")


async def keyed_connection(reader, key):
    api = APIClient("127.0.0.1", 6053, None, noise_psk=key.decode())
    await api.connect(login=True)
    await api.device_info()
    during = wait_for(reader, lambda state: state["home_assistant"]["connected"])
    await asyncio.sleep(75)
    fresh, _, state = first_state()
    fresh.close()
    idle = state["home_assistant"]["connected"]
    await api.disconnect()
    after = wait_for(reader, lambda state: not state["home_assistant"]["connected"])
    return during is not None, idle, after is not None


async def provision_and_watch():
    client, reader, state = first_state()
    before = state["home_assistant"]
    api = APIClient("127.0.0.1", 6053, None, noise_psk=ZERO)
    await api.connect(login=True)
    key = base64.b64encode(os.urandom(32))
    await api.noise_encryption_set_key(key)
    try:
        await api.disconnect()
    except Exception:
        pass
    keyed = wait_for(reader, lambda state: state["home_assistant"]["api_key"])
    client.close()
    return before, keyed, key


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
    results.append(("update idle without a result", state["update"] == {"state": "idle", "version": "", "progress": None, "detail": "", "result_id": None}))
    results.append(("a line over 64 KiB closes the connection", closes_on_long_line()))
    results.append(("a fifth client closes the oldest", oldest_closed_beyond_four_clients()))
    results.append(("only the dashboard's origin is sent", "url" not in state["home_assistant"] and state["home_assistant"]["origin"] in (None, "http://homeassistant.local:8123")))
    results.append(("time event ignores periodic and stratum 16", not time_event("periodic", "2") and not time_event("stratum", "16")))
    results.append(("time event marks a step", time_event("step", "16")))
    os.remove("/run/wallview/time-synced")
    results.append(("time event marks stratum 2", time_event("stratum", "2")))
    client, reader, _ = first_state()
    synced = wait_for(reader, lambda state: state["time"]["synchronized"])
    client.close()
    results.append(("state pushed after the time event", synced is not None))
    before, keyed, key = asyncio.run(provision_and_watch())
    results.append(("no key before provisioning", before["api_key"] is False))
    results.append(("state pushed when a key is stored", keyed is not None))
    client, reader, _ = first_state()
    during, idle, after = asyncio.run(keyed_connection(reader, key))
    client.close()
    results.append(("connected while a keyed session is open", during))
    results.append(("still connected after 75 s without commands", idle))
    results.append(("not connected after it closes", after))
    for name, ok in results:
        print(("PASS " if ok else "FAIL ") + name)
    sys.exit(0 if all(ok for _, ok in results) else 1)


main()

import asyncio
import base64
import json
import os
import socket
import stat
import subprocess
import sys
import time
from pathlib import Path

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
    closed = False
    deadline = time.time() + 3
    try:
        while not closed and time.time() < deadline:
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
        if state["type"] == "state" and condition(state):
            return state
    return None


def next_line(reader, kind, condition=lambda line: True, timeout=4.0):
    deadline = time.time() + timeout
    while time.time() < deadline:
        line = reader.readline()
        if not line:
            return None
        message = json.loads(line)
        if message["type"] == kind and condition(message):
            return message
    return None


async def voice_facts_and_refusals(key):
    client, reader, state = first_state()
    client.settimeout(4)
    first = next_line(reader, "voice")
    api = APIClient("127.0.0.1", 6053, None, noise_psk=key.decode())
    await api.connect(login=True)
    entities, _ = await api.list_entities_services()
    keys = {entity.object_id: entity.key for entity in entities}
    results = [
        (
            "a new client gets the voice line after the state line",
            first is not None and first["mode"] == "off" and first["muted"] is False and first["microphone"] is None and first["phase"] == "idle" and first["outcome"] is None,
        ),
        ("the voice line starts with an audio trouble counter of 0", first is not None and first["audio_trouble"] == 0 and "streaming" not in first),
        ("the state line keeps its voice object without streaming", "streaming" not in state["voice"] and {"mode", "muted", "status", "volume"} <= state["voice"].keys()),
    ]
    api.button_command(keys["listen"])
    refused = next_line(reader, "voice_refused")
    results.append(("a Listen press while off is refused:off", refused is not None and refused["result"] == "refused:off" and refused["at"] > 0))
    api.select_command(keys["voice_assistant"], "Button only")
    results.append(("the voice line follows the mode", next_line(reader, "voice", lambda line: line["mode"] == "button") is not None))
    api.button_command(keys["listen"])
    refused = next_line(reader, "voice_refused")
    results.append(("a Listen press without a session is refused:no-session", refused is not None and refused["result"] == "refused:no-session"))
    api.switch_command(keys["microphone_mute"], True)
    results.append(("the voice line follows the mute", next_line(reader, "voice", lambda line: line["muted"] is True) is not None))
    api.button_command(keys["listen"])
    refused = next_line(reader, "voice_refused")
    results.append(("a Listen press while muted is refused:muted", refused is not None and refused["result"] == "refused:muted"))
    api.switch_command(keys["microphone_mute"], False)
    api.select_command(keys["voice_assistant"], "Off")
    results.append(("the voice line follows the unmute and Off", next_line(reader, "voice", lambda line: line["mode"] == "off" and line["muted"] is False) is not None))
    other, other_reader, _ = first_state()
    api.button_command(keys["listen"])
    results.append(("an event reaches every client connected when it happens", next_line(other_reader, "voice_refused") is not None))
    other.close()
    client.close()
    await api.disconnect()
    return results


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


def locked_boot(agent, reason, repair=None):
    process = subprocess.Popen([agent], stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    try:
        for _ in range(50):
            try:
                client, reader, state = first_state()
                break
            except (FileNotFoundError, ConnectionRefusedError):
                time.sleep(0.1)
        else:
            sys.exit("FAIL no panel state while " + reason)
        with client, reader, socket.socket() as api:
            api.settimeout(1)
            if api.connect_ex(("127.0.0.1", 6053)) == 0:
                sys.exit("FAIL API listener while " + reason)
            ha = state["home_assistant"]
            if ha.get("pairing") != "locked" or ha["api_key"] or ha["connected"]:
                sys.exit("FAIL wrong panel status while " + reason)
            if repair:
                repair()
                client.settimeout(10)
                if not wait_for(reader, lambda line: line["home_assistant"]["pairing"] == "paired", timeout=10):
                    sys.exit("FAIL no recovery without restart")
                print("PASS the same agent recovers the repaired key")
    finally:
        process.terminate()
        log, _ = process.communicate(timeout=5)
    if b"ESPHome pairing locked" not in log:
        sys.exit("FAIL missing log while " + reason)
    print("PASS panel state available and API closed while " + reason)


def locked_cases(agent):
    key = Path("/data/wallview/api.key")
    locked_boot(agent, "storage is starting")
    Path("/run/wallview/storage-ready").touch()
    locked_boot(agent, "the key is absent")
    for reason, content in (("the key is malformed", "bad"), ("the key is zero", ZERO)):
        key.write_text(content)
        locked_boot(agent, reason)
        if key.read_text() != content:
            sys.exit("FAIL key file changed while " + reason)
    key.write_bytes(base64.b64encode(os.urandom(32)))
    key.chmod(0)
    locked_boot(agent, "the key file has no read permission", lambda: key.chmod(0o600))
    key.unlink()
    key.symlink_to("missing")
    locked_boot(agent, "the key is a dangling symlink")
    key.unlink()
    subprocess.run(["mount", "-o", "remount,bind,ro", "/data"], check=True)
    locked_boot(agent, "the settings volume is read-only")
    subprocess.run(["mount", "-o", "remount,bind,rw", "/data"], check=True)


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
    results.extend(asyncio.run(voice_facts_and_refusals(key)))
    results.append(("no key before provisioning", before["api_key"] is False and before["pairing"] == "unprovisioned"))
    results.append(("state pushed when a key is stored", keyed is not None and keyed["home_assistant"]["pairing"] == "paired"))
    client, reader, _ = first_state()
    during, idle, after = asyncio.run(keyed_connection(reader, key))
    client.close()
    results.append(("connected while a keyed session is open", during))
    results.append(("still connected after 75 s without commands", idle))
    results.append(("not connected after it closes", after))
    for name, ok in results:
        print(("PASS " if ok else "FAIL ") + name)
    sys.exit(0 if all(ok for _, ok in results) else 1)


if sys.argv[1] == "locked":
    locked_cases(sys.argv[2])
else:
    main()

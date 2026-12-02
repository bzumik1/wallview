import asyncio
import base64
import json
import os
import socket
import sys
import time

from aioesphomeapi import APIClient

SOCKET = "/run/wallview/ui.sock"
ZONE_FILE = "/data/wallview/timezone"
MARKER = "/run/wallview/time-from-home-assistant"
SYNCED = "/run/wallview/time-synced"
ZERO = base64.b64encode(bytes(32)).decode()
PRAGUE = "<+01>-1<+02>-2,M3.5.0/2,M10.5.0/3"
NEW_YORK = "<-05>5<-04>4,M3.2.0/2,M11.1.0/2"
CAP_SYS_TIME = 25
REAL_TIME = time.time


def time_state():
    client = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    client.settimeout(5)
    client.connect(SOCKET)
    with client, client.makefile("rb") as reader:
        return json.loads(reader.readline())["time"]


def wait_for(condition, timeout=6.0):
    deadline = time.monotonic() + timeout
    while True:
        state = time_state()
        if condition(state) or time.monotonic() >= deadline:
            return state
        time.sleep(0.3)


def agent_log():
    with open(os.environ["AGENT_LOG"]) as log:
        return log.read()


def agent_can_set_the_clock():
    with open(f"/proc/{os.environ['AGENT_PID']}/status") as status:
        for line in status:
            if line.startswith("CapEff:"):
                return int(line.split()[1], 16) >> CAP_SYS_TIME & 1 == 1
    return True


async def provision():
    api = APIClient("127.0.0.1", 6053, None, noise_psk=ZERO, timezone="Europe/Prague")
    await api.connect(login=True)
    await asyncio.sleep(1.5)
    key = base64.b64encode(os.urandom(32))
    await api.noise_encryption_set_key(key)
    try:
        await api.disconnect()
    except Exception:
        pass
    return key.decode()


async def session(key, timezone, clock=REAL_TIME):
    time.time = clock
    try:
        api = APIClient("127.0.0.1", 6053, None, noise_psk=key, timezone=timezone)
        await api.connect(login=True)
        await asyncio.sleep(1.5)
        await api.disconnect()
    finally:
        time.time = REAL_TIME


def main():
    results = []
    state = time_state()
    results.append(("no time and no zone at start", state == {"synchronized": False, "source": None, "zone": None}))
    key = asyncio.run(provision())
    state = time_state()
    results.append(("no time request on an unencrypted session", state["zone"] is None and state["source"] is None and not os.path.exists(ZONE_FILE)))
    asyncio.run(session(key, "Europe/Prague"))
    state = wait_for(lambda state: state["zone"] == PRAGUE and state["source"] == "home_assistant")
    results.append(("zone and time from Home Assistant", state == {"synchronized": True, "source": "home_assistant", "zone": PRAGUE}))
    with open(ZONE_FILE) as zone:
        results.append(("zone stored as a POSIX string with numeric names", zone.read() == PRAGUE + "\n"))
    results.append(("a clock within 2 s is left alone", "set the clock" not in agent_log() and os.path.exists(MARKER)))
    inode = os.stat(ZONE_FILE).st_ino
    asyncio.run(session(key, "Europe/Prague"))
    results.append(("the same zone is not written again", os.stat(ZONE_FILE).st_ino == inode and agent_log().count("time zone from Home Assistant") == 1))
    asyncio.run(session(key, "America/New_York"))
    state = wait_for(lambda state: state["zone"] == NEW_YORK)
    with open(ZONE_FILE) as zone:
        results.append(("a changed zone is stored", state["zone"] == NEW_YORK and zone.read() == NEW_YORK + "\n"))
    open(SYNCED, "w").close()
    state = wait_for(lambda state: state["source"] == "ntp")
    results.append(("NTP takes precedence", state == {"synchronized": True, "source": "ntp", "zone": NEW_YORK}))
    os.remove(SYNCED)
    os.remove(MARKER)
    if agent_can_set_the_clock():
        results.append(("the agent runs without CAP_SYS_TIME", False))
    else:
        asyncio.run(session(key, "Europe/Prague", clock=lambda: REAL_TIME() + 3600))
        state = wait_for(lambda state: state["zone"] == PRAGUE)
        results.append(("a skewed time is set (refused here without CAP_SYS_TIME)", "cannot set the clock from Home Assistant: Operation not permitted" in agent_log() and not os.path.exists(MARKER) and state["source"] is None))
        asyncio.run(session(key, "Europe/Prague", clock=lambda: 1_700_000_000.0))
        results.append(("a time before 2026 is ignored", "ignoring a time from Home Assistant before 2026" in agent_log() and not os.path.exists(MARKER)))
    for name, ok in results:
        print(("PASS " if ok else "FAIL ") + name)
    sys.exit(0 if all(ok for _, ok in results) else 1)


main()

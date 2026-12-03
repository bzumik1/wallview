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
HOME_ASSISTANT_TIME = "/run/wallview/time-ha"
SYNCED = "/run/wallview/time-synced"
ZERO = base64.b64encode(bytes(32)).decode()
PRAGUE = "<+01>-1<+02>-2,M3.5.0/2,M10.5.0/3"
NEW_YORK = "<-05>5<-04>4,M3.2.0/2,M11.1.0/2"
REAL_TIME = time.time
UNKNOWN = {"synchronized": False, "source": None, "boot_epoch": None, "zone": None}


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


def boot_epoch():
    return REAL_TIME() - time.clock_gettime(time.CLOCK_BOOTTIME)


async def provision():
    api = APIClient("127.0.0.1", 6053, None, noise_psk=ZERO, timezone="Europe/Prague")
    await api.connect(login=True)
    api.subscribe_states(lambda state: None)
    await asyncio.sleep(1.5)
    key = base64.b64encode(os.urandom(32))
    await api.noise_encryption_set_key(key)
    try:
        await api.disconnect()
    except Exception:
        pass
    return key.decode()


async def session(key, timezone, clock=REAL_TIME, subscribe=True, hold=1.5):
    time.time = clock
    try:
        api = APIClient("127.0.0.1", 6053, None, noise_psk=key, timezone=timezone)
        await api.connect(login=True)
        await api.device_info()
        if subscribe:
            api.subscribe_states(lambda state: None)
        await asyncio.sleep(hold)
        await api.disconnect()
    finally:
        time.time = REAL_TIME


def main():
    results = []
    clock_offset = boot_epoch()
    results.append(("no time and no zone at start", time_state() == UNKNOWN))
    key = asyncio.run(provision())
    results.append(("no time request on an unencrypted session", time_state() == UNKNOWN and not os.path.exists(ZONE_FILE)))
    asyncio.run(session(key, "America/New_York", subscribe=False))
    results.append(("no time request on a session that does not subscribe to states", time_state() == UNKNOWN))
    asyncio.run(session(key, "Europe/Prague", clock=lambda: 1_700_000_000.0, hold=35))
    state = time_state()
    results.append(("a time before 2026 is ignored and asked again after 30 s", agent_log().count("is before 2026") == 2 and state["source"] is None and state["boot_epoch"] is None))
    with open(ZONE_FILE) as zone:
        results.append(("its zone counts, stored as a POSIX string with numeric names", state["zone"] == PRAGUE and zone.read() == PRAGUE + "\n"))
    inode = os.stat(ZONE_FILE).st_ino
    asyncio.run(session(key, "Europe/Prague"))
    state = wait_for(lambda state: state["source"] == "home_assistant")
    results.append(("time from Home Assistant", state["synchronized"] is True and state["source"] == "home_assistant" and state["zone"] == PRAGUE))
    results.append(("boot epoch in whole seconds within 2 s", isinstance(state["boot_epoch"], int) and abs(state["boot_epoch"] - boot_epoch()) < 2))
    status = os.stat(HOME_ASSISTANT_TIME)
    results.append(("time-ha is root's alone", status.st_mode & 0o777 == 0o600 and status.st_uid == 0 and not os.path.exists("/run/wallview/.time-ha.new")))
    results.append(("the same zone is not written again", os.stat(ZONE_FILE).st_ino == inode and agent_log().count("time zone from Home Assistant") == 1))
    first_epoch = state["boot_epoch"]
    asyncio.run(session(key, "Europe/Prague"))
    results.append(("a boot epoch within 2 s is kept", time_state()["boot_epoch"] == first_epoch and "moved by" not in agent_log()))
    asyncio.run(session(key, "America/New_York"))
    state = wait_for(lambda state: state["zone"] == NEW_YORK)
    with open(ZONE_FILE) as zone:
        results.append(("a changed zone is stored", state["zone"] == NEW_YORK and zone.read() == NEW_YORK + "\n"))
    asyncio.run(session(key, "Europe/Prague", clock=lambda: REAL_TIME() + 3600))
    state = wait_for(lambda state: state["boot_epoch"] is not None and state["boot_epoch"] - first_epoch > 3590)
    results.append(("a different time from Home Assistant moves only the boot epoch", abs(state["boot_epoch"] - first_epoch - 3600) <= 2))
    results.append(("the system clock never moved", abs(boot_epoch() - clock_offset) < 2))
    moved = state["boot_epoch"]
    open(SYNCED, "w").close()
    asyncio.run(session(key, "America/New_York"))
    state = wait_for(lambda state: state["source"] == "ntp" and state["zone"] == NEW_YORK)
    with open(HOME_ASSISTANT_TIME) as recorded:
        kept = int(recorded.read()) == moved
    results.append(("with NTP synchronised only the zone is taken", kept and state == {"synchronized": True, "source": "ntp", "boot_epoch": None, "zone": NEW_YORK}))
    for name, ok in results:
        print(("PASS " if ok else "FAIL ") + name)
    sys.exit(0 if all(ok for _, ok in results) else 1)


main()

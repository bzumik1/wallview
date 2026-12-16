import asyncio
import hashlib
import json
import os
import socket
import subprocess
import sys

from aioesphomeapi import UpdateCommand

from pairing import confirm_setup, paired_client

AGENT = sys.argv[1]
WORK = sys.argv[2]
CHANNELS = os.path.join(WORK, "www", "channels")
STATE = os.path.join(WORK, "state")
STATUS = os.path.join(STATE, "status")
CALLS = os.path.join(STATE, "calls.log")
RAUC_CALLS = os.path.join(STATE, "rauc.log")
PENDING = "/data/wallview/update-pending"
RESULT = "/data/wallview/update-result"
HOLD = "/data/wallview/update-hold"
SWITCHED = "/data/wallview/update-switched"
REFUSAL = "/run/wallview/update-refusal"
INCIDENT_PLACES = ("/run/wallview/events", "/data/wallview/log/delivered")
UPDATE_EVENT = "esphome.wallview_update_result"
LAST_UPDATE = 48
LAST_UPDATE_DETAIL = 49
PREVIOUS_VERSION = 50
MIB = 1024 * 1024


def set_status(booted="A", primary=None, switched=0, a=("good", "none", "2026.12.0"), b=("good", "none", "2026.11.0")):
    lines = [f"booted={booted}", "record=valid", f"primary={primary or booted}", f"switched_by_golden={switched}"]
    for letter, (status, reason, version) in (("a", a), ("b", b)):
        lines += [f"slot_{letter}_status={status}", f"slot_{letter}_reason={reason}", f"slot_{letter}_version={version}"]
    with open(STATUS, "w") as file:
        file.write("\n".join(lines) + "\n")


def set_running(version):
    with open("/etc/os-release", "w") as file:
        file.write(f'NAME="WallView OS"\nID=wallview\nVERSION_ID={version}\nWALLVIEW_VARIANT=dev\n')


def publish(version, content, bundle=None, size=None, sha256=None):
    name = f"wallview-{version}.raucb"
    with open(os.path.join(CHANNELS, name), "wb") as file:
        file.write(content)
    body = {
        "format": 1,
        "channel": "stable",
        "version": version,
        "min_version": None,
        "bundle": bundle or name,
        "size": size or len(content),
        "sha256": sha256 or hashlib.sha256(content).hexdigest(),
        "title": f"WallView OS {version}",
        "release_url": f"https://github.com/bzumik1/wallview/releases/tag/v{version}",
        "notes": "Fixes.",
        "published": "2026-12-04T10:00:00Z",
    }
    with open(os.path.join(CHANNELS, "stable.json"), "w") as file:
        json.dump(body, file)


def bundle(version, extra=""):
    return f"version={version}\n{extra}".encode() + b"\0" * 4096


def read(path):
    try:
        with open(path) as file:
            return file.read()
    except FileNotFoundError:
        return ""


def fields(path):
    return dict(line.split("=", 1) for line in read(path).splitlines() if "=" in line)


def rauc_calls():
    return [json.loads(line) for line in read(RAUC_CALLS).splitlines()]


def incident(kind):
    for place in INCIDENT_PLACES:
        if os.path.isfile(place) and f"kind={kind}" in read(place):
            return True
        for directory, _, names in os.walk(place):
            if any(f"kind={kind}" in read(os.path.join(directory, name)) for name in names):
                return True
    return False


def boot_id():
    return read("/proc/sys/kernel/random/boot_id").strip()[:8]


def pending_is(expected):
    record = fields(PENDING)
    identifier = record.pop("id", "")
    boot = record.pop("boot", "")
    return record == expected and len(identifier) == 16 and boot == boot_id()


def write_pending(slot="B", boot="00000000", identifier="00000000000000aa"):
    with open(PENDING, "w") as file:
        file.write(f"kind=install\nversion=2026.12.1\nfrom=2026.12.0\nslot={slot}\nid={identifier}\nboot={boot}\n")


def ui_update():
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
        client.settimeout(5)
        client.connect("/run/wallview/ui.sock")
        return json.loads(client.makefile("rb").readline())["update"]


def clear_logs():
    for path in (CALLS, RAUC_CALLS):
        open(path, "w").close()


class Panel:
    def __init__(self):
        self.agent = None
        self.client = None
        self.states = {}
        self.history = {}
        self.received = {}
        self.events = []
        self.changed = asyncio.Event()
        self.entities = {}
        self.services = {}

    async def start(self):
        log = open(os.path.join(WORK, "agent.log"), "a")
        self.agent = subprocess.Popen([AGENT], stdout=log, stderr=subprocess.STDOUT)
        confirm_setup()
        for _ in range(50):
            await asyncio.sleep(0.2)
            if subprocess.run(["nc", "-z", "127.0.0.1", "6053"], capture_output=True).returncode == 0:
                break
        await self.connect()

    async def connect(self):
        self.states = {}
        self.history = {}
        self.received = {}
        self.events = []
        self.client = await paired_client()
        entities, services = await self.client.list_entities_services()
        self.entities = {entity.name: entity for entity in entities}
        self.services = {service.name: service for service in services}
        self.client.subscribe_states(self.on_state)
        self.client.subscribe_home_assistant_states_and_services(lambda state: None, self.on_service, lambda entity, attribute: None)

    async def disconnect(self):
        await self.client.disconnect()

    async def stop(self):
        await self.disconnect()
        self.agent.terminate()
        self.agent.wait()

    def on_state(self, state):
        self.states[state.key] = state
        self.history.setdefault(state.key, []).append(state)
        self.received[state.key] = max(self.received.values(), default=0) + 1
        self.changed.set()

    def on_service(self, call):
        if call.service == UPDATE_EVENT:
            self.events.append(dict(call.data))
            self.changed.set()

    def event(self, result):
        return next((event for event in reversed(self.events) if event.get("result") == result), {})

    def text(self, key):
        state = self.states.get(key)
        return state.state if state is not None else None

    async def wait(self, condition, timeout=15):
        deadline = asyncio.get_running_loop().time() + timeout
        while not condition():
            remaining = deadline - asyncio.get_running_loop().time()
            if remaining <= 0:
                return False
            self.changed.clear()
            try:
                await asyncio.wait_for(self.changed.wait(), min(remaining, 0.5))
            except asyncio.TimeoutError:
                pass
        return True

    def detail_follows_phase(self):
        return self.received.get(LAST_UPDATE_DETAIL, 0) > self.received.get(LAST_UPDATE, 0)

    async def last_update(self, phase, timeout=15, detail=None):
        await self.wait(lambda: self.text(LAST_UPDATE) == phase and self.detail_follows_phase() and detail in (None, self.text(LAST_UPDATE_DETAIL)), timeout)
        return self.text(LAST_UPDATE), self.text(LAST_UPDATE_DETAIL) or ""

    async def install(self, phase, timeout=30):
        update = self.entities["WallView OS"]
        before = fields(RESULT).get("id")
        self.client.update_command(key=update.key, command=UpdateCommand.CHECK)
        await asyncio.sleep(2)
        self.client.update_command(key=update.key, command=UpdateCommand.INSTALL)
        if phase == "installing":
            return await self.last_update(phase, timeout)
        await self.wait(lambda: fields(RESULT).get("id") != before, timeout)
        return await self.last_update(phase, timeout, fields(RESULT).get("reason"))


async def main():
    results = []

    def check(name, passed):
        results.append((name, bool(passed)))

    panel = Panel()
    set_running("2026.12.0")
    set_status()
    await panel.start()
    keys = {entity.key: entity for entity in panel.entities.values()}
    check("Last update and its detail are text sensors 48 and 49", keys.get(LAST_UPDATE) is not None and keys[LAST_UPDATE].name == "Last update" and keys.get(LAST_UPDATE_DETAIL) is not None and keys[LAST_UPDATE_DETAIL].name == "Last update detail")
    check("Previous version is button 50, disabled by default", keys.get(PREVIOUS_VERSION) is not None and keys[PREVIOUS_VERSION].name == "Previous version" and keys[PREVIOUS_VERSION].disabled_by_default)
    check("no result is reported before the first update", await panel.wait(lambda: panel.text(LAST_UPDATE) == "idle", 5))

    publish("2026.12.1", bundle("2026.12.1"), size=900 * MIB)
    phase, detail = await panel.install("refused")
    check("a bundle over the limit is refused", phase == "refused" and "more than the limit of 768 MiB" in detail)
    event = panel.event("refused")
    check("the result is sent as an event with an id", event.get("result") == "refused" and len(event.get("result_id", "")) == 16 and event.get("repeat") == "false")

    publish("2026.12.1", bundle("2026.12.1"), bundle="../wallview-2026.12.1.raucb")
    phase, detail = await panel.install("refused")
    check("a bundle path with .. is refused", phase == "refused" and ".. path segments" in detail)

    publish("2026.12.1", bundle("2026.12.1"), bundle="http://198.51.100.7:8765/channels/wallview-2026.12.1.raucb")
    phase, detail = await panel.install("refused")
    check("a bundle on a foreign host is refused", phase == "refused" and not rauc_calls())

    clear_logs()
    publish("2026.12.1", bundle("2026.12.1"), sha256="0" * 64)
    phase, detail = await panel.install("failed")
    check("a SHA-256 mismatch fails before RAUC sees the bundle", phase == "failed" and "SHA-256" in detail and not rauc_calls())
    check("a failed update is an incident", await panel.wait(lambda: incident("update_failed"), 5))
    check("a failure before the write leaves no pending record", not os.path.exists(PENDING) and not os.path.exists(os.path.join("/run/wallview/bundle", "update.raucb")))

    publish("2026.12.1", bundle("2026.12.0"))
    phase, detail = await panel.install("failed")
    check("a signed version that differs from the channel file fails", phase == "failed" and "signed version 2026.12.0" in detail and [call["call"] for call in rauc_calls()] == ["inspect"])

    clear_logs()
    publish("2026.12.1", bundle("2026.12.1", "refuse=the panel is warmer than 70 °C\n"))
    phase, detail = await panel.install("refused")
    check("a refusal of the pre-install handler is reported with its text", phase == "refused" and detail == "the panel is warmer than 70 °C")
    check("the reboot hold is released after a refusal", "wallview-boot release" in read(CALLS) and not os.path.exists(PENDING))

    clear_logs()
    content = bundle("2026.12.1")
    publish("2026.12.1", content)
    update_key = panel.entities["WallView OS"].key
    panel.history = {}
    await panel.install("installing", 60)
    await panel.wait(lambda: "reboot" in read(CALLS) and "starts at the next restart" in (panel.text(LAST_UPDATE_DETAIL) or ""), 60)
    progress = [state.progress for state in panel.history.get(update_key, []) if state.in_progress and state.has_progress]
    check("progress rises from the download through the write", progress and min(progress) <= 45 < max(progress) <= 90 and progress == sorted(progress))
    installs = [call for call in rauc_calls() if call["call"] == "install"]
    check("RAUC installs with the manifest hash it reported", len(installs) == 1 and installs[0]["manifest_hash"] == hashlib.sha256(content).hexdigest())
    check("an old refusal is removed before the install", installs and not installs[0]["refusal_present"])
    check("the pending record names the target slot", pending_is({"kind": "install", "version": "2026.12.1", "from": "2026.12.0", "slot": "B"}))
    calls = read(CALLS)
    check("the agent releases the hold, logs the shutdown and restarts", "wallview-boot release" in calls and "wallview-log shutdown --by update update to 2026.12.1" in calls and "reboot" in calls.split("wallview-log")[-1])
    check("the update shows the restart that is due", panel.text(LAST_UPDATE) == "installing" and "2026.12.1 starts at the next restart" in panel.text(LAST_UPDATE_DETAIL))
    shown = ui_update()
    check("the UI gets the restart that is due with the new version", shown["state"] == "installing" and shown["version"] == "2026.12.1" and shown["result_id"] is None)
    await panel.stop()

    set_running("2026.12.1")
    set_status(booted="B", a=("good", "none", "2026.12.0"), b=("trial", "none", "2026.12.1"))
    await panel.start()
    phase, detail = await panel.last_update("verifying")
    check("the new version is verifying while it is on trial", phase == "verifying" and "2026.12.1" in detail and panel.states[update_key].in_progress)
    shown = ui_update()
    check("the UI gets the verifying version", shown["state"] == "verifying" and shown["version"] == "2026.12.1")
    set_status(booted="B", a=("good", "none", "2026.12.0"), b=("good", "none", "2026.12.1"))
    phase, detail = await panel.last_update("good", 20)
    check("a good trial ends the update as good", phase == "good" and detail == "2026.12.1 runs and is marked good")
    check("the pending record is removed and the result stored", not os.path.exists(PENDING) and fields(RESULT).get("result") == "good")
    await panel.wait(lambda: panel.event("good"), 5)
    good = panel.event("good")
    check("good is sent once as a new event", good.get("result") == "good" and good.get("version") == "2026.12.1" and good.get("repeat") == "false" and good.get("result_id") == fields(RESULT).get("id"))
    await panel.disconnect()
    await panel.connect()
    await panel.wait(lambda: panel.event("good"), 5)
    again = panel.event("good")
    check("a reconnect repeats the result with the same id", again.get("result_id") == good.get("result_id") and again.get("repeat") == "true")
    panel.events = []
    await panel.client.execute_service(panel.services["replay_incidents"], {}, return_response=False, timeout=10)
    await panel.wait(lambda: panel.event("good"), 5)
    replayed = panel.event("good")
    check("a replay sends the result again as a repeat", replayed.get("result_id") == good.get("result_id") and replayed.get("repeat") == "true")
    await panel.stop()

    set_running("2026.12.0")
    set_status(booted="A", a=("good", "none", "2026.12.0"), b=("installing", "none", "2026.11.0"))
    write_pending(boot=boot_id())
    with open(os.path.join(STATE, "operation"), "w") as file:
        file.write("installing\n")
    await panel.start()
    phase, detail = await panel.last_update("unknown")
    check("a write RAUC still runs in the same boot is unknown", phase == "unknown" and "has not finished writing" in detail and os.path.exists(PENDING))
    await panel.stop()
    os.remove(os.path.join(STATE, "operation"))

    write_pending(boot="00000000", identifier="00000000000000bb")
    await panel.start()
    phase, detail = await panel.last_update("failed")
    check("a write cut by a restart is failed", phase == "failed" and "interrupted while slot B was written" in detail and not os.path.exists(PENDING))
    check("the result keeps the id of the pending record", fields(RESULT).get("id") == "00000000000000bb")
    await panel.stop()

    set_status(booted="A", a=("good", "none", "2026.12.0"), b=("bad", "trial-failed", "2026.12.1"))
    write_pending(identifier="00000000000000cc")
    await panel.start()
    phase, detail = await panel.last_update("rolled back")
    check("a failed trial is rolled back", phase == "rolled back" and detail == "2026.12.1 failed its trial on this panel; 2026.12.0 runs again")
    check("the rolled back version is held", fields(HOLD) == {"version": "2026.12.1", "reason": "it failed its trial on this panel"})
    shown = ui_update()
    check("the UI gets the roll back with its result id", shown["state"] == "rolled back" and shown["version"] == "2026.12.1" and shown["result_id"] == "00000000000000cc" and shown["progress"] is None)
    check("a roll back is an incident", await panel.wait(lambda: incident("update_rolled_back"), 5))
    check("the update entity names the roll back", await panel.wait(lambda: "**Last update rolled back:**" in panel.states[update_key].release_summary, 5))

    clear_logs()
    os.remove(HOLD)
    previous = panel.entities["Previous version"].key
    panel.client.button_command(previous)
    phase, detail = await panel.last_update("refused")
    check("Previous version refuses a bad slot", phase == "refused" and "needs slot B to be good" in detail and "wallview-ab" not in read(CALLS))

    set_status(booted="A", a=("good", "none", "2026.12.0"), b=("good", "none", "2026.11.0"))
    open(os.path.join(STATE, "ab-fails"), "w").close()
    panel.client.button_command(previous)
    phase, detail = await panel.last_update("failed")
    check("a failed slot switch is reported and undone", phase == "failed" and "primary slot" in detail and not os.path.exists(PENDING) and read(CALLS).count("wallview-boot") == 2)

    clear_logs()
    os.remove(os.path.join(STATE, "ab-fails"))
    panel.client.button_command(previous)
    await panel.wait(lambda: "reboot" in read(CALLS), 15)
    calls = [line.strip() for line in read(CALLS).splitlines()]
    check("Previous version holds reboots, switches the slot and restarts", calls[:2] == ["wallview-boot hold 900", "wallview-ab set-primary B"] and calls[-1] == "reboot")
    check("Previous version records its pending switch", pending_is({"kind": "previous", "version": "2026.11.0", "from": "2026.12.0", "slot": "B"}))
    await panel.stop()

    os.remove(PENDING)
    set_running("2026.11.0")
    set_status(booted="B", switched=1, a=("bad", "trial-failed", "2026.12.0"), b=("good", "none", "2026.11.0"))
    await panel.start()
    phase, detail = await panel.last_update("rolled back")
    stored = fields(RESULT)
    check("a switch by golden is reported once", phase == "rolled back" and "switched" in detail and read(SWITCHED).strip() == "B")
    await panel.stop()
    await panel.start()
    await asyncio.sleep(3)
    check("the same switch is not reported again", fields(RESULT).get("id") == stored.get("id"))
    await panel.wait(lambda: panel.event("rolled back").get("result_id") == stored.get("id"), 5)
    check("a stored result is sent again as a repeat", panel.event("rolled back").get("repeat") == "true")
    await panel.stop()
    set_status(booted="B", a=("bad", "trial-failed", "2026.12.0"), b=("good", "none", "2026.11.0"))
    await panel.start()
    await asyncio.sleep(3)
    check("the golden switch marker is removed once the flag is cleared", not os.path.exists(SWITCHED))
    await panel.stop()

    failed = [name for name, passed in results if not passed]
    for name, passed in results:
        print(("PASS " if passed else "FAIL ") + name)
    sys.exit(1 if failed else 0)


asyncio.run(main())

import asyncio
import hashlib
import json
import os
import socket
import subprocess
import sys
import time

from aioesphomeapi import APIClient, UpdateCommand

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
RADIO_FLASH = "/data/wallview/radio-flash"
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


def incident(kind, detail=""):
    for place in INCIDENT_PLACES:
        if os.path.isfile(place) and any(f"kind={kind}" in line and detail in line for line in read(place).splitlines()):
            return True
        for directory, _, names in os.walk(place):
            if any(f"kind={kind}" in text and detail in text for text in (read(os.path.join(directory, name)) for name in names)):
                return True
    return False


def boot_id():
    return read("/proc/sys/kernel/random/boot_id").strip()[:8]


def pending_is(expected):
    record = fields(PENDING)
    identifier = record.pop("id", "")
    boot = record.pop("boot", "")
    record.pop("requested", None)
    return record == expected and len(identifier) == 16 and boot == boot_id()


def write_pending(slot="B", boot="00000000", identifier="00000000000000aa"):
    with open(PENDING, "w") as file:
        file.write(f"kind=install\nversion=2026.12.1\nfrom=2026.12.0\nslot={slot}\nid={identifier}\nboot={boot}\n")


def ui_state():
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
        client.settimeout(5)
        client.connect("/run/wallview/ui.sock")
        return json.loads(client.makefile("rb").readline())


def ui_update():
    return ui_state()["update"]


def restarts():
    return read(CALLS).splitlines().count("reboot ")


def pending_refusals():
    return read(os.path.join(WORK, "agent.log")).count("operation refused: An OS change is pending")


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
        self.agent = subprocess.Popen([AGENT], stdout=log, stderr=subprocess.STDOUT, env={**os.environ, "LD_PRELOAD": os.path.join(WORK, "fault.so")})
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
        self.client = APIClient("127.0.0.1", 6053, None)
        await self.client.connect(login=True)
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
        if phase in ("installing", "unknown"):
            return await self.last_update(phase, timeout)
        await self.wait(lambda: fields(RESULT).get("id") != before, timeout)
        return await self.last_update(phase, timeout, fields(RESULT).get("reason"))


async def recover_records(panel, check):
    set_running("2026.12.0")
    set_status(b=("bad", "trial-failed", "2026.11.0"))
    write_pending()
    with open(RESULT, "w") as file:
        file.write("result=refused\nversion=2026.12.1\nreason=pre-install refused\nid=00000000000000aa\n")
    await panel.start()
    await panel.wait(lambda: not os.path.exists(PENDING) and panel.text(LAST_UPDATE), 5)
    check("a stored refusal wins over a stale trial failure", fields(RESULT).get("result") == "refused" and not os.path.exists(PENDING)
          and not os.path.exists(HOLD) and panel.text(LAST_UPDATE) == "refused" and not incident("update_rolled_back"))
    check("recovery repeats the saved refusal with its id", await panel.wait(lambda: panel.event("refused").get("repeat") == "true", 5)
          and panel.event("refused").get("result_id") == "00000000000000aa")
    await panel.stop()
    set_status()
    for broken, identifier in [("unreadable", "00000000000000ab"), ("invalid", "00000000000000ac")]:
        clear_logs()
        if broken == "unreadable":
            os.mkdir(PENDING)
        else:
            with open(PENDING, "w") as file:
                file.write("kind=install\n")
        before = read(RESULT)
        await panel.start()
        await panel.wait(lambda: panel.text(LAST_UPDATE), 5)
        panel.client.button_command(PREVIOUS_VERSION)
        await asyncio.sleep(0.5)
        check(f"an {broken} pending record blocks changes and earlier results", panel.text(LAST_UPDATE) == "unknown"
              and read(RESULT) == before and not panel.events and "wallview-ab" not in read(CALLS) and "reboot" not in read(CALLS))
        if os.path.isdir(PENDING):
            os.rmdir(PENDING)
        write_pending(identifier=identifier)
        check(f"the watcher retries the {broken} record with its own id", await panel.wait(lambda: not os.path.exists(PENDING)
              and fields(RESULT).get("id") == identifier and fields(RESULT).get("result") == "failed", 10))
        await panel.stop()
    set_status(switched=1, b=("bad", "trial-failed", "2026.12.1"))
    write_pending(boot=boot_id(), identifier="00000000000000ad")
    with open(REFUSAL, "w") as file:
        file.write("pre-install refused")
    with open(RESULT, "w") as file:
        file.write("result=good\nversion=2026.12.1\nreason=\nid=00000000000000ad\nhold_version=2026.12.0\nhold_reason=left\nswitched=A\n")
    await panel.start()
    check("recovery finishes the saved hold and switch before clearing pending", await panel.wait(lambda: not os.path.exists(PENDING))
          and fields(HOLD) == {"version": "2026.12.0", "reason": "left"} and read(SWITCHED).strip() == "A" and fields(RESULT).get("result") == "good")
    await panel.stop()
    for path in (PENDING, RESULT, HOLD, SWITCHED, REFUSAL):
        if os.path.exists(path):
            os.remove(path)


async def recover_switch(panel, check):
    set_status(switched=1)
    original = "00000000000000ae"
    with open(RESULT, "w") as file:
        file.write(f"result=rolled back\nversion=2026.11.0\nreason=switch\nid={original}\nswitched=A\n")
    await panel.start()
    await panel.wait(lambda: os.path.exists(SWITCHED) and panel.events, 5)
    check("a missing switch marker resumes the original id", read(SWITCHED).strip() == "A" and fields(RESULT).get("id") == original
          and panel.events and all(event.get("result_id") == original for event in panel.events))
    await panel.stop()
    os.remove(SWITCHED)
    os.mkdir(SWITCHED)
    await panel.start()
    check("an unreadable switch marker cannot create another id", await panel.wait(lambda: panel.text(LAST_UPDATE) == "unknown", 5)
          and fields(RESULT).get("id") == original)
    os.rmdir(SWITCHED)
    with open(SWITCHED, "w") as file:
        file.write("A\n")
    check("a repaired marker keeps the original id", await panel.wait(lambda: panel.text(LAST_UPDATE) == "rolled back", 10)
          and fields(RESULT).get("id") == original)
    await panel.stop()
    set_status()
    await panel.start()
    check("the cleared flag retires the old switch", await panel.wait(lambda: not os.path.exists(SWITCHED), 5))
    await panel.stop()
    set_status(switched=1)
    os.mkdir(SWITCHED)
    await panel.start()
    await panel.wait(lambda: panel.text(LAST_UPDATE) == "unknown", 5)
    check("the previous id stays hidden while a later switch is uncertain", not panel.events and panel.text(LAST_UPDATE) == "unknown")
    os.rmdir(SWITCHED)
    check("a later switch to the same slot gets a new id", await panel.wait(lambda: os.path.exists(SWITCHED)
          and fields(RESULT).get("id") != original, 10))
    await panel.wait(lambda: panel.event("rolled back").get("result_id") == fields(RESULT).get("id"), 5)
    check("only the new switch id reaches listeners", panel.events and all(event.get("result_id") == fields(RESULT).get("id") for event in panel.events))
    await panel.stop()
    set_status()
    write_pending()
    with open(RESULT, "w") as file:
        file.write("result=refused\nid=00000000000000aa\nswitched=X\n")
    await panel.start()
    await panel.wait(lambda: panel.text(LAST_UPDATE), 5)
    check("invalid matching recovery metadata blocks replay and cleanup", panel.text(LAST_UPDATE) == "unknown" and os.path.exists(PENDING) and not panel.events)
    with open(RESULT, "w") as file:
        file.write("result=invalid\nid=00000000000000af\nswitched=X\n")
    check("a malformed unrelated result cannot strand pending", await panel.wait(lambda: not os.path.exists(PENDING)
          and fields(RESULT).get("id") == "00000000000000aa" and fields(RESULT).get("result") == "failed", 10))
    await panel.stop()


async def recover_write(panel, check):
    set_status()
    set_running("2026.12.0")
    publish("2026.12.1", bundle("2026.12.1"))
    await panel.start()
    update = panel.entities["WallView OS"].key
    panel.client.update_command(key=update, command=UpdateCommand.CHECK)
    await asyncio.sleep(2)
    for action in ("install", "previous"):
        clear_logs()
        before = read(RESULT)
        open("/run/wallview/fail-pending", "w").close()
        if action == "install":
            panel.client.update_command(key=update, command=UpdateCommand.INSTALL)
        else:
            panel.client.button_command(PREVIOUS_VERSION)
        hidden = "/data/wallview/hidden-pending"
        await panel.wait(lambda: os.path.isdir(PENDING), 10)
        await asyncio.sleep(0.5)
        identifier = fields(hidden).get("id")
        check(f"{action} keeps an uncertain write busy", identifier and panel.text(LAST_UPDATE) == "unknown" and read(RESULT) == before)
        if os.path.isdir(PENDING):
            os.rmdir(PENDING)
            os.rename(hidden, PENDING)
        check(f"{action} finishes its original id without a restart", await panel.wait(lambda: not os.path.exists(PENDING)
              and fields(RESULT).get("id") == identifier and fields(RESULT).get("result") == "failed", 8)
              and "wallview-ab" not in read(CALLS) and "reboot" not in read(CALLS) and not any(call["call"] == "install" for call in rauc_calls()))
        if os.path.isfile(PENDING):
            os.remove(PENDING)
    await panel.stop()


async def recover_history(panel, check):
    set_status(b=("bad", "none", "2026.11.0"))
    for path in (RESULT, SWITCHED):
        for record in (RESULT, SWITCHED):
            if os.path.exists(record):
                os.remove(record)
        with open(path, "w") as file:
            file.write("id=0123456789abcdef\n" if path == RESULT else "\n")
        await panel.start()
        await panel.wait(lambda: panel.text(LAST_UPDATE), 5)
        check(f"damaged history at {path} is not replayed", not panel.events)
        panel.client.button_command(PREVIOUS_VERSION)
        check(f"damaged history at {path} permits a fresh command", await panel.wait(lambda: panel.text(LAST_UPDATE) == "refused"
              and "needs slot B" in (panel.text(LAST_UPDATE_DETAIL) or ""), 4) and not os.path.exists(SWITCHED))
        await panel.stop()


async def recover_retirement(panel, check):
    for intent in (True, False):
        set_status()
        identifier = "00000000000000b1" if intent else "00000000000000b2"
        write_pending(identifier=identifier)
        with open(RESULT, "w") as file:
            file.write(f"result=good\nversion=2026.12.1\nreason=\nid={identifier}\nhold_version=2026.12.0\nhold_reason=left\n")
            if intent:
                file.write("switched=A\n")
        if not intent:
            os.remove(SWITCHED)
            os.mkdir(SWITCHED)
        await panel.start()
        if not intent:
            await panel.wait(lambda: panel.text(LAST_UPDATE), 4)
            check("failed marker retirement keeps pending and hides the result", panel.text(LAST_UPDATE) == "unknown"
                  and os.path.exists(PENDING) and not panel.events)
            os.rmdir(SWITCHED)
            with open(SWITCHED, "w") as file:
                file.write("A\n")
        await panel.wait(lambda: panel.event("good"), 10)
        check(f"clear boot retires the marker before replay with intent {intent}", not os.path.exists(SWITCHED) and not os.path.exists(PENDING)
              and fields(HOLD) == {"version": "2026.12.0", "reason": "left"} and panel.events
              and all(event.get("result_id") == identifier for event in panel.events))
        await panel.stop()
        set_status(switched=1)
        await panel.start()
        await panel.wait(lambda: panel.events, 5)
        fresh = fields(RESULT).get("id")
        check(f"the next same-slot switch after intent {intent} reaches every listener", fresh and fresh != identifier and panel.events
              and all(event.get("result_id") == fresh for event in panel.events) and read(SWITCHED).strip() == "A"
              and fields(HOLD) == {"version": "2026.12.0", "reason": "left"})
        await panel.stop()


async def restart_guards(panel, check):
    set_status()
    set_running("2026.12.0")
    clear_logs()
    operation = os.path.join(STATE, "operation")
    with open(operation, "w") as file:
        file.write("installing")
    await panel.start()
    restart = panel.entities["Restart"].key
    panel.client.button_command(restart)
    await panel.wait(lambda: ui_state().get("operation_refusal") or "reboot" in read(CALLS), 4)
    reason = ui_state().get("operation_refusal")
    sensor = panel.entities.get("Operation refusal")
    check("manual restart refuses live RAUC without a pending file", "reboot" not in read(CALLS) and reason and "RAUC" in reason)
    check("Home Assistant and the UI receive the same refusal", sensor and await panel.wait(lambda: panel.text(sensor.key) == reason, 4))
    os.remove(operation)
    await asyncio.sleep(0.5)
    check("a refused restart is never queued", "reboot" not in read(CALLS))
    clear_logs()
    with open(operation, "w") as file:
        file.write("unavailable")
    panel.client.button_command(restart)
    check("an unreadable operation blocks a restart", await panel.wait(lambda: "system bus" in (ui_state().get("operation_refusal") or ""), 4))
    os.remove(operation)
    trial = "/data/wallview/network-pending"
    with open(trial, "w") as file:
        file.write(f"{boot_id()} {int(time.clock_gettime(time.CLOCK_BOOTTIME))}\n")
    panel.client.button_command(PREVIOUS_VERSION)
    check("a network trial blocks a slot switch", await panel.wait(lambda: "network trial" in (ui_state().get("operation_refusal") or ""), 4)
          and "wallview-ab" not in read(CALLS))
    os.remove(trial)
    os.mkdir(trial)
    panel.client.button_command(restart)
    check("an unreadable trial gives a recovery route", await panel.wait(lambda: "network-pending" in (ui_state().get("operation_refusal") or ""), 4))
    os.rmdir(trial)
    with open(trial, "w") as file:
        file.write("00000000 0\n")
    with open(RADIO_FLASH, "w") as file:
        file.write("zigbee_ncp zigbee-coordinator\n")
    supervisor = "/run/wallview/no-reboot"
    with open(supervisor, "w") as file:
        file.write(str(int(time.clock_gettime(time.CLOCK_BOOTTIME)) + 60))
    panel.client.button_command(restart)
    check("maintenance holds block manual restart", await panel.wait(lambda: "maintenance" in (ui_state().get("operation_refusal") or ""), 4)
          and "reboot" not in read(CALLS))
    os.remove(supervisor)
    panel.client.button_command(restart)
    check("a fresh restart succeeds when idle although a radio flash record is left", await panel.wait(lambda: restarts() == 1, 4)
          and read(RADIO_FLASH) == "zigbee_ncp zigbee-coordinator\n")
    check("a previous boot cannot strand a network trial", not os.path.exists(trial))
    panel.client.button_command(PREVIOUS_VERSION)
    check("an accepted restart blocks a later slot switch", await panel.wait(lambda: "restart" in (ui_state().get("operation_refusal") or ""), 4)
          and "wallview-ab" not in read(CALLS))
    await panel.stop()
    os.remove(RADIO_FLASH)
    if os.path.exists(PENDING):
        os.remove(PENDING)


async def lost_reply_trial(panel, check):
    clear_logs()
    set_running("2026.12.0")
    set_status()
    publish("2026.12.1", bundle("2026.12.1", "lost-reply=1\n"))
    await panel.start()
    await panel.install("unknown")
    identifier = fields(PENDING).get("id")
    check("a lost reply leaves the original install pending", identifier and panel.text(LAST_UPDATE) == "unknown")
    phase, detail = await panel.last_update("installing", 20)
    check("the completed write waits for a verified restart", phase == "installing" and "next restart" in detail and "Press Restart" in detail
          and fields(STATUS).get("primary") == "B" and fields(STATUS).get("slot_b_status") == "trial"
          and "wallview-boot release" in read(CALLS) and "reboot" not in read(CALLS))
    restart = panel.entities["Restart"].key
    written = read(STATUS)
    with open(STATUS, "w") as file:
        file.write(written.replace("record=valid", "record=invalid"))
    panel.client.button_command(restart)
    check("an uncertain slot state still refuses a restart", await panel.wait(
        lambda: "OS change is pending" in (ui_state().get("operation_refusal") or ""), 4) and restarts() == 0)
    with open(STATUS, "w") as file:
        file.write(written)
    for action in ("install", "previous"):
        before = pending_refusals()
        if action == "install":
            panel.client.update_command(key=panel.entities["WallView OS"].key, command=UpdateCommand.INSTALL)
        else:
            panel.client.button_command(PREVIOUS_VERSION)
        check(f"the waiting trial refuses {action}", await panel.wait(lambda: pending_refusals() == before + 1, 4)
              and "wallview-ab" not in read(CALLS))
    check("refused requests leave the pending trial alone", fields(PENDING).get("id") == identifier
          and restarts() == 0 and len([call for call in rauc_calls() if call["call"] == "install"]) == 1)
    before = pending_refusals()
    panel.client.button_command(restart)
    check("the agent that lost the reply accepts the restart that starts the trial", await panel.wait(lambda: restarts() == 1, 4)
          and pending_refusals() == before)
    check("the accepted restart keeps the pending id", fields(PENDING).get("id") == identifier)
    check("the accepted restart clears the refusal on the UI socket", await panel.wait(lambda: ui_state().get("operation_refusal") is None, 4))
    await panel.stop()
    set_running("2026.12.1")
    set_status(booted="B", b=("trial", "none", "2026.12.1"))
    await panel.start()
    phase, _ = await panel.last_update("verifying")
    check("an operator restart verifies the same trial", phase == "verifying" and fields(PENDING).get("id") == identifier)
    set_status(booted="B", b=("good", "none", "2026.12.1"))
    phase, _ = await panel.last_update("good", 20)
    check("the trial finishes once without a queued restart", phase == "good" and fields(RESULT).get("id") == identifier
          and not os.path.exists(PENDING) and restarts() == 1
          and len([call for call in rauc_calls() if call["call"] == "install"]) == 1)
    await panel.stop()


async def recover_writer(panel, check):
    operation = os.path.join(STATE, "operation")
    identity = os.path.join(WORK, "boot-id")
    original = read(identity)
    set_running("2026.12.0")
    for mode in ("empty", "unreadable", "queued"):
        clear_logs()
        set_status(b=("bad", "trial-failed", "2026.11.0"))
        write_pending(boot="" if mode == "empty" else boot_id(), identifier="00000000000000da")
        if mode == "queued":
            with open(PENDING, "a") as file:
                file.write(f"requested={int(time.clock_gettime(time.CLOCK_BOOTTIME))}\n")
        else:
            with open(operation, "w") as file:
                file.write("installing")
        if mode == "unreadable":
            open(identity, "w").close()
        before = read(RESULT)
        await panel.start()
        check(f"{mode} keeps stale trial failure pending", await panel.wait(lambda: panel.text(LAST_UPDATE) == "unknown", 8)
              and os.path.exists(PENDING) and read(RESULT) == before and not os.path.exists(HOLD))
        if mode == "queued":
            with open(operation, "w") as file:
                file.write("installing")
            await asyncio.sleep(6)
        if mode == "unreadable":
            with open(identity, "w") as file:
                file.write(original)
        if mode == "empty":
            with open(REFUSAL, "w") as file:
                file.write("unattributed refusal")
        set_status(primary="B", b=("trial", "none", "2026.12.1"))
        os.remove(operation)
        check(f"{mode} waits for the fresh trial without a restart", await panel.wait(lambda: panel.text(LAST_UPDATE) == "installing", 12)
              and fields(PENDING).get("id") == "00000000000000da" and read(RESULT) == before and not os.path.exists(HOLD)
              and "wallview-boot release" in read(CALLS) and "reboot" not in read(CALLS))
        await panel.stop()
        if os.path.exists(REFUSAL):
            os.remove(REFUSAL)


async def recover_idle_refusal(panel, check):
    operation = os.path.join(STATE, "operation")
    identity = os.path.join(WORK, "boot-id")
    original = read(identity)
    set_running("2026.12.0")
    for number, mode in enumerate(("matched", "missing", "retry", "unreadable", "same-version"), start=0xdb):
        identifier = f"{number:016x}"
        clear_logs()
        old_version = "2026.12.1" if mode in ("matched", "same-version") else "2026.11.0"
        set_status(b=("bad", "trial-failed", old_version))
        write_pending(boot="" if mode == "missing" else boot_id(), identifier=identifier)
        with open(operation, "w") as file:
            file.write("installing")
        if mode in ("retry", "unreadable"):
            open(identity, "w").close()
        await panel.start()
        check(f"{mode} observes the busy installer before idle", await panel.wait(lambda: panel.text(LAST_UPDATE) == "unknown"
              and "wallview-boot hold 900" in read(CALLS), 8) and fields(PENDING).get("id") == identifier)
        if mode in ("matched", "same-version"):
            open(identity, "w").close()
        if mode != "same-version":
            with open(REFUSAL, "w") as file:
                file.write("pre-install refused")
        os.remove(operation)
        check(f"{mode} reaches idle with the previous trial failure unchanged",
              await panel.wait(lambda: "wallview-boot release" in read(CALLS), 12)
              and fields(STATUS).get("slot_b_version") == old_version and fields(STATUS).get("slot_b_reason") == "trial-failed")
        if mode == "matched":
            check("the confirmed boot still identifies the refusal while its id is unreadable", await panel.wait(
                lambda: fields(RESULT).get("id") == identifier and fields(RESULT).get("result") == "refused", 3))
        if mode in ("retry", "unreadable"):
            check(f"{mode} waits for another identity read", await panel.wait(
                lambda: "boot id" in (panel.text(LAST_UPDATE_DETAIL) or ""), 3) and fields(PENDING).get("id") == identifier)
        if mode in ("matched", "retry"):
            with open(identity, "w") as file:
                file.write(original)
        expected = "failed" if mode in ("missing", "unreadable", "same-version") else "refused"
        phase, detail = await panel.last_update(expected, 12)
        reason = "trial failure" in detail if expected == "failed" else detail == "pre-install refused"
        result = fields(RESULT)
        check(f"{mode} settles the original request without borrowing an old verdict", phase == expected and reason
              and result.get("result") == expected and result.get("id") == identifier and result.get("version") == "2026.12.1"
              and not os.path.exists(PENDING) and not os.path.exists(HOLD) and not incident("update_rolled_back")
              and not panel.event("rolled back") and "reboot" not in read(CALLS))
        await panel.stop()
        if mode in ("unreadable", "same-version"):
            with open(identity, "w") as file:
                file.write(original)
        if mode != "same-version":
            os.remove(REFUSAL)


async def main():
    results = []

    def check(name, passed):
        results.append((name, bool(passed)))

    panel = Panel()
    await restart_guards(panel, check)
    await lost_reply_trial(panel, check)
    await recover_records(panel, check)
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
    check("a failed update is an incident", await panel.wait(lambda: incident("update_failed", "SHA-256"), 5))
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
    set_status(b=("bad", "trial-failed", "2026.12.1"))
    publish("2026.12.1", bundle("2026.12.1", "lost-reply=1\nrefuse=try again later\n"))
    await panel.install("unknown")
    check("a lost reply keeps the original pending id while writing", await panel.wait(lambda: panel.text(LAST_UPDATE) == "unknown" and os.path.exists(PENDING)))
    pending_id = fields(PENDING).get("id")
    phase, detail = await panel.last_update("refused")
    check("after idle the refusal belongs to that install", phase == "refused" and detail == "try again later" and fields(RESULT).get("id") == pending_id and not os.path.exists(PENDING))
    check("a lost reply does not repeat the install or reboot", len([call for call in rauc_calls() if call["call"] == "install"]) == 1 and "reboot" not in read(CALLS))

    clear_logs()
    publish("2026.12.1", bundle("2026.12.1", "lost-reply=1\nfail=failed before writing\n"))
    await panel.install("unknown")
    pending_id = fields(PENDING).get("id")
    phase, detail = await panel.last_update("failed")
    installs = [call for call in rauc_calls() if call["call"] == "install"]
    check("the retry clears the previous refusal before calling RAUC once", len(installs) == 1 and not installs[0]["refusal_present"])
    check("a live same-version retry cannot roll back before reboot", pending_id and phase == "failed" and "trial failure" in detail
          and fields(RESULT).get("id") == pending_id and fields(RESULT).get("result") == "failed"
          and not os.path.exists(PENDING) and not os.path.exists(HOLD) and not incident("update_rolled_back")
          and not panel.event("rolled back") and "reboot" not in read(CALLS))

    clear_logs()
    set_status()
    content = bundle("2026.12.1")
    publish("2026.12.1", content)
    with open(RADIO_FLASH, "w") as file:
        file.write("zigbee_ncp zigbee-coordinator\n")
    update_key = panel.entities["WallView OS"].key
    panel.history = {}
    await panel.install("installing", 60)
    await panel.wait(lambda: "reboot" in read(CALLS) and "starts at the next restart" in (panel.text(LAST_UPDATE_DETAIL) or ""), 60)
    progress = [state.progress for state in panel.history.get(update_key, []) if state.in_progress and state.has_progress]
    check("progress rises from the download through the write", progress and min(progress) <= 45 < max(progress) <= 90 and progress == sorted(progress))
    installs = [call for call in rauc_calls() if call["call"] == "install"]
    check("a left radio flash record does not block an install", len(installs) == 1 and os.path.exists(RADIO_FLASH))
    check("RAUC installs with the manifest hash it reported", len(installs) == 1 and installs[0]["manifest_hash"] == hashlib.sha256(content).hexdigest())
    check("an old refusal is removed before the install", installs and not installs[0]["refusal_present"])
    check("the pending record names the target slot", pending_is({"kind": "install", "version": "2026.12.1", "from": "2026.12.0", "slot": "B"}))
    calls = read(CALLS)
    check("the agent releases the hold, logs the shutdown and restarts", "wallview-boot release" in calls and "wallview-log shutdown --by update update to 2026.12.1" in calls and "reboot" in calls.split("wallview-log")[-1])
    check("the update shows the restart that is due", panel.text(LAST_UPDATE) == "installing" and "2026.12.1 starts at the next restart" in panel.text(LAST_UPDATE_DETAIL))
    shown = ui_update()
    check("the UI gets the restart that is due with the new version", shown["state"] == "installing" and shown["version"] == "2026.12.1" and shown["result_id"] is None)
    await panel.stop()
    os.remove(RADIO_FLASH)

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

    await recover_writer(panel, check)
    await recover_idle_refusal(panel, check)
    set_running("2026.12.0")
    operation = os.path.join(STATE, "operation")
    for old, probe in [("good", "installing"), ("bad", "unavailable")]:
        clear_logs()
        set_status(b=(old, "trial-failed" if old == "bad" else "none", "2026.11.0"))
        write_pending(boot=boot_id())
        before = read(RESULT)
        with open(operation, "w") as file:
            file.write(probe)
        await panel.start()
        phase, detail = await panel.last_update("unknown")
        check(f"RAUC {probe} defers the old {old} slot", phase == "unknown" and read(RESULT) == before and not os.path.exists(HOLD) and os.path.exists(PENDING))
        check(f"RAUC {probe} holds supervisor restarts", await panel.wait(lambda: "wallview-boot hold 900" in read(CALLS)))
        panel.client.button_command(panel.entities["Restart"].key)
        check("a pending install blocks manual restart", await panel.wait(lambda: "OS change" in (ui_state().get("operation_refusal") or ""), 4)
              and "reboot" not in read(CALLS))
        if old == "good":
            set_status(primary="B", b=("trial", "none", "2026.12.1"))
            os.remove(operation)
            phase, detail = await panel.last_update("installing")
            check("idle reads the new trial state without restarting", phase == "installing" and "next restart" in detail and "reboot" not in read(CALLS) and os.path.exists(PENDING))
            panel.client.button_command(panel.entities["Restart"].key)
            check("a fresh agent accepts the restart that starts the trial", await panel.wait(lambda: restarts() == 1, 4)
                  and fields(PENDING).get("id") == "00000000000000aa")
        else:
            with open(REFUSAL, "w") as file:
                file.write("pre-install refused")
            os.remove(operation)
            phase, detail = await panel.last_update("refused")
            check("a recovered bus reports the refusal instead of an old rollback", phase == "refused" and detail == "pre-install refused" and fields(RESULT).get("id") == "00000000000000aa" and not os.path.exists(HOLD))
            os.remove(REFUSAL)
        check(f"RAUC idle releases the hold after {probe}", "wallview-boot release" in read(CALLS))
        await panel.stop()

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

    clear_logs()
    set_status(booted="A", switched=1, a=("good", "none", "2026.12.0"), b=("bad", "trial-failed", "2026.12.1"))
    write_pending(boot=f"{int(boot_id(), 16) ^ 1:08x}", identifier="00000000000000cc")
    for path in (HOLD, RESULT, SWITCHED):
        os.mkdir(path + ".new")
        await panel.start()
        await panel.wait(lambda: panel.text(LAST_UPDATE) in ("unknown", "rolled back"), 5)
        check(f"pending survives a failed write to {path}", fields(PENDING).get("id") == "00000000000000cc")
        check(f"no premature incident or result for {path}", not incident("update_rolled_back") and not panel.events)
        panel.client.button_command(panel.entities["Check for updates"].key)
        check(f"the hold survives a manual check during recovery of {path}", await panel.wait(
            lambda: "held" in panel.states[update_key].release_summary and panel.states[update_key].latest_version == "2026.12.0", 4))
        if path != SWITCHED:
            await panel.stop()
        os.rmdir(path + ".new")
    phase, detail = await panel.last_update("rolled back", 20)
    check("retry finishes all records once without another install or restart", not os.path.exists(PENDING)
          and fields(RESULT).get("id") == "00000000000000cc" and read(SWITCHED).strip() == "A"
          and not rauc_calls() and "reboot" not in read(CALLS))
    check("a failed trial is rolled back", phase == "rolled back" and detail == "2026.12.1 failed its trial on this panel; 2026.12.0 runs again")
    check("the rolled back version is held", fields(HOLD) == {"version": "2026.12.1", "reason": "it failed its trial on this panel"})
    shown = ui_update()
    check("the UI gets the roll back with its result id", shown["state"] == "rolled back" and shown["version"] == "2026.12.1" and shown["result_id"] == "00000000000000cc" and shown["progress"] is None)
    check("a roll back is an incident", await panel.wait(lambda: incident("update_rolled_back"), 5))
    check("the update entity names the roll back", await panel.wait(lambda: "**Last update rolled back:**" in panel.states[update_key].release_summary, 5))

    clear_logs()
    if os.path.exists(HOLD):
        os.remove(HOLD)
    previous = panel.entities["Previous version"].key
    panel.client.button_command(previous)
    phase, detail = await panel.last_update("refused")
    check("Previous version refuses a bad slot", phase == "refused" and "needs slot B to be good" in detail and "wallview-ab" not in read(CALLS))

    set_status(booted="A", a=("good", "none", "2026.12.0"), b=("good", "none", "2026.11.0"))
    open(os.path.join(STATE, "ab-fails"), "w").close()
    os.mkdir(RESULT + ".new")
    panel.client.button_command(previous)
    await panel.wait(lambda: "wallview-boot release" in read(CALLS) and panel.text(LAST_UPDATE) in ("unknown", "failed"))
    switch_id = fields(PENDING).get("id")
    os.rmdir(RESULT + ".new")
    phase, detail = await panel.last_update("failed")
    check("retry records the original switch failure without switching twice", switch_id and fields(RESULT).get("id") == switch_id
          and read(CALLS).count("wallview-ab set-primary") == 1)
    check("a failed slot switch is reported and undone", phase == "failed" and "primary slot" in detail and not os.path.exists(PENDING) and read(CALLS).count("wallview-boot") == 2)

    clear_logs()
    os.remove(os.path.join(STATE, "ab-fails"))
    reboot_fails = os.path.join(STATE, "reboot-fails")
    open(reboot_fails, "w").close()
    with open(RADIO_FLASH, "w") as file:
        file.write("zigbee_ncp")
    panel.client.button_command(previous)
    await panel.wait(lambda: "reboot" in read(CALLS), 15)
    calls = [line.strip() for line in read(CALLS).splitlines()]
    check("Previous version holds reboots, switches the slot and restarts", calls[:2] == ["wallview-boot hold 900", "wallview-ab set-primary B"] and calls[-1] == "reboot")
    check("a malformed radio flash record does not block Previous version", "wallview-ab set-primary B" in calls and read(RADIO_FLASH) == "zigbee_ncp")
    check("Previous version records its pending switch", pending_is({"kind": "previous", "version": "2026.11.0", "from": "2026.12.0", "slot": "B"}))
    switch_id = fields(PENDING).get("id")
    await panel.wait(lambda: "Press Restart" in (panel.text(LAST_UPDATE_DETAIL) or ""), 5)
    os.remove(reboot_fails)
    set_status(primary="B", b=("trial", "none", "2026.11.0"))
    panel.client.button_command(panel.entities["Restart"].key)
    check("Restart finishes a switch whose own restart failed", await panel.wait(lambda: restarts() == 2, 4)
          and fields(PENDING).get("id") == switch_id)
    await panel.stop()
    os.remove(RADIO_FLASH)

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

    await recover_switch(panel, check)
    await recover_write(panel, check)
    await recover_history(panel, check)
    await recover_retirement(panel, check)

    failed = [name for name, passed in results if not passed]
    for name, passed in results:
        print(("PASS " if passed else "FAIL ") + name)
    sys.exit(1 if failed else 0)


asyncio.run(main())

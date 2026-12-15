import asyncio
import base64
import json
import os
import socket
import sys
import time

from aioesphomeapi import APIClient, EntityCategory

SOCKET = "/run/wallview/ui.sock"
SETTINGS = "/data/wallview/screensaver"
ZERO = base64.b64encode(bytes(32)).decode()
STUBS = os.environ["STUBS"]
AGENT_LOG = os.environ["AGENT_LOG"]
results = []


def check(name, ok, detail=""):
    results.append(bool(ok))
    print(("PASS " if ok else "FAIL ") + name + ("" if ok else f": {detail}"), flush=True)


def read(path):
    try:
        with open(path) as file:
            return file.read()
    except FileNotFoundError:
        return ""


def stored():
    return dict(line.split("=", 1) for line in read(SETTINGS).splitlines() if "=" in line)


class Ui:
    def __init__(self):
        self.client = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.client.connect(SOCKET)
        self.reader = self.client.makefile("rb")
        self.state = None

    def style_is(self, style, timeout=3.0):
        deadline = time.monotonic() + timeout
        while self.style() != style:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                return False
            self.client.settimeout(remaining)
            try:
                line = self.reader.readline()
            except OSError:
                self.reader = self.client.makefile("rb")
                return False
            if not line:
                return False
            state = json.loads(line)
            if state["type"] == "state":
                self.state = state
        return True

    def style(self):
        return None if self.state is None else self.state["display"].get("clock_style")

    def close(self):
        self.client.close()


class HomeAssistant:
    def __init__(self, api, entities):
        self.api = api
        self.entities = {entity.object_id: entity for entity in entities}
        self.states = {}
        self.updates = {}
        api.subscribe_states(self.received)

    def received(self, state):
        self.states[state.key] = state
        self.updates[state.key] = self.updates.get(state.key, 0) + 1

    def value(self, name):
        state = self.states.get(self.entities[name].key)
        return None if state is None else state.state

    def sent(self, name):
        return self.updates.get(self.entities[name].key, 0)

    def choose(self, name, label):
        self.api.select_command(self.entities[name].key, label)


async def until(name, condition, timeout=3.0, detail=lambda: ""):
    deadline = time.monotonic() + timeout
    while not condition() and time.monotonic() < deadline:
        await asyncio.sleep(0.05)
    check(name, condition(), detail())


async def never(name, condition, seconds, detail=lambda: ""):
    deadline = time.monotonic() + seconds
    happened = False
    while time.monotonic() < deadline and not happened:
        happened = condition()
        await asyncio.sleep(0.05)
    check(name, not happened, detail())


async def session(key):
    api = APIClient("127.0.0.1", 6053, None, noise_psk=key)
    await api.connect(login=True)
    entities, _ = await api.list_entities_services()
    home_assistant = HomeAssistant(api, entities)
    await until("Home Assistant reads the clock style", lambda: home_assistant.value("clock_style") is not None)
    return api, home_assistant


async def without_a_key(ui):
    api, home_assistant = await session(ZERO)
    select = home_assistant.entities["clock_style"]
    check("the Clock style select offers every face", list(select.options) == ["Digits", "Analog", "Beam", "Split", "Trace", "Ripple"], select.options)
    check("the Clock style select is a configuration entity", select.entity_category == EntityCategory.CONFIG, select.entity_category)
    check("the Clock style select is named Clock style", select.name == "Clock style", select.name)
    check("a new panel shows the digits", home_assistant.value("clock_style") == "Digits", home_assistant.value("clock_style"))
    check("the UI socket says digits", ui.style_is("digits"), ui.style())
    sent = home_assistant.sent("clock_style")
    home_assistant.choose("clock_style", "Analog")
    await until(
        "without an API key a choice is refused and the kept one sent again",
        lambda: home_assistant.sent("clock_style") > sent and home_assistant.value("clock_style") == "Digits",
    )
    await never("and nothing is stored or passed to the UI", lambda: stored().get("style") == "analog" or ui.style_is("analog", 0.05), 1.0, lambda: (stored(), ui.style()))
    key = base64.b64encode(os.urandom(32))
    await api.noise_encryption_set_key(key)
    try:
        await api.disconnect()
    except Exception:
        pass
    with open(f"{STUBS}/key", "w") as file:
        file.write(key.decode())
    return key.decode()


async def chosen(home_assistant, ui):
    screensaver = home_assistant.value("screensaver")
    for choice in home_assistant.entities["clock_style"].options[2:]:
        home_assistant.choose("clock_style", choice)
        await until(f"{choice} is shown and stored", lambda: home_assistant.value("clock_style") == choice and stored().get("style") == choice.lower())
        check(f"the UI socket follows {choice}", ui.style_is(choice.lower()), ui.style())
    home_assistant.choose("clock_style", "Analog")
    await until("choosing Analog is shown by Home Assistant", lambda: home_assistant.value("clock_style") == "Analog", detail=lambda: home_assistant.value("clock_style"))
    check("the UI socket follows at once", ui.style_is("analog"), ui.style())
    await until("the choice is stored", lambda: stored().get("style") == "analog", detail=lambda: read(SETTINGS))
    check("the Screensaver select is not touched", home_assistant.value("screensaver") == screensaver, home_assistant.value("screensaver"))
    sent = home_assistant.sent("clock_style")
    home_assistant.choose("clock_style", "Roman")
    await until(
        "an unknown option is refused and the kept one sent again",
        lambda: home_assistant.sent("clock_style") > sent and home_assistant.value("clock_style") == "Analog",
    )
    check("and the UI keeps the analog clock", ui.style() == "analog", ui.style())
    home_assistant.choose("clock_style", "Digits")
    await until("choosing Digits goes back", lambda: home_assistant.value("clock_style") == "Digits" and stored().get("style") == "digits", detail=lambda: read(SETTINGS))
    check("the UI socket follows back to the digits", ui.style_is("digits"), ui.style())
    home_assistant.choose("clock_style", "Analog")
    await until("Analog is chosen again for the restart", lambda: stored().get("style") == "analog", detail=lambda: read(SETTINGS))


async def choose():
    ui = Ui()
    key = await without_a_key(ui)
    await asyncio.sleep(1)
    api, home_assistant = await session(key)
    await chosen(home_assistant, ui)
    await api.disconnect()
    ui.close()


async def restarted():
    ui = Ui()
    check("a restarted agent keeps the analog clock in the UI", ui.style_is("analog"), ui.style())
    api, home_assistant = await session(read(f"{STUBS}/key").strip())
    check("Home Assistant reads the stored style", home_assistant.value("clock_style") == "Analog", home_assistant.value("clock_style"))
    await api.disconnect()
    ui.close()


async def fallback():
    ui = Ui()
    check("an unknown stored style falls back to the digits in the UI", ui.style_is("digits"), ui.style())
    api, home_assistant = await session(read(f"{STUBS}/key").strip())
    check("Home Assistant reads Digits", home_assistant.value("clock_style") == "Digits", home_assistant.value("clock_style"))
    check("the other stored settings are kept", home_assistant.value("screensaver") == "Off", home_assistant.value("screensaver"))
    check("and the problem is logged", "an unknown clock style" in read(AGENT_LOG), "not in the log")
    await api.disconnect()
    ui.close()


asyncio.run({"choose": choose, "restarted": restarted, "fallback": fallback}[sys.argv[1]]())
sys.exit(0 if results and all(results) else 1)

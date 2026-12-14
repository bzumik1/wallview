import asyncio
import base64
import json
import os
import socket
import sys
import time

from aioesphomeapi import APIClient, EntityCategory, UserServiceArgType

SOCKET = "/run/wallview/ui.sock"
CHOICE = "/data/wallview/language-choice"
LANGUAGE = "/data/wallview/language"
REQUESTED = "esphome.wallview_language_requested"
RESTART = "engine: browser restart pending until the kiosk connects"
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
            return file.read().strip()
    except FileNotFoundError:
        return None


def write(path, value):
    with open(path, "w") as file:
        file.write(f"{value}\n")


def restarts():
    with open(AGENT_LOG, errors="replace") as file:
        return file.read().count(RESTART)


class Ui:
    def __init__(self):
        self.client = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.client.connect(SOCKET)
        self.reader = self.client.makefile("rb")
        self.state = None

    def language_is(self, code, timeout=3.0):
        deadline = time.monotonic() + timeout
        while self.state is None or self.state["panel"].get("language") != code:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                return False
            self.client.settimeout(remaining)
            try:
                line = self.reader.readline()
            except OSError:
                return False
            if not line:
                return False
            state = json.loads(line)
            if state["type"] == "state":
                self.state = state
        return True

    def language(self):
        return None if self.state is None else self.state["panel"].get("language")

    def close(self):
        self.client.close()


class HomeAssistant:
    def __init__(self, api, entities, services):
        self.api = api
        self.entities = {entity.object_id: entity for entity in entities}
        self.services = {service.name: service for service in services}
        self.states = {}
        self.updates = {}
        self.events = []
        api.subscribe_states(self.received)

    def received(self, state):
        self.states[state.key] = state
        self.updates[state.key] = self.updates.get(state.key, 0) + 1

    def listen(self):
        self.api.subscribe_home_assistant_states_and_services(lambda state: None, self.called, lambda entity, attribute: None)

    def called(self, call):
        if call.is_event:
            self.events.append(call.service)

    def value(self):
        state = self.states.get(self.entities["language"].key)
        return None if state is None else state.state

    def sent(self):
        return self.updates.get(self.entities["language"].key, 0)

    def choose(self, label):
        self.api.select_command(self.entities["language"].key, label)

    async def tell(self, tag):
        await self.api.execute_service(self.services["home_assistant_language"], {"language": tag})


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
    entities, services = await api.list_entities_services()
    home_assistant = HomeAssistant(api, entities, services)
    await until("Home Assistant reads the language", lambda: home_assistant.value() is not None)
    return api, home_assistant


def files():
    return read(CHOICE), read(LANGUAGE)


def the_entities(home_assistant):
    select = home_assistant.entities["language"]
    check("the Language select offers Automatic and every language", list(select.options) == ["Automatic", "English", "Čeština"], select.options)
    check("the Language select is a configuration entity", select.entity_category == EntityCategory.CONFIG, select.entity_category)
    action = home_assistant.services.get("home_assistant_language")
    arguments = None if action is None else [(argument.name, argument.type) for argument in action.args]
    check("the home_assistant_language action takes a language string", arguments == [("language", UserServiceArgType.STRING)], arguments)


async def without_a_key(ui):
    api, home_assistant = await session(ZERO)
    the_entities(home_assistant)
    check("a new panel is on Automatic", home_assistant.value() == "Automatic", home_assistant.value())
    check("and writes no language while Home Assistant's is unknown", files() == (None, None), files())
    check("the UI socket says English", ui.language_is("en"), ui.language())
    home_assistant.listen()
    sent = home_assistant.sent()
    home_assistant.choose("Čeština")
    await until("without an API key a choice is refused and the kept one sent again", lambda: home_assistant.sent() > sent and home_assistant.value() == "Automatic")
    await home_assistant.tell("cs")
    await never("without an API key Home Assistant's language is refused", lambda: files() != (None, None), 1.5, files)
    check("a connection without a key is not asked for the language", REQUESTED not in home_assistant.events, home_assistant.events)
    key = base64.b64encode(os.urandom(32))
    await api.noise_encryption_set_key(key)
    try:
        await api.disconnect()
    except Exception:
        pass
    write(f"{STUBS}/key", key.decode())
    return key.decode()


async def automatic(home_assistant, ui):
    home_assistant.listen()
    await until("a keyed connection asks Home Assistant for its language once", lambda: home_assistant.events.count(REQUESTED) == 1, detail=lambda: home_assistant.events)
    before = restarts()
    await home_assistant.tell("cs-CZ")
    await until("Automatic follows Home Assistant's cs-CZ to Czech", lambda: read(LANGUAGE) == "cs_CZ.UTF-8", detail=files)
    check("the UI socket says Czech", ui.language_is("cs"), ui.language())
    await until("the kiosk restarts once", lambda: restarts() == before + 1, detail=restarts)
    await home_assistant.tell("cs")
    await never("the same language again restarts nothing", lambda: restarts() != before + 1, 1.0, restarts)
    await home_assistant.tell("en-GB")
    await until("en-GB is English", lambda: read(LANGUAGE) == "en_US.UTF-8", detail=files)
    check("the UI socket says English again", ui.language_is("en"), ui.language())
    await home_assistant.tell("de")
    await home_assistant.tell("not a tag")
    await never("an unsupported language stays English and a bad tag is refused", lambda: read(LANGUAGE) != "en_US.UTF-8" or restarts() != before + 2, 1.0, lambda: (files(), restarts()))
    check("Automatic is not stored as a choice until it is chosen", read(CHOICE) is None, files())


async def fixed(home_assistant, ui):
    home_assistant.choose("Čeština")
    await until("choosing Čeština stores it and switches to Czech", lambda: files() == ("cs", "cs_CZ.UTF-8") and home_assistant.value() == "Čeština", detail=files)
    check("the UI socket follows the choice", ui.language_is("cs"), ui.language())
    await home_assistant.tell("en")
    await never("a chosen language ignores Home Assistant's", lambda: read(LANGUAGE) != "cs_CZ.UTF-8", 1.0, files)
    home_assistant.choose("Automatic")
    await until("Automatic goes back to Home Assistant's English", lambda: files() == ("automatic", "en_US.UTF-8") and home_assistant.value() == "Automatic", detail=files)
    sent = home_assistant.sent()
    home_assistant.choose("Deutsch")
    await until("an unknown option is refused and the kept one sent again", lambda: home_assistant.sent() > sent and home_assistant.value() == "Automatic")
    home_assistant.choose("Čeština")
    await until("Čeština is chosen again", lambda: files() == ("cs", "cs_CZ.UTF-8"), detail=files)
    write(LANGUAGE, "en_US.UTF-8")


async def choose():
    ui = Ui()
    key = await without_a_key(ui)
    await asyncio.sleep(1)
    api, home_assistant = await session(key)
    await automatic(home_assistant, ui)
    await fixed(home_assistant, ui)
    await api.disconnect()
    ui.close()


async def restarted():
    await until("a restarted agent puts back the chosen language over a hand-written one", lambda: read(LANGUAGE) == "cs_CZ.UTF-8", detail=files)
    ui = Ui()
    check("the UI socket says Czech after the restart", ui.language_is("cs"), ui.language())
    api, home_assistant = await session(read(f"{STUBS}/key"))
    check("Home Assistant reads the stored choice", home_assistant.value() == "Čeština", home_assistant.value())
    await api.disconnect()
    ui.close()


asyncio.run({"choose": choose, "restarted": restarted}[sys.argv[1]]())
sys.exit(0 if results and all(results) else 1)

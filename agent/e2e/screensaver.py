import asyncio
import base64
import json
import os
import struct
import sys
import time

from aioesphomeapi import APIClient, EntityCategory

SOCKET = "/run/wallview/ui.sock"
BACKLIGHT = "/sys/class/backlight/backlight"
SENSOR = "/sys/bus/iio/devices/iio:device0"
INPUT_CLASS = "/sys/class/input/event9"
TOUCHSCREEN = "/dev/input/event9"
SETTINGS = "/data/wallview/screensaver"
MAX_BRIGHTNESS = 1666
FIXED_DUTY = 833
CLOCK_DUTY = 83
FAR = 100
NEAR = 2000
DELAY = 30
ZERO = base64.b64encode(bytes(32)).decode()
STUBS = os.environ["STUBS"]
AGENT_LOG = os.environ["AGENT_LOG"]
EV_SYN = 0
EV_KEY = 1
EV_ABS = 3
BTN_TOUCH = 0x14A
ABS_MT_POSITION_X = 0x35
results = []


def check(name, ok, detail=""):
    results.append(bool(ok))
    print(("PASS " if ok else "FAIL ") + name + ("" if ok else f": {detail}"), flush=True)


def write(path, value):
    with open(path, "w") as file:
        file.write(f"{value}\n")


def read(path):
    try:
        with open(path) as file:
            return file.read().strip()
    except FileNotFoundError:
        return None


def prepare():
    os.makedirs(BACKLIGHT)
    for name, value in {"brightness": FIXED_DUTY, "max_brightness": MAX_BRIGHTNESS, "bl_power": 0, "scale": "linear"}.items():
        write(f"{BACKLIGHT}/{name}", value)
    os.makedirs(SENSOR)
    sensor = {"name": "stk3310", "in_illuminance_raw": 173, "in_illuminance_scale": 0.1, "in_illuminance_integration_time": 0.18944, "in_proximity_raw": FAR}
    for name, value in sensor.items():
        write(f"{SENSOR}/{name}", value)
    os.makedirs(f"{INPUT_CLASS}/device")
    write(f"{INPUT_CLASS}/device/name", "WallView touchscreen")
    os.mkfifo(TOUCHSCREEN)
    write("/run/wallview/time-synced", "")
    write("/data/wallview/timezone", "CET-1CEST,M3.5.0,M10.5.0/3")


def duty():
    return int(read(f"{BACKLIGHT}/brightness"))


def lit():
    return read(f"{BACKLIGHT}/bl_power") == "0"


def log_count(text):
    with open(AGENT_LOG, errors="replace") as file:
        return file.read().count(text)


def proximity(raw):
    write(f"{SENSOR}/in_proximity_raw", raw)


class Touchscreen:
    def __init__(self):
        self.fd = os.open(TOUCHSCREEN, os.O_RDWR)

    def send(self, *events):
        os.write(self.fd, b"".join(struct.pack("qqHHi", 0, 0, kind, code, value) for kind, code, value in events))

    def down(self):
        self.send((EV_KEY, BTN_TOUCH, 1), (EV_SYN, 0, 0))
        self.send((EV_KEY, BTN_TOUCH, 0), (EV_SYN, 0, 0))

    def move(self):
        self.send((EV_ABS, ABS_MT_POSITION_X, 100), (EV_SYN, 0, 0))


class Ui:
    def __init__(self, reader, writer):
        self.reader = reader
        self.writer = writer
        self.state = None

    @classmethod
    async def open(cls):
        reader, writer = await asyncio.open_unix_connection(SOCKET)
        ui = cls(reader, writer)
        await ui.next(5)
        return ui

    async def next(self, timeout):
        line = await asyncio.wait_for(self.reader.readline(), timeout)
        if not line:
            raise EOFError
        self.state = json.loads(line)
        return self.state

    async def sleep_is(self, sleep, timeout=2.0):
        deadline = time.monotonic() + timeout
        while self.state["display"]["sleep"] != sleep:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                return False
            try:
                await self.next(remaining)
            except asyncio.TimeoutError:
                return False
        return True

    def send(self, message):
        self.writer.write(json.dumps(message).encode() + b"\n")

    def screen(self, name):
        self.send({"type": "screen", "name": name})

    def close(self):
        self.writer.close()


class HomeAssistant:
    def __init__(self, api, entities):
        self.api = api
        self.entities = {entity.object_id: entity for entity in entities}
        self.keys = {entity.object_id: entity.key for entity in entities}
        self.states = {}
        api.subscribe_states(lambda state: self.states.__setitem__(state.key, state))

    def value(self, object_id):
        state = self.states.get(self.keys[object_id])
        return None if state is None else state.state

    def missing(self, object_id):
        state = self.states.get(self.keys[object_id])
        return state is not None and getattr(state, "missing_state", False)

    def describe(self):
        names = ["display", "screensaver", "screensaver_delay", "wake_on_presence", "screen"]
        return {name: (self.value(name), self.missing(name)) for name in names}

    async def until(self, name, condition, timeout=4.0):
        deadline = time.monotonic() + timeout
        while not condition() and time.monotonic() < deadline:
            await asyncio.sleep(0.05)
        check(name, condition(), self.describe())


async def until(name, condition, timeout=4.0, detail=lambda: ""):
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
    await home_assistant.until("Home Assistant reads the screensaver", lambda: home_assistant.value("screensaver") is not None)
    return api, home_assistant


def the_entities(home_assistant):
    entities = home_assistant.entities
    select = entities["screensaver"]
    delay = entities["screensaver_delay"]
    check("the Screensaver select offers Off, Black and Clock", list(select.options) == ["Off", "Black", "Clock"], select.options)
    check("the delay runs from 30 to 3600 s in whole seconds", (delay.min_value, delay.max_value, delay.step, delay.unit_of_measurement) == (30, 3600, 1, "s"), delay)
    configuration = [entities[name].entity_category for name in ["screensaver", "screensaver_delay", "wake_on_presence"]]
    check("the three settings are configuration entities", configuration == [EntityCategory.CONFIG] * 3, configuration)
    check("Screen is a diagnostic entity", entities["screen"].entity_category == EntityCategory.DIAGNOSTIC, entities["screen"])


async def without_a_key():
    api, home_assistant = await session(ZERO)
    the_entities(home_assistant)
    await home_assistant.until("the defaults are Clock after 120 s with Wake on presence", lambda: (home_assistant.value("screensaver"), home_assistant.value("screensaver_delay"), home_assistant.value("wake_on_presence")) == ("Clock", 120, True))
    await home_assistant.until("Screen is unknown without a UI", lambda: home_assistant.missing("screen"))
    home_assistant.api.select_command(home_assistant.keys["screensaver"], "Black")
    home_assistant.api.number_command(home_assistant.keys["screensaver_delay"], 45)
    home_assistant.api.switch_command(home_assistant.keys["wake_on_presence"], False)
    await never("without an API key the settings are refused", lambda: home_assistant.value("screensaver") != "Clock" or home_assistant.value("screensaver_delay") != 120 or home_assistant.value("wake_on_presence") is not True, 1.5, home_assistant.describe)
    check("and nothing is stored", read(SETTINGS) is None, read(SETTINGS))
    key = base64.b64encode(os.urandom(32))
    await api.noise_encryption_set_key(key)
    try:
        await api.disconnect()
    except Exception:
        pass
    write(f"{STUBS}/key", key.decode())
    return key.decode()


async def black_without_a_ui(home_assistant, touchscreen):
    home_assistant.api.number_command(home_assistant.keys["screensaver_delay"], DELAY)
    await home_assistant.until("the delay is set to 30 s", lambda: home_assistant.value("screensaver_delay") == DELAY)
    check("the settings are stored", read(SETTINGS) == "mode=clock\ndelay=30\nwake_on_presence=on", read(SETTINGS))
    for value in [29, 3601]:
        home_assistant.api.number_command(home_assistant.keys["screensaver_delay"], value)
    await never("a delay outside 30 to 3600 s is refused", lambda: home_assistant.value("screensaver_delay") != DELAY, 1)
    await until("the agent reads the touchscreen", lambda: log_count(f"reading touches from {TOUCHSCREEN}") == 1)
    touchscreen.down()
    touched = time.monotonic()
    await until("without a UI the Clock falls back to black", lambda: not lit(), DELAY + 5)
    elapsed = time.monotonic() - touched
    check("after the delay", DELAY - 0.5 < elapsed < DELAY + 1.5, f"{elapsed:.1f} s")
    await home_assistant.until("the Display light follows the black screen", lambda: home_assistant.value("display") is False)


async def clock_with_a_ui(home_assistant):
    panel = await Ui.open()
    check("a UI that connects to a black screen gets the clock", await panel.sleep_is("clock"), panel.state["display"])
    check("the clock lights the backlight at the Auto minimum", lit() and duty() == CLOCK_DUTY, (read(f"{BACKLIGHT}/bl_power"), duty()))
    await home_assistant.until("the Display light is on during the clock", lambda: home_assistant.value("display") is True)
    panel.send({"type": "wake"})
    check("a wake from the UI ends the screensaver", await panel.sleep_is("none", 1), panel.state["display"])
    check("the brightness is back at once", duty() == FIXED_DUTY, duty())
    return panel


async def holds_and_touches(home_assistant, panel, touchscreen):
    panel.screen("prompt")
    await home_assistant.until("Screen names the prompt", lambda: home_assistant.value("screen") == "prompt")
    await never("a prompt holds the screensaver off", lambda: panel.state["display"]["sleep"] != "none" or not lit(), DELAY + 2)
    panel.screen("dashboard")
    released = time.monotonic()
    await home_assistant.until("Screen names the dashboard", lambda: home_assistant.value("screen") == "dashboard")
    check("the clock comes a delay after the hold ends", await panel.sleep_is("clock", DELAY + 3), panel.state["display"])
    elapsed = time.monotonic() - released
    check("and not earlier", elapsed > DELAY - 0.5, f"{elapsed:.1f} s")
    home_assistant.api.select_command(home_assistant.keys["screensaver"], "Black")
    check("switching to Black during the clock turns the screen black", await panel.sleep_is("black"), panel.state["display"])
    check("the backlight is off", not lit(), read(f"{BACKLIGHT}/bl_power"))
    touchscreen.move()
    await never("a touch that only moves does not wake", lambda: panel.state["display"]["sleep"] != "black" or lit(), 1)
    touchscreen.down()
    check("a touch-down wakes", await panel.sleep_is("none", 1), panel.state["display"])
    check("at the brightness from before", lit() and duty() == FIXED_DUTY, (read(f"{BACKLIGHT}/bl_power"), duty()))


async def presence(home_assistant, panel):
    home_assistant.api.light_command(home_assistant.keys["display"], state=False)
    check("Home Assistant turns the display off", await panel.sleep_is("off"), panel.state["display"])
    proximity(NEAR)
    check("presence wakes a display Home Assistant turned off", await panel.sleep_is("none", 2), panel.state["display"])
    await home_assistant.until("the Display light is on again", lambda: home_assistant.value("display") is True)
    proximity(FAR)
    await asyncio.sleep(1.5)
    panel.screen("control-centre")
    await home_assistant.until("Screen says control centre", lambda: home_assistant.value("screen") == "control centre")
    panel.send({"type": "set", "control": "display_off"})
    check("Display off from the panel", await panel.sleep_is("off"), panel.state["display"])
    await home_assistant.until("turns the Display light off", lambda: home_assistant.value("display") is False)
    await asyncio.sleep(2)
    proximity(NEAR)
    await never("presence soon after a display off from the panel is ignored", lambda: panel.state["display"]["sleep"] != "off", 2)
    proximity(FAR)
    await asyncio.sleep(7.5)
    proximity(NEAR)
    check("after 5 s of nobody near presence wakes again", await panel.sleep_is("none", 2), panel.state["display"])
    proximity(FAR)
    await asyncio.sleep(1.5)
    home_assistant.api.switch_command(home_assistant.keys["wake_on_presence"], False)
    await home_assistant.until("Wake on presence off", lambda: home_assistant.value("wake_on_presence") is False)
    home_assistant.api.light_command(home_assistant.keys["display"], state=False)
    check("Home Assistant turns the display off again", await panel.sleep_is("off"), panel.state["display"])
    proximity(NEAR)
    await never("without Wake on presence nobody near wakes it", lambda: panel.state["display"]["sleep"] != "off", 2)
    proximity(FAR)
    home_assistant.api.light_command(home_assistant.keys["display"], state=True)
    check("Home Assistant turns it on", await panel.sleep_is("none"), panel.state["display"])
    check("at once at the brightness from before", lit() and duty() == FIXED_DUTY, (read(f"{BACKLIGHT}/bl_power"), duty()))


async def two_uis(home_assistant, panel):
    other = await Ui.open()
    other.screen("info")
    await home_assistant.until("the newest UI names the screen", lambda: home_assistant.value("screen") == "info")
    other.close()
    await home_assistant.until("when it leaves the other UI's screen is back", lambda: home_assistant.value("screen") == "control centre")
    panel.screen("something-new")
    await home_assistant.until("an unknown screen is unknown", lambda: home_assistant.missing("screen"))
    panel.close()
    await home_assistant.until("so is the screen without a UI", lambda: home_assistant.missing("screen"))


async def run():
    key = await without_a_key()
    await asyncio.sleep(1)
    api, home_assistant = await session(key)
    touchscreen = Touchscreen()
    await black_without_a_ui(home_assistant, touchscreen)
    panel = await clock_with_a_ui(home_assistant)
    await holds_and_touches(home_assistant, panel, touchscreen)
    await presence(home_assistant, panel)
    await two_uis(home_assistant, panel)
    home_assistant.api.light_command(home_assistant.keys["display"], state=False)
    await until("the display is off before the restart", lambda: not lit())
    await api.disconnect()


async def restarted():
    api, home_assistant = await session(read(f"{STUBS}/key"))
    await home_assistant.until("the settings are kept over a restart", lambda: (home_assistant.value("screensaver"), home_assistant.value("screensaver_delay"), home_assistant.value("wake_on_presence")) == ("Black", DELAY, False))
    panel = await Ui.open()
    check("an agent that starts with the display off starts asleep", panel.state["display"]["sleep"] == "off", panel.state["display"])
    home_assistant.api.light_command(home_assistant.keys["display"], state=True)
    check("and Home Assistant wakes it", await panel.sleep_is("none") and lit(), panel.state["display"])
    panel.close()
    await api.disconnect()


if sys.argv[1] == "prepare":
    prepare()
else:
    asyncio.run({"run": run, "restarted": restarted}[sys.argv[1]]())
    sys.exit(0 if all(results) else 1)

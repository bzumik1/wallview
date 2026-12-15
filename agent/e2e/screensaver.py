import asyncio
import base64
import json
import os
import struct
import sys
import time

from aioesphomeapi import APIClient, EntityCategory, NumberMode

SOCKET = "/run/wallview/ui.sock"
BACKLIGHT = "/sys/class/backlight/backlight"
SENSOR = "/sys/bus/iio/devices/iio:device0"
INPUT_CLASS = "/sys/class/input/event9"
TOUCHSCREEN = "/dev/input/event9"
SETTINGS = "/data/wallview/screensaver"
MAX_BRIGHTNESS = 1666
FIXED_DUTY = 833
CLOCK_DUTY = 83
CLOCK_BY_DAY = 0.7
FORTY = 666
SIXTY = 1000
LIGHT = 173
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
ABS_MT_TRACKING_ID = 0x39
WAKE_DUTY = "/run/wallview/screensaver-wake-duty"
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
    sensor = {"name": "stk3310", "in_illuminance_raw": LIGHT, "in_illuminance_scale": 0.1, "in_illuminance_integration_time": 0.18944, "in_proximity_raw": FAR}
    for name, value in sensor.items():
        write(f"{SENSOR}/{name}", value)
    os.makedirs(f"{INPUT_CLASS}/device")
    write(f"{INPUT_CLASS}/device/name", "WallView touchscreen")
    os.mkfifo(TOUCHSCREEN)
    write("/run/wallview/time-synced", "")
    write("/data/wallview/timezone", "CET-1CEST,M3.5.0,M10.5.0/3")


def duty():
    for _ in range(100):
        text = read(f"{BACKLIGHT}/brightness")
        if text:
            return int(text)
        time.sleep(0.001)
    raise RuntimeError("the backlight's brightness stays empty")


def clock_by_day(wake):
    return max(int(wake * CLOCK_BY_DAY + 0.5), min(wake, CLOCK_DUTY))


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

    def lift(self):
        self.send((EV_ABS, ABS_MT_TRACKING_ID, -1), (EV_KEY, BTN_TOUCH, 0), (EV_SYN, 0, 0))

    def second_finger(self):
        self.send((EV_ABS, ABS_MT_TRACKING_ID, 7), (EV_ABS, ABS_MT_POSITION_X, 200), (EV_SYN, 0, 0))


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
        deadline = time.monotonic() + timeout
        while True:
            line = await asyncio.wait_for(self.reader.readline(), max(deadline - time.monotonic(), 0))
            if not line:
                raise EOFError
            state = json.loads(line)
            if state["type"] == "state":
                self.state = state
                return self.state

    async def sleep_is(self, sleep, timeout=2.0):
        return await self.display_is("sleep", sleep, timeout)

    async def display_is(self, key, value, timeout=2.0):
        deadline = time.monotonic() + timeout
        while self.state["display"][key] != value:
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
        self.updates = {}
        api.subscribe_states(self.received)

    def received(self, state):
        self.states[state.key] = state
        self.updates[state.key] = self.updates.get(state.key, 0) + 1

    def sent(self, object_id):
        return self.updates.get(self.keys[object_id], 0)

    def value(self, object_id):
        state = self.states.get(self.keys[object_id])
        return None if state is None else state.state

    def missing(self, object_id):
        state = self.states.get(self.keys[object_id])
        return state is not None and getattr(state, "missing_state", False)

    def effect(self):
        state = self.states.get(self.keys["display"])
        return None if state is None else state.effect

    def percent(self):
        value = self.value("display_brightness")
        return None if value is None else round(value)

    def light(self, **command):
        self.api.light_command(self.keys["display"], **command)

    def describe(self):
        names = ["display", "display_brightness", "auto_brightness", "screensaver", "screensaver_delay", "wake_on_presence", "screen"]
        return {name: (self.value(name), self.missing(name)) for name in names} | {"effect": self.effect()}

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
    check("the delay is a duration in a box", (delay.mode, delay.device_class) == (NumberMode.BOX, "duration"), delay)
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
    return await provision(api)


async def provision(api):
    key = base64.b64encode(os.urandom(32))
    await api.noise_encryption_set_key(key)
    try:
        await api.disconnect()
    except Exception:
        pass
    write(f"{STUBS}/key", key.decode())
    return key.decode()


async def settings_and_no_ui(home_assistant, touchscreen):
    home_assistant.api.number_command(home_assistant.keys["screensaver_delay"], DELAY)
    await home_assistant.until("the delay is set to 30 s", lambda: home_assistant.value("screensaver_delay") == DELAY)
    check("the settings are stored", read(SETTINGS) == "mode=clock\nstyle=digits\ndelay=30\nwake_on_presence=on", read(SETTINGS))
    for value in [29.9, 3600.2]:
        home_assistant.api.number_command(home_assistant.keys["screensaver_delay"], value)
    await never("a delay outside 30 to 3600 s is refused", lambda: home_assistant.value("screensaver_delay") != DELAY, 1)
    sent = home_assistant.sent("screensaver")
    home_assistant.api.select_command(home_assistant.keys["screensaver"], "Photos")
    await home_assistant.until("an unknown option is refused and the kept one sent again", lambda: home_assistant.sent("screensaver") > sent and home_assistant.value("screensaver") == "Clock")
    await until("the agent reads the touchscreen", lambda: log_count(f"reading touches from {TOUCHSCREEN}") == 1)
    silent = await Ui.open()
    touchscreen.down()
    await never("without a UI that told its screen the timer does not run", lambda: not lit(), DELAY + 2, lambda: read(f"{BACKLIGHT}/bl_power"))
    return silent


async def clock_and_home_assistant(home_assistant, panel):
    panel.screen("dashboard")
    shown = time.monotonic()
    check("the clock comes a delay after the UI told its screen", await panel.sleep_is("clock", DELAY + 3), panel.state["display"])
    elapsed = time.monotonic() - shown
    check("and not earlier", DELAY - 0.5 < elapsed < DELAY + 1.5, f"{elapsed:.1f} s")
    await until("by day the clock fades to 70 % of the brightness it wakes to", lambda: lit() and duty() == clock_by_day(FIXED_DUTY), 2, lambda: (read(f"{BACKLIGHT}/bl_power"), duty()))
    await home_assistant.until("the Display light is on during the clock", lambda: home_assistant.value("display") is True)
    await home_assistant.until("and shows the brightness the panel wakes to", lambda: home_assistant.percent() == 50)
    await home_assistant.until("Screen says screensaver", lambda: home_assistant.value("screen") == "screensaver")
    panel.screen("screensaver")
    home_assistant.light(state=True, brightness=0.6)
    await home_assistant.until("a light brightness during the clock changes the brightness to wake to", lambda: home_assistant.percent() == 60)
    await until("and by day moves the clock to 70 % of it", lambda: abs(duty() - clock_by_day(SIXTY)) <= 1, 6, duty)
    home_assistant.light(state=True, transition_length=1.0)
    check("and neither it nor a transition wakes the panel", not await panel.sleep_is("none", 1.5), panel.state["display"])
    home_assistant.api.number_command(home_assistant.keys["display_brightness"], 40)
    await home_assistant.until("Display brightness during the clock changes it too", lambda: home_assistant.percent() == 40)
    await until("and moves the clock with it", lambda: duty() == clock_by_day(FORTY), 6, duty)
    check("the clock stays", not await panel.sleep_is("none", 0.3), panel.state["display"])
    home_assistant.light(state=False)
    check("the light turned off during the clock turns the display off", await panel.sleep_is("off"), panel.state["display"])
    check("the backlight is off", not lit(), read(f"{BACKLIGHT}/bl_power"))
    await home_assistant.until("Screen says display off", lambda: home_assistant.value("screen") == "display off")
    panel.send({"type": "wake"})
    check("a wake from the UI ends it", await panel.sleep_is("none", 1), panel.state["display"])
    check("at the brightness set during the clock, at once", lit() and duty() == FORTY, (read(f"{BACKLIGHT}/bl_power"), duty()))
    await home_assistant.until("the Display light is on again", lambda: home_assistant.value("display") is True)
    await home_assistant.until("Screen does not repeat the UI's screensaver after a wake", lambda: home_assistant.missing("screen"))


async def holds_and_touches(home_assistant, panel, touchscreen):
    panel.screen("prompt")
    await home_assistant.until("Screen names the prompt", lambda: home_assistant.value("screen") == "prompt")
    await never("a prompt holds the screensaver off", lambda: not lit() or duty() != FORTY, DELAY + 2)
    panel.screen("dashboard")
    await home_assistant.until("Screen names the dashboard", lambda: home_assistant.value("screen") == "dashboard")
    await asyncio.sleep(DELAY / 2)
    touchscreen.move()
    active = time.monotonic()
    check("a touch on the dashboard restarts the timer", await panel.sleep_is("clock", DELAY + 3), panel.state["display"])
    elapsed = time.monotonic() - active
    check("so the clock comes a delay after it", DELAY - 0.5 < elapsed < DELAY + 1.5, f"{elapsed:.1f} s")
    touchscreen.down()
    check("a touch-down wakes the clock", await panel.sleep_is("none", 1), panel.state["display"])
    await until("and fades to the brightness from before", lambda: lit() and duty() == FORTY, 2, lambda: (read(f"{BACKLIGHT}/bl_power"), duty()))


async def black_and_modes(home_assistant, panel, touchscreen):
    write(f"{SENSOR}/in_illuminance_raw", 0)
    home_assistant.api.select_command(home_assistant.keys["screensaver"], "Black")
    await home_assistant.until("Black", lambda: home_assistant.value("screensaver") == "Black")
    check("the timer turns the screen black", await panel.sleep_is("black", DELAY + 3), panel.state["display"])
    check("the backlight is off", not lit(), read(f"{BACKLIGHT}/bl_power"))
    await home_assistant.until("the Display light is off during Black", lambda: home_assistant.value("display") is False)
    home_assistant.api.number_command(home_assistant.keys["display_brightness"], 50)
    await until("a brightness while black is set in the dark", lambda: duty() == FIXED_DUTY and not lit(), 2, lambda: (read(f"{BACKLIGHT}/bl_power"), duty()))
    home_assistant.api.select_command(home_assistant.keys["screensaver"], "Clock")
    touchscreen.move()
    touchscreen.lift()
    await never("neither Clock again nor a moving or lifted finger lights a black screen", lit, 2)
    touchscreen.down()
    check("a touch-down wakes a black screen", await panel.sleep_is("none", 1), panel.state["display"])
    check("at the brightness set while black", lit() and duty() == FIXED_DUTY, (read(f"{BACKLIGHT}/bl_power"), duty()))
    home_assistant.api.number_command(home_assistant.keys["display_brightness"], 40)
    await until("a fixed 40 % again", lambda: duty() == FORTY, 3, duty)
    check("the clock again", await panel.sleep_is("clock", DELAY + 3), panel.state["display"])
    home_assistant.api.select_command(home_assistant.keys["screensaver"], "Black")
    check("switching to Black during the clock turns the screen black", await panel.sleep_is("black"), panel.state["display"])
    check("the backlight is off", not lit(), read(f"{BACKLIGHT}/bl_power"))
    home_assistant.light(state=True, brightness=0.4)
    check("a turn on with a brightness wakes a black screen", await panel.sleep_is("none"), panel.state["display"])
    check("at that brightness", lit() and duty() == FORTY, (read(f"{BACKLIGHT}/bl_power"), duty()))
    home_assistant.api.select_command(home_assistant.keys["screensaver"], "Clock")
    await home_assistant.until("Clock again", lambda: home_assistant.value("screensaver") == "Clock")


async def auto_brightness(home_assistant, panel):
    home_assistant.api.switch_command(home_assistant.keys["auto_brightness"], True)
    await home_assistant.until("Auto brightness on", lambda: home_assistant.value("auto_brightness") is True)
    await asyncio.sleep(4)
    plain = duty()
    home_assistant.api.number_command(home_assistant.keys["display_brightness"], 90)
    await home_assistant.until("an adjustment of Auto", lambda: home_assistant.effect() == "Auto (adjusted)")
    check("with Auto on the clock comes in a light room", await panel.sleep_is("clock", DELAY + 8) and panel.state["display"]["dark_room"] is False, panel.state["display"])
    await home_assistant.until("and the adjustment is cleared", lambda: home_assistant.effect() == "Auto")
    await until("so by day the clock follows plain Auto at 70 %", lambda: abs(duty() - clock_by_day(plain)) <= 1, 6, lambda: (duty(), plain))
    home_assistant.light(state=True)
    check("a plain turn on wakes the panel", await panel.sleep_is("none", 1), panel.state["display"])
    await until("and fades to plain Auto", lambda: abs(duty() - plain) <= 1, 2, lambda: (duty(), plain))
    check("the clock again", await panel.sleep_is("clock", DELAY + 3), panel.state["display"])
    home_assistant.light(state=True, effect="Auto")
    check("a turn on with only an effect wakes the clock", await panel.sleep_is("none", 1), panel.state["display"])
    check("the clock once more", await panel.sleep_is("clock", DELAY + 3), panel.state["display"])
    home_assistant.api.number_command(home_assistant.keys["display_brightness"], 90)
    await home_assistant.until("Display brightness during the clock adjusts Auto", lambda: home_assistant.effect() == "Auto (adjusted)")
    home_assistant.light(state=False)
    check("the light turned off during the clock turns the display off", await panel.sleep_is("off"), panel.state["display"])
    await home_assistant.until("and clears the adjustment made during the clock", lambda: home_assistant.effect() == "Auto")
    panel.send({"type": "wake"})
    check("a wake ends it", await panel.sleep_is("none", 1), panel.state["display"])
    check("at plain Auto at once", abs(duty() - plain) <= 1, (duty(), plain))
    home_assistant.api.switch_command(home_assistant.keys["auto_brightness"], False)
    await home_assistant.until("Auto brightness off", lambda: home_assistant.value("auto_brightness") is False)
    home_assistant.api.number_command(home_assistant.keys["display_brightness"], 40)
    await until("a fixed 40 % again", lambda: duty() == FORTY, 3, duty)


async def in_a_dark_room(home_assistant, panel):
    check("the room has turned dark since Black", await panel.display_is("dark_room", True, 30), panel.state["display"])
    check("the clock comes in the dark", await panel.sleep_is("clock", DELAY + 3), panel.state["display"])
    await until("and fades to the Auto minimum", lambda: lit() and duty() == CLOCK_DUTY, 2, duty)
    home_assistant.api.number_command(home_assistant.keys["display_brightness"], 50)
    await home_assistant.until("a brightness during the clock in the dark changes the brightness to wake to", lambda: home_assistant.percent() == 50)
    await never("and leaves the clock at the Auto minimum", lambda: duty() != CLOCK_DUTY or panel.state["display"]["sleep"] != "clock", 1.5, lambda: (panel.state["display"], duty()))
    panel.send({"type": "wake"})
    check("a wake ends the clock in the dark", await panel.sleep_is("none", 1), panel.state["display"])
    await until("and fades to the brightness set during the clock", lambda: duty() == FIXED_DUTY, 2, duty)
    home_assistant.api.number_command(home_assistant.keys["display_brightness"], 40)
    await until("a fixed 40 % again", lambda: duty() == FORTY, 3, duty)
    write(f"{SENSOR}/in_illuminance_raw", LIGHT)


async def awake_at_forty(home_assistant):
    await until("the agent reads the touchscreen", lambda: log_count(f"reading touches from {TOUCHSCREEN}") == 1)
    home_assistant.api.number_command(home_assistant.keys["screensaver_delay"], DELAY)
    await home_assistant.until("the delay is set to 30 s", lambda: home_assistant.value("screensaver_delay") == DELAY)
    home_assistant.api.number_command(home_assistant.keys["display_brightness"], 40)
    await until("a fixed 40 %", lambda: duty() == FORTY, 3, duty)
    panel = await Ui.open()
    panel.screen("dashboard")
    await home_assistant.until("Screen names the dashboard", lambda: home_assistant.value("screen") == "dashboard")
    return panel


async def presence(home_assistant, panel, touchscreen):
    proximity(NEAR)
    await never("somebody near holds the timer", lambda: not lit() or duty() != FORTY, DELAY + 2)
    proximity(FAR)
    check("the clock comes once nobody is near", await panel.sleep_is("clock", DELAY + 4), panel.state["display"])
    home_assistant.api.select_command(home_assistant.keys["screensaver"], "Black")
    check("Black during the clock", await panel.sleep_is("black"), panel.state["display"])
    proximity(NEAR)
    check("somebody coming near wakes a black screen", await panel.sleep_is("none", 1), panel.state["display"])
    home_assistant.api.select_command(home_assistant.keys["screensaver"], "Clock")
    await home_assistant.until("Clock again", lambda: home_assistant.value("screensaver") == "Clock")
    proximity(FAR)
    await asyncio.sleep(1.5)
    home_assistant.light(state=False)
    check("Home Assistant turns the display off", await panel.sleep_is("off"), panel.state["display"])
    await asyncio.sleep(1)
    proximity(NEAR)
    await never("presence right after a display off is ignored", lambda: panel.state["display"]["sleep"] != "off", 1.5)
    proximity(FAR)
    await asyncio.sleep(7.5)
    proximity(NEAR)
    check("after 5 s of nobody near presence wakes again", await panel.sleep_is("none", 2), panel.state["display"])
    await home_assistant.until("the Display light is on again", lambda: home_assistant.value("display") is True)
    proximity(FAR)
    await asyncio.sleep(1.5)
    panel.screen("control-centre")
    await home_assistant.until("Screen says control centre", lambda: home_assistant.value("screen") == "control centre")
    panel.send({"type": "set", "control": "display_off"})
    check("Display off from the panel", await panel.sleep_is("off"), panel.state["display"])
    await home_assistant.until("turns the Display light off", lambda: home_assistant.value("display") is False)
    touchscreen.lift()
    await never("the lift of the finger that tapped it does not wake", lambda: panel.state["display"]["sleep"] != "off", 1)
    touchscreen.second_finger()
    check("a new tracking ID alone is a touch-down and wakes", await panel.sleep_is("none", 1), panel.state["display"])
    home_assistant.api.switch_command(home_assistant.keys["wake_on_presence"], False)
    await home_assistant.until("Wake on presence off", lambda: home_assistant.value("wake_on_presence") is False)
    home_assistant.light(state=False)
    check("Home Assistant turns the display off again", await panel.sleep_is("off"), panel.state["display"])
    await asyncio.sleep(6.5)
    proximity(NEAR)
    await never("without Wake on presence nobody near wakes it", lambda: panel.state["display"]["sleep"] != "off", 2)
    proximity(FAR)
    home_assistant.light(state=True)
    check("Home Assistant turns it on", await panel.sleep_is("none"), panel.state["display"])
    check("at once at the brightness from before", lit() and duty() == FORTY, (read(f"{BACKLIGHT}/bl_power"), duty()))


async def two_uis(home_assistant, panel):
    other = await Ui.open()
    other.screen("info")
    await home_assistant.until("the newest UI names the screen", lambda: home_assistant.value("screen") == "info")
    other.close()
    await home_assistant.until("when it leaves the other UI's screen is back", lambda: home_assistant.value("screen") == "control centre")
    panel.screen("something-new")
    await home_assistant.until("an unknown screen is unknown", lambda: home_assistant.missing("screen"))


async def ui_leaving_and_screens(home_assistant, panel):
    panel.screen("dashboard")
    check("the clock with a UI", await panel.sleep_is("clock", DELAY + 3), panel.state["display"])
    await until("by day at 70 % of the brightness to wake to", lambda: lit() and duty() == clock_by_day(FORTY), 2, duty)
    panel.close()
    await never("a UI that leaves during the clock keeps it for a while", lambda: not lit() or duty() != clock_by_day(FORTY), 8)
    panel = await Ui.open()
    panel.screen("dashboard")
    await never("and a UI back within 10 s keeps it", lambda: not lit() or duty() != clock_by_day(FORTY), 4)
    panel.close()
    await never("the clock stays for nearly 10 s after the UI left again", lambda: not lit(), 9)
    await until("then it turns black", lambda: not lit(), 2)
    panel = await Ui.open()
    check("a new UI hears black", panel.state["display"]["sleep"] == "black", panel.state["display"])
    panel.screen("update")
    await never("the update screen does not wake", lit, 1.5)
    panel.screen("prompt")
    check("a prompt wakes", await panel.sleep_is("none", 1), panel.state["display"])
    check("at the brightness from before", lit() and duty() == FORTY, (read(f"{BACKLIGHT}/bl_power"), duty()))
    await home_assistant.until("Screen names the prompt", lambda: home_assistant.value("screen") == "prompt")
    return panel


async def clock_before_a_restart(panel):
    panel.screen("dashboard")
    await asyncio.sleep(DELAY / 2)
    panel.send({"type": "set", "control": "brightness", "value": 40, "phase": "end"})
    active = time.monotonic()
    check("a set line restarts the timer", await panel.sleep_is("clock", DELAY + 3), panel.state["display"])
    elapsed = time.monotonic() - active
    check("so the clock comes a delay after it", DELAY - 0.5 < elapsed < DELAY + 1.5, f"{elapsed:.1f} s")
    await until("by day the clock before a restart is at 70 % of the brightness to wake to", lambda: duty() == clock_by_day(FORTY), 2, lambda: (panel.state["display"], duty()))
    check("the brightness to wake to is kept outside the agent", read(WAKE_DUTY) == str(FORTY), read(WAKE_DUTY))


async def clock():
    key = await without_a_key()
    await asyncio.sleep(1)
    api, home_assistant = await session(key)
    touchscreen = Touchscreen()
    panel = await settings_and_no_ui(home_assistant, touchscreen)
    await clock_and_home_assistant(home_assistant, panel)
    await holds_and_touches(home_assistant, panel, touchscreen)
    await black_and_modes(home_assistant, panel, touchscreen)
    await in_a_dark_room(home_assistant, panel)
    await api.disconnect()


async def wake():
    api, _ = await session(ZERO)
    key = await provision(api)
    await asyncio.sleep(1)
    api, home_assistant = await session(key)
    touchscreen = Touchscreen()
    panel = await awake_at_forty(home_assistant)
    await auto_brightness(home_assistant, panel)
    await presence(home_assistant, panel, touchscreen)
    await two_uis(home_assistant, panel)
    panel = await ui_leaving_and_screens(home_assistant, panel)
    await clock_before_a_restart(panel)
    await api.disconnect()


async def restarted():
    await until("an agent restarted during the clock comes back black, the backlight off", lambda: not lit() and duty() == FORTY, 3, lambda: (read(f"{BACKLIGHT}/bl_power"), duty()))
    check("and forgets the brightness to wake to", read(WAKE_DUTY) is None, read(WAKE_DUTY))
    api, home_assistant = await session(read(f"{STUBS}/key"))
    await home_assistant.until("the settings are kept over a restart", lambda: (home_assistant.value("screensaver"), home_assistant.value("screensaver_delay"), home_assistant.value("wake_on_presence")) == ("Clock", DELAY, False))
    await home_assistant.until("Screen says screensaver", lambda: home_assistant.value("screen") == "screensaver")
    await home_assistant.until("and the Display light shows the brightness to wake to", lambda: home_assistant.percent() == 40)
    panel = await Ui.open()
    check("the UI hears black", panel.state["display"]["sleep"] == "black", panel.state["display"])
    panel.screen("dashboard")
    await never("black does not turn into the clock", lit, 2)
    touchscreen = Touchscreen()
    touchscreen.down()
    check("a touch-down wakes it", await panel.sleep_is("none", 1), panel.state["display"])
    check("at the brightness from before the restart", lit() and duty() == FORTY, (read(f"{BACKLIGHT}/bl_power"), duty()))
    home_assistant.api.switch_command(home_assistant.keys["wake_on_presence"], True)
    await home_assistant.until("Wake on presence on", lambda: home_assistant.value("wake_on_presence") is True)
    home_assistant.light(state=False)
    await until("the display is off before the next restart", lambda: not lit())
    proximity(NEAR)
    await asyncio.sleep(1.5)
    panel.close()
    await api.disconnect()


async def restarted_dark():
    api, home_assistant = await session(read(f"{STUBS}/key"))
    panel = await Ui.open()
    check("an agent that starts with the display off starts asleep", panel.state["display"]["sleep"] == "off", panel.state["display"])
    await home_assistant.until("Screen says display off", lambda: home_assistant.value("screen") == "display off")
    await never("somebody near at the start does not wake it", lambda: panel.state["display"]["sleep"] != "off" or lit(), 2)
    proximity(FAR)
    await asyncio.sleep(6.5)
    proximity(NEAR)
    await never("without a UI that told its screen presence does not wake a display turned off", lit, 2)
    Touchscreen().down()
    await never("nor does a touch", lit, 1)
    panel.send({"type": "wake"})
    check("but a wake line from the UI does", await panel.sleep_is("none", 1) and lit(), panel.state["display"])
    home_assistant.light(state=False)
    check("Home Assistant turns it off again", await panel.sleep_is("off"), panel.state["display"])
    proximity(FAR)
    home_assistant.light(state=True)
    check("and Home Assistant wakes it", await panel.sleep_is("none") and lit(), panel.state["display"])
    write(f"{STUBS}/duty", duty())
    write(WAKE_DUTY, "garbage")
    panel.close()
    await api.disconnect()


async def restarted_unreadable():
    kept = int(read(f"{STUBS}/duty"))
    await until("an agent restarted with an unreadable brightness to wake to still comes back black", lambda: not lit(), 3, lambda: read(f"{BACKLIGHT}/bl_power"))
    check("and leaves the brightness alone", duty() == kept, (duty(), kept))
    check("and removes the file", read(WAKE_DUTY) is None, read(WAKE_DUTY))
    panel = await Ui.open()
    check("the UI hears black", panel.state["display"]["sleep"] == "black", panel.state["display"])
    panel.send({"type": "wake"})
    check("a wake lights it at that brightness", await panel.sleep_is("none", 1) and lit() and duty() == kept, (panel.state["display"], duty(), kept))
    panel.close()


if sys.argv[1] == "prepare":
    prepare()
else:
    asyncio.run({"clock": clock, "wake": wake, "restarted": restarted, "restarted-dark": restarted_dark, "restarted-unreadable": restarted_unreadable}[sys.argv[1]]())
    sys.exit(0 if all(results) else 1)

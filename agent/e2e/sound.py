import asyncio
import glob
import os
import sys
import time

from aioesphomeapi import EntityCategory, NumberMode, VoiceAssistantTimerEventType

from pairing import paired_client

STUBS = os.environ["STUBS"]
SETTINGS = "/data/wallview/sound"
TEST_DIRECTORY = "/run/wallview/voice-test"
QUIET = -75
LOUD = -40
results = []


def check(name, ok, detail=""):
    results.append(bool(ok))
    print(("PASS " if ok else "FAIL ") + name + ("" if ok else f": {detail}"), flush=True)


def set_level(dbfs):
    with open(f"{STUBS}/level", "w") as file:
        file.write(f"{dbfs}\n")


def settings():
    try:
        with open(SETTINGS) as file:
            return dict(line.split("=", 1) for line in file.read().split())
    except FileNotFoundError:
        return {}


def captures():
    found = []
    for cmdline in glob.glob("/proc/[0-9]*/cmdline"):
        try:
            argv = open(cmdline, "rb").read().split(b"\0")
        except OSError:
            continue
        if len(argv) > 1 and argv[1].endswith(b"bin/arecord"):
            found.append(cmdline)
    return found


def played():
    try:
        with open(f"{STUBS}/played") as file:
            return len(file.read().split())
    except FileNotFoundError:
        return 0


async def handle_start(conversation_id, flags, audio_settings, wake_word_phrase):
    return None


async def handle_stop(abort):
    pass


class HomeAssistant:
    def __init__(self, api, entities):
        self.api = api
        self.entities = {entity.object_id: entity for entity in entities}
        self.keys = {entity.object_id: entity.key for entity in entities}
        self.states = {}
        self.history = []
        api.subscribe_states(self.received)
        api.subscribe_voice_assistant(handle_start=handle_start, handle_stop=handle_stop)

    def received(self, state):
        self.states[state.key] = state
        if hasattr(state, "state"):
            self.history.append((time.monotonic(), state.key, state.state, getattr(state, "missing_state", False)))

    def value(self, object_id):
        state = self.states.get(self.keys[object_id])
        return None if state is None or getattr(state, "missing_state", False) else state.state

    def missing(self, object_id):
        state = self.states.get(self.keys[object_id])
        return state is not None and getattr(state, "missing_state", False)

    def describe(self):
        names = ["sound_level", "sound_presence", "sound_sensor", "sound_threshold", "sound_hold", "microphone_mute"]
        return {name: (self.value(name), self.missing(name)) for name in names} | {"captures": len(captures())}


async def until(name, condition, timeout=5.0, detail=lambda: ""):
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


async def session():
    api = await paired_client()
    entities, _ = await api.list_entities_services()
    home_assistant = HomeAssistant(api, entities)
    await until("Home Assistant reads the sound sensor", lambda: home_assistant.value("sound_sensor") is not None)
    return api, home_assistant


def the_entities(home_assistant):
    entities = home_assistant.entities
    level = entities["sound_level"]
    check("Sound level is a dBFS sensor in whole dB", (level.name, level.unit_of_measurement, level.accuracy_decimals) == ("Sound level", "dBFS", 0), level)
    check("Sound level shows on the device page", level.entity_category == EntityCategory.NONE, level)
    presence = entities["sound_presence"]
    check("Sound presence is an occupancy sensor", (presence.name, presence.device_class) == ("Sound presence", "occupancy"), presence)
    threshold = entities["sound_threshold"]
    check("the threshold runs from -90 to -20 dBFS", (threshold.min_value, threshold.max_value, threshold.step, threshold.unit_of_measurement) == (-90, -20, 1, "dBFS"), threshold)
    hold = entities["sound_hold"]
    check("the hold runs from 5 to 3600 s in a box", (hold.min_value, hold.max_value, hold.unit_of_measurement, hold.mode, hold.device_class) == (5, 3600, "s", NumberMode.BOX, "duration"), hold)
    configuration = [entities[name].entity_category for name in ["sound_sensor", "sound_threshold", "sound_hold"]]
    check("the three settings are configuration entities", configuration == [EntityCategory.CONFIG] * 3, configuration)


async def run():
    set_level(QUIET)
    api, home_assistant = await session()
    the_entities(home_assistant)
    describe = home_assistant.describe
    await until("the defaults are off, -60 dBFS and 120 s", lambda: (home_assistant.value("sound_sensor"), home_assistant.value("sound_threshold"), home_assistant.value("sound_hold")) == (False, -60, 120), detail=describe)
    await until("level and presence are unknown while off", lambda: home_assistant.missing("sound_level") and home_assistant.missing("sound_presence"), detail=describe)
    await never("Voice assistant Off keeps the microphone closed", lambda: captures(), 1.5, describe)

    api.switch_command(home_assistant.keys["sound_sensor"], True)
    await until("the switch opens the microphone with Voice assistant Off", lambda: len(captures()) == 1, detail=describe)
    check("the switch is stored", settings().get("enabled") == "on", settings())
    await until("a quiet room reads its level", lambda: home_assistant.value("sound_level") == QUIET, detail=describe)
    check("a quiet room is absent", home_assistant.value("sound_presence") is False, describe())

    api.number_command(home_assistant.keys["sound_threshold"], -50)
    api.number_command(home_assistant.keys["sound_hold"], 5)
    await until("the threshold and hold are stored", lambda: (settings().get("threshold"), settings().get("hold")) == ("-50", "5"), detail=settings)
    set_level(LOUD)
    await until("a loud room is present, within the 3 dB a window across the change may miss", lambda: home_assistant.value("sound_presence") is True and abs((home_assistant.value("sound_level") or 0) - LOUD) < 3, detail=describe)
    set_level(QUIET)
    quiet_from = time.monotonic()
    await until("a big drop is reported at once", lambda: home_assistant.value("sound_level") == QUIET, timeout=3.0, detail=describe)
    check("presence holds after the room goes quiet", home_assistant.value("sound_presence") is True, describe())
    await until("presence ends after the hold", lambda: home_assistant.value("sound_presence") is False, timeout=9.0, detail=describe)
    ended = time.monotonic() - quiet_from
    check("presence ended 4 to 8 s after the room went quiet", 4.0 <= ended <= 8.0, ended)

    before = played()
    start = len(home_assistant.history)
    api.send_voice_assistant_timer_event(VoiceAssistantTimerEventType.VOICE_ASSISTANT_TIMER_FINISHED, "t1", "tea", 60, 0, False)
    await until("the timer chime plays", lambda: os.path.exists(f"{STUBS}/playing"), timeout=3.0)
    await never("the panel's own chime does not count as presence", lambda: home_assistant.value("sound_presence") is not False, 5.0, describe)
    check("the chime played to the end", played() == before + 1, played())
    levels = [value for _, key, value, missing in home_assistant.history[start:] if key == home_assistant.keys["sound_level"] and not missing]
    check("the level never read the chime", all(value <= QUIET + 2 for value in levels), levels)

    mute = home_assistant.keys["microphone_mute"]
    api.switch_command(mute, True)
    await until("the mute closes the microphone", lambda: not captures(), detail=describe)
    await until("level and presence are unknown while muted", lambda: home_assistant.missing("sound_level") and home_assistant.missing("sound_presence"), detail=describe)
    set_level(LOUD)
    await never("nothing is measured while muted", lambda: home_assistant.value("sound_presence") is not None, 2.0, describe)
    api.switch_command(mute, False)
    await until("the unmute opens the microphone again", lambda: len(captures()) == 1, detail=describe)
    await until("the level comes back after the unmute", lambda: home_assistant.value("sound_level") == LOUD and home_assistant.value("sound_presence") is True, detail=describe)

    voice_mode = home_assistant.keys["voice_assistant"]
    capture = captures()
    os.makedirs(TEST_DIRECTORY, exist_ok=True)
    with open(f"{TEST_DIRECTORY}/input.raw", "wb") as file:
        file.write(bytes(16 * 16000))
    api.select_command(voice_mode, "Button only")
    await until("Voice assistant switches to Button only", lambda: home_assistant.value("voice_assistant") == "Button only", detail=describe)
    await never("in Button only the sound sensor keeps its microphone", lambda: captures() != capture, 2.0, describe)
    check("the sound sensor's capture leaves the test input to a Listen run", os.path.exists(f"{TEST_DIRECTORY}/input.raw"), os.listdir(TEST_DIRECTORY))
    check("the level still comes from the microphone", home_assistant.value("sound_level") == LOUD, describe())
    sensor = home_assistant.keys["sound_sensor"]
    api.switch_command(sensor, False)
    await until("switching the sensor off in Button only closes the microphone", lambda: not captures(), detail=describe)
    api.switch_command(sensor, True)
    await until("switching the sensor on in Button only opens the microphone", lambda: len(captures()) == 1, detail=describe)
    await until("the reopened capture measures the microphone", lambda: home_assistant.value("sound_level") == LOUD, detail=describe)
    check("a capture opened in Button only leaves the test input to a Listen run", os.path.exists(f"{TEST_DIRECTORY}/input.raw"), os.listdir(TEST_DIRECTORY))
    os.remove(f"{TEST_DIRECTORY}/input.raw")
    api.select_command(voice_mode, "Off")
    await until("Voice assistant switches back to Off", lambda: home_assistant.value("voice_assistant") == "Off", detail=describe)
    await api.disconnect()
    await until("without Home Assistant the microphone closes", lambda: not captures(), detail=describe)


async def restarted():
    set_level(QUIET)
    api, home_assistant = await session()
    describe = home_assistant.describe
    await until("the settings survive a restart", lambda: (home_assistant.value("sound_sensor"), home_assistant.value("sound_threshold"), home_assistant.value("sound_hold")) == (True, -50, 5), detail=describe)
    await until("the microphone opens for the stored switch", lambda: len(captures()) == 1, detail=describe)
    await until("the level is measured after the restart", lambda: home_assistant.value("sound_level") == QUIET, detail=describe)
    api.switch_command(home_assistant.keys["sound_sensor"], False)
    await until("switching off closes the microphone", lambda: not captures(), detail=describe)
    await until("switching off makes level and presence unknown", lambda: home_assistant.missing("sound_level") and home_assistant.missing("sound_presence"), detail=describe)
    check("switching off is stored", settings().get("enabled") == "off", settings())
    await api.disconnect()


asyncio.run({"run": run, "restarted": restarted}[sys.argv[1]]())
sys.exit(0 if all(results) else 1)

import asyncio
import base64
import json
import os
import socket
import sys
import time

from aioesphomeapi import APIClient, MediaPlayerCommand

SOCKET = "/run/wallview/ui.sock"
BACKLIGHT = "/sys/class/backlight/backlight"
SENSOR = "/sys/bus/iio/devices/iio:device0"
MAX_BRIGHTNESS = 1666
LIT_ROOM = 173
BRIGHT_ROOM = 1730
ZERO = base64.b64encode(bytes(32)).decode()
STUBS = os.environ["STUBS"]
AGENT_LOG = os.environ["AGENT_LOG"]
SWITCH = "/data/wallview/control-centre"
DROPPED_CLIENT = "ui: Resource temporarily unavailable"
STORAGE_READY = "/run/wallview/storage-ready"
MUTE_FILE = "/data/wallview/microphone-mute"
VOICE_FILE = "/data/wallview/voice"
DISPLAY_FACTS = {"on", "dark_room", "brightness", "auto", "auto_level", "adjustment", "minimum", "maximum", "curve", "reduce_motion"}
VOICE_FACTS = {"mode", "wake_word_mode", "muted", "status", "volume", "media_muted"}
WAKE_WORD_IN_HA = "Wake word in Home Assistant"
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
    for name, value in {"brightness": 833, "max_brightness": MAX_BRIGHTNESS, "bl_power": 0, "scale": "linear"}.items():
        write(f"{BACKLIGHT}/{name}", value)
    os.makedirs(SENSOR)
    sensor = {"name": "stk3310", "in_illuminance_raw": LIT_ROOM, "in_illuminance_scale": 0.1, "in_illuminance_integration_time": 0.18944}
    for name, value in sensor.items():
        write(f"{SENSOR}/{name}", value)


def duty():
    for _ in range(100):
        text = read(f"{BACKLIGHT}/brightness")
        if text:
            return int(text)
        time.sleep(0.001)
    raise RuntimeError("the backlight's brightness stays empty")


def stored_volume():
    text = read(VOICE_FILE) or ""
    return next((int(line.split("=")[1]) for line in text.splitlines() if line.startswith("volume=")), None)


def log_count(text):
    with open(AGENT_LOG, errors="replace") as file:
        return file.read().count(text)


def live_recorders():
    alive = []
    for pid in (read(f"{STUBS}/arecord.pids") or "").split():
        stat = read(f"/proc/{pid}/stat")
        if stat and stat.rsplit(")", 1)[1].split()[0] != "Z":
            alive.append(pid)
    return alive


def recorders_started():
    return len((read(f"{STUBS}/arecord.pids") or "").split())


class Ui:
    def __init__(self, reader, writer):
        self.reader = reader
        self.writer = writer
        self.state = None
        self.gaps = []
        self.received = None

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
                break
        now = time.monotonic()
        if self.received is not None:
            self.gaps.append(now - self.received)
        self.received = now
        self.state = state
        return self.state

    async def until(self, condition, timeout=4.0):
        deadline = time.monotonic() + timeout
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                return None
            try:
                state = await self.next(remaining)
            except asyncio.TimeoutError:
                return None
            if condition(state):
                return state

    async def drain(self, seconds):
        await self.until(lambda _: False, seconds)
        return self.state

    async def measure_from_now(self):
        await self.drain(0.3)
        self.gaps.clear()
        self.received = None

    def send(self, message):
        self.writer.write(json.dumps(message).encode() + b"\n")

    def screen(self, name):
        self.send({"type": "screen", "name": name})

    def set(self, control, value=None, phase=None):
        message = {"type": "set", "control": control}
        if value is not None:
            message["value"] = value
        if phase is not None:
            message["phase"] = phase
        self.send(message)

    async def closed(self, timeout=5.0):
        try:
            while await asyncio.wait_for(self.reader.readline(), timeout):
                pass
            return True
        except (asyncio.TimeoutError, ConnectionError):
            return False

    def close(self):
        self.writer.close()


class HomeAssistant:
    def __init__(self, api, entities):
        self.api = api
        self.keys = {entity.object_id: entity.key for entity in entities}
        self.states = {}
        self.stops = 0
        api.subscribe_states(lambda state: self.states.__setitem__(state.key, state))

    def value(self, object_id):
        state = self.states.get(self.keys[object_id])
        return None if state is None else state.state

    def number(self, object_id, value):
        self.api.number_command(self.keys[object_id], value)

    def switch(self, object_id, on):
        self.api.switch_command(self.keys[object_id], on)

    def select(self, object_id, option):
        self.api.select_command(self.keys[object_id], option)

    def light(self, **command):
        self.api.light_command(self.keys["display"], **command)

    async def until(self, name, condition, timeout=6.0):
        deadline = time.monotonic() + timeout
        while not condition() and time.monotonic() < deadline:
            await asyncio.sleep(0.05)
        check(name, condition(), self.describe())

    def describe(self):
        names = ["display", "display_brightness", "auto_brightness", "speaker_volume", "microphone_mute", "voice_assistant", "voice_status"]
        return {name: self.value(name) for name in names if name in self.keys}


async def provision():
    api = APIClient("127.0.0.1", 6053, None, noise_psk=ZERO)
    await api.connect(login=True)
    key = base64.b64encode(os.urandom(32))
    await api.noise_encryption_set_key(key)
    try:
        await api.disconnect()
    except Exception:
        pass
    return key.decode()


async def connect(key):
    api = APIClient("127.0.0.1", 6053, None, noise_psk=key)
    await api.connect(login=True)
    entities, _ = await api.list_entities_services()
    home_assistant = HomeAssistant(api, entities)

    async def start(conversation_id, flags, audio_settings, wake_word_phrase):
        return 0

    async def stop(abort):
        home_assistant.stops += 1

    async def audio(data):
        pass

    api.subscribe_voice_assistant(handle_start=start, handle_stop=stop, handle_audio=audio)
    await home_assistant.until("Home Assistant reads the panel", lambda: home_assistant.value("voice_assistant") is not None)
    return api, home_assistant


async def until(name, condition, timeout=6.0):
    deadline = time.monotonic() + timeout
    while not condition() and time.monotonic() < deadline:
        await asyncio.sleep(0.05)
    check(name, condition())


async def never(name, condition, seconds):
    deadline = time.monotonic() + seconds
    happened = False
    while time.monotonic() < deadline and not happened:
        happened = condition()
        await asyncio.sleep(0.05)
    check(name, not happened)


async def facts_and_gates(panel):
    check("the display facts are in the state", DISPLAY_FACTS <= panel.state["display"].keys(), panel.state["display"])
    check("the voice facts are in the state", VOICE_FACTS <= panel.state["voice"].keys(), panel.state["voice"])
    voice = panel.state["voice"]
    check("the voice starts off, unmuted, at the default volume", (voice["mode"], voice["muted"], voice["volume"], voice["wake_word_mode"]) == ("off", False, 85, None), voice)
    panel.set("brightness", 40, "end")
    await never("a set before the control centre is shown is dropped", lambda: duty() != 833, 0.8)
    panel.screen("control-centre")
    sent = time.monotonic()
    panel.set("brightness", 40, "end")
    pushed = await panel.until(lambda state: state["display"]["brightness"] == 40, 2)
    delay = time.monotonic() - sent
    check("a set is written to the backlight and pushed at once", pushed is not None and delay < 0.6 and duty() == 666, f"{delay:.2f} s, duty {duty()}")


async def bad_input(panel, home_assistant):
    logged = log_count("a set command was dropped")
    for message in 2 * [
        {"type": "set", "control": "brightness", "value": 500, "phase": "end"},
        {"type": "set", "control": "brightness", "value": "50", "phase": "end"},
        {"type": "set", "control": "brightness", "value": 50},
        {"type": "set", "control": "lamp", "value": 1},
        {"type": "set", "control": "auto_brightness", "value": "on"},
        {"type": "set", "control": "microphone_mute", "value": 1},
        {"type": "set", "control": "voice_mode", "value": "loud"},
        {"type": "set", "control": "volume", "value": -1, "phase": "end"},
    ]:
        panel.send(message)
    await never("values of the wrong type or out of range change nothing", lambda: duty() != 666 or panel.state["voice"]["muted"], 1.0)
    check("each reason for a drop is logged once a minute", log_count("a set command was dropped") - logged == 5, log_count("a set command was dropped") - logged)
    panel.set("brightness", 45, "end")
    check("the connection stays open after them", await panel.until(lambda state: state["display"]["brightness"] == 45) is not None)
    broken = await Ui.open()
    broken.writer.write(b"not json\n")
    check("a line that is not JSON closes the connection", await broken.closed())
    flood = await Ui.open()
    flood.screen("control-centre")
    for value in range(10, 58):
        flood.set("brightness", value, "drag")
    flood.set("brightness", 58, "end")
    check("a burst of 50 lines in a second is accepted", await flood.until(lambda state: state["display"]["brightness"] == 58) is not None)
    await home_assistant.until("Home Assistant gets the end of the burst", lambda: round(home_assistant.value("display_brightness") or 0) == 58)
    flood.close()


async def two_clients(panel, home_assistant):
    other = await Ui.open()
    other.screen("control-centre")
    other.set("volume", 30, "end")
    both = await asyncio.gather(panel.until(lambda state: state["voice"]["volume"] == 30), other.until(lambda state: state["voice"]["volume"] == 30))
    check("two clients both get a change made by one", all(state is not None for state in both))
    await home_assistant.until("the speaker volume reaches Home Assistant", lambda: round(home_assistant.value("speaker_volume") or 0) == 30)
    await until("the volume is stored at the end", lambda: stored_volume() == 30)
    home_assistant.api.media_player_command(home_assistant.keys["speaker"], command=MediaPlayerCommand.MUTE)
    await panel.until(lambda state: state["voice"]["media_muted"])
    panel.set("volume", 50, "drag")
    await home_assistant.until("a volume drag reaches Home Assistant at once", lambda: round(home_assistant.value("speaker_volume") or 0) == 50, 2)
    check("a volume drag is not stored yet", stored_volume() == 30, stored_volume())
    check("a volume drag unmutes the media", (await panel.until(lambda state: not state["voice"]["media_muted"], 2)) is not None)
    await until("a drag without end is stored after a second", lambda: stored_volume() == 50, 3)
    other.set("volume", 60, "drag")
    await asyncio.sleep(0.3)
    other.close()
    await until("a drag is stored when its client leaves", lambda: stored_volume() == 60, 0.5)


async def toggles(panel, home_assistant):
    panel.set("auto_brightness", True)
    await home_assistant.until("Auto from the panel turns the switch on", lambda: home_assistant.value("auto_brightness") is True)
    check("Auto reaches plain Auto", await panel.until(lambda state: state["display"]["auto"] and state["display"]["brightness"] == 37, 10) is not None, panel.state["display"])
    panel.set("auto_brightness", False)
    await home_assistant.until("Auto off from the panel turns the switch off", lambda: home_assistant.value("auto_brightness") is False)
    panel.set("voice_mode", "button")
    await home_assistant.until("the mode from the panel reaches the select", lambda: home_assistant.value("voice_assistant") == "Button only")
    panel.set("voice_mode", "wake-word")
    await never("wake-word without a remembered mode or a model changes nothing", lambda: home_assistant.value("voice_assistant") != "Button only", 1.0)
    home_assistant.select("voice_assistant", WAKE_WORD_IN_HA)
    check("a wake word mode chosen in Home Assistant is remembered", await panel.until(lambda state: state["voice"]["wake_word_mode"] == "wake-word") is not None, panel.state["voice"])
    await until("it opens the microphone", lambda: live_recorders(), 5)
    panel.set("voice_mode", "off")
    await home_assistant.until("Off from the panel", lambda: home_assistant.value("voice_assistant") == "Off")
    await until("Off closes the microphone", lambda: not live_recorders(), 3)
    panel.set("voice_mode", "wake-word")
    await home_assistant.until("wake-word from the panel brings the remembered mode back", lambda: home_assistant.value("voice_assistant") == WAKE_WORD_IN_HA)
    panel.set("voice_mode", "off")
    await home_assistant.until("Off again", lambda: home_assistant.value("voice_assistant") == "Off")


async def drag(ui, control, values, rate, during=None):
    for index, value in enumerate(values):
        ui.set(control, value, "drag")
        if during and index == len(values) // 2:
            during()
        await asyncio.sleep(1 / rate)
    ui.set(control, values[-1], "end")


async def home_assistant_during_a_drag(panel, home_assistant):
    await drag(panel, "brightness", list(range(20, 61)), 30, lambda: home_assistant.number("display_brightness", 90))
    await home_assistant.until("a panel drag ends at its last value after Home Assistant set one during it", lambda: round(home_assistant.value("display_brightness") or 0) == 60)
    check("the backlight holds the panel's end", duty() == 1000, duty())
    await drag(panel, "volume", list(range(10, 71, 2)), 8, lambda: home_assistant.number("speaker_volume", 20))
    await home_assistant.until("a volume drag ends at its last value after Home Assistant set one during it", lambda: round(home_assistant.value("speaker_volume") or 0) == 70)
    await until("the end of the volume drag is stored", lambda: stored_volume() == 70)


async def a_dead_client(panel, home_assistant):
    dead = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    dead.connect(SOCKET)
    panel.set("auto_brightness", True)
    await home_assistant.until("plain Auto before the dead client", lambda: home_assistant.value("auto_brightness") is True and round(home_assistant.value("display_brightness") or 0) == 37, 10)
    await panel.measure_from_now()
    values = [20 + (step * 7) % 60 for step in range(8 * 20)]
    drops = log_count(DROPPED_CLIENT)
    reading = asyncio.ensure_future(panel.drain(len(values) / 8))
    marks = {}
    start = time.monotonic()
    for step, value in enumerate(values):
        panel.set("volume", value, "drag")
        elapsed = time.monotonic() - start
        if "light" not in marks and elapsed > 3:
            marks["light"] = elapsed
            write(f"{SENSOR}/in_illuminance_raw", BRIGHT_ROOM)
        if "light seen" not in marks and round(home_assistant.value("display_brightness") or 0) > 37:
            marks["light seen"] = elapsed
        if "mute" not in marks and elapsed > 6:
            marks["mute"] = elapsed
            home_assistant.switch("microphone_mute", True)
        if "mute seen" not in marks and "mute" in marks and panel.state["voice"]["muted"]:
            marks["mute seen"] = elapsed
            home_assistant.switch("microphone_mute", False)
        if "dropped" not in marks and log_count(DROPPED_CLIENT) > drops:
            marks["dropped"] = elapsed
        await asyncio.sleep(1 / 8)
    panel.set("volume", values[-1], "end")
    await reading
    check("the light loop keeps following the sensor", "light seen" in marks and marks["light seen"] - marks["light"] < 6, marks)
    check("voice settings from Home Assistant still reach the panel", "mute seen" in marks and marks["mute seen"] - marks["mute"] < 2, marks)
    check("the live client keeps getting states", panel.gaps and max(panel.gaps) < 1.2, max(panel.gaps or [0]))
    check("the dead client is dropped while the live one is measured", "dropped" in marks, marks)
    dead.settimeout(5)
    try:
        while dead.recv(1 << 20):
            pass
        dropped = True
    except OSError as error:
        dropped = not isinstance(error, socket.timeout)
    check("the agent drops the client that does not read", dropped)
    dead.close()
    write(f"{SENSOR}/in_illuminance_raw", LIT_ROOM)
    panel.set("auto_brightness", False)
    await home_assistant.until("Auto off after the dead client", lambda: home_assistant.value("auto_brightness") is False)


async def screens_and_switch(panel, home_assistant):
    shown = duty()
    write(SWITCH, "off")
    panel.set("brightness", 25, "end")
    await never("the control centre switched off drops a set", lambda: duty() != shown, 0.8)
    os.remove(SWITCH)
    panel.set("brightness", 25, "drag")
    panel.screen("dashboard")
    panel.set("brightness", 30, "end")
    await until("an end right after the screen changed still counts", lambda: duty() == 500, 2)
    await home_assistant.until("it reaches Home Assistant", lambda: round(home_assistant.value("display_brightness") or 0) == 30)
    await asyncio.sleep(1.1)
    panel.set("brightness", 35, "drag")
    panel.set("brightness", 35, "end")
    await never("a drag or an end later than a second after the screen changed is dropped", lambda: duty() != 500, 0.8)
    panel.screen("control-centre")
    panel.set("display_off")
    await home_assistant.until("Display off from the panel turns the light off", lambda: home_assistant.value("display") is False)
    panel.set("brightness", 70, "end")
    await never("a brightness while the display is off is dropped", lambda: duty() != 500, 0.8)
    home_assistant.light(state=True)
    await home_assistant.until("the light back on", lambda: home_assistant.value("display") is True)


async def mute_during_listen(panel, home_assistant, api):
    home_assistant.select("voice_assistant", "Button only")
    await home_assistant.until("Button only before a Listen run", lambda: home_assistant.value("voice_assistant") == "Button only")
    stops = home_assistant.stops
    api.button_command(home_assistant.keys["listen"])
    await until("Listen opens the microphone", lambda: live_recorders(), 3)
    panel.set("microphone_mute", True)
    await until("a mute during a Listen run closes the microphone", lambda: not live_recorders(), 1)
    await until("the Listen run is stopped", lambda: home_assistant.stops > stops, 2)
    await never("the stopped run does not open it again", lambda: live_recorders(), 1.5)
    panel.set("microphone_mute", False)
    await home_assistant.until("unmuted after the Listen run", lambda: home_assistant.value("microphone_mute") is False)
    await never("the unmute does not restart the run", lambda: live_recorders(), 1.5)


async def microphone_mute(panel, home_assistant, api):
    home_assistant.select("voice_assistant", WAKE_WORD_IN_HA)
    await until("the wake word in Home Assistant opens the microphone", lambda: live_recorders(), 5)
    panel.set("microphone_mute", True)
    await until("the mute from the panel closes the microphone", lambda: not live_recorders(), 2)
    await home_assistant.until("the Microphone mute switch turns on", lambda: home_assistant.value("microphone_mute") is True)
    await home_assistant.until("Voice status says Microphone off", lambda: home_assistant.value("voice_status") == "Microphone off")
    check("the mute is stored", read(MUTE_FILE) == "on", read(MUTE_FILE))
    voice = (await panel.until(lambda state: state["voice"]["muted"] and state["voice"]["mode"] == "wake-word") or panel.state)["voice"]
    check("the panel sees the mute and the mode is kept", (voice["muted"], voice["mode"], voice["status"]) == (True, "wake-word", "Microphone off"), voice)
    started = recorders_started()
    home_assistant.select("voice_assistant", "Button only")
    await asyncio.sleep(0.6)
    home_assistant.select("voice_assistant", WAKE_WORD_IN_HA)
    await never("a mode change from Home Assistant keeps the microphone closed", lambda: recorders_started() != started or live_recorders(), 3)
    api.button_command(home_assistant.keys["listen"])
    await until("Listen is refused while muted", lambda: log_count("Listen refused while muted") >= 1, 3)
    check("Listen opens no microphone", recorders_started() == started and not live_recorders())
    await asyncio.sleep(0.6)
    home_assistant.switch("microphone_mute", False)
    await until("unmuting from Home Assistant restores the mode", lambda: live_recorders(), 5)
    check("the unmute is stored", read(MUTE_FILE) == "off", read(MUTE_FILE))
    home_assistant.switch("microphone_mute", True)
    await until("the mute from Home Assistant closes the microphone", lambda: not live_recorders(), 2)


async def reduce_motion(panel, home_assistant):
    check("Reduce motion starts off", panel.state["display"]["reduce_motion"] is False and home_assistant.value("reduce_motion") is False, panel.state["display"])
    home_assistant.switch("reduce_motion", True)
    state = await panel.until(lambda state: state["display"]["reduce_motion"] is True, 2)
    check("Reduce motion from Home Assistant reaches the panel at once", state is not None, panel.state["display"])
    await home_assistant.until("the switch shows on", lambda: home_assistant.value("reduce_motion") is True)
    check("it is stored", "reduce-motion=on" in (read(VOICE_FILE) or "").splitlines(), read(VOICE_FILE))


async def run():
    key = await provision()
    write(f"{STUBS}/key", key)
    await asyncio.sleep(1)
    api, home_assistant = await connect(key)
    panel = await Ui.open()
    await facts_and_gates(panel)
    await bad_input(panel, home_assistant)
    await two_clients(panel, home_assistant)
    await toggles(panel, home_assistant)
    await home_assistant_during_a_drag(panel, home_assistant)
    await a_dead_client(panel, home_assistant)
    await screens_and_switch(panel, home_assistant)
    await mute_during_listen(panel, home_assistant, api)
    await microphone_mute(panel, home_assistant, api)
    await reduce_motion(panel, home_assistant)
    panel.close()
    await api.disconnect()


async def restarted():
    started = recorders_started()
    api, home_assistant = await connect(read(f"{STUBS}/key"))
    await home_assistant.until("the mute is back after a restart", lambda: home_assistant.value("microphone_mute") is True)
    check("the mode is kept over the restart", home_assistant.value("voice_assistant") == WAKE_WORD_IN_HA, home_assistant.value("voice_assistant"))
    await never("a muted panel opens no microphone after a restart", lambda: recorders_started() != started, 4)
    await home_assistant.until("Reduce motion is back after a restart", lambda: home_assistant.value("reduce_motion") is True)
    panel = await Ui.open()
    check("the panel sees the mute after a restart", panel.state["voice"]["muted"] is True, panel.state["voice"])
    check("and Reduce motion", panel.state["display"]["reduce_motion"] is True, panel.state["display"])
    panel.screen("control-centre")
    panel.set("microphone_mute", False)
    await until("unmuting from the panel opens the microphone", lambda: live_recorders(), 5)
    panel.set("voice_mode", "off")
    await until("Off closes it again", lambda: not live_recorders(), 3)
    panel.close()
    await api.disconnect()


async def storage_not_ready():
    api, home_assistant = await connect(read(f"{STUBS}/key"))
    check("the stored mute is off", read(MUTE_FILE) == "off", read(MUTE_FILE))
    await home_assistant.until("before storage is ready the microphone counts as muted", lambda: home_assistant.value("microphone_mute") is True)
    await home_assistant.until("and Voice status says Microphone off", lambda: home_assistant.value("voice_status") == "Microphone off")
    started = recorders_started()
    home_assistant.select("voice_assistant", WAKE_WORD_IN_HA)
    await never("the wake word opens no microphone before storage is ready", lambda: recorders_started() != started, 2)
    write(STORAGE_READY, "")
    await home_assistant.until("once storage is ready the stored mute applies", lambda: home_assistant.value("microphone_mute") is False, 8)
    await until("and the wake word opens the microphone", lambda: live_recorders(), 5)
    check("the file is unchanged", read(MUTE_FILE) == "off", read(MUTE_FILE))
    home_assistant.select("voice_assistant", "Off")
    await until("Off closes it", lambda: not live_recorders(), 3)
    await api.disconnect()


if sys.argv[1] == "prepare":
    prepare()
else:
    asyncio.run({"run": run, "restarted": restarted, "storage-not-ready": storage_not_ready}[sys.argv[1]]())
    sys.exit(0 if all(results) else 1)

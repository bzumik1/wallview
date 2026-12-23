import asyncio
import base64
import glob
import json
import math
import os
import struct
import sys
import threading
import time
import wave
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from aioesphomeapi import APIClient, SupportsResponseType, VoiceAssistantEventType as E, VoiceAssistantTimerEventType as T

STUBS = os.environ["STUBS"]
MEASURE = os.environ.get("MEASURE") == "1"
TOLERANCE = 45 if MEASURE else 150
HOLD_FILE = "/run/wallview/voice-test/filler-hold-ms"
RECORDS = "/run/wallview/voice-test"
BACKLIGHT = "/sys/class/backlight/backlight"
LEVEL = 833
LOWERED = 333
AGENT_LOG = f"{STUBS}/agent.log"
DROPPED_LINE = "voice: follow-up dropped, no indicator"
STOPPED_LINE = "voice: stopped on the panel"
CANCELLED_LINE = "voice: follow-up cancelled on the panel"
KEY_FILE = "/data/wallview/api.key"
RATE = 16000
WINDOW = 320
FILLER_TONE = 700
ANSWER_TONE = 500
FIRST_KEY = "0123456789abcdef"
OTHER_KEY = "fedcba9876543210"
TEXTS = ["Moment.", "One second.", "Hold on.", "On it."]
FILLERS = [(text, 0.5) for text in TEXTS[:3]] + [(TEXTS[3], 1.5)]
LOCAL = 0.03
SLOW = 2.4

UI_SOURCE = """
import json, socket, sys, threading, time
client = socket.socket(socket.AF_UNIX)
client.connect("/run/wallview/ui.sock")
def forward():
    for line in sys.stdin:
        client.sendall(line.encode())
threading.Thread(target=forward, daemon=True).start()
for raw in client.makefile("rb"):
    sys.stdout.write(json.dumps({"t": time.monotonic(), "line": json.loads(raw)}) + "\\n")
    sys.stdout.flush()
"""

failed = []


def check(name, condition):
    print(("ok   " if condition else "FAIL ") + name, flush=True)
    if not condition:
        failed.append(name)


def within(name, value, strict, loose, unit="ms"):
    low, high = strict if MEASURE else loose
    print(f"{name}: {value:.1f} {unit} (limits {low} to {high}{'' if MEASURE else ', loose; MEASURE=1 for the tight ones'})", flush=True)
    check(f"{name} is within {low} to {high} {unit}", low <= value <= high)


def tone(frequency, seconds, amplitude=12000):
    return b"".join(struct.pack("<h", int(amplitude * math.sin(2 * math.pi * frequency * n / RATE))) for n in range(int(RATE * seconds)))


def windows_of_tone(data, frequency):
    samples = struct.unpack(f"<{len(data) // 2}h", data[: len(data) // 2 * 2])
    step = 2 * math.pi * frequency / RATE
    found = 0
    for start in range(0, len(samples) - WINDOW + 1, WINDOW):
        window = samples[start : start + WINDOW]
        energy = sum(value * value for value in window)
        if energy < WINDOW * 3000 * 3000:
            continue
        real = sum(value * math.cos(step * n) for n, value in enumerate(window))
        imaginary = sum(value * math.sin(step * n) for n, value in enumerate(window))
        found += 2 * (real * real + imaginary * imaginary) / WINDOW / energy > 0.9
    return found


STARTED = []


class Ui:
    def __init__(self, as_ui, confirm=None, limit=None, stale=False, wake=None, wake_offset=0, stop_after_outcome=None, probe=None, stop_with_confirm=False):
        self.as_ui = as_ui
        self.wake = wake
        self.wake_offset = wake_offset
        self.wake_shown = []
        self.badges = []
        self.microphone = None
        self.stop_with_confirm = stop_with_confirm
        self.probe = probe
        self.marks = []
        self.stop_after_outcome = stop_after_outcome
        self.confirm = confirm
        self.limit = limit
        self.stale = stale
        self.lines = []
        self.answered = set()
        self.ended = set()
        self.previous_ids = []
        self.shown_at = []

    async def start(self):
        command = ["setpriv", "--reuid=64990", "--regid=64990", "--clear-groups"] if self.as_ui else []
        self.process = await asyncio.create_subprocess_exec(*command, "/usr/bin/python3", "-c", UI_SOURCE, stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE)
        self.reader = asyncio.create_task(self.read())
        STARTED.append(self)
        await asyncio.sleep(0.3)
        return self

    async def read(self):
        async for raw in self.process.stdout:
            entry = json.loads(raw)
            self.lines.append(entry)
            line = entry["line"]
            if line["type"] == "voice" and line["microphone"] is None and line["run"]:
                self.ended.add(line["run"])
            if line["type"] == "voice" and line["microphone"] == "speech" and line["run"] in self.ended:
                self.previous_ids.append(line)
            if line["type"] == "voice":
                if self.wake is not None and line["microphone"] == "wake" and line["badge"] not in self.badges:
                    self.badges.append(line["badge"])
                    asyncio.get_running_loop().call_later(self.wake, self.answer_wake, line["badge"] + self.wake_offset)
                self.microphone = line["microphone"]
            if self.stop_with_confirm and line["type"] == "voice" and line["microphone"] == "speech" and line["follow_up"] and line["run"] not in self.answered:
                self.answered.add(line["run"])
                self.send({"type": "voice_stop", "run": line["outcome"]["run"]})
                self.answer(line["run"])
                continue
            if line["type"] == "voice_outcome" and self.probe is not None:
                self.marks.append(self.probe())
            if line["type"] == "voice_outcome" and self.stop_after_outcome is not None:
                self.send({"type": "voice_stop", "run": line["run"] + self.stop_after_outcome})
            wanted = self.confirm is not None and line["type"] == "voice" and line["microphone"] == "speech" and line["run"]
            if wanted and line["run"] not in self.answered and (self.limit is None or len(self.answered) < self.limit):
                self.answered.add(line["run"])
                asyncio.get_running_loop().call_later(self.confirm, self.answer, line["run"] - 1 if self.stale else line["run"])

    def answer_wake(self, badge):
        self.wake_shown.append(time.monotonic())
        self.send({"type": "voice_shown", "run": None, "microphone": "wake", "badge": badge})

    def answer(self, run):
        self.shown_at.append((run, time.monotonic()))
        self.send({"type": "voice_shown", "run": run, "microphone": "speech"})

    def send(self, message):
        if self.process.returncode is None:
            self.process.stdin.write((json.dumps(message) + "\n").encode())

    def of(self, kind, since=0.0):
        return [entry for entry in self.lines if entry["line"]["type"] == kind and entry["t"] >= since]

    async def wait(self, kind, condition=lambda line: True, since=0.0, timeout=8.0):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            for entry in self.of(kind, since):
                if condition(entry["line"]):
                    return entry
            await asyncio.sleep(0.002)
        return None

    async def stop(self):
        self.process.kill()
        await self.process.wait()
        self.reader.cancel()


def stub_timeline(path):
    with open(path) as file:
        return [tuple(int(value) for value in line.split()) for line in file]


def span_of_tone(files, frequency, window=160):
    step = 2 * math.pi * frequency / RATE
    first = last = None
    for raw, times in files:
        with open(raw, "rb") as file:
            data = file.read()
        samples = struct.unpack(f"<{len(data) // 2}h", data[: len(data) // 2 * 2])
        marks = stub_timeline(times)

        def clock(sample):
            moment, offset = [mark for mark in marks if mark[1] <= sample * 2][-1]
            return (moment + (sample * 2 - offset) / 2 / RATE * 1e9) / 1e6

        for start in range(0, len(samples) - window + 1, window):
            part = samples[start : start + window]
            real = sum(value * math.cos(step * n) for n, value in enumerate(part))
            imaginary = sum(value * math.sin(step * n) for n, value in enumerate(part))
            if 2 * math.hypot(real, imaginary) / window > 6000:
                first = clock(start) if first is None else first
                last = clock(start + window)
    return first, last


class Backlight:
    def __init__(self):
        self.samples = []

    async def start(self):
        self.task = asyncio.create_task(self.poll())
        await asyncio.sleep(0.1)
        return self

    async def poll(self):
        last = None
        while True:
            try:
                with open(f"{BACKLIGHT}/brightness") as file:
                    value = int(file.read().strip())
            except (ValueError, OSError):
                value = None
            if value is not None and value != last:
                self.samples.append((time.monotonic(), time.time(), value))
                last = value
            await asyncio.sleep(0.004)

    def since(self, moment):
        return [sample for sample in self.samples if sample[0] >= moment]

    def current(self):
        return self.samples[-1][2]

    async def sign(self, since, baseline=LEVEL, timeout=3.0):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            for sample in self.since(since):
                if sample[2] != baseline:
                    return sample
            await asyncio.sleep(0.005)
        return None

    def power(self):
        with open(f"{BACKLIGHT}/bl_power") as file:
            return file.read().strip()


class Panel:
    def __init__(self):
        psk = None
        if os.path.exists(KEY_FILE):
            with open(KEY_FILE) as file:
                psk = file.read().strip()
        self.api = APIClient("127.0.0.1", 6053, None, noise_psk=psk)
        self.starts = asyncio.Queue()
        self.chunks = 0
        self.chunk_log = []
        self.stop_times = []
        self.aborts = []
        self.start_times = []
        self.pressed_at = None
        self.actions = []
        self.files = []
        self.ui = None
        self.states = {}
        self.finished = []

    async def connect(self):
        await self.api.connect(login=True)
        entities, services = await self.api.list_entities_services()
        self.entities = {entity.object_id: entity for entity in entities}
        self.services = {service.name: service for service in services}
        self.api.subscribe_home_assistant_states_and_services(lambda state: None, self.actions.append, lambda entity, attribute: None)
        self.api.subscribe_states(lambda state: self.states.__setitem__(state.key, getattr(state, "state", None)))
        self.api.subscribe_voice_assistant(handle_start=self.started, handle_stop=self.stopped, handle_audio=self.heard, handle_announcement_finished=self.announced)
        await asyncio.sleep(0.5)

    async def started(self, conversation_id, flags, audio_settings, wake_word_phrase):
        self.start_times.append(time.monotonic())
        await self.starts.put(flags)
        return 0

    async def stopped(self, abort):
        self.stop_times.append(time.monotonic())
        if abort:
            self.aborts.append(time.monotonic())

    async def announced(self, message):
        self.finished.append(message.success)

    async def heard(self, data, data2=None):
        self.chunks += 1
        self.chunk_log.append((time.monotonic(), time.time(), any(data)))

    async def call(self, name, data):
        response = await self.api.execute_service(self.services[name], data, return_response=name == "voice_fillers_use", timeout=10)
        return response

    async def use(self, key):
        response = await self.call("voice_fillers_use", {"key": key, "key_2": key, "wake_word": "Okay Nabu", "wake_word_2": ""})
        return json.loads(response.response_data) if response.success else None

    async def push(self, key):
        results = []
        for index, (text, seconds) in enumerate(FILLERS):
            audio = base64.b64encode(tone(FILLER_TONE, seconds)).decode()
            results.append((await self.call("voice_fillers_put", {"key": key, "index": index, "count": len(FILLERS), "text": text, "audio": audio})).success)
        results.append((await self.call("voice_fillers_commit", {"key": key, "count": len(FILLERS), "language": "en"})).success)
        return all(results)

    async def run(self, answer_after, request="Turn on the light", continued=False, follow_up=False, until=None, during=None):
        records = set(glob.glob(f"{RECORDS}/*.json"))
        played = set(glob.glob(f"{STUBS}/played/*.raw"))
        self.chunk_log = []
        if not follow_up:
            self.pressed_at = time.monotonic()
            self.api.button_command(self.entities["listen"].key)
        flags = await asyncio.wait_for(self.starts.get(), 10)
        event = self.api.send_voice_assistant_event
        event(E.VOICE_ASSISTANT_RUN_START, {})
        event(E.VOICE_ASSISTANT_STT_START, {})
        if during:
            await during()
        heard = self.chunks
        for _ in range(100):
            if self.chunks >= heard + 5:
                break
            await asyncio.sleep(0.05)
        event(E.VOICE_ASSISTANT_STT_VAD_START, {})
        await asyncio.sleep(0.3)
        self.started_at = time.monotonic()
        event(E.VOICE_ASSISTANT_STT_VAD_END, {})
        await asyncio.sleep(0.05)
        event(E.VOICE_ASSISTANT_STT_END, {"text": request})
        if until:
            await until()
        else:
            await asyncio.sleep(answer_after)
        event(E.VOICE_ASSISTANT_INTENT_END, {"conversation_id": "c1", "continue_conversation": "1" if continued else "0"})
        event(E.VOICE_ASSISTANT_TTS_START, {"text": "ok"})
        event(E.VOICE_ASSISTANT_TTS_STREAM_START, {})
        event(E.VOICE_ASSISTANT_TTS_END, {"url": "http://ha/x.wav"})
        event(E.VOICE_ASSISTANT_RUN_END, {})
        answer = tone(ANSWER_TONE, 0.6)
        for start in range(0, len(answer), 1024):
            self.api.send_voice_assistant_audio(answer[start : start + 1024])
            await asyncio.sleep(0.02)
        event(E.VOICE_ASSISTANT_TTS_STREAM_END, {})
        self.record_seen_at = None
        for _ in range(200):
            if set(glob.glob(f"{RECORDS}/*.json")) - records:
                self.record_seen_at = time.monotonic()
                break
            await asyncio.sleep(0.05)
        await asyncio.sleep(0.3)
        new = sorted(set(glob.glob(f"{RECORDS}/*.json")) - records)
        record = {}
        if new:
            with open(new[0]) as file:
                record = json.load(file)
        sound = b""
        self.files = []
        for path in sorted(set(glob.glob(f"{STUBS}/played/*.raw")) - played):
            self.files.append((path, path[:-4] + ".times"))
            with open(path, "rb") as file:
                sound += file.read()
        self.record_path = new[0] if new else None
        return flags, record, windows_of_tone(sound, FILLER_TONE), windows_of_tone(sound, ANSWER_TONE)


def outcome(record):
    prelude = record.get("prelude") or {}
    return prelude.get("filler"), prelude.get("filler_skip")


async def pushed(panel):
    switch = panel.entities.get("filler_words")
    check("the Filler words switch is listed", switch is not None and switch.name == "Filler words")
    shapes = {name: (service.supports_response, [argument.name for argument in service.args]) for name, service in panel.services.items() if name.startswith("voice_fillers_")}
    check(
        "the three actions are listed with their arguments",
        shapes
        == {
            "voice_fillers_use": (SupportsResponseType.ONLY, ["key", "key_2", "wake_word", "wake_word_2"]),
            "voice_fillers_put": (SupportsResponseType.STATUS, ["key", "index", "count", "text", "audio"]),
            "voice_fillers_commit": (SupportsResponseType.STATUS, ["key", "count", "language"]),
        },
    )
    wanted = [action for action in panel.actions if action.service == "esphome.wallview_voice_fillers_wanted"]
    check("the panel asks for filler words once", len(wanted) == 1 and wanted[0].is_event)

    answer = await panel.use(FIRST_KEY)
    check("no set is held at first", answer == {"protocol": 2, "held": [], "active": "", "max_files": 24, "min_file_bytes": 6400, "max_file_bytes": 48000, "max_set_bytes": 786432})
    _, record, filler, answered = await panel.run(SLOW)
    check("without a set only the thinking sound plays", outcome(record) == (None, "no_set") and filler == 0 and answered > 10)

    check("a set is pushed", await panel.push(FIRST_KEY))
    answer = await panel.use(FIRST_KEY)
    check("the pushed set is held and active", answer["held"] == [FIRST_KEY] and answer["active"] == FIRST_KEY)

    _, record, filler, answered = await panel.run(SLOW)
    text, _ = outcome(record)
    check("a slow answer gets a filler for a command", text in TEXTS and record["prelude"]["filler_key"] == FIRST_KEY and record["prelude"]["filler_cut"] is False)
    check("the filler is heard and the answer after it", filler >= 15 and answered > 10)
    timing = record["timing_ms"]
    check("the filler starts 400 ms after speech to text", 350 <= timing["filler"] - timing["stt_end"] <= 700)

    _, record, filler, _ = await panel.run(LOCAL)
    check("a local answer gets no filler", outcome(record) == (None, "blocked") and filler == 0 and "filler" not in record["timing_ms"])

    _, record, filler, answered = await panel.run(0.6, request="What is the time")
    text, _ = outcome(record)
    prelude = record["prelude"]
    check("an answer that overtakes a filler waits for its end", text in TEXTS and prelude["filler_cut"] is False and answered > 10)
    check("the run tells the gap and the delay it caused", (prelude["filler_gap_ms"] or 0) > 0 and (prelude["filler_delay_ms"] or 0) > 0)
    if text in dict(FILLERS) and prelude["filler_gap_ms"] is not None:
        word_start, word_end = span_of_tone(panel.files, FILLER_TONE)
        reply_start, _ = span_of_tone(panel.files, ANSWER_TONE)
        within("the filler is heard to its end, its length off by", abs((word_end - word_start) - dict(FILLERS)[text] * 1000), (0, 60), (0, 200))
        within("the gap between the word and the answer is off the agent's by", abs((reply_start - word_end) - prelude["filler_gap_ms"]), (0, 60), (0, 200))

    _, record, _, _ = await panel.run(SLOW, continued=True)
    check("a run that asks back gets a filler", outcome(record)[0] in TEXTS)
    flags, record, filler, _ = await panel.run(SLOW, follow_up=True)
    check("the follow-up run after it gets none", flags == 0 and record.get("mode") == "continue" and outcome(record) == (None, "blocked") and filler == 0)

    panel.api.switch_command(panel.entities["filler_words"].key, False)
    await asyncio.sleep(0.3)
    _, record, filler, _ = await panel.run(SLOW)
    check("switched off, no filler plays", outcome(record) == (None, "off") and filler == 0)
    _, record, filler, _ = await panel.run(LOCAL)
    check("switched off, a local answer reports the same", outcome(record) == (None, "off") and filler == 0)
    panel.api.switch_command(panel.entities["filler_words"].key, True)
    await asyncio.sleep(0.3)

    await panel.use(OTHER_KEY)
    _, record, filler, _ = await panel.run(SLOW)
    check("another voice gets no filler", outcome(record) == (None, "no_set") and filler == 0)


async def restarted(panel):
    _, record, filler, _ = await panel.run(SLOW)
    check("after a restart no filler plays until the key is sent", outcome(record) == (None, "no_set") and filler == 0)
    answer = await panel.use(FIRST_KEY)
    check("the set survived the restart", answer["held"] == [FIRST_KEY] and answer["active"] == FIRST_KEY)
    _, record, filler, _ = await panel.run(SLOW)
    check("and plays again", outcome(record)[0] in TEXTS and filler >= 15)


def milliseconds(entry):
    return entry["t"] * 1000


async def events(panel):
    played_at_start = len(glob.glob(f"{STUBS}/played/*.raw"))
    await panel.use(FIRST_KEY)
    root = await Ui(False).start()
    root.send({"type": "screen", "name": "voice"})
    root.send({"type": "voice_levels", "on": True})
    await asyncio.sleep(0.3)
    begin = time.monotonic()
    await panel.run(LOCAL)
    check("a client that is not the wallview-ui user cannot turn levels or the words on", not root.of("voice_level", begin) and not root.of("voice_heard", begin))
    await root.stop()

    ui = await Ui(True, confirm=0.0).start()
    ui.send({"type": "screen", "name": "dashboard"})
    await asyncio.sleep(0.2)
    begin = time.monotonic()
    await panel.run(SLOW)
    check("without the voice screen no words are sent", not ui.of("voice_heard", begin))
    check("without voice_levels no level lines are sent", not ui.of("voice_level", begin))
    check("the filler event is sent once without either", len(ui.of("voice_filler", begin)) == 1)

    ui.send({"type": "screen", "name": "voice"})
    ui.send({"type": "voice_levels", "on": True})
    await asyncio.sleep(0.3)
    played_before = set(glob.glob(f"{STUBS}/played/*.raw"))
    begin = time.monotonic()
    _, record, _, _ = await panel.run(SLOW, request="Zapni světlo v " + "obývacím pokoji " * 20)
    voices = [entry for entry in ui.of("voice", begin)]
    run_id = voices[-1]["line"]["run"]
    heard = ui.of("voice_heard", begin)
    check("the recognised words are sent once, within 200 bytes, with the end kept", len(heard) == 1 and heard[0]["line"]["run"] == run_id and len(heard[0]["line"]["text"].encode()) <= 200 and heard[0]["line"]["text"].startswith("…") and heard[0]["line"]["text"].endswith("pokoji "))

    await asyncio.sleep(0.5)
    troubles = [entry["line"]["audio_trouble"] for entry in ui.of("voice", 0.0)]
    before = [entry["line"]["audio_trouble"] for entry in ui.of("voice", 0.0) if entry["t"] < begin]
    growth = troubles[-1] - (before[-1] if before else 0)
    plays = len(set(glob.glob(f"{STUBS}/played/*.raw")) - played_before)
    check("the voice line carries the count of overruns and underruns, which never falls", troubles == sorted(troubles))
    check("one run adds at least the 100 overruns of its capture and the underrun of each aplay it started", plays >= 1 and growth >= 100 + plays)
    everything = len(glob.glob(f"{STUBS}/played/*.raw")) - played_at_start
    check("every capture adds 100 and every aplay of the session one, answers, cues and sounds included", troubles[-1] % 100 == everything % 100 and troubles[-1] >= 100 + everything)
    check("the thinking sound's run record counts the underrun aplay logged", record["prelude"]["underruns"] == 1)

    listening = [entry for entry in voices if entry["line"]["microphone"] == "speech"]
    quiet = [entry for entry in voices if entry["line"]["microphone"] is None and entry["t"] > listening[-1]["t"]][0]
    inside = [entry for entry in ui.of("voice_level", begin) if entry["line"]["in"] is not None]
    check("input levels come only while the microphone is speech", len(inside) > 5 and all(listening[0]["t"] - 0.05 <= entry["t"] <= quiet["t"] + 0.05 for entry in inside) and all(entry["line"]["out"] is None and entry["line"]["run"] == run_id for entry in inside))
    check("input levels are 0-255 integers", all(isinstance(entry["line"]["in"], int) and 0 <= entry["line"]["in"] <= 255 for entry in inside))

    thinking = [entry for entry in voices if entry["line"]["phase"] == "thinking"][0]
    within("a phase change reaches the client after the end of speech event", 1000 * (thinking["t"] - panel.started_at), (0, 50), (0, 500))
    speaking = [entry for entry in voices if entry["line"]["phase"] == "speaking"][0]

    outputs = [entry for entry in ui.of("voice_level", begin) if entry["line"]["out"] is not None]
    check("output lines carry no input level", len(outputs) > 0 and all(entry["line"]["in"] is None and entry["line"]["run"] == run_id for entry in outputs))
    check("the answer's 0.6 s are 17 to 19 blocks of 32 ms", 17 <= len(outputs) <= 19)
    check("output levels follow the tone, loud", all(entry["line"]["out"] > 230 for entry in outputs))
    ahead = [entry["line"]["at"] - milliseconds(entry) for entry in outputs]
    within("the latest output level arrives before it is heard by", min(ahead), (0, 505), (-120, 505))
    check("no output level arrives more than 500 ms before it is heard", max(ahead) <= 505)
    steps = [b["line"]["at"] - a["line"]["at"] for a, b in zip(outputs, outputs[1:])]
    print(f"output level steps {steps}", flush=True)
    check("output levels are one block apart", all((32 <= step <= 50) if MEASURE else (25 <= step <= 120) for step in steps))
    first, last = span_of_tone(panel.files, ANSWER_TONE)
    within("the first output level is stamped off the answer's first sample heard by", abs(outputs[0]["line"]["at"] - first), (0, 45), (0, 150))
    check("the thinking sound and the filler word never make output levels", all(entry["line"]["at"] > first - TOLERANCE for entry in outputs))

    filler = ui.of("voice_filler", begin)
    check("one filler event per run", len(filler) == 1)
    event = filler[0]["line"]
    text, _ = outcome(record)
    seconds = dict(FILLERS)[text]
    check("the event carries the run, the phrase's duration and one level per 32 ms block", event["run"] == run_id and event["until"] - event["at"] == int(seconds * 1000) and len(event["levels"]) == math.ceil(seconds * RATE / 512) and all(level > 230 for level in event["levels"]))
    start, end = span_of_tone(panel.files, FILLER_TONE)
    within("at is off the phrase's first sample heard by", abs(event["at"] - start), (0, 45), (0, 150))
    within("until is off its last sample heard by", abs(event["until"] - end), (0, 45), (0, 150))
    lead = event["at"] - milliseconds(filler[0])
    prelude = record["prelude"]
    delivery = (filler[0]["t"] * 1e6 - prelude["filler_committed_us"]) / 1000
    sent = (filler[0]["t"] * 1e6 - prelude["filler_event_us"]) / 1000
    print(f"agent push to client {sent:.1f} ms", flush=True)
    within("the event is delivered after the commit", delivery, (0, 25), (0, 250))
    within("the event leads the first sample by about 80 ms", lead, (60, 100), (20, 160))
    within("the agent's stamped lead", prelude["filler_lead_us"] / 1000, (65, 90), (40, 120))
    within("the agent's stamp at the write is off the event's at by", abs(prelude["filler_heard_us"] / 1000 - event["at"]), (0, 15), (0, 60))
    check("the event comes in phase thinking", event["at"] < milliseconds(speaking) + 50 and filler[0]["t"] > thinking["t"])

    ui.send({"type": "voice_levels", "on": False})
    await asyncio.sleep(0.3)
    begin = time.monotonic()
    await panel.run(LOCAL)
    check("voice_levels off stops the level lines, the words still come", not ui.of("voice_level", begin) and len(ui.of("voice_heard", begin)) == 1)

    ui.send({"type": "voice_levels", "on": True})
    await asyncio.sleep(0.3)
    begin = time.monotonic()

    async def answer_in_the_window():
        entry = await ui.wait("voice_filler", since=begin)
        check("the filler event arrives before the answer", entry is not None)

    with open(HOLD_FILE, "w") as hold:
        hold.write("600")
    try:
        _, record, filler_windows, answered = await panel.run(0, until=answer_in_the_window)
    finally:
        os.remove(HOLD_FILE)
    arrived = ui.of("voice_filler", begin)
    check("an answer inside the lead window wins: no phrase is heard", len(arrived) == 1 and filler_windows == 0 and answered > 10)
    check("and the run says why", outcome(record) == (None, "blocked") and record["prelude"]["filler_cut"] is False and record["prelude"]["ended"] == "answer")
    speaking = [entry for entry in ui.of("voice", begin) if entry["line"]["phase"] == "speaking"]
    check("the phase goes to speaking at the answer", len(speaking) == 1 and speaking[0]["t"] > arrived[0]["t"])
    within("the phase goes to speaking after the event", 1000 * (speaking[0]["t"] - arrived[0]["t"]), (0, 40), (0, 600))

    panel.api.switch_command(panel.entities["thinking_sound"].key, False)
    await asyncio.sleep(0.3)
    begin = time.monotonic()
    _, record, _, answered = await panel.run(LOCAL)
    plain = [entry for entry in ui.of("voice_level", begin) if entry["line"]["out"] is not None]
    first, _ = span_of_tone(panel.files, ANSWER_TONE)
    check("the plain answer stream, without the thinking sound, makes output levels too", answered > 10 and 17 <= len(plain) <= 19 and "prelude" not in record)
    within("stamped from the measured queue as well, off the first sample heard by", abs(plain[0]["line"]["at"] - first), (0, 45), (0, 150))
    panel.api.switch_command(panel.entities["thinking_sound"].key, True)
    await asyncio.sleep(0.3)

    await ui.stop()


def log_count(text):
    with open(AGENT_LOG) as file:
        return file.read().count(text)


def settled(backlight, level):
    return backlight.current() == level


async def gate(panel):
    backlight = await Backlight().start()
    await panel.use(FIRST_KEY)

    async def drain():
        while not panel.starts.empty():
            panel.starts.get_nowait()

    shown = {}

    async def watched():
        shown["sign"] = await backlight.sign(panel.pressed_at)
        await asyncio.sleep(0.15)
        client = await Ui(False).start()
        state = await client.wait("state", timeout=3)
        shown["facts"] = state["line"]["display"]["brightness"] if state else None
        await client.stop()
        await asyncio.sleep(2.0)
        shown["window"] = backlight.since(shown["sign"][0])

    await drain()
    _, record, _, answered = await panel.run(LOCAL, continued=True, during=watched)
    sign = shown["sign"]
    check("without a UI the backlight sign starts after 500 ms", sign is not None and 0.45 <= sign[0] - panel.pressed_at <= 1.3 and sign[2] == LOWERED)
    print(f"sign after {1000 * (sign[0] - panel.pressed_at):.0f} ms", flush=True)
    check("no block reaches Home Assistant before the backlight was dropped", len(panel.chunk_log) > 0 and all(entry[0] > sign[0] for entry in panel.chunk_log))
    check("the wake cue plays with the sign although Wake sound is off", any(sign[1] - 0.05 <= int(os.path.basename(path)[:-4]) / 1e9 <= sign[1] + 0.5 for path, _ in panel.files))
    values = [sample[2] for sample in shown["window"]]
    check("the backlight breathes between 40 % and the level", min(values) == LOWERED and max(values) >= LEVEL - 15 and all(LOWERED <= value <= LEVEL for value in values))
    check("it moves in small steps, never a flash", all(abs(b - a) <= 60 for a, b in zip(values, values[1:])) and len(values) > 40)
    check("the facts keep reporting the level during the sign", shown["facts"] == 50)
    await asyncio.sleep(0.4)
    check("the level is back at once when the speech stage ends", settled(backlight, LEVEL) and backlight.samples[-1][0] < time.monotonic() - 0.3)
    await asyncio.sleep(1.5)
    check("Follow-up listening acts as off after a run with the sign", panel.starts.empty())
    check("the answer plays as usual", answered > 10)

    with open(f"{BACKLIGHT}/brightness", "w") as file:
        file.write("1\n")
    await asyncio.sleep(0.2)
    shown.clear()

    async def lowest():
        shown["sign"] = await backlight.sign(panel.pressed_at, baseline=1)

    await panel.run(LOCAL, during=lowest)
    check("at the lowest step the sign raises the backlight to 2.5 times", shown["sign"] is not None and shown["sign"][2] == 3)
    await asyncio.sleep(0.3)
    check("and the lowest step comes back", settled(backlight, 1))
    with open(f"{BACKLIGHT}/brightness", "w") as file:
        file.write(f"{LEVEL}\n")
    await asyncio.sleep(0.2)

    ui = await Ui(True, confirm=0.15).start()
    await drain()
    mark = time.monotonic()
    await panel.run(LOCAL)
    first = panel.chunk_log[0][0]
    check("a UI that answers keeps the backlight as it is", [sample for sample in backlight.since(mark) if sample[2] != LEVEL] == [])
    check("audio flows only after voice_shown of this run", len(ui.shown_at) == 1 and first > ui.shown_at[0][1] and first - ui.shown_at[0][1] < 0.3)
    check("nothing was sent before it", all(entry[0] > ui.shown_at[0][1] for entry in panel.chunk_log))
    await ui.stop()

    ui = await Ui(True, confirm=0.1, stale=True).start()
    root = await Ui(False, confirm=0.05).start()
    await drain()
    await panel.run(LOCAL, during=watched)
    sign = shown["sign"]
    check("a confirmation for an earlier run and one from a root client do not count", sign is not None and sign[0] - panel.pressed_at >= 0.45)
    check("so the sign comes and no block precedes it", all(entry[0] > sign[0] for entry in panel.chunk_log))
    await ui.stop()
    await root.stop()
    await asyncio.sleep(0.5)

    ui = await Ui(True).start()
    ui.send({"type": "voice_levels", "on": False})
    await asyncio.sleep(0.2)
    await drain()
    closed = {}

    async def closing():
        await ui.wait("voice", lambda line: line["microphone"] == "speech", since=panel.pressed_at)
        await asyncio.sleep(0.08)
        closed["at"] = time.monotonic()
        await ui.stop()
        shown["sign"] = await backlight.sign(panel.pressed_at)

    await panel.run(LOCAL, during=closing)
    sign = shown["sign"]
    check("the close of the UI's connection starts the sign at once", sign is not None and 0 <= sign[0] - closed["at"] <= 0.3 and sign[0] - panel.pressed_at < 0.5)
    check("and no block precedes the sign", all(entry[0] > sign[0] for entry in panel.chunk_log))
    await asyncio.sleep(0.5)

    ui = await Ui(True, confirm=0.0, limit=1).start()
    await drain()
    dropped = log_count(DROPPED_LINE)
    await panel.run(LOCAL, continued=True)
    flags = await asyncio.wait_for(panel.starts.get(), 6)
    played = set(glob.glob(f"{STUBS}/played/*.raw"))
    started = panel.start_times[-1]
    chunks, mark = panel.chunks, time.monotonic()
    await asyncio.sleep(1.5)
    stopped = [moment - started for moment in panel.stop_times if moment > started]
    print(f"the follow-up run is stopped {stopped} s after its start", flush=True)
    check("a follow-up run that gets no voice_shown is stopped after 500 ms and ends the conversation", flags == 0 and len(stopped) == 1 and 0.45 <= stopped[0] <= 0.9 and log_count(DROPPED_LINE) == dropped + 1)
    check("a dropped follow-up plays no cue", set(glob.glob(f"{STUBS}/played/*.raw")) == played)
    check("no block was sent for it and the backlight stayed", panel.chunks == chunks and [sample for sample in backlight.since(mark) if sample[2] != LEVEL] == [])
    check("and no further run starts", panel.starts.empty())
    await ui.stop()

    ui = await Ui(True, confirm=0.0).start()
    await drain()
    await panel.run(LOCAL, continued=True)
    flags = await asyncio.wait_for(panel.starts.get(), 6)
    played = set(glob.glob(f"{STUBS}/played/*.raw"))
    panel.chunk_log = []
    panel.api.send_voice_assistant_event(E.VOICE_ASSISTANT_RUN_START, {})
    panel.api.send_voice_assistant_event(E.VOICE_ASSISTANT_STT_START, {})
    await asyncio.sleep(1.0)
    check("its cue plays once its own voice_shown has arrived", len(set(glob.glob(f"{STUBS}/played/*.raw")) - played) >= 1)
    check("a follow-up run with its own voice_shown goes on", flags == 0 and log_count(DROPPED_LINE) == dropped + 1 and len(panel.chunk_log) > 5 and len(ui.shown_at) == 2)
    panel.api.send_voice_assistant_event(E.VOICE_ASSISTANT_RUN_END, {})
    await ui.stop()
    await asyncio.sleep(1.0)
    await drain()

    ui = await Ui(True, confirm=0.0).start()
    await drain()
    light = panel.entities["display"].key
    held = {}

    async def switching_off():
        await asyncio.sleep(0.6)
        panel.api.light_command(light, state=False)
        await asyncio.sleep(0.4)
        held["power"] = backlight_power()

    def backlight_power():
        with open(f"{BACKLIGHT}/bl_power") as file:
            return file.read().strip()

    await panel.run(LOCAL, during=switching_off)
    await asyncio.sleep(0.5)
    check("Display light off waits for the end of the speech stage", held["power"] == "0" and backlight_power() == "4")
    panel.api.light_command(light, state=True)
    await asyncio.sleep(0.5)
    check("and turning it on works again", backlight_power() == "0")
    await ui.stop()
    check("the voice line never shows speech with the previous run's id", all(not ui.previous_ids for ui in STARTED))


NEEDS_SCREEN = "Wake word in Home Assistant needs the panel's screen"
PAUSED = "Wake word paused while the display is off"
LISTENING = "Listening for the wake word"
WAKE_MODE = "Wake word in Home Assistant"


def set_power(value):
    with open(f"{BACKLIGHT}/bl_power", "w") as file:
        file.write(f"{value}\n")


def loud(panel, since):
    return [entry for entry in panel.chunk_log if entry[0] >= since and entry[2]]


def silent(panel, since):
    return [entry for entry in panel.chunk_log if entry[0] >= since and not entry[2]]


async def wake_mode(panel):
    mode = panel.entities["voice_assistant"].key

    def status():
        return panel.states.get(panel.entities["voice_status"].key)

    async def drain():
        while not panel.starts.empty():
            panel.starts.get_nowait()

    async def wake_run():
        flags = await asyncio.wait_for(panel.starts.get(), 10)
        panel.api.send_voice_assistant_event(E.VOICE_ASSISTANT_RUN_START, {})
        return flags

    def stops_since(moment):
        return [stopped - moment for stopped in panel.stop_times if stopped > moment]

    observer = await Ui(False).start()
    await drain()
    panel.chunk_log = []
    began = time.monotonic()
    panel.api.select_command(mode, WAKE_MODE)
    flags = await wake_run()
    await asyncio.sleep(3.5)
    stops = stops_since(began)
    lines = observer.of("voice", began)
    wake_lines = [entry for entry in lines if entry["line"]["microphone"] == "wake"]
    check("without a UI the mode starts a wake word run and waits for the badge", flags == 2 and len(wake_lines) >= 1)
    check("not one captured block reaches Home Assistant before a confirmation", len(panel.chunk_log) > 0 and not loud(panel, began))
    check("the stream stops 2 s after the mode started", len(stops) == 1 and 1.8 <= stops[0] <= 3.0)
    check("the voice line says wake only while it streams", wake_lines and lines[-1]["line"]["microphone"] is None and wake_lines[-1]["t"] - began <= stops[0] + 0.3)
    check("Voice status says the mode needs the panel's screen", status() == NEEDS_SCREEN)
    await asyncio.sleep(2.5)
    check("it does not start again by itself", panel.starts.empty())

    ui = await Ui(True, wake=0.4).start()
    panel.chunk_log = []
    ui.send({"type": "screen", "name": "dashboard"})
    connected = time.monotonic()
    flags = await wake_run()
    await asyncio.sleep(1.5)
    check("a new UI connection starts the wake word run again", flags == 2 and ui.wake_shown)
    check("the voice line carries the id of the wake period while it says wake", all((entry["line"]["badge"] is not None) == (entry["line"]["microphone"] == "wake") for entry in observer.of("voice")))
    shown = ui.wake_shown[0]
    check("the UI answered to the line that said wake", ui.of("voice", connected) and ui.of("voice", connected)[0]["line"]["microphone"] == "wake")
    check("blocks before the confirmation are zeros", len(silent(panel, connected)) > 0 and all(entry[0] > shown for entry in loud(panel, connected)))
    check("captured audio flows after the confirmation", len(loud(panel, shown)) > 10)
    check("Voice status says it listens", status() == LISTENING)
    await asyncio.sleep(2.0)
    check("the stream goes on with no further confirmation", not stops_since(connected))

    dark = time.monotonic()
    set_power(4)
    await asyncio.sleep(1.0)
    stops = stops_since(dark)
    check("a dark display stops the stream", len(stops) == 1 and stops[0] < 0.8)
    check("no captured block follows it", not loud(panel, dark + 0.08))
    check("Voice status says why", status() == PAUSED)
    check("the voice line stops saying wake", observer.of("voice", dark)[-1]["line"]["microphone"] is None)
    await drain()

    ui.wake = 0.5
    answered = len(ui.wake_shown)
    old_badge = ui.badges[-1]
    lit = time.monotonic()
    set_power(0)
    panel.chunk_log = []
    flags = await wake_run()
    await asyncio.sleep(1.5)
    check("the display coming on starts a wake word run", flags == 2 and len(ui.wake_shown) > answered)
    again = ui.wake_shown[answered]
    check("the new period has a larger id than the old one", ui.badges == sorted(set(ui.badges)) and ui.badges[-1] > old_badge)
    check("the earlier confirmation does not count, blocks are zeros until a new one", len(silent(panel, lit)) > 5 and all(entry[0] > again for entry in loud(panel, lit)) and len(loud(panel, again)) > 10)
    check("Voice status says it listens again", status() == LISTENING)

    closed = time.monotonic()
    await ui.stop()
    await asyncio.sleep(1.0)
    stops = stops_since(closed)
    check("the close of the UI's connection stops the stream", len(stops) == 1 and stops[0] < 0.8 and not loud(panel, closed + 0.08))
    check("and Voice status says the mode needs the screen", status() == NEEDS_SCREEN)
    await drain()

    late = await Ui(True, wake=2.6).start()
    late.send({"type": "screen", "name": "dashboard"})
    arrived = time.monotonic()
    panel.chunk_log = []
    await wake_run()
    await asyncio.sleep(3.5)
    stops = stops_since(arrived)
    check("a confirmation after 2 s is too late", late.wake_shown and len(stops) == 1 and 1.8 <= stops[0] <= 3.0)
    check("it lets no captured block through", not loud(panel, arrived))
    check("and the status says the mode needs the screen", status() == NEEDS_SCREEN)
    await late.stop()
    await drain()

    other = await Ui(True, wake=0.1, wake_offset=-1).start()
    panel.chunk_log = []
    other.send({"type": "screen", "name": "dashboard"})
    arrived = time.monotonic()
    await wake_run()
    await asyncio.sleep(3.5)
    stops = stops_since(arrived)
    check("a confirmation with another period's id never counts", other.wake_shown and len(stops) == 1 and not loud(panel, arrived))
    check("and the status says the mode needs the screen", status() == NEEDS_SCREEN)
    await other.stop()
    await drain()

    delay = panel.entities["screensaver_delay"].key
    screen = panel.entities["screen"].key
    panel.api.number_command(delay, 30)
    clock = await Ui(True, wake=0.2).start()
    clock.send({"type": "screen", "name": "dashboard"})
    await wake_run()
    deadline = time.monotonic() + 45
    while panel.states.get(screen) != "screensaver" and time.monotonic() < deadline:
        await asyncio.sleep(0.1)
    clock.send({"type": "screen", "name": "screensaver"})
    await asyncio.sleep(1.5)
    over_clock = time.monotonic()
    await asyncio.sleep(0.5)
    with open(f"{BACKLIGHT}/bl_power") as file:
        power = file.read().strip()
    check("the badge is confirmed over the lit Clock screensaver", panel.states.get(screen) == "screensaver" and power == "0" and status() == LISTENING and len(loud(panel, over_clock)) > 5)
    clock.wake = None
    woken = time.monotonic()
    clock.send({"type": "wake"})
    clock.send({"type": "screen", "name": "dashboard"})
    await asyncio.sleep(3.5)
    stops = stops_since(woken)
    check("the confirmation over the Clock does not carry over to the dashboard", not loud(panel, woken + 0.08) and len(silent(panel, woken)) > 5)
    check("the stream stops 2 s after the display left the Clock", len(stops) == 1 and 1.8 <= stops[0] <= 2.3)
    check("and Voice status says the mode needs the screen again", status() == NEEDS_SCREEN)
    panel.api.number_command(delay, 120)
    await clock.stop()
    await drain()

    shown = await Ui(True, wake=0.2).start()
    shown.send({"type": "screen", "name": "setup"})
    root = await Ui(False).start()
    root.send({"type": "screen", "name": "setup"})
    panel.chunk_log = []
    began = time.monotonic()
    await wake_run()
    await asyncio.sleep(1.5)
    check("the badge is confirmed on the UI's screen", status() == LISTENING and len(loud(panel, began)) > 5)
    shown.wake = None
    left = time.monotonic()
    shown.send({"type": "screen", "name": "dashboard"})
    await asyncio.sleep(3.5)
    stops = stops_since(left)
    check("another client's screen does not keep the UI's confirmation alive", not loud(panel, left + 0.08) and len(silent(panel, left)) > 5 and len(stops) == 1 and 1.8 <= stops[0] <= 2.3)
    await root.stop()
    await shown.stop()
    await observer.stop()
    panel.api.select_command(mode, "Button only")
    await asyncio.sleep(0.3)
    await drain()


def long_wav():
    path = f"{STUBS}/message.wav"
    with wave.open(path, "wb") as file:
        file.setnchannels(1)
        file.setsampwidth(2)
        file.setframerate(RATE)
        file.writeframes(tone(ANSWER_TONE, 6.0))
    with open(path, "rb") as file:
        body = file.read()

    class Media(BaseHTTPRequestHandler):
        def do_GET(self):
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *arguments):
            pass

    server = ThreadingHTTPServer(("127.0.0.1", 0), Media)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return f"http://127.0.0.1:{server.server_address[1]}/message.wav"


def fades(path):
    with open(path, "rb") as file:
        data = file.read()
    samples = struct.unpack(f"<{len(data) // 2}h", data[: len(data) // 2 * 2])
    tail = max(abs(value) for value in samples[-len(samples) // 50 :])
    return tail * 10 < max(abs(value) for value in samples)


def played_files():
    return set(glob.glob(f"{STUBS}/played/*.raw"))


async def listening(panel, ui):
    while not panel.starts.empty():
        panel.starts.get_nowait()
    mark = time.monotonic()
    panel.api.button_command(panel.entities["listen"].key)
    await asyncio.wait_for(panel.starts.get(), 10)
    panel.api.send_voice_assistant_event(E.VOICE_ASSISTANT_RUN_START, {})
    panel.api.send_voice_assistant_event(E.VOICE_ASSISTANT_STT_START, {})
    entry = await ui.wait("voice", lambda line: line["microphone"] == "speech" and line["run"], since=mark)
    chunks = panel.chunks
    for _ in range(100):
        if panel.chunks >= chunks + 5:
            break
        await asyncio.sleep(0.05)
    return entry["line"]["run"]


async def settle(panel, ui, run, timeout=3.0):
    return await ui.wait("voice_outcome", lambda line: line["run"] == run, timeout=timeout)


async def stop(panel):
    event = panel.api.send_voice_assistant_event
    ui = await Ui(True, confirm=0.0).start()

    played = played_files()
    stops, logged = len(panel.aborts), log_count(STOPPED_LINE)
    run = await listening(panel, ui)
    ui.send({"type": "voice_stop", "run": run + 50})
    await asyncio.sleep(0.4)
    check("a stop for a run that is neither the current nor the last one is ignored", ui.of("voice")[-1]["line"]["microphone"] == "speech" and not ui.of("voice_outcome") and log_count(STOPPED_LINE) == logged)
    ui.send({"type": "voice_stop", "run": run})
    outcome_line = await settle(panel, ui, run)
    await asyncio.sleep(0.4)
    check("a tap while listening ends the run as stopped", outcome_line is not None and outcome_line["line"]["result"] == "stopped")
    check("Home Assistant is told to stop the run", len(panel.aborts) == stops + 1)
    check("without the error tone", played_files() == played)
    check("the microphone closes and the log says so", ui.of("voice")[-1]["line"]["microphone"] is None and log_count(STOPPED_LINE) == logged + 1)
    ui.send({"type": "voice_stop", "run": run})
    await asyncio.sleep(0.4)
    check("a repeated stop changes nothing", len(ui.of("voice_outcome")) == 1 and len(panel.aborts) == stops + 1 and log_count(STOPPED_LINE) == logged + 1)
    event(E.VOICE_ASSISTANT_RUN_END, {})
    await asyncio.sleep(0.5)

    run = await listening(panel, ui)
    stops = len(panel.aborts)
    event(E.VOICE_ASSISTANT_STT_VAD_START, {})
    event(E.VOICE_ASSISTANT_STT_VAD_END, {})
    event(E.VOICE_ASSISTANT_STT_END, {"text": "Turn on the light"})
    thinking = await ui.wait("voice", lambda line: line["run"] == run and line["phase"] == "thinking")
    ui.send({"type": "voice_stop", "run": run})
    outcome_line = await settle(panel, ui, run)
    await asyncio.sleep(0.4)
    check("a tap while thinking ends the run as stopped", thinking is not None and outcome_line is not None and outcome_line["line"]["result"] == "stopped" and len(panel.aborts) == stops + 1)
    played = played_files()
    mark = len(ui.lines)
    event(E.VOICE_ASSISTANT_INTENT_END, {"conversation_id": "c1", "continue_conversation": "1"})
    event(E.VOICE_ASSISTANT_TTS_START, {"text": "ok"})
    event(E.VOICE_ASSISTANT_TTS_STREAM_START, {})
    event(E.VOICE_ASSISTANT_TTS_END, {"url": "http://ha/x.wav"})
    panel.api.send_voice_assistant_audio(tone(ANSWER_TONE, 0.4))
    event(E.VOICE_ASSISTANT_RUN_END, {})
    await asyncio.sleep(1.0)
    check("a late answer of the stopped run is not played, shown or followed", played_files() == played and all(entry["line"].get("phase") != "speaking" for entry in ui.lines[mark:]) and panel.starts.empty())

    played = played_files()
    run = await listening(panel, ui)
    stops = len(panel.aborts)
    event(E.VOICE_ASSISTANT_STT_VAD_START, {})
    event(E.VOICE_ASSISTANT_STT_VAD_END, {})
    event(E.VOICE_ASSISTANT_STT_END, {"text": "Turn on the light"})
    event(E.VOICE_ASSISTANT_INTENT_END, {"conversation_id": "c1", "continue_conversation": "0"})
    event(E.VOICE_ASSISTANT_TTS_START, {"text": "ok"})
    event(E.VOICE_ASSISTANT_TTS_STREAM_START, {})
    await asyncio.sleep(0.9)
    finished = len(panel.finished)
    ui.send({"type": "voice_stop", "run": run})
    outcome_line = await settle(panel, ui, run)
    await asyncio.sleep(0.8)
    streams = sorted(played_files() - played, key=os.path.getsize)
    check("a tap after the answer stream started still stops the run", outcome_line is not None and outcome_line["line"]["result"] == "stopped" and len(panel.aborts) == stops + 1 and panel.finished[finished:] == [True])
    check("the thinking sound fades out instead of being cut", bool(streams) and fades(streams[-1]))
    event(E.VOICE_ASSISTANT_TTS_END, {"url": "http://ha/x.wav"})
    event(E.VOICE_ASSISTANT_RUN_END, {})
    await asyncio.sleep(0.5)

    finished = len(panel.finished)
    played = played_files()
    run = await listening(panel, ui)
    event(E.VOICE_ASSISTANT_STT_VAD_START, {})
    event(E.VOICE_ASSISTANT_STT_VAD_END, {})
    event(E.VOICE_ASSISTANT_STT_END, {"text": "Turn on the light"})
    event(E.VOICE_ASSISTANT_INTENT_END, {"conversation_id": "c1", "continue_conversation": "1"})
    event(E.VOICE_ASSISTANT_TTS_START, {"text": "ok"})
    event(E.VOICE_ASSISTANT_TTS_STREAM_START, {})
    event(E.VOICE_ASSISTANT_TTS_END, {"url": "http://ha/x.wav"})
    event(E.VOICE_ASSISTANT_RUN_END, {})
    answer = tone(ANSWER_TONE, 4.0)
    sent = 0
    while sent < len(answer):
        panel.api.send_voice_assistant_audio(answer[sent : sent + 1024])
        sent += 1024
        await asyncio.sleep(0.02)
        if ui.of("voice", 0.0)[-1]["line"]["phase"] == "speaking" and sent > 16000:
            break
    panel.api.send_voice_assistant_timer_event(T.VOICE_ASSISTANT_TIMER_FINISHED, "t2", "tea", 60, 0, False)
    await asyncio.sleep(0.2)
    stopped_ns = time.monotonic_ns()
    ui.send({"type": "voice_stop", "run": run})
    while sent < len(answer):
        panel.api.send_voice_assistant_audio(answer[sent : sent + 1024])
        sent += 1024
    outcome_line = await settle(panel, ui, run)
    event(E.VOICE_ASSISTANT_TTS_STREAM_END, {})
    ringing = await ui.wait("voice", lambda line: line["phase"] == "timer", since=time.monotonic() - 1.0, timeout=5)
    await asyncio.sleep(0.3)
    ui.send({"type": "voice_stop", "run": run})
    silent = await ui.wait("voice", lambda line: line["phase"] == "idle", since=time.monotonic() - 0.1, timeout=2)
    await asyncio.sleep(1.5)
    files = sorted(played_files() - played)
    sound = b""
    for path in files:
        with open(path, "rb") as file:
            sound += file.read()
    first, last = span_of_tone([(files[0], files[0][:-4] + ".times")], ANSWER_TONE) if files else (None, None)
    check("a tap while the answer plays ends the run as stopped", outcome_line is not None and outcome_line["line"]["result"] == "stopped")
    check("the answer is cut short", 0 < windows_of_tone(sound, ANSWER_TONE) < len(answer) // 2 // WINDOW // 2)
    check("nothing sent after the tap is heard", last is not None and last * 1e6 <= stopped_ns + 100e6)
    check("Home Assistant is told the answer is finished", panel.finished[finished:] == [True])
    check("the chime that waited behind the answer rings and a second stop for the run stops it", ringing is not None and silent is not None)
    check("a question of the answer starts no follow-up run", panel.starts.empty())

    media = long_wav()
    run = ui.of("voice")[-1]["line"]["run"]
    logged = log_count(STOPPED_LINE)
    finished = len(panel.finished)
    played = played_files()
    asked = asyncio.ensure_future(panel.api.send_voice_assistant_announcement_await_response(media, 20, "Test"))
    announcing = await ui.wait("voice", lambda line: line["phase"] == "announcing", since=time.monotonic() - 0.2, timeout=5)
    await asyncio.sleep(0.6)
    began = time.monotonic()
    ui.send({"type": "voice_stop", "run": run})
    response = await asyncio.wait_for(asked, 10)
    await asyncio.sleep(0.3)
    phase = ui.of("voice")[-1]["line"]["phase"]
    check("a tap during an announcement stops it and reports it finished", announcing is not None and response.success and time.monotonic() - began < 2.0 and panel.finished[finished:] == [True] and phase == "idle")
    check("the log says the panel stopped it", log_count(STOPPED_LINE) == logged + 1)

    logged = log_count(STOPPED_LINE)
    panel.api.send_voice_assistant_timer_event(T.VOICE_ASSISTANT_TIMER_FINISHED, "t1", "pizza", 60, 0, False)
    ringing = await ui.wait("voice", lambda line: line["phase"] == "timer", since=time.monotonic() - 0.2, timeout=5)
    await asyncio.sleep(0.6)
    ui.send({"type": "voice_stop", "run": run})
    silent = await ui.wait("voice", lambda line: line["phase"] == "idle", since=time.monotonic() - 0.1, timeout=2)
    check("a tap while a timer rings stops the chime", ringing is not None and silent is not None and log_count(STOPPED_LINE) == logged + 1)
    await asyncio.sleep(0.5)
    await ui.stop()

    ui = await Ui(True, confirm=0.0, stop_after_outcome=1).start()
    while not panel.starts.empty():
        panel.starts.get_nowait()
    await panel.run(LOCAL, continued=True)
    flags = await asyncio.wait_for(panel.starts.get(), 6)
    check("a stop for another run leaves the follow-up alone", flags == 0 and log_count(CANCELLED_LINE) == 0)
    follow_up = (await ui.wait("voice", lambda line: line["microphone"] == "speech" and line["follow_up"], timeout=3))["line"]["run"]
    ui.send({"type": "voice_stop", "run": follow_up})
    await settle(panel, ui, follow_up)
    await ui.stop()
    await asyncio.sleep(0.5)

    def probe():
        return panel.chunks, played_files()

    ui = await Ui(True, confirm=0.0, limit=1, stop_after_outcome=0, probe=probe).start()
    while not panel.starts.empty():
        panel.starts.get_nowait()
    cancelled, logged, stops, dropped = log_count(CANCELLED_LINE), log_count(STOPPED_LINE), len(panel.aborts), log_count(DROPPED_LINE)
    await panel.run(LOCAL, continued=True)
    await asyncio.sleep(1.5)
    outcomes = [entry["line"]["result"] for entry in ui.of("voice_outcome")]
    follow_up_runs = panel.starts.qsize()
    check("a stop during the hold ends the conversation", outcomes in (["ok"], ["ok", "stopped"]) and ui.of("voice")[-1]["line"]["microphone"] is None)
    check("by cancelling the follow-up or by stopping it before it listens", log_count(CANCELLED_LINE) + log_count(STOPPED_LINE) == cancelled + logged + 1 and len(panel.aborts) == stops + follow_up_runs)
    check("the stop comes before the follow-up's own timeout", log_count(DROPPED_LINE) == dropped)
    check("no audio reaches Home Assistant and no cue plays after the tap", bool(ui.marks) and probe() == ui.marks[0])
    await ui.stop()
    await asyncio.sleep(0.5)

    ui = await Ui(True, confirm=0.0, stop_with_confirm=True, probe=probe).start()
    while not panel.starts.empty():
        panel.starts.get_nowait()
    await panel.run(LOCAL, continued=True)
    await asyncio.sleep(1.5)
    outcomes = [entry["line"]["result"] for entry in ui.of("voice_outcome")]
    check("a stop that arrives together with the follow-up's voice_shown still stops the follow-up", outcomes == ["ok", "stopped"])
    check("whose cue does not play and whose microphone sends nothing", len(ui.marks) == 2 and ui.marks[1] == ui.marks[0])
    await ui.stop()


async def unkeyed(panel):
    audio = base64.b64encode(tone(FILLER_TONE, 0.5)).decode()
    calls = {
        "voice_fillers_use": {"key": FIRST_KEY, "key_2": FIRST_KEY, "wake_word": "", "wake_word_2": ""},
        "voice_fillers_put": {"key": OTHER_KEY, "index": 0, "count": 1, "text": TEXTS[0], "audio": audio},
        "voice_fillers_commit": {"key": OTHER_KEY, "count": 1, "language": "en"},
    }
    responses = [await panel.call(name, data) for name, data in calls.items()]
    check("without the panel's API key every action is refused", all(not response.success and "API key" in response.error_message for response in responses))
    _, record, filler, _ = await panel.run(SLOW)
    check("and no filler plays", outcome(record) == (None, "no_set") and filler == 0)


def sleeps(ui, since):
    return [(entry["t"], entry["line"]["display"]["sleep"]) for entry in ui.lines if entry["t"] >= since and "display" in entry["line"]]


def latest_sleep(ui, since):
    seen = sleeps(ui, since)
    return seen[-1][1] if seen else None


async def sleep_return(panel):
    await panel.use(FIRST_KEY)
    ui = await Ui(True, confirm=0.0).start()
    ui.send({"type": "screen", "name": "dashboard"})
    panel.api.select_command(panel.entities["screensaver"].key, "Black")
    panel.api.number_command(panel.entities["screensaver_delay"].key, 30)
    begin = time.monotonic()
    for _ in range(400):
        if latest_sleep(ui, begin) == "black":
            break
        await asyncio.sleep(0.1)
    check("the panel sleeps black after the delay", latest_sleep(ui, begin) == "black")
    ui.send({"type": "screen", "name": "voice"})
    begin = time.monotonic()
    await panel.run(LOCAL)
    ended = panel.record_seen_at
    check("the run's record appeared", ended is not None)
    if ended is None:
        await ui.stop()
        return
    ui.send({"type": "screen", "name": "dashboard"})
    awake = [moment for moment, sleep in sleeps(ui, begin) if sleep == "none"]
    check("the run wakes the display", bool(awake))
    for _ in range(300):
        if latest_sleep(ui, ended) == "black":
            break
        await asyncio.sleep(0.1)
    back = [moment for moment, sleep in sleeps(ui, ended) if sleep == "black"]
    check("the panel is black again", bool(back))
    if back:
        within("the return to black comes after the run's end by", back[0] - ended, (9.7, 10.6), (8.5, 12.5), "s")
    await ui.stop()


async def listens_again(panel, timeout=1.5):
    try:
        return await asyncio.wait_for(panel.starts.get(), timeout) == 0
    except asyncio.TimeoutError:
        return False


async def answered(panel, text, seconds=0.4, speak=True):
    event = panel.api.send_voice_assistant_event
    event(E.VOICE_ASSISTANT_RUN_START, {})
    event(E.VOICE_ASSISTANT_STT_START, {})
    if not speak:
        return
    await asyncio.sleep(0.3)
    event(E.VOICE_ASSISTANT_STT_VAD_START, {})
    await asyncio.sleep(0.1)
    event(E.VOICE_ASSISTANT_STT_VAD_END, {})
    event(E.VOICE_ASSISTANT_STT_END, {"text": text})
    event(E.VOICE_ASSISTANT_INTENT_END, {"conversation_id": "c1", "continue_conversation": "0"})
    event(E.VOICE_ASSISTANT_TTS_START, {"text": "ok"})
    event(E.VOICE_ASSISTANT_TTS_STREAM_START, {})
    event(E.VOICE_ASSISTANT_TTS_END, {"url": "http://ha/x.wav"})
    event(E.VOICE_ASSISTANT_RUN_END, {})
    answer = tone(ANSWER_TONE, seconds)
    for start in range(0, len(answer), 1024):
        panel.api.send_voice_assistant_audio(answer[start : start + 1024])
    event(E.VOICE_ASSISTANT_TTS_STREAM_END, {})


async def quiet_end(panel, ui, name, since, played, aborts, timeout=1.5):
    ended = await ui.wait("voice_outcome", lambda line: True, since, timeout)
    check(f"{name} ends the run as stopped", ended is not None and ended["line"]["result"] == "stopped")
    check(f"{name} starts no further run", not await listens_again(panel))
    check(f"{name} stops the run in Home Assistant", len(panel.aborts) == aborts + 1 if aborts is not None else True)
    if played is not None:
        check(f"{name} plays nothing more", set(glob.glob(f"{STUBS}/played/*.raw")) == played)


async def conversation(panel):
    ui = await Ui(True, confirm=0.0).start()
    event = panel.api.send_voice_assistant_event
    listen = lambda: panel.api.button_command(panel.entities["listen"].key)
    choose = lambda choice: panel.api.select_command(panel.entities["follow_up_listening"].key, choice)
    choose("After every answer")
    await asyncio.sleep(0.5)
    check("the choice is reported and stored", panel.states[panel.entities["follow_up_listening"].key] == "After every answer" and "follow-up=every-answer" in open("/data/wallview/voice").read())

    async def second_turn():
        listen()
        check("a press starts a run", await listens_again(panel, 5))
        await answered(panel, "What time is it?")
        check("the panel listens again after an answer without a question", await listens_again(panel, 3))
        await asyncio.sleep(0.4)

    await second_turn()
    begin, aborts = time.monotonic(), len(panel.aborts)
    await answered(panel, "", speak=False)
    await asyncio.sleep(0.6)
    played = set(glob.glob(f"{STUBS}/played/*.raw"))
    await quiet_end(panel, ui, "silence", begin, played, aborts, 6)

    await second_turn()
    begin = time.monotonic()
    event(E.VOICE_ASSISTANT_RUN_START, {})
    await asyncio.sleep(0.6)
    played = set(glob.glob(f"{STUBS}/played/*.raw"))
    event(E.VOICE_ASSISTANT_ERROR, {"code": "stt-no-text-recognized", "message": ""})
    event(E.VOICE_ASSISTANT_RUN_END, {})
    await quiet_end(panel, ui, "noise without words", begin, played, None)

    for moment in ("while listening again", "during the answer"):
        await second_turn()
        begin, aborts = time.monotonic(), len(panel.aborts)
        await answered(panel, "Tell me a story", 4.0, speak=moment == "during the answer")
        await asyncio.sleep(0.8)
        ui.send({"type": "voice_stop", "run": ui.of("voice")[-1]["line"]["run"]})
        await quiet_end(panel, ui, f"a tap {moment}", begin, None, aborts if moment == "while listening again" else None)

    listen()
    turns = 0
    while await listens_again(panel, 3):
        turns += 1
        await asyncio.sleep(0.1)
        await answered(panel, "And tomorrow?")
    check(f"a conversation ends after five more turns, seen {turns - 1}", turns == 6)
    choose("After questions")
    await asyncio.sleep(0.3)
    listen()
    await listens_again(panel, 5)
    await answered(panel, "What time is it?")
    check("after questions only, the panel does not listen again", not await listens_again(panel, 2))
    await ui.stop()


async def main():
    panel = Panel()
    await panel.connect()
    phase = sys.argv[1]
    ui = await Ui(True, confirm=0.0).start() if phase in ("pushed", "restarted", "unkeyed") else None
    await {"pushed": pushed, "restarted": restarted, "events": events, "gate": gate, "wake": wake_mode, "stop": stop, "conversation": conversation, "sleep_return": sleep_return, "unkeyed": unkeyed}[phase](panel)
    if ui:
        await ui.stop()
    await panel.api.disconnect()
    print(f"{len(failed)} failed")
    sys.exit(1 if failed else 0)


asyncio.run(main())

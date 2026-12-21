"""Test the filler words in the voice of a panel's Assist pipeline."""

from array import array
import asyncio
import base64
from collections.abc import AsyncGenerator, Callable, Generator
from datetime import timedelta
import io
import logging
import math
from pathlib import Path
import re
import struct
import time
from typing import Any
from unittest.mock import patch
import wave

from custom_components.wallview import voice_fillers
from custom_components.wallview.const import (
    DOMAIN,
    EVENT_VOICE_FILLERS_WANTED,
    SERVICE_REGENERATE_VOICE_FILLERS,
)
from custom_components.wallview.diagnostics import async_get_config_entry_diagnostics
from custom_components.wallview.filler_audio import (
    MAX_BYTES,
    MIN_BYTES,
    PEAK_LIMIT,
    RejectedAudioError,
    prepare,
)
from custom_components.wallview.fillers import LANGUAGES, primary_subtag
from custom_components.wallview.voice_fillers import DATA_FILLERS
import pytest
from pytest_homeassistant_custom_component.common import (
    MockConfigEntry,
    async_fire_time_changed,
)

from homeassistant.auth.const import GROUP_ID_ADMIN, GROUP_ID_USER
from homeassistant.components.assist_pipeline import async_update_pipeline
from homeassistant.components.assist_pipeline.pipeline import async_get_pipeline
from homeassistant.components.tts import TextToSpeechEntity, TtsAudioType
from homeassistant.components.tts.const import DATA_COMPONENT, DATA_TTS_MANAGER
from homeassistant.core import Context, HomeAssistant, ServiceCall, SupportsResponse
from homeassistant.exceptions import (
    HomeAssistantError,
    ServiceValidationError,
    Unauthorized,
)
from homeassistant.helpers import device_registry as dr, entity_registry as er
from homeassistant.setup import async_setup_component
from homeassistant.util import dt as dt_util

from .conftest import MAC, TITLE

pytestmark = pytest.mark.parametrize("expected_lingering_timers", [True])

ACTION = "wallview_bbcc00_voice_fillers_"
CZECH = LANGUAGES["cs"]
SECOND_MAC = "02:00:aa:bb:cc:01"
KEY = re.compile("[0-9a-f]{16}")


def _wav(
    seconds: float = 0.5,
    *,
    amplitude: float = 0.3,
    lead: float = 0.2,
    tail: float = 0.2,
    noise: float = 0.0,
    rate: int = 16000,
) -> bytes:
    """Return a WAV of a tone between two pauses."""

    def pause(length: float) -> list[int]:
        return [
            int(noise * 32767) * (1 if index % 2 else -1)
            for index in range(int(length * rate))
        ]

    tone = [
        int(
            amplitude * 32767 * math.sin(2 * math.pi * 400 * index / rate + math.pi / 2)
        )
        for index in range(int(seconds * rate))
    ]
    output = io.BytesIO()
    with wave.open(output, "wb") as file:
        file.setnchannels(1)
        file.setsampwidth(2)
        file.setframerate(rate)
        file.writeframes(array("h", pause(lead) + tone + pause(tail)).tobytes())
    return output.getvalue()


class FakeTTS(TextToSpeechEntity):
    """A text-to-speech engine that answers with tones."""

    _attr_name = "Fake"
    _attr_default_language = "cs-CZ"
    _attr_supported_languages = ["cs-CZ", "en-US", "de-DE"]
    _attr_supported_options = ["voice", "speed"]

    def __init__(self) -> None:
        """Initialize the engine."""
        self.entity_id = "tts.fake"
        self.spoken: list[str] = []
        self.audio: dict[str, bytes] = {}
        self.failures = 0
        self.hang: asyncio.Event | None = None
        self.speed = 1
        self.unstable = False

    @property
    def default_options(self) -> dict[str, Any]:
        """Return the options the engine adds itself."""
        unstable = self.unstable and len(self.spoken) < 40
        return {"speed": object() if unstable else self.speed}

    async def async_get_tts_audio(
        self, message: str, language: str, options: dict[str, Any]
    ) -> TtsAudioType:
        """Return the tone of a phrase."""
        self.spoken.append(message)
        audio = self.audio.get(message, _wav())
        if self.hang is not None:
            await self.hang.wait()
        if self.failures:
            self.failures -= 1
            raise HomeAssistantError("The engine failed")
        return "wav", audio


class FakePanel:
    """The filler word actions of one panel, noting what the agent would refuse."""

    violations: list[str]

    def __init__(self, hass: HomeAssistant, name: str = ACTION) -> None:
        """Register the panel's actions."""
        self.hass = hass
        self.name = name
        self.uses: list[dict[str, Any]] = []
        self.puts: list[dict[str, Any]] = []
        self.commits: list[dict[str, Any]] = []
        self.incoming: dict[int, int] = {}
        self.incoming_set: tuple[str, int] | None = None
        self.put_attempts = 0
        self.held: list[str] = []
        self.answer: dict[str, Any] = {
            "protocol": 2,
            "active": "",
            "max_files": 24,
            "min_file_bytes": MIN_BYTES,
            "max_file_bytes": MAX_BYTES,
            "max_set_bytes": 786432,
        }
        self.use_failures = 0
        self.put_failures = 0
        self.on_put: Callable[[], None] | None = None

    def register(self, *actions: str) -> None:
        """Register the given actions, or all three."""
        for action in actions or ("use", "put", "commit"):
            self.hass.services.async_register(
                "esphome",
                self.name + action,
                getattr(self, action),
                supports_response=SupportsResponse.ONLY
                if action == "use"
                else SupportsResponse.NONE,
            )

    def _check(self, condition: object, what: str) -> None:
        """Note a call that breaks the protocol, and accept it to avoid retries."""
        if not condition:
            self.violations.append(what)

    async def use(self, call: ServiceCall) -> dict[str, Any]:
        """Answer with the held keys."""
        self._check(
            set(call.data) == {"key", "key_2", "wake_word", "wake_word_2"},
            "use: fields",
        )
        for name in ("key", "key_2"):
            key = call.data[name]
            self._check(key == "" or KEY.fullmatch(key), f"use: {name}")
        for name in ("wake_word", "wake_word_2"):
            self._check(isinstance(call.data[name], str), f"use: {name}")
        self.uses.append(dict(call.data))
        if self.use_failures:
            self.use_failures -= 1
            raise HomeAssistantError("the filler word store is busy")
        return {"held": list(self.held), **self.answer}

    async def put(self, call: ServiceCall) -> None:
        """Take one file."""
        self.put_attempts += 1
        if self.put_failures:
            self.put_failures -= 1
            self.incoming = {}
            raise HomeAssistantError("the filler word store is busy")
        self._check(
            set(call.data) == {"key", "index", "count", "text", "audio"}, "put: fields"
        )
        key, index, count = (call.data[name] for name in ("key", "index", "count"))
        self._check(KEY.fullmatch(key), "put: key")
        self._check(1 <= count <= 24 and 0 <= index < count, "put: index or count")
        text = call.data["text"]
        self._check(1 <= len(text) <= 40 and text.isprintable(), "put: text")
        size = len(base64.b64decode(call.data["audio"], validate=True))
        self._check(6400 <= size <= 48000 and size % 2 == 0, "put: audio")
        if index == 0 or self.incoming_set != (key, count):
            self.incoming = {}
            self.incoming_set = (key, count)
        self.incoming[index] = size
        total = sum(self.incoming.values())
        self._check(total <= 786432, "put: set size")
        self.puts.append(dict(call.data))
        if self.on_put is not None:
            self.on_put()

    async def commit(self, call: ServiceCall) -> None:
        """Complete a set."""
        self._check(set(call.data) == {"key", "count", "language"}, "commit: fields")
        key, count = call.data["key"], call.data["count"]
        self._check(KEY.fullmatch(key), "commit: key")
        self._check(
            self.incoming_set == (key, count) and len(self.incoming) == count,
            "commit: files",
        )
        self._check(count >= 2, "commit: fewer than 2 files")
        language = call.data["language"]
        self._check(re.fullmatch("[A-Za-z0-9-]{1,16}", language), "commit: language")
        self.incoming = {}
        self.commits.append(dict(call.data))
        self.held.append(call.data["key"])


async def _no_conversion(
    hass: HomeAssistant, extension: str, data: AsyncGenerator[bytes], **kwargs: Any
) -> AsyncGenerator[bytes]:
    """Stand in for ffmpeg, the fake engine already gives the wanted format."""
    async for chunk in data:
        yield chunk


@pytest.fixture
def wallview_entry(
    hass: HomeAssistant, wallview_entry: MockConfigEntry
) -> MockConfigEntry:
    """Opt the test panel into synthesis unless testing another choice."""
    hass.config_entries.async_update_entry(
        wallview_entry, data={"generate_fillers": True}
    )
    return wallview_entry


@pytest.fixture(autouse=True)
def protocol(monkeypatch: pytest.MonkeyPatch) -> Generator[None]:
    """Fail a test whose integration broke the protocol of any panel."""
    violations: list[str] = []
    monkeypatch.setattr(FakePanel, "violations", violations, raising=False)
    yield
    assert not violations


@pytest.fixture(autouse=True)
def no_waiting(monkeypatch: pytest.MonkeyPatch) -> None:
    """Shorten every pause of the filler words."""
    monkeypatch.setattr(voice_fillers, "CALL_GAP_SECONDS", 0)
    monkeypatch.setattr(voice_fillers, "PUSH_GAP_SECONDS", 0)
    monkeypatch.setattr(voice_fillers, "QUIET_SECONDS", 0)
    monkeypatch.setattr(voice_fillers, "BUSY_POLL_SECONDS", 0.01)
    monkeypatch.setattr(voice_fillers, "CALL_RETRY_SECONDS", (0.01,))
    monkeypatch.setattr(voice_fillers, "GENERATION_RETRY_SECONDS", (0.01,) * 5)


@pytest.fixture
async def speech(hass: HomeAssistant, tmp_path: Path) -> AsyncGenerator[FakeTTS]:
    """Set up Assist with a Czech pipeline that uses the fake engine."""
    assert await async_setup_component(hass, "homeassistant", {})
    with (
        patch(
            "homeassistant.components.tts._init_tts_cache_dir",
            return_value=str(tmp_path),
        ),
        patch("homeassistant.components.tts._async_convert_audio", _no_conversion),
    ):
        assert await async_setup_component(hass, "assist_pipeline", {})
        engine = FakeTTS()
        await hass.data[DATA_COMPONENT].async_add_entities([engine])
        await _update_pipeline(
            hass,
            tts_engine="tts.fake",
            tts_language="cs-CZ",
            tts_voice="vlasta",
        )
        yield engine
        if engine.hang is not None:
            engine.hang.set()


@pytest.fixture
def panel_entities(
    hass: HomeAssistant,
    entity_registry: er.EntityRegistry,
    esphome_entry: MockConfigEntry,
) -> None:
    """Add the panel's satellite and pipeline selects."""
    _add_entities(hass, entity_registry, esphome_entry, MAC, "panel")


@pytest.fixture
def panel(hass: HomeAssistant, panel_entities: None) -> FakePanel:
    """Return the panel with its three actions."""
    fake = FakePanel(hass)
    fake.register()
    return fake


def _add_entities(
    hass: HomeAssistant,
    registry: er.EntityRegistry,
    entry: MockConfigEntry,
    mac: str,
    name: str,
) -> None:
    """Register the entities ESPHome creates for a satellite."""
    for domain, suffix, unique, state in (
        ("assist_satellite", "", "assist_satellite", "idle"),
        ("select", "_pipeline", "pipeline", "preferred"),
        ("select", "_pipeline_2", "pipeline_2", "preferred"),
        ("select", "_wake_word", "wake_word", "Okay Nabu"),
        ("select", "_wake_word_2", "wake_word_2", "no_wake_word"),
    ):
        entity = registry.async_get_or_create(
            domain,
            "esphome",
            f"{mac}-{unique}",
            config_entry=entry,
            suggested_object_id=f"{name}{suffix}",
        )
        hass.states.async_set(entity.entity_id, state)


def _add_second_panel(
    hass: HomeAssistant,
    entity_registry: er.EntityRegistry,
    device_registry: dr.DeviceRegistry,
) -> tuple[FakePanel, MockConfigEntry, dr.DeviceEntry]:
    """Add another panel with its ESPHome entry, device and actions."""
    esphome = MockConfigEntry(
        domain="esphome", unique_id=SECOND_MAC, data={"device_name": "wallview-bbcc01"}
    )
    esphome.add_to_hass(hass)
    _add_entities(hass, entity_registry, esphome, SECOND_MAC, "hall")
    device = device_registry.async_get_or_create(
        config_entry_id=esphome.entry_id,
        connections={(dr.CONNECTION_NETWORK_MAC, SECOND_MAC)},
    )
    fake = FakePanel(hass, "wallview_bbcc01_voice_fillers_")
    fake.register()
    entry = MockConfigEntry(
        domain=DOMAIN,
        unique_id=SECOND_MAC,
        title=f"{TITLE} 2",
        version=2,
        data={"generate_fillers": True},
    )
    entry.add_to_hass(hass)
    return fake, entry, device


async def _update_pipeline(hass: HomeAssistant, **changes: Any) -> None:
    """Change the preferred pipeline."""
    await async_update_pipeline(hass, async_get_pipeline(hass), **changes)


async def _settle(hass: HomeAssistant) -> None:
    """Wait for everything running in the background."""
    await hass.async_block_till_done(wait_background_tasks=True)


async def _setup(hass: HomeAssistant, entry: MockConfigEntry) -> None:
    """Set up the WallView entry and let it finish."""
    assert await hass.config_entries.async_setup(entry.entry_id)
    await _settle(hass)


async def _until(condition: Callable[[], object]) -> None:
    """Wait for something that happens while other work keeps waiting."""
    async with asyncio.timeout(5):
        while not condition():
            await asyncio.sleep(0.01)


def _state(hass: HomeAssistant, entry: MockConfigEntry) -> dict[str, Any]:
    """Return the filler word diagnostics of a panel."""
    return hass.data[DATA_FILLERS].diagnostics(entry)


async def test_set_is_synthesized_and_pushed(
    hass: HomeAssistant,
    hass_storage: dict[str, Any],
    speech: FakeTTS,
    panel: FakePanel,
    wallview_entry: MockConfigEntry,
) -> None:
    """Test a panel without the set gets every phrase."""
    await _setup(hass, wallview_entry)

    [use] = panel.uses
    key = use["key"]
    assert len(key) == 16
    assert int(key, 16) >= 0
    assert use == {
        "key": key,
        "key_2": key,
        "wake_word": "Okay Nabu",
        "wake_word_2": "",
    }
    assert speech.spoken == list(CZECH)
    assert [put["text"] for put in panel.puts] == list(CZECH)
    assert [put["index"] for put in panel.puts] == list(range(len(CZECH)))
    for put in panel.puts:
        assert put["key"] == key
        assert put["count"] == len(CZECH)
        audio = base64.b64decode(put["audio"])
        assert audio == prepare(_wav())
        assert MIN_BYTES <= len(audio) <= MAX_BYTES
    [commit] = panel.commits
    assert commit["key"] == key
    assert commit["count"] == len(CZECH)
    assert commit["language"] == "cs"

    diagnostics = await async_get_config_entry_diagnostics(hass, wallview_entry)
    assert diagnostics["voice_fillers"] == {
        "key": key,
        "key_2": key,
        "held": [key],
        "generation": {"accepted": list(CZECH), "rejected": {}},
        "attempts": 0,
        "push_error": None,
    }


async def test_reconnect_with_the_set_held(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    panel_device: dr.DeviceEntry,
    wallview_entry: MockConfigEntry,
) -> None:
    """Test the key is sent again after a reconnect, and nothing synthesized."""
    await _setup(hass, wallview_entry)
    puts = len(panel.puts)

    hass.bus.async_fire(EVENT_VOICE_FILLERS_WANTED, {"device_id": panel_device.id})
    await _settle(hass)
    hass.states.async_set("assist_satellite.panel", "unavailable")
    hass.states.async_set("assist_satellite.panel", "idle")
    await _settle(hass)
    hass.bus.async_fire(EVENT_VOICE_FILLERS_WANTED, {"device_id": "unknown"})
    await _settle(hass)

    assert len(panel.uses) == 3
    assert panel.uses[0] == panel.uses[1] == panel.uses[2]
    assert len(panel.puts) == puts
    assert len(speech.spoken) == len(CZECH)


@pytest.mark.usefixtures("speech")
async def test_action_registered_later(
    hass: HomeAssistant,
    panel_entities: None,
    wallview_entry: MockConfigEntry,
    caplog: pytest.LogCaptureFixture,
) -> None:
    """Test older firmware gets nothing, and a new one once its action appears."""
    caplog.set_level(logging.DEBUG)
    await _setup(hass, wallview_entry)
    assert "has no filler word actions" in caplog.text
    assert _state(hass, wallview_entry)["key"] == ""

    fake = FakePanel(hass)
    fake.register("put", "commit", "use")
    await _settle(hass)

    assert len(fake.uses) == 1
    assert fake.commits


async def test_unchanged_voice_is_not_sent_again(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    wallview_entry: MockConfigEntry,
) -> None:
    """Test changes that leave the voice alone send nothing."""
    await _setup(hass, wallview_entry)

    hass.states.async_set("assist_satellite.panel", "listening")
    await _settle(hass)
    hass.states.async_set("assist_satellite.panel", "idle")
    hass.states.async_set("select.panel_pipeline", "preferred", {"options": []})
    hass.states.async_set("select.someone_else", "on")
    hass.states.async_set("select.panel_pipeline_2", "preferred", {"options": []})
    hass.states.async_set("tts.fake", "2026-01-01T00:00:00+00:00")
    await _update_pipeline(hass, conversation_language="cs")
    await _settle(hass)

    assert len(panel.uses) == 1


async def test_voice_follows_the_pipeline(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    wallview_entry: MockConfigEntry,
) -> None:
    """Test every change of the voice gives a new key and is sent once."""
    await _setup(hass, wallview_entry)

    async def sent(changes: int) -> str:
        await _settle(hass)
        assert len(panel.uses) == changes
        return str(panel.uses[-1]["key"])

    keys = [await sent(1)]
    await _update_pipeline(hass, tts_voice="antonin")
    keys.append(await sent(2))
    await _update_pipeline(hass, tts_voice=None)
    keys.append(await sent(3))
    speech.speed = 2
    hass.states.async_set("assist_satellite.panel", "listening")
    hass.states.async_set("assist_satellite.panel", "idle")
    keys.append(await sent(4))
    await _update_pipeline(hass, tts_language="en-US")
    keys.append(await sent(5))
    assert panel.commits[-1]["language"] == "en"
    with patch.dict(LANGUAGES, {"en": ("One.", "Two.", "Three.", "Four.")}):
        hass.states.async_set("assist_satellite.panel", "listening")
        hass.states.async_set("assist_satellite.panel", "idle")
        keys.append(await sent(6))

    assert len(set(keys)) == len(keys)


async def _assert_no_voice(hass: HomeAssistant) -> None:
    with pytest.raises(ServiceValidationError) as error:
        await hass.services.async_call(
            DOMAIN, SERVICE_REGENERATE_VOICE_FILLERS, blocking=True
        )
    assert error.value.translation_key == "no_eligible_voice"


@pytest.mark.parametrize(
    "changes",
    [
        {"tts_engine": None},
        {"tts_engine": "tts.missing"},
        {"tts_language": "de-DE"},
    ],
)
async def test_no_filler_words(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    wallview_entry: MockConfigEntry,
    changes: dict[str, Any],
) -> None:
    """Test a pipeline without a usable voice gives an empty key."""
    await _update_pipeline(hass, **changes)
    await _setup(hass, wallview_entry)

    [use] = panel.uses
    assert use["key"] == use["key_2"] == ""
    assert not speech.spoken
    assert not panel.puts

    await _assert_no_voice(hass)
    await _settle(hass)
    assert not speech.spoken


async def test_options_that_differ_on_every_read(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    wallview_entry: MockConfigEntry,
    caplog: pytest.LogCaptureFixture,
) -> None:
    """Test an engine that names no stable voice is never asked to speak."""
    speech.unstable = True
    await _setup(hass, wallview_entry)
    await _update_pipeline(hass, tts_voice="antonin")
    hass.states.async_set("assist_satellite.panel", "listening")
    hass.states.async_set("assist_satellite.panel", "idle")
    await _settle(hass)

    assert [(use["key"], use["key_2"]) for use in panel.uses] == [("", "")]
    assert not speech.spoken
    assert not panel.puts
    assert caplog.text.count("its default options differ on every read") == 1


async def test_selects(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    wallview_entry: MockConfigEntry,
) -> None:
    """Test the pipeline and wake word selects decide what the panel is told."""
    data = async_get_pipeline(hass).to_json()
    del data["id"]
    data |= {"name": "English", "tts_language": "en-US"}
    await hass.data["assist_pipeline"].pipeline_store.async_create_item(data)
    await _setup(hass, wallview_entry)
    czech = panel.uses[-1]["key"]

    hass.states.async_set("select.panel_pipeline_2", "English")
    await _settle(hass)
    english = panel.uses[-1]["key_2"]
    assert english != czech
    assert panel.uses[-1]["key"] == czech

    hass.states.async_set("select.panel_wake_word", "unavailable")
    hass.states.async_set("select.panel_wake_word_2", "Hey Jarvis")
    await _settle(hass)
    assert panel.uses[-1]["wake_word"] == ""
    assert panel.uses[-1]["wake_word_2"] == "Hey Jarvis"

    hass.states.async_set("select.panel_pipeline", "English")
    await _settle(hass)
    assert panel.uses[-1]["key"] == english
    assert panel.commits[-1]["key"] == english

    hass.states.async_set("select.panel_pipeline", "Gone")
    await _settle(hass)
    assert panel.uses[-1]["key"] == ""


async def test_engine_removed_and_added(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    wallview_entry: MockConfigEntry,
) -> None:
    """Test the voice follows the engine appearing and disappearing."""
    await _setup(hass, wallview_entry)
    key = panel.uses[-1]["key"]

    await speech.async_remove()
    await _settle(hass)
    assert panel.uses[-1]["key"] == ""

    await hass.data[DATA_COMPONENT].async_add_entities([FakeTTS()])
    await _settle(hass)
    assert panel.uses[-1]["key"] == key
    assert len(panel.uses) == 3


async def test_rejected_phrases(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    wallview_entry: MockConfigEntry,
) -> None:
    """Test phrases that are too long or silent are left out."""
    speech.audio["Moment."] = _wav(1.6)
    speech.audio["Chvilku."] = _wav(amplitude=0)
    speech.audio["Podívám se na to."] = b"not a WAV"
    await _setup(hass, wallview_entry)

    assert panel.commits[0]["count"] == len(CZECH) - 3
    rejected = _state(hass, wallview_entry)["generation"]["rejected"]
    assert rejected["Chvilku."] == "silence"
    assert rejected["Moment."].endswith("s long")
    assert rejected["Podívám se na to."] == "not a PCM WAV file"


@pytest.mark.parametrize(("usable", "committed"), [(3, 0), (4, 1)])
async def test_too_few_phrases(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    panel_device: dr.DeviceEntry,
    wallview_entry: MockConfigEntry,
    caplog: pytest.LogCaptureFixture,
    usable: int,
    committed: int,
) -> None:
    """Test a set needs four phrases, and is not tried again without."""
    for text in CZECH[usable:]:
        speech.audio[text] = _wav(amplitude=0)
    await _setup(hass, wallview_entry)
    hass.bus.async_fire(EVENT_VOICE_FILLERS_WANTED, {"device_id": panel_device.id})
    await _settle(hass)

    assert len(panel.commits) == committed
    assert len(speech.spoken) == len(CZECH)
    assert caplog.text.count("too few usable filler words") == 1 - committed


async def test_engine_error_is_retried(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    wallview_entry: MockConfigEntry,
    caplog: pytest.LogCaptureFixture,
) -> None:
    """Test a failing engine is tried again after a pause."""
    speech.failures = 2
    await _setup(hass, wallview_entry)

    assert panel.commits
    assert caplog.text.count("Could not synthesize the filler words") == 2


@pytest.mark.parametrize("error", ["raise", "hang"])
async def test_engine_attempts_are_limited(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    panel_device: dr.DeviceEntry,
    wallview_entry: MockConfigEntry,
    monkeypatch: pytest.MonkeyPatch,
    caplog: pytest.LogCaptureFixture,
    error: str,
) -> None:
    """Test a set is given up after the last attempt."""
    monkeypatch.setattr(voice_fillers, "MAX_GENERATION_ATTEMPTS", 2)
    if error == "raise":
        speech.failures = 100
    else:
        monkeypatch.setattr(voice_fillers, "SYNTHESIS_TIMEOUT", 0.05)
        speech.hang = asyncio.Event()
        speech.audio = {text: _wav() for text in CZECH}
    assert await hass.config_entries.async_setup(wallview_entry.entry_id)
    await _until(lambda: _state(hass, wallview_entry)["attempts"] == 2)
    if speech.hang is not None:
        speech.hang.set()
    await _settle(hass)

    hass.bus.async_fire(EVENT_VOICE_FILLERS_WANTED, {"device_id": panel_device.id})
    await _settle(hass)
    assert _state(hass, wallview_entry)["attempts"] == 2
    assert not panel.puts
    assert "error" in _state(hass, wallview_entry)["generation"]
    assert caplog.text.count("No more filler words are synthesized") == 1


async def test_synthesis_waits_for_quiet(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    wallview_entry: MockConfigEntry,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Test nothing is synthesized while any satellite is in a voice command."""
    monkeypatch.setattr(voice_fillers, "QUIET_SECONDS", 0.05)
    hass.states.async_set("assist_satellite.kitchen", "processing")
    assert await hass.config_entries.async_setup(wallview_entry.entry_id)
    await _until(lambda: panel.uses)
    await asyncio.sleep(0.1)
    assert not speech.spoken

    hass.states.async_set("assist_satellite.kitchen", "idle")
    await _settle(hass)
    assert panel.commits


async def test_push_pauses_while_the_panel_is_busy(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    wallview_entry: MockConfigEntry,
) -> None:
    """Test no file is sent while the panel is in a voice command."""

    def start_command() -> None:
        if len(panel.puts) == 1:
            hass.states.async_set("assist_satellite.panel", "responding")

    panel.on_put = start_command
    assert await hass.config_entries.async_setup(wallview_entry.entry_id)
    await _until(lambda: panel.puts)
    await asyncio.sleep(0.1)
    assert len(panel.puts) == 1

    hass.states.async_set("assist_satellite.panel", "idle")
    await _settle(hass)
    assert len(panel.puts) == len(CZECH)
    assert panel.commits


async def test_push_is_retried_from_the_first_file(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    wallview_entry: MockConfigEntry,
) -> None:
    """Test a refused file sends the whole set again without synthesizing."""

    def fail_third() -> None:
        if len(panel.puts) == 2:
            panel.put_failures = 1
            panel.on_put = None

    panel.on_put = fail_third
    await _setup(hass, wallview_entry)

    assert [put["index"] for put in panel.puts] == [0, 1, *range(len(CZECH))]
    assert len(speech.spoken) == len(CZECH)
    assert panel.commits
    assert _state(hass, wallview_entry)["push_error"] is None


async def test_push_is_retried_at_a_reconnect(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    panel_device: dr.DeviceEntry,
    wallview_entry: MockConfigEntry,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Test a reconnected panel gets the waiting set without a pause."""
    monkeypatch.setattr(voice_fillers, "CALL_RETRY_SECONDS", (600,))
    panel.put_failures = 1
    assert await hass.config_entries.async_setup(wallview_entry.entry_id)
    await _until(lambda: _state(hass, wallview_entry)["push_error"])
    assert _state(hass, wallview_entry)["push_error"] == "HomeAssistantError"

    hass.bus.async_fire(EVENT_VOICE_FILLERS_WANTED, {"device_id": panel_device.id})
    await _settle(hass)

    assert panel.commits
    assert len(speech.spoken) == len(CZECH)


async def test_refused_set_is_not_synthesized_without_end(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    panel_device: dr.DeviceEntry,
    wallview_entry: MockConfigEntry,
    monkeypatch: pytest.MonkeyPatch,
    caplog: pytest.LogCaptureFixture,
) -> None:
    """Test a refused set is dropped when it expires, and made a few times only."""
    monkeypatch.setattr(voice_fillers, "SET_LIFETIME_SECONDS", 0.3)
    monkeypatch.setattr(voice_fillers, "CALL_RETRY_SECONDS", (0.5,))
    monkeypatch.setattr(voice_fillers, "MAX_GENERATION_ATTEMPTS", 2)
    panel.put_failures = 5
    await _setup(hass, wallview_entry)

    assert panel.put_attempts == 1
    assert _state(hass, wallview_entry)["attempts"] == 1

    for _ in range(3):
        hass.bus.async_fire(EVENT_VOICE_FILLERS_WANTED, {"device_id": panel_device.id})
        await _settle(hass)
    assert panel.put_attempts == 2
    assert _state(hass, wallview_entry)["attempts"] == 2
    assert not panel.commits
    assert caplog.text.count("No more filler words are synthesized") == 1


async def test_committed_sets_are_not_limited(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    panel_device: dr.DeviceEntry,
    wallview_entry: MockConfigEntry,
) -> None:
    """Test a voice the panel keeps evicting is synthesized as often as needed."""
    await _setup(hass, wallview_entry)

    for _ in range(voice_fillers.MAX_GENERATION_ATTEMPTS + 2):
        panel.held.clear()
        hass.bus.async_fire(EVENT_VOICE_FILLERS_WANTED, {"device_id": panel_device.id})
        await _settle(hass)

    assert len(panel.commits) == voice_fillers.MAX_GENERATION_ATTEMPTS + 3
    assert _state(hass, wallview_entry)["attempts"] == 0


@pytest.mark.parametrize("change", ["pipeline", "default_options"])
async def test_voice_changed_during_synthesis(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    wallview_entry: MockConfigEntry,
    change: str,
) -> None:
    """Test a set of a voice that changed meanwhile never reaches the panel."""
    speech.hang = asyncio.Event()
    assert await hass.config_entries.async_setup(wallview_entry.entry_id)
    await _until(lambda: speech.spoken)

    if change == "pipeline":
        await _update_pipeline(hass, tts_voice="antonin")
    else:
        speech.speed = 2
    speech.hang.set()
    await _settle(hass)

    old, new = (use["key"] for use in panel.uses)
    assert old != new
    assert {put["key"] for put in panel.puts} == {new}
    assert [commit["key"] for commit in panel.commits] == [new]


async def test_dropped_set_is_shown(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    wallview_entry: MockConfigEntry,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Test the diagnostics say that a set of a changed voice was dropped."""
    monkeypatch.setattr(voice_fillers, "CALL_RETRY_SECONDS", (600,))
    speech.hang = asyncio.Event()
    assert await hass.config_entries.async_setup(wallview_entry.entry_id)
    await _until(lambda: speech.spoken)

    speech.speed = 2
    panel.use_failures = 1
    speech.hang.set()
    await _settle(hass)

    assert _state(hass, wallview_entry)["generation"] == {
        "dropped": "the voice changed during synthesis"
    }
    assert not panel.puts


async def test_regenerate_while_another_panel_synthesizes(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    entity_registry: er.EntityRegistry,
    device_registry: dr.DeviceRegistry,
    wallview_entry: MockConfigEntry,
) -> None:
    """Test a regenerated panel gets no audio synthesized before the request."""
    speech.hang = asyncio.Event()
    assert await hass.config_entries.async_setup(wallview_entry.entry_id)
    await _until(lambda: speech.spoken)
    second, entry, device = _add_second_panel(hass, entity_registry, device_registry)
    assert await hass.config_entries.async_setup(entry.entry_id)
    await _until(lambda: second.uses)

    speech.audio = {text: _wav(amplitude=0.2) for text in CZECH}
    hass.data[DATA_TTS_MANAGER].mem_cache.clear()
    await hass.services.async_call(
        DOMAIN,
        SERVICE_REGENERATE_VOICE_FILLERS,
        {"device_id": device.id},
        blocking=True,
    )
    speech.hang.set()
    await _settle(hass)

    fresh = base64.b64encode(prepare(_wav(amplitude=0.2))).decode()
    assert {put["audio"] for put in panel.puts + second.puts} == {fresh}
    assert len(panel.commits) == len(second.commits) == 1


async def test_missing_actions_and_unload(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel_entities: None,
    wallview_entry: MockConfigEntry,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Test unloading stops a set waiting to be pushed."""
    monkeypatch.setattr(voice_fillers, "CALL_RETRY_SECONDS", (600,))
    fake = FakePanel(hass)
    fake.register("use")
    assert await hass.config_entries.async_setup(wallview_entry.entry_id)
    await _until(lambda: _state(hass, wallview_entry)["push_error"])

    assert await hass.config_entries.async_unload(wallview_entry.entry_id)
    await _settle(hass)
    assert _state(hass, wallview_entry) == {}


async def test_refused_key_is_sent_again(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    wallview_entry: MockConfigEntry,
) -> None:
    """Test a refused key is sent again after a pause."""
    panel.use_failures = 2
    await _setup(hass, wallview_entry)
    await _until(lambda: panel.commits)

    assert len(panel.uses) == 3


async def test_retry_is_cancelled(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    wallview_entry: MockConfigEntry,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Test a planned retry ends with a new voice and with the entry."""
    monkeypatch.setattr(voice_fillers, "CALL_RETRY_SECONDS", (600,))
    panel.use_failures = 2
    await _setup(hass, wallview_entry)
    await _update_pipeline(hass, tts_voice="antonin")
    await _settle(hass)
    assert len(panel.uses) == 2

    assert await hass.config_entries.async_unload(wallview_entry.entry_id)
    async_fire_time_changed(hass, dt_util.utcnow() + timedelta(seconds=601))
    await _settle(hass)
    assert len(panel.uses) == 2


@pytest.mark.parametrize(
    ("field", "value"),
    [("protocol", 1), ("held", None), ("max_files", 0), ("max_set_bytes", None)],
)
async def test_unknown_protocol(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    wallview_entry: MockConfigEntry,
    field: str,
    value: object,
) -> None:
    """Test a panel that answers otherwise gets no files."""
    panel.answer[field] = value
    await _setup(hass, wallview_entry)

    assert len(panel.uses) == 1
    assert not speech.spoken


@pytest.mark.parametrize(
    ("limit", "value", "count"),
    [
        ("max_files", 5, 5),
        ("max_set_bytes", 6 * len(prepare(_wav())), 6),
        ("max_files", 3, 0),
    ],
)
async def test_panel_limits(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    wallview_entry: MockConfigEntry,
    limit: str,
    value: int,
    count: int,
) -> None:
    """Test no more is sent than the panel accepts."""
    panel.answer[limit] = value
    await _setup(hass, wallview_entry)

    assert len(panel.puts) == count


async def test_regenerate(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    panel_device: dr.DeviceEntry,
    device_registry: dr.DeviceRegistry,
    wallview_entry: MockConfigEntry,
) -> None:
    """Test the action synthesizes and pushes the set again."""
    await _setup(hass, wallview_entry)
    key = panel.commits[0]["key"]

    def forget_recent_speech() -> None:
        hass.data[DATA_TTS_MANAGER].mem_cache.clear()

    forget_recent_speech()

    await hass.services.async_call(
        DOMAIN,
        SERVICE_REGENERATE_VOICE_FILLERS,
        {"device_id": panel_device.id},
        blocking=True,
    )
    await _settle(hass)
    assert [commit["key"] for commit in panel.commits] == [key, key]
    assert len(panel.puts) == 2 * len(CZECH)
    assert len(speech.spoken) == 2 * len(CZECH)

    forget_recent_speech()
    with patch.object(voice_fillers, "time", wraps=time) as clock:
        now = time.monotonic()
        clock.monotonic.return_value = now + 290
        with pytest.raises(ServiceValidationError) as error:
            await hass.services.async_call(
                DOMAIN, SERVICE_REGENERATE_VOICE_FILLERS, blocking=True
            )
        assert error.value.translation_key == "regeneration_rate_limit"
        await _settle(hass)
        assert len(panel.commits) == 2
        clock.monotonic.return_value = now + 300
        await hass.services.async_call(
            DOMAIN, SERVICE_REGENERATE_VOICE_FILLERS, blocking=True
        )
        await _settle(hass)
    assert len(panel.commits) == 3
    assert len(speech.spoken) == 3 * len(CZECH)

    other = MockConfigEntry(domain="other")
    other.add_to_hass(hass)
    device = device_registry.async_get_or_create(
        config_entry_id=other.entry_id, identifiers={("other", "1")}
    )
    with pytest.raises(ServiceValidationError):
        await hass.services.async_call(
            DOMAIN,
            SERVICE_REGENERATE_VOICE_FILLERS,
            {"device_id": device.id},
            blocking=True,
        )


async def test_two_panels_share_a_set(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    entity_registry: er.EntityRegistry,
    device_registry: dr.DeviceRegistry,
    wallview_entry: MockConfigEntry,
) -> None:
    """Test one voice is synthesized once for two panels."""
    second, entry, _ = _add_second_panel(hass, entity_registry, device_registry)

    assert await hass.config_entries.async_setup(wallview_entry.entry_id)
    await _settle(hass)

    assert len(panel.commits) == len(second.commits) == 1
    assert panel.puts == second.puts
    assert len(speech.spoken) == len(CZECH)
    generation = _state(hass, wallview_entry)["generation"]
    assert generation == _state(hass, entry)["generation"]
    assert generation["accepted"] == list(CZECH)


async def test_pipelines_that_cannot_be_watched(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    wallview_entry: MockConfigEntry,
    caplog: pytest.LogCaptureFixture,
) -> None:
    """Test one warning when Home Assistant gives no pipeline changes."""
    store = hass.data["assist_pipeline"].pipeline_store
    with patch.object(store, "async_add_listener", side_effect=AttributeError):
        await _setup(hass, wallview_entry)

    assert caplog.text.count("Cannot watch the Assist pipelines") == 1
    assert panel.commits


async def test_without_assist(
    hass: HomeAssistant,
    panel: FakePanel,
    wallview_entry: MockConfigEntry,
    caplog: pytest.LogCaptureFixture,
) -> None:
    """Test a Home Assistant without Assist gives no filler words."""
    await _setup(hass, wallview_entry)

    assert panel.uses[0]["key"] == ""
    assert caplog.text.count("Filler words are off") == 1


async def test_engine_lookup_fails(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    wallview_entry: MockConfigEntry,
) -> None:
    """Test a failing engine lookup gives no filler words."""
    with patch.object(voice_fillers, "get_engine_instance", side_effect=KeyError):
        await _setup(hass, wallview_entry)

    assert panel.uses[0]["key"] == ""


async def test_panel_not_in_esphome(
    hass: HomeAssistant,
    speech: FakeTTS,
    entity_registry: er.EntityRegistry,
    wallview_entry: MockConfigEntry,
) -> None:
    """Test a panel without an ESPHome entry is left alone."""
    await _setup(hass, wallview_entry)
    entity = entity_registry.async_get_or_create("select", "other", "1")
    hass.states.async_set(entity.entity_id, "on")
    await _assert_no_voice(hass)
    await _settle(hass)

    assert _state(hass, wallview_entry)["key"] == ""
    assert not speech.spoken


async def test_panel_leaves_esphome_during_a_push(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    esphome_entry: MockConfigEntry,
    wallview_entry: MockConfigEntry,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Test a push ends when the panel can no longer be reached."""
    monkeypatch.setattr(voice_fillers, "CALL_RETRY_SECONDS", (600,))

    def leave() -> None:
        hass.config_entries.async_update_entry(esphome_entry, unique_id="gone")

    panel.on_put = leave
    assert await hass.config_entries.async_setup(wallview_entry.entry_id)
    await _until(lambda: _state(hass, wallview_entry)["push_error"])

    assert len(panel.puts) == 1
    assert not panel.commits


@pytest.mark.parametrize("language", list(LANGUAGES))
def test_texts(language: str) -> None:
    """Test every language's phrases fit the panel and any request."""
    texts = LANGUAGES[language]
    assert 4 <= len(texts) <= 16
    assert len(set(texts)) == len(texts)
    assert all(1 <= len(text) <= 40 and not set("[]") & set(text) for text in texts)
    assert "Podívám se na to." in LANGUAGES["cs"]
    assert not {"Podívám se.", "Mrknu na to.", "Zjistím to."} & set(LANGUAGES["cs"])


def test_primary_subtag() -> None:
    """Test language tags are compared by their first part."""
    assert primary_subtag("cs_CZ") == primary_subtag("CS-cz") == "cs"
    assert primary_subtag(None) == ""


def _samples(audio: bytes) -> array[int]:
    """Return the samples of prepared audio."""
    return array("h", audio)


def _streamed(data: bytes) -> bytes:
    """Return a WAV as ffmpeg writes it to a pipe, its sizes unknown."""
    with wave.open(io.BytesIO(data)) as file:
        frames = file.readframes(file.getnframes())
    unknown = b"\xff\xff\xff\xff"
    return b"".join(
        (
            b"RIFF",
            unknown,
            b"WAVEfmt ",
            struct.pack("<IHHIIHH", 16, 1, 1, 16000, 32000, 2, 16),
            b"LIST",
            struct.pack("<I", 26),
            b"INFOISFT",
            struct.pack("<I", 14),
            b"Lavf61.7.100\x00\x00",
            b"data",
            unknown,
            frames,
        )
    )


def test_streamed_wav() -> None:
    """Test the WAV Home Assistant's conversion streams is read to its end."""
    assert prepare(_streamed(_wav())) == prepare(_wav())


def test_trim_and_fade() -> None:
    """Test the pauses are cut off and the ends faded."""
    samples = _samples(prepare(_wav(0.5, lead=0.4, tail=0.3)))

    assert len(samples) == int(16000 * (0.01 + 0.5 + 0.04))
    assert samples[0] == samples[-1] == 0


def test_threshold_follows_the_loudest_part() -> None:
    """Test noise far below the voice counts as silence."""
    assert len(_samples(prepare(_wav(0.5, noise=0.002)))) == int(16000 * 0.55)
    assert len(_samples(prepare(_wav(0.5, noise=0.05)))) == int(16000 * 0.9)


def test_peak_limit() -> None:
    """Test a loud phrase is scaled down, a quiet one left alone."""
    assert max(_samples(prepare(_wav(amplitude=1.0)))) == PEAK_LIMIT
    assert max(_samples(prepare(_wav(amplitude=0.3)))) == int(0.3 * 32767)


def test_longest_audio() -> None:
    """Test a phrase of 1.5 s is still taken."""
    assert len(prepare(_wav(1.45))) == MAX_BYTES == 48000


@pytest.mark.parametrize(
    ("data", "reason"),
    [
        (b"", "not a PCM WAV file"),
        (_wav(rate=22050), "not 16 kHz mono 16-bit"),
        (_wav(amplitude=0), "silence"),
        (_wav(0.1), "s long"),
        (_wav(1.46), "1.51 s long"),
    ],
)
def test_rejected_audio(data: bytes, reason: str) -> None:
    """Test audio the panel cannot play as a filler word."""
    with pytest.raises(RejectedAudioError, match=reason):
        prepare(data)


@pytest.mark.parametrize(
    "selection", [None, "unknown", "unavailable", "Gone", "Duplicate"]
)
async def test_unresolved_pipeline(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    wallview_entry: MockConfigEntry,
    selection: str | None,
) -> None:
    """Only explicit, unambiguous pipeline choices can start synthesis."""
    if selection is None:
        hass.states.async_remove("select.panel_pipeline")
    else:
        if selection == "Duplicate":
            data = async_get_pipeline(hass).to_json()
            del data["id"]
            data["name"] = selection
            for _ in range(2):
                await hass.data["assist_pipeline"].pipeline_store.async_create_item(
                    dict(data)
                )
        hass.states.async_set("select.panel_pipeline", selection)
    await _setup(hass, wallview_entry)
    await _assert_no_voice(hass)
    await _settle(hass)
    assert not speech.spoken
    assert panel.uses[-1]["key"] == ""
    hass.states.async_set("select.panel_pipeline", "preferred")
    await _settle(hass)
    assert panel.commits


@pytest.mark.parametrize("consent", [False, True])
async def test_generation_consent(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    panel_device: dr.DeviceEntry,
    wallview_entry: MockConfigEntry,
    consent: bool,
) -> None:
    """A panel's setup choice applies to automatic and manual generation."""
    hass.config_entries.async_update_entry(
        wallview_entry, data={"generate_fillers": consent}
    )
    await _setup(hass, wallview_entry)
    assert bool(speech.spoken) is consent
    assert bool(panel.uses[-1]["key"]) is consent
    assert bool(panel.uses[-1]["key_2"]) is consent
    assert await hass.config_entries.async_reload(wallview_entry.entry_id)
    await _settle(hass)
    assert bool(panel.uses[-1]["key"]) is consent
    assert bool(panel.uses[-1]["key_2"]) is consent
    hass.bus.async_fire(EVENT_VOICE_FILLERS_WANTED, {"device_id": panel_device.id})
    if consent:
        await hass.services.async_call(
            DOMAIN, SERVICE_REGENERATE_VOICE_FILLERS, blocking=True
        )
    else:
        await _assert_no_voice(hass)
    await _settle(hass)
    assert len(panel.commits) == (2 if consent else 0)
    assert bool(speech.spoken) is consent


@pytest.mark.parametrize("held", [True, False])
async def test_upgrade_playback_without_consent(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    panel_device: dr.DeviceEntry,
    wallview_entry: MockConfigEntry,
    held: bool,
) -> None:
    """Legacy panels select existing audio but never pay for a missing set."""
    hass.config_entries.async_update_entry(wallview_entry, data={})
    await _setup(hass, wallview_entry)
    first = panel.uses[-1]["key"]
    assert first and panel.uses[-1]["key_2"] == first
    assert not speech.spoken
    if held:
        panel.held.append(first)
    form = await hass.config_entries.options.async_init(wallview_entry.entry_id)
    values = form["data_schema"]({})
    assert values["generate_fillers"] is False
    await hass.config_entries.options.async_configure(form["flow_id"], values)
    assert "generate_fillers" not in wallview_entry.options
    assert await hass.config_entries.async_reload(wallview_entry.entry_id)
    await _settle(hass)
    assert panel.uses[-1]["key"] == panel.uses[-1]["key_2"] == first
    assert _state(hass, wallview_entry)["held"] == panel.held
    await _assert_no_voice(hass)
    with pytest.raises(ServiceValidationError) as error:
        await hass.services.async_call(
            DOMAIN,
            SERVICE_REGENERATE_VOICE_FILLERS,
            {"device_id": panel_device.id},
            blocking=True,
        )
    assert error.value.translation_key == "no_eligible_voice"
    await _update_pipeline(hass, tts_voice="antonin")
    await _settle(hass)
    second = panel.uses[-1]["key"]
    await _update_pipeline(hass, tts_language="en-US")
    await _settle(hass)
    third = panel.uses[-1]["key"]
    assert first and second and third and len({first, second, third}) == 3
    await _assert_no_voice(hass)
    hass.bus.async_fire(EVENT_VOICE_FILLERS_WANTED, {"device_id": panel_device.id})
    await _settle(hass)
    assert not speech.spoken
    assert not panel.puts
    assert not panel.commits


@pytest.mark.parametrize("initial", [None, False, True])
async def test_change_generation_consent(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    wallview_entry: MockConfigEntry,
    initial: bool | None,
) -> None:
    """Apply changes to loaded panels even when the dashboard is unavailable."""
    hass.config_entries.async_update_entry(
        wallview_entry, data={} if initial is None else {"generate_fillers": initial}
    )
    dashboard = {"show_dashboard": True, "previous_url": "saved"}
    hass.config_entries.async_update_entry(wallview_entry, options=dashboard)
    await _setup(hass, wallview_entry)
    enabled = initial is True
    for new in (not enabled, enabled):
        form = await hass.config_entries.options.async_init(wallview_entry.entry_id)
        values = form["data_schema"]({})
        assert values["generate_fillers"] is enabled
        values["generate_fillers"] = new
        await hass.config_entries.options.async_configure(form["flow_id"], values)
        await _settle(hass)
        assert wallview_entry.options == {**dashboard, "generate_fillers": new}
        assert bool(panel.uses[-1]["key"]) is new
        assert bool(panel.uses[-1]["key_2"]) is new
        if new:
            assert speech.spoken
            await hass.services.async_call(
                DOMAIN, SERVICE_REGENERATE_VOICE_FILLERS, blocking=True
            )
            await _settle(hass)
            assert speech.spoken
        else:
            await _assert_no_voice(hass)
        enabled = new
    assert await hass.config_entries.async_reload(wallview_entry.entry_id)
    await _settle(hass)
    assert bool(panel.uses[-1]["key"]) is enabled
    assert bool(panel.uses[-1]["key_2"]) is enabled


async def test_regeneration_permissions(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    panel_device: dr.DeviceEntry,
    wallview_entry: MockConfigEntry,
) -> None:
    """Only administrators can regenerate, with a shared limit across reloads."""
    await _setup(hass, wallview_entry)
    user = await hass.auth.async_create_user("User", group_ids=[GROUP_ID_USER])
    admin = await hass.auth.async_create_user("Admin", group_ids=[GROUP_ID_ADMIN])

    async def regenerate(user_id: str, device: bool = False) -> None:
        await hass.services.async_call(
            DOMAIN,
            SERVICE_REGENERATE_VOICE_FILLERS,
            {"device_id": panel_device.id} if device else {},
            context=Context(user_id=user_id),
            blocking=True,
        )

    with pytest.raises(Unauthorized):
        await regenerate(user.id)
    await regenerate(admin.id)
    with pytest.raises(ServiceValidationError):
        await regenerate(admin.id, device=True)
    await _settle(hass)
    assert len(panel.commits) == 2
    assert await hass.config_entries.async_reload(wallview_entry.entry_id)
    await _settle(hass)
    with pytest.raises(ServiceValidationError):
        await regenerate(admin.id)
    assert len(panel.commits) == 2


async def test_selection_lost_while_waiting(
    hass: HomeAssistant,
    speech: FakeTTS,
    panel: FakePanel,
    wallview_entry: MockConfigEntry,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Recheck the selection before paying for a phrase after a quiet wait."""
    monkeypatch.setattr(voice_fillers, "QUIET_SECONDS", 0.05)
    hass.states.async_set("assist_satellite.kitchen", "processing")
    hass.states.async_set("select.panel_pipeline", async_get_pipeline(hass).name)
    store = hass.data["assist_pipeline"].pipeline_store
    with patch.object(store, "async_add_listener", side_effect=AttributeError):
        assert await hass.config_entries.async_setup(wallview_entry.entry_id)
        await _until(lambda: panel.uses)
    assert panel.uses[-1]["key"]
    await _update_pipeline(hass, name="Renamed")
    hass.states.async_set("assist_satellite.kitchen", "idle")
    await _settle(hass)
    assert not speech.spoken
    assert panel.uses[-1]["key"] == ""

"""Filler words in the voice of each panel's Assist pipeline.

The integration names the current voice with a key, synthesizes the phrases
with the pipeline's text-to-speech when the panel does not hold that key, and
pushes them over the panel's ESPHome actions.
"""

import asyncio
import base64
from dataclasses import asdict, dataclass, field
import hashlib
import json
import logging
import time
from typing import Any, Final

import probatio

from homeassistant.components import tts
from homeassistant.components.assist_pipeline import (
    DOMAIN as ASSIST_PIPELINE_DOMAIN,
    Pipeline,
    async_get_pipelines,
)
from homeassistant.components.assist_pipeline.pipeline import async_get_pipeline
from homeassistant.components.tts.const import DOMAIN as TTS_DOMAIN
from homeassistant.components.tts.helper import get_engine_instance
from homeassistant.config_entries import ConfigEntry
from homeassistant.const import (
    EVENT_SERVICE_REGISTERED,
    EVENT_STATE_CHANGED,
    STATE_UNAVAILABLE,
    STATE_UNKNOWN,
)
from homeassistant.core import (
    CALLBACK_TYPE,
    Event,
    EventStateChangedData,
    HomeAssistant,
    State,
    callback,
)
from homeassistant.exceptions import HomeAssistantError, ServiceValidationError
from homeassistant.helpers import entity_registry as er
from homeassistant.helpers.event import async_call_later
from homeassistant.util import dt as dt_util
from homeassistant.util.hass_dict import HassKey

from .const import (
    ACTION_VOICE_FILLERS_COMMIT,
    ACTION_VOICE_FILLERS_PUT,
    ACTION_VOICE_FILLERS_USE,
    CONF_GENERATE_FILLERS,
    DOMAIN,
    ESPHOME_DOMAIN,
    EVENT_VOICE_FILLERS_WANTED,
)
from .filler_audio import TRIM_VERSION, RejectedAudioError, prepare
from .fillers import LANGUAGES, primary_subtag
from .pairing import action_name, entry_for_device, esphome_entry

_LOGGER = logging.getLogger(__name__)

PROTOCOL: Final = 2
MIN_FILES: Final = 4
QUIET_SECONDS: Final = 5.0
BUSY_POLL_SECONDS: Final = 1.0
CALL_GAP_SECONDS: Final = 0.5
PUSH_GAP_SECONDS: Final = 0.25
SYNTHESIS_TIMEOUT: Final = 30
ACTION_TIMEOUT: Final = 30
SET_LIFETIME_SECONDS: Final = 3600
GENERATION_RETRY_SECONDS: Final = (120, 600, 3600, 21600, 21600)
MAX_GENERATION_ATTEMPTS: Final = 6
REGENERATION_INTERVAL: Final = 300
CALL_RETRY_SECONDS: Final = (2, 10, 30, 60, 300)

SATELLITE_DOMAIN: Final = "assist_satellite"
SATELLITE_IDLE: Final = "idle"
SATELLITE_LISTENING: Final = "listening"
SATELLITE_BUSY: Final = (SATELLITE_LISTENING, "processing", "responding")
PREFERRED_PIPELINE: Final = "preferred"
NO_WAKE_WORD: Final = "no_wake_word"
SELECTS: Final = ("pipeline", "pipeline_2", "wake_word", "wake_word_2")

CALL_ERRORS: Final = (HomeAssistantError, TimeoutError, probatio.Invalid)


@dataclass(frozen=True)
class Use:
    """What the panel is told about the current voice."""

    key: str
    key_2: str
    wake_word: str
    wake_word_2: str


@dataclass(frozen=True)
class Voice:
    """Everything needed to synthesize the set of one key."""

    key: str
    engine: str
    language: str
    options: dict[str, Any]
    filler_language: str


@dataclass(frozen=True)
class Clip:
    """One synthesized phrase."""

    text: str
    audio: bytes


@dataclass(frozen=True)
class FillerSet:
    """The synthesized phrases of one key."""

    clips: tuple[Clip, ...]
    rejected: dict[str, str]
    generated: float

    @property
    def expired(self) -> bool:
        """Return whether the audio is too old to push."""
        return time.monotonic() - self.generated >= SET_LIFETIME_SECONDS


@dataclass(frozen=True)
class Limits:
    """What the panel accepts, as its `voice_fillers_use` answer says."""

    max_files: int
    min_file_bytes: int
    max_file_bytes: int
    max_set_bytes: int


NO_LIMITS: Final = Limits(0, 0, 0, 0)


@dataclass
class Attempts:
    """Syntheses of one key that failed or whose set no panel has confirmed."""

    count: int = 0
    retry_at: float = 0.0
    reported: bool = False


@dataclass
class Panel:
    """The filler word state of one panel."""

    entry: ConfigEntry
    lock: asyncio.Lock = field(default_factory=asyncio.Lock)
    reconnected: asyncio.Event = field(default_factory=asyncio.Event)
    told: Use | None = None
    key: str = ""
    held: list[str] = field(default_factory=list)
    limits: Limits = NO_LIMITS
    forced_key: str = ""
    supply: asyncio.Task[None] | None = None
    supply_key: str = ""
    call_failures: int = 0
    cancel_retry: CALLBACK_TYPE | None = None
    generation: dict[str, Any] = field(default_factory=dict)
    push_error: str | None = None


def _present(state: State | None) -> bool:
    """Return whether an entity exists and is available."""
    return state is not None and state.state != STATE_UNAVAILABLE


def _number(answer: dict[str, Any], name: str) -> int:
    """Return a positive integer of the panel's answer."""
    value = answer[name]
    if not isinstance(value, int) or value <= 0:
        raise ValueError(name)
    return value


def _parse_answer(answer: object) -> tuple[list[str], Limits] | None:
    """Return the held keys and the limits of a `voice_fillers_use` answer."""
    if not isinstance(answer, dict) or answer.get("protocol") != PROTOCOL:
        return None
    held = answer.get("held")
    if not isinstance(held, list):
        return None
    try:
        limits = Limits(
            _number(answer, "max_files"),
            _number(answer, "min_file_bytes"),
            _number(answer, "max_file_bytes"),
            _number(answer, "max_set_bytes"),
        )
    except (KeyError, ValueError):
        return None
    return [key for key in held if isinstance(key, str)], limits


def _summary(clips: list[Clip], rejected: dict[str, str]) -> dict[str, Any]:
    """Return a synthesis result for the diagnostics."""
    return {"accepted": [clip.text for clip in clips], "rejected": dict(rejected)}


def _fitting(clips: tuple[Clip, ...], limits: Limits) -> list[Clip]:
    """Return the clips the panel accepts."""
    fitting: list[Clip] = []
    total = 0
    for clip in clips:
        size = len(clip.audio)
        if (
            len(fitting) < limits.max_files
            and limits.min_file_bytes <= size <= limits.max_file_bytes
            and total + size <= limits.max_set_bytes
        ):
            fitting.append(clip)
            total += size
    return fitting


def _key(
    engine: str, language: str, options: dict[str, Any], filler_language: str
) -> str:
    """Return the key of a voice and its texts."""
    content = json.dumps(
        {
            "protocol": PROTOCOL,
            "trim": TRIM_VERSION,
            "engine": engine,
            "language": language,
            "options": options,
            "texts": list(LANGUAGES[filler_language]),
        },
        sort_keys=True,
        ensure_ascii=False,
        default=str,
    )
    return hashlib.sha256(content.encode()).hexdigest()[:16]


def filler_consent(entry: ConfigEntry) -> bool | None:
    """Return explicit consent, or None for an entry with playback only."""
    initial = entry.data.get(CONF_GENERATE_FILLERS)
    choice = entry.options.get(CONF_GENERATE_FILLERS, initial)
    return None if choice is None else choice is True


class VoiceFillers:
    """Keep every panel's filler words in the voice of its Assist pipeline."""

    def __init__(self, hass: HomeAssistant) -> None:
        """Initialize the filler word state."""
        self.hass = hass
        self._panels: dict[str, Panel] = {}
        self._sets: dict[str, FillerSet] = {}
        self._attempts: dict[str, Attempts] = {}
        self._unusable: set[str] = set()
        self._uncached: set[str] = set()
        self._reported: set[str] = set()
        self._unstable: set[str] = set()
        self._generation_lock = asyncio.Lock()
        self._last_synthesis = 0.0
        self._regenerate_after = 0.0
        self._watching_pipelines = False
        self._warned = False

    @callback
    def async_setup(self) -> None:
        """Listen for the panels' requests and for changes of their voice."""
        self.hass.bus.async_listen(EVENT_VOICE_FILLERS_WANTED, self._async_wanted)
        self.hass.bus.async_listen(
            EVENT_STATE_CHANGED,
            self._async_state_changed,
            event_filter=self._async_state_filter,
        )

    @callback
    def async_setup_entry(self, entry: ConfigEntry) -> CALLBACK_TYPE:
        """Send a panel its current voice once its action exists."""
        panel = self._panels[entry.entry_id] = Panel(entry)

        @callback
        def registered(event: Event) -> None:
            if event.data.get("domain") == ESPHOME_DOMAIN and event.data.get(
                "service"
            ) == action_name(self.hass, entry, ACTION_VOICE_FILLERS_USE):
                self._async_request(panel, reconnected=True)

        consent = filler_consent(entry)

        async def updated(hass: HomeAssistant, updated_entry: ConfigEntry) -> None:
            nonlocal consent
            if (choice := filler_consent(updated_entry)) is not consent:
                consent = choice
                self._async_request(panel, reconnected=True)

        entry.async_on_unload(entry.add_update_listener(updated))
        unsubscribe = self.hass.bus.async_listen(EVENT_SERVICE_REGISTERED, registered)
        self._async_request(panel)

        @callback
        def unload() -> None:
            unsubscribe()
            self._async_cancel_retry(panel)
            self._async_cancel_supply(panel)
            self._panels.pop(entry.entry_id, None)

        return unload

    @callback
    def async_regenerate(self, entry: ConfigEntry | None) -> None:
        """Synthesize and push the sets of one panel, or of all, again."""
        targets = [
            (panel, voice)
            for entry_id, panel in self._panels.items()
            if (entry is None or entry.entry_id == entry_id)
            and (voice := self._async_current(panel)[1]) is not None
        ]
        if not targets:
            raise ServiceValidationError(
                translation_domain=DOMAIN, translation_key="no_eligible_voice"
            )
        now = time.monotonic()
        if now < self._regenerate_after:
            raise ServiceValidationError(
                translation_domain=DOMAIN, translation_key="regeneration_rate_limit"
            )
        self._regenerate_after = now + REGENERATION_INTERVAL
        keys = {voice.key for _, voice in targets}
        interrupted = [
            panel
            for panel in self._panels.values()
            if panel.supply is not None
            and not panel.supply.done()
            and panel.supply_key in keys
        ]
        for panel in interrupted:
            self._async_cancel_supply(panel)
        for panel, voice in targets:
            self._sets.pop(voice.key, None)
            self._attempts.pop(voice.key, None)
            self._unusable.discard(voice.key)
            self._reported.discard(voice.key)
            self._uncached.add(voice.key)
            panel.forced_key = voice.key
        requested = [panel for panel, _ in targets]
        requested += [panel for panel in interrupted if panel not in requested]
        for panel in requested:
            self._async_request(panel, reconnected=True)

    def diagnostics(self, entry: ConfigEntry) -> dict[str, Any]:
        """Return the filler word state of a panel."""
        if (panel := self._panels.get(entry.entry_id)) is None:
            return {}
        attempts = self._attempts.get(panel.key)
        return {
            "key": panel.key,
            "key_2": panel.told.key_2 if panel.told else "",
            "held": list(panel.held),
            "generation": dict(panel.generation),
            "attempts": attempts.count if attempts else 0,
            "push_error": panel.push_error,
        }

    @callback
    def _async_wanted(self, event: Event) -> None:
        """Send the voice to a panel that asks for it."""
        entry = entry_for_device(self.hass, event.data.get("device_id"))
        if entry is not None and (panel := self._panels.get(entry.entry_id)):
            self._async_request(panel, reconnected=True)

    @callback
    def _async_state_filter(self, data: EventStateChangedData) -> bool:
        """Return whether an entity can belong to a voice pipeline."""
        return data["entity_id"].startswith(
            ("select.", f"{SATELLITE_DOMAIN}.", f"{TTS_DOMAIN}.")
        )

    @callback
    def _async_state_changed(self, event: Event[EventStateChangedData]) -> None:
        """Recompute the voice when a pipeline, engine or satellite changes."""
        entity_id = event.data["entity_id"]
        old, new = event.data["old_state"], event.data["new_state"]
        domain = entity_id.split(".", 1)[0]
        if domain == TTS_DOMAIN:
            if _present(old) != _present(new):
                self._async_request_all()
            return
        if (entity := er.async_get(self.hass).async_get(entity_id)) is None:
            return
        for panel in list(self._panels.values()):
            esphome = esphome_entry(self.hass, panel.entry)
            if esphome is None or entity.config_entry_id != esphome.entry_id:
                continue
            if domain == SATELLITE_DOMAIN:
                if not _present(old) and _present(new):
                    self._async_request(panel, reconnected=True)
                elif (
                    new is not None
                    and new.state == SATELLITE_LISTENING
                    and (old is None or old.state != SATELLITE_LISTENING)
                ):
                    self._async_request(panel)
            elif self._select_suffix(esphome, entity) is not None:
                self._async_request(panel)

    async def _async_pipelines_changed(
        self, change_type: str, item_id: str, item: object
    ) -> None:
        """Recompute every voice when a pipeline changes."""
        self._async_request_all()

    @callback
    def _async_watch_pipelines(self) -> None:
        """Listen for pipeline changes, once Assist pipelines are set up."""
        if self._watching_pipelines:
            return
        if (data := self.hass.data.get(ASSIST_PIPELINE_DOMAIN)) is None:
            return
        self._watching_pipelines = True
        try:
            data.pipeline_store.async_add_listener(self._async_pipelines_changed)
        except AttributeError:
            _LOGGER.warning(
                "Cannot watch the Assist pipelines; filler words follow a changed"
                " pipeline at the next voice command"
            )

    @callback
    def _async_request_all(self) -> None:
        """Recompute the voice of every panel."""
        for panel in list(self._panels.values()):
            self._async_request(panel)

    @callback
    def _async_request(self, panel: Panel, *, reconnected: bool = False) -> None:
        """Tell a panel its voice if it changed, or again after a reconnect."""
        if reconnected:
            panel.told = None
            panel.reconnected.set()
        panel.entry.async_create_background_task(
            self.hass, self._async_tell(panel), f"{DOMAIN} filler word key"
        )

    @staticmethod
    def _select_suffix(esphome: ConfigEntry, entity: er.RegistryEntry) -> str | None:
        """Return which of the panel's pipeline or wake word selects an entity is."""
        if entity.domain != "select":
            return None
        prefix = f"{(esphome.unique_id or '').lower()}-"
        unique_id = entity.unique_id.lower()
        return next(
            (suffix for suffix in SELECTS if unique_id == prefix + suffix), None
        )

    @callback
    def _async_select_states(self, panel: Panel) -> dict[str, str]:
        """Return the states of the panel's pipeline and wake word selects."""
        if (esphome := esphome_entry(self.hass, panel.entry)) is None:
            return {}
        states: dict[str, str] = {}
        for entity in er.async_entries_for_config_entry(
            er.async_get(self.hass), esphome.entry_id
        ):
            if (suffix := self._select_suffix(esphome, entity)) is not None and (
                state := self.hass.states.get(entity.entity_id)
            ) is not None:
                states[suffix] = state.state
        return states

    @callback
    def _async_warn(self, error: Exception) -> None:
        """Report once that Home Assistant's pipeline or speech cannot be read."""
        if not self._warned:
            self._warned = True
            _LOGGER.warning("Filler words are off: %s", error)

    @callback
    def _async_pipeline(self, name: str | None) -> Pipeline | None:
        """Resolve only an explicit preferred choice or one unique pipeline name."""
        if not name or name in (STATE_UNAVAILABLE, STATE_UNKNOWN):
            return None
        try:
            if name == PREFERRED_PIPELINE:
                return async_get_pipeline(self.hass)
            matches = [
                pipeline
                for pipeline in async_get_pipelines(self.hass)
                if pipeline.name == name
            ]
            return matches[0] if len(matches) == 1 else None
        except (AttributeError, KeyError, HomeAssistantError) as error:
            self._async_warn(error)
            return None

    @callback
    def _async_voice(self, pipeline: Pipeline | None) -> Voice | None:
        """Return the voice of a pipeline, or None if it gets no filler words."""
        if pipeline is None or pipeline.tts_engine is None:
            return None
        filler_language = primary_subtag(pipeline.tts_language)
        if pipeline.tts_language is None or filler_language not in LANGUAGES:
            return None
        options: dict[str, Any] = {
            tts.ATTR_PREFERRED_FORMAT: "wav",
            tts.ATTR_PREFERRED_SAMPLE_RATE: 16000,
            tts.ATTR_PREFERRED_SAMPLE_CHANNELS: 1,
            tts.ATTR_PREFERRED_SAMPLE_BYTES: 2,
        }
        if pipeline.tts_voice is not None:
            options[tts.ATTR_VOICE] = pipeline.tts_voice
        key = self._async_key(
            pipeline.tts_engine, pipeline.tts_language, options, filler_language
        )
        if key is None:
            return None
        return Voice(
            key, pipeline.tts_engine, pipeline.tts_language, options, filler_language
        )

    @callback
    def _async_key(
        self,
        engine_id: str,
        language: str,
        options: dict[str, Any],
        filler_language: str,
    ) -> str | None:
        """Return the key of a voice with the engine's present default options.

        None for an engine whose options give another key on every read, which
        would be synthesized without end.
        """
        try:
            engine = get_engine_instance(self.hass, engine_id)
        except (AttributeError, KeyError) as error:
            self._async_warn(error)
            return None
        if engine is None:
            return None
        reads = [{**(engine.default_options or {}), **options} for _ in range(2)]
        key, again = (
            _key(engine_id, language, read, filler_language) for read in reads
        )
        if key != again:
            if engine_id not in self._unstable:
                self._unstable.add(engine_id)
                _LOGGER.warning(
                    "No filler words with %s: its default options differ on every read",
                    engine_id,
                )
            return None
        return key

    @callback
    def _async_current(self, panel: Panel) -> tuple[Use, Voice | None]:
        """Select playback keys and return a synthesis voice only with consent."""
        states = self._async_select_states(panel)
        voice = second = None
        consent = filler_consent(panel.entry)
        if consent is not False:
            voice = self._async_voice(self._async_pipeline(states.get("pipeline")))
            second = self._async_voice(self._async_pipeline(states.get("pipeline_2")))

        def wake_word(suffix: str) -> str:
            state = states.get(suffix, "")
            if state in (NO_WAKE_WORD, STATE_UNAVAILABLE, STATE_UNKNOWN):
                return ""
            return state

        use = Use(
            key=voice.key if voice else "",
            key_2=second.key if second else "",
            wake_word=wake_word("wake_word"),
            wake_word_2=wake_word("wake_word_2"),
        )
        return use, voice if consent is True else None

    async def _async_call(
        self,
        panel: Panel,
        action: str,
        data: dict[str, Any],
        *,
        return_response: bool = False,
    ) -> object:
        """Call one of the panel's actions and wait for its confirmation."""
        if (name := action_name(self.hass, panel.entry, action)) is None:
            raise HomeAssistantError(f"The panel has no {action} action")
        async with asyncio.timeout(ACTION_TIMEOUT):
            return await self.hass.services.async_call(
                ESPHOME_DOMAIN,
                name,
                data,
                blocking=True,
                return_response=return_response,
            )

    async def _async_tell(self, panel: Panel) -> None:
        """Send the panel its voice and supply the set it does not hold."""
        async with panel.lock:
            name = action_name(self.hass, panel.entry, ACTION_VOICE_FILLERS_USE)
            if name is None or not self.hass.services.has_service(ESPHOME_DOMAIN, name):
                _LOGGER.debug("%s has no filler word actions", panel.entry.title)
                return
            self._async_watch_pipelines()
            use, voice = self._async_current(panel)
            if use == panel.told:
                return
            self._async_cancel_retry(panel)
            if use.key != panel.supply_key:
                self._async_cancel_supply(panel)
            if use.key != panel.forced_key:
                panel.forced_key = ""
            panel.told = use
            panel.key = use.key
            try:
                response = await self._async_call(
                    panel,
                    ACTION_VOICE_FILLERS_USE,
                    asdict(use),
                    return_response=True,
                )
            except CALL_ERRORS as error:
                _LOGGER.debug(
                    "Could not send the filler word key to %s: %s",
                    panel.entry.title,
                    error,
                )
                panel.told = None
                self._async_retry(panel)
                return
            if (answer := _parse_answer(response)) is None:
                _LOGGER.debug(
                    "%s answered in an unknown filler word protocol", panel.entry.title
                )
                return
            panel.call_failures = 0
            panel.held, panel.limits = answer
            self._async_prune()
            if voice is not None and (
                voice.key not in panel.held or voice.key == panel.forced_key
            ):
                self._async_start_supply(panel, voice)

    @callback
    def _async_retry(self, panel: Panel) -> None:
        """Send the voice again after a short, then a longer pause."""
        delay = CALL_RETRY_SECONDS[
            min(panel.call_failures, len(CALL_RETRY_SECONDS) - 1)
        ]
        panel.call_failures += 1

        @callback
        def retry(now: object) -> None:
            panel.cancel_retry = None
            self._async_request(panel)

        panel.cancel_retry = async_call_later(self.hass, delay, retry)

    @callback
    def _async_cancel_retry(self, panel: Panel) -> None:
        """Forget a planned retry."""
        if panel.cancel_retry is not None:
            panel.cancel_retry()
            panel.cancel_retry = None

    @callback
    def _async_cancel_supply(self, panel: Panel) -> None:
        """Stop synthesizing and pushing for a panel."""
        if panel.supply is not None:
            panel.supply.cancel()
            panel.supply = None
        panel.supply_key = ""

    @callback
    def _async_start_supply(self, panel: Panel, voice: Voice) -> None:
        """Synthesize and push a set unless that already runs."""
        if (
            panel.supply is not None
            and not panel.supply.done()
            and panel.supply_key == voice.key
        ):
            return
        self._async_cancel_supply(panel)
        panel.supply_key = voice.key
        panel.supply = panel.entry.async_create_background_task(
            self.hass,
            self._async_supply(panel, voice),
            f"{DOMAIN} filler words",
            eager_start=False,
        )

    async def _async_supply(self, panel: Panel, voice: Voice) -> None:
        """Push the set of a voice, synthesizing it first if needed."""
        if (filler_set := await self._async_set(panel, voice)) is None:
            return
        panel.generation = _summary(list(filler_set.clips), filler_set.rejected)
        failures = 0
        while not filler_set.expired:
            clips = _fitting(filler_set.clips, panel.limits)
            if len(clips) < MIN_FILES:
                _LOGGER.warning(
                    "%s accepts too few of the filler words", panel.entry.title
                )
                break
            panel.reconnected.clear()
            try:
                await self._async_push(panel, voice, clips)
            except CALL_ERRORS as error:
                panel.push_error = type(error).__name__
                _LOGGER.debug(
                    "Could not push the filler words to %s: %s",
                    panel.entry.title,
                    error,
                )
                delay = CALL_RETRY_SECONDS[min(failures, len(CALL_RETRY_SECONDS) - 1)]
                failures += 1
                try:
                    async with asyncio.timeout(delay):
                        await panel.reconnected.wait()
                except TimeoutError:
                    pass
                continue
            panel.push_error = None
            self._attempts.pop(voice.key, None)
            if voice.key not in panel.held:
                panel.held.append(voice.key)
            panel.forced_key = ""
            break
        self._async_prune()

    async def _async_push(self, panel: Panel, voice: Voice, clips: list[Clip]) -> None:
        """Send a set file by file while the panel is idle, then complete it."""
        for index, clip in enumerate(clips):
            await self._async_wait_panel_idle(panel)
            await self._async_call(
                panel,
                ACTION_VOICE_FILLERS_PUT,
                {
                    "key": voice.key,
                    "index": index,
                    "count": len(clips),
                    "text": clip.text,
                    "audio": base64.b64encode(clip.audio).decode(),
                },
            )
            await asyncio.sleep(PUSH_GAP_SECONDS)
        await self._async_wait_panel_idle(panel)
        await self._async_call(
            panel,
            ACTION_VOICE_FILLERS_COMMIT,
            {
                "key": voice.key,
                "count": len(clips),
                "language": voice.filler_language,
            },
        )
        _LOGGER.info("Sent %s filler words to %s", len(clips), panel.entry.title)

    async def _async_wait_panel_idle(self, panel: Panel) -> None:
        """Wait while the panel's satellite is in a voice command."""
        while True:
            esphome = esphome_entry(self.hass, panel.entry)
            if esphome is None or not any(
                (state := self.hass.states.get(entity.entity_id)) is not None
                and state.state in SATELLITE_BUSY
                for entity in er.async_entries_for_config_entry(
                    er.async_get(self.hass), esphome.entry_id
                )
                if entity.domain == SATELLITE_DOMAIN
            ):
                return
            await asyncio.sleep(BUSY_POLL_SECONDS)

    async def _async_wait_quiet(self) -> None:
        """Wait until every satellite has been idle for a while."""
        while True:
            wait = 0.0
            for state in self.hass.states.async_all(SATELLITE_DOMAIN):
                if state.state in SATELLITE_BUSY:
                    wait = QUIET_SECONDS
                    break
                if state.state == SATELLITE_IDLE:
                    idle = (dt_util.utcnow() - state.last_changed).total_seconds()
                    wait = max(wait, QUIET_SECONDS - idle)
            if wait <= 0:
                return
            await asyncio.sleep(wait)

    @callback
    def _async_prune(self) -> None:
        """Drop the audio no panel waits for, and audio older than an hour."""
        waiting = {
            panel.key
            for panel in self._panels.values()
            if panel.key
            and (panel.key not in panel.held or panel.key == panel.forced_key)
        }
        self._sets = {
            key: filler_set
            for key, filler_set in self._sets.items()
            if key in waiting and not filler_set.expired
        }

    async def _async_set(self, panel: Panel, voice: Voice) -> FillerSet | None:
        """Return the set of a voice, shared between panels, or None to give up."""
        while voice.key not in self._unusable:
            async with self._generation_lock:
                cached = self._sets.get(voice.key)
                if cached is not None and not cached.expired:
                    return cached
                attempts = self._attempts.setdefault(voice.key, Attempts())
                if attempts.count >= MAX_GENERATION_ATTEMPTS:
                    if not attempts.reported:
                        attempts.reported = True
                        _LOGGER.warning(
                            "No more filler words are synthesized for the voice of %s:"
                            " %s attempts ended without a set on a panel."
                            " wallview.regenerate_voice_fillers starts over",
                            panel.entry.title,
                            attempts.count,
                        )
                    return None
                delay = attempts.retry_at - time.monotonic()
                if delay <= 0:
                    try:
                        filler_set = await self._async_generate(panel, voice)
                    except Exception as error:
                        _LOGGER.debug("Text-to-speech failed", exc_info=True)
                        panel.generation = {"error": type(error).__name__}
                        attempts.count += 1
                        _LOGGER.warning(
                            "Could not synthesize the filler words of %s"
                            " (attempt %s of %s): %s",
                            panel.entry.title,
                            attempts.count,
                            MAX_GENERATION_ATTEMPTS,
                            error,
                        )
                        if attempts.count >= MAX_GENERATION_ATTEMPTS:
                            continue
                        delay = GENERATION_RETRY_SECONDS[attempts.count - 1]
                        attempts.retry_at = time.monotonic() + delay
                    else:
                        attempts.count += 1
                        if filler_set is None or self._async_voice_changed(
                            panel, voice
                        ):
                            return None
                        self._sets[voice.key] = filler_set
                        self._uncached.discard(voice.key)
                        return filler_set
            await asyncio.sleep(delay)
        return None

    @callback
    def _async_voice_changed(self, panel: Panel, voice: Voice) -> bool:
        """Stop stale work when the current selection no longer names this voice."""
        if self._async_current(panel)[1] == voice:
            return False
        panel.generation = {"dropped": "the voice changed during synthesis"}
        self.hass.loop.call_soon(self._async_request_all)
        return True

    async def _async_generate(self, panel: Panel, voice: Voice) -> FillerSet | None:
        """Synthesize every text of a voice, one at a time while nobody talks."""
        clips: list[Clip] = []
        rejected: dict[str, str] = {}
        for text in LANGUAGES[voice.filler_language]:
            await asyncio.sleep(
                max(0.0, self._last_synthesis + CALL_GAP_SECONDS - time.monotonic())
            )
            await self._async_wait_quiet()
            if self._async_voice_changed(panel, voice):
                return None
            try:
                async with asyncio.timeout(SYNTHESIS_TIMEOUT):
                    data = await self._async_synthesize(voice, text)
            finally:
                self._last_synthesis = time.monotonic()
            try:
                audio = await self.hass.async_add_executor_job(prepare, data)
            except RejectedAudioError as error:
                rejected[text] = str(error)
                continue
            clips.append(Clip(text, audio))
        if rejected and voice.key not in self._reported:
            self._reported.add(voice.key)
            _LOGGER.info("Left out filler words: %s", rejected)
        if len(clips) < MIN_FILES:
            self._unusable.add(voice.key)
            panel.generation = _summary(clips, rejected)
            _LOGGER.warning(
                "The voice of %s gives too few usable filler words: %s",
                panel.entry.title,
                rejected,
            )
            return None
        return FillerSet(tuple(clips), rejected, time.monotonic())

    async def _async_synthesize(self, voice: Voice, text: str) -> bytes:
        """Return a phrase as the pipeline's text-to-speech renders it."""
        if voice.key in self._uncached:
            media_source_id = tts.generate_media_source_id(
                self.hass,
                text,
                engine=voice.engine,
                language=voice.language,
                options=dict(voice.options),
                cache=False,
            )
            _, data = await tts.async_get_media_source_audio(self.hass, media_source_id)
            return data
        stream = tts.async_create_stream(
            self.hass,
            engine=voice.engine,
            language=voice.language,
            options=dict(voice.options),
        )
        stream.async_set_message(text)
        return b"".join([chunk async for chunk in stream.async_stream_result()])


DATA_FILLERS: HassKey[VoiceFillers] = HassKey(f"{DOMAIN}_voice_fillers")
